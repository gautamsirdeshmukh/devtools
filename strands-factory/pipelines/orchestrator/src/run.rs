//! One pipeline run: its services, its position in the run record, and the durable operations
//! every pipeline is built from.
//!
//! Every operation name is built from counters the pipeline advances in its own deterministic
//! control flow, so a replay names every operation, and numbers every run event, the same way.

use std::future::Future;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_durable_execution_sdk::{
    BoxError, Branch, CallbackErrorKind, DurableContext, OperationErrorKind,
};
use pipelines_protocol::inputs::{Decision, ItemChoice, OwnerDecision, SubjectRef};
use pipelines_protocol::job::{Executor, Job, JobResult, Limits, Outcome};
use pipelines_protocol::packet::Packet;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::artifacts::ArtifactStore;
use crate::contract::{PublishRequest, Published};
use crate::dispatch::{DispatchError, dispatch};
use crate::publish::Publisher;
use crate::runlog::{RunEvent, RunLog, record};
use crate::transport::Transport;

/// What a run uses to reach the world.
#[derive(Clone, Debug)]
pub struct Services<T, L, A, P> {
    /// Delivers jobs to their executors.
    pub jobs: T,
    /// Stores run events, including the packets that await the owner.
    pub log: L,
    /// Reads the artifacts jobs return.
    pub store: A,
    /// Delivers approved actions to the publish function.
    pub publisher: P,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "end", rename_all = "snake_case")]
pub enum RunOutcome {
    /// The owner approved the packet, and its actions were published.
    Approved {
        /// How many actions were published.
        published: usize,
        /// The pull request the ingress now watches: its CI failures and review comments start
        /// a new review-own run.
        watch: Option<SubjectRef>,
    },
    /// The owner discarded the packet.
    Discarded,
    /// The owner didn't decide in time.
    Expired,
}

/// Which pull request a run watches once its actions are published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watch {
    /// None.
    Nothing,
    /// The one the actions open.
    Opened,
    /// The run's subject.
    Subject,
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
/// Glue roles in the agent runtime.
const GLUE: Limits = Limits {
    timeout_secs: 3600,
    heartbeat_secs: 5 * 60,
};
/// How long a job whose heartbeat stopped waits before each resend. Desktop jobs stop
/// heartbeating while their credentials are expired, and resume once the owner renews them.
const RESEND_WAITS: [Duration; 3] = [
    Duration::from_secs(10 * 60),
    Duration::from_secs(3600),
    Duration::from_secs(4 * 3600),
];
/// The longest wait for the owner, which leaves a day of the 30-day execution limit to publish.
pub(crate) const OWNER_WAIT: Duration = Duration::from_secs(29 * 24 * 3600);
/// The shortest wait for the owner.
const OWNER_WAIT_MIN: Duration = Duration::from_secs(3600);
/// How long the publish function may take.
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// How long the owner has to decide, `elapsed` into the run: the run as a whole stays inside
/// [`OWNER_WAIT`], so a send-back late in the run still ends before the execution limit.
pub(crate) fn owner_timeout(elapsed: Duration) -> Duration {
    OWNER_WAIT.saturating_sub(elapsed).max(OWNER_WAIT_MIN)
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
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: Publisher> Run<T, L, A, P> {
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
        }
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
                Executor::Harness => GLUE,
            },
        })
    }

    /// Runs one job and records it.
    pub(crate) async fn run_job(&mut self, job: Job) -> Result<JobResult, BoxError> {
        let name = job.operation_name();
        self.event(
            "dispatched",
            Some(&name),
            json!({ "executor": job.executor }),
        )
        .await?;
        let result = send(&self.ctx, &self.services.jobs, job).await?;
        self.completed(&name, &result).await?;
        Ok(result)
    }

    /// Runs `jobs` in parallel, independently of one another, and records them in order.
    pub(crate) async fn run_jobs(
        &mut self,
        name: &str,
        jobs: Vec<Job>,
    ) -> Result<Vec<JobResult>, BoxError> {
        let names: Vec<String> = jobs.iter().map(Job::operation_name).collect();
        for (job, op) in jobs.iter().zip(&names) {
            self.event("dispatched", Some(op), json!({ "executor": job.executor }))
                .await?;
        }
        let branches = jobs.into_iter().map(|job| {
            let transport = self.services.jobs.clone();
            Branch::new(job.role.clone(), move |child: DurableContext| async move {
                Ok(send(&child, &transport, job).await?)
            })
        });
        let results = self.ctx.parallel(branches).name(name).await?;
        for (op, result) in names.iter().zip(&results) {
            self.completed(op, result).await?;
        }
        Ok(results)
    }

    async fn completed(&mut self, name: &str, result: &JobResult) -> Result<(), BoxError> {
        if let Outcome::Failed { reason } = &result.outcome {
            return Err(format!("job {name} failed: {reason}").into());
        }
        let detail = json!({
            "commit": result.measured.commit,
            "model": result.measured.model,
            "exit_code": result.measured.exit_code,
        });
        self.event("completed", Some(name), detail).await
    }

    /// Reads artifacts in a durable step named `name` and keeps what `digest` returns.
    pub(crate) async fn read<O, F, Fut>(&self, name: String, digest: F) -> Result<O, BoxError>
    where
        O: Serialize + DeserializeOwned + Send + 'static,
        F: FnOnce(A) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = Result<O, BoxError>> + Send + 'static,
    {
        let store = self.services.store.clone();
        Ok(self.ctx.step(move |_| digest(store)).name(name).await?)
    }

    /// Assembles the next packet in a durable step, from the artifacts `build` reads.
    pub(crate) async fn packet<F, Fut>(&mut self, build: F) -> Result<Packet, BoxError>
    where
        F: FnOnce(A) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = Result<Packet, BoxError>> + Send + 'static,
    {
        self.packets += 1;
        self.read(format!("packet-{}", self.packets), build).await
    }

    /// Puts the last packet in front of the owner and acts on the decision: Approve publishes
    /// exactly the packet's `on_approve`, Discard and an expired wait end the run, and a
    /// send-back returns the notes and the valid item choices.
    pub(crate) async fn present(
        &mut self,
        packet: &Packet,
        watch: Watch,
    ) -> Result<Reply, BoxError> {
        let n = self.packets;
        let now = self.clock(format!("clock/owner-{n}")).await?;
        let timeout = owner_timeout(Duration::from_secs(now.saturating_sub(self.started)));
        let name = format!("owner-{n}");
        let event = self.next_event("awaiting_owner", Some(&name), json!({ "packet": packet }));
        let log = self.services.log.clone();
        let decision = self
            .ctx
            .wait_for_callback::<OwnerDecision>(move |_, callback_id| async move {
                let mut event = event;
                event.detail["callback_id"] = Value::String(callback_id);
                log.put(event).await
            })
            .name(name.clone())
            .timeout(timeout)
            .await;
        let decision = match decision {
            Ok(decision) => decision,
            Err(error) => {
                let OperationErrorKind::Callback(callback) = error.kind() else {
                    return Err(error.into());
                };
                if !matches!(callback.kind(), CallbackErrorKind::TimedOut { .. }) {
                    return Err(error.into());
                }
                self.event("ended", Some(&name), json!({ "end": "expired" }))
                    .await?;
                return Ok(Reply::Done(RunOutcome::Expired));
            }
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
            Decision::Approve => Ok(Reply::Done(self.approve(packet, watch).await?)),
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

    async fn approve(&mut self, packet: &Packet, watch: Watch) -> Result<RunOutcome, BoxError> {
        let actions = packet.on_approve.clone();
        let count = actions.len();
        let mut watched = None;
        if !actions.is_empty() {
            let name = format!("publish-{}", self.packets);
            self.event("dispatched", Some(&name), json!({ "actions": count }))
                .await?;
            let sink = self.services.publisher.clone();
            let request = PublishRequest {
                run_id: self.id.clone(),
                step: name.clone(),
                actions,
                callback_id: String::new(),
            };
            let published = self
                .ctx
                .wait_for_callback::<Published>(move |_, callback_id| async move {
                    sink.send(PublishRequest {
                        callback_id,
                        ..request
                    })
                    .await
                })
                .name(name.clone())
                .timeout(PUBLISH_TIMEOUT)
                .await?;
            self.event(
                "published",
                Some(&name),
                json!({ "pull_request": published.pull_request }),
            )
            .await?;
            let number = match watch {
                Watch::Nothing => None,
                Watch::Opened => published.pull_request,
                Watch::Subject => Some(packet.subject.number),
            };
            watched = number.map(|number| SubjectRef {
                repo: packet.subject.repo.clone(),
                number,
                pull_request: true,
            });
            if let Some(pr) = &watched {
                self.event(
                    "watching",
                    None,
                    json!({ "repo": pr.repo, "number": pr.number }),
                )
                .await?;
            }
        }
        self.event("ended", None, json!({ "end": "approved" }))
            .await?;
        Ok(RunOutcome::Approved {
            published: count,
            watch: watched,
        })
    }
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
    fn the_owner_wait_shrinks_with_the_run_but_never_below_an_hour() {
        let day = Duration::from_secs(24 * 3600);
        assert_eq!(owner_timeout(Duration::ZERO), OWNER_WAIT);
        assert_eq!(owner_timeout(10 * day), 19 * day);
        assert_eq!(owner_timeout(40 * day), OWNER_WAIT_MIN);
    }
}
