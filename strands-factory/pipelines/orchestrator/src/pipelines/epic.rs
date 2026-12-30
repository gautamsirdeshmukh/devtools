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
//!
//! A unit doesn't wait for the whole plan set: between planning rounds, a unit starts once both
//! critics accept its own plan, no open breakdown objection names it, it has no design question
//! for the owner, and the units it depends on are published. The rest keep revising. A started
//! unit's plan doesn't change under it: a revision that changes its scope, change map or
//! dependencies goes to the owner instead.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_durable_execution_sdk::{BoxError, CallbackErrorKind, OperationErrorKind};
use pipelines_protocol::inputs::{BranchRef, Notice, ParentRef, Revision, StartRun};
use pipelines_protocol::job::Artifact;
use pipelines_protocol::packet::{Digest, DigestUnit, UnitStatus};
use pipelines_protocol::roles::{Coverage, PlanSet};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::Brief;
use super::plan::UnitRef;
use super::questions::Questions;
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

/// Where an epic's units stand, from planning, when the first units may start, to the epic's
/// end.
#[derive(Default)]
pub(crate) struct Units {
    /// Each unit of the latest plan set, and each started unit.
    status: BTreeMap<String, UnitStatus>,
    /// The run of each started unit.
    runs: BTreeMap<String, String>,
    /// Each started unit as it started, with the plan set it started from.
    started: BTreeMap<String, (UnitRef, Artifact)>,
    /// The last digest version.
    version: u32,
    /// How many unit reports the epic has read.
    known: usize,
    /// The latest plan set planning wrote.
    latest: Option<Artifact>,
    /// The design questions its plans raised.
    pub(crate) questions: Questions,
}

impl Units {
    /// Whether any unit has started.
    pub(crate) fn any_started(&self) -> bool {
        !self.started.is_empty()
    }

    /// Records the latest plan set, as planning writes it.
    pub(crate) fn wrote(&mut self, set: &Artifact) {
        self.latest = Some(set.clone());
    }

    /// The units that started, in id order.
    fn started_ids(&self) -> Vec<&str> {
        self.started.keys().map(String::as_str).collect()
    }

    /// For the planner, once units have started: which ones, and that they stay as they are.
    pub(crate) fn planner_note(&self) -> Option<String> {
        let running = self.any_started().then(|| {
            format!(
                "Already running from their accepted plans: {}. Keep each of these units as it \
                 is (id, scope, change map and dependencies); a change one of them needs goes in \
                 a new unit.",
                self.started_ids().join(", ")
            )
        });
        let parts: Vec<String> = running
            .into_iter()
            .chain(self.questions.planner_note())
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// After the owner sends planning back once units have started: revise the latest plan set,
    /// rather than plan afresh around running units.
    pub(crate) fn revision(&self) -> Option<Revision> {
        self.latest
            .as_ref()
            .filter(|_| self.any_started())
            .map(|set| Revision {
                plan: set.uri.clone(),
                critiques: Vec::new(),
                angle: None,
                unit: None,
            })
    }

    /// Follows `units`, the latest plan set's: a new unit waits, and a unit that is no longer in
    /// the plan and never started is forgotten.
    fn follow(&mut self, units: &[UnitRef]) {
        let ids: BTreeSet<&str> = units.iter().map(|u| u.id.as_str()).collect();
        self.status
            .retain(|id, _| ids.contains(id.as_str()) || self.started.contains_key(id));
        for unit in units {
            self.status
                .entry(unit.id.clone())
                .or_insert(UnitStatus::Waiting);
        }
    }

    fn running(&self) -> bool {
        self.status.values().any(|s| *s == UnitStatus::Running)
    }
}

/// What a revised plan set `now` changes of the started unit `id`, which started from `was`:
/// whether it is still in the plan, and its dependencies, scope (acceptance criteria, what is
/// out of scope, which requirements it covers) and change map.
#[must_use]
pub(crate) fn started_changes(id: &str, was: &PlanSet, now: &PlanSet) -> Vec<&'static str> {
    let (Some(old), Some(new)) = (was.unit(id), now.unit(id)) else {
        return vec!["it is no longer in the plan"];
    };
    let sorted = |deps: &[String]| deps.iter().cloned().collect::<BTreeSet<_>>();
    let covers = |set: &PlanSet| {
        set.breakdown
            .requirements
            .iter()
            .filter(|r| matches!(&r.coverage, Coverage::Unit { unit } if unit == id))
            .map(|r| r.id.clone())
            .collect::<BTreeSet<_>>()
    };
    let mut changes = Vec::new();
    if sorted(&old.depends_on) != sorted(&new.depends_on) {
        changes.push("its dependencies");
    }
    let (was_contract, now_contract) = (&old.plan.contract, &new.plan.contract);
    if was_contract.acceptance_criteria != now_contract.acceptance_criteria
        || was_contract.out_of_scope != now_contract.out_of_scope
        || covers(was) != covers(now)
    {
        changes.push("its scope");
    }
    if old.plan.change_map != new.plan.change_map {
        changes.push("its change map");
    }
    changes
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore> Run<T, L, A, P> {
    /// Follows the epic's units to their ends, `state` holding those started during planning.
    pub(crate) async fn epic(
        &mut self,
        brief: &Brief,
        set: Artifact,
        units: Vec<UnitRef>,
        mut state: Units,
    ) -> Result<RunOutcome, BoxError> {
        let overview = self.overview("epic/overview".into(), &set).await?;
        self.event(
            "epic",
            None,
            json!({ "units": units.iter().map(|u| &u.id).collect::<Vec<_>>() }),
        )
        .await?;
        let started = self.clock_now("clock/epic-start".into()).await?;
        state.follow(&units);
        let mut k: u32 = 0;
        loop {
            k += 1;
            // Units started during planning may have ended already.
            if k > 1 || state.running() {
                state.known = self
                    .read_reports(format!("epic/reports-{k}"), &mut state.status)
                    .await?;
            }
            block_unreachable(&units, &mut state.status);
            self.start_ready(brief, &set, &units, &mut state, |_| true)
                .await?;
            let done = state.status.values().all(UnitStatus::is_final);
            let elapsed = Duration::from_secs(
                self.clock_now(format!("clock/epic-{k}"))
                    .await?
                    .saturating_sub(started),
            );
            let remaining = OWNER_WAIT.saturating_sub(elapsed);
            let out_of_time = !done && remaining < WAKE;
            if out_of_time {
                for current in state.status.values_mut() {
                    if *current == UnitStatus::Waiting {
                        *current = UnitStatus::Blocked {
                            reason: "the epic ran out of time; start this unit from the Slack head"
                                .into(),
                        };
                    }
                }
            }
            state.version += 1;
            let digest = digest(
                brief,
                &self.id,
                &overview,
                &units,
                &state.status,
                &state.runs,
                digest_version(self.attempt, state.version),
            );
            let packets = self.services.packets.clone();
            self.ctx
                .step(move |_| async move { packets.put_digest(digest).await })
                .name(format!("epic/digest-{k}"))
                .await?;
            if done || out_of_time {
                return self.end_epic(&state.status).await;
            }
            let known = state.known;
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

    /// Starts, between planning rounds, every unit of the plan set `set` that `ready` allows
    /// and whose dependencies are published, and updates the digest when a unit started or
    /// ended. Round `p` names the steps.
    pub(crate) async fn start_early(
        &mut self,
        brief: &Brief,
        p: u32,
        set: &Artifact,
        units: &[UnitRef],
        ready: impl Fn(&UnitRef) -> bool,
        state: &mut Units,
    ) -> Result<(), BoxError> {
        state.follow(units);
        let before = state.status.clone();
        if state.running() {
            state.known = self
                .read_reports(format!("epic/early-reports-{p}"), &mut state.status)
                .await?;
        }
        let waiting: BTreeSet<String> = units
            .iter()
            .filter(|u| state.status[&u.id] == UnitStatus::Waiting)
            .map(|u| u.id.clone())
            .collect();
        self.start_ready(brief, set, units, state, ready).await?;
        let new: Vec<&str> = waiting
            .iter()
            .filter(|id| state.status[*id] == UnitStatus::Running)
            .map(String::as_str)
            .collect();
        if !new.is_empty() {
            self.event(
                "early_start",
                Some(&format!("plan-{p}")),
                json!({ "units": new, "started": state.started.len() }),
            )
            .await?;
        }
        if state.status == before {
            return Ok(());
        }
        let overview = self
            .overview(format!("epic/early-overview-{p}"), set)
            .await?;
        state.version += 1;
        let digest = digest(
            brief,
            &self.id,
            &overview,
            units,
            &state.status,
            &state.runs,
            digest_version(self.attempt, state.version),
        );
        let packets = self.services.packets.clone();
        self.ctx
            .step(move |_| async move { packets.put_digest(digest).await })
            .name(format!("epic/early-digest-{p}"))
            .await?;
        Ok(())
    }

    /// What round `step`'s plan set `set`, with `units`, changes of the units that already
    /// started, one line per changed unit.
    pub(crate) async fn changed_started(
        &self,
        step: &str,
        set: &Artifact,
        units: &[UnitRef],
        state: &Units,
    ) -> Result<Vec<String>, BoxError> {
        // A unit whose plan and dependencies are byte-for-byte the same is unchanged.
        let suspect: Vec<(String, Artifact)> = state
            .started
            .iter()
            .filter(|(id, (was, _))| {
                !units.iter().any(|u| {
                    &u.id == *id
                        && u.plan.sha256 == was.plan.sha256
                        && u.depends_on == was.depends_on
                })
            })
            .map(|(id, (_, from))| (id.clone(), from.clone()))
            .collect();
        if suspect.is_empty() {
            return Ok(Vec::new());
        }
        let uri = set.uri.clone();
        self.read(format!("{step}/started"), move |store| async move {
            let now: PlanSet = read(&store, &uri).await?;
            let mut sets: BTreeMap<String, PlanSet> = BTreeMap::new();
            let mut lines = Vec::new();
            for (id, from) in suspect {
                if !sets.contains_key(&from.uri) {
                    let was: PlanSet = read(&store, &from.uri).await?;
                    sets.insert(from.uri.clone(), was);
                }
                let changes = started_changes(&id, &sets[&from.uri], &now);
                if !changes.is_empty() {
                    lines.push(line(
                        &format!("{id}: the revision changes {}", changes.join(" and ")),
                        LINE,
                    ));
                }
            }
            Ok(lines)
        })
        .await
    }

    /// What the epic shows of the plan set `set`.
    async fn overview(&self, name: String, set: &Artifact) -> Result<Overview, BoxError> {
        let uri = set.uri.clone();
        self.read(name, move |store| async move {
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
        .await
    }

    /// Reads every unit report, in step `name`, and applies the final ones to running units.
    /// Returns how many reports there are.
    async fn read_reports(
        &mut self,
        name: String,
        status: &mut BTreeMap<String, UnitStatus>,
    ) -> Result<usize, BoxError> {
        let epic = self.id.clone();
        let packets = self.services.packets.clone();
        let reports: Vec<UnitReport> = self
            .ctx
            .step(move |_| async move { packets.reports(epic).await })
            .name(name)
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

    /// Starts every waiting unit of `units` that `ready` allows and whose dependencies are all
    /// published, from the plan set `set`.
    async fn start_ready(
        &mut self,
        brief: &Brief,
        set: &Artifact,
        units: &[UnitRef],
        state: &mut Units,
        ready: impl Fn(&UnitRef) -> bool,
    ) -> Result<(), BoxError> {
        for unit in units {
            if state.status[&unit.id] != UnitStatus::Waiting || !ready(unit) {
                continue;
            }
            let start_from: Option<Vec<BranchRef>> = unit
                .depends_on
                .iter()
                .map(|dep| match &state.status[dep] {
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
            state.status.insert(unit.id.clone(), UnitStatus::Running);
            state.runs.insert(unit.id.clone(), run_id);
            state
                .started
                .insert(unit.id.clone(), (unit.clone(), set.clone()));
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

/// Blocks every waiting unit a dependency of which ended without being published. Blocking
/// propagates down chains of dependencies, so this settles it before anything starts.
fn block_unreachable(units: &[UnitRef], status: &mut BTreeMap<String, UnitStatus>) {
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
}

/// How many digest versions an attempt may write before the next attempt's start above them.
const VERSIONS_PER_ATTEMPT: u32 = 1_000_000;

/// The digest version `k` of attempt `attempt`: above every version an earlier attempt wrote,
/// so a redrive's digests update the epic's one message rather than being dropped as older.
pub(crate) fn digest_version(attempt: u32, k: u32) -> u32 {
    attempt
        .saturating_mul(VERSIONS_PER_ATTEMPT)
        .saturating_add(k)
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
    use pipelines_protocol::roles::{Coverage, PlanSet};

    use super::{started_changes, unit_run_id};

    fn two(
        a_deps: &[&str],
        a_criteria: &[&str],
        a_files: &[&str],
    ) -> Result<PlanSet, serde_json::Error> {
        let plan = |criteria: &[&str], files: &[&str]| {
            serde_json::json!({
                "contract": { "summary": "s", "acceptance_criteria": criteria, "out_of_scope": [], "rejected_claims": [] },
                "tests": [],
                "change_map": files.iter().map(|f| serde_json::json!({ "path": f, "behavior": "b" })).collect::<Vec<_>>(),
                "reuse": [], "public_api_changes": [], "new_dependencies": [], "needs_property_tests": false,
                "critical_rust": [], "parity_out_of_scope": [], "bug": null, "risks": [], "open_questions": []
            })
        };
        serde_json::from_value(serde_json::json!({
            "breakdown": { "summary": "s", "requirements": [
                { "id": "r-1", "text": "A", "source": "issue", "coverage": { "kind": "unit", "unit": "a" } },
                { "id": "r-2", "text": "B", "source": "issue", "coverage": { "kind": "unit", "unit": "b" } }
            ] },
            "units": [
                { "id": "a", "title": "A", "depends_on": a_deps, "plan": plan(a_criteria, a_files) },
                { "id": "b", "title": "B", "depends_on": [], "plan": plan(&["b works"], &["b.py"]) }
            ]
        }))
    }

    #[test]
    fn a_started_unit_changes_with_its_dependencies_scope_or_change_map_only()
    -> Result<(), serde_json::Error> {
        let was = two(&[], &["a works"], &["a.py"])?;
        assert!(started_changes("a", &was, &was).is_empty());
        // Wording elsewhere in its plan, and another unit's changes, are not its changes.
        let mut reworded = was.clone();
        reworded.units[0].plan.contract.summary = "reworded".into();
        reworded.units[0].plan.risks.push("a risk".into());
        reworded.units[1].plan.change_map.clear();
        assert!(started_changes("a", &was, &reworded).is_empty());
        assert_eq!(
            started_changes(
                "a",
                &was,
                &two(&["b"], &["a works", "and more"], &["a.py", "c.py"])?
            ),
            ["its dependencies", "its scope", "its change map"]
        );
        // Taking on another requirement changes its scope.
        let mut more = was.clone();
        more.breakdown.requirements[1].coverage = Coverage::Unit { unit: "a".into() };
        assert_eq!(started_changes("a", &was, &more), ["its scope"]);
        let mut gone = was.clone();
        gone.units.remove(0);
        assert_eq!(
            started_changes("a", &was, &gone),
            ["it is no longer in the plan"]
        );
        Ok(())
    }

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
