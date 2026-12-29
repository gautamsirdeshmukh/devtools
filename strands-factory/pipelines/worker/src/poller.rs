//! Taking desktop jobs off the queue.
//!
//! # When a message is deleted
//!
//! A message is deleted only after its job's callback is closed: completed or failed by this
//! worker, or found already closed. Until then the worker keeps it hidden by extending its
//! visibility every third of the queue's visibility timeout, so no other receive can see it.
//!
//! - **A crash can't lose a job.** If the worker dies mid-job, it stops extending, the message
//!   reappears within one visibility timeout, and the job runs again from a clean checkout,
//!   resuming the role's session. After three such receives the queue moves it to the DLQ.
//! - **A job can't run twice.** Before running a message the worker heartbeats its callback; a
//!   `CallbackTimeoutException` means the callback is closed (the job finished before a crash
//!   kept it from deleting the message, or the orchestrator gave up), so the message is deleted
//!   without running. While a job runs it stays hidden, and a duplicate delivery of a running
//!   job's message is ignored by callback id.
//!
//! Deleting on receipt would instead lose a job to any crash until the orchestrator's heartbeat
//! timeout noticed, and deleting before completing the callback would lose the result to a crash
//! between the two.
//!
//! # Waiting for a slot
//!
//! The orchestrator's heartbeat timeout starts when it sends a job, so a job left on the queue
//! while every slot is busy would time out and be resent, over and over, behind a long wave of
//! jobs (a plan's critics). So the worker takes up to [`HELD_PER_SLOT`] jobs per slot off the
//! queue and supervises each from the moment it is taken: heartbeated and kept hidden while it
//! waits for a slot, exactly as while it runs.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pipelines_protocol::job::{Executor, JobEnvelope, JobResult};
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;

/// Every time an agent's model hop was throttled, in this process: what [`Adaptive`] backs off on.
pub static THROTTLES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How fast the worker runs, as the heartbeat reports it: the current and configured limits,
/// how often throttling took the limit down, and when it last did (seconds since the epoch).
pub mod pace {
    use std::sync::atomic::{AtomicU64, AtomicUsize};

    /// The current limit.
    pub static LIMIT: AtomicUsize = AtomicUsize::new(0);
    /// The configured concurrency.
    pub static MAX: AtomicUsize = AtomicUsize::new(0);
    /// How many times throttling took the limit down.
    pub static BACKOFFS: AtomicU64 = AtomicU64::new(0);
    /// When it last did, in seconds since the epoch; 0 for never.
    pub static LAST_BACKOFF: AtomicU64 = AtomicU64::new(0);
}

/// How many jobs run at once, adapting to throttling of the shared model accounts: each check
/// that saw throttling drops the limit by [`Adaptive::STEP`] (to [`Adaptive::MIN`] at least);
/// each [`Adaptive::CALM`] without any raises it by one, back up to the configured concurrency.
/// Every change is logged.
pub struct Adaptive {
    slots: Arc<Semaphore>,
    max: usize,
    limit: usize,
    /// Permits still to take back as running jobs return them.
    debt: usize,
    seen: u64,
    calm_since: tokio::time::Instant,
}

impl Adaptive {
    /// The least concurrency throttling backs off to.
    pub const MIN: usize = 2;
    /// How much each throttled check takes off.
    pub const STEP: usize = 2;
    /// How long without throttling before one more job may run.
    pub const CALM: Duration = Duration::from_secs(600);

    /// A controller of `slots`, which starts with `max` permits.
    #[must_use]
    pub fn new(slots: Arc<Semaphore>, max: usize) -> Self {
        pace::LIMIT.store(max, Ordering::Relaxed);
        pace::MAX.store(max, Ordering::Relaxed);
        Self {
            slots,
            max,
            limit: max,
            debt: 0,
            seen: THROTTLES.load(Ordering::Relaxed),
            calm_since: tokio::time::Instant::now(),
        }
    }

    /// The current limit.
    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Adjusts the limit to `throttles` (the running count) at `now`.
    pub fn check(&mut self, throttles: u64, now: tokio::time::Instant) {
        self.adjust(throttles, now);
        // Take back permits owed from a drop, as running jobs return them.
        while self.debt > 0 {
            let Ok(permit) = self.slots.try_acquire() else {
                break;
            };
            permit.forget();
            self.debt -= 1;
        }
    }

    fn adjust(&mut self, throttles: u64, now: tokio::time::Instant) {
        if throttles > self.seen {
            self.seen = throttles;
            self.calm_since = now;
            let lower = self.limit.saturating_sub(Self::STEP).max(Self::MIN);
            if lower < self.limit {
                tracing::warn!(
                    from = self.limit,
                    to = lower,
                    "model throttling: running fewer jobs at once"
                );
                self.debt += self.limit - lower;
                self.limit = lower;
                pace::LIMIT.store(lower, Ordering::Relaxed);
                pace::BACKOFFS.fetch_add(1, Ordering::Relaxed);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                pace::LAST_BACKOFF.store(now, Ordering::Relaxed);
            }
        } else if self.limit < self.max && now.duration_since(self.calm_since) >= Self::CALM {
            self.calm_since = now;
            if self.debt > 0 {
                self.debt -= 1;
            } else {
                self.slots.add_permits(1);
            }
            self.limit += 1;
            pace::LIMIT.store(self.limit, Ordering::Relaxed);
            tracing::info!(
                to = self.limit,
                "no throttling for a while: running one more job at once"
            );
        }
    }
}

/// Jobs taken off the queue per slot: the running one and those waiting for it, all heartbeated.
/// Generous: a waiting job costs a heartbeat, and one left on the queue times out (an epic's
/// dialogue round is 50 jobs).
pub const HELD_PER_SLOT: usize = 16;
use tokio_util::sync::CancellationToken;

use crate::aws::{AwsError, Callbacks, Message, Queue};
use crate::gate::Gate;
use crate::job::Worker;

/// Polls the queue and runs jobs.
pub struct Poller {
    /// Runs jobs.
    pub worker: Arc<Worker>,
    /// The desktop job queue.
    pub queue: Arc<dyn Queue>,
    /// The orchestrator's callbacks.
    pub callbacks: Arc<dyn Callbacks>,
    /// How many jobs run at once.
    pub concurrency: usize,
    /// The queue's visibility timeout.
    pub visibility: Duration,
    /// Callback ids of the jobs running now.
    active: Mutex<HashSet<String>>,
}

/// Removes a callback id from the running set on drop.
struct Running<'a>(&'a Poller, String);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0.active.lock() {
            active.remove(&self.1);
        }
    }
}

impl Poller {
    /// A poller.
    #[must_use]
    pub fn new(
        worker: Arc<Worker>,
        queue: Arc<dyn Queue>,
        callbacks: Arc<dyn Callbacks>,
        concurrency: usize,
        visibility: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            worker,
            queue,
            callbacks,
            concurrency,
            visibility,
            active: Mutex::default(),
        })
    }

    /// How many jobs are running now.
    #[must_use]
    pub fn running(&self) -> usize {
        self.active.lock().map_or(0, |active| active.len())
    }

    fn gate(&self) -> &Arc<Gate> {
        &self.worker.runner.gate
    }

    /// Polls until `shutdown` fires, then stops every running job without completing it, so its
    /// message reappears for the next worker.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        let permits = Arc::new(Semaphore::new(self.concurrency.max(1)));
        let holds = Arc::new(Semaphore::new(self.concurrency.max(1) * HELD_PER_SLOT));
        let mut jobs = JoinSet::new();
        let adapt = {
            let mut adaptive = Adaptive::new(Arc::clone(&permits), self.concurrency.max(1));
            let shutdown = shutdown.clone();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(30));
                loop {
                    tokio::select! {
                        () = shutdown.cancelled() => return,
                        _ = tick.tick() => adaptive.check(
                            THROTTLES.load(Ordering::Relaxed),
                            tokio::time::Instant::now(),
                        ),
                    }
                }
            })
        };
        loop {
            while jobs.try_join_next().is_some() {}
            tokio::select! {
                () = shutdown.cancelled() => break,
                () = self.gate().opened() => {}
            }
            let first = tokio::select! {
                () = shutdown.cancelled() => break,
                hold = Arc::clone(&holds).acquire_owned() => match hold {
                    Ok(hold) => hold,
                    Err(_) => break,
                },
            };
            let free = i32::try_from(1 + holds.available_permits())
                .unwrap_or(10)
                .min(10);
            let received = tokio::select! {
                () = shutdown.cancelled() => break,
                received = self.queue.receive(free) => received,
            };
            let messages = match received {
                Ok(messages) => messages,
                Err(AwsError::Credentials(why)) => {
                    self.gate().close(&why);
                    continue;
                }
                Err(error) => {
                    tracing::error!(%error, "could not receive jobs");
                    tokio::select! {
                        () = shutdown.cancelled() => break,
                        () = tokio::time::sleep(Duration::from_secs(5)) => continue,
                    }
                }
            };
            let mut first = Some(first);
            for message in messages {
                let hold = match first.take() {
                    Some(hold) => hold,
                    None => match Arc::clone(&holds).acquire_owned().await {
                        Ok(hold) => hold,
                        Err(_) => break,
                    },
                };
                let poller = Arc::clone(&self);
                let shutdown = shutdown.clone();
                let slots = Arc::clone(&permits);
                jobs.spawn(async move { poller.handle(message, hold, slots, shutdown).await });
            }
        }
        while jobs.join_next().await.is_some() {}
        adapt.abort();
    }

    /// Handles one message.
    pub async fn handle(
        &self,
        message: Message,
        _hold: OwnedSemaphorePermit,
        slots: Arc<Semaphore>,
        shutdown: CancellationToken,
    ) {
        let envelope: JobEnvelope = match serde_json::from_str(&message.body) {
            Ok(envelope) => envelope,
            Err(error) => {
                let callback = serde_json::from_str::<Value>(&message.body)
                    .ok()
                    .and_then(|v| v["callback_id"].as_str().map(str::to_owned));
                match callback {
                    Some(id) => {
                        self.fail(&id, &format!("malformed job envelope: {error}"), &message)
                            .await;
                    }
                    None => {
                        tracing::error!(%error, "a message without a callback id; leaving it for the DLQ");
                    }
                }
                return;
            }
        };
        let id = envelope.callback_id.clone();
        if envelope.job.executor != Executor::Desktop {
            let reason = format!(
                "a {:?} job was sent to the desktop queue",
                envelope.job.executor
            );
            self.fail(&id, &reason, &message).await;
            return;
        }
        let inserted = self
            .active
            .lock()
            .is_ok_and(|mut active| active.insert(id.clone()));
        if !inserted {
            tracing::info!(
                callback = id,
                "ignoring a duplicate delivery of a running job"
            );
            return;
        }
        let _running = Running(self, id.clone());
        match self.callbacks.heartbeat(&id).await {
            Ok(()) => {}
            Err(AwsError::CallbackClosed) => {
                tracing::info!(callback = id, "the job's callback is closed; deleting it");
                self.delete(&message).await;
                return;
            }
            Err(error) => {
                if let AwsError::Credentials(why) = &error {
                    self.gate().close(why);
                }
                tracing::warn!(%error, "could not heartbeat a new job; it will be redelivered");
                return;
            }
        }

        let cancel = shutdown.child_token();
        let closed = Arc::new(AtomicBool::new(false));
        let heartbeat = Duration::from_secs((envelope.job.limits.heartbeat_secs / 3).max(1));
        let supervisor = tokio::spawn(supervise(
            Arc::clone(&self.callbacks),
            Arc::clone(&self.queue),
            Arc::clone(self.gate()),
            id.clone(),
            message.receipt.clone(),
            heartbeat,
            self.visibility,
            cancel.clone(),
            Arc::clone(&closed),
        ));
        // Supervised from here: heartbeated and hidden while it waits for a slot, and while it runs.
        let Some(_slot) = self.slot(&slots, &cancel, &closed, &message).await else {
            supervisor.abort();
            return;
        };
        tracing::info!(
            callback = id,
            step = envelope.job.step,
            role = envelope.job.role,
            "running"
        );
        let result = self.worker.run_job(&envelope.job, &cancel).await;
        supervisor.abort();
        if closed.load(Ordering::SeqCst) {
            tracing::warn!(
                callback = id,
                "the callback closed while the job ran; dropping it"
            );
            self.delete(&message).await;
        } else if shutdown.is_cancelled() {
            if let Err(error) = self.queue.set_visibility(&message.receipt, 0).await {
                tracing::warn!(%error, "could not release a stopped job");
            }
        } else if self.complete(&id, &result, &shutdown).await {
            self.delete(&message).await;
        }
    }

    /// Waits for a slot for a supervised job; `None` when its callback closed (then its message is
    /// deleted) or the worker is stopping (then it is released for redelivery).
    async fn slot(
        &self,
        slots: &Arc<Semaphore>,
        cancel: &CancellationToken,
        closed: &AtomicBool,
        message: &Message,
    ) -> Option<OwnedSemaphorePermit> {
        let slot = tokio::select! {
            slot = Arc::clone(slots).acquire_owned() => slot.ok(),
            () = cancel.cancelled() => None,
        };
        if slot.is_none() {
            if closed.load(Ordering::SeqCst) {
                tracing::info!("a waiting job's callback closed; deleting it");
                self.delete(message).await;
            } else if let Err(error) = self.queue.set_visibility(&message.receipt, 0).await {
                tracing::warn!(%error, "could not release a waiting job");
            }
        }
        slot
    }

    /// Completes the callback with `result`, waiting out failed credentials. `false` when the
    /// result could not be delivered, so the message must stay for redelivery.
    async fn complete(&self, id: &str, result: &JobResult, shutdown: &CancellationToken) -> bool {
        let Ok(bytes) = serde_json::to_vec(result) else {
            return false;
        };
        let mut failures = 0;
        loop {
            match self.callbacks.succeed(id, bytes.clone()).await {
                Ok(()) | Err(AwsError::CallbackClosed) => return true,
                Err(AwsError::Credentials(why)) => {
                    self.gate().close(&why);
                    tokio::select! {
                        () = self.gate().opened() => {}
                        () = shutdown.cancelled() => return false,
                    }
                }
                Err(error) => {
                    failures += 1;
                    if failures > 5 {
                        tracing::error!(%error, callback = id, "could not complete the callback");
                        return false;
                    }
                    tokio::time::sleep(Duration::from_secs(1 << failures)).await;
                }
            }
        }
    }

    /// Fails the callback of a job that can't run, and deletes its message once delivered.
    async fn fail(&self, id: &str, reason: &str, message: &Message) {
        tracing::error!(callback = id, reason, "failing a job that can't run");
        match self.callbacks.fail(id, reason).await {
            Ok(()) | Err(AwsError::CallbackClosed) => self.delete(message).await,
            Err(error) => {
                if let AwsError::Credentials(why) = &error {
                    self.gate().close(why);
                }
                tracing::warn!(%error, "could not fail the callback; it will be redelivered");
            }
        }
    }

    async fn delete(&self, message: &Message) {
        if let Err(error) = self.queue.delete(&message.receipt).await {
            tracing::warn!(%error, "could not delete a finished job's message");
        }
    }
}

/// Heartbeats the callback and keeps the message hidden until aborted. Cancels the job when
/// the callback turns out to be closed.
#[expect(clippy::too_many_arguments)] // reason: a spawned task owns everything it uses
async fn supervise(
    callbacks: Arc<dyn Callbacks>,
    queue: Arc<dyn Queue>,
    gate: Arc<Gate>,
    id: String,
    receipt: String,
    heartbeat: Duration,
    visibility: Duration,
    cancel: CancellationToken,
    closed: Arc<AtomicBool>,
) {
    let start = tokio::time::Instant::now();
    let mut beat = tokio::time::interval_at(start + heartbeat, heartbeat);
    let mut hide = tokio::time::interval_at(start + visibility / 3, visibility / 3);
    let hidden = i32::try_from(visibility.as_secs()).unwrap_or(i32::MAX);
    loop {
        tokio::select! {
            _ = beat.tick() => match callbacks.heartbeat(&id).await {
                Ok(()) => {}
                Err(AwsError::CallbackClosed) => {
                    closed.store(true, Ordering::SeqCst);
                    cancel.cancel();
                    return;
                }
                Err(error) => {
                    if let AwsError::Credentials(why) = &error {
                        gate.close(why);
                    }
                    tracing::warn!(%error, callback = id, "heartbeat failed");
                }
            },
            _ = hide.tick() => if let Err(error) = queue.set_visibility(&receipt, hidden).await {
                if let AwsError::Credentials(why) = &error {
                    gate.close(why);
                }
                tracing::warn!(%error, callback = id, "could not keep the job hidden");
            },
        }
    }
}
