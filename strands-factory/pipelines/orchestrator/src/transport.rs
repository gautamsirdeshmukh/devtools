//! How a job reaches its executor.
//!
//! The sandbox `AgentCore` runtime is invoked directly, and the publish function asynchronously.
//! The cloud desktop takes no inbound traffic, so its jobs go on an SQS queue that the desktop
//! worker long-polls.

use std::future::Future;

use aws_durable_execution_sdk::BoxError;

use pipelines_protocol::job::{Executor, JobEnvelope, runtime_session_id};

/// Delivers a job envelope to an executor.
///
/// Delivery only hands the job over; the executor reports the result through the envelope's
/// callback. A delivery error makes the orchestrator retry the hand-over.
pub trait Transport: Clone + Send + Sync + 'static {
    /// Hands `envelope` to its executor.
    fn send(&self, envelope: JobEnvelope) -> impl Future<Output = Result<(), BoxError>> + Send;
}

/// Puts jobs on the desktop worker's SQS queue.
#[derive(Clone, Debug)]
pub struct SqsTransport {
    client: aws_sdk_sqs::Client,
    queue_url: String,
}

impl SqsTransport {
    /// A transport that sends to `queue_url`.
    #[must_use]
    pub fn new(client: aws_sdk_sqs::Client, queue_url: impl Into<String>) -> Self {
        Self {
            client,
            queue_url: queue_url.into(),
        }
    }
}

impl Transport for SqsTransport {
    async fn send(&self, envelope: JobEnvelope) -> Result<(), BoxError> {
        let body = serde_json::to_string(&envelope)?;
        self.client
            .send_message()
            .queue_url(&self.queue_url)
            .message_body(body)
            .send()
            .await?;
        Ok(())
    }
}

/// Invokes an `AgentCore` runtime with the job envelope as its payload.
#[derive(Clone, Debug)]
pub struct AgentCoreTransport {
    client: aws_sdk_bedrockagentcore::Client,
    runtime_arn: String,
}

impl AgentCoreTransport {
    /// A transport that invokes the runtime `runtime_arn`.
    #[must_use]
    pub fn new(client: aws_sdk_bedrockagentcore::Client, runtime_arn: impl Into<String>) -> Self {
        Self {
            client,
            runtime_arn: runtime_arn.into(),
        }
    }
}

impl Transport for AgentCoreTransport {
    async fn send(&self, envelope: JobEnvelope) -> Result<(), BoxError> {
        let session = runtime_session_id(&envelope.job.run_id, &envelope.job.role);
        let payload = serde_json::to_vec(&envelope)?;
        self.client
            .invoke_agent_runtime()
            .agent_runtime_arn(&self.runtime_arn)
            .runtime_session_id(session)
            .content_type("application/json")
            .payload(payload.into())
            .send()
            .await?;
        Ok(())
    }
}

/// Invokes a Lambda function asynchronously with the job envelope as its event. Publish jobs reach
/// the publish executor this way; the function completes the callback itself.
#[derive(Clone, Debug)]
pub struct LambdaTransport {
    client: aws_sdk_lambda::Client,
    function: String,
}

impl LambdaTransport {
    /// A transport that invokes `function` (a name or ARN).
    #[must_use]
    pub fn new(client: aws_sdk_lambda::Client, function: impl Into<String>) -> Self {
        Self {
            client,
            function: function.into(),
        }
    }
}

impl Transport for LambdaTransport {
    async fn send(&self, envelope: JobEnvelope) -> Result<(), BoxError> {
        let payload = serde_json::to_vec(&envelope)?;
        self.client
            .invoke()
            .function_name(&self.function)
            .invocation_type(aws_sdk_lambda::types::InvocationType::Event)
            .payload(payload.into())
            .send()
            .await?;
        Ok(())
    }
}

/// Routes each job to the transport of its executor.
#[derive(Clone, Debug)]
pub struct Transports<D, S, P> {
    /// The cloud desktop worker.
    pub desktop: D,
    /// The sandbox runtime.
    pub sandbox: S,
    /// The publish function.
    pub publish: P,
}

impl<D: Transport, S: Transport, P: Transport> Transport for Transports<D, S, P> {
    async fn send(&self, envelope: JobEnvelope) -> Result<(), BoxError> {
        match envelope.job.executor {
            Executor::Desktop => self.desktop.send(envelope).await,
            Executor::Sandbox => self.sandbox.send(envelope).await,
            Executor::Publish => self.publish.send(envelope).await,
        }
    }
}
