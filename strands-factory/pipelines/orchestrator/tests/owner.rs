//! `await_owner` against the SDK's local durable runner, and the packet item delivery reads.

#![expect(clippy::expect_used)] // reason: test assertions

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use aws_durable_execution_sdk::test_util::{CallbackReply, LocalRunner};
use aws_durable_execution_sdk::{BoxError, DurableContext};
use aws_sdk_dynamodb::types::AttributeValue;
use pipelines_orchestrator::owner::{
    AwaitError, OWNER_TIMEOUT, PacketStore, StoredNotice, StoredPacket, UnitReport, await_owner,
    notice_item, operation_name, packet_item, run_item,
};
use pipelines_protocol::inputs::{
    Decision, ItemChoice, OwnerDecision, Pipeline, StartRun, SubjectRef,
};
use pipelines_protocol::packet::{Details, Digest, Packet, Subject, Verdict};

#[derive(Clone, Default)]
struct MemoryStore(Arc<Mutex<Vec<StoredPacket>>>);

impl PacketStore for MemoryStore {
    async fn put(&self, packet: StoredPacket) -> Result<(), BoxError> {
        self.0.lock().expect("lock").push(packet);
        Ok(())
    }

    async fn decided(&self, _run_id: String, _seq: u32) -> Result<bool, BoxError> {
        Ok(false)
    }

    async fn put_digest(&self, _: Digest) -> Result<(), BoxError> {
        Err("no epics here".into())
    }

    async fn put_notice(&self, _: StoredNotice) -> Result<(), BoxError> {
        Ok(())
    }

    async fn start_run(&self, _: StartRun, _: String) -> Result<(), BoxError> {
        Err("no epics here".into())
    }

    async fn arm(&self, _: String, _: String, _: usize) -> Result<(), BoxError> {
        Err("no epics here".into())
    }

    async fn reports(&self, _: String) -> Result<Vec<UnitReport>, BoxError> {
        Err("no epics here".into())
    }

    async fn report(&self, _: String, _: UnitReport) -> Result<(), BoxError> {
        Err("no epics here".into())
    }

    async fn wake(&self, _: String) -> Result<(), BoxError> {
        Err("no epics here".into())
    }

    async fn completed_job(
        &self,
        _: String,
        _: String,
    ) -> Result<Option<pipelines_orchestrator::owner::CompletedJob>, BoxError> {
        Ok(None)
    }

    async fn put_completed_job(
        &self,
        _: String,
        _: String,
        _: pipelines_orchestrator::owner::CompletedJob,
    ) -> Result<(), BoxError> {
        Ok(())
    }

    async fn attempt(&self, _: String) -> Result<u32, BoxError> {
        Ok(0)
    }
}

fn packet() -> Packet {
    Packet {
        run_id: "r-1".into(),
        pipeline: "implement".into(),
        subject: Subject {
            repo: "acme/widgets".into(),
            number: 7,
            title: "Retry timeouts".into(),
            url: "https://github.com/acme/widgets/issues/7".into(),
        },
        verdict: Verdict::Ready,
        headline: "Ready to merge: retries timeouts (#7)".into(),
        needs_you: vec![],
        details: Details::default(),
        on_approve: vec![],
        thread: None,
    }
}

#[test]
fn a_unit_run_item_has_the_shape_the_pipelines_api_reads() -> Result<(), BoxError> {
    let start = StartRun {
        run_id: "u-1".into(),
        pipeline: Pipeline::Implement,
        subject: SubjectRef {
            repo: "acme/widgets".into(),
            number: 7,
            pull_request: false,
        },
        notes: None,
        trigger: "epic:r-1".into(),
        dedup_key: "r-1/png".into(),
        port_target: None,
        parent: None,
        origin: None,
    };
    let item: HashMap<_, _> = run_item(&start, "r-1", UNIX_EPOCH + Duration::from_secs(60))?
        .into_iter()
        .collect();
    assert_eq!(item["pk"], AttributeValue::S("run#u-1".into()));
    assert_eq!(item["sk"], AttributeValue::S("run".into()));
    assert_eq!(item["kind"], AttributeValue::S("run".into()));
    assert_eq!(item["pipeline"], AttributeValue::S("implement".into()));
    assert_eq!(item["parent"], AttributeValue::S("r-1".into()));
    assert_eq!(item["invoked"], AttributeValue::Bool(true));
    assert_eq!(item["notes"], AttributeValue::Null(true));
    assert_eq!(
        item["created_at"],
        AttributeValue::S("1970-01-01T00:01:00Z".into())
    );
    let AttributeValue::M(subject) = &item["subject"] else {
        panic!("subject is a map");
    };
    assert_eq!(subject["number"], AttributeValue::N("7".into()));
    assert_eq!(subject["pull_request"], AttributeValue::Bool(false));
    let AttributeValue::S(stored) = &item["start"] else {
        panic!("start is a string");
    };
    assert_eq!(serde_json::from_str::<StartRun>(stored)?, start);
    Ok(())
}

fn approved() -> OwnerDecision {
    OwnerDecision {
        decision: Decision::Approve,
        items: vec![ItemChoice {
            id: "dispute-1".into(),
            choice: "side with fixer".into(),
        }],
        decided_by: "slack:U123".into(),
    }
}

async fn run_one(runner: &LocalRunner, store: &MemoryStore) -> Result<OwnerDecision, String> {
    let store = store.clone();
    let result = runner
        .run(
            move |(): (), ctx: DurableContext| {
                let store = store.clone();
                async move {
                    let outcome =
                        await_owner(&ctx, &store, "r-1", 3, packet(), OWNER_TIMEOUT).await;
                    Ok::<_, BoxError>(outcome.map_err(|error| match error {
                        AwaitError::TimedOut(seq) => format!("timed-out {seq}"),
                        AwaitError::Operation { seq, source } => {
                            format!("operation {seq}: {source}")
                        }
                    }))
                }
            },
            (),
        )
        .await
        .expect("the run completes");
    result.output().cloned().expect("the handler returned")
}

#[tokio::test]
async fn the_packet_is_written_once_with_its_callback_and_the_decision_resumes_the_run() {
    let runner = LocalRunner::new().callback_for(
        operation_name(3),
        CallbackReply::success(&approved()).expect("reply"),
    );
    let store = MemoryStore::default();

    let outcome = run_one(&runner, &store).await;

    assert_eq!(outcome, Ok(approved()));
    let written = store.0.lock().expect("lock").clone();
    assert_eq!(
        written.len(),
        1,
        "replays must not write the packet again: {written:?}"
    );
    assert_eq!(written[0].run_id, "r-1");
    assert_eq!(written[0].seq, 3);
    assert_eq!(written[0].packet, packet());
    assert!(!written[0].callback_id.is_empty());
}

#[tokio::test]
async fn an_owner_who_never_decides_times_the_wait_out() {
    let runner = LocalRunner::new().callback_for(operation_name(3), CallbackReply::timeout());

    let outcome = run_one(&runner, &MemoryStore::default()).await;

    assert_eq!(outcome, Err("timed-out 3".into()));
}

#[test]
fn the_packet_item_is_keyed_for_delivery_and_awaits_the_owner() {
    let stored = StoredPacket {
        run_id: "r-1".into(),
        seq: 3,
        callback_id: "cb-1".into(),
        packet: packet(),
    };
    let item: HashMap<_, _> = packet_item(&stored, UNIX_EPOCH + Duration::from_secs(1_798_000_000))
        .expect("item")
        .into_iter()
        .collect();

    assert_eq!(item["pk"], AttributeValue::S("run#r-1".into()));
    assert_eq!(item["sk"], AttributeValue::S("packet#0000000003".into()));
    assert_eq!(item["run_id"], AttributeValue::S("r-1".into()));
    assert_eq!(item["seq"], AttributeValue::N("3".into()));
    assert_eq!(item["callback_id"], AttributeValue::S("cb-1".into()));
    assert_eq!(item["state"], AttributeValue::S("awaiting".into()));
    assert_eq!(
        item["created_at"],
        AttributeValue::S("2026-12-23T04:26:40Z".into())
    );
    let stored_packet: Packet =
        serde_json::from_str(item["packet"].as_s().expect("text")).expect("json");
    assert_eq!(stored_packet, packet());
}

#[test]
fn a_notice_is_a_control_item_delivery_streams() {
    let item: std::collections::HashMap<_, _> = notice_item(&StoredNotice {
        run_id: "r-1".into(),
        seq: 7,
        key: "needs_you/packet-1".into(),
        notice: pipelines_protocol::inputs::Notice::NeedsYou,
        facts: serde_json::json!({ "headline": "Needs you: a dispute" }),
    })
    .expect("an item")
    .into_iter()
    .collect();
    let s = |name: &str| item[name].as_s().expect("a string").clone();
    assert_eq!(s("pk"), "run#r-1");
    assert_eq!(s("sk"), "notice#0000000007");
    assert_eq!(s("notice"), "needs_you");
    assert_eq!(item["seq"].as_n().expect("a number"), "7");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&s("facts")).expect("json"),
        serde_json::json!({ "headline": "Needs you: a dispute" })
    );
}

#[test]
fn a_redrive_takes_over_the_same_packet_or_an_undecided_one() {
    use pipelines_orchestrator::owner::{Rebind, rebind};
    let awaiting = Some("awaiting");
    assert_eq!(
        rebind(Some("{}"), awaiting, false, "{}"),
        Some(Rebind::Same)
    );
    // A decided packet keeps its decision either way, but only the same packet takes it over.
    assert_eq!(
        rebind(Some("{}"), Some("decided"), true, "{}"),
        Some(Rebind::Same)
    );
    assert_eq!(rebind(Some("{\"a\":1}"), Some("decided"), true, "{}"), None);
    // Decided, and only shown differently: the decision names the same items.
    let old = r#"{"needs_you":[{"id":"question-1","summary":"long"}]}"#;
    let new = r#"{"needs_you":[{"id":"question-1","summary":"short","face":{}}]}"#;
    let other = r#"{"needs_you":[{"id":"question-2"}]}"#;
    assert_eq!(
        rebind(Some(old), Some("decided"), true, new),
        Some(Rebind::Same)
    );
    assert_eq!(rebind(Some(old), Some("decided"), true, other), None);
    // The owner hasn't decided: the new attempt's packet replaces the one shown.
    assert_eq!(
        rebind(Some("{\"a\":1}"), awaiting, false, "{}"),
        Some(Rebind::Replace)
    );
    assert_eq!(rebind(Some("{\"a\":1}"), awaiting, true, "{}"), None);
}
