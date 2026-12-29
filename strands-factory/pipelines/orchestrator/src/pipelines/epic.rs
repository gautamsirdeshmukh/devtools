//! An epic: a plan set with several units, each implemented by its own run.
//!
//! Each unit runs as its own durable execution of the orchestrator, started by the epic once the
//! units it depends on are published, from their published branches. Its own execution keeps its
//! history out of the epic's checkpoint and gives it its own execution limit, so an epic of any
//! size fits: the epic itself only keeps each unit's status. When a unit's run ends, it reports
//! to the control table and completes the epic's current wake callback; the epic wakes, reads
//! every report, starts what became ready, and updates the digest the owner sees. Each unit's
//! packets are posted in the digest's thread and decided on their own.
//!
//! A wake also times out hourly, so a report never waits longer than that to be seen. The epic
//! ends when every unit is final, or when its own execution time runs out: units that never
//! started are then blocked, and units already running finish on their own.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_durable_execution_sdk::{BoxError, CallbackErrorKind, OperationErrorKind};
use pipelines_protocol::inputs::{BranchRef, Notice, ParentRef, StartRun};
use pipelines_protocol::job::Artifact;
use pipelines_protocol::packet::{Digest, DigestUnit, UnitStatus};
use pipelines_protocol::roles::{Coverage, PlanSet};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::Brief;
use super::plan::UnitRef;
use crate::artifacts::{ArtifactStore, read};
use crate::owner::{PacketStore, UnitReport};
use crate::packet::{LINE, line};
use crate::run::{OWNER_WAIT, Run, RunOutcome};
use crate::runlog::RunLog;
use crate::transport::Transport;

/// How long the epic sleeps before reading the reports again on its own.
const WAKE: Duration = Duration::from_secs(3600);

/// The run id of `unit` of the epic `epic`: derived from both, so starting it twice is starting
/// it once.
#[must_use]
pub(crate) fn unit_run_id(epic: &str, unit: &str) -> String {
    let digest = Sha256::digest(format!("{epic}/{unit}").as_bytes());
    let mut id = String::from("u-");
    for byte in &digest[..16] {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// What the epic keeps of its plan set.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Overview {
    summary: String,
    out_of_scope: Vec<String>,
}

fn now() -> Result<u64, BoxError> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore> Run<T, L, A, P> {
    /// Follows the epic's units to their ends.
    pub(crate) async fn epic(
        &mut self,
        brief: &Brief,
        set: Artifact,
        units: Vec<UnitRef>,
    ) -> Result<RunOutcome, BoxError> {
        let uri = set.uri.clone();
        let overview: Overview = self
            .read("epic/overview".into(), move |store| async move {
                let set: PlanSet = read(&store, &uri).await?;
                Ok(Overview {
                    summary: line(&set.breakdown.summary, 300),
                    out_of_scope: set
                        .breakdown
                        .requirements
                        .iter()
                        .filter_map(|r| match &r.coverage {
                            Coverage::OutOfScope { reason } => {
                                Some(line(&format!("{} ({reason})", r.text), LINE))
                            }
                            Coverage::Unit { .. } => None,
                        })
                        .collect(),
                })
            })
            .await?;
        self.event(
            "epic",
            None,
            json!({ "units": units.iter().map(|u| &u.id).collect::<Vec<_>>() }),
        )
        .await?;
        let started = self.clock_now("clock/epic-start".into()).await?;
        let mut status: BTreeMap<String, UnitStatus> = units
            .iter()
            .map(|u| (u.id.clone(), UnitStatus::Waiting))
            .collect();
        let mut runs: BTreeMap<String, String> = BTreeMap::new();
        let mut known = 0;
        let mut k: u32 = 0;
        loop {
            k += 1;
            if k > 1 {
                known = self.read_reports(k, &mut status).await?;
            }
            self.start_ready(brief, &set, &units, &mut status, &mut runs)
                .await?;
            let done = status.values().all(UnitStatus::is_final);
            let elapsed = Duration::from_secs(
                self.clock_now(format!("clock/epic-{k}"))
                    .await?
                    .saturating_sub(started),
            );
            let remaining = OWNER_WAIT.saturating_sub(elapsed);
            let out_of_time = !done && remaining < WAKE;
            if out_of_time {
                for current in status.values_mut() {
                    if *current == UnitStatus::Waiting {
                        *current = UnitStatus::Blocked {
                            reason: "the epic ran out of time; start this unit from the Slack head"
                                .into(),
                        };
                    }
                }
            }
            let digest = digest(brief, &self.id, &overview, &units, &status, &runs, k);
            let packets = self.services.packets.clone();
            self.ctx
                .step(move |_| async move { packets.put_digest(digest).await })
                .name(format!("epic/digest-{k}"))
                .await?;
            if done || out_of_time {
                return self.end_epic(&status).await;
            }
            let epic = self.id.clone();
            let packets = self.services.packets.clone();
            let woken = self
                .ctx
                .wait_for_callback::<serde_json::Value>(move |_step, callback_id| async move {
                    packets.arm(epic, callback_id, known).await
                })
                .name(format!("epic/wake-{k}"))
                .timeout(WAKE.min(remaining))
                .await;
            match woken {
                Ok(_) => {}
                Err(error)
                    if matches!(error.kind(), OperationErrorKind::Callback(callback)
                        if matches!(callback.kind(), CallbackErrorKind::TimedOut { .. })) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Reads every unit report and applies the final ones to running units. Returns how many
    /// reports there are.
    async fn read_reports(
        &mut self,
        k: u32,
        status: &mut BTreeMap<String, UnitStatus>,
    ) -> Result<usize, BoxError> {
        let epic = self.id.clone();
        let packets = self.services.packets.clone();
        let reports: Vec<UnitReport> = self
            .ctx
            .step(move |_| async move { packets.reports(epic).await })
            .name(format!("epic/reports-{k}"))
            .await?;
        let known = reports.len();
        for report in reports {
            if let Some(current) = status.get_mut(&report.unit)
                && *current == UnitStatus::Running
                && report.status.is_final()
            {
                self.event(
                    "unit_ended",
                    None,
                    json!({ "unit": report.unit, "status": report.status }),
                )
                .await?;
                *current = report.status;
            }
        }
        Ok(known)
    }

    async fn end_epic(
        &mut self,
        status: &BTreeMap<String, UnitStatus>,
    ) -> Result<RunOutcome, BoxError> {
        let published = status
            .values()
            .filter(|s| matches!(s, UnitStatus::Published { .. }))
            .count();
        self.event(
            "ended",
            None,
            json!({ "end": "epic", "published": published, "units": status.len() }),
        )
        .await?;
        let ends: BTreeMap<&str, &UnitStatus> =
            status.iter().map(|(id, s)| (id.as_str(), s)).collect();
        self.notify(
            Notice::Finished,
            json!({ "published": published, "units": status.len(), "ends": ends }),
        )
        .await?;
        Ok(RunOutcome::Epic {
            published,
            units: status.len(),
        })
    }

    /// Starts every waiting unit whose dependencies are all published, and blocks every waiting
    /// unit a dependency of which ended without being published.
    async fn start_ready(
        &mut self,
        brief: &Brief,
        set: &Artifact,
        units: &[UnitRef],
        status: &mut BTreeMap<String, UnitStatus>,
        runs: &mut BTreeMap<String, String>,
    ) -> Result<(), BoxError> {
        // Blocking propagates down chains of dependencies, so settle it before starting.
        loop {
            let mut changed = false;
            for unit in units {
                if status[&unit.id] != UnitStatus::Waiting {
                    continue;
                }
                let failed = unit.depends_on.iter().find(|dep| {
                    let s = &status[*dep];
                    s.is_final() && !matches!(s, UnitStatus::Published { .. })
                });
                if let Some(dep) = failed {
                    status.insert(
                        unit.id.clone(),
                        UnitStatus::Blocked {
                            reason: format!("{dep} was not published"),
                        },
                    );
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for unit in units {
            if status[&unit.id] != UnitStatus::Waiting {
                continue;
            }
            let start_from: Option<Vec<BranchRef>> = unit
                .depends_on
                .iter()
                .map(|dep| match &status[dep] {
                    UnitStatus::Published { repo, branch } => Some(BranchRef {
                        repo: repo.clone(),
                        branch: branch.clone(),
                    }),
                    _ => None,
                })
                .collect();
            let Some(start_from) = start_from else {
                continue;
            };
            let run_id = unit_run_id(&self.id, &unit.id);
            let start = StartRun {
                run_id: run_id.clone(),
                pipeline: brief.start.pipeline,
                subject: brief.start.subject.clone(),
                notes: brief.start.notes.clone(),
                trigger: format!("epic:{}", self.id),
                dedup_key: format!("{}/{}", self.id, unit.id),
                port_target: brief.start.port_target.clone(),
                parent: Some(ParentRef {
                    run_id: self.id.clone(),
                    unit: unit.id.clone(),
                    title: unit.title.clone(),
                    plan: unit.plan.clone(),
                    plan_set: set.clone(),
                    start_from,
                }),
                // A unit's needs-you notices go back to where the epic was asked for.
                origin: brief.start.origin.clone(),
            };
            let packets = self.services.packets.clone();
            let parent = self.id.clone();
            self.ctx
                .step(move |_| async move { packets.start_run(start, parent).await })
                .name(format!("epic/start-{}", unit.id))
                .await?;
            self.event(
                "unit_started",
                None,
                json!({ "unit": unit.id, "run_id": run_id }),
            )
            .await?;
            status.insert(unit.id.clone(), UnitStatus::Running);
            runs.insert(unit.id.clone(), run_id);
        }
        Ok(())
    }

    /// A unit's run reports how it ended to its epic, and wakes the epic.
    pub(crate) async fn report_to_epic(
        &mut self,
        parent: &ParentRef,
        outcome: &Result<RunOutcome, BoxError>,
    ) -> Result<(), BoxError> {
        let status = match (outcome, &self.push) {
            (Ok(RunOutcome::Approved { published }), Some(push)) if *published > 0 => {
                UnitStatus::Published {
                    repo: push.repo.clone(),
                    branch: push.branch.clone(),
                }
            }
            (Ok(RunOutcome::Approved { .. }), _) => UnitStatus::Failed {
                reason: "approved with nothing published".into(),
            },
            (Ok(RunOutcome::Discarded), _) => UnitStatus::Discarded,
            (Ok(RunOutcome::Expired), _) => UnitStatus::Expired,
            (Ok(RunOutcome::Epic { .. }), _) => UnitStatus::Failed {
                reason: "a unit can't be an epic".into(),
            },
            (Err(error), _) => UnitStatus::Failed {
                reason: line(&format!("{error:#}"), LINE),
            },
        };
        let report = UnitReport {
            unit: parent.unit.clone(),
            status,
        };
        let (epic, packets) = (parent.run_id.clone(), self.services.packets.clone());
        self.ctx
            .step(move |_| async move { packets.report(epic, report).await })
            .name("epic-report".to_owned())
            .await?;
        let (epic, packets) = (parent.run_id.clone(), self.services.packets.clone());
        self.ctx
            .step(move |_| async move { packets.wake(epic).await })
            .name("epic-wake".to_owned())
            .await?;
        Ok(())
    }

    async fn clock_now(&self, name: String) -> Result<u64, BoxError> {
        Ok(self.ctx.step(|_| async { now() }).name(name).await?)
    }
}

fn digest(
    brief: &Brief,
    run_id: &str,
    overview: &Overview,
    units: &[UnitRef],
    status: &BTreeMap<String, UnitStatus>,
    runs: &BTreeMap<String, String>,
    version: u32,
) -> Digest {
    let count = |f: fn(&UnitStatus) -> bool| status.values().filter(|s| f(s)).count();
    let published = count(|s| matches!(s, UnitStatus::Published { .. }));
    let running = count(|s| matches!(s, UnitStatus::Running));
    let waiting = count(|s| matches!(s, UnitStatus::Waiting));
    let stopped = units.len() - published - running - waiting;
    let mut parts = vec![format!("{published} published")];
    for (n, what) in [
        (running, "running"),
        (waiting, "waiting"),
        (stopped, "stopped"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {what}"));
        }
    }
    Digest {
        run_id: run_id.to_owned(),
        subject: brief.header.subject.clone(),
        headline: line(
            &format!("{} units: {}", units.len(), parts.join(", ")),
            LINE,
        ),
        summary: overview.summary.clone(),
        units: units
            .iter()
            .map(|unit| DigestUnit {
                id: unit.id.clone(),
                title: unit.title.clone(),
                depends_on: unit.depends_on.clone(),
                status: status[&unit.id].clone(),
                run_id: runs.get(&unit.id).cloned(),
            })
            .collect(),
        out_of_scope: overview.out_of_scope.clone(),
        version,
    }
}

#[cfg(test)]
mod tests {
    use super::unit_run_id;

    #[test]
    fn unit_run_ids_are_stable_short_and_distinct() {
        let id = unit_run_id("r-0123456789abcdef0123456789abcdef", "tmux-flicker");
        assert_eq!(id.len(), 34);
        assert!(id.starts_with("u-"));
        assert_eq!(
            id,
            unit_run_id("r-0123456789abcdef0123456789abcdef", "tmux-flicker")
        );
        assert_ne!(
            id,
            unit_run_id("r-0123456789abcdef0123456789abcdef", "png-images")
        );
    }
}
