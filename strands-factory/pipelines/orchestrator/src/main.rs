//! The orchestrator Lambda: one durable execution per pipeline run.

use aws_config::BehaviorVersion;
use aws_durable_execution_sdk as durable;
use pipelines_orchestrator::Services;
use pipelines_orchestrator::artifacts::S3ArtifactStore;
use pipelines_orchestrator::contract::RunRequest;
use pipelines_orchestrator::pipelines;
use pipelines_orchestrator::publish::LambdaPublisher;
use pipelines_orchestrator::runlog::DynamoRunLog;
use pipelines_orchestrator::transport::{AgentCoreTransport, SqsTransport, Transports};

fn env(name: &str) -> Result<String, lambda_runtime::Error> {
    std::env::var(name).map_err(|_| format!("{name} is not set").into())
}

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    durable::init_default_subscriber()?;
    let config = aws_config::load_defaults(BehaviorVersion::latest()).await;
    let agentcore = aws_sdk_bedrockagentcore::Client::new(&config);
    let services = Services {
        jobs: Transports {
            desktop: SqsTransport::new(
                aws_sdk_sqs::Client::new(&config),
                env("PIPELINES_DESKTOP_QUEUE_URL")?,
            ),
            sandbox: AgentCoreTransport::new(
                agentcore.clone(),
                env("PIPELINES_SANDBOX_RUNTIME_ARN")?,
            ),
            harness: AgentCoreTransport::new(agentcore, env("PIPELINES_HARNESS_RUNTIME_ARN")?),
        },
        log: DynamoRunLog::new(
            aws_sdk_dynamodb::Client::new(&config),
            env("PIPELINES_RUN_TABLE")?,
        ),
        store: S3ArtifactStore::new(aws_sdk_s3::Client::new(&config)),
        publisher: LambdaPublisher::new(
            aws_sdk_lambda::Client::new(&config),
            env("PIPELINES_PUBLISH_FUNCTION")?,
        ),
    };
    durable::run(move |request: RunRequest, ctx: durable::DurableContext| {
        pipelines::run(ctx, services.clone(), request)
    })
    .await
}
