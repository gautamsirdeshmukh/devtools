//! The orchestrator Lambda: one durable execution per pipeline run.
//!
//! The environment names everything a run reaches, all set by the Pipelines stack:
//! `PIPELINES_DESKTOP_QUEUE_URL`, `PIPELINES_SANDBOX_RUNTIME_ARN`, `PIPELINES_PUBLISH_FUNCTION`,
//! `PIPELINES_RUN_TABLE` and `PIPELINES_CONTROL_TABLE`. `AWS_LAMBDA_FUNCTION_NAME`, which
//! Lambda sets, names the function an epic starts its unit runs on.

use aws_config::BehaviorVersion;
use aws_durable_execution_sdk as durable;
use pipelines_orchestrator::Services;
use pipelines_orchestrator::artifacts::S3ArtifactStore;
use pipelines_orchestrator::owner::DynamoPacketStore;
use pipelines_orchestrator::pipelines;
use pipelines_orchestrator::runlog::DynamoRunLog;
use pipelines_orchestrator::transport::{
    AgentCoreTransport, LambdaTransport, SqsTransport, Transports,
};
use pipelines_protocol::inputs::StartRun;

fn env(name: &str) -> Result<String, lambda_runtime::Error> {
    std::env::var(name).map_err(|_| format!("{name} is not set").into())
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
            sandbox: AgentCoreTransport::new(
                aws_sdk_bedrockagentcore::Client::new(&config),
                env("PIPELINES_SANDBOX_RUNTIME_ARN")?,
            ),
            publish: LambdaTransport::new(
                aws_sdk_lambda::Client::new(&config),
                env("PIPELINES_PUBLISH_FUNCTION")?,
            ),
        },
        log: DynamoRunLog::new(dynamodb.clone(), env("PIPELINES_RUN_TABLE")?),
        store: S3ArtifactStore::new(aws_sdk_s3::Client::new(&config)),
        // Unit runs of an epic are durable executions of this same function, which Lambda names.
        packets: DynamoPacketStore::new(dynamodb, env("PIPELINES_CONTROL_TABLE")?)
            .with_orchestrator(
                aws_sdk_lambda::Client::new(&config),
                env("AWS_LAMBDA_FUNCTION_NAME")?,
            ),
    };
    durable::run(move |request: StartRun, ctx: durable::DurableContext| {
        pipelines::run(ctx, services.clone(), request)
    })
    .await
}
