//! `await_owner` against the SDK's local durable runner, and the packet item delivery reads.

#![expect(clippy::expect_used)] // reason: test assertions

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use aws_durable_execution_sdk::test_util::{CallbackReply, LocalRunner};
use aws_durable_execution_sdk::{BoxError, DurableContext};
use aws_sdk_dynamodb::types::AttributeValue;
use pipelines_orchestrator::owner::{
    AwaitError, OWNER_TIMEOUT, PacketStore, StoredPacket, await_owner, operation_name, packet_item,
};
use pipelines_protocol::inputs::{Decision, ItemChoice, OwnerDecision};
use pipelines_protocol::packet::{Details, Packet, Subject, Verdict};

#[derive(Clone, Default)]
struct MemoryStore(Arc<Mutex<Vec<StoredPacket>>>);

impl PacketStore for MemoryStore {
    async fn put(&self, packet: StoredPacket) -> Result<(), BoxError> {
        self.0.lock().expect("lock").push(packet);
        Ok(())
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
    }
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
