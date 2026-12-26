//! How approved actions reach the publish function.
//!
//! Publishing runs in its own function, the only one that can read the owner's GitHub token,
//! and only ever with the actions of a packet the owner approved. It completes the request's
//! callback with [`Published`](crate::contract::Published).

use std::future::Future;

use aws_durable_execution_sdk::BoxError;
use aws_sdk_lambda::primitives::Blob;
use aws_sdk_lambda::types::InvocationType;

use crate::contract::PublishRequest;

/// Delivers a publish request to the publish function.
pub trait Publisher: Clone + Send + Sync + 'static {
    /// Hands `request` to the publish function.
    fn send(&self, request: PublishRequest) -> impl Future<Output = Result<(), BoxError>> + Send;
}

/// Invokes the publish Lambda function asynchronously with the request as its event.
#[derive(Clone, Debug)]
pub struct LambdaPublisher {
    client: aws_sdk_lambda::Client,
    function: String,
}

impl LambdaPublisher {
    /// A publisher that invokes `function`, a function name or ARN.
    #[must_use]
    pub fn new(client: aws_sdk_lambda::Client, function: impl Into<String>) -> Self {
        Self {
            client,
            function: function.into(),
        }
    }
}

impl Publisher for LambdaPublisher {
    async fn send(&self, request: PublishRequest) -> Result<(), BoxError> {
        self.client
            .invoke()
            .function_name(&self.function)
            .invocation_type(InvocationType::Event)
            .payload(Blob::new(serde_json::to_vec(&request)?))
            .send()
            .await?;
        Ok(())
    }
}
