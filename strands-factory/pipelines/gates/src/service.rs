//! The checks runtime: the `AgentCore` Runtime HTTP contract around [`runner::run`].
//!
//! `POST /invocations` takes a [`JobEnvelope`] whose input is a [`RoleInput::Gates`], answers at
//! once, and queues the job; jobs run one at a time. From acceptance until its callback is
//! completed a job is heartbeated, and `/ping` reports `HealthyBusy`, so `AgentCore` keeps the
//! session. The callback is completed with a [`JobResult`] holding references only; the report
//! and logs are S3 objects. The callback id lives only in this process's memory: it is never
//! passed to, or readable by, the commands the gates run.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use pipelines_protocol::gates::Gate;
use pipelines_protocol::inputs::RoleInput;
use pipelines_protocol::job::{JobEnvelope, JobResult, Measured, Outcome};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::gates::{PlanState, Upstream};
use crate::intake::{self, GitHub, IntakeInput};
use crate::runner::{self, Request, Settings, Source, Store};

/// The session header `AgentCore` sets on every invocation.
pub const SESSION_HEADER: &str = "x-amzn-bedrock-agentcore-runtime-session-id";
/// Time kept back from a job's timeout to store artifacts and complete the callback.
const REPORT_MARGIN: Duration = Duration::from_secs(120);

/// What completes callbacks and stores artifacts.
pub trait Backend: Send + Sync + 'static {
    /// Heartbeats the callback.
    fn heartbeat(&self, callback_id: &str) -> impl Future<Output = Result<(), String>> + Send;
    /// Completes the callback with `result`.
    fn succeed(
        &self,
        callback_id: &str,
        result: &JobResult,
    ) -> impl Future<Output = Result<(), String>> + Send;
    /// Fails the callback.
    fn fail(
        &self,
        callback_id: &str,
        message: &str,
    ) -> impl Future<Output = Result<(), String>> + Send;
    /// The store for one job's artifacts, under `<run>/<step>/<job>/`.
    fn store(&self, run_id: &str, step: &str, job: &str) -> Box<dyn Store + Send>;
    /// GitHub's location, the fork accounts, and the read and agent tokens, for intake.
    fn github(&self) -> impl Future<Output = Result<GitHub, String>> + Send;
    /// Moves the session's deletion to its TTL after now.
    fn bump_ttl(&self, session_id: &str) -> impl Future<Output = Result<(), String>> + Send;
}

/// An accepted job.
struct Accepted {
    envelope: JobEnvelope,
    input: Input,
    deadline: Instant,
}

/// The two jobs this runtime runs.
enum Input {
    Gates(GatesInput),
    Intake(IntakeInput),
}

struct GatesInput {
    workspace: pipelines_protocol::inputs::Workspace,
    plan: Option<String>,
    tests_commit: Option<String>,
    gates: Vec<pipelines_protocol::gates::Gate>,
}

struct Shared<B> {
    backend: B,
    settings: Settings,
    queue: mpsc::UnboundedSender<Accepted>,
    /// Every callback id accepted by this process, so a redelivered job never runs twice.
    seen: Mutex<HashSet<String>>,
    /// The callbacks still being worked on (heartbeated).
    running: Mutex<HashSet<String>>,
    busy: AtomicUsize,
    changed: AtomicU64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Why an envelope isn't a gates job.
fn parse(envelope: &JobEnvelope) -> Result<Input, String> {
    envelope.job.limits.validate().map_err(|e| e.to_string())?;
    let input = envelope.job.input.clone();
    let parsed = serde_json::from_value::<RoleInput>(input)
        .map_err(|e| format!("the input doesn't parse: {e}"))?;
    match (envelope.job.role.as_str(), parsed) {
        (
            "gates",
            RoleInput::Gates {
                workspace,
                plan,
                tests_commit,
                gates,
            },
        ) => Ok(Input::Gates(GatesInput {
            workspace,
            plan,
            tests_commit,
            gates,
        })),
        (
            "intake",
            RoleInput::Intake {
                pipeline,
                subject,
                port_target,
            },
        ) => Ok(Input::Intake(IntakeInput {
            pipeline,
            subject,
            port_target,
        })),
        ("gates" | "intake", _) => Err(format!("the input is not a {} input", envelope.job.role)),
        (role, _) => Err(format!(
            "this runtime runs the gates and intake roles, not {role:?}"
        )),
    }
}

/// The HTTP app: `/ping` and `/invocations`, with jobs run by a worker task.
pub fn app<B: Backend>(backend: B, settings: Settings) -> Router {
    let (queue, jobs) = mpsc::unbounded_channel();
    let shared = Arc::new(Shared {
        backend,
        settings,
        queue,
        seen: Mutex::new(HashSet::new()),
        running: Mutex::new(HashSet::new()),
        busy: AtomicUsize::new(0),
        changed: AtomicU64::new(now_secs()),
    });
    tokio::spawn(worker(shared.clone(), jobs));
    Router::new()
        .route("/ping", get(ping::<B>))
        .route("/invocations", post(invoke::<B>))
        .with_state(shared)
}

async fn ping<B: Backend>(State(shared): State<Arc<Shared<B>>>) -> Json<serde_json::Value> {
    let status = if shared.busy.load(Ordering::SeqCst) > 0 {
        "HealthyBusy"
    } else {
        "Healthy"
    };
    Json(
        serde_json::json!({"status": status, "time_of_last_update": shared.changed.load(Ordering::SeqCst)}),
    )
}

async fn invoke<B: Backend>(
    State(shared): State<Arc<Shared<B>>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Json<serde_json::Value> {
    let envelope: JobEnvelope = match serde_json::from_slice(&body) {
        Ok(envelope) => envelope,
        Err(e) => {
            return Json(
                serde_json::json!({"status": "invalid", "error": format!("not a job envelope: {e}")}),
            );
        }
    };
    let callback_id = envelope.callback_id.clone();
    let input = match parse(&envelope) {
        Ok(input) => input,
        Err(error) => {
            tracing::warn!(run_id = %envelope.job.run_id, %error, "rejecting job");
            if let Err(e) = shared.backend.fail(&callback_id, &error).await {
                tracing::error!(error = %e, "failing the callback");
            }
            return Json(serde_json::json!({"status": "rejected", "error": error}));
        }
    };
    let fresh = shared
        .seen
        .lock()
        .map(|mut seen| seen.insert(callback_id.clone()))
        .unwrap_or(false);
    if !fresh {
        return Json(serde_json::json!({"status": "accepted", "duplicate": true}));
    }
    if let Some(session) = headers.get(SESSION_HEADER).and_then(|v| v.to_str().ok())
        && let Err(e) = shared.backend.bump_ttl(session).await
    {
        tracing::warn!(error = %e, "moving the session's deletion");
    }
    let timeout = Duration::from_secs(envelope.job.limits.timeout_secs);
    let deadline = Instant::now() + timeout.saturating_sub(REPORT_MARGIN.min(timeout / 4));
    if let Ok(mut running) = shared.running.lock() {
        running.insert(callback_id.clone());
    }
    shared.busy.fetch_add(1, Ordering::SeqCst);
    shared.changed.store(now_secs(), Ordering::SeqCst);
    let heartbeat = Duration::from_secs((envelope.job.limits.heartbeat_secs / 3).clamp(1, 60));
    let beating = shared.clone();
    let id = callback_id.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(heartbeat);
        loop {
            tick.tick().await;
            if !beating.running.lock().is_ok_and(|s| s.contains(&id)) {
                return;
            }
            if let Err(e) = beating.backend.heartbeat(&id).await {
                tracing::warn!(error = %e, "heartbeat");
            }
        }
    });
    tracing::info!(run_id = %envelope.job.run_id, step = %envelope.job.step, "accepted gates job");
    let run_id = envelope.job.run_id.clone();
    if shared
        .queue
        .send(Accepted {
            envelope,
            input,
            deadline,
        })
        .is_err()
    {
        return Json(serde_json::json!({"status": "rejected", "error": "the worker stopped"}));
    }
    Json(serde_json::json!({"status": "accepted", "runId": run_id}))
}

async fn worker<B: Backend>(shared: Arc<Shared<B>>, mut jobs: mpsc::UnboundedReceiver<Accepted>) {
    while let Some(job) = jobs.recv().await {
        let callback_id = job.envelope.callback_id.clone();
        let result = run_job(&shared, job).await;
        if let Err(e) = shared.backend.succeed(&callback_id, &result).await {
            tracing::error!(error = %e, "completing the callback");
        }
        if let Ok(mut running) = shared.running.lock() {
            running.remove(&callback_id);
        }
        shared.busy.fetch_sub(1, Ordering::SeqCst);
        shared.changed.store(now_secs(), Ordering::SeqCst);
    }
}

async fn run_job<B: Backend>(shared: &Arc<Shared<B>>, job: Accepted) -> JobResult {
    let Accepted {
        envelope,
        input,
        deadline,
    } = job;
    // The directory and artifact names derive from the callback id but don't reveal it.
    let digest = Sha256::digest(envelope.callback_id.as_bytes());
    let name = runner::hex(&digest[..8]);
    let store = shared
        .backend
        .store(&envelope.job.run_id, &envelope.job.step, &name);
    let settings = shared.settings.clone();
    let run_id = envelope.job.run_id.clone();
    let input = match input {
        Input::Gates(input) => input,
        Input::Intake(input) => {
            let github = match shared.backend.github().await {
                Ok(github) => github,
                Err(reason) => return failed(reason),
            };
            let outcome = tokio::task::spawn_blocking(move || {
                intake::run(&settings, &github, &input, &run_id, store.as_ref())
            })
            .await;
            return match outcome {
                Ok(Ok(result)) => result,
                Ok(Err(reason)) => failed(reason),
                Err(e) => failed(format!("intake crashed: {e}")),
            };
        }
    };
    // Only UpstreamCi talks to GitHub; without access the gate is blocked, never the job.
    let upstream = if input.gates.contains(&Gate::UpstreamCi) {
        shared.backend.github().await.ok().map(|github| Upstream {
            github,
            fork: input.workspace.fork.clone(),
            branch: input.workspace.branch.clone(),
        })
    } else {
        None
    };
    let outcome = tokio::task::spawn_blocking(move || {
        let plan = match &input.plan {
            None => PlanState::Absent,
            Some(uri) => runner::load_plan(store.as_ref(), uri)
                .map_or_else(PlanState::Unreadable, |p| PlanState::Present(Box::new(p))),
        };
        runner::run(
            &settings,
            &Source::GitHub,
            Request {
                commits: &input.workspace,
                plan,
                gates: &input.gates,
                tests_commit: input.tests_commit.as_deref(),
                upstream,
                deadline,
                name: &name,
            },
            store.as_ref(),
        )
    })
    .await;
    match outcome {
        Ok(Ok(result)) => result,
        Ok(Err(reason)) => failed(reason),
        Err(e) => failed(format!("the gates runner crashed: {e}")),
    }
}

fn failed(reason: String) -> JobResult {
    JobResult {
        outcome: Outcome::Failed { reason },
        measured: Measured::default(),
        claim: None,
        artifacts: Vec::new(),
    }
}

/// `YYYY-MM-DDTHH:MM:SS` of a Unix time, in UTC.
#[must_use]
pub fn utc(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The deterministic schedule name of a session's TTL: `gates-<40 hex>`.
#[must_use]
pub fn schedule_name(capacity_provider_id: &str, session_id: &str) -> String {
    let digest = Sha256::digest(format!("{capacity_provider_id}\0{session_id}").as_bytes());
    format!("gates-{}", &runner::hex(&digest)[..40])
}

/// The AWS [`Backend`]: Lambda durable callbacks, S3 artifacts, Scheduler TTLs.
pub struct Aws {
    lambda: aws_sdk_lambda::Client,
    s3: aws_sdk_s3::Client,
    scheduler: aws_sdk_scheduler::Client,
    secrets: aws_sdk_secretsmanager::Client,
    bucket: String,
    prefix: String,
    ttl: Option<Ttl>,
    github: GitHubConfig,
}

/// Where intake finds GitHub: the fork accounts, and a Secrets Manager secret whose JSON holds
/// `read_token` (GitHub reads) and `agent_token` (the push to the agent fork). Read on every
/// intake job, so a rotated token is picked up.
#[derive(Clone, Debug)]
pub struct GitHubConfig {
    /// The account that owns the agent forks.
    pub agent_account: Option<String>,
    /// The owner's account.
    pub owner_account: Option<String>,
    /// The token secret.
    pub secret_arn: Option<String>,
}

/// Where a session's deletion is scheduled.
#[derive(Clone, Debug)]
pub struct Ttl {
    /// The capacity provider the session belongs to.
    pub capacity_provider_id: String,
    /// The Scheduler group.
    pub group: String,
    /// The role the schedule runs as.
    pub role_arn: String,
    /// How long after the last job the session is deleted.
    pub after: Duration,
}

impl Aws {
    /// The backend for `bucket`/`prefix`, from the default AWS configuration.
    pub async fn new(
        bucket: String,
        prefix: String,
        ttl: Option<Ttl>,
        github: GitHubConfig,
    ) -> Self {
        let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        Self {
            lambda: aws_sdk_lambda::Client::new(&config),
            s3: aws_sdk_s3::Client::new(&config),
            scheduler: aws_sdk_scheduler::Client::new(&config),
            secrets: aws_sdk_secretsmanager::Client::new(&config),
            bucket,
            prefix,
            ttl,
            github,
        }
    }
}

impl Backend for Aws {
    async fn heartbeat(&self, callback_id: &str) -> Result<(), String> {
        self.lambda
            .send_durable_execution_callback_heartbeat()
            .callback_id(callback_id)
            .send()
            .await
            .map(drop)
            .map_err(|e| aws_sdk_lambda::error::DisplayErrorContext(e).to_string())
    }

    async fn succeed(&self, callback_id: &str, result: &JobResult) -> Result<(), String> {
        let body = serde_json::to_vec(result).map_err(|e| e.to_string())?;
        self.lambda
            .send_durable_execution_callback_success()
            .callback_id(callback_id)
            .result(body.into())
            .send()
            .await
            .map(drop)
            .map_err(|e| aws_sdk_lambda::error::DisplayErrorContext(e).to_string())
    }

    async fn fail(&self, callback_id: &str, message: &str) -> Result<(), String> {
        let error = aws_sdk_lambda::types::ErrorObject::builder()
            .error_type("GatesJobRejected")
            .error_message(message)
            .build();
        self.lambda
            .send_durable_execution_callback_failure()
            .callback_id(callback_id)
            .error(error)
            .send()
            .await
            .map(drop)
            .map_err(|e| aws_sdk_lambda::error::DisplayErrorContext(e).to_string())
    }

    fn store(&self, run_id: &str, step: &str, job: &str) -> Box<dyn Store + Send> {
        Box::new(S3Store {
            client: self.s3.clone(),
            bucket: self.bucket.clone(),
            prefix: format!("{}{run_id}/{step}/{job}/", self.prefix),
            runtime: tokio::runtime::Handle::current(),
        })
    }

    async fn github(&self) -> Result<GitHub, String> {
        let config = &self.github;
        let (Some(agent_account), Some(owner_account)) =
            (&config.agent_account, &config.owner_account)
        else {
            return Err("intake needs GATES_AGENT_ACCOUNT and GATES_OWNER_ACCOUNT".into());
        };
        let mut tokens = serde_json::Value::Null;
        if let Some(arn) = &config.secret_arn {
            let secret = self
                .secrets
                .get_secret_value()
                .secret_id(arn)
                .send()
                .await
                .map_err(|e| {
                    format!(
                        "reading the GitHub token secret: {}",
                        aws_sdk_secretsmanager::error::DisplayErrorContext(e)
                    )
                })?;
            tokens = serde_json::from_str(secret.secret_string().unwrap_or("{}"))
                .map_err(|_| "the GitHub token secret isn't JSON".to_owned())?;
        }
        let token = |key: &str| {
            tokens[key]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        };
        Ok(GitHub {
            api: "https://api.github.com".into(),
            git: "https://github.com".into(),
            agent_account: agent_account.clone(),
            owner_account: owner_account.clone(),
            read_token: token("read_token"),
            agent_token: token("agent_token"),
        })
    }

    async fn bump_ttl(&self, session_id: &str) -> Result<(), String> {
        use aws_sdk_scheduler::types::{FlexibleTimeWindow, FlexibleTimeWindowMode, Target};
        let Some(ttl) = &self.ttl else { return Ok(()) };
        let name = schedule_name(&ttl.capacity_provider_id, session_id);
        let at = format!("at({})", utc(now_secs() + ttl.after.as_secs()));
        let input = serde_json::json!({"CapacityProviderId": ttl.capacity_provider_id, "SessionId": session_id}).to_string();
        let target = Target::builder()
            .arn("arn:aws:scheduler:::aws-sdk:bedrockagentcore:deleteCapacityProviderSession")
            .role_arn(&ttl.role_arn)
            .input(input)
            .build()
            .map_err(|e| e.to_string())?;
        let window = FlexibleTimeWindow::builder()
            .mode(FlexibleTimeWindowMode::Off)
            .build()
            .map_err(|e| e.to_string())?;
        let updated = self
            .scheduler
            .update_schedule()
            .name(&name)
            .group_name(&ttl.group)
            .schedule_expression(&at)
            .schedule_expression_timezone("UTC")
            .flexible_time_window(window.clone())
            .action_after_completion(aws_sdk_scheduler::types::ActionAfterCompletion::Delete)
            .target(target.clone())
            .send()
            .await;
        match updated {
            Ok(_) => Ok(()),
            Err(e) if e.as_service_error().is_some_and(aws_sdk_scheduler::operation::update_schedule::UpdateScheduleError::is_resource_not_found_exception) => self
                .scheduler
                .create_schedule()
                .name(&name)
                .group_name(&ttl.group)
                .schedule_expression(&at)
                .schedule_expression_timezone("UTC")
                .flexible_time_window(window)
                .action_after_completion(aws_sdk_scheduler::types::ActionAfterCompletion::Delete)
                .target(target)
                .description(format!("Delete idle gates session {session_id}"))
                .send()
                .await
                .map(drop)
                .map_err(|e| aws_sdk_scheduler::error::DisplayErrorContext(e).to_string()),
            Err(e) => Err(aws_sdk_scheduler::error::DisplayErrorContext(e).to_string()),
        }
    }
}

/// Artifacts in S3 under one job's prefix; plans read from any `s3://` URI.
struct S3Store {
    client: aws_sdk_s3::Client,
    bucket: String,
    prefix: String,
    runtime: tokio::runtime::Handle,
}

impl Store for S3Store {
    fn put(&self, key: &str, body: &[u8], content_type: &str) -> Result<String, String> {
        let key = format!("{}{key}", self.prefix);
        self.runtime
            .block_on(
                self.client
                    .put_object()
                    .bucket(&self.bucket)
                    .key(&key)
                    .content_type(content_type)
                    .body(body.to_vec().into())
                    .send(),
            )
            .map_err(|e| aws_sdk_s3::error::DisplayErrorContext(e).to_string())?;
        Ok(format!("s3://{}/{key}", self.bucket))
    }

    fn get(&self, uri: &str) -> Result<Vec<u8>, String> {
        let (bucket, key) = uri
            .strip_prefix("s3://")
            .and_then(|rest| rest.split_once('/'))
            .ok_or_else(|| format!("{uri} is not an s3:// URI"))?;
        self.runtime.block_on(async {
            let object = self
                .client
                .get_object()
                .bucket(bucket)
                .key(key)
                .send()
                .await
                .map_err(|e| aws_sdk_s3::error::DisplayErrorContext(e).to_string())?;
            let bytes = object.body.collect().await.map_err(|e| e.to_string())?;
            Ok(bytes.into_bytes().to_vec())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipelines_protocol::job::{Executor, Job, Limits};

    #[test]
    fn utc_formats_unix_times() {
        assert_eq!(utc(0), "1970-01-01T00:00:00");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00");
        assert_eq!(utc(1_798_243_199), "2026-12-25T23:59:59");
    }

    #[test]
    fn schedule_names_are_stable_and_separate_their_inputs() {
        let name = schedule_name("cp-1", "pipeline-run-gates");
        assert_eq!(name.len(), 46);
        assert_eq!(name, schedule_name("cp-1", "pipeline-run-gates"));
        assert_ne!(schedule_name("ab", "c"), schedule_name("a", "bc"));
    }

    fn envelope(role: &str, input: serde_json::Value) -> JobEnvelope {
        JobEnvelope {
            job: Job {
                run_id: "r".into(),
                step: "gates-1".into(),
                role: role.into(),
                executor: Executor::Sandbox,
                input,
                limits: Limits {
                    timeout_secs: 3600,
                    heartbeat_secs: 300,
                },
            },
            callback_id: "cb".into(),
        }
    }

    #[test]
    fn only_gates_and_intake_inputs_are_accepted() {
        let gates = serde_json::json!({
            "role": "gates",
            "workspace": {"repo": "o/r", "fork": "f/r", "branch": "b", "base": "a", "head": "c"},
            "plan": null,
            "tests_commit": "t1",
            "gates": ["repo-ci", "change-map"],
        });
        let parsed = parse(&envelope("gates", gates.clone()));
        assert!(matches!(
            parsed,
            Ok(Input::Gates(ref g))
                if g.gates.len() == 2 && g.plan.is_none() && g.tests_commit.as_deref() == Some("t1")
        ));
        let intake = serde_json::json!({
            "role": "intake",
            "pipeline": "review-own",
            "subject": {"repo": "o/r", "number": 7, "pull_request": true},
            "port_target": null,
        });
        assert!(
            matches!(parse(&envelope("intake", intake.clone())), Ok(Input::Intake(ref i)) if i.subject.number == 7)
        );
        assert!(
            parse(&envelope("intake", gates.clone())).is_err(),
            "a gates input under the intake role"
        );
        assert!(parse(&envelope("planner", gates)).is_err());
        assert!(parse(&envelope("gates", serde_json::json!({"role": "gates"}))).is_err());
    }
}
