//! Waiting for the owner: hand a packet to delivery with its callback, and suspend until the
//! owner decides.
//!
//! [`await_owner`] creates the packet's callback and, as the callback's submitter, writes the
//! packet together with the callback id to the pipelines control table. Writing is the whole
//! hand-over: the table's stream tells delivery about the new packet, delivery posts it, and the
//! Pipelines API completes the callback with the owner's [`OwnerDecision`] (first decision wins).
//! The callback id never leaves the factory.

use std::future::Future;
use std::time::{Duration, SystemTime};

use aws_durable_execution_sdk::{
    BoxError, CallbackErrorKind, DurableContext, OperationError, OperationErrorKind,
};
use aws_sdk_dynamodb::primitives::{DateTime, DateTimeFormat};
use aws_sdk_dynamodb::types::AttributeValue;

use pipelines_protocol::inputs::OwnerDecision;
use pipelines_protocol::packet::Packet;

/// The longest a packet waits for the owner, which is also how long its decision tokens stay
/// valid. A wait may be shorter, to keep a long run inside its execution limit.
pub const OWNER_TIMEOUT: Duration = Duration::from_secs(14 * 24 * 3600);

/// A packet as it is handed to delivery.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredPacket {
    /// The run.
    pub run_id: String,
    /// The packet's position among the run's packets, assigned by the pipeline.
    pub seq: u32,
    /// The callback the owner's decision completes.
    pub callback_id: String,
    /// The packet.
    pub packet: Packet,
}

/// Stores packets for delivery.
pub trait PacketStore: Clone + Send + Sync + 'static {
    /// Stores `packet`. Storing the same `(run_id, seq)` with the same callback twice keeps one.
    fn put(&self, packet: StoredPacket) -> impl Future<Output = Result<(), BoxError>> + Send;
}

/// Why no decision arrived.
#[derive(Debug, thiserror::Error)]
pub enum AwaitError {
    /// The owner didn't decide within the wait's timeout.
    #[error("packet {0} timed out waiting for the owner")]
    TimedOut(u32),
    /// Writing the packet failed every retry, or the callback failed.
    #[error("packet {seq}: {source}")]
    Operation {
        /// The packet.
        seq: u32,
        /// The underlying error.
        #[source]
        source: OperationError,
    },
}

/// The durable operation name of packet `seq`'s wait.
#[must_use]
pub fn operation_name(seq: u32) -> String {
    format!("owner/{seq}")
}

/// Hands `packet` to delivery as packet `seq` of `run_id` and suspends until the owner decides,
/// for at most `timeout`, which is capped at [`OWNER_TIMEOUT`].
///
/// The write is retried with the SDK's default strategy. On replay, a decided wait returns its
/// recorded decision without writing the packet again.
///
/// # Errors
///
/// Returns [`AwaitError::TimedOut`] after the timeout, and [`AwaitError::Operation`] when the
/// write fails every retry or the callback fails.
pub async fn await_owner<S: PacketStore>(
    ctx: &DurableContext,
    store: &S,
    run_id: &str,
    seq: u32,
    packet: Packet,
    timeout: Duration,
) -> Result<OwnerDecision, AwaitError> {
    let store = store.clone();
    let run_id = run_id.to_owned();
    ctx.wait_for_callback::<OwnerDecision>(move |_step, callback_id| async move {
        store
            .put(StoredPacket {
                run_id,
                seq,
                callback_id,
                packet,
            })
            .await
    })
    .name(operation_name(seq))
    .timeout(timeout.min(OWNER_TIMEOUT))
    .await
    .map_err(|source| match source.kind() {
        OperationErrorKind::Callback(callback)
            if matches!(callback.kind(), CallbackErrorKind::TimedOut { .. }) =>
        {
            AwaitError::TimedOut(seq)
        }
        _ => AwaitError::Operation { seq, source },
    })
}

/// Stores packets in the pipelines control table: partition key `pk` (`run#<run_id>`), sort key
/// `sk` (`packet#<seq>`, zero-padded to 10 digits).
#[derive(Clone, Debug)]
pub struct DynamoPacketStore {
    client: aws_sdk_dynamodb::Client,
    table: String,
}

impl DynamoPacketStore {
    /// A packet store in `table`.
    #[must_use]
    pub fn new(client: aws_sdk_dynamodb::Client, table: impl Into<String>) -> Self {
        Self {
            client,
            table: table.into(),
        }
    }
}

/// The control-table item for `packet`, created at `now`.
///
/// # Errors
///
/// Returns an error when the packet doesn't serialize or `now` is outside the range a `DateTime` formats.
pub fn packet_item(
    packet: &StoredPacket,
    now: SystemTime,
) -> Result<Vec<(&'static str, AttributeValue)>, BoxError> {
    let created_at =
        DateTime::from_secs(DateTime::from(now).secs()).fmt(DateTimeFormat::DateTime)?;
    Ok(vec![
        ("pk", AttributeValue::S(format!("run#{}", packet.run_id))),
        (
            "sk",
            AttributeValue::S(format!("packet#{:010}", packet.seq)),
        ),
        ("run_id", AttributeValue::S(packet.run_id.clone())),
        ("seq", AttributeValue::N(packet.seq.to_string())),
        ("callback_id", AttributeValue::S(packet.callback_id.clone())),
        (
            "packet",
            AttributeValue::S(serde_json::to_string(&packet.packet)?),
        ),
        ("created_at", AttributeValue::S(created_at)),
        ("state", AttributeValue::S("awaiting".into())),
    ])
}

impl PacketStore for DynamoPacketStore {
    async fn put(&self, packet: StoredPacket) -> Result<(), BoxError> {
        let item = packet_item(&packet, SystemTime::now())?;
        let key: Vec<_> = item
            .iter()
            .filter(|(name, _)| matches!(*name, "pk" | "sk"))
            .cloned()
            .collect();
        let mut request = self
            .client
            .put_item()
            .table_name(&self.table)
            .condition_expression("attribute_not_exists(pk)");
        for (name, value) in item {
            request = request.item(name, value);
        }
        let Err(error) = request.send().await else {
            return Ok(());
        };
        if !error
            .as_service_error()
            .is_some_and(aws_sdk_dynamodb::operation::put_item::PutItemError::is_conditional_check_failed_exception)
        {
            return Err(error.into());
        }
        // The packet exists. A retried write of this same wait (its first attempt landed) is done;
        // the item may already carry the owner's decision, so it is never overwritten.
        let mut get = self
            .client
            .get_item()
            .table_name(&self.table)
            .consistent_read(true);
        for (name, value) in key {
            get = get.key(name, value);
        }
        let existing = get.send().await?;
        let stored = existing
            .item()
            .and_then(|item| item.get("callback_id"))
            .and_then(|value| value.as_s().ok());
        if stored == Some(&packet.callback_id) {
            Ok(())
        } else {
            Err(format!(
                "packet {} of run {} already exists for another wait",
                packet.seq, packet.run_id
            )
            .into())
        }
    }
}
