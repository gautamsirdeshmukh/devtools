//! The orchestrator Lambda: one durable execution per pipeline run.

use aws_durable_execution_sdk as durable;
use serde::Deserialize;

/// The event that starts a run. The execution name, set by the ingress, is derived from the
/// trigger so the same trigger never starts two runs.
#[derive(Debug, Deserialize)]
struct StartRun {
    pipeline: String,
    run_id: String,
    #[allow(dead_code)] // reason: read by the pipelines registered below
    request: serde_json::Value,
}

async fn handler(
    event: StartRun,
    _ctx: durable::DurableContext,
) -> Result<serde_json::Value, durable::BoxError> {
    Err(format!(
        "run {}: unknown pipeline {:?}",
        event.run_id, event.pipeline
    )
    .into())
}

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    durable::init_default_subscriber()?;
    durable::run(handler).await
}
