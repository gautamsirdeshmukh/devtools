//! The run record: what each run did, readable by the Slack head, the portal and Desktop.
//!
//! Every write happens inside a durable step, so a replay never writes an event twice and a
//! retried write keeps its sequence number.

use std::future::Future;
use std::time::SystemTime;

use aws_durable_execution_sdk::{BoxError, DurableContext, OperationError};
use aws_sdk_dynamodb::primitives::{DateTime, DateTimeFormat};
use aws_sdk_dynamodb::types::AttributeValue;
use serde::{Deserialize, Serialize};

/// One thing that happened in a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    /// The run.
    pub run_id: String,
    /// The event's position in the run, starting at 0. Assigned by the pipeline, which runs
    /// deterministically, so replays assign the same numbers.
    pub seq: u32,
    /// What happened, such as `dispatched`, `completed`, `gate_failed` or `awaiting_owner`.
    pub kind: String,
    /// The step and role the event is about, if any.
    #[serde(default)]
    pub job: Option<String>,
    /// Event-specific detail.
    #[serde(default)]
    pub detail: serde_json::Value,
}

/// Stores run events.
pub trait RunLog: Clone + Send + Sync + 'static {
    /// Stores `event`. Storing the same `(run_id, seq)` twice keeps one event.
    fn put(&self, event: RunEvent) -> impl Future<Output = Result<(), BoxError>> + Send;
}

/// Stores run events in `DynamoDB`: partition key `run_id`, sort key `seq`, and `at`, when the
/// event was written (RFC 3339, UTC), for timelines.
#[derive(Clone, Debug)]
pub struct DynamoRunLog {
    client: aws_sdk_dynamodb::Client,
    table: String,
}

impl DynamoRunLog {
    /// A run log in `table`.
    #[must_use]
    pub fn new(client: aws_sdk_dynamodb::Client, table: impl Into<String>) -> Self {
        Self {
            client,
            table: table.into(),
        }
    }
}

impl RunLog for DynamoRunLog {
    async fn put(&self, event: RunEvent) -> Result<(), BoxError> {
        let mut request = self
            .client
            .put_item()
            .table_name(&self.table)
            .item("run_id", AttributeValue::S(event.run_id))
            .item("seq", AttributeValue::N(event.seq.to_string()))
            .item("kind", AttributeValue::S(event.kind))
            .item("at", AttributeValue::S(written_at(SystemTime::now())?))
            .item(
                "detail",
                AttributeValue::S(serde_json::to_string(&event.detail)?),
            );
        if let Some(job) = event.job {
            request = request.item("job", AttributeValue::S(job));
        }
        request.send().await?;
        Ok(())
    }
}

/// `now` as the run log writes it: RFC 3339 in UTC, to the second.
///
/// # Errors
///
/// Returns an error when `now` is outside the range a `DateTime` formats.
pub fn written_at(now: SystemTime) -> Result<String, BoxError> {
    let secs = DateTime::from(now).secs();
    Ok(DateTime::from_secs(secs).fmt(DateTimeFormat::DateTime)?)
}

/// Records `event` in `log` as a durable step named after its sequence number.
///
/// # Errors
///
/// Returns the step's error when the write fails every retry.
pub async fn record<L: RunLog>(
    ctx: &DurableContext,
    log: &L,
    event: RunEvent,
) -> Result<(), OperationError> {
    let name = format!("record/{}", event.seq);
    let log = log.clone();
    ctx.step(move |_| async move { log.put(event).await })
        .name(name)
        .await
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::written_at;

    #[test]
    fn written_at_is_rfc3339_utc_to_the_second() -> Result<(), aws_durable_execution_sdk::BoxError>
    {
        let now = UNIX_EPOCH + Duration::from_millis(1_797_724_326_279);
        assert_eq!(written_at(now)?, "2026-12-19T23:52:06Z");
        Ok(())
    }
}
