//! The poller: message lifecycle, supervision and pausing on failed credentials.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::{Kit, LIMITS, MemCallbacks, MemQueue, TestResult, lock};
use pipelines_protocol::job::{Executor, Limits};
use pipelines_worker::poller::Poller;
use tokio_util::sync::CancellationToken;

struct Rig {
    kit: Kit,
    queue: Arc<MemQueue>,
    callbacks: Arc<MemCallbacks>,
    poller: Arc<Poller>,
}

fn rig(visibility: Duration) -> Result<Rig, String> {
    rig_with(visibility, 8)
}

fn rig_with(visibility: Duration, concurrency: usize) -> Result<Rig, String> {
    let kit = Kit::new()?;
    let queue = Arc::new(MemQueue::default());
    let callbacks = Arc::new(MemCallbacks::default());
    let poller = Poller::new(
        kit.worker.clone(),
        queue.clone(),
        callbacks.clone(),
        concurrency,
        visibility,
    );
    Ok(Rig {
        kit,
        queue,
        callbacks,
        poller,
    })
}

/// Runs the poller until `done` holds or ten seconds pass, then shuts it down.
async fn poll_until(rig: &Rig, done: impl Fn(&Rig) -> bool) -> bool {
    let shutdown = CancellationToken::new();
    let running = tokio::spawn(Arc::clone(&rig.poller).run(shutdown.clone()));
    let mut reached = false;
    for _ in 0..500 {
        if done(rig) {
            reached = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    shutdown.cancel();
    let _ = running.await;
    reached
}

#[tokio::test]
async fn a_job_is_run_completed_and_then_deleted() -> TestResult {
    let rig = rig(Duration::from_secs(300))?;
    rig.kit.plan("claude", &["ok"])?;
    let job = Kit::job("planner", "plan", rig.kit.planner_input(), LIMITS);
    rig.queue.push(Kit::envelope(job, "cb-1"), "r-1");
    assert!(poll_until(&rig, |r| !lock(&r.queue.deleted).is_empty()).await);
    let succeeded = lock(&rig.callbacks.succeeded).clone();
    assert_eq!(succeeded.len(), 1);
    assert_eq!(succeeded[0].0, "cb-1");
    assert_eq!(succeeded[0].1["outcome"]["status"], "completed");
    assert_eq!(
        succeeded[0].1["measured"]["hop"]["model"],
        "claude-fable-5-2"
    );
    assert_eq!(*lock(&rig.queue.deleted), ["r-1"]);
    assert!(
        *lock(&rig.callbacks.heartbeats) >= 1,
        "the job was probed before it ran"
    );
    Ok(())
}

#[tokio::test]
async fn a_closed_callback_is_deleted_without_running() -> TestResult {
    let rig = rig(Duration::from_secs(300))?;
    lock(&rig.callbacks.closed).push("cb-done".into());
    let job = Kit::job("planner", "plan", rig.kit.planner_input(), LIMITS);
    rig.queue.push(Kit::envelope(job, "cb-done"), "r-1");
    assert!(poll_until(&rig, |r| !lock(&r.queue.deleted).is_empty()).await);
    assert!(rig.kit.calls("claude").is_empty());
    assert!(lock(&rig.callbacks.succeeded).is_empty());
    Ok(())
}

#[tokio::test]
async fn unusable_messages_fail_their_callback_or_are_left_for_the_dlq() -> TestResult {
    let rig = rig(Duration::from_secs(300))?;
    let mut sandbox = Kit::job("gates", "gates", serde_json::json!({}), LIMITS);
    sandbox.executor = Executor::Sandbox;
    rig.queue
        .push(Kit::envelope(sandbox, "cb-sandbox"), "r-sandbox");
    rig.queue
        .push(r#"{"callback_id": "cb-bad", "run_id": 3}"#.into(), "r-bad");
    rig.queue.push("not json".into(), "r-junk");
    assert!(poll_until(&rig, |r| lock(&r.queue.deleted).len() >= 2).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut deleted = lock(&rig.queue.deleted).clone();
    deleted.sort();
    assert_eq!(
        deleted,
        ["r-bad", "r-sandbox"],
        "the message without a callback stays"
    );
    let failed = lock(&rig.callbacks.failed).clone();
    assert!(
        failed
            .iter()
            .any(|(id, why)| id == "cb-bad" && why.contains("malformed job envelope"))
    );
    assert!(
        failed
            .iter()
            .any(|(id, why)| id == "cb-sandbox" && why.contains("Sandbox job"))
    );
    Ok(())
}

#[tokio::test]
async fn a_running_job_heartbeats_and_stays_hidden() -> TestResult {
    let rig = rig(Duration::from_secs(3))?;
    rig.kit.plan("claude", &["hang"])?;
    let limits = Limits {
        timeout_secs: 4,
        heartbeat_secs: 3,
    };
    let job = Kit::job("planner", "plan", rig.kit.planner_input(), limits);
    rig.queue.push(Kit::envelope(job, "cb-1"), "r-1");
    assert!(poll_until(&rig, |r| !lock(&r.callbacks.succeeded).is_empty()).await);
    assert!(
        *lock(&rig.callbacks.heartbeats) >= 3,
        "probe plus one per second"
    );
    let hidden = lock(&rig.queue.visibility).clone();
    assert!(
        hidden.len() >= 2 && hidden.iter().all(|v| *v == ("r-1".to_owned(), 3)),
        "{hidden:?}"
    );
    let result = lock(&rig.callbacks.succeeded)[0].1.clone();
    assert_eq!(result["outcome"]["status"], "failed");
    assert!(
        result["outcome"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("timed out"))
    );
    Ok(())
}

#[tokio::test]
async fn a_callback_closed_mid_job_stops_the_job_and_drops_the_message() -> TestResult {
    let rig = rig(Duration::from_secs(300))?;
    rig.kit.plan("claude", &["hang"])?;
    let limits = Limits {
        timeout_secs: 60,
        heartbeat_secs: 3,
    };
    let job = Kit::job("planner", "plan", rig.kit.planner_input(), limits);
    rig.queue.push(Kit::envelope(job, "cb-1"), "r-1");
    let shutdown = CancellationToken::new();
    let running = tokio::spawn(Arc::clone(&rig.poller).run(shutdown.clone()));
    for _ in 0..500 {
        if !rig.kit.fake_file("claude", "child.pid").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    *lock(&rig.callbacks.close_after) = Some(0);
    for _ in 0..500 {
        if !lock(&rig.queue.deleted).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    shutdown.cancel();
    running.await?;
    assert_eq!(*lock(&rig.queue.deleted), ["r-1"]);
    assert!(lock(&rig.callbacks.succeeded).is_empty());
    let child: i32 = rig.kit.fake_file("claude", "child.pid").trim().parse()?;
    assert!(!common::pid_alive(child));
    Ok(())
}

#[tokio::test]
async fn failed_credentials_pause_polling_and_resume() -> TestResult {
    let rig = rig(Duration::from_secs(300))?;
    rig.queue.expired.store(true, Ordering::SeqCst);
    rig.kit.identity.healthy.store(false, Ordering::SeqCst);
    rig.kit.plan("claude", &["ok"])?;
    let shutdown = CancellationToken::new();
    let running = tokio::spawn(Arc::clone(&rig.poller).run(shutdown.clone()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        *lock(&rig.queue.receives),
        1,
        "polling paused after the first failure"
    );
    assert!(!rig.kit.worker.runner.gate.is_open());

    rig.queue.expired.store(false, Ordering::SeqCst);
    rig.kit.identity.healthy.store(true, Ordering::SeqCst);
    let job = Kit::job("planner", "plan", rig.kit.planner_input(), LIMITS);
    rig.queue.push(Kit::envelope(job, "cb-1"), "r-1");
    for _ in 0..250 {
        if !lock(&rig.queue.deleted).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    shutdown.cancel();
    running.await?;
    assert_eq!(
        *lock(&rig.queue.deleted),
        ["r-1"],
        "polling resumed on its own"
    );
    assert!(rig.kit.worker.runner.gate.is_open());
    Ok(())
}

#[tokio::test]
async fn shutdown_releases_running_jobs_without_completing_them() -> TestResult {
    let rig = rig(Duration::from_secs(300))?;
    rig.kit.plan("claude", &["hang"])?;
    let job = Kit::job("planner", "plan", rig.kit.planner_input(), LIMITS);
    rig.queue.push(Kit::envelope(job, "cb-1"), "r-1");
    assert!(poll_until(&rig, |r| !r.kit.fake_file("claude", "child.pid").is_empty()).await);
    assert!(lock(&rig.callbacks.succeeded).is_empty());
    assert!(lock(&rig.queue.deleted).is_empty());
    assert_eq!(
        lock(&rig.queue.visibility).last(),
        Some(&("r-1".to_owned(), 0))
    );
    Ok(())
}

#[tokio::test]
async fn a_duplicate_delivery_of_a_running_job_is_ignored() -> TestResult {
    let rig = rig(Duration::from_secs(300))?;
    rig.kit.plan("claude", &["hang"])?;
    let limits = Limits {
        timeout_secs: 3,
        heartbeat_secs: 2,
    };
    let job = Kit::job("planner", "plan", rig.kit.planner_input(), limits);
    let body = Kit::envelope(job, "cb-1");
    rig.queue.push(body.clone(), "r-1");
    rig.queue.push(body, "r-2");
    assert!(poll_until(&rig, |r| !lock(&r.queue.deleted).is_empty()).await);
    assert_eq!(rig.kit.calls("claude").len(), 1);
    assert_eq!(*lock(&rig.queue.deleted), ["r-1"]);
    Ok(())
}

#[tokio::test]
async fn a_job_waiting_for_a_slot_is_heartbeated_and_hidden_so_it_never_times_out() -> TestResult {
    // One slot, two jobs: the second waits the whole first job for its slot. The orchestrator's
    // heartbeat timeout runs from the moment it sent the job, so the wait must be heartbeated.
    let rig = rig_with(Duration::from_secs(3), 1)?;
    rig.kit.plan("claude", &["hang", "ok"])?;
    let limits = Limits {
        timeout_secs: 4,
        heartbeat_secs: 3,
    };
    let first = Kit::job("planner", "plan", rig.kit.planner_input(), limits);
    let second = Kit::job(
        "planner",
        "plan",
        rig.kit.planner_input(),
        Limits {
            timeout_secs: 60,
            heartbeat_secs: 3,
        },
    );
    rig.queue.push(Kit::envelope(first, "cb-1"), "r-1");
    rig.queue.push(Kit::envelope(second, "cb-2"), "r-2");
    assert!(poll_until(&rig, |r| lock(&r.callbacks.succeeded).len() == 2).await);
    let succeeded = lock(&rig.callbacks.succeeded).clone();
    assert_eq!(succeeded[0].0, "cb-1", "the first job ran first");
    let beats = lock(&rig.callbacks.beats).get("cb-2").copied().unwrap_or(0);
    assert!(
        beats >= 3,
        "the waiting job was heartbeated while it waited: {beats}"
    );
    assert!(
        lock(&rig.queue.visibility).iter().any(|(r, _)| r == "r-2"),
        "the waiting job was kept hidden"
    );
    Ok(())
}

#[tokio::test]
async fn throttling_lowers_concurrency_stepwise_and_calm_raises_it_slowly() {
    use pipelines_worker::poller::Adaptive;
    let slots = Arc::new(tokio::sync::Semaphore::new(16));
    let mut adaptive = Adaptive::new(slots.clone(), 16);
    let start = tokio::time::Instant::now();
    let base = pipelines_worker::poller::THROTTLES.load(Ordering::Relaxed);
    adaptive.check(base + 1, start);
    assert_eq!(adaptive.limit(), 14);
    assert_eq!(slots.available_permits(), 14);
    // Throttled again: down again, never below the floor.
    for n in 2..20 {
        adaptive.check(base + n, start);
    }
    assert_eq!(adaptive.limit(), Adaptive::MIN);
    assert_eq!(slots.available_permits(), Adaptive::MIN);
    // Calm: one more per calm period, not all at once.
    adaptive.check(base + 19, start + Adaptive::CALM);
    assert_eq!(adaptive.limit(), Adaptive::MIN + 1);
    adaptive.check(base + 19, start + Adaptive::CALM + Duration::from_secs(30));
    assert_eq!(adaptive.limit(), Adaptive::MIN + 1);
    adaptive.check(base + 19, start + Adaptive::CALM * 2);
    assert_eq!(adaptive.limit(), Adaptive::MIN + 2);
    assert_eq!(slots.available_permits(), Adaptive::MIN + 2);
}

#[tokio::test]
async fn a_drop_while_every_slot_is_busy_takes_permits_back_as_jobs_finish() -> TestResult {
    use pipelines_worker::poller::Adaptive;
    let slots = Arc::new(tokio::sync::Semaphore::new(4));
    let mut adaptive = Adaptive::new(slots.clone(), 4);
    let busy = Arc::clone(&slots)
        .acquire_many_owned(4)
        .await
        .map_err(|e| e.to_string())?;
    let base = pipelines_worker::poller::THROTTLES.load(Ordering::Relaxed);
    let now = tokio::time::Instant::now();
    adaptive.check(base + 1, now);
    assert_eq!(adaptive.limit(), 2);
    drop(busy);
    adaptive.check(base + 1, now);
    assert_eq!(
        slots.available_permits(),
        2,
        "two permits taken back once returned"
    );
    Ok(())
}
