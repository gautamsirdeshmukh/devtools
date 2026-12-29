//! Running one desktop job, from checkout to result.
//!
//! The job's `Measured` facts come from this code, never from the agent: the commit is `HEAD`
//! after the agent exits, the diff is measured against the job's base, the exit code is the
//! CLI's, and the hop is the one that completed. The agent's summary is only its claim.
//!
//! A job's angle changes how it runs: `other-model-family` runs the role on its alternate
//! definition, and `fresh-session` starts the role's next session instead of resuming. An
//! arbiter job runs on the definition of the role that raised the item, with the arbiter skill, and
//! a shorten job on the definition of the role that wrote the faces, with the shorten skill.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pipelines_protocol::ask::{AskAnswer, AskRequest};
use pipelines_protocol::inputs::{Angle, RoleInput, Workspace};
use pipelines_protocol::job::{Artifact, Hop, Job, JobResult, Measured, Outcome};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::agent::{Attempt, OwnSession, Request, Runner, SessionPlan};
use crate::agents::{ARBITER_SKILL, Agents, Definition, SHORTEN_SKILL, Tool};
use crate::ask::{self, Asker};
use crate::aws::{AwsError, BoxFut, RunLog, Store};
use crate::cli::AskServer;
use crate::git::Git;
use crate::output::{self, Contract, OutputKind};

/// The longest claim a result carries, so a result stays far below the 1 MB callback limit.
pub const MAX_CLAIM_BYTES: usize = 32 * 1024;

/// The longest the agent gets to fix an invalid output file.
const REPAIR_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Where the bot token is.
#[derive(Clone, Debug)]
pub enum BotToken {
    /// A file holding only the token.
    File(PathBuf),
    /// A Secrets Manager secret whose string value is the token.
    Secret {
        /// The client.
        client: aws_sdk_secretsmanager::Client,
        /// The secret's ARN.
        arn: String,
    },
}

impl BotToken {
    /// Reads the token.
    ///
    /// # Errors
    ///
    /// Returns why the token can't be read.
    pub async fn read(&self) -> Result<String, AwsError> {
        let token = match self {
            Self::File(path) => tokio::fs::read_to_string(path)
                .await
                .map_err(|e| AwsError::Other(format!("{}: {e}", path.display())))?,
            Self::Secret { client, arn } => client
                .get_secret_value()
                .secret_id(arn)
                .send()
                .await
                .map_err(|e| crate::aws::classify(&e))?
                .secret_string
                .ok_or_else(|| AwsError::Other(format!("{arn} has no string value")))?,
        };
        Ok(token.trim().to_owned())
    }
}

/// Paths and limits.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Where each run's role directories live.
    pub work_root: PathBuf,
    /// Where job sockets live; kept short, since socket paths are limited to about 100 bytes.
    pub socket_dir: PathBuf,
    /// The program agents run as their `ask` MCP server: this worker's own executable.
    pub mcp_program: PathBuf,
    /// The longest one ask may take.
    pub ask_timeout: Duration,
    /// How long an untouched run directory is kept.
    pub retain: Duration,
}

/// The services a worker uses.
pub struct Services {
    /// Checkouts and pushes.
    pub git: Arc<dyn Git>,
    /// Artifact storage.
    pub store: Arc<dyn Store>,
    /// The run record.
    pub runlog: Arc<dyn RunLog>,
}

/// The worker's shared state.
pub struct Worker {
    /// Role definitions.
    pub agents: Agents,
    /// Runs agents.
    pub runner: Runner,
    /// Checkouts and pushes.
    pub git: Arc<dyn Git>,
    /// Artifact storage.
    pub store: Arc<dyn Store>,
    /// The run record.
    pub runlog: Arc<dyn RunLog>,
    /// The bot token.
    pub token: BotToken,
    /// Paths and limits.
    pub settings: Settings,
    busy: Mutex<HashSet<(String, String)>>,
}

/// A job that passed its checks.
struct Accepted {
    /// The definition the job runs on, after its angle.
    definition: Definition,
    /// The skill it runs.
    skill: String,
    input: RoleInput,
    contract: Contract,
    deadline: Instant,
}

/// A job's checkout.
struct Checkout {
    dirs: Dirs,
    token: String,
    /// Where the fork's branch pointed at checkout.
    tip: Option<String>,
}

/// A role session in use; released on drop.
pub(crate) struct Claim<'a> {
    worker: &'a Worker,
    key: (String, String),
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Ok(mut busy) = self.worker.busy.lock() {
            busy.remove(&self.key);
        }
    }
}

/// An [`Artifact`] for `bytes` stored at `uri`.
#[must_use]
pub fn artifact(name: String, bytes: &[u8], uri: String) -> Artifact {
    let sha256 = Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
    Artifact {
        name,
        uri,
        sha256,
        bytes: bytes.len() as u64,
    }
}

/// Whether `name` is safe as one path segment.
fn safe(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// Cuts `text` to at most `max` bytes on a character boundary.
fn truncate(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// What a job has measured and stored so far, kept when it fails part way.
#[derive(Default)]
struct Report {
    /// This execution of the job, in its artifacts' keys, so no later execution of the same step
    /// (a resend, a redrive's new attempt) overwrites what this one stored.
    instance: String,
    measured: Measured,
    claim: Option<String>,
    artifacts: Vec<Artifact>,
}

impl Worker {
    /// A worker.
    #[must_use]
    pub fn new(
        agents: Agents,
        runner: Runner,
        services: Services,
        token: BotToken,
        settings: Settings,
    ) -> Self {
        let Services { git, store, runlog } = services;
        Self {
            agents,
            runner,
            git,
            store,
            runlog,
            token,
            settings,
            busy: Mutex::default(),
        }
    }

    /// The session a job runs in: its role's, or for a step scoped to a unit of an epic (an
    /// epic's per-unit critiques, `critique-<n>-<unit>` and `dialogue-<n>-<unit>`) its role's for
    /// that unit, so an epic's units are critiqued side by side, not one after another through
    /// one session. Resends of a step keep its session.
    #[must_use]
    pub fn session_key(job: &Job) -> String {
        match session_scope(&job.step) {
            Some(scope) => format!("{}.{scope}", job.role),
            None => job.role.clone(),
        }
    }

    /// The directory of `role` in `run_id`: its checkout, session and logs.
    #[must_use]
    pub fn role_dir(&self, run_id: &str, role: &str) -> PathBuf {
        self.settings.work_root.join(run_id).join(role)
    }

    /// Removes run directories untouched for [`Settings::retain`], except runs with a job or
    /// ask in progress. Returns how many it removed.
    pub fn sweep(&self) -> usize {
        let Ok(runs) = std::fs::read_dir(&self.settings.work_root) else {
            return 0;
        };
        let busy: HashSet<String> = self
            .busy
            .lock()
            .map(|busy| busy.iter().map(|(run, _)| run.clone()).collect())
            .unwrap_or_default();
        let touched = |path: &Path| {
            let own = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            let roles = std::fs::read_dir(path).into_iter().flatten().flatten();
            roles
                .filter_map(|role| role.metadata().and_then(|m| m.modified()).ok())
                .chain(own)
                .max()
        };
        let mut removed = 0;
        for run in runs.flatten() {
            let path = run.path();
            let name = run.file_name().to_string_lossy().into_owned();
            let stale = touched(&path)
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age > self.settings.retain);
            if path.is_dir()
                && stale
                && !busy.contains(&name)
                && std::fs::remove_dir_all(&path).is_ok()
            {
                removed += 1;
            }
        }
        removed
    }

    /// Marks the session of `role` in `run_id` in use, unless it already is.
    pub(crate) fn claim(&self, run_id: &str, role: &str) -> Option<Claim<'_>> {
        let key = (run_id.to_owned(), role.to_owned());
        let mut busy = self.busy.lock().ok()?;
        busy.insert(key.clone())
            .then(|| Claim { worker: self, key })
    }

    /// Runs `job` and reports what happened. Never fails: every failure is a
    /// [`Outcome::Failed`] result with whatever was measured before it.
    pub async fn run_job(self: &Arc<Self>, job: &Job, cancel: &CancellationToken) -> JobResult {
        let mut report = Report {
            instance: format!(
                "{:x}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_micros())
            ),
            ..Report::default()
        };
        let outcome = match self.execute(job, cancel, &mut report).await {
            Ok(()) => Outcome::Completed,
            Err(reason) => Outcome::Failed { reason },
        };
        JobResult {
            outcome,
            measured: report.measured,
            claim: report.claim.map(|claim| truncate(claim, MAX_CLAIM_BYTES)),
            artifacts: report.artifacts,
        }
    }

    /// Checks that `job` can run on the desktop.
    fn accept(&self, job: &Job) -> Result<Accepted, String> {
        for (what, name) in [
            ("run_id", &job.run_id),
            ("step", &job.step),
            ("role", &job.role),
        ] {
            if !safe(name) {
                return Err(format!(
                    "{what} {name:?} must be letters, digits, '-', '_' or '.'"
                ));
            }
        }
        let definition = self
            .agents
            .get(&job.role)
            .ok_or_else(|| format!("no agent definition for role {}", job.role))?;
        let input: RoleInput = serde_json::from_value(job.input.clone())
            .map_err(|e| format!("invalid role input: {e}"))?;
        let contract =
            output::contract(&input).ok_or("this role input doesn't run on the desktop")?;
        let definition = match input.angle() {
            Some(Angle::OtherModelFamily { .. }) => definition.on_other_family()?,
            _ => definition.clone(),
        };
        let skill = match input {
            RoleInput::Arbiter { .. } => ARBITER_SKILL.to_owned(),
            RoleInput::Shorten { .. } => SHORTEN_SKILL.to_owned(),
            _ => definition.skill.clone(),
        };
        let limits = job.limits.validate().map_err(|e| e.to_string())?;
        let budget = Duration::from_secs(limits.timeout_secs.min(definition.timeout_secs));
        let deadline = Instant::now() + budget - (budget / 10).min(Duration::from_secs(60));
        Ok(Accepted {
            definition,
            skill,
            input,
            contract,
            deadline,
        })
    }

    async fn execute(
        self: &Arc<Self>,
        job: &Job,
        cancel: &CancellationToken,
        report: &mut Report,
    ) -> Result<(), String> {
        let accepted = self.accept(job)?;
        let Accepted {
            definition,
            skill,
            input,
            contract,
            deadline,
        } = &accepted;
        let deadline = *deadline;
        let _claim = loop {
            if let Some(claim) = self.claim(&job.run_id, &Self::session_key(job)) {
                break claim;
            }
            tokio::select! {
                () = cancel.cancelled() => return Err("cancelled while the role's session was busy".into()),
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        };
        let checkout = self.checkout(job, input).await?;
        let dirs = &checkout.dirs;
        let output = Some((dirs.out.join(contract.output.file), contract.output.clone()));
        let inputs = self.download_inputs(&job.input, &dirs.inputs).await?;
        let prompt = self.prompt(job, input, skill, dirs, &inputs, output.as_ref(), contract)?;
        let verdict = if contract.verdict_first {
            output.clone()
        } else {
            None
        };
        let (asker, ask_server, _stop_asks) =
            self.start_asks(job, verdict, dirs, deadline, cancel)?;

        let key = Self::session_key(job);
        let role_dir = self.role_dir(&job.run_id, &key);
        if matches!(input.angle(), Some(Angle::FreshSession { .. })) {
            OwnSession::rotate(&role_dir)
                .map_err(|e| format!("could not start a fresh session: {e}"))?;
        }
        let writable = [dirs.out.clone(), dirs.cache.clone(), dirs.tmp.clone()];
        let request = Request {
            definition,
            session: SessionPlan::Own(OwnSession::new(&job.run_id, &key, &role_dir)),
            repo: &dirs.repo,
            writable: &writable,
            output: output.as_ref().map(|(path, _)| path.as_path()),
            ask: definition.has(Tool::Ask).then_some(&ask_server),
            prompt: &prompt,
            logs: &dirs.logs,
            label: "job",
            deadline,
            cancel,
        };
        let outcome = self.runner.run(request.clone()).await;
        let mut attempts = outcome.attempts;
        report.measured.exit_code = attempts.last().and_then(|a| a.exit_code);
        let finished = async {
            let success = outcome.result?;
            let hop = &definition.chain[success.hop];
            report.measured.hop = Some(Hop {
                model: hop.model.clone(),
                account: hop.account,
            });
            report.claim = success.summary;
            if let Some((path, kind)) = &output {
                let bytes = self
                    .checked_output(&request, success.hop, path, kind, dirs, &mut attempts)
                    .await?;
                let derived = kind
                    .derived(&bytes)
                    .map_err(|e| format!("could not split the output: {e}"))?;
                report.artifacts.push(
                    self.put(job, &report.instance, kind.file.to_owned(), bytes)
                        .await?,
                );
                for (name, bytes) in derived {
                    let stored = self.put(job, &report.instance, name, bytes).await?;
                    report.artifacts.push(stored);
                }
            }
            self.finish_git(
                job,
                input,
                &checkout,
                contract.writes_code,
                &mut report.measured,
            )
            .await
        }
        .await;
        self.store_attempts(job, &attempts, report).await;
        if let Ok(mut asks) = asker.artifacts.lock() {
            report.artifacts.append(&mut asks);
        }
        finished
    }

    /// Prepares the role's directories and checks out the job's code.
    async fn checkout(&self, job: &Job, input: &RoleInput) -> Result<Checkout, String> {
        let role_dir = self.role_dir(&job.run_id, &Self::session_key(job));
        let dirs = Dirs::new(&role_dir);
        dirs.prepare()
            .map_err(|e| format!("could not prepare {}: {e}", role_dir.display()))?;
        let token = self
            .token
            .read()
            .await
            .map_err(|e| self.aws_failure("read the bot token", &e))?;
        let tip = self
            .git
            .checkout(workspace(input)?, &dirs.repo, &token)
            .await?;
        Ok(Checkout { dirs, token, tip })
    }

    /// Starts the job's ask socket. Asks stop when the returned guard drops.
    fn start_asks(
        self: &Arc<Self>,
        job: &Job,
        verdict_first: Option<(PathBuf, OutputKind)>,
        dirs: &Dirs,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<(Arc<Asker>, AskServer, DropGuard), String> {
        let asker = Arc::new(Asker {
            run_id: job.run_id.clone(),
            step: job.step.clone(),
            role: job.role.clone(),
            verdict_first,
            logs: dirs.logs.clone(),
            deadline,
            cancel: cancel.clone(),
            artifacts: Mutex::default(),
        });
        let socket = self.socket_path(job);
        let stop = CancellationToken::new();
        let guard = stop.clone().drop_guard();
        let handler: ask::Handler = {
            let worker = Arc::clone(self);
            let asker = Arc::clone(&asker);
            Arc::new(move |request: AskRequest| -> BoxFut<'static, AskAnswer> {
                let worker = Arc::clone(&worker);
                let asker = Arc::clone(&asker);
                Box::pin(async move { worker.ask(&asker, request).await })
            })
        };
        ask::listen(&socket, handler, stop)
            .map_err(|e| format!("could not listen on {}: {e}", socket.display()))?;
        let server = AskServer {
            program: self.settings.mcp_program.clone(),
            args: vec![
                "mcp".into(),
                "--socket".into(),
                socket.display().to_string(),
            ],
            timeout: self.settings.ask_timeout,
        };
        Ok((asker, server, guard))
    }

    /// Reads the output file, giving the agent one bounded chance, in its session and from the
    /// hop that completed, to fix an invalid one. A malformed file is usually a formatting slip
    /// that the session can fix in a minute, where failing would make the orchestrator rerun the
    /// whole job; a second invalid file fails the job, so there is no loop.
    async fn checked_output(
        &self,
        request: &Request<'_>,
        hop: usize,
        path: &Path,
        kind: &OutputKind,
        dirs: &Dirs,
        attempts: &mut Vec<Attempt>,
    ) -> Result<Vec<u8>, String> {
        let problem = match read_valid(path, kind) {
            Ok(bytes) => return Ok(bytes),
            Err(problem) => problem,
        };
        let before = self.git.head(&dirs.repo).await?;
        let repair = format!(
            "Your output file {} is invalid: {problem}. Rewrite only that file so it validates \
             against the JSON Schema at {}. Change nothing else.",
            path.display(),
            dirs.schemas.join(&kind.schema).display()
        );
        let mut from_hop = request.definition.clone();
        from_hop.chain.drain(..hop);
        let repaired = self
            .runner
            .run(Request {
                definition: &from_hop,
                prompt: &repair,
                label: "repair",
                deadline: request.deadline.min(Instant::now() + REPAIR_TIMEOUT),
                ..request.clone()
            })
            .await;
        attempts.extend(repaired.attempts);
        repaired
            .result
            .map_err(|why| format!("invalid output ({problem}); the repair failed: {why}"))?;
        if self.git.head(&dirs.repo).await? != before {
            return Err("the output repair changed the code".to_owned());
        }
        read_valid(path, kind).map_err(|again| format!("invalid output after one repair: {again}"))
    }

    /// Measures the commit and diff, and pushes a code role's commits.
    async fn finish_git(
        &self,
        job: &Job,
        input: &RoleInput,
        checkout: &Checkout,
        writes_code: bool,
        measured: &mut Measured,
    ) -> Result<(), String> {
        let workspace = workspace(input)?;
        let repo = &checkout.dirs.repo;
        if writes_code {
            let message = format!("{}: {} work left uncommitted", job.step, job.role);
            self.git.commit_all(repo, &message).await?;
        }
        let head = self.git.head(repo).await?;
        measured.commit = Some(head.clone());
        measured.diff = Some(self.git.diff(repo, &workspace.base).await?);
        if head == workspace.head {
            return Ok(());
        }
        if !writes_code {
            return Err(format!(
                "{} must not commit, but moved HEAD to {head}",
                job.role
            ));
        }
        self.git
            .push(workspace, repo, &checkout.token, checkout.tip.as_deref())
            .await
    }

    /// Uploads every attempt's transcript and the attempts list. Upload failures are logged,
    /// not fatal: they must not hide the job's own outcome.
    async fn store_attempts(&self, job: &Job, attempts: &[Attempt], report: &mut Report) {
        for attempt in attempts {
            let Ok(bytes) = tokio::fs::read(&attempt.transcript).await else {
                continue;
            };
            let name = attempt
                .transcript
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            match self
                .put(job, &report.instance, format!("transcript-{name}"), bytes)
                .await
            {
                Ok(stored) => report.artifacts.push(stored),
                Err(error) => tracing::error!(%error, "could not store a transcript"),
            }
        }
        let Ok(bytes) = serde_json::to_vec_pretty(attempts) else {
            return;
        };
        match self
            .put(job, &report.instance, "attempts.json".into(), bytes)
            .await
        {
            Ok(stored) => report.artifacts.push(stored),
            Err(error) => tracing::error!(%error, "could not store the attempts"),
        }
    }

    async fn put(
        &self,
        job: &Job,
        instance: &str,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<Artifact, String> {
        let key = format!(
            "runs/{}/{}/{}/{instance}/{name}",
            job.run_id, job.step, job.role
        );
        let uri = self
            .store
            .put(&key, bytes.clone())
            .await
            .map_err(|e| self.aws_failure("store an artifact", &e))?;
        Ok(artifact(name, &bytes, uri))
    }

    /// Describes an AWS failure, closing the credentials gate when credentials caused it.
    fn aws_failure(&self, doing: &str, error: &AwsError) -> String {
        if let AwsError::Credentials(why) = error {
            self.runner.gate.close(why);
        }
        format!("could not {doing}: {error}")
    }

    /// Downloads every `s3://` artifact the input names into `dir`, returning each URI and its
    /// local path.
    async fn download_inputs(
        &self,
        input: &Value,
        dir: &Path,
    ) -> Result<Vec<(String, PathBuf)>, String> {
        fn collect<'a>(value: &'a Value, uris: &mut Vec<&'a str>) {
            match value {
                Value::String(s) if s.starts_with("s3://") => uris.push(s),
                Value::Array(items) => items.iter().for_each(|v| collect(v, uris)),
                Value::Object(map) => map.values().for_each(|v| collect(v, uris)),
                _ => {}
            }
        }
        let mut uris = Vec::new();
        collect(input, &mut uris);
        uris.dedup();
        let mut local = Vec::new();
        for (index, uri) in uris.into_iter().enumerate() {
            let bytes = self
                .store
                .get(uri)
                .await
                .map_err(|e| self.aws_failure(&format!("download {uri}"), &e))?;
            let name = uri
                .rsplit('/')
                .next()
                .filter(|n| safe(n))
                .unwrap_or("artifact");
            let path = dir.join(format!("{index}-{name}"));
            tokio::fs::write(&path, bytes)
                .await
                .map_err(|e| e.to_string())?;
            local.push((uri.to_owned(), path));
        }
        Ok(local)
    }

    fn socket_path(&self, job: &Job) -> PathBuf {
        let digest = Sha256::digest(format!("{}/{}/{}", job.run_id, job.step, job.role).as_bytes());
        let name = digest.iter().take(8).fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
        self.settings.socket_dir.join(format!("{name}.sock"))
    }

    #[allow(clippy::too_many_arguments)] // reason: one call site, every argument distinct
    fn prompt(
        &self,
        job: &Job,
        input: &RoleInput,
        skill: &str,
        dirs: &Dirs,
        inputs: &[(String, PathBuf)],
        output: Option<&(PathBuf, OutputKind)>,
        contract: &Contract,
    ) -> Result<String, String> {
        let skill_name = skill;
        let skill = self
            .agents
            .skill_text(skill_name)
            .map_err(|e| format!("could not read the skill {skill_name}: {e}"))?;
        let workspace = workspace(input)?;
        let input_json = serde_json::to_string_pretty(input).map_err(|e| e.to_string())?;
        let mut prompt = format!(
            "{skill}\n\n---\n\n# This job\n\n- Run `{}`, step `{}`, role `{}`.\n- The working tree \
             `{}` is a checkout of `{}` on branch `{}`. The change is measured against `{}`.\n",
            job.run_id,
            job.step,
            job.role,
            dirs.repo.display(),
            workspace.head,
            workspace.branch,
            workspace.base,
        );
        prompt.push_str(if contract.writes_code {
            "- Commit your work to this branch as you go. Don't push: the worker pushes your commits.\n"
        } else {
            "- Don't commit: this role doesn't change the code.\n"
        });
        let _ = write!(prompt, "\n## Input\n\n```json\n{input_json}\n```\n");
        if !inputs.is_empty() {
            prompt.push_str("\nThe artifacts the input names are downloaded:\n\n");
            for (uri, path) in inputs {
                let _ = writeln!(prompt, "- `{uri}` is `{}`", path.display());
            }
        }
        prompt.push_str("\n## Output\n\n");
        match output {
            Some((path, kind)) => {
                let _ = writeln!(
                    prompt,
                    "Write your output as JSON to `{}`. It must validate against the JSON Schema at `{}`.",
                    path.display(),
                    dirs.schemas.join(&kind.schema).display()
                );
            }
            None => prompt.push_str("This role's output is its commits.\n"),
        }
        let others: Vec<_> = self.agents.roles().filter(|r| *r != job.role).collect();
        let _ = write!(
            prompt,
            "\n## Asking other roles\n\nThe `ask` tool asks another role of this run a question: {}.\n",
            others.join(", ")
        );
        if contract.verdict_first {
            prompt.push_str(
                "Write your own verdict file first; until it is valid, `ask` is refused.\n",
            );
        }
        Ok(prompt)
    }
}

/// The workspace of a desktop role's input.
fn workspace(input: &RoleInput) -> Result<&Workspace, String> {
    input
        .workspace()
        .ok_or_else(|| "this role input has no workspace".to_owned())
}

fn read_valid(path: &Path, kind: &OutputKind) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("could not read it: {e}"))?;
    kind.validate(&bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// A role's directories.
struct Dirs {
    repo: PathBuf,
    out: PathBuf,
    inputs: PathBuf,
    logs: PathBuf,
    schemas: PathBuf,
    cache: PathBuf,
    tmp: PathBuf,
}

impl Dirs {
    fn new(role_dir: &Path) -> Self {
        Self {
            repo: role_dir.join("repo"),
            out: role_dir.join("out"),
            inputs: role_dir.join("inputs"),
            logs: role_dir.join("logs"),
            schemas: role_dir.join("schemas"),
            cache: role_dir.join("cache"),
            tmp: role_dir.join("tmp"),
        }
    }

    /// Empties the per-job directories, keeps the caches, and writes the protocol schemas.
    fn prepare(&self) -> std::io::Result<()> {
        for dir in [&self.out, &self.inputs, &self.logs, &self.schemas] {
            if dir.exists() {
                std::fs::remove_dir_all(dir)?;
            }
            std::fs::create_dir_all(dir)?;
        }
        std::fs::create_dir_all(&self.cache)?;
        std::fs::create_dir_all(&self.tmp)?;
        for (name, schema) in pipelines_protocol::schemas() {
            std::fs::write(self.schemas.join(name), serde_json::to_vec_pretty(&schema)?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_must_be_single_safe_segments() {
        assert!(safe("0193b1c2-7d4e-7a00-9f00-123456789abc"));
        assert!(safe("review-round-2"));
        assert!(safe("plan-critic_correctness.v1"));
        for bad in ["", ".", "..", "a/b", "../x", "a b", "a\u{e9}"] {
            assert!(!safe(bad), "{bad:?}");
        }
    }

    #[test]
    fn claims_are_truncated_on_a_character_boundary() {
        assert_eq!(truncate("héllo".into(), 2), "h");
        assert_eq!(truncate("héllo".into(), 3), "hé");
        assert_eq!(truncate("short".into(), 64), "short");
    }

    #[test]
    fn artifacts_carry_the_sha256_and_size() {
        let stored = artifact("plan.json".into(), b"abc", "s3://b/k".into());
        assert_eq!(
            stored.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(stored.bytes, 3);
    }
}

/// The unit a step is scoped to: what follows its round in `<name>-<round>-<unit>`, without a
/// resend suffix (`-resend-<n>`). `None` for an unscoped step such as `plan-1` or `review-draft-2`.
#[must_use]
pub fn session_scope(step: &str) -> Option<String> {
    let step = match step.rsplit_once("-resend-") {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => step,
    };
    let parts: Vec<&str> = step.split('-').collect();
    let round = parts
        .iter()
        .position(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))?;
    (round + 1 < parts.len()).then(|| parts[round + 1..].join("-"))
}

#[cfg(test)]
mod session_tests {
    use super::session_scope;

    #[test]
    fn per_unit_steps_have_their_own_session_and_resends_keep_it() {
        for (step, scope) in [
            ("plan-1", None),
            ("critique-1", None),
            ("review-draft-2", None),
            ("round-3", None),
            (
                "critique-1-acp-cancel-pending-approval",
                Some("acp-cancel-pending-approval"),
            ),
            (
                "dialogue-1-acp-cancel-pending-approval",
                Some("acp-cancel-pending-approval"),
            ),
            ("critique-2-u-3", Some("u-3")),
            ("critique-1-acp-steering-resend-2", Some("acp-steering")),
            ("plan-1-resend-3", None),
        ] {
            assert_eq!(session_scope(step).as_deref(), scope, "{step}");
        }
    }
}
