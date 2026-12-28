//! Dispatching a job: send it, suspend, and resume when its executor reports.

use std::time::Duration;

use aws_durable_execution_sdk::{
    CallbackErrorKind, DurableContext, OperationError, OperationErrorKind,
};

use crate::transport::Transport;
use pipelines_protocol::job::{InvalidLimits, Job, JobEnvelope, JobResult};

/// Why a dispatched job produced no result.
#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    /// The job's limits can't bound it, so it was never sent.
    #[error(transparent)]
    InvalidLimits(#[from] InvalidLimits),
    /// The job ran past its timeout.
    #[error("job {0} timed out")]
    TimedOut(String),
    /// The executor stopped sending heartbeats: it crashed, lost its credentials, or was
    /// stopped. The job may be sent again.
    #[error("job {0} stopped sending heartbeats")]
    HeartbeatLost(String),
    /// The executor reported that it could not run the job.
    #[error("job {job} failed in its executor: {message}")]
    ExecutorFailed {
        /// The job's operation name.
        job: String,
        /// The executor's message.
        message: String,
    },
    /// Any other durable-operation failure, including a hand-over that failed every retry.
    #[error("job {job}: {source}")]
    Operation {
        /// The job's operation name.
        job: String,
        /// The underlying error.
        #[source]
        source: OperationError,
    },
}

impl DispatchError {
    fn from_operation(job: String, error: OperationError) -> Self {
        match error.kind() {
            OperationErrorKind::Callback(callback) => match callback.kind() {
                CallbackErrorKind::TimedOut { .. } => Self::TimedOut(job),
                CallbackErrorKind::HeartbeatTimedOut { .. } => Self::HeartbeatLost(job),
                CallbackErrorKind::ExternalFailure { .. } => {
                    let message = error
                        .wire()
                        .and_then(|wire| wire.error_message())
                        .unwrap_or("no message")
                        .to_owned();
                    Self::ExecutorFailed { job, message }
                }
                _ => Self::Operation { job, source: error },
            },
            _ => Self::Operation { job, source: error },
        }
    }
}

/// Sends `job` through `transport` and suspends until its executor completes the callback.
///
/// The hand-over is retried with the SDK's default strategy. While the job runs, the function
/// is suspended and not billed. On replay, a completed dispatch returns its recorded result
/// without sending the job again.
///
/// # Errors
///
/// Returns a [`DispatchError`] when the limits are invalid, the job times out or goes silent,
/// the executor fails the callback, or the hand-over fails every retry.
pub async fn dispatch<T: Transport>(
    ctx: &DurableContext,
    transport: &T,
    job: Job,
) -> Result<JobResult, DispatchError> {
    let limits = job.limits.validate()?;
    let name = job.operation_name();
    let transport = transport.clone();
    let submitted = job;
    ctx.wait_for_callback::<JobResult>(move |_step, callback_id| async move {
        transport
            .send(JobEnvelope {
                job: submitted,
                callback_id,
            })
            .await
    })
    .name(name.clone())
    .timeout(Duration::from_secs(limits.timeout_secs))
    .heartbeat_timeout(Duration::from_secs(limits.heartbeat_secs))
    .await
    .map_err(|error| DispatchError::from_operation(name, error))
}
