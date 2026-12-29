//! Planning: the planner writes a plan set (the work as one or more units, each a full plan), two
//! critics judge it independently and then in dialogue, and the plan set is revised until both
//! accept every part of it.
//!
//! A one-unit plan set gets one critique per critic, which judges the plan and its coverage of
//! the issue. A plan set with several units gets one critique per critic of the breakdown
//! (coverage, overlap, dependencies, grouping) and one of each unit, all in parallel; a unit both
//! critics accepted is not critiqued again while its plan is unchanged.
//!
//! In a plan set with several units, a unit can start before the rest are accepted: see
//! [`super::epic`].
//!
//! Only a blocking objection with evidence forces a revision. When the planner couldn't
//! reproduce a reported bug or judged it contrived, both critics check the bug independently
//! instead; when neither finds it real, nothing is implemented.

use std::collections::BTreeMap;

use aws_durable_execution_sdk::BoxError;
use pipelines_protocol::inputs::{CriticFocus, Revision, RoleInput, Workspace};
use pipelines_protocol::job::{Artifact, Executor, Job, JobResult};
use pipelines_protocol::packet::{Details, Packet, PublishAction, Verdict};
use pipelines_protocol::roles::{Critique, CritiqueVerdict, PlanSet};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::Brief;
use super::epic::Units;
use crate::artifacts::{ArtifactStore, output, read};
use crate::items::kebab;
use crate::owner::PacketStore;
use crate::packet::{self, LINE, line};
use crate::progress::{Next, Tracker, fingerprint, normalize};
use crate::run::Run;
use crate::runlog::RunLog;
use crate::transport::Transport;

/// The two plan critics: their role and their focus.
const CRITICS: [(&str, CriticFocus); 2] = [
    ("plan-critic-correctness", CriticFocus::Correctness),
    ("plan-critic-buildability", CriticFocus::Buildability),
];

/// One unit of a plan set, as the rest of the run refers to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UnitRef {
    /// The unit.
    pub id: String,
    /// Its pull-request title.
    pub title: String,
    /// The units it waits for.
    pub depends_on: Vec<String>,
    /// Its plan, `plan-<unit>.json`, as its executor reported it.
    pub plan: Artifact,
}

/// How planning ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Planned {
    /// Both critics accepted every part of the plan set.
    Accepted {
        /// The plan set.
        set: Artifact,
        /// Its units, in plan order.
        units: Vec<UnitRef>,
        /// Whether a unit has a question that changes the design, which blocks implementation
        /// until the owner answers it.
        blocked: bool,
    },
    /// Neither critic could confirm the bug the planner couldn't reproduce or judged contrived.
    NotReal {
        /// The plan set.
        plan: String,
        /// Both critics' bug checks.
        critiques: Vec<String>,
    },
    /// A revision changes units that already started, which the owner decides on.
    Changed {
        /// The revised plan set.
        set: Artifact,
        /// What changes, one line per started unit.
        changes: Vec<String>,
    },
    /// The critics kept objecting after every angle.
    Stuck {
        /// The objections still standing.
        objections: Vec<String>,
        /// The rounds so far.
        attempts: String,
    },
}

/// What the loop keeps of a plan set.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct PlanDigest {
    /// The units.
    units: Vec<UnitRef>,
    /// A one-unit plan whose planner couldn't reproduce the bug, or judged it not legitimate.
    bug_unconfirmed: bool,
    /// The units with a question that changes the design.
    #[serde(default)]
    questions: Vec<String>,
}

/// What the loop keeps of a critique.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct CritiqueDigest {
    /// The critique.
    uri: String,
    /// Fingerprints of the blocking objections with evidence, when the verdict is revise.
    forcing: Vec<String>,
    /// Those objections, one line each.
    claims: Vec<String>,
    /// The critic's bug check found the bug real.
    bug_real: bool,
    /// The units a blocking breakdown objection with evidence names, which can't start while it
    /// stands.
    #[serde(default)]
    holds: Vec<String>,
}

impl CritiqueDigest {
    fn of(focus: CriticFocus, scope: Option<&str>, critique: &Critique, uri: String) -> Self {
        let focus = kebab(&focus);
        let breakdown = scope.is_none();
        let scope = scope.unwrap_or("plan");
        let forcing: Vec<_> = critique
            .objections
            .iter()
            .filter(|objection| {
                critique.verdict == CritiqueVerdict::Revise
                    && objection.blocking
                    && objection.evidence.is_some()
            })
            .collect();
        Self {
            uri,
            forcing: forcing
                .iter()
                .map(|objection| {
                    fingerprint(&[
                        "objection",
                        &focus,
                        scope,
                        &objection.section,
                        &normalize(&objection.claim),
                    ])
                })
                .collect(),
            claims: forcing
                .iter()
                .map(|objection| match scope {
                    "plan" => line(&objection.claim, LINE),
                    unit => line(&format!("{unit}: {}", objection.claim), LINE),
                })
                .collect(),
            bug_real: critique
                .bug_check
                .as_ref()
                .is_some_and(|check| check.legitimate),
            holds: forcing
                .iter()
                .filter(|objection| breakdown || objection.section == "breakdown")
                .flat_map(|objection| objection.units.iter().cloned())
                .collect(),
        }
    }
}

/// Both critics' critiques of one scope: the breakdown (`None`) or a unit.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Scoped {
    scope: Option<String>,
    critiques: Vec<CritiqueDigest>,
}

impl Scoped {
    fn forcing(&self) -> bool {
        self.critiques.iter().any(|c| !c.forcing.is_empty())
    }
}

/// Whether a unit of a plan round is ready to start on its own: both critics accepted its plan
/// as it is now, no blocking breakdown objection names it, and it has no design question.
struct Ready<'a> {
    accepted: &'a BTreeMap<String, String>,
    rounds: &'a [Scoped],
    digest: &'a PlanDigest,
}

impl Ready<'_> {
    /// Starts round `p`'s ready units of a plan set `set` with several units.
    async fn start<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore>(
        &self,
        run: &mut Run<T, L, A, P>,
        brief: &Brief,
        p: u32,
        set: &Artifact,
        state: &mut Units,
    ) -> Result<(), BoxError> {
        if self.digest.units.len() < 2 {
            return Ok(());
        }
        run.start_early(brief, p, set, &self.digest.units, |u| self.is(u), state)
            .await
    }

    fn is(&self, unit: &UnitRef) -> bool {
        let held = self
            .rounds
            .iter()
            .flat_map(|scoped| &scoped.critiques)
            .any(|c| c.holds.contains(&unit.id));
        self.accepted.get(&unit.id) == Some(&unit.plan.sha256)
            && !held
            && !self.digest.questions.contains(&unit.id)
    }
}

/// Records each unit scope of `rounds` with no forcing objection as accepted, at its plan's
/// SHA-256.
fn accept_units(accepted: &mut BTreeMap<String, String>, rounds: &[Scoped], units: &[UnitRef]) {
    for scoped in rounds {
        if let Some(id) = &scoped.scope
            && !scoped.forcing()
            && let Some(unit) = units.iter().find(|u| &u.id == id)
        {
            accepted.insert(id.clone(), unit.plan.sha256.clone());
        }
    }
}

/// The owner's `notes`, and once units run, that the planner keeps them as they are.
fn with_running(notes: Option<String>, epic: Option<&Units>) -> Option<String> {
    match (notes, epic.and_then(Units::planner_note)) {
        (Some(notes), Some(running)) => Some(format!("{notes}\n\n{running}")),
        (notes, running) => notes.or(running),
    }
}

/// The scopes a round critiques: the plan of a one-unit set; otherwise the breakdown and every
/// unit both critics haven't accepted as it is now.
fn scopes(units: &[UnitRef], accepted: &BTreeMap<String, String>) -> Vec<Option<String>> {
    if units.len() == 1 {
        return vec![None];
    }
    std::iter::once(None)
        .chain(
            units
                .iter()
                .filter(|u| accepted.get(&u.id) != Some(&u.plan.sha256))
                .map(|u| Some(u.id.clone())),
        )
        .collect()
}

/// The step of a critique round: `{kind}-{p}`, plus `-{unit}` for a unit's critique.
fn scoped_step(kind: &str, p: u32, scope: Option<&str>) -> String {
    match scope {
        None => format!("{kind}-{p}"),
        Some(unit) => format!("{kind}-{p}-{unit}"),
    }
}

/// The plan set's units, with the artifact each unit's plan was reported as.
fn units_of(set: &PlanSet, artifacts: &[Artifact]) -> Result<Vec<UnitRef>, BoxError> {
    set.units
        .iter()
        .map(|unit| {
            let file = PlanSet::unit_file(&unit.id);
            let plan = artifacts
                .iter()
                .find(|artifact| artifact.name == file)
                .cloned()
                .ok_or_else(|| format!("the planner's job reported no {file}"))?;
            Ok(UnitRef {
                id: unit.id.clone(),
                title: unit.title.clone(),
                depends_on: unit.depends_on.clone(),
                plan,
            })
        })
        .collect()
}

/// The forcing items of a bug check: each critic that reproduced the bug the planner couldn't.
fn bug_forcing(critiques: &[CritiqueDigest]) -> (Vec<String>, Vec<String>) {
    CRITICS
        .iter()
        .zip(critiques)
        .filter(|(_, critique)| critique.bug_real)
        .map(|((_, focus), _)| {
            let focus = kebab(focus);
            (
                fingerprint(&["bug", &focus]),
                format!("the {focus} critic reproduced the bug"),
            )
        })
        .unzip()
}

fn artifact_named(result: &JobResult, uri: &str) -> Result<Artifact, BoxError> {
    result
        .artifacts
        .iter()
        .find(|artifact| artifact.uri == uri)
        .cloned()
        .ok_or_else(|| format!("no artifact {uri}").into())
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore> Run<T, L, A, P> {
    /// Plans until both critics accept every part of the plan set, the bug turns out not to be
    /// real, or the loop is stuck.
    ///
    /// `revision` starts from an earlier plan set, as a re-plan does; `check_bug` lets critics
    /// check a bug the planner couldn't confirm. With `epic`, an epic's own planning, units start
    /// between rounds as they become ready, and a revision that changes a started unit ends
    /// planning as [`Planned::Changed`].
    pub(crate) async fn plan(
        &mut self,
        brief: &Brief,
        workspace: &Workspace,
        notes: Option<String>,
        mut revision: Option<Revision>,
        check_bug: bool,
        mut epic: Option<&mut Units>,
    ) -> Result<Planned, BoxError> {
        let unit = revision.as_ref().and_then(|r| r.unit.clone());
        let mut tracker = Tracker::default();
        // Units both critics accepted, by the SHA-256 of the plan they accepted.
        let mut accepted: BTreeMap<String, String> = BTreeMap::new();
        loop {
            self.plans += 1;
            let p = self.plans;
            let step = format!("plan-{p}");
            let input = RoleInput::Planner {
                workspace: workspace.clone(),
                subject: brief.start.subject.clone(),
                notes: with_running(notes.clone(), epic.as_deref()),
                revision: revision.take(),
                port_target: brief.start.port_target.clone(),
            };
            let job = self.job(&step, "planner", Executor::Desktop, &input)?;
            let result = self.run_job(job.clone()).await?;
            let uri = output(&job, &result)?;
            let set = artifact_named(&result, &uri)?;
            let digest = self
                .plan_digest(&step, &uri, result.artifacts.clone())
                .await?;
            if let Some(state) = epic.as_deref_mut() {
                let changes = self.guard_started(&step, &set, &digest, state).await?;
                if !changes.is_empty() {
                    return Ok(Planned::Changed { set, changes });
                }
            }
            let bug_check = check_bug && digest.bug_unconfirmed;
            let scopes = scopes(&digest.units, &accepted);
            let rounds = self
                .critique(brief, workspace, p, &uri, &scopes, bug_check)
                .await?;
            let (forcing, claims) = if bug_check {
                let critiques = &rounds[0].critiques;
                if !critiques.iter().any(|critique| critique.bug_real) {
                    return Ok(Planned::NotReal {
                        plan: uri,
                        critiques: critiques.iter().map(|c| c.uri.clone()).collect(),
                    });
                }
                bug_forcing(critiques)
            } else {
                rounds
                    .iter()
                    .flat_map(|scoped| &scoped.critiques)
                    .flat_map(|c| c.forcing.iter().cloned().zip(c.claims.iter().cloned()))
                    .unzip()
            };
            accept_units(&mut accepted, &rounds, &digest.units);
            let blocked = !digest.questions.is_empty();
            // Short of a clean acceptance, which starts every unit at once, start the units that
            // are ready on their own while the rest are revised.
            if let Some(state) = epic.as_deref_mut()
                && (!forcing.is_empty() || blocked)
                && !bug_check
            {
                let ready = Ready {
                    accepted: &accepted,
                    rounds: &rounds,
                    digest: &digest,
                };
                ready.start(self, brief, p, &set, state).await?;
            }
            if forcing.is_empty() {
                return Ok(Planned::Accepted {
                    set,
                    units: digest.units,
                    blocked,
                });
            }
            let angle = match tracker.observe(&step, &forcing) {
                Next::Continue => None,
                Next::Change(shift) => {
                    let angle = shift.angle(&tracker.attempts(), &claims.join("; "));
                    self.event("stalled", Some(&step), json!({ "angle": angle }))
                        .await?;
                    Some(angle)
                }
                Next::Escalate => {
                    self.event("escalated", Some(&step), json!({ "open": claims.len() }))
                        .await?;
                    return Ok(Planned::Stuck {
                        objections: claims,
                        attempts: tracker.attempts(),
                    });
                }
            };
            tracker.answered(forcing);
            revision = Some(Revision {
                plan: uri,
                // A bug check revises against both critics' checks; otherwise only the scopes
                // with a forcing objection go back.
                critiques: rounds
                    .iter()
                    .filter(|scoped| bug_check || scoped.forcing())
                    .flat_map(|scoped| scoped.critiques.iter().map(|c| c.uri.clone()))
                    .collect(),
                angle,
                unit: unit.clone(),
            });
        }
    }

    /// Records the plan set `set` of `step`, and returns what it changes of the units that
    /// already started, which ends planning for the owner when anything.
    async fn guard_started(
        &mut self,
        step: &str,
        set: &Artifact,
        digest: &PlanDigest,
        state: &mut Units,
    ) -> Result<Vec<String>, BoxError> {
        state.wrote(set);
        if !state.any_started() {
            return Ok(Vec::new());
        }
        let changes = self
            .changed_started(step, set, &digest.units, state)
            .await?;
        if !changes.is_empty() {
            self.event("started_changed", Some(step), json!({ "changes": changes }))
                .await?;
        }
        Ok(changes)
    }

    /// Reads the plan set the planner wrote in `step`, and keeps what the loop needs.
    async fn plan_digest(
        &self,
        step: &str,
        uri: &str,
        artifacts: Vec<Artifact>,
    ) -> Result<PlanDigest, BoxError> {
        let uri = uri.to_owned();
        self.read(format!("{step}/digest"), move |store| async move {
            let set: PlanSet = read(&store, &uri).await?;
            set.check()?;
            let one = set.units.len() == 1;
            Ok(PlanDigest {
                units: units_of(&set, &artifacts)?,
                bug_unconfirmed: one
                    && set.units[0]
                        .plan
                        .bug
                        .as_ref()
                        .is_some_and(|bug| bug.repro.is_none() || !bug.legitimate),
                questions: set
                    .units
                    .iter()
                    .filter(|unit| unit.plan.open_questions.iter().any(|q| q.blocks_design))
                    .map(|unit| unit.id.clone())
                    .collect(),
            })
        })
        .await
    }

    /// Both critics judge every scope independently; for each scope either asks a revision of,
    /// each then questions the other's critique and gives a final one. A bug check has no
    /// dialogue. Every scope's critiques run in parallel.
    async fn critique(
        &mut self,
        brief: &Brief,
        workspace: &Workspace,
        p: u32,
        plan: &str,
        scopes: &[Option<String>],
        check_bug: bool,
    ) -> Result<Vec<Scoped>, BoxError> {
        let kind = if check_bug { "bug-check" } else { "critique" };
        let mut inputs = Vec::new();
        let mut jobs = Vec::new();
        for scope in scopes {
            let step = scoped_step(kind, p, scope.as_deref());
            for (role, focus) in CRITICS {
                let input = RoleInput::PlanCritic {
                    workspace: workspace.clone(),
                    subject: brief.start.subject.clone(),
                    plan: plan.to_owned(),
                    focus,
                    check_bug,
                    peer: None,
                    unit: scope.clone(),
                };
                jobs.push(self.job(&step, role, Executor::Desktop, &input)?);
                inputs.push(input);
            }
        }
        let independent = self
            .critiques(&format!("{kind}-{p}/all"), scopes, jobs)
            .await?;
        if check_bug || independent.iter().all(|s| !s.forcing()) {
            return Ok(independent);
        }
        // Dialogue, for each scope with a forcing objection: each critic questions the other's
        // independent critique.
        let mut dialogue_scopes = Vec::new();
        let mut jobs = Vec::new();
        for (scoped, pair) in independent.iter().zip(inputs.chunks(CRITICS.len())) {
            if !scoped.forcing() {
                continue;
            }
            let step = scoped_step("dialogue", p, scoped.scope.as_deref());
            for (((role, _), input), other) in CRITICS
                .iter()
                .zip(pair.iter().cloned())
                .zip(scoped.critiques.iter().rev())
            {
                let mut input = input;
                if let RoleInput::PlanCritic { peer, .. } = &mut input {
                    *peer = Some(other.uri.clone());
                }
                jobs.push(self.job(&step, role, Executor::Desktop, &input)?);
            }
            dialogue_scopes.push(scoped.scope.clone());
        }
        let finals = self
            .critiques(&format!("dialogue-{p}/all"), &dialogue_scopes, jobs)
            .await?;
        Ok(independent
            .into_iter()
            .map(|scoped| {
                finals
                    .iter()
                    .find(|f| f.scope == scoped.scope)
                    .cloned()
                    .unwrap_or(scoped)
            })
            .collect())
    }

    /// Runs `jobs` (both critics, in [`CRITICS`] order, for each of `scopes` in order) and keeps
    /// each critique's digest.
    async fn critiques(
        &mut self,
        name: &str,
        scopes: &[Option<String>],
        jobs: Vec<Job>,
    ) -> Result<Vec<Scoped>, BoxError> {
        let results = self.run_jobs(name, jobs.clone()).await?;
        let uris = jobs
            .iter()
            .zip(&results)
            .map(|(job, result)| output(job, result))
            .collect::<Result<Vec<_>, _>>()?;
        let scopes = scopes.to_vec();
        self.read(format!("{name}/digest"), move |store| async move {
            let mut out = Vec::new();
            for (scope, uris) in scopes.into_iter().zip(uris.chunks(CRITICS.len())) {
                let mut critiques = Vec::new();
                for ((_, focus), uri) in CRITICS.iter().zip(uris) {
                    let critique: Critique = read(&store, uri).await?;
                    critiques.push(CritiqueDigest::of(
                        *focus,
                        scope.as_deref(),
                        &critique,
                        uri.clone(),
                    ));
                }
                out.push(Scoped { scope, critiques });
            }
            Ok(out)
        })
        .await
    }

    /// The packet for planning that ended short of an accepted, unblocked plan set.
    pub(crate) async fn planning_packet(
        &mut self,
        brief: &Brief,
        planned: Planned,
    ) -> Result<Packet, BoxError> {
        let header = brief.header.clone();
        let repo = brief.start.subject.repo.clone();
        let number = brief.start.subject.number;
        self.packet(move |store| async move {
            match planned {
                Planned::NotReal { plan, critiques } => {
                    let set: PlanSet = read(&store, &plan).await?;
                    let plan = &set.units.first().ok_or("an empty plan set")?.plan;
                    let mut checks = Vec::new();
                    for uri in &critiques {
                        checks.push(read::<Critique, _>(&store, uri).await?);
                    }
                    let body = packet::not_real_comment(plan, &checks);
                    Ok(header.packet(
                        Verdict::Stopped,
                        "the reported bug couldn't be confirmed; a reply is drafted",
                        Vec::new(),
                        Details::default(),
                        vec![PublishAction::Comment { repo, number, body }],
                    ))
                }
                Planned::Accepted { set, .. } => {
                    let set: PlanSet = read(&store, &set.uri).await?;
                    let several = set.units.len() > 1;
                    let questions: Vec<_> = set
                        .units
                        .iter()
                        .flat_map(|unit| {
                            unit.plan
                                .open_questions
                                .iter()
                                .filter(|q| q.blocks_design)
                                .map(move |q| (unit, q))
                        })
                        .enumerate()
                        .map(|(index, (unit, q))| {
                            let mut item = packet::question(index + 1, q);
                            if several {
                                item.summary =
                                    line(&format!("{}: {}", unit.id, item.summary), LINE);
                            }
                            item
                        })
                        .collect();
                    let changes = if several {
                        packet::breakdown_changes(&set)
                    } else {
                        packet::plan_changes(&set.units[0].plan)
                    };
                    Ok(header.packet(
                        Verdict::Stopped,
                        &format!("the plan has {} design questions for you", questions.len()),
                        questions,
                        Details {
                            changes,
                            ..Details::default()
                        },
                        Vec::new(),
                    ))
                }
                Planned::Changed { changes, .. } => Ok(header.packet(
                    Verdict::NeedsDecision,
                    &match changes.len() {
                        1 => "the revised plan changes a running unit".to_owned(),
                        n => format!("the revised plan changes {n} running units"),
                    },
                    changes
                        .iter()
                        .enumerate()
                        .map(|(index, change)| packet::started_changed(index + 1, change))
                        .collect(),
                    Details::default(),
                    Vec::new(),
                )),
                Planned::Stuck {
                    objections,
                    attempts,
                } => Ok(header.packet(
                    Verdict::Stopped,
                    "the plan critics still object after every angle",
                    vec![packet::stuck(&objections, &attempts)],
                    Details::default(),
                    Vec::new(),
                )),
            }
        })
        .await
    }
}
