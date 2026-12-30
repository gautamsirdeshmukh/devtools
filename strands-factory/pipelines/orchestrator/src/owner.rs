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

use pipelines_protocol::inputs::{OwnerDecision, StartRun};
use pipelines_protocol::packet::{Digest, Packet, UnitStatus};
use serde::{Deserialize, Serialize};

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

/// What a unit's run reported to its epic when it ended.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnitReport {
    /// The unit.
    pub unit: String,
    /// How it ended.
    pub status: UnitStatus,
}

/// The pipelines control table: packets for delivery, and what an epic and its unit runs share.
pub trait PacketStore: Clone + Send + Sync + 'static {
    /// Stores `packet`. Storing the same `(run_id, seq)` with the same callback twice keeps one.
    fn put(&self, packet: StoredPacket) -> impl Future<Output = Result<(), BoxError>> + Send;

    /// Whether the owner has decided packet `seq` of `run_id`.
    fn decided(
        &self,
        run_id: String,
        seq: u32,
    ) -> impl Future<Output = Result<bool, BoxError>> + Send;

    /// Stores the latest `digest` of an epic, which delivery keeps the owner's message in step
    /// with. Only the digest changes: the message it was delivered as stays recorded, so every
    /// version, from any attempt, edits that one message.
    fn put_digest(&self, digest: Digest) -> impl Future<Output = Result<(), BoxError>> + Send;

    /// Stores a milestone notice of a run, which delivery hands to the Slack head to wake the agent
    /// in the run's origin conversation. Storing the same `(run_id, seq)` twice keeps one, and a
    /// notice whose `key` the run already stored under another seq (an earlier attempt's, before
    /// a redrive) isn't stored at all: one notice per key, ever.
    fn put_notice(&self, notice: StoredNotice)
    -> impl Future<Output = Result<(), BoxError>> + Send;

    /// Starts a unit's run once: records it as a run of the epic `parent`, and starts its
    /// durable execution, named by its run id.
    fn start_run(
        &self,
        start: StartRun,
        parent: String,
    ) -> impl Future<Output = Result<(), BoxError>> + Send;

    /// Records the epic's current wake callback, which an ending unit completes. When more units
    /// have reported than the `known` the epic has already seen, completes it at once, so a unit
    /// that ended while the epic was busy is never missed.
    fn arm(
        &self,
        epic: String,
        callback_id: String,
        known: usize,
    ) -> impl Future<Output = Result<(), BoxError>> + Send;

    /// Every report the epic's units made so far.
    fn reports(
        &self,
        epic: String,
    ) -> impl Future<Output = Result<Vec<UnitReport>, BoxError>> + Send;

    /// Records how a unit ended, for its epic.
    fn report(
        &self,
        epic: String,
        report: UnitReport,
    ) -> impl Future<Output = Result<(), BoxError>> + Send;

    /// Wakes the epic: completes its current wake callback. A callback that is already closed
    /// is fine: the epic reads every report when it wakes.
    fn wake(&self, epic: String) -> impl Future<Output = Result<(), BoxError>> + Send;

    /// The completed job `op` of run `run_id`, from whichever attempt last completed it.
    fn completed_job(
        &self,
        run_id: String,
        op: String,
    ) -> impl Future<Output = Result<Option<CompletedJob>, BoxError>> + Send;

    /// Records that job `op` of run `run_id` completed, for later attempts to reuse.
    fn put_completed_job(
        &self,
        run_id: String,
        op: String,
        job: CompletedJob,
    ) -> impl Future<Output = Result<(), BoxError>> + Send;

    /// Which attempt of run `run_id` this is: 0 for its first execution, then one more for each
    /// redrive or retry (the run item's `attempt`).
    fn attempt(&self, run_id: String) -> impl Future<Output = Result<u32, BoxError>> + Send;
}

/// A job a run completed, kept so a later attempt of the same run can reuse it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CompletedJob {
    /// The SHA-256 of the job's input; `None` for a job recorded from an execution's history
    /// before inputs were recorded.
    pub digest: Option<String>,
    /// The attempt that ran it.
    pub attempt: u32,
    /// What its executor returned.
    pub result: pipelines_protocol::job::JobResult,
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

/// Whether `arn` is a Lambda function ARN qualified by a version or alias
/// (`arn:aws:lambda:<region>:<account>:function:<name>:<qualifier>`): the only form a durable
/// function can be invoked through.
#[must_use]
pub fn is_qualified_function_arn(arn: &str) -> bool {
    let parts: Vec<&str> = arn.split(':').collect();
    parts.len() == 8
        && parts[0] == "arn"
        && parts[2] == "lambda"
        && parts[5] == "function"
        && !parts[6].is_empty()
        && !parts[7].is_empty()
}

/// A run milestone for its origin conversation: control item `notice#<seq>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredNotice {
    /// The run.
    pub run_id: String,
    /// The run event the notice was recorded as.
    pub seq: u32,
    /// What the notice is about, which the run tells its origin once whatever its attempts:
    /// `needs_you/packet-<n>`, `plan_ready` or `finished`.
    pub key: String,
    /// The milestone.
    pub notice: pipelines_protocol::inputs::Notice,
    /// What the agent tells the owner: counts, titles, headlines. Small by construction.
    pub facts: serde_json::Value,
}

/// The wire name of a notice (`plan_ready`, `needs_you`, `finished`).
#[must_use]
pub fn notice_name(notice: pipelines_protocol::inputs::Notice) -> &'static str {
    use pipelines_protocol::inputs::Notice;
    match notice {
        Notice::PlanReady => "plan_ready",
        Notice::NeedsYou => "needs_you",
        Notice::Finished => "finished",
    }
}

/// The sort key of the claim on a notice's `key`, under its run's partition.
#[must_use]
pub fn notice_once_sk(key: &str) -> String {
    format!("once#notice#{key}")
}

/// The control-table item of `notice`.
///
/// # Errors
///
/// Returns an error when the notice doesn't serialize.
pub fn notice_item(notice: &StoredNotice) -> Result<Vec<(&'static str, AttributeValue)>, BoxError> {
    Ok(vec![
        ("pk", AttributeValue::S(format!("run#{}", notice.run_id))),
        (
            "sk",
            AttributeValue::S(format!("notice#{:010}", notice.seq)),
        ),
        ("run_id", AttributeValue::S(notice.run_id.clone())),
        ("seq", AttributeValue::N(notice.seq.to_string())),
        (
            "notice",
            AttributeValue::S(notice_name(notice.notice).into()),
        ),
        (
            "facts",
            AttributeValue::S(serde_json::to_string(&notice.facts)?),
        ),
    ])
}

/// How a redriven attempt takes over a packet an earlier attempt stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rebind {
    /// The same packet: it waits on the new attempt's callback.
    Same,
    /// A different packet the owner hasn't decided: it replaces the stored one, which delivery
    /// re-renders in place.
    Replace,
}

/// How a redriven attempt's `packet` (JSON) takes over the stored one (`stored`, in `state`,
/// `decided` or not), or `None` when it can't: the owner decided a packet that asked something
/// else.
///
/// A decided packet that differs only in how it shows the same items (their ids, in order) is
/// taken over as it is: the owner's decision names those items.
#[must_use]
pub fn rebind(
    stored: Option<&str>,
    state: Option<&str>,
    decided: bool,
    packet: &str,
) -> Option<Rebind> {
    fn items(packet: &str) -> Option<Vec<serde_json::Value>> {
        let value: serde_json::Value = serde_json::from_str(packet).ok()?;
        Some(
            value
                .get("needs_you")?
                .as_array()?
                .iter()
                .map(|item| item.get("id").cloned().unwrap_or_default())
                .collect(),
        )
    }
    if stored == Some(packet) {
        Some(Rebind::Same)
    } else if state == Some("awaiting") && !decided {
        Some(Rebind::Replace)
    } else if stored
        .and_then(items)
        .is_some_and(|ids| Some(ids) == items(packet))
    {
        Some(Rebind::Same)
    } else {
        None
    }
}

/// Stores packets in the pipelines control table: partition key `pk` (`run#<run_id>`), sort key
/// `sk` (`packet#<seq>`, zero-padded to 10 digits).
#[derive(Clone, Debug)]
pub struct DynamoPacketStore {
    client: aws_sdk_dynamodb::Client,
    table: String,
    orchestrator: Option<(aws_sdk_lambda::Client, String)>,
}

impl DynamoPacketStore {
    /// A packet store in `table`.
    #[must_use]
    pub fn new(client: aws_sdk_dynamodb::Client, table: impl Into<String>) -> Self {
        Self {
            client,
            table: table.into(),
            orchestrator: None,
        }
    }

    /// Unit runs start as durable executions of `function`, and epics are woken through its
    /// callbacks.
    #[must_use]
    pub fn with_orchestrator(mut self, lambda: aws_sdk_lambda::Client, function: String) -> Self {
        self.orchestrator = Some((lambda, function));
        self
    }

    fn orchestrator(&self) -> Result<&(aws_sdk_lambda::Client, String), BoxError> {
        self.orchestrator
            .as_ref()
            .ok_or_else(|| "this packet store can't start or wake runs".into())
    }

    async fn complete(&self, callback_id: &str) -> Result<(), BoxError> {
        self.complete_with(callback_id, "null".into()).await
    }

    async fn complete_with(&self, callback_id: &str, result: String) -> Result<(), BoxError> {
        let (lambda, _) = self.orchestrator()?;
        match lambda
            .send_durable_execution_callback_success()
            .callback_id(callback_id)
            .result(aws_sdk_lambda::primitives::Blob::new(result))
            .send()
            .await
        {
            Ok(_) => Ok(()),
            Err(error)
                if error.as_service_error().is_some_and(|e| {
                    e.is_callback_timeout_exception() || e.is_resource_not_found_exception()
                }) =>
            {
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }
}

fn item_key(packet: &StoredPacket) -> [(&'static str, AttributeValue); 2] {
    [
        ("pk", AttributeValue::S(format!("run#{}", packet.run_id))),
        (
            "sk",
            AttributeValue::S(format!("packet#{:010}", packet.seq)),
        ),
    ]
}

/// The control-table item of a unit's run, as the Pipelines API writes the runs it starts.
///
/// # Errors
///
/// Returns an error when the request doesn't serialize or `now` doesn't format.
pub fn run_item(
    start: &StartRun,
    parent: &str,
    now: SystemTime,
) -> Result<Vec<(&'static str, AttributeValue)>, BoxError> {
    let created_at =
        DateTime::from_secs(DateTime::from(now).secs()).fmt(DateTimeFormat::DateTime)?;
    let subject = std::collections::HashMap::from([
        (
            "repo".to_owned(),
            AttributeValue::S(start.subject.repo.clone()),
        ),
        (
            "number".to_owned(),
            AttributeValue::N(start.subject.number.to_string()),
        ),
        (
            "pull_request".to_owned(),
            AttributeValue::Bool(start.subject.pull_request),
        ),
    ]);
    Ok(vec![
        ("pk", AttributeValue::S(format!("run#{}", start.run_id))),
        ("sk", AttributeValue::S("run".into())),
        ("kind", AttributeValue::S("run".into())),
        ("run_id", AttributeValue::S(start.run_id.clone())),
        ("created_at", AttributeValue::S(created_at)),
        (
            "pipeline",
            AttributeValue::S(
                serde_json::to_value(start.pipeline)?
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            ),
        ),
        ("subject", AttributeValue::M(subject)),
        (
            "notes",
            start
                .notes
                .clone()
                .map_or(AttributeValue::Null(true), AttributeValue::S),
        ),
        ("trigger", AttributeValue::S(start.trigger.clone())),
        ("dedup_key", AttributeValue::S(start.dedup_key.clone())),
        ("start", AttributeValue::S(serde_json::to_string(start)?)),
        ("invoked", AttributeValue::Bool(true)),
        ("parent", AttributeValue::S(parent.to_owned())),
    ])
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

impl DynamoPacketStore {
    fn job_key(run_id: &str, op: &str) -> [(&'static str, AttributeValue); 2] {
        [
            ("pk", AttributeValue::S(format!("run#{run_id}"))),
            ("sk", AttributeValue::S(format!("job#{op}"))),
        ]
    }
}

impl DynamoPacketStore {
    /// Points the stored packet at `packet`'s callback, `how` [`rebind`] says; for a
    /// [`Rebind::Replace`], also replaces its content and bumps its revision. Conditional on the
    /// item still holding the `stored` callback, and for a replacement, still undecided.
    async fn take_over(
        &self,
        packet: &StoredPacket,
        stored: Option<String>,
        how: Rebind,
        json: String,
    ) -> Result<(), BoxError> {
        let same = how == Rebind::Same;
        let mut rebind = self
            .client
            .update_item()
            .table_name(&self.table)
            .expression_attribute_values(":new", AttributeValue::S(packet.callback_id.clone()));
        for (name, value) in item_key(packet) {
            rebind = rebind.key(name, value);
        }
        let mut conditions = Vec::new();
        if let Some(old) = stored {
            conditions.push("callback_id = :old");
            rebind = rebind.expression_attribute_values(":old", AttributeValue::S(old));
        }
        if same {
            rebind = rebind.update_expression("SET callback_id = :new");
        } else {
            conditions.push("#state = :awaiting AND attribute_not_exists(#decision)");
            rebind = rebind
                .update_expression(
                    "SET callback_id = :new, #packet = :packet, \
                     #revision = if_not_exists(#revision, :zero) + :one",
                )
                .expression_attribute_names("#state", "state")
                .expression_attribute_names("#decision", "decision")
                .expression_attribute_names("#packet", "packet")
                .expression_attribute_names("#revision", "revision")
                .expression_attribute_values(":awaiting", AttributeValue::S("awaiting".into()))
                .expression_attribute_values(":packet", AttributeValue::S(json))
                .expression_attribute_values(":zero", AttributeValue::N("0".into()))
                .expression_attribute_values(":one", AttributeValue::N("1".into()));
        }
        if !conditions.is_empty() {
            rebind = rebind.condition_expression(conditions.join(" AND "));
        }
        rebind.send().await?;
        Ok(())
    }
}

impl PacketStore for DynamoPacketStore {
    async fn completed_job(
        &self,
        run_id: String,
        op: String,
    ) -> Result<Option<CompletedJob>, BoxError> {
        let mut get = self
            .client
            .get_item()
            .table_name(&self.table)
            .consistent_read(true);
        for (name, value) in Self::job_key(&run_id, &op) {
            get = get.key(name, value);
        }
        let item = get.send().await?;
        let Some(entry) = item
            .item()
            .and_then(|i| i.get("entry"))
            .and_then(|v| v.as_s().ok())
        else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(entry)?))
    }

    async fn put_completed_job(
        &self,
        run_id: String,
        op: String,
        job: CompletedJob,
    ) -> Result<(), BoxError> {
        let mut put = self.client.put_item().table_name(&self.table);
        for (name, value) in Self::job_key(&run_id, &op) {
            put = put.item(name, value);
        }
        put.item("kind", AttributeValue::S("completed_job".into()))
            .item("run_id", AttributeValue::S(run_id))
            .item("attempt", AttributeValue::N(job.attempt.to_string()))
            .item("entry", AttributeValue::S(serde_json::to_string(&job)?))
            .send()
            .await?;
        Ok(())
    }

    async fn attempt(&self, run_id: String) -> Result<u32, BoxError> {
        let item = self
            .client
            .get_item()
            .table_name(&self.table)
            .key("pk", AttributeValue::S(format!("run#{run_id}")))
            .key("sk", AttributeValue::S("run".into()))
            .consistent_read(true)
            .send()
            .await?;
        Ok(item
            .item()
            .and_then(|i| i.get("attempt"))
            .and_then(|v| v.as_n().ok())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0))
    }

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
        let field = |name: &str| {
            existing
                .item()
                .and_then(|item| item.get(name))
                .and_then(|value| value.as_s().ok())
                .cloned()
        };
        let stored = field("callback_id");
        if stored.as_ref() == Some(&packet.callback_id) {
            return Ok(());
        }
        // A redriven attempt replays to the same packet: the one the owner was shown now waits on
        // this attempt's callback, and a decision already recorded on it completes that callback.
        // A packet the owner hasn't decided may differ: this attempt asks what it asks, the
        // stored packet becomes this attempt's, and its bumped revision has delivery re-render
        // the owner's message in place.
        let json = serde_json::to_string(&packet.packet)?;
        let decided = existing
            .item()
            .is_none_or(|item| item.contains_key("decision"));
        let Some(how) = rebind(
            field("packet").as_deref(),
            field("state").as_deref(),
            decided,
            &json,
        ) else {
            return Err(format!(
                "packet {} of run {} already exists for another wait, and the owner decided it",
                packet.seq, packet.run_id
            )
            .into());
        };
        self.take_over(&packet, stored, how, json).await?;
        if let Some(decision) = field("decision") {
            self.complete_with(&packet.callback_id, decision).await?;
        }
        Ok(())
    }

    async fn put_notice(&self, notice: StoredNotice) -> Result<(), BoxError> {
        // Claim the key for this seq first: a retry of this write finds its own claim, and any
        // other attempt's notice of the same key finds the claim taken and stores nothing.
        let claimed = self
            .client
            .put_item()
            .table_name(&self.table)
            .item("pk", AttributeValue::S(format!("run#{}", notice.run_id)))
            .item("sk", AttributeValue::S(notice_once_sk(&notice.key)))
            .item("seq", AttributeValue::N(notice.seq.to_string()))
            .condition_expression("attribute_not_exists(pk) OR seq = :seq")
            .expression_attribute_values(":seq", AttributeValue::N(notice.seq.to_string()))
            .send()
            .await;
        match claimed {
            Ok(_) => {}
            Err(error)
                if error.as_service_error().is_some_and(
                    aws_sdk_dynamodb::operation::put_item::PutItemError::is_conditional_check_failed_exception,
                ) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        }
        let mut request = self
            .client
            .put_item()
            .table_name(&self.table)
            .condition_expression("attribute_not_exists(pk)");
        for (name, value) in notice_item(&notice)? {
            request = request.item(name, value);
        }
        match request.send().await {
            Ok(_) => Ok(()),
            // A retried write whose first attempt landed: the notice is already stored.
            Err(error)
                if error.as_service_error().is_some_and(
                    aws_sdk_dynamodb::operation::put_item::PutItemError::is_conditional_check_failed_exception,
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn decided(&self, run_id: String, seq: u32) -> Result<bool, BoxError> {
        let item = self
            .client
            .get_item()
            .table_name(&self.table)
            .consistent_read(true)
            .key("pk", AttributeValue::S(format!("run#{run_id}")))
            .key("sk", AttributeValue::S(format!("packet#{seq:010}")))
            .projection_expression("#state")
            .expression_attribute_names("#state", "state")
            .send()
            .await?;
        Ok(matches!(
            item.item().and_then(|i| i.get("state")),
            Some(AttributeValue::S(state)) if state == "decided"
        ))
    }

    async fn put_digest(&self, digest: Digest) -> Result<(), BoxError> {
        // An update, never a put: a put would drop the recorded `delivery`, and delivery would
        // post the epic's digest as a new message on every version.
        self.client
            .update_item()
            .table_name(&self.table)
            .key("pk", AttributeValue::S(format!("run#{}", digest.run_id)))
            .key("sk", AttributeValue::S("digest".into()))
            .update_expression("SET run_id = :run, version = :version, digest = :digest")
            // An older update arriving late never replaces a newer one.
            .condition_expression("attribute_not_exists(version) OR version < :version")
            .expression_attribute_values(":run", AttributeValue::S(digest.run_id.clone()))
            .expression_attribute_values(":version", AttributeValue::N(digest.version.to_string()))
            .expression_attribute_values(
                ":digest",
                AttributeValue::S(serde_json::to_string(&digest)?),
            )
            .send()
            .await
            .map(drop)
            .or_else(|error| {
                if error.as_service_error().is_some_and(
                    aws_sdk_dynamodb::operation::update_item::UpdateItemError::is_conditional_check_failed_exception,
                ) {
                    Ok(())
                } else {
                    Err(error.into())
                }
            })
    }

    async fn start_run(&self, start: StartRun, parent: String) -> Result<(), BoxError> {
        let (lambda, function) = self.orchestrator()?;
        let mut put = self
            .client
            .put_item()
            .table_name(&self.table)
            .condition_expression("attribute_not_exists(pk)");
        for (name, value) in run_item(&start, &parent, SystemTime::now())? {
            put = put.item(name, value);
        }
        if let Err(error) = put.send().await
            && !error.as_service_error().is_some_and(
                aws_sdk_dynamodb::operation::put_item::PutItemError::is_conditional_check_failed_exception,
            )
        {
            return Err(error.into());
        }
        match lambda
            .invoke()
            .function_name(function)
            .invocation_type(aws_sdk_lambda::types::InvocationType::Event)
            .durable_execution_name(&start.run_id)
            .payload(aws_sdk_lambda::primitives::Blob::new(serde_json::to_vec(&start)?))
            .send()
            .await
        {
            Ok(_) => Ok(()),
            // The same name with the same payload: the run already started.
            Err(error)
                if error
                    .as_service_error()
                    .is_some_and(aws_sdk_lambda::operation::invoke::InvokeError::is_durable_execution_already_started_exception) =>
            {
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn arm(&self, epic: String, callback_id: String, known: usize) -> Result<(), BoxError> {
        self.client
            .put_item()
            .table_name(&self.table)
            .item("pk", AttributeValue::S(format!("run#{epic}")))
            .item("sk", AttributeValue::S("wake".into()))
            .item("callback_id", AttributeValue::S(callback_id.clone()))
            .send()
            .await?;
        if self.reports(epic).await?.len() > known {
            self.complete(&callback_id).await?;
        }
        Ok(())
    }

    async fn reports(&self, epic: String) -> Result<Vec<UnitReport>, BoxError> {
        let mut reports = Vec::new();
        let mut start = None;
        loop {
            let page = self
                .client
                .query()
                .table_name(&self.table)
                .consistent_read(true)
                .key_condition_expression("pk = :pk AND begins_with(sk, :unit)")
                .expression_attribute_values(":pk", AttributeValue::S(format!("run#{epic}")))
                .expression_attribute_values(":unit", AttributeValue::S("unit#".into()))
                .set_exclusive_start_key(start)
                .send()
                .await?;
            for item in page.items() {
                if let Some(AttributeValue::S(report)) = item.get("report") {
                    reports.push(serde_json::from_str(report)?);
                }
            }
            match page.last_evaluated_key() {
                Some(key) => start = Some(key.clone()),
                None => return Ok(reports),
            }
        }
    }

    async fn report(&self, epic: String, report: UnitReport) -> Result<(), BoxError> {
        self.client
            .put_item()
            .table_name(&self.table)
            .item("pk", AttributeValue::S(format!("run#{epic}")))
            .item("sk", AttributeValue::S(format!("unit#{}", report.unit)))
            .item("report", AttributeValue::S(serde_json::to_string(&report)?))
            .send()
            .await?;
        Ok(())
    }

    async fn wake(&self, epic: String) -> Result<(), BoxError> {
        let item = self
            .client
            .get_item()
            .table_name(&self.table)
            .consistent_read(true)
            .key("pk", AttributeValue::S(format!("run#{epic}")))
            .key("sk", AttributeValue::S("wake".into()))
            .send()
            .await?;
        match item.item().and_then(|i| i.get("callback_id")) {
            Some(AttributeValue::S(id)) => self.complete(id).await,
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod qualified_tests {
    use super::is_qualified_function_arn;

    #[test]
    fn only_a_version_or_alias_arn_is_qualified() {
        let base = "arn:aws:lambda:us-east-1:111111111111:function:example-pipelines-orchestrator";
        assert!(is_qualified_function_arn(&format!("{base}:live")));
        assert!(is_qualified_function_arn(&format!("{base}:7")));
        assert!(!is_qualified_function_arn(base));
        assert!(!is_qualified_function_arn("example-pipelines-orchestrator"));
        assert!(!is_qualified_function_arn(&format!("{base}:")));
    }
}
