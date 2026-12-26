//! `dispatch` against the SDK's local durable runner.

#![expect(clippy::expect_used)] // reason: test assertions

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use aws_durable_execution_sdk::test_util::{CallbackFailure, CallbackReply, LocalRunner};
use aws_durable_execution_sdk::{BoxError, DurableContext};
use pipelines_orchestrator::dispatch::{DispatchError, dispatch};
use pipelines_orchestrator::transport::Transport;
use pipelines_protocol::job::{
    Account, Artifact, DiffStats, Executor, Hop, Job, JobEnvelope, JobResult, Limits, Measured,
    Outcome,
};

/// Records every envelope it is handed; fails the first `failures` hand-overs.
#[derive(Clone, Default)]
struct Recorder {
    sent: Arc<Mutex<Vec<JobEnvelope>>>,
    failures: Arc<AtomicU32>,
}

impl Recorder {
    fn failing(times: u32) -> Self {
        let recorder = Self::default();
        recorder.failures.store(times, Ordering::SeqCst);
        recorder
    }

    fn sent(&self) -> Vec<JobEnvelope> {
        self.sent.lock().expect("lock").clone()
    }
}

impl Transport for Recorder {
    async fn send(&self, envelope: JobEnvelope) -> Result<(), BoxError> {
        if self
            .failures
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err("queue unavailable".into());
        }
        self.sent.lock().expect("lock").push(envelope);
        Ok(())
    }
}

fn job(limits: Limits) -> Job {
    Job {
        run_id: "run-1".into(),
        step: "plan".into(),
        role: "planner".into(),
        executor: Executor::Desktop,
        input: serde_json::json!({"repo": "strands-agents/harness-sdk", "base": "abc123"}),
        limits,
    }
}

const LIMITS: Limits = Limits {
    timeout_secs: 3600,
    heartbeat_secs: 300,
};

fn completed() -> JobResult {
    JobResult {
        outcome: Outcome::Completed,
        measured: Measured {
            commit: Some("def456".into()),
            exit_code: Some(0),
            hop: Some(Hop {
                model: "claude-fable-5".into(),
                account: Account::Shared,
            }),
            diff: Some(DiffStats {
                files: 1,
                insertions: 40,
                deletions: 0,
            }),
        },
        claim: Some("Wrote the plan.".into()),
        artifacts: vec![Artifact {
            name: "plan.md".into(),
            uri: "s3://runs/run-1/plan.md".into(),
            sha256: "00".repeat(32),
            bytes: 1200,
        }],
    }
}

/// Runs one dispatch of `job` through `transport` and returns its outcome, rendered so the
/// handler output stays serializable.
async fn run_one(
    runner: &LocalRunner,
    transport: &Recorder,
    job: Job,
) -> Result<JobResult, String> {
    let transport = transport.clone();
    let result = runner
        .run(
            move |(): (), ctx: DurableContext| {
                let transport = transport.clone();
                let job = job.clone();
                async move {
                    let outcome = dispatch(&ctx, &transport, job).await;
                    Ok::<_, BoxError>(outcome.map_err(|error| describe(&error)))
                }
            },
            (),
        )
        .await
        .expect("the run completes");
    result.output().cloned().expect("the handler returned")
}

fn describe(error: &DispatchError) -> String {
    match error {
        DispatchError::InvalidLimits(_) => "invalid-limits".into(),
        DispatchError::TimedOut(job) => format!("timed-out {job}"),
        DispatchError::HeartbeatLost(job) => format!("heartbeat-lost {job}"),
        DispatchError::ExecutorFailed { job, message } => format!("failed {job}: {message}"),
        DispatchError::Operation { job, source } => format!("operation {job}: {source}"),
    }
}

#[tokio::test]
async fn a_completed_callback_returns_the_executor_result_and_sends_the_job_once() {
    let runner = LocalRunner::new().callback_for(
        "plan/planner",
        CallbackReply::success(&completed()).expect("reply"),
    );
    let transport = Recorder::default();

    let outcome = run_one(&runner, &transport, job(LIMITS)).await;

    assert_eq!(outcome, Ok(completed()));
    let sent = transport.sent();
    assert_eq!(
        sent.len(),
        1,
        "replays must not send the job again: {sent:?}"
    );
    assert_eq!(sent[0].job, job(LIMITS));
    assert!(!sent[0].callback_id.is_empty());
}

#[tokio::test]
async fn an_executor_failure_reports_its_message() {
    let runner = LocalRunner::new().callback_for(
        "plan/planner",
        CallbackReply::failure(CallbackFailure::new(
            "CheckoutFailed",
            "base abc123 not found",
        )),
    );

    let outcome = run_one(&runner, &Recorder::default(), job(LIMITS)).await;

    assert_eq!(
        outcome,
        Err("failed plan/planner: base abc123 not found".into())
    );
}

#[tokio::test]
async fn a_missed_heartbeat_reports_the_job_as_lost() {
    let runner =
        LocalRunner::new().callback_for("plan/planner", CallbackReply::heartbeat_timeout());

    let outcome = run_one(&runner, &Recorder::default(), job(LIMITS)).await;

    assert_eq!(outcome, Err("heartbeat-lost plan/planner".into()));
}

#[tokio::test]
async fn a_timeout_reports_the_job_as_timed_out() {
    let runner = LocalRunner::new().callback_for("plan/planner", CallbackReply::timeout());

    let outcome = run_one(&runner, &Recorder::default(), job(LIMITS)).await;

    assert_eq!(outcome, Err("timed-out plan/planner".into()));
}

#[tokio::test]
async fn a_failed_hand_over_is_retried() {
    let runner = LocalRunner::new().callback_for(
        "plan/planner",
        CallbackReply::success(&completed()).expect("reply"),
    );
    let transport = Recorder::failing(1);

    let outcome = run_one(&runner, &transport, job(LIMITS)).await;

    assert_eq!(outcome, Ok(completed()));
    assert_eq!(transport.sent().len(), 1);
}

#[tokio::test]
async fn invalid_limits_are_rejected_before_anything_is_sent() {
    let runner = LocalRunner::new();
    let transport = Recorder::default();

    let outcome = run_one(
        &runner,
        &transport,
        job(Limits {
            timeout_secs: 60,
            heartbeat_secs: 60,
        }),
    )
    .await;

    assert_eq!(outcome, Err("invalid-limits".into()));
    assert!(transport.sent().is_empty());
}
