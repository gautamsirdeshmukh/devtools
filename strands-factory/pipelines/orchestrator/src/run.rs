//! One pipeline run: its services, its position in the run record, and the durable operations
//! every pipeline is built from.
//!
//! Every operation name is built from counters the pipeline advances in its own deterministic
//! control flow, so a replay names every operation, and numbers every run event, the same way.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_durable_execution_sdk::builders::callback::Callback;
use aws_durable_execution_sdk::{BoxError, Branch, DurableContext};
use pipelines_protocol::inputs::{
    Decision, ItemChoice, Notice, OwnerDecision, PacketRef, RoleInput,
};
use pipelines_protocol::job::{Executor, Job, JobResult, Limits, Outcome};
use pipelines_protocol::packet::{Packet, Verdict};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::artifacts::{ArtifactStore, Reported, Verified, remember};
use crate::dispatch::{DispatchError, dispatch};
use crate::owner::{
    AwaitError, CompletedJob, OWNER_TIMEOUT, PacketStore, StoredPacket, await_owner,
};
use crate::runlog::{RunEvent, RunLog, record};
use crate::transport::Transport;

/// What a run uses to reach the world.
#[derive(Clone, Debug)]
pub struct Services<T, L, A, P> {
    /// Delivers jobs to their executors, the publish function included.
    pub jobs: T,
    /// Stores run events.
    pub log: L,
    /// Reads the artifacts jobs return.
    pub store: A,
    /// Hands packets to delivery, with the callback the owner's decision completes.
    pub packets: P,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "end", rename_all = "snake_case")]
pub enum RunOutcome {
    /// The owner approved the packet, and its actions were published. The publish function
    /// records what it published and watches the pull requests it published to.
    Approved {
        /// How many actions were published.
        published: usize,
    },
    /// The owner discarded the packet.
    Discarded,
    /// The owner didn't decide in time.
    Expired,
    /// An epic followed its units to their ends; each unit's run published on its own.
    Epic {
        /// How many units were published.
        published: usize,
        /// How many units the epic had.
        units: usize,
    },
}

/// What the owner sent back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SendBack {
    /// The notes.
    pub notes: String,
    /// The owner's choices on needs-you items, only those the packet offered.
    pub choices: Vec<ItemChoice>,
}

/// The owner's answer to a packet.
pub(crate) enum Reply {
    /// Go back into the pipeline.
    SendBack(SendBack),
    /// The run is over.
    Done(RunOutcome),
}

/// Agent jobs on the desktop.
const AGENT: Limits = Limits {
    timeout_secs: 6 * 3600,
    heartbeat_secs: 15 * 60,
};
/// Checks and intake in the sandbox.
const CHECKS: Limits = Limits {
    timeout_secs: 4 * 3600,
    heartbeat_secs: 15 * 60,
};
/// The publish function, which publishes a packet's actions within one Lambda invocation.
const PUBLISH: Limits = Limits {
    timeout_secs: 15 * 60,
    heartbeat_secs: 5 * 60,
};
/// How long a job whose heartbeat stopped waits before each resend. Desktop jobs stop
/// heartbeating while their credentials are expired, and resume once the owner renews them.
const RESEND_WAITS: [Duration; 3] = [
    Duration::from_secs(10 * 60),
    Duration::from_secs(3600),
    Duration::from_secs(4 * 3600),
];
/// The run's budget for its owner waits, which leaves a day of the 30-day execution limit to
/// publish.
pub(crate) const OWNER_WAIT: Duration = Duration::from_secs(29 * 24 * 3600);
/// The shortest wait for the owner.
const OWNER_WAIT_MIN: Duration = Duration::from_secs(3600);

/// How long the owner has to decide, `elapsed` into the run: at most [`OWNER_TIMEOUT`], the life
/// of a decision token, and short enough that the run as a whole stays inside [`OWNER_WAIT`].
pub(crate) fn owner_timeout(elapsed: Duration) -> Duration {
    OWNER_WAIT
        .saturating_sub(elapsed)
        .min(OWNER_TIMEOUT)
        .max(OWNER_WAIT_MIN)
}

/// One pipeline run.
pub(crate) struct Run<T, L, A, P> {
    pub ctx: DurableContext,
    pub services: Services<T, L, A, P>,
    pub id: String,
    /// The next run event's sequence number.
    seq: u32,
    /// When the run started, in seconds since the epoch, as recorded.
    started: u64,
    /// The last planning round.
    pub plans: u32,
    /// The last review or fix round.
    pub rounds: u32,
    /// The last packet.
    packets: u32,
    /// What executors reported about the artifacts they stored, checked on every read.
    pub(crate) reported: Reported,
    /// Where Approve pushes the run's work, once intake found it.
    pub push: Option<pipelines_protocol::roles::PushTarget>,
    /// Whether this run is a unit of an epic, which reports its end to the epic rather than
    /// the owner.
    pub unit: bool,
    /// Which attempt of the run this execution is (0 for the first).
    pub(crate) attempt: u32,
    /// Whether this attempt has dispatched a job afresh: from then on nothing is reused, since
    /// what follows a job that ran again can't be trusted to match an earlier attempt's.
    diverged: bool,
}

/// Lowercase hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// The SHA-256 of a job's input, as reuse matches it.
fn input_digest(job: &Job) -> Result<String, BoxError> {
    Ok(sha256_hex(&serde_json::to_vec(&job.input)?))
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore> Run<T, L, A, P> {
    /// A run that hasn't recorded anything yet.
    pub(crate) fn new(ctx: DurableContext, services: Services<T, L, A, P>, id: String) -> Self {
        Self {
            ctx,
            services,
            id,
            seq: 0,
            started: 0,
            plans: 0,
            rounds: 0,
            packets: 0,
            reported: Reported::new(),
            push: None,
            unit: false,
            attempt: 0,
            diverged: false,
        }
    }

    /// Continues the run's log after any earlier attempt's events (a redrive starts a new
    /// execution of the same run).
    pub(crate) async fn resume(&mut self) -> Result<(), BoxError> {
        let log = self.services.log.clone();
        let id = self.id.clone();
        self.seq = self
            .ctx
            .step(move |_| async move { log.next_seq(&id).await })
            .name("log/resume")
            .await?;
        let packets = self.services.packets.clone();
        let id = self.id.clone();
        self.attempt = self
            .ctx
            .step(move |_| async move { packets.attempt(id).await })
            .name("run/attempt")
            .await?;
        Ok(())
    }

    /// An earlier attempt's result of `job`, when it may be reused: this attempt hasn't run a
    /// job afresh yet, and an earlier attempt completed the same operation with the same input,
    /// and every artifact it reported still matches its SHA-256 and size. A job recorded from an
    /// execution's history (no input digest) matches on its operation alone.
    async fn reusable(&self, job: &Job) -> Result<Option<CompletedJob>, BoxError> {
        if self.attempt == 0 || self.diverged {
            return Ok(None);
        }
        let op = job.operation_name();
        let digest = input_digest(job)?;
        let packets = self.services.packets.clone();
        let store = self.services.store.clone();
        let id = self.id.clone();
        let attempt = self.attempt;
        let found: Option<CompletedJob> = self
            .ctx
            .step(move |_| async move {
                let Some(done) = packets.completed_job(id, op).await? else {
                    return Ok(None);
                };
                let matches = done.digest.as_ref().is_none_or(|d| *d == digest);
                if !matches || done.attempt >= attempt || done.result.outcome != Outcome::Completed
                {
                    return Ok(None);
                }
                for artifact in &done.result.artifacts {
                    let Ok(bytes) = store.get(&artifact.uri).await else {
                        return Ok(None);
                    };
                    let sha = sha256_hex(&bytes);
                    if sha != artifact.sha256 || bytes.len() as u64 != artifact.bytes {
                        return Ok(None);
                    }
                }
                Ok::<_, BoxError>(Some(done))
            })
            .name(format!("reuse/{}", job.operation_name()))
            .await?;
        Ok(found)
    }

    /// Keeps `result` of `job` for a later attempt, when the job completed.
    async fn keep(&self, job: &Job, result: &JobResult) -> Result<(), BoxError> {
        if result.outcome != Outcome::Completed {
            return Ok(());
        }
        let done = CompletedJob {
            digest: Some(input_digest(job)?),
            attempt: self.attempt,
            result: result.clone(),
        };
        let packets = self.services.packets.clone();
        let id = self.id.clone();
        let op = job.operation_name();
        self.ctx
            .step(move |_| async move { packets.put_completed_job(id, op, done).await })
            .name(format!("keep/{}", job.operation_name()))
            .await?;
        Ok(())
    }

    async fn reused(&mut self, name: &str, done: &CompletedJob) -> Result<(), BoxError> {
        remember(&mut self.reported, &done.result);
        self.event(
            "reused",
            Some(name),
            json!({ "from_attempt": done.attempt, "attempt": self.attempt }),
        )
        .await
    }

    /// Records when the run started.
    pub(crate) async fn start(&mut self) -> Result<(), BoxError> {
        self.started = self.clock("clock/start".into()).await?;
        Ok(())
    }

    async fn clock(&self, name: String) -> Result<u64, BoxError> {
        Ok(self
            .ctx
            .step(|_| async { Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs()) })
            .name(name)
            .await?)
    }

    fn next_event(&mut self, kind: &str, job: Option<&str>, detail: Value) -> RunEvent {
        let event = RunEvent {
            run_id: self.id.clone(),
            seq: self.seq,
            kind: kind.to_owned(),
            job: job.map(str::to_owned),
            detail,
        };
        self.seq += 1;
        event
    }

    /// Records a run event.
    pub(crate) async fn event(
        &mut self,
        kind: &str,
        job: Option<&str>,
        detail: Value,
    ) -> Result<(), BoxError> {
        let event = self.next_event(kind, job, detail);
        Ok(record(&self.ctx, &self.services.log, event).await?)
    }

    /// Records a milestone and stores it as a notice, which wakes the agent in the run's origin
    /// conversation. Both writes are durable steps, so a replay stores each notice once.
    pub(crate) async fn notify(&mut self, notice: Notice, facts: Value) -> Result<(), BoxError> {
        let seq = self.seq;
        self.event(
            "notify",
            None,
            json!({ "notice": notice, "facts": facts.clone() }),
        )
        .await?;
        let key = match notice {
            Notice::NeedsYou => format!("needs_you/packet-{}", self.packets),
            other => crate::owner::notice_name(other).to_owned(),
        };
        let stored = crate::owner::StoredNotice {
            run_id: self.id.clone(),
            seq,
            key,
            notice,
            facts,
        };
        let store = self.services.packets.clone();
        self.ctx
            .step(move |_| async move { store.put_notice(stored).await })
            .name(format!("notice/{seq}"))
            .await?;
        Ok(())
    }

    /// A job for `role` in `step`, with the limits of its executor.
    pub(crate) fn job(
        &self,
        step: &str,
        role: &str,
        executor: Executor,
        input: &impl Serialize,
    ) -> Result<Job, BoxError> {
        Ok(Job {
            run_id: self.id.clone(),
            step: step.to_owned(),
            role: role.to_owned(),
            executor,
            input: serde_json::to_value(input)?,
            limits: match executor {
                Executor::Desktop => AGENT,
                Executor::Sandbox => CHECKS,
                Executor::Publish => PUBLISH,
            },
        })
    }

    /// Runs one job and records it.
    pub(crate) async fn run_job(&mut self, job: Job) -> Result<JobResult, BoxError> {
        let name = job.operation_name();
        if let Some(done) = self.reusable(&job).await? {
            self.reused(&name, &done).await?;
            return Ok(done.result);
        }
        self.event(
            "dispatched",
            Some(&name),
            json!({ "executor": job.executor }),
        )
        .await?;
        let result = send(&self.ctx, &self.services.jobs, job.clone()).await?;
        self.keep(&job, &result).await?;
        self.diverged = true;
        self.completed(&name, &result).await?;
        Ok(result)
    }

    /// Runs one job whose result only shapes what the owner is shown, never what the run does
    /// next. It is reused like any job, but running it afresh doesn't end reuse for the rest of
    /// the attempt, and a job that fails, times out or goes silent returns `None` instead of
    /// failing the run.
    pub(crate) async fn run_side_job(&mut self, job: Job) -> Result<Option<JobResult>, BoxError> {
        let name = job.operation_name();
        if let Some(done) = self.reusable(&job).await? {
            self.reused(&name, &done).await?;
            return Ok(Some(done.result));
        }
        self.event(
            "dispatched",
            Some(&name),
            json!({ "executor": job.executor }),
        )
        .await?;
        let result = match send(&self.ctx, &self.services.jobs, job.clone()).await {
            Ok(result) => result,
            Err(
                error @ (DispatchError::TimedOut(_)
                | DispatchError::HeartbeatLost(_)
                | DispatchError::ExecutorFailed { .. }),
            ) => {
                self.event(
                    "side_job_failed",
                    Some(&name),
                    json!({ "reason": error.to_string() }),
                )
                .await?;
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        self.keep(&job, &result).await?;
        if let Outcome::Failed { reason } = &result.outcome {
            self.event("side_job_failed", Some(&name), json!({ "reason": reason }))
                .await?;
            return Ok(None);
        }
        self.completed(&name, &result).await?;
        Ok(Some(result))
    }

    /// Runs `jobs` in parallel, independently of one another, and records them in order.
    pub(crate) async fn run_jobs(
        &mut self,
        name: &str,
        jobs: Vec<Job>,
    ) -> Result<Vec<JobResult>, BoxError> {
        let names: Vec<String> = jobs.iter().map(Job::operation_name).collect();
        // Siblings are independent: each is reused or sent on its own.
        let mut reused = Vec::with_capacity(jobs.len());
        for job in &jobs {
            reused.push(self.reusable(job).await?);
        }
        let mut fresh = Vec::new();
        for ((job, op), done) in jobs.iter().zip(&names).zip(&reused) {
            if let Some(done) = done {
                self.reused(op, done).await?;
            } else {
                self.event("dispatched", Some(op), json!({ "executor": job.executor }))
                    .await?;
                fresh.push(job.clone());
            }
        }
        let mut sent = Vec::new();
        if !fresh.is_empty() {
            let branches = fresh.iter().map(|job| {
                let job = job.clone();
                let transport = self.services.jobs.clone();
                Branch::new(job.role.clone(), move |child: DurableContext| async move {
                    Ok(send(&child, &transport, job).await?)
                })
            });
            sent = self.ctx.parallel(branches).name(name).await?;
            for (job, result) in fresh.iter().zip(&sent) {
                self.keep(job, result).await?;
            }
            self.diverged = true;
        }
        let mut sent = sent.into_iter();
        let mut results = Vec::with_capacity(jobs.len());
        for (op, done) in names.iter().zip(reused) {
            if let Some(done) = done {
                results.push(done.result);
            } else {
                let result = sent.next().ok_or("a parallel job returned no result")?;
                self.completed(op, &result).await?;
                results.push(result);
            }
        }
        Ok(results)
    }

    async fn completed(&mut self, name: &str, result: &JobResult) -> Result<(), BoxError> {
        if let Outcome::Failed { reason } = &result.outcome {
            return Err(format!("job {name} failed: {reason}").into());
        }
        remember(&mut self.reported, result);
        let detail = json!({
            "commit": result.measured.commit,
            "hop": result.measured.hop,
            "exit_code": result.measured.exit_code,
        });
        self.event("completed", Some(name), detail).await
    }

    /// Reads artifacts in a durable step named `name` and keeps what `digest` returns. Every
    /// artifact a job reported is checked against its reported SHA-256 and size.
    pub(crate) async fn read<O, F, Fut>(&self, name: String, digest: F) -> Result<O, BoxError>
    where
        O: Serialize + DeserializeOwned + Send + 'static,
        F: FnOnce(Verified<A>) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = Result<O, BoxError>> + Send + 'static,
    {
        let store = Verified::new(self.services.store.clone(), Arc::new(self.reported.clone()));
        Ok(self.ctx.step(move |_| digest(store)).name(name).await?)
    }

    /// Assembles the next packet in a durable step, from the artifacts `build` reads.
    pub(crate) async fn packet<F, Fut>(&mut self, build: F) -> Result<Packet, BoxError>
    where
        F: FnOnce(Verified<A>) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = Result<Packet, BoxError>> + Send + 'static,
    {
        self.packets += 1;
        self.read(format!("packet-{}", self.packets), build).await
    }

    /// Puts the last packet in front of the owner and acts on the decision: Approve publishes
    /// exactly the packet's `on_approve`, Discard and an expired wait end the run, and a
    /// send-back returns the notes and the valid item choices.
    pub(crate) async fn present(&mut self, packet: &Packet) -> Result<Reply, BoxError> {
        let n = self.packets;
        let now = self.clock(format!("clock/owner-{n}")).await?;
        let timeout = owner_timeout(Duration::from_secs(now.saturating_sub(self.started)));
        let name = format!("owner-{n}");
        if needs_owner(packet) {
            let items: Vec<&str> = packet
                .needs_you
                .iter()
                .take(5)
                .map(|item| item.summary.as_str())
                .collect();
            self.notify(
                Notice::NeedsYou,
                json!({ "headline": packet.headline, "verdict": packet.verdict, "items": items, "packet": n }),
            )
            .await?;
        }
        self.event(
            "awaiting_owner",
            Some(&name),
            json!({ "packet": n, "verdict": packet.verdict, "headline": packet.headline }),
        )
        .await?;
        let decision = match await_owner(
            &self.ctx,
            &self.services.packets,
            &self.id,
            n,
            packet.clone(),
            timeout,
        )
        .await
        {
            Ok(decision) => decision,
            Err(AwaitError::TimedOut(_)) => {
                self.event("ended", Some(&name), json!({ "end": "expired" }))
                    .await?;
                return Ok(Reply::Done(RunOutcome::Expired));
            }
            Err(error) => return Err(error.into()),
        };
        self.event(
            "decided",
            Some(&name),
            json!({
                "decision": decision.decision,
                "items": decision.items,
                "decided_by": decision.decided_by,
            }),
        )
        .await?;
        match decision.decision {
            Decision::Approve => Ok(Reply::Done(self.approve(packet).await?)),
            Decision::Discard => {
                self.event("ended", None, json!({ "end": "discarded" }))
                    .await?;
                Ok(Reply::Done(RunOutcome::Discarded))
            }
            Decision::SendBack { notes } => {
                let choices = decision
                    .items
                    .into_iter()
                    .filter(|choice| {
                        packet.needs_you.iter().any(|item| {
                            item.id == choice.id && item.choices.contains(&choice.choice)
                        })
                    })
                    .collect();
                Ok(Reply::SendBack(SendBack { notes, choices }))
            }
        }
    }

    /// Puts the last packet in front of the owner without waiting: returns its number and the
    /// callback the owner's decision completes, to await when the run needs it.
    pub(crate) async fn offer(
        &mut self,
        packet: &Packet,
    ) -> Result<(u32, Callback<OwnerDecision>), BoxError> {
        let n = self.packets;
        let now = self.clock(format!("clock/owner-{n}")).await?;
        let timeout = owner_timeout(Duration::from_secs(now.saturating_sub(self.started)));
        let name = format!("owner-{n}");
        if needs_owner(packet) {
            let items: Vec<&str> = packet
                .needs_you
                .iter()
                .take(5)
                .map(|item| item.summary.as_str())
                .collect();
            self.notify(
                Notice::NeedsYou,
                json!({ "headline": packet.headline, "verdict": packet.verdict, "items": items, "packet": n }),
            )
            .await?;
        }
        self.event(
            "awaiting_owner",
            Some(&name),
            json!({ "packet": n, "verdict": packet.verdict, "headline": packet.headline }),
        )
        .await?;
        let callback = self
            .ctx
            .create_callback::<OwnerDecision>()
            .name(crate::owner::operation_name(n))
            .timeout(timeout.min(OWNER_TIMEOUT))
            .await?;
        let stored = StoredPacket {
            run_id: self.id.clone(),
            seq: n,
            callback_id: callback.id().to_owned(),
            packet: packet.clone(),
        };
        let store = self.services.packets.clone();
        self.ctx
            .step(move |_| async move { store.put(stored).await })
            .name(format!("owner/{n}/packet"))
            .await?;
        Ok((n, callback))
    }

    /// Whether an earlier attempt of this run completed every one of `ops`, so a round that
    /// runs them replays that attempt's. Checked in one step named `name`.
    pub(crate) async fn replays(&self, name: String, ops: Vec<String>) -> Result<bool, BoxError> {
        if self.attempt == 0 || self.diverged {
            return Ok(false);
        }
        let (packets, id, attempt) = (self.services.packets.clone(), self.id.clone(), self.attempt);
        Ok(self
            .ctx
            .step(move |_| async move {
                for op in ops {
                    let done = packets.completed_job(id.clone(), op).await?;
                    if !done.is_some_and(|d| {
                        d.attempt < attempt && d.result.outcome == Outcome::Completed
                    }) {
                        return Ok::<_, BoxError>(false);
                    }
                }
                Ok(true)
            })
            .name(name)
            .await?)
    }

    /// Publishes the approved packet: one publish job, which reads the packet and its decision
    /// itself and publishes exactly its `on_approve`.
    async fn approve(&mut self, packet: &Packet) -> Result<RunOutcome, BoxError> {
        let count = packet.on_approve.len();
        if count > 0 {
            let input = RoleInput::Publish {
                packet: PacketRef {
                    run_id: self.id.clone(),
                    seq: self.packets,
                },
            };
            let job = self.job(
                &format!("publish-{}", self.packets),
                "publish",
                Executor::Publish,
                &input,
            )?;
            self.run_job(job).await?;
        }
        self.event(
            "ended",
            None,
            json!({ "end": "approved", "published": count }),
        )
        .await?;
        if !self.unit {
            self.notify(
                Notice::Finished,
                json!({ "headline": packet.headline, "published": count }),
            )
            .await?;
        }
        Ok(RunOutcome::Approved { published: count })
    }
}

/// Whether a packet needs the owner's judgment rather than a routine approval.
fn needs_owner(packet: &Packet) -> bool {
    !packet.needs_you.is_empty()
        || matches!(packet.verdict, Verdict::NeedsDecision | Verdict::Stopped)
}

/// Dispatches `job`, and sends it again when its executor stops heartbeating: each resend is
/// step `{step}-resend-{n}`, after a durable wait.
async fn send<T: Transport>(
    ctx: &DurableContext,
    transport: &T,
    job: Job,
) -> Result<JobResult, DispatchError> {
    let mut attempt = job.clone();
    for (n, wait) in (2..).zip(RESEND_WAITS) {
        match dispatch(ctx, transport, attempt.clone()).await {
            Err(DispatchError::HeartbeatLost(_)) => {}
            outcome => return outcome,
        }
        attempt.step = format!("{}-resend-{n}", job.step);
        let name = attempt.operation_name();
        ctx.wait(wait)
            .name(format!("{name}/wait"))
            .await
            .map_err(|source| DispatchError::Operation { job: name, source })?;
    }
    dispatch(ctx, transport, attempt).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_wait_is_capped_by_the_token_life_and_shrinks_with_the_run() {
        let day = Duration::from_secs(24 * 3600);
        assert_eq!(owner_timeout(Duration::ZERO), OWNER_TIMEOUT);
        assert_eq!(owner_timeout(20 * day), 9 * day);
        assert_eq!(owner_timeout(40 * day), OWNER_WAIT_MIN);
    }
}
