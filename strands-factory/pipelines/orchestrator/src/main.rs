//! The orchestrator Lambda: one durable execution per pipeline run.
//!
//! The environment names everything a run reaches, all set by the Pipelines stack:
//! `PIPELINES_DESKTOP_QUEUE_URL`, `PIPELINES_CHECKS_DISPATCH_FUNCTION` (sandbox jobs: it sends
//! intake to the intake function and gates jobs to the checks runtime, which never sees a callback
//! id), `PIPELINES_PUBLISH_FUNCTION`,
//! `PIPELINES_RUN_TABLE`, `PIPELINES_CONTROL_TABLE` and `PIPELINES_ORCHESTRATOR_ALIAS_ARN`, the
//! alias an epic starts its unit runs through (a durable function is never invoked unqualified).

use aws_config::BehaviorVersion;
use aws_durable_execution_sdk as durable;
use pipelines_orchestrator::Services;
use pipelines_orchestrator::artifacts::S3ArtifactStore;
use pipelines_orchestrator::owner::DynamoPacketStore;
use pipelines_orchestrator::pipelines;
use pipelines_orchestrator::runlog::DynamoRunLog;
use pipelines_orchestrator::transport::{
    LambdaTransport, SqsTransport, Transports,
};
use pipelines_protocol::inputs::StartRun;

fn env(name: &str) -> Result<String, lambda_runtime::Error> {
    std::env::var(name).map_err(|_| format!("{name} is not set").into())
}

/// `arn`, if it names a version or alias: Lambda refuses to invoke a durable function through
/// an unqualified ARN, so the orchestrator refuses to start with one.
fn qualified(arn: String) -> Result<String, lambda_runtime::Error> {
    if pipelines_orchestrator::owner::is_qualified_function_arn(&arn) {
        Ok(arn)
    } else {
        Err(format!("PIPELINES_ORCHESTRATOR_ALIAS_ARN must name a version or alias: {arn}").into())
    }
}

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    durable::init_default_subscriber()?;
    let config = aws_config::load_defaults(BehaviorVersion::latest()).await;
    let dynamodb = aws_sdk_dynamodb::Client::new(&config);
    let services = Services {
        jobs: Transports {
            desktop: SqsTransport::new(
                aws_sdk_sqs::Client::new(&config),
                env("PIPELINES_DESKTOP_QUEUE_URL")?,
            ),
            sandbox: LambdaTransport::new(
                aws_sdk_lambda::Client::new(&config),
                env("PIPELINES_CHECKS_DISPATCH_FUNCTION")?,
            ),
            publish: LambdaTransport::new(
                aws_sdk_lambda::Client::new(&config),
                env("PIPELINES_PUBLISH_FUNCTION")?,
            ),
        },
        log: DynamoRunLog::new(dynamodb.clone(), env("PIPELINES_RUN_TABLE")?),
        store: S3ArtifactStore::new(aws_sdk_s3::Client::new(&config)),
        // Unit runs of an epic are durable executions of this same function, started through its
        // alias: Lambda refuses to invoke a durable function unqualified.
        packets: DynamoPacketStore::new(dynamodb, env("PIPELINES_CONTROL_TABLE")?)
            .with_orchestrator(
                aws_sdk_lambda::Client::new(&config),
                qualified(env("PIPELINES_ORCHESTRATOR_ALIAS_ARN")?)?,
            ),
    };
    durable::run(move |request: StartRun, ctx: durable::DurableContext| {
        pipelines::run(ctx, services.clone(), request)
    })
    .await
}
