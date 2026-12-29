//! Running `claude` and `codex` headless, and reading what they report.
//!
//! Both CLIs run non-interactively with their permissions pinned rather than skipped:
//!
//! - **claude** runs in `dontAsk` mode, which denies any tool call no rule allows without
//!   prompting. Only the Claude Code tools of the definition's capabilities are available
//!   (`--tools`) and allowed (`--allowedTools`), plus writing the output file (`Edit(//path)`)
//!   and the `ask` tool. `--strict-mcp-config` drops every MCP server but `ask`.
//! - **codex** has no per-tool rules; its scope is its sandbox. It runs `workspace-write` with
//!   writes confined to the checkout and the job's own directories (shared `/tmp` excluded),
//!   network only when the definition has `web`, and `approval_policy = "never"`, so an
//!   escalation request is refused instead of auto-approved. `mcp_servers` is replaced so only
//!   `ask` is loaded, and only its tool is pre-approved (`default_tools_approval_mode`), since
//!   `never` otherwise refuses MCP calls too.
//!
//! The facts below were observed on the desktop on 2026-12-26 with tiny real prompts and with
//! the CLIs pointed at a local endpoint returning canned Bedrock errors.
//!
//! - claude `--output-format stream-json --verbose` reports the model it actually runs in the
//!   `system`/`init` event. A model the organization doesn't allow is silently replaced, with a
//!   `system`/`informational` event carrying `model_restriction`; both mean "model unavailable".
//! - claude retries a 429 itself, reporting each retry as `system`/`api_retry` with
//!   `error_status: 429`. The worker stops it at the first one and owns the backoff.
//! - claude ends with a `result` event; on failure `is_error` is true and `api_error_status` is
//!   the HTTP status. Model access denials and expired credentials are both 403, told apart by
//!   the message.
//! - codex `exec --json` reports `thread.started` (the session id), `turn.started`, agent
//!   messages, then `turn.completed` or `turn.failed` with the error text: `unexpected status
//!   401 Unauthorized` (a denied model, from Bedrock's Responses API), `403 Forbidden`, `unexpected status 404 Not Found`, `last status: 429 Too Many Requests`, or
//!   `The provided model identifier is invalid.` for a model the provider doesn't know.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tokio::process::Command;

use crate::agents::{Account, Harness, Hop, Tool};

/// Where the CLIs are and how they are reached.
#[derive(Clone, Debug)]
pub struct Clis {
    /// The `claude` executable.
    pub claude: PathBuf,
    /// The `codex` executable.
    pub codex: PathBuf,
    /// The AWS profile the CLIs use for `byoa` hops.
    pub byoa_profile: String,
    /// Claude's configuration directory, where it keeps sessions.
    pub claude_home: PathBuf,
    /// More messages that mean failed credentials, such as the desktop's sign-in tool's own,
    /// matched case-insensitively.
    pub credential_signs: Vec<String>,
}

/// Which session a run uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Session {
    /// Start a new session: claude with this id, codex with an id it assigns.
    New(String),
    /// Continue an existing session.
    Resume(String),
    /// Continue a copy of an existing session, leaving the original untouched.
    Fork(String),
}

/// The `ask` MCP server a run gets.
#[derive(Clone, Debug)]
pub struct AskServer {
    /// The program.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<String>,
    /// How long one `ask` call may take.
    pub timeout: Duration,
}

/// Everything one CLI run needs.
#[derive(Clone, Debug)]
pub struct Run<'a> {
    /// Which CLI.
    pub harness: Harness,
    /// The model to run.
    pub hop: &'a Hop,
    /// The definition's capabilities.
    pub tools: &'a [Tool],
    /// The session.
    pub session: &'a Session,
    /// The working tree.
    pub repo: &'a Path,
    /// Other directories the agent may write: output, caches, temp.
    pub writable: &'a [PathBuf],
    /// The file the agent writes its output to, if any.
    pub output: Option<&'a Path>,
    /// The `ask` server, if the agent may ask.
    pub ask: Option<&'a AskServer>,
}

/// The Claude Code tools a capability grants. `ask` is the MCP tool the worker adds, and the
/// maintainer review memory is not served on the desktop, so both grant no built-in tool.
fn claude_tools(tool: Tool) -> &'static [&'static str] {
    match tool {
        Tool::Read => &["Glob", "Grep", "Read"],
        Tool::Shell => &["Bash"],
        Tool::Edit => &["Edit", "Write"],
        Tool::Web => &["WebFetch"],
        Tool::Ask | Tool::SearchMemory => &[],
    }
}

/// The MCP server name, and so the `mcp__pipelines__ask` tool name.
const MCP_NAME: &str = "pipelines";

/// AWS credential settings an agent must never inherit from the worker, whose own credentials
/// (the worker role, or whatever the desktop's default profile holds) are for the worker alone.
const WORKER_AWS_ENV: &[&str] = &[
    "AWS_PROFILE",
    "AWS_DEFAULT_PROFILE",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_SECURITY_TOKEN",
    "AWS_CREDENTIAL_EXPIRATION",
    "AWS_ROLE_ARN",
    "AWS_ROLE_SESSION_NAME",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE",
];

impl Clis {
    /// The command for `run`. The prompt goes on stdin.
    ///
    /// The agent gets none of the worker's AWS credentials. A `byoa` hop gets exactly the owner's
    /// Bedrock profile; a `shared` hop gets no AWS profile, since the CLI reaches its shared
    /// account on its own.
    #[must_use]
    pub fn command(&self, run: &Run<'_>) -> Command {
        let mut command = match run.harness {
            Harness::Codex => self.codex_command(run),
            Harness::Claude => self.claude_command(run),
        };
        for name in WORKER_AWS_ENV {
            command.env_remove(name);
        }
        if run.hop.account == Account::Byoa {
            command.env("AWS_PROFILE", &self.byoa_profile);
        }
        command.current_dir(run.repo);
        command
    }

    fn claude_command(&self, run: &Run<'_>) -> Command {
        let mut command = Command::new(&self.claude);
        command.args(["-p", "--output-format", "stream-json", "--verbose"]);
        command.args(["--model", &run.hop.model, "--effort", &run.hop.effort]);
        if run.hop.account == Account::Byoa {
            command.args(["--aws-profile", &self.byoa_profile]);
        }
        match run.session {
            Session::New(id) => command.args(["--session-id", id]),
            Session::Resume(id) => command.args(["--resume", id]),
            Session::Fork(id) => command.args(["--resume", id, "--fork-session"]),
        };
        let mut builtin: Vec<&str> = run
            .tools
            .iter()
            .flat_map(|&tool| claude_tools(tool))
            .copied()
            .collect();
        builtin.sort_unstable();
        builtin.dedup();
        let mut allowed: Vec<String> = builtin.iter().map(|&tool| tool.to_owned()).collect();
        if let Some(output) = run.output {
            builtin.push("Write");
            // A permission rule matches the path the CLI resolves, symlinks followed (the
            // desktop's home is one): allow the file under every name it has.
            for path in names_of(output) {
                allowed.push(format!("Edit(/{})", path.display()));
            }
        }
        builtin.sort_unstable();
        builtin.dedup();
        command.args([
            "--permission-mode",
            "dontAsk",
            "--tools",
            &builtin.join(","),
        ]);
        command.arg("--strict-mcp-config");
        if let Some(ask) = run.ask {
            allowed.push(format!("mcp__{MCP_NAME}__ask"));
            let config = serde_json::json!({"mcpServers": {MCP_NAME: {
                "command": ask.program, "args": ask.args,
            }}});
            command.arg("--mcp-config").arg(config.to_string());
            command.env("MCP_TOOL_TIMEOUT", ask.timeout.as_millis().to_string());
        }
        command.arg("--allowedTools").arg(allowed.join(","));
        for dir in run.writable {
            command.arg("--add-dir").arg(dir);
        }
        command
    }

    fn codex_command(&self, run: &Run<'_>) -> Command {
        let mut command = Command::new(&self.codex);
        if run.hop.account == Account::Byoa {
            command.args(["--aws-profile", &self.byoa_profile]);
        }
        command.arg("exec");
        match run.session {
            Session::New(_) => {}
            Session::Resume(id) => {
                command.args(["resume", id]);
            }
            Session::Fork(id) => {
                command.args(["fork", id]);
            }
        }
        command.args(["--json", "-m", &run.hop.model, "--effort", &run.hop.effort]);
        let roots = toml::Value::Array(
            run.writable
                .iter()
                .map(|dir| toml::Value::String(dir.display().to_string()))
                .collect(),
        );
        let network = run.tools.contains(&Tool::Web);
        let mcp = match run.ask {
            Some(ask) => format!(
                "mcp_servers={{{MCP_NAME}={{command={},args={},tool_timeout_sec={},\
                 default_tools_approval_mode=\"approve\"}}}}",
                toml::Value::String(ask.program.display().to_string()),
                toml::Value::Array(ask.args.iter().cloned().map(toml::Value::String).collect()),
                ask.timeout.as_secs(),
            ),
            None => "mcp_servers={}".to_owned(),
        };
        for setting in [
            "approval_policy=\"never\"".to_owned(),
            "sandbox_mode=\"workspace-write\"".to_owned(),
            format!("sandbox_workspace_write.writable_roots={roots}"),
            "sandbox_workspace_write.exclude_slash_tmp=true".to_owned(),
            "sandbox_workspace_write.exclude_tmpdir_env_var=true".to_owned(),
            format!("sandbox_workspace_write.network_access={network}"),
            mcp,
        ] {
            command.arg("-c").arg(setting);
        }
        command.arg("-");
        command
    }

    /// Whether claude already has the session `id`, in any project directory.
    #[must_use]
    pub fn claude_session_exists(&self, id: &str) -> bool {
        let file = format!("{id}.jsonl");
        std::fs::read_dir(self.claude_home.join("projects")).is_ok_and(|projects| {
            projects
                .flatten()
                .any(|project| project.path().join(&file).is_file())
        })
    }
}

/// What a line of CLI output says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The session exists, with this id. Claude records the prompt in the session as it starts.
    Started(String),
    /// Codex started the turn, so the prompt is in the session.
    PromptDelivered,
    /// An agent message; codex's last one is its summary.
    Message(String),
    /// The run finished; claude reports its summary here.
    Completed(Option<String>),
    /// The model can't run: denied, not found, or replaced. Move to the next hop.
    Unavailable(String),
    /// The model is throttled. Back off and retry.
    Throttled(String),
    /// The CLI's credentials failed. Pause until they work.
    Credentials(String),
    /// The run failed for another reason.
    Failed(String),
}

/// Messages that mean the credentials themselves failed, as opposed to the model being denied.
/// Matched case-insensitively.
const CREDENTIAL_SIGNS: &[&str] = &[
    "security token included in the request is expired",
    "security token included in the request is invalid",
    "expiredtoken",
    "could not load credentials",
    "unable to locate credentials",
    "error getting aws credentials",
];

/// Whether `text` says a resumed session was made on another account or provider: its
/// encrypted reasoning can only be read back where it was made.
#[must_use]
pub fn is_foreign_session(text: &str) -> bool {
    text.contains("created for a different account or provider")
}

/// Whether `text` reports failed credentials, by the AWS messages above or by `extra`.
#[must_use]
pub fn is_credential_failure(text: &str, extra: &[String]) -> bool {
    let text = text.to_lowercase();
    CREDENTIAL_SIGNS.iter().any(|sign| text.contains(sign))
        || extra.iter().any(|sign| text.contains(&sign.to_lowercase()))
}

/// Classifies a failed API call by HTTP status and message.
fn failure(status: Option<u64>, message: &str) -> Event {
    let message = message.to_owned();
    if is_credential_failure(&message, &[]) {
        return Event::Credentials(message);
    }
    match status {
        Some(429) => Event::Throttled(message),
        // Bedrock's Responses API answers a denied model with 401, the rest of Bedrock with 403.
        Some(401 | 403 | 404) => Event::Unavailable(message),
        _ if message.contains("model identifier is invalid") => Event::Unavailable(message),
        _ => Event::Failed(message),
    }
}

/// Reads one stdout line of `harness` running `requested`, or `None` when it says nothing the
/// worker acts on.
#[must_use]
pub fn parse(harness: Harness, requested: &str, line: &str) -> Option<Event> {
    let event: Value = serde_json::from_str(line).ok()?;
    let text = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
    match harness {
        Harness::Codex => match event["type"].as_str()? {
            "thread.started" => Some(Event::Started(text("thread_id"))),
            "turn.started" => Some(Event::PromptDelivered),
            "item.completed" if event["item"]["type"] == "agent_message" => Some(Event::Message(
                event["item"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )),
            "turn.completed" => Some(Event::Completed(None)),
            "turn.failed" => {
                let message = event["error"]["message"].as_str().unwrap_or_default();
                let status = [
                    ("429 Too Many Requests", 429),
                    ("401 Unauthorized", 401),
                    ("403 Forbidden", 403),
                    ("404 Not Found", 404),
                ]
                .into_iter()
                .find_map(|(sign, status)| message.contains(sign).then_some(status));
                Some(failure(status, message))
            }
            _ => None,
        },
        Harness::Claude => match (event["type"].as_str()?, event["subtype"].as_str()) {
            ("system", Some("init")) => {
                let model = text("model");
                if model == requested {
                    Some(Event::Started(text("session_id")))
                } else {
                    Some(Event::Unavailable(format!(
                        "claude ran {model} instead of {requested}"
                    )))
                }
            }
            ("system", Some("informational")) if event.get("model_restriction").is_some() => {
                Some(Event::Unavailable(text("content")))
            }
            ("system", Some("api_retry")) if event["error_status"] == 429 => {
                Some(Event::Throttled(format!("429 {}", text("error"))))
            }
            ("result", _) if event["is_error"] == true => {
                Some(failure(event["api_error_status"].as_u64(), &text("result")))
            }
            ("result", _) => Some(Event::Completed(Some(text("result")))),
            _ => None,
        },
    }
}

/// `path`, and the same file with its directory's symlinks resolved, when that differs.
fn names_of(path: &Path) -> Vec<PathBuf> {
    let mut names = vec![path.to_path_buf()];
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name())
        && let Ok(real) = std::fs::canonicalize(dir)
    {
        let resolved = real.join(name);
        if resolved != path {
            names.push(resolved);
        }
    }
    names
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_output_file_is_allowed_under_its_resolved_name_too() -> Result<(), std::io::Error> {
        let dir = tempfile::tempdir()?;
        let real = dir.path().join("real");
        std::fs::create_dir_all(real.join("out"))?;
        let link = dir.path().join("home");
        std::os::unix::fs::symlink(&real, &link)?;
        let names = super::names_of(&link.join("out/critique.json"));
        let resolved = std::fs::canonicalize(&real)?.join("out/critique.json");
        assert_eq!(names, [link.join("out/critique.json"), resolved.clone()]);
        assert_eq!(super::names_of(&resolved), [resolved]);
        Ok(())
    }
    use super::*;

    // Real output, captured on the desktop (account and role names replaced).
    const CLAUDE_INIT: &str = r#"{"type":"system","subtype":"init","cwd":"/tmp/p","session_id":"522082dc-7e05-420e-89d8-f2463baecd9e","tools":["Read"],"model":"claude-opus-5-6","permissionMode":"dontAsk"}"#;
    const CLAUDE_RESTRICTED: &str = r#"{"type":"system","subtype":"informational","content":"Model \"claude-nonexistent-9\" is restricted by your organization's settings. Using claude-opus-5-6 instead.","level":"warning","model_restriction":{"requested_model":"claude-nonexistent-9","effective_model":"claude-opus-5-6","at":"start"}}"#;
    const CLAUDE_429_RETRY: &str = r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":536,"error_status":429,"error":"rate_limit"}"#;
    const CLAUDE_403_RETRY: &str = r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":536,"error_status":403,"error":"authentication_failed"}"#;
    const CLAUDE_403_DENIED: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":403,"api_error":"provider_credentials","terminal_reason":"api_error","result":"AWS authentication failed · refresh your AWS credentials (SSO sign-in, access keys, API key or proxy token) and retry · if credentials are current, check AWS permissions and model access, or run --model to pick another model · API Error: 403 {\"Message\":\"User: arn:aws:sts::111111111111:assumed-role/ExampleRole/example is not authorized to perform: bedrock:InvokeModelWithResponseStream on resource: arn:aws:bedrock:us-east-1::foundation-model/anthropic.claude-fable-5-2 with an explicit deny in an identity-based policy\"}","session_id":"1129fa84-bf96-4b41-919d-e5454765b9cd"}"#;
    const CLAUDE_403_EXPIRED: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":403,"api_error":"provider_credentials","terminal_reason":"api_error","result":"AWS authentication failed · refresh your AWS credentials (SSO sign-in, access keys, API key or proxy token) and retry · if credentials are current, check AWS permissions and model access · API Error: 403 The security token included in the request is expired"}"#;
    const CLAUDE_404: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":404,"api_error":null,"terminal_reason":"api_error","result":"The model claude-fable-5 is not available on your bedrock deployment. Try --model to switch to claude-opus-5-6[1m], or ask your admin to enable this model."}"#;
    const CLAUDE_OK: &str = r#"{"type":"result","subtype":"success","is_error":false,"api_error_status":null,"result":"ok","session_id":"897f30bf-b428-48ea-b613-6fac8391720f"}"#;
    const CODEX_STARTED: &str =
        r#"{"type":"thread.started","thread_id":"01a2b41e-a0e1-7f50-b707-72999e79508c"}"#;
    const CODEX_MESSAGE: &str = r#"{"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":"ok","phase":"final_answer"}}"#;
    const CODEX_401_DENIED: &str = r#"{"type":"turn.failed","error":{"message":"unexpected status 401 Unauthorized: User: arn:aws:sts::111111111111:assumed-role/ExampleRole/example is not authorized to perform: bedrock:InvokeModel on resource: arn:aws:bedrock:us-east-1::foundation-model/openai.gpt-6.2-astra with an explicit deny in an identity-based policy, url: https://bedrock-runtime.us-east-1.amazonaws.com/openai/v1/responses"}}"#;
    const CODEX_403: &str = r#"{"type":"turn.failed","error":{"message":"unexpected status 403 Forbidden: {\"message\": \"User is not authorized to perform: bedrock:InvokeModel\"}, url: http://127.0.0.1:18723/responses"}}"#;
    const CODEX_404: &str = r#"{"type":"turn.failed","error":{"message":"unexpected status 404 Not Found: {\"message\": \"Model not found\"}, url: http://127.0.0.1:18821/responses"}}"#;
    const CODEX_429: &str = r#"{"type":"turn.failed","error":{"message":"exceeded retry limit, last status: 429 Too Many Requests. Try again later. If this keeps happening, check your provider's rate limits."}}"#;
    const CODEX_INVALID_MODEL: &str = r#"{"type":"turn.failed","error":{"message":"{\"error\":{\"message\":\"The provided model identifier is invalid.\",\"type\":\"invalid_request_error\",\"param\":null,\"code\":\"validation_error\"}}"}}"#;
    const CODEX_EXPIRED: &str = r#"{"type":"turn.failed","error":{"message":"unexpected status 403 Forbidden: {\"message\": \"The security token included in the request is expired\"}, url: http://127.0.0.1:18510/responses"}}"#;

    fn claude(line: &str) -> Option<Event> {
        parse(Harness::Claude, "claude-opus-5-6", line)
    }

    fn codex(line: &str) -> Option<Event> {
        parse(Harness::Codex, "global.openai.gpt-6.2-astra", line)
    }

    #[test]
    fn claude_signals() {
        assert_eq!(
            claude(CLAUDE_INIT),
            Some(Event::Started(
                "522082dc-7e05-420e-89d8-f2463baecd9e".into()
            ))
        );
        assert!(matches!(
            parse(Harness::Claude, "claude-fable-5", CLAUDE_INIT),
            Some(Event::Unavailable(m)) if m.contains("instead of claude-fable-5")
        ));
        assert!(
            matches!(claude(CLAUDE_RESTRICTED), Some(Event::Unavailable(m)) if m.contains("restricted"))
        );
        assert!(matches!(
            claude(CLAUDE_429_RETRY),
            Some(Event::Throttled(_))
        ));
        assert_eq!(
            claude(CLAUDE_403_RETRY),
            None,
            "a 403 retry may be credentials; wait for the result"
        );
        assert!(
            matches!(claude(CLAUDE_403_DENIED), Some(Event::Unavailable(m)) if m.contains("explicit deny"))
        );
        assert!(matches!(
            claude(CLAUDE_403_EXPIRED),
            Some(Event::Credentials(_))
        ));
        assert!(matches!(claude(CLAUDE_404), Some(Event::Unavailable(_))));
        assert_eq!(claude(CLAUDE_OK), Some(Event::Completed(Some("ok".into()))));
        assert_eq!(claude("not json"), None);
    }

    #[test]
    fn codex_signals() {
        assert_eq!(
            codex(CODEX_STARTED),
            Some(Event::Started(
                "01a2b41e-a0e1-7f50-b707-72999e79508c".into()
            ))
        );
        assert_eq!(
            codex(r#"{"type":"turn.started"}"#),
            Some(Event::PromptDelivered)
        );
        assert_eq!(codex(CODEX_MESSAGE), Some(Event::Message("ok".into())));
        assert_eq!(
            codex(r#"{"type":"turn.completed","usage":{}}"#),
            Some(Event::Completed(None))
        );
        assert!(matches!(codex(CODEX_403), Some(Event::Unavailable(_))));
        assert!(matches!(
            codex(CODEX_401_DENIED),
            Some(Event::Unavailable(_))
        ));
        assert!(matches!(codex(CODEX_404), Some(Event::Unavailable(_))));
        assert!(matches!(codex(CODEX_429), Some(Event::Throttled(_))));
        assert!(matches!(
            codex(CODEX_INVALID_MODEL),
            Some(Event::Unavailable(_))
        ));
        assert!(matches!(codex(CODEX_EXPIRED), Some(Event::Credentials(_))));
        assert!(matches!(
            codex(r#"{"type":"turn.failed","error":{"message":"stream disconnected"}}"#),
            Some(Event::Failed(_))
        ));
    }

    fn clis() -> Clis {
        Clis {
            claude: "claude".into(),
            codex: "codex".into(),
            byoa_profile: "owner".into(),
            claude_home: "/nonexistent".into(),
            credential_signs: Vec::new(),
        }
    }

    fn args(command: &Command) -> Vec<String> {
        command
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
    }

    fn hop(account: Account) -> Hop {
        Hop {
            model: "claude-fable-5-2".into(),
            account,
            effort: "xhigh".into(),
        }
    }

    #[test]
    fn claude_runs_pinned_with_only_its_tools_its_output_and_ask() {
        let hop = hop(Account::Byoa);
        let tools = [Tool::Read, Tool::Shell, Tool::Ask];
        let ask = AskServer {
            program: "/bin/worker".into(),
            args: vec!["mcp".into(), "--socket".into(), "/run/a.sock".into()],
            timeout: Duration::from_secs(1800),
        };
        let command = clis().command(&Run {
            harness: Harness::Claude,
            hop: &hop,
            tools: &tools,
            session: &Session::New("u-1".into()),
            repo: Path::new("/w/repo"),
            writable: &["/w/out".into()],
            output: Some(Path::new("/w/out/plan.json")),
            ask: Some(&ask),
        });
        let args = args(&command);
        assert_eq!(after(&args, "--model"), Some("claude-fable-5-2"));
        assert_eq!(after(&args, "--effort"), Some("xhigh"));
        assert_eq!(after(&args, "--aws-profile"), Some("owner"));
        assert_eq!(after(&args, "--session-id"), Some("u-1"));
        assert_eq!(after(&args, "--permission-mode"), Some("dontAsk"));
        assert_eq!(after(&args, "--tools"), Some("Bash,Glob,Grep,Read,Write"));
        assert_eq!(
            after(&args, "--allowedTools"),
            Some("Bash,Glob,Grep,Read,Edit(//w/out/plan.json),mcp__pipelines__ask")
        );
        assert_eq!(after(&args, "--add-dir"), Some("/w/out"));
        assert!(args.contains(&"--strict-mcp-config".to_owned()));
        let mcp: Value =
            serde_json::from_str(after(&args, "--mcp-config").unwrap_or("{}")).unwrap_or_default();
        assert_eq!(mcp["mcpServers"]["pipelines"]["args"][2], "/run/a.sock");
        assert!(!args.iter().any(|a| a.contains("dangerously")));
        assert_eq!(
            command.as_std().get_current_dir(),
            Some(Path::new("/w/repo"))
        );
    }

    /// What `command` does with the variable `name`.
    #[derive(Debug, PartialEq)]
    enum Env {
        Untouched,
        Removed,
        Set(String),
    }

    fn env(command: &Command, name: &str) -> Env {
        match command.as_std().get_envs().find(|(key, _)| *key == name) {
            None => Env::Untouched,
            Some((_, None)) => Env::Removed,
            Some((_, Some(value))) => Env::Set(value.to_string_lossy().into_owned()),
        }
    }

    #[test]
    fn agents_never_inherit_the_workers_aws_credentials() {
        let run = |harness, account| {
            clis().command(&Run {
                harness,
                hop: &hop(account),
                tools: &[],
                session: &Session::New("u-1".into()),
                repo: Path::new("/w"),
                writable: &[],
                output: None,
                ask: None,
            })
        };
        for harness in [Harness::Claude, Harness::Codex] {
            let shared = run(harness, Account::Shared);
            for name in super::WORKER_AWS_ENV {
                assert_eq!(
                    env(&shared, name),
                    Env::Removed,
                    "{harness:?} shared keeps {name}"
                );
            }
            let byoa = run(harness, Account::Byoa);
            assert_eq!(env(&byoa, "AWS_PROFILE"), Env::Set("owner".into()));
            for name in super::WORKER_AWS_ENV
                .iter()
                .filter(|n| **n != "AWS_PROFILE")
            {
                assert_eq!(
                    env(&byoa, name),
                    Env::Removed,
                    "{harness:?} byoa keeps {name}"
                );
            }
        }
    }

    #[test]
    fn claude_resumes_and_forks_and_uses_the_shared_account_by_default() {
        let hop = hop(Account::Shared);
        for (session, expected) in [
            (Session::Resume("u-1".into()), vec!["--resume", "u-1"]),
            (
                Session::Fork("u-1".into()),
                vec!["--resume", "u-1", "--fork-session"],
            ),
        ] {
            let args = args(&clis().command(&Run {
                harness: Harness::Claude,
                hop: &hop,
                tools: &[],
                session: &session,
                repo: Path::new("/w"),
                writable: &[],
                output: None,
                ask: None,
            }));
            assert!(
                args.windows(expected.len())
                    .any(|w| w == expected.as_slice()),
                "{args:?}"
            );
            assert!(!args.contains(&"--aws-profile".to_owned()));
            assert!(!args.contains(&"--mcp-config".to_owned()));
            assert_eq!(after(&args, "--tools"), Some(""));
        }
    }

    #[test]
    fn codex_runs_sandboxed_without_approvals_and_resumes_by_thread() {
        let hop = Hop {
            model: "global.openai.gpt-6.2-astra".into(),
            account: Account::Shared,
            effort: "xhigh".into(),
        };
        let run = |session: Session, tools: &[Tool]| {
            args(&clis().command(&Run {
                harness: Harness::Codex,
                hop: &hop,
                tools,
                session: &session,
                repo: Path::new("/w/repo"),
                writable: &["/w/out".into()],
                output: Some(Path::new("/w/out/critique.json")),
                ask: None,
            }))
        };
        let new = run(Session::New(String::new()), &[]);
        assert_eq!(&new[..2], ["exec", "--json"]);
        assert_eq!(after(&new, "-m"), Some("global.openai.gpt-6.2-astra"));
        assert_eq!(after(&new, "--effort"), Some("xhigh"));
        for setting in [
            "approval_policy=\"never\"",
            "sandbox_mode=\"workspace-write\"",
            "sandbox_workspace_write.writable_roots=[\"/w/out\"]",
            "sandbox_workspace_write.exclude_slash_tmp=true",
            "sandbox_workspace_write.network_access=false",
            "mcp_servers={}",
        ] {
            assert!(
                new.contains(&setting.to_owned()),
                "{setting} missing from {new:?}"
            );
        }
        assert_eq!(new.last().map(String::as_str), Some("-"));
        let byoa = Hop {
            account: Account::Byoa,
            ..hop.clone()
        };
        let owner = args(&clis().command(&Run {
            harness: Harness::Codex,
            hop: &byoa,
            tools: &[],
            session: &Session::New(String::new()),
            repo: Path::new("/w/repo"),
            writable: &[],
            output: None,
            ask: None,
        }));
        assert_eq!(&owner[..3], ["--aws-profile", "owner", "exec"]);
        let resumed = run(Session::Resume("t-1".into()), &[Tool::Read, Tool::Web]);
        assert_eq!(&resumed[..3], ["exec", "resume", "t-1"]);
        assert!(resumed.contains(&"sandbox_workspace_write.network_access=true".to_owned()));
        assert_eq!(
            &run(Session::Fork("t-1".into()), &[])[..3],
            ["exec", "fork", "t-1"]
        );
    }

    #[test]
    fn codex_gets_the_ask_server_with_a_long_tool_timeout() {
        let hop = hop(Account::Shared);
        let ask = AskServer {
            program: "/bin/worker".into(),
            args: vec!["mcp".into(), "--socket".into(), "/run/a.sock".into()],
            timeout: Duration::from_secs(1800),
        };
        let args = args(&clis().command(&Run {
            harness: Harness::Codex,
            hop: &hop,
            tools: &[],
            session: &Session::New(String::new()),
            repo: Path::new("/w"),
            writable: &[],
            output: None,
            ask: Some(&ask),
        }));
        assert!(args.contains(
            &"mcp_servers={pipelines={command=\"/bin/worker\",args=[\"mcp\", \"--socket\", \"/run/a.sock\"],tool_timeout_sec=1800,default_tools_approval_mode=\"approve\"}}".to_owned()
        ), "{args:?}");
    }

    #[test]
    fn finds_claude_sessions_in_any_project() -> std::io::Result<()> {
        let home = tempfile::tempdir()?;
        let clis = Clis {
            claude_home: home.path().into(),
            ..clis()
        };
        assert!(!clis.claude_session_exists("u-1"));
        std::fs::create_dir_all(home.path().join("projects/-w-repo"))?;
        std::fs::write(home.path().join("projects/-w-repo/u-1.jsonl"), "")?;
        assert!(clis.claude_session_exists("u-1"));
        assert!(!clis.claude_session_exists("u-2"));
        Ok(())
    }

    #[test]
    fn credential_failures_are_recognised_case_insensitively() {
        assert!(is_credential_failure("ExpiredTokenException: expired", &[]));
        assert!(!is_credential_failure("Run SIGN-IN to refresh", &[]));
        assert!(is_credential_failure(
            "Run SIGN-IN to refresh",
            &["sign-in".into()]
        ));
        assert!(!is_credential_failure(
            "is not authorized to perform: bedrock:InvokeModel with an explicit deny",
            &["sign-in".into()]
        ));
    }
}
