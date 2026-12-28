//! `ask(role, message)`: agents asking other roles of their run.
//!
//! Each CLI agent gets an MCP stdio server ([`serve_mcp`], the `pipelines-worker mcp`
//! subcommand) with one `ask` tool. The server forwards each call over a Unix socket that only
//! the asking job listens on ([`listen`]), so the worker knows who is asking. The worker then
//! brokers the question ([`Worker::ask`]):
//!
//! - Critics and reviewers may ask only once their own verdict file exists and is valid, so they
//!   form their verdict independently first.
//! - The role asked is answered by resuming its own session in the run. If that session is busy
//!   (its job or another ask is running it), a fork of it answers, leaving the original alone.
//!   The answering session gets no `ask` tool, so asks can't recurse.
//!
//! Every exchange is stored as an [`AskExchange`] artifact and recorded in the run record.
//! Run-record items written by executors use sort keys at or above [`EXECUTOR_SEQ_BASE`]
//! (`2^32`), which the orchestrator's `u32` sequence numbers can never reach: `2^32 +
//! microseconds since the epoch`, written only if absent and bumped on a collision, so they sort
//! by time after every orchestrator event.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use pipelines_protocol::EXECUTOR_SEQ_BASE;
use pipelines_protocol::ask::{AskAnswer, AskExchange, AskRequest};
use pipelines_protocol::job::Artifact;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::agent::{OwnSession, Request, SessionPlan};
use crate::aws::{AwsError, BoxFut, RunItem};
use crate::job::{Worker, artifact};
use crate::output::OutputKind;

/// The job that is asking.
pub struct Asker {
    /// The run.
    pub run_id: String,
    /// The step.
    pub step: String,
    /// The role.
    pub role: String,
    /// The verdict file the role must write before it may ask, for critics and reviewers.
    pub verdict_first: Option<(PathBuf, OutputKind)>,
    /// Where ask transcripts go.
    pub logs: PathBuf,
    /// When the job must stop; no answer may run past it.
    pub deadline: Instant,
    /// Stops the job, and any answer in progress.
    pub cancel: CancellationToken,
    /// The exchanges so far, for the job's result.
    pub artifacts: Mutex<Vec<Artifact>>,
}

const ANSWER_PROMPT: &str = "Another role in this pipeline run is asking you a question. Answer \
it from your work in this run, concisely and with evidence where you have it. Do not change any \
files; this is a conversation, not a task.";

impl Worker {
    /// Answers `request` from `asker`, and records the exchange.
    pub async fn ask(&self, asker: &Asker, request: AskRequest) -> AskAnswer {
        if let Some((path, kind)) = &asker.verdict_first {
            let valid = std::fs::read(path)
                .ok()
                .is_some_and(|bytes| kind.validate(&bytes).is_ok());
            if !valid {
                return AskAnswer::Error(format!(
                    "Write your own verdict to {} first; critics and reviewers form their verdict \
                     independently before asking anyone.",
                    path.display()
                ));
            }
        }
        if request.role == asker.role {
            return AskAnswer::Error("A role can't ask itself.".into());
        }
        if self.agents.get(&request.role).is_none() {
            let roles: Vec<_> = self.agents.roles().collect();
            return AskAnswer::Error(format!("No role {:?}; roles are {roles:?}.", request.role));
        }
        let asked_at = now_micros();
        let reply = self.ask_desktop(asker, &request).await;
        match self.record(asker, &request, &reply, asked_at).await {
            Ok(()) => reply,
            Err(error) => AskAnswer::Error(format!(
                "The exchange could not be recorded ({error}); ask again."
            )),
        }
    }

    async fn ask_desktop(&self, asker: &Asker, request: &AskRequest) -> AskAnswer {
        let Some(definition) = self.agents.get(&request.role) else {
            return AskAnswer::Error(format!("No role {:?}.", request.role));
        };
        let role_dir = self.role_dir(&asker.run_id, &request.role);
        let own = OwnSession::new(&asker.run_id, &request.role, &role_dir);
        let Some(existing) = own.existing(definition.harness, &self.runner.clis) else {
            return AskAnswer::Error(format!(
                "{} has not run in this run yet, so it has nothing to answer from.",
                request.role
            ));
        };
        let claim = self.claim(&asker.run_id, &request.role);
        let session = if claim.is_some() {
            SessionPlan::Own(own)
        } else {
            SessionPlan::Fork(existing)
        };
        let repo = role_dir.join("repo");
        let cwd = if repo.is_dir() { repo } else { role_dir };
        let prompt = format!(
            "{ANSWER_PROMPT}\n\nFrom: {}\n\nQuestion:\n{}",
            asker.role, request.message
        );
        let label = format!("ask-{}-{}", request.role, now_micros());
        let outcome = self
            .runner
            .run(Request {
                definition,
                session,
                repo: &cwd,
                writable: &[],
                output: None,
                ask: None,
                prompt: &prompt,
                logs: &asker.logs,
                label: &label,
                deadline: asker
                    .deadline
                    .min(Instant::now() + self.settings.ask_timeout),
                cancel: &asker.cancel,
            })
            .await;
        drop(claim);
        match outcome.result {
            Ok(success) => AskAnswer::Answer(success.summary.unwrap_or_default()),
            Err(why) => AskAnswer::Error(format!("{} could not answer: {why}", request.role)),
        }
    }

    async fn record(
        &self,
        asker: &Asker,
        request: &AskRequest,
        reply: &AskAnswer,
        asked_at: u64,
    ) -> Result<(), AwsError> {
        let mut seq = EXECUTOR_SEQ_BASE + now_micros();
        let answered = matches!(reply, AskAnswer::Answer(_));
        let exchange = AskExchange {
            run_id: asker.run_id.clone(),
            step: asker.step.clone(),
            from: asker.role.clone(),
            to: request.role.clone(),
            question: request.message.clone(),
            answer: reply.clone(),
            asked_at_us: asked_at,
            answered_at_us: now_micros(),
        };
        let bytes =
            serde_json::to_vec_pretty(&exchange).map_err(|e| AwsError::Other(e.to_string()))?;
        let name = format!("ask-{seq}-{}.json", request.role);
        let key = format!(
            "runs/{}/{}/{}/asks/{name}",
            asker.run_id, asker.step, asker.role
        );
        let stored = artifact(name, &bytes, self.store.put(&key, bytes.clone()).await?);
        for _ in 0..5 {
            let item = RunItem {
                run_id: asker.run_id.clone(),
                seq,
                kind: "ask".into(),
                job: format!("{}/{}", asker.step, asker.role),
                detail: json!({
                    "from": asker.role,
                    "to": request.role,
                    "answered": answered,
                    "artifact": stored.uri,
                    "sha256": stored.sha256,
                }),
            };
            match self.runlog.put_new(item).await {
                Ok(()) => {
                    if let Ok(mut artifacts) = asker.artifacts.lock() {
                        artifacts.push(stored);
                    }
                    return Ok(());
                }
                Err(AwsError::Exists) => seq += 1,
                Err(error) => return Err(error),
            }
        }
        Err(AwsError::Other("no free run-record key".into()))
    }
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
}

/// Answers one asking job's questions.
pub type Handler = Arc<dyn Fn(AskRequest) -> BoxFut<'static, AskAnswer> + Send + Sync>;

/// Listens on `path`, readable only by this user, and answers each connection's one request
/// with `handler`. Stops when `stop` fires.
///
/// # Errors
///
/// Returns the I/O error when the socket can't be bound.
pub fn listen(path: &Path, handler: Handler, stop: CancellationToken) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let path = path.to_owned();
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                () = stop.cancelled() => break,
                accepted = listener.accept() => accepted,
            };
            let Ok((stream, _)) = accepted else { continue };
            let handler = Arc::clone(&handler);
            let stop = stop.clone();
            tokio::spawn(async move {
                tokio::select! {
                    () = stop.cancelled() => {}
                    result = answer_connection(stream, handler) => {
                        if let Err(error) = result {
                            tracing::warn!(%error, "ask connection failed");
                        }
                    }
                }
            });
        }
        let _ = std::fs::remove_file(path);
    });
    Ok(())
}

async fn answer_connection(stream: UnixStream, handler: Handler) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    BufReader::new(read).read_line(&mut line).await?;
    let reply = match serde_json::from_str::<AskRequest>(&line) {
        Ok(request) => handler(request).await,
        Err(error) => AskAnswer::Error(format!("bad request: {error}")),
    };
    let mut bytes = serde_json::to_vec(&reply)?;
    bytes.push(b'\n');
    write.write_all(&bytes).await
}

/// Sends one request to the worker's socket at `path`.
async fn forward(path: &Path, request: &AskRequest) -> AskAnswer {
    let result = async {
        let mut stream = UnixStream::connect(path).await?;
        let mut bytes = serde_json::to_vec(request)?;
        bytes.push(b'\n');
        stream.write_all(&bytes).await?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).await?;
        serde_json::from_str::<AskAnswer>(&line).map_err(std::io::Error::from)
    };
    result
        .await
        .unwrap_or_else(|error| AskAnswer::Error(format!("the worker did not answer: {error}")))
}

const TOOL_DESCRIPTION: &str = "Ask another role in this pipeline run a question and wait for \
its answer. Use it to clarify intent, question a finding, or argue out a disagreement. Critics \
and reviewers must write their own verdict file before asking.";

/// Serves the `ask` MCP tool over `input` and `output` (stdin and stdout), forwarding each call
/// to the worker's socket at `socket`. Returns when `input` closes.
///
/// # Errors
///
/// Returns the I/O error when stdin or stdout fails.
pub async fn serve_mcp(
    socket: &Path,
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> std::io::Result<()> {
    let mut lines = input.lines();
    while let Some(line) = lines.next_line().await? {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            let reply = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}});
            write_message(&mut output, &reply).await?;
            continue;
        };
        let Some(id) = message.get("id").cloned() else {
            continue; // a notification
        };
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "pipelines", "version": env!("CARGO_PKG_VERSION")},
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": [{
                "name": "ask",
                "description": TOOL_DESCRIPTION,
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "role": {"type": "string", "description": "The role to ask, such as planner."},
                        "message": {"type": "string", "description": "The question."},
                    },
                    "required": ["role", "message"],
                },
            }]})),
            "tools/call" if params["name"] == "ask" => {
                let arguments = &params["arguments"];
                let reply = match (arguments["role"].as_str(), arguments["message"].as_str()) {
                    (Some(role), Some(message)) => {
                        forward(
                            socket,
                            &AskRequest {
                                role: role.to_owned(),
                                message: message.to_owned(),
                            },
                        )
                        .await
                    }
                    _ => AskAnswer::Error("ask needs a role and a message".into()),
                };
                let (text, is_error) = match reply {
                    AskAnswer::Answer(text) => (text, false),
                    AskAnswer::Error(text) => (text, true),
                };
                Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
            }
            method => Err(json!({"code": -32601, "message": format!("unknown method {method}")})),
        };
        let reply = match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        };
        write_message(&mut output, &reply).await?;
    }
    Ok(())
}

async fn write_message(
    output: &mut (impl AsyncWrite + Unpin),
    message: &Value,
) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    bytes.push(b'\n');
    output.write_all(&bytes).await?;
    output.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_have_a_stable_wire_shape() -> Result<(), serde_json::Error> {
        assert_eq!(
            serde_json::to_value(AskAnswer::Answer("a".into()))?,
            json!({"answer": "a"})
        );
        assert_eq!(
            serde_json::to_value(AskAnswer::Error("e".into()))?,
            json!({"error": "e"})
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_mcp_server_lists_and_forwards_ask_over_the_socket()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("a.sock");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let handler: Handler = Arc::new(move |request: AskRequest| {
            let recorded = Arc::clone(&recorded);
            Box::pin(async move {
                if let Ok(mut seen) = recorded.lock() {
                    seen.push(request.clone());
                }
                if request.role == "planner" {
                    AskAnswer::Answer("42".into())
                } else {
                    AskAnswer::Error("no such role".into())
                }
            })
        });
        let stop = CancellationToken::new();
        listen(&socket, handler, stop.clone())?;
        let input = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "ask", "arguments": {"role": "planner", "message": "why?"}}}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "ask", "arguments": {"role": "nobody", "message": "?"}}}),
            json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}),
        ]
        .iter()
        .map(|m| m.to_string() + "\n")
        .collect::<String>();
        let mut output = Vec::new();
        serve_mcp(&socket, input.as_bytes(), &mut output).await?;
        let replies: Vec<Value> = output
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(serde_json::from_slice)
            .collect::<Result<_, _>>()?;
        assert_eq!(
            replies.len(),
            5,
            "the notification gets no reply: {replies:?}"
        );
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(replies[1]["result"]["tools"][0]["name"], "ask");
        assert_eq!(
            replies[2]["result"],
            json!({"content": [{"type": "text", "text": "42"}], "isError": false})
        );
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(replies[4]["error"]["code"], -32601);
        assert_eq!(
            seen.lock().map_err(|e| e.to_string())?.first(),
            Some(&AskRequest {
                role: "planner".into(),
                message: "why?".into()
            })
        );
        let mode =
            std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&socket)?.permissions());
        assert_eq!(mode & 0o777, 0o600);
        stop.cancel();
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_worker_is_an_error_result_not_a_crash() -> std::io::Result<()> {
        let input = format!(
            "{}\n",
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "ask", "arguments": {"role": "planner", "message": "?"}}})
        );
        let mut output = Vec::new();
        serve_mcp(
            Path::new("/nonexistent/a.sock"),
            input.as_bytes(),
            &mut output,
        )
        .await?;
        let reply: Value = serde_json::from_slice(&output)?;
        assert_eq!(reply["result"]["isError"], true);
        Ok(())
    }
}
