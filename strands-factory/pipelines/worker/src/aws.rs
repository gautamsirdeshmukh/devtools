//! The AWS services the worker uses, behind traits so tests can replace them.

use std::error::Error as StdError;
use std::future::Future;
use std::pin::Pin;

use aws_credential_types::provider::error::CredentialsError;
use aws_sdk_dynamodb::types::AttributeValue;
use aws_smithy_types::error::metadata::ProvideErrorMetadata;

/// A boxed, sendable future.
pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Why an AWS call failed, in the terms the worker acts on.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AwsError {
    /// The worker's credentials are missing, expired or rejected. Polling pauses until they
    /// work again.
    #[error("credentials: {0}")]
    Credentials(String),
    /// The durable callback is already closed: completed, failed or timed out.
    #[error("the callback is closed")]
    CallbackClosed,
    /// A conditional write found the item already there.
    #[error("the item already exists")]
    Exists,
    /// Anything else.
    #[error("{0}")]
    Other(String),
}

/// Error codes AWS services return for credentials that no longer work.
const CREDENTIAL_CODES: &[&str] = &[
    "ExpiredToken",
    "ExpiredTokenException",
    "InvalidClientTokenId",
    "UnrecognizedClientException",
    "RequestExpired",
    "InvalidToken",
];

/// Classifies an SDK error: credential failures by error code or by a failed credentials
/// provider anywhere in the source chain, closed callbacks by `CallbackTimeoutException`, and
/// failed conditional writes by `ConditionalCheckFailedException`.
pub fn classify<E>(error: &E) -> AwsError
where
    E: ProvideErrorMetadata + StdError + 'static,
{
    match error.code() {
        Some("CallbackTimeoutException") => return AwsError::CallbackClosed,
        Some("ConditionalCheckFailedException") => return AwsError::Exists,
        Some(code) if CREDENTIAL_CODES.contains(&code) => {
            return AwsError::Credentials(describe(error));
        }
        _ => {}
    }
    let mut source: Option<&(dyn StdError + 'static)> = Some(error);
    while let Some(current) = source {
        if current.downcast_ref::<CredentialsError>().is_some() {
            return AwsError::Credentials(describe(error));
        }
        source = current.source();
    }
    AwsError::Other(describe(error))
}

fn describe(error: &(dyn StdError + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(current) = source {
        text.push_str(": ");
        text.push_str(&current.to_string());
        source = current.source();
    }
    text
}

/// A received queue message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// The body: a job envelope.
    pub body: String,
    /// The handle that deletes it or changes its visibility.
    pub receipt: String,
}

/// The desktop job queue.
pub trait Queue: Send + Sync {
    /// Long-polls for up to `max` messages.
    fn receive(&self, max: i32) -> BoxFut<'_, Result<Vec<Message>, AwsError>>;
    /// Deletes a message.
    fn delete<'a>(&'a self, receipt: &'a str) -> BoxFut<'a, Result<(), AwsError>>;
    /// Hides a message for another `secs` seconds from now.
    fn set_visibility<'a>(
        &'a self,
        receipt: &'a str,
        secs: i32,
    ) -> BoxFut<'a, Result<(), AwsError>>;
}

/// The orchestrator's durable callbacks.
pub trait Callbacks: Send + Sync {
    /// Tells the orchestrator the job is still running.
    fn heartbeat<'a>(&'a self, callback: &'a str) -> BoxFut<'a, Result<(), AwsError>>;
    /// Completes the callback with a serialized `JobResult`.
    fn succeed<'a>(
        &'a self,
        callback: &'a str,
        result: Vec<u8>,
    ) -> BoxFut<'a, Result<(), AwsError>>;
    /// Fails the callback.
    fn fail<'a>(&'a self, callback: &'a str, reason: &'a str) -> BoxFut<'a, Result<(), AwsError>>;
}

/// Artifact storage.
pub trait Store: Send + Sync {
    /// Stores `bytes` under `key` and returns its URI.
    fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> BoxFut<'a, Result<String, AwsError>>;
    /// Reads the object at `uri`.
    fn get<'a>(&'a self, uri: &'a str) -> BoxFut<'a, Result<Vec<u8>, AwsError>>;
}

/// One run-record item, in the orchestrator's run table shape.
#[derive(Clone, Debug, PartialEq)]
pub struct RunItem {
    /// The run.
    pub run_id: String,
    /// The sort key.
    pub seq: u64,
    /// What happened.
    pub kind: String,
    /// The step and role it is about.
    pub job: String,
    /// Detail.
    pub detail: serde_json::Value,
}

/// The run record.
pub trait RunLog: Send + Sync {
    /// Writes `item` unless an item with its key exists ([`AwsError::Exists`]).
    fn put_new(&self, item: RunItem) -> BoxFut<'_, Result<(), AwsError>>;
}

/// The `AgentCore` agent runtime, for asks to harness roles.
pub trait Runtime: Send + Sync {
    /// Invokes the runtime in `session` with `payload` and returns the response body.
    fn invoke<'a>(
        &'a self,
        session: &'a str,
        payload: Vec<u8>,
    ) -> BoxFut<'a, Result<Vec<u8>, AwsError>>;
}

/// Checks that the worker's credentials work.
pub trait Identity: Send + Sync {
    /// Succeeds when an authenticated call goes through.
    fn check(&self) -> BoxFut<'_, Result<(), AwsError>>;
}

// ---------------------------------------------------------------------------------------------
// SDK implementations

/// [`Queue`] on SQS.
#[derive(Clone, Debug)]
pub struct SqsQueue {
    /// The client.
    pub client: aws_sdk_sqs::Client,
    /// The queue.
    pub url: String,
}

impl Queue for SqsQueue {
    fn receive(&self, max: i32) -> BoxFut<'_, Result<Vec<Message>, AwsError>> {
        Box::pin(async move {
            let out = self
                .client
                .receive_message()
                .queue_url(&self.url)
                .max_number_of_messages(max)
                .wait_time_seconds(20)
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(out
                .messages
                .unwrap_or_default()
                .into_iter()
                .filter_map(|m| {
                    Some(Message {
                        body: m.body?,
                        receipt: m.receipt_handle?,
                    })
                })
                .collect())
        })
    }

    fn delete<'a>(&'a self, receipt: &'a str) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            self.client
                .delete_message()
                .queue_url(&self.url)
                .receipt_handle(receipt)
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(())
        })
    }

    fn set_visibility<'a>(
        &'a self,
        receipt: &'a str,
        secs: i32,
    ) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            self.client
                .change_message_visibility()
                .queue_url(&self.url)
                .receipt_handle(receipt)
                .visibility_timeout(secs)
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(())
        })
    }
}

/// [`Callbacks`] on Lambda durable functions.
#[derive(Clone, Debug)]
pub struct LambdaCallbacks {
    /// The client.
    pub client: aws_sdk_lambda::Client,
}

impl Callbacks for LambdaCallbacks {
    fn heartbeat<'a>(&'a self, callback: &'a str) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            self.client
                .send_durable_execution_callback_heartbeat()
                .callback_id(callback)
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(())
        })
    }

    fn succeed<'a>(
        &'a self,
        callback: &'a str,
        result: Vec<u8>,
    ) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            self.client
                .send_durable_execution_callback_success()
                .callback_id(callback)
                .result(result.into())
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(())
        })
    }

    fn fail<'a>(&'a self, callback: &'a str, reason: &'a str) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            let error = aws_sdk_lambda::types::ErrorObject::builder()
                .error_type("DesktopWorkerError")
                .error_message(reason)
                .build();
            self.client
                .send_durable_execution_callback_failure()
                .callback_id(callback)
                .error(error)
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(())
        })
    }
}

/// [`Store`] on S3.
#[derive(Clone, Debug)]
pub struct S3Store {
    /// The client.
    pub client: aws_sdk_s3::Client,
    /// The artifact bucket.
    pub bucket: String,
}

impl Store for S3Store {
    fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> BoxFut<'a, Result<String, AwsError>> {
        Box::pin(async move {
            self.client
                .put_object()
                .bucket(&self.bucket)
                .key(key)
                .body(bytes.into())
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(format!("s3://{}/{key}", self.bucket))
        })
    }

    fn get<'a>(&'a self, uri: &'a str) -> BoxFut<'a, Result<Vec<u8>, AwsError>> {
        Box::pin(async move {
            let (bucket, key) = uri
                .strip_prefix("s3://")
                .and_then(|rest| rest.split_once('/'))
                .ok_or_else(|| AwsError::Other(format!("not an S3 URI: {uri}")))?;
            let object = self
                .client
                .get_object()
                .bucket(bucket)
                .key(key)
                .send()
                .await
                .map_err(|e| classify(&e))?;
            let bytes = object
                .body
                .collect()
                .await
                .map_err(|e| AwsError::Other(e.to_string()))?;
            Ok(bytes.to_vec())
        })
    }
}

/// [`RunLog`] on the orchestrator's `DynamoDB` run table.
#[derive(Clone, Debug)]
pub struct DynamoRunLog {
    /// The client.
    pub client: aws_sdk_dynamodb::Client,
    /// The run table.
    pub table: String,
}

impl RunLog for DynamoRunLog {
    fn put_new(&self, item: RunItem) -> BoxFut<'_, Result<(), AwsError>> {
        Box::pin(async move {
            self.client
                .put_item()
                .table_name(&self.table)
                .item("run_id", AttributeValue::S(item.run_id))
                .item("seq", AttributeValue::N(item.seq.to_string()))
                .item("kind", AttributeValue::S(item.kind))
                .item("job", AttributeValue::S(item.job))
                .item("detail", AttributeValue::S(item.detail.to_string()))
                .condition_expression("attribute_not_exists(seq)")
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(())
        })
    }
}

/// [`Runtime`] on `AgentCore`.
#[derive(Clone, Debug)]
pub struct AgentCoreRuntime {
    /// The client.
    pub client: aws_sdk_bedrockagentcore::Client,
    /// The harness runtime.
    pub arn: String,
}

impl Runtime for AgentCoreRuntime {
    fn invoke<'a>(
        &'a self,
        session: &'a str,
        payload: Vec<u8>,
    ) -> BoxFut<'a, Result<Vec<u8>, AwsError>> {
        Box::pin(async move {
            let out = self
                .client
                .invoke_agent_runtime()
                .agent_runtime_arn(&self.arn)
                .runtime_session_id(session)
                .content_type("application/json")
                .accept("application/json")
                .payload(payload.into())
                .send()
                .await
                .map_err(|e| classify(&e))?;
            let body = out
                .response
                .collect()
                .await
                .map_err(|e| AwsError::Other(e.to_string()))?;
            Ok(body.to_vec())
        })
    }
}

/// [`Identity`] through STS `GetCallerIdentity`.
#[derive(Clone, Debug)]
pub struct StsIdentity {
    /// The client.
    pub client: aws_sdk_sts::Client,
}

impl Identity for StsIdentity {
    fn check(&self) -> BoxFut<'_, Result<(), AwsError>> {
        Box::pin(async move {
            self.client
                .get_caller_identity()
                .send()
                .await
                .map_err(|e| classify(&e))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_sqs::error::SdkError;
    use aws_sdk_sqs::operation::receive_message::ReceiveMessageError;
    use aws_smithy_runtime_api::http::StatusCode;
    use aws_smithy_types::error::ErrorMetadata;

    type Response = aws_smithy_runtime_api::client::orchestrator::HttpResponse;
    type TestResult = Result<(), Box<dyn StdError>>;

    fn service_error(
        code: &str,
    ) -> Result<SdkError<ReceiveMessageError, Response>, Box<dyn StdError>> {
        let meta = ErrorMetadata::builder().code(code).message("nope").build();
        Ok(SdkError::service_error(
            ReceiveMessageError::generic(meta),
            Response::new(
                StatusCode::try_from(400)?,
                aws_smithy_types::body::SdkBody::empty(),
            ),
        ))
    }

    #[test]
    fn expired_and_rejected_tokens_are_credential_failures() -> TestResult {
        for code in CREDENTIAL_CODES {
            let error = service_error(code)?;
            assert!(
                matches!(classify(&error), AwsError::Credentials(_)),
                "{code}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_failed_credentials_provider_is_a_credential_failure() {
        let error: SdkError<ReceiveMessageError, Response> = SdkError::construction_failure(
            CredentialsError::provider_error("the credential process exited with status 1"),
        );
        assert!(
            matches!(classify(&error), AwsError::Credentials(m) if m.contains("credential process"))
        );
    }

    #[test]
    fn closed_callbacks_conflicts_and_other_errors_are_told_apart() -> TestResult {
        assert_eq!(
            classify(&service_error("CallbackTimeoutException")?),
            AwsError::CallbackClosed
        );
        assert_eq!(
            classify(&service_error("ConditionalCheckFailedException")?),
            AwsError::Exists
        );
        assert!(matches!(
            classify(&service_error("AccessDenied")?),
            AwsError::Other(_)
        ));
        Ok(())
    }
}
