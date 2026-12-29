//! Running one agent to the end of its fallback chain.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use pipelines_protocol::job::Account;

use crate::agents::{Definition, Harness};
use crate::chain::{Chain, Throttle};
use crate::cli::{self, AskServer, Clis, Event, Session};
use crate::gate::Gate;
use crate::process::{self, Bounds, Ended, Line, Stop};

/// The prompt a session gets when an attempt is retried after the session already has the task.
pub const CONTINUE: &str = "Your previous attempt at this task was interrupted before it \
finished. Continue the task from where you left off.";

/// The file in a role's directory that holds its session generation.
const GENERATION_FILE: &str = "session-generation";

/// How many times one agent run may pause for failed credentials before it fails.
const CREDENTIAL_PAUSES: u32 = 3;

/// The namespace of claude session ids, which are version-5 UUIDs of `run_id/role`, with the
/// session's generation appended after the first.
const SESSION_NAMESPACE: uuid::Uuid =
    uuid::Uuid::from_u128(0x7f1e_5c4a_9b2d_4e8f_a613_0c5d_2b9e_8a71);

/// A role's own session in a run: stable, so the role's later jobs and asks resume it.
///
/// Claude takes the id from the worker, so it is derived from the run, the role and the
/// session's generation. Codex assigns its own thread id, which the worker keeps in `codex_file`
/// once codex reports it. A fresh-session angle starts the next generation ([`Self::rotate`]),
/// which every later job and ask of the role then resumes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnSession {
    /// The claude session id.
    pub claude_id: String,
    /// Where the codex thread id is kept.
    pub codex_file: PathBuf,
}

impl OwnSession {
    /// The session of `role` in `run_id`, whose files live in `role_dir`.
    #[must_use]
    pub fn new(run_id: &str, role: &str, role_dir: &Path) -> Self {
        let generation = Self::generation(role_dir);
        let (key, codex) = if generation == 0 {
            (format!("{run_id}/{role}"), "codex-session".to_owned())
        } else {
            (
                format!("{run_id}/{role}/{generation}"),
                format!("codex-session-{generation}"),
            )
        };
        Self {
            claude_id: uuid::Uuid::new_v5(&SESSION_NAMESPACE, key.as_bytes()).to_string(),
            codex_file: role_dir.join(codex),
        }
    }

    fn generation(role_dir: &Path) -> u32 {
        std::fs::read_to_string(role_dir.join(GENERATION_FILE))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
    }

    /// Starts the role's next session generation in `role_dir`.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the generation can't be written.
    pub fn rotate(role_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(role_dir)?;
        let next = Self::generation(role_dir) + 1;
        std::fs::write(role_dir.join(GENERATION_FILE), next.to_string())
    }

    /// Where the account a codex thread ran on is kept: a thread carries the model provider's
    /// encrypted reasoning, which only that account can read back.
    fn codex_account_file(&self) -> PathBuf {
        self.codex_file.with_extension("account")
    }

    /// Records the codex thread `id`, which ran on `account`.
    fn record_codex(&self, id: &str, account: Account) -> std::io::Result<()> {
        std::fs::write(&self.codex_file, id)?;
        std::fs::write(self.codex_account_file(), account_name(account))
    }

    /// The session's id if it already exists and can be resumed on `account`. A codex thread
    /// from before accounts were recorded ran on the shared account.
    #[must_use]
    pub fn resumable(&self, harness: Harness, clis: &Clis, account: Account) -> Option<String> {
        let id = self.existing(harness, clis)?;
        if harness == Harness::Codex {
            let ran_on = std::fs::read_to_string(self.codex_account_file())
                .unwrap_or_else(|_| account_name(Account::Shared).to_owned());
            if ran_on.trim() != account_name(account) {
                return None;
            }
        }
        Some(id)
    }

    /// The session's id if it already exists.
    #[must_use]
    pub fn existing(&self, harness: Harness, clis: &Clis) -> Option<String> {
        match harness {
            Harness::Codex => std::fs::read_to_string(&self.codex_file)
                .ok()
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty()),
            Harness::Claude => clis
                .claude_session_exists(&self.claude_id)
                .then(|| self.claude_id.clone()),
        }
    }
}

/// A fresh session id in place of a fork of `from`, for the `n`th attempt.
fn fork_id(from: &str, n: usize) -> String {
    uuid::Uuid::new_v5(&SESSION_NAMESPACE, format!("{from}/fresh/{n}").as_bytes()).to_string()
}

fn account_name(account: Account) -> &'static str {
    match account {
        Account::Shared => "shared",
        Account::Byoa => "byoa",
    }
}

/// Which session an agent run uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionPlan {
    /// The role's own session, created if it doesn't exist yet.
    Own(OwnSession),
    /// A copy of the session with this id, so a busy session is left alone.
    Fork(String),
}

/// One agent run.
#[derive(Clone, Debug)]
pub struct Request<'a> {
    /// The role's definition.
    pub definition: &'a Definition,
    /// The session.
    pub session: SessionPlan,
    /// The working tree.
    pub repo: &'a Path,
    /// Other directories the agent may write.
    pub writable: &'a [PathBuf],
    /// The output file, if the role writes one.
    pub output: Option<&'a Path>,
    /// The `ask` server, if the agent may ask.
    pub ask: Option<&'a AskServer>,
    /// The task.
    pub prompt: &'a str,
    /// Where transcripts go.
    pub logs: &'a Path,
    /// Transcript file name prefix.
    pub label: &'a str,
    /// When the run must stop.
    pub deadline: Instant,
    /// Stops the run.
    pub cancel: &'a CancellationToken,
}

/// One attempt of one hop, as recorded in the job's attempts artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Attempt {
    /// The hop's position in the chain.
    pub hop: usize,
    /// The model requested.
    pub model: String,
    /// `shared` or `byoa`.
    pub account: String,
    /// What happened.
    pub result: String,
    /// The CLI's exit code, if it exited with one.
    pub exit_code: Option<i32>,
    /// Throttle time waited after this attempt.
    pub waited_ms: u64,
    /// The stdout transcript.
    pub transcript: PathBuf,
}

/// A run that reached the end of its task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Success {
    /// The hop that ran it.
    pub hop: usize,
    /// The CLI's exit code.
    pub exit_code: Option<i32>,
    /// The agent's own summary.
    pub summary: Option<String>,
    /// The session it ran in.
    pub session: String,
}

/// How an agent run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// Every attempt, in order.
    pub attempts: Vec<Attempt>,
    /// The success, or why the run failed.
    pub result: Result<Success, String>,
}

/// Runs agents.
#[derive(Clone)]
pub struct Runner {
    /// The CLIs.
    pub clis: Clis,
    /// The throttle policy.
    pub throttle: Throttle,
    /// How long a stopped CLI gets between SIGTERM and SIGKILL.
    pub grace: Duration,
    /// The credentials gate.
    pub gate: Arc<Gate>,
}

/// What one attempt's output said.
#[derive(Default)]
struct Seen {
    started: Option<String>,
    delivered: bool,
    message: Option<String>,
    completed: bool,
    summary: Option<String>,
    unavailable: Option<String>,
    throttled: Option<String>,
    credentials: Option<String>,
    failed: Option<String>,
    /// The resumed session can't continue on this hop's account.
    foreign: Option<String>,
}

/// How one attempt ended.
enum Verdict {
    /// The task is done, with the agent's summary.
    Done(Option<String>),
    /// Cancelled or timed out.
    Stopped(&'static str),
    Credentials(String),
    Unavailable(String),
    Throttled(String),
    Failed(String),
    /// The session was made on another account; a fresh one can run.
    Foreign(String),
}

impl Seen {
    /// Takes in one line; `true` means stop the CLI now. Any failure whose message matches
    /// `signs` is a credentials failure.
    fn line(&mut self, harness: Harness, model: &str, signs: &[String], line: Line<'_>) -> bool {
        let text = match line {
            Line::Err(text) => {
                if cli::is_credential_failure(text, signs) {
                    self.credentials.get_or_insert_with(|| text.to_owned());
                }
                return false;
            }
            Line::Out(text) => text,
        };
        let event = match cli::parse(harness, model, text) {
            Some(Event::Unavailable(why) | Event::Throttled(why) | Event::Failed(why))
                if cli::is_credential_failure(&why, signs) =>
            {
                Some(Event::Credentials(why))
            }
            event => event,
        };
        match event {
            Some(Event::Started(id)) => {
                self.delivered |= harness != Harness::Codex;
                self.started = Some(id);
            }
            Some(Event::PromptDelivered) => self.delivered = true,
            Some(Event::Message(text)) => self.message = Some(text),
            Some(Event::Completed(summary)) => {
                self.completed = true;
                self.summary = summary;
            }
            Some(Event::Unavailable(why)) => {
                self.unavailable = Some(why);
                return true;
            }
            Some(Event::Throttled(why)) => {
                crate::poller::THROTTLES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.throttled = Some(why);
                return true;
            }
            Some(Event::Credentials(why)) => self.credentials = Some(why),
            Some(Event::Failed(why)) if cli::is_foreign_session(&why) => self.foreign = Some(why),
            Some(Event::Failed(why)) => self.failed = Some(why),
            None => {}
        }
        false
    }

    /// Decides how the attempt ended. Credential complaints count only when the run failed:
    /// claude logs one to stderr when it falls back to another credential source and succeeds.
    fn verdict(self, ended: Ended) -> Verdict {
        match ended.stop {
            Some(Stop::Cancelled) => return Verdict::Stopped("cancelled"),
            Some(Stop::TimedOut) => return Verdict::Stopped("timed out"),
            Some(Stop::Requested) | None => {}
        }
        if self.completed && ended.exit_code == Some(0) {
            return Verdict::Done(self.summary.or(self.message));
        }
        if let Some(why) = self.credentials {
            return Verdict::Credentials(why);
        }
        if let Some(why) = self.unavailable {
            return Verdict::Unavailable(why);
        }
        if let Some(why) = self.throttled {
            return Verdict::Throttled(why);
        }
        if let Some(why) = self.foreign {
            return Verdict::Foreign(why);
        }
        Verdict::Failed(self.failed.unwrap_or_else(|| match ended.exit_code {
            Some(code) => format!("the CLI exited with code {code}"),
            None => "the CLI was killed by a signal".into(),
        }))
    }
}

impl Runner {
    /// Runs `request` through its definition's chain.
    pub async fn run(&self, request: Request<'_>) -> Outcome {
        let definition = request.definition;
        let mut chain = Chain::new(definition.chain.len(), self.throttle);
        let mut attempts: Vec<Attempt> = Vec::new();
        let mut delivered = false;
        let mut current: Option<String> = None;
        let mut pauses = 0;
        // Set once a resumed session turned out to belong to another account.
        let mut fresh = false;
        let result = loop {
            let account = definition.chain[chain.hop()].account;
            let session = self.session(&request, current.as_ref(), account, fresh, attempts.len());
            if matches!(session, Session::New(_)) {
                // A new session has nothing yet: it gets the whole task.
                delivered = false;
            }
            let prompt = if delivered { CONTINUE } else { request.prompt };
            let (mut attempt, seen, ended) = match self
                .attempt(&request, chain.hop(), &session, prompt, attempts.len())
                .await
            {
                Ok(tried) => tried,
                Err(why) => break Err(why),
            };
            delivered |= seen.delivered;
            if let Some(id) = &seen.started {
                current = Some(id.clone());
                if let (SessionPlan::Own(own), Harness::Codex) =
                    (&request.session, definition.harness)
                    && let Err(error) = own.record_codex(id, account)
                {
                    tracing::error!(%error, "could not record the codex session");
                }
            }
            let verdict = seen.verdict(ended);
            let (result, next) = match verdict {
                Verdict::Done(summary) => {
                    attempt.result = "completed".into();
                    attempts.push(attempt);
                    break Ok(Success {
                        hop: chain.hop(),
                        exit_code: ended.exit_code,
                        summary,
                        session: current.unwrap_or_default(),
                    });
                }
                Verdict::Stopped(why) => (why.to_owned(), Err(format!("the agent was {why}"))),
                Verdict::Foreign(why) if !fresh => {
                    fresh = true;
                    current = None;
                    (
                        format!("foreign session, starting a fresh one: {why}"),
                        Ok(Some(Duration::ZERO)),
                    )
                }
                Verdict::Failed(why) | Verdict::Foreign(why) => {
                    (format!("failed: {why}"), Err(why))
                }
                Verdict::Credentials(why) => {
                    pauses += 1;
                    let next = if pauses > CREDENTIAL_PAUSES {
                        Err(format!("credentials kept failing: {why}"))
                    } else {
                        self.gate.close(&why);
                        Ok(None)
                    };
                    (format!("credentials: {why}"), next)
                }
                Verdict::Unavailable(why) => {
                    let next = if chain.unavailable() {
                        Ok(Some(Duration::ZERO))
                    } else {
                        Err(format!("no model in the chain is available; last: {why}"))
                    };
                    (format!("unavailable: {why}"), next)
                }
                Verdict::Throttled(why) => {
                    let next = chain
                        .throttled()
                        .map(Some)
                        .ok_or_else(|| format!("throttled past the retry budget: {why}"));
                    (format!("throttled: {why}"), next)
                }
            };
            attempt.result = result;
            if let Ok(Some(wait)) = next {
                attempt.waited_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
            }
            attempts.push(attempt);
            let resumed = match next {
                Err(why) => break Err(why),
                Ok(None) => self.wait(self.gate.opened(), &request).await,
                Ok(Some(wait)) => self.wait(tokio::time::sleep(wait), &request).await,
            };
            if !resumed {
                break Err("the agent was stopped while waiting to retry".into());
            }
        };
        Outcome { attempts, result }
    }

    /// The session of the next attempt: the one this run started, else the request's (resumed
    /// only on the account it ran on), and a new one once a resumed session proved foreign.
    fn session(
        &self,
        request: &Request<'_>,
        current: Option<&String>,
        account: Account,
        fresh: bool,
        n: usize,
    ) -> Session {
        match (&request.session, current) {
            (_, Some(id)) if !fresh => Session::Resume(id.clone()),
            (SessionPlan::Fork(from), None) if !fresh => Session::Fork(from.clone()),
            (SessionPlan::Own(own), None) if !fresh => {
                match own.resumable(request.definition.harness, &self.clis, account) {
                    Some(id) => Session::Resume(id),
                    None => Session::New(own.claude_id.clone()),
                }
            }
            (SessionPlan::Own(own), _) => Session::New(own.claude_id.clone()),
            (SessionPlan::Fork(from), _) => Session::New(fork_id(from, n)),
        }
    }

    /// Runs one attempt of hop `hop_index`.
    async fn attempt(
        &self,
        request: &Request<'_>,
        hop_index: usize,
        session: &Session,
        prompt: &str,
        number: usize,
    ) -> Result<(Attempt, Seen, Ended), String> {
        let definition = request.definition;
        let hop = &definition.chain[hop_index];
        let command = self.clis.command(&cli::Run {
            harness: definition.harness,
            hop,
            tools: &definition.tools,
            session,
            repo: request.repo,
            writable: request.writable,
            output: request.output,
            ask: request.ask,
        });
        let transcript = request
            .logs
            .join(format!("{}-{number}.jsonl", request.label));
        let mut seen = Seen::default();
        let bounds = Bounds {
            cancel: request.cancel,
            deadline: request.deadline,
            grace: self.grace,
        };
        let ended = process::run(
            command,
            prompt.as_bytes().to_vec(),
            &transcript,
            &bounds,
            |line| {
                seen.line(
                    definition.harness,
                    &hop.model,
                    &self.clis.credential_signs,
                    line,
                )
            },
        )
        .await
        .map_err(|error| format!("could not run the CLI: {error}"))?;
        let attempt = Attempt {
            hop: hop_index,
            model: hop.model.clone(),
            account: format!("{:?}", hop.account).to_lowercase(),
            result: String::new(),
            exit_code: ended.exit_code,
            waited_ms: 0,
            transcript,
        };
        Ok((attempt, seen, ended))
    }

    /// Waits for `until`, unless the request is cancelled or its deadline passes first.
    async fn wait(
        &self,
        until: impl std::future::Future<Output = ()>,
        request: &Request<'_>,
    ) -> bool {
        tokio::select! {
            () = until => true,
            () = request.cancel.cancelled() => false,
            () = tokio::time::sleep_until(request.deadline) => false,
        }
    }
}
