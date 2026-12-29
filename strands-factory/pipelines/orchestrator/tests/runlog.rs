//! `record` against the SDK's local durable runner.

#![expect(clippy::expect_used)] // reason: test assertions

use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_durable_execution_sdk::test_util::LocalRunner;
use aws_durable_execution_sdk::{BoxError, DurableContext};
use pipelines_orchestrator::runlog::{RunEvent, RunLog, record};

#[derive(Clone, Default)]
struct MemoryLog(Arc<Mutex<Vec<RunEvent>>>);

impl RunLog for MemoryLog {
    async fn put(&self, event: RunEvent) -> Result<(), BoxError> {
        self.0.lock().expect("lock").push(event);
        Ok(())
    }

    async fn next_seq(&self, _run_id: &str) -> Result<u32, BoxError> {
        Ok(0)
    }
}

fn event(seq: u32, kind: &str) -> RunEvent {
    RunEvent {
        run_id: "run-1".into(),
        seq,
        kind: kind.into(),
        job: Some("plan/planner".into()),
        detail: serde_json::json!({}),
    }
}

#[tokio::test]
async fn events_recorded_before_a_suspension_are_not_written_again_on_replay() {
    let log = MemoryLog::default();
    let handler_log = log.clone();
    let result = LocalRunner::new()
        .run(
            move |(): (), ctx: DurableContext| {
                let log = handler_log.clone();
                async move {
                    record(&ctx, &log, event(0, "dispatched")).await?;
                    // Suspends the execution; the runner replays the handler from the top.
                    ctx.wait(Duration::from_secs(60)).name("pause").await?;
                    record(&ctx, &log, event(1, "completed")).await?;
                    Ok::<_, BoxError>(())
                }
            },
            (),
        )
        .await
        .expect("the run completes");

    assert!(result.is_success(), "{result:?}");
    assert!(
        result.invocations().len() > 1,
        "the wait must cause a replay: {result:?}"
    );
    let written = log.0.lock().expect("lock").clone();
    assert_eq!(written, vec![event(0, "dispatched"), event(1, "completed")]);
}
