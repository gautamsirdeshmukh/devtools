//! The design questions an epic's plan raises, which go to the owner instead of around the
//! planning loop.
//!
//! As soon as a plan set raises blocking questions not asked before, they go to the owner in one
//! packet: each question once, with the planner's recommendation and the units it affects. Those
//! units stop re-planning while the packet is open; the rest of the plan set keeps planning and
//! starting. Approve accepts every recommendation; a send-back answers the items it chose, and
//! with notes, every other question too. The answers go to the planner as the owner's decisions,
//! and only the units they affect re-plan. A question left unanswered is asked again.
//!
//! A redriven run replays the rounds an earlier attempt finished as that attempt ran them, and
//! asks at the first plan set of a round no earlier attempt finished.
//!
//! Each question reaches the owner as a [`Face`]: one screen under hard limits. A face the
//! planner didn't write, or wrote over the limits, goes back to it once to shorten; whatever is
//! still over is cut cleanly, and the full question and recommendation stay its detail.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use aws_durable_execution_sdk::builders::callback::Callback;
use aws_durable_execution_sdk::{BoxError, CallbackErrorKind, OperationErrorKind};
use pipelines_protocol::face::{Face, FaceOption};
use pipelines_protocol::inputs::{Decision, FaceDraft, OwnerDecision, RoleInput, Workspace};
use pipelines_protocol::job::{Executor, Limits};
use pipelines_protocol::packet::{Details, NeedsYou, NeedsYouKind, Verdict};
use pipelines_protocol::roles::ShortFaces;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::Brief;
use crate::artifacts::{ArtifactStore, output, read};
use crate::owner::PacketStore;
use crate::packet::{LINE, line};
use crate::run::{Run, RunOutcome};
use crate::runlog::RunLog;
use crate::transport::Transport;

/// A blocking design question of one unit's plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UnitQuestion {
    /// The unit.
    pub unit: String,
    /// The question.
    pub question: String,
    /// The planner's recommended answer.
    pub recommendation: String,
    /// The question as the owner answers it, when the planner wrote one.
    #[serde(default)]
    pub face: Option<Face>,
}

/// One question as the owner is asked it: once, with every unit it affects.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    id: String,
    question: String,
    recommendation: String,
    units: Vec<String>,
    face: Option<Face>,
}

/// How long the planner may take to shorten faces.
const SHORTEN: Limits = Limits {
    timeout_secs: 3600,
    heartbeat_secs: 15 * 60,
};

/// The open packet of questions.
struct Open {
    seq: u32,
    /// In a mutex, so the planning state can be shared across awaits.
    callback: Mutex<Callback<OwnerDecision>>,
    items: Vec<Asked>,
}

/// What became of the questions after a round.
pub(crate) enum Answered {
    /// Planning goes on.
    Continue,
    /// The owner ended the epic's planning: discarded the questions, or let them expire.
    Ended(RunOutcome),
}

/// An epic's design questions: asked, open and answered.
#[derive(Default)]
pub(crate) struct Questions {
    /// Every question asked and not left unanswered, by its text.
    asked: BTreeSet<String>,
    /// The packet waiting for the owner.
    open: Option<Open>,
    /// Each answered question's text, with its answer.
    answers: BTreeMap<String, String>,
    /// The owner's decisions, one line each, for the planner.
    decisions: Vec<String>,
    /// Units whose answers the planner has yet to apply.
    replan: BTreeSet<String>,
}

impl Questions {
    /// The units waiting for the owner's answers, which don't re-plan meanwhile.
    pub(crate) fn frozen(&self) -> BTreeSet<String> {
        self.open
            .iter()
            .flat_map(|open| &open.items)
            .flat_map(|item| item.units.iter().cloned())
            .collect()
    }

    /// Whether `question` is still open: asked and waiting, or not asked yet.
    fn unanswered(&self, question: &str) -> bool {
        !self.answers.contains_key(question)
    }

    /// The units of `asks` with a question the owner hasn't answered.
    pub(crate) fn open_units(&self, asks: &[UnitQuestion]) -> BTreeSet<String> {
        asks.iter()
            .filter(|ask| self.unanswered(&ask.question))
            .map(|ask| ask.unit.clone())
            .collect()
    }

    /// Whether planning still waits on the questions: a packet is open, or answers are waiting
    /// for the planner.
    pub(crate) fn waiting(&self) -> bool {
        self.open.is_some() || !self.replan.is_empty()
    }

    /// The planner has written a plan set: the answers it was asked to apply are applied.
    pub(crate) fn planned(&mut self, applied: bool) {
        if applied {
            self.replan.clear();
        }
    }

    /// Whether the next plan set applies answers.
    pub(crate) fn replanning(&self) -> bool {
        !self.replan.is_empty()
    }

    /// What the planner is told about the questions, once there are any.
    pub(crate) fn planner_note(&self) -> Option<String> {
        let mut parts = Vec::new();
        let frozen = self.frozen();
        if !frozen.is_empty() {
            parts.push(format!(
                "Waiting for the owner's design decisions, so keep exactly as they are: {}.",
                frozen.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        if !self.decisions.is_empty() {
            parts.push(format!(
                "The owner's design decisions (these questions are settled; don't ask them \
                 again):\n{}",
                self.decisions.join("\n")
            ));
        }
        if !self.replan.is_empty() {
            parts.push(format!(
                "Re-plan only these units, applying those decisions: {}. Keep every other unit \
                 as it is.",
                self.replan.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// The questions of `asks` not asked yet, each once with every unit it affects, in plan
    /// order.
    fn new_questions(&self, asks: &[UnitQuestion]) -> Vec<Asked> {
        let mut out: Vec<Asked> = Vec::new();
        for ask in asks {
            if self.asked.contains(&ask.question) || !self.unanswered(&ask.question) {
                continue;
            }
            if let Some(item) = out.iter_mut().find(|item| item.question == ask.question) {
                if !item.units.contains(&ask.unit) {
                    item.units.push(ask.unit.clone());
                }
                if item.face.is_none() {
                    item.face.clone_from(&ask.face);
                }
                continue;
            }
            out.push(Asked {
                id: format!("question-{}", out.len() + 1),
                question: ask.question.clone(),
                recommendation: ask.recommendation.clone(),
                units: vec![ask.unit.clone()],
                face: ask.face.clone(),
            });
        }
        out
    }

    /// Applies the owner's `decision` on the packet that asked `items`.
    fn apply(&mut self, items: Vec<Asked>, decision: &OwnerDecision) -> Option<RunOutcome> {
        let notes = match &decision.decision {
            Decision::Discard => return Some(RunOutcome::Discarded),
            Decision::Approve => None,
            Decision::SendBack { notes } => Some(notes.trim()).filter(|n| !n.is_empty()),
        };
        if let Some(notes) = notes {
            self.decisions
                .push(format!("- The owner's notes on these questions: {notes}"));
        }
        for item in items {
            let chosen = decision
                .items
                .iter()
                .find(|choice| choice.id == item.id)
                .map(|choice| choice.choice.clone());
            let recommended = item.face.as_ref().and_then(Face::recommended);
            let answer = match (&decision.decision, chosen, notes) {
                (Decision::Approve, _, _) => item.recommendation.clone(),
                // The recommended option stands for the full recommendation.
                (_, Some(choice), _) if recommended == Some(choice.as_str()) => {
                    item.recommendation.clone()
                }
                (_, Some(choice), _) => choice,
                (_, None, Some(_)) => "as the owner's notes say".to_owned(),
                // Unanswered: asked again in the next packet.
                (_, None, None) => {
                    self.asked.remove(&item.question);
                    continue;
                }
            };
            self.decisions.push(line(
                &format!("- {} ({}): {answer}", item.question, item.units.join(", ")),
                2 * LINE,
            ));
            self.answers.insert(item.question, answer);
            self.replan.extend(item.units);
        }
        None
    }
}

/// The face of an item the planner wrote none for, and whose shortening failed: the question and
/// its recommendation, cut to the limits.
fn fallback(item: &Asked) -> Face {
    Face {
        topic: "Design question".into(),
        question: item.question.clone(),
        options: vec![FaceOption {
            label: item.recommendation.clone(),
            recommended: true,
        }],
        why: String::new(),
    }
}

/// The faces of `items` that need shortening: missing, or over the limits.
fn drafts(items: &[Asked]) -> Vec<FaceDraft> {
    items
        .iter()
        .filter_map(|item| {
            let violations = item.face.as_ref().map(Face::violations);
            if violations.as_ref().is_some_and(Vec::is_empty) {
                return None;
            }
            Some(FaceDraft {
                id: item.id.clone(),
                question: item.question.clone(),
                recommendation: item.recommendation.clone(),
                face: item.face.clone(),
                violations: violations.unwrap_or_default(),
            })
        })
        .collect()
}

/// The owner's packet of `items`: every question on one screen, its options as its choices, and
/// Approve accepting every recommendation.
fn needs_you(items: &[Asked]) -> Vec<NeedsYou> {
    items
        .iter()
        .map(|item| {
            let face = item.face.clone().unwrap_or_else(|| fallback(item)).fitted();
            NeedsYou {
                id: item.id.clone(),
                kind: NeedsYouKind::OpenQuestion,
                summary: line(&item.question, LINE),
                detail: format!(
                    "Question: {}\nRecommendation: {}\nParts: {}",
                    item.question,
                    item.recommendation,
                    item.units.join(", "),
                )
                .chars()
                .take(1500)
                .collect(),
                choices: face.options.iter().map(|o| o.label.clone()).collect(),
                face: Some(face),
                parts: item.units.clone(),
            }
        })
        .collect()
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore> Run<T, L, A, P> {
    /// Asks the owner the new blocking questions of round `p`'s plan set, in one packet, unless
    /// one is already open or the round only replays an earlier attempt's.
    ///
    /// `ops` are the jobs the round's critique would run: when an earlier attempt completed
    /// them all, the round replays it.
    pub(crate) async fn ask(
        &mut self,
        brief: &Brief,
        workspace: &Workspace,
        p: u32,
        asks: &[UnitQuestion],
        ops: Vec<String>,
        questions: &mut Questions,
    ) -> Result<(), BoxError> {
        if questions.open.is_some() {
            return Ok(());
        }
        let mut items = questions.new_questions(asks);
        if items.is_empty() || self.replays(format!("plan-{p}/replays"), ops).await? {
            return Ok(());
        }
        let drafts = drafts(&items);
        if !drafts.is_empty() {
            let short = self.shorten(workspace, p, drafts).await?;
            for item in &mut items {
                if let Some(face) = short.iter().find(|f| f.id == item.id) {
                    item.face = Some(face.face.clone());
                }
            }
        }
        let units: BTreeSet<&str> = items
            .iter()
            .flat_map(|i| i.units.iter().map(String::as_str))
            .collect();
        let what = format!("{} design questions on {} parts", items.len(), units.len());
        let header = brief.header.clone();
        let asked = needs_you(&items);
        let packet = self
            .packet(move |_| async move {
                Ok(header.packet(
                    Verdict::NeedsDecision,
                    &what,
                    asked,
                    Details::default(),
                    Vec::new(),
                ))
            })
            .await?;
        self.event(
            "questions",
            Some(&format!("plan-{p}")),
            json!({ "questions": items.len(), "units": units }),
        )
        .await?;
        let (seq, callback) = self.offer(&packet).await?;
        for item in &items {
            questions.asked.insert(item.question.clone());
        }
        questions.open = Some(Open {
            seq,
            callback: Mutex::new(callback),
            items,
        });
        Ok(())
    }

    /// Sends `drafts` back to the planner once, in its own session, to shorten. Returns the faces
    /// it wrote; none when it failed, so the caller cuts the faces as they are.
    async fn shorten(
        &mut self,
        workspace: &Workspace,
        p: u32,
        drafts: Vec<FaceDraft>,
    ) -> Result<Vec<pipelines_protocol::roles::ShortFace>, BoxError> {
        let input = RoleInput::Shorten {
            workspace: workspace.clone(),
            faces: drafts,
        };
        let mut job = self.job(&format!("faces-{p}"), "planner", Executor::Desktop, &input)?;
        job.limits = SHORTEN;
        let Some(result) = self.run_side_job(job.clone()).await? else {
            return Ok(Vec::new());
        };
        let Ok(uri) = output(&job, &result) else {
            return Ok(Vec::new());
        };
        let faces: Option<ShortFaces> = self
            .read(format!("faces-{p}/read"), move |store| async move {
                Ok(read::<ShortFaces, _>(&store, &uri).await.ok())
            })
            .await?;
        Ok(faces.map(|f| f.faces).unwrap_or_default())
    }

    /// After round `p`: applies the owner's answers once they are in. When planning has nothing
    /// else to do (`idle`), waits for them.
    pub(crate) async fn answers(
        &mut self,
        p: u32,
        idle: bool,
        questions: &mut Questions,
    ) -> Result<Answered, BoxError> {
        let Some(open) = &questions.open else {
            return Ok(Answered::Continue);
        };
        let seq = open.seq;
        if !idle {
            let (packets, id) = (self.services.packets.clone(), self.id.clone());
            let decided = self
                .ctx
                .step(move |_| async move { packets.decided(id, seq).await })
                .name(format!("owner/{seq}/decided-{p}"))
                .await?;
            if !decided {
                return Ok(Answered::Continue);
            }
        }
        let Some(open) = questions.open.take() else {
            return Ok(Answered::Continue);
        };
        let Open {
            seq,
            callback,
            items,
        } = open;
        let callback = callback
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        let decision = match callback.result().await {
            Ok(decision) => decision,
            Err(error)
                if matches!(error.kind(), OperationErrorKind::Callback(callback)
                    if matches!(callback.kind(), CallbackErrorKind::TimedOut { .. })) =>
            {
                self.event(
                    "ended",
                    Some(&format!("owner-{seq}")),
                    json!({ "end": "expired" }),
                )
                .await?;
                return Ok(Answered::Ended(RunOutcome::Expired));
            }
            Err(error) => return Err(error.into()),
        };
        self.event(
            "decided",
            Some(&format!("owner-{seq}")),
            json!({
                "decision": decision.decision,
                "items": decision.items,
                "decided_by": decision.decided_by,
            }),
        )
        .await?;
        if let Some(outcome) = questions.apply(items, &decision) {
            self.event("ended", None, json!({ "end": "discarded" }))
                .await?;
            return Ok(Answered::Ended(outcome));
        }
        Ok(Answered::Continue)
    }
}
