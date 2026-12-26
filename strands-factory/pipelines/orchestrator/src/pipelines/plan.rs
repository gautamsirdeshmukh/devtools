//! Planning: the planner writes a plan, two critics judge it independently and then in
//! dialogue, and the plan is revised until both accept.
//!
//! Only a blocking objection with evidence forces a revision. When the planner couldn't
//! reproduce a reported bug or judged it contrived, both critics check the bug independently
//! instead; when neither finds it real, nothing is implemented.

use aws_durable_execution_sdk::BoxError;
use pipelines_protocol::inputs::{CriticFocus, Revision, RoleInput, Workspace};
use pipelines_protocol::job::Executor;
use pipelines_protocol::packet::{Details, Packet, PublishAction, Verdict};
use pipelines_protocol::roles::{Critique, CritiqueVerdict, Plan};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::Brief;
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

/// How planning ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Planned {
    /// Both critics accepted the plan.
    Accepted {
        /// The plan.
        plan: String,
        /// Whether the plan has a question that changes the design, which blocks
        /// implementation until the owner answers it.
        blocked: bool,
    },
    /// Neither critic could confirm the bug the planner couldn't reproduce or judged contrived.
    NotReal {
        /// The plan.
        plan: String,
        /// Both critics' bug checks.
        critiques: Vec<String>,
    },
    /// The critics kept objecting after every angle.
    Stuck {
        /// The objections still standing.
        objections: Vec<String>,
        /// The rounds so far.
        attempts: String,
    },
}

/// What the loop keeps of a plan.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct PlanDigest {
    /// The planner couldn't reproduce the bug, or judged it not legitimate.
    bug_unconfirmed: bool,
    /// A question changes the design.
    blocked: bool,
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
}

impl CritiqueDigest {
    fn of(focus: CriticFocus, critique: &Critique, uri: String) -> Self {
        let focus = kebab(&focus);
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
                        &objection.section,
                        &normalize(&objection.claim),
                    ])
                })
                .collect(),
            claims: forcing
                .iter()
                .map(|objection| line(&objection.claim, LINE))
                .collect(),
            bug_real: critique
                .bug_check
                .as_ref()
                .is_some_and(|check| check.legitimate),
        }
    }
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore> Run<T, L, A, P> {
    /// Plans until both critics accept, the bug turns out not to be real, or the loop is stuck.
    ///
    /// `revision` starts from an earlier plan, as a re-plan does; `check_bug` lets critics
    /// check a bug the planner couldn't confirm.
    pub(crate) async fn plan(
        &mut self,
        brief: &Brief,
        workspace: &Workspace,
        notes: Option<String>,
        mut revision: Option<Revision>,
        check_bug: bool,
    ) -> Result<Planned, BoxError> {
        let mut tracker = Tracker::default();
        loop {
            self.plans += 1;
            let p = self.plans;
            let step = format!("plan-{p}");
            let input = RoleInput::Planner {
                workspace: workspace.clone(),
                subject: brief.start.subject.clone(),
                notes: notes.clone(),
                revision: revision.take(),
                port_target: brief.start.port_target.clone(),
            };
            let job = self.job(&step, "planner", Executor::Desktop, &input)?;
            let result = self.run_job(job.clone()).await?;
            let plan = output(&job, &result)?;
            let uri = plan.clone();
            let digest: PlanDigest = self
                .read(format!("{step}/digest"), move |store| async move {
                    let plan: Plan = read(&store, &uri).await?;
                    Ok(PlanDigest {
                        bug_unconfirmed: plan
                            .bug
                            .as_ref()
                            .is_some_and(|bug| bug.repro.is_none() || !bug.legitimate),
                        blocked: plan.open_questions.iter().any(|q| q.blocks_design),
                    })
                })
                .await?;
            let bug_check = check_bug && digest.bug_unconfirmed;
            let critiques = self.critique(brief, workspace, p, &plan, bug_check).await?;
            let (forcing, claims): (Vec<String>, Vec<String>) = if bug_check {
                if !critiques.iter().any(|critique| critique.bug_real) {
                    return Ok(Planned::NotReal {
                        plan,
                        critiques: critiques.into_iter().map(|c| c.uri).collect(),
                    });
                }
                CRITICS
                    .iter()
                    .zip(&critiques)
                    .filter(|(_, critique)| critique.bug_real)
                    .map(|((_, focus), _)| {
                        let focus = kebab(focus);
                        (
                            fingerprint(&["bug", &focus]),
                            format!("the {focus} critic reproduced the bug"),
                        )
                    })
                    .unzip()
            } else {
                critiques
                    .iter()
                    .flat_map(|c| c.forcing.iter().cloned().zip(c.claims.iter().cloned()))
                    .unzip()
            };
            if forcing.is_empty() {
                return Ok(Planned::Accepted {
                    plan,
                    blocked: digest.blocked,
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
                plan,
                critiques: critiques.into_iter().map(|c| c.uri).collect(),
                angle,
            });
        }
    }

    /// Both critics judge `plan` independently; when either asks for a revision, each then
    /// questions the other's critique and gives a final one. A bug check has no dialogue.
    async fn critique(
        &mut self,
        brief: &Brief,
        workspace: &Workspace,
        p: u32,
        plan: &str,
        check_bug: bool,
    ) -> Result<Vec<CritiqueDigest>, BoxError> {
        let inputs: Vec<RoleInput> = CRITICS
            .iter()
            .map(|(_, focus)| RoleInput::PlanCritic {
                workspace: workspace.clone(),
                subject: brief.start.subject.clone(),
                plan: plan.to_owned(),
                focus: *focus,
                check_bug,
                peer: None,
            })
            .collect();
        let step = format!("{}-{p}", if check_bug { "bug-check" } else { "critique" });
        let jobs = CRITICS
            .iter()
            .zip(&inputs)
            .map(|((role, _), input)| self.job(&step, role, Executor::Desktop, input))
            .collect::<Result<_, _>>()?;
        let independent = self.critiques(&step, jobs).await?;
        if check_bug || independent.iter().all(|c| c.forcing.is_empty()) {
            return Ok(independent);
        }
        let step = format!("dialogue-{p}");
        let jobs = CRITICS
            .iter()
            .zip(inputs)
            .zip(independent.iter().rev())
            .map(|(((role, _), mut input), other)| {
                if let RoleInput::PlanCritic { peer, .. } = &mut input {
                    *peer = Some(other.uri.clone());
                }
                self.job(&step, role, Executor::Desktop, &input)
            })
            .collect::<Result<_, _>>()?;
        self.critiques(&step, jobs).await
    }

    async fn critiques(
        &mut self,
        step: &str,
        jobs: Vec<pipelines_protocol::job::Job>,
    ) -> Result<Vec<CritiqueDigest>, BoxError> {
        let results = self.run_jobs(step, jobs.clone()).await?;
        let uris = jobs
            .iter()
            .zip(&results)
            .map(|(job, result)| output(job, result))
            .collect::<Result<Vec<_>, _>>()?;
        self.read(format!("{step}/digest"), move |store| async move {
            let mut digests = Vec::new();
            for ((_, focus), uri) in CRITICS.iter().zip(uris) {
                let critique: Critique = read(&store, &uri).await?;
                digests.push(CritiqueDigest::of(*focus, &critique, uri));
            }
            Ok(digests)
        })
        .await
    }

    /// The packet for planning that ended short of an accepted, unblocked plan.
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
                    let plan: Plan = read(&store, &plan).await?;
                    let mut checks = Vec::new();
                    for uri in &critiques {
                        checks.push(read::<Critique, _>(&store, uri).await?);
                    }
                    let body = packet::not_real_comment(&plan, &checks);
                    Ok(header.packet(
                        Verdict::Stopped,
                        "the reported bug couldn't be confirmed; a reply is drafted",
                        Vec::new(),
                        Details::default(),
                        vec![PublishAction::Comment { repo, number, body }],
                    ))
                }
                Planned::Accepted { plan, .. } => {
                    let plan: Plan = read(&store, &plan).await?;
                    let questions: Vec<_> = plan
                        .open_questions
                        .iter()
                        .filter(|q| q.blocks_design)
                        .enumerate()
                        .map(|(index, q)| packet::question(index + 1, q))
                        .collect();
                    Ok(header.packet(
                        Verdict::Stopped,
                        &format!("the plan has {} design questions for you", questions.len()),
                        questions,
                        Details {
                            changes: packet::plan_changes(&plan),
                            ..Details::default()
                        },
                        Vec::new(),
                    ))
                }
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
