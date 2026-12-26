//! Messages the pipelines exchange that `pipelines-protocol` doesn't define yet.
//!
//! Each type here is a proposed protocol addition. They serialize the way the protocol's own
//! types do, so moving them into the protocol crate changes no wire format.

use pipelines_protocol::inputs::{
    ArtifactUri, Pipeline, PortInput, RoleInput, StartRun, SubjectRef, Workspace,
};
use pipelines_protocol::packet::PublishAction;
use serde::{Deserialize, Serialize};

/// The event that starts a run: a [`StartRun`], plus the target language of a port.
///
/// Jarvis and the ingress turn "port #456 to Rust" into `port_target: "rust"`, so the
/// orchestrator never reads the target out of free text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRequest {
    /// The run to start.
    #[serde(flatten)]
    pub start: StartRun,
    /// For a port: the language to port to. Required by [`Pipeline::Port`].
    #[serde(default)]
    pub port_target: Option<String>,
}

/// The input of the `intake` job, which runs in the sandbox before any agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename = "intake")]
pub struct IntakeInput {
    /// The pipeline the run belongs to.
    pub pipeline: Pipeline,
    /// The issue or PR.
    pub subject: SubjectRef,
    /// For a port: the language to port to.
    pub port_target: Option<String>,
}

/// What intake measured about the subject: the `intake.json` output of the `intake` job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intake {
    /// The code every later job works on. Its branch is this run's branch on the fork, and its
    /// head is where the first job starts: the base for an issue, the PR head for a PR.
    pub workspace: Workspace,
    /// The subject's title.
    pub title: String,
    /// The subject's URL.
    pub url: String,
    /// Where Approve pushes the finished work: the owner's fork for a new PR, the PR's head
    /// branch for the owner's PR.
    pub push: PushTarget,
    /// The upstream branch a new PR targets.
    pub base_branch: String,
    /// For the owner's PR: the unresolved human review threads.
    #[serde(default)]
    pub threads: Vec<ReviewThread>,
    /// For the owner's PR: the failing CI checks on its head.
    #[serde(default)]
    pub failing_checks: Vec<FailingCheck>,
    /// For a port: the source of the feature, resolved from the merged PR.
    #[serde(default)]
    pub port: Option<PortInput>,
}

/// A branch Approve pushes to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushTarget {
    /// `owner/repo`.
    pub repo: String,
    /// The branch.
    pub branch: String,
}

/// An unresolved review thread on the owner's PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewThread {
    /// The thread's first review comment, which a reply answers.
    pub comment_id: u64,
    /// The comment, as one line.
    pub summary: String,
}

/// A failing CI check on the owner's PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailingCheck {
    /// The check's name.
    pub name: String,
    /// What failed, as one line.
    pub summary: String,
}

/// A plan critic's dialogue input: its own [`RoleInput::PlanCritic`] input plus the other
/// critic's independent critique, which it questions before giving its final verdict.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Dialogue {
    /// The critic's input.
    #[serde(flatten)]
    pub input: RoleInput,
    /// The other critic's independent critique.
    pub peer: ArtifactUri,
}

/// What the publish function receives: the actions the owner approved, and the callback it
/// completes with [`Published`].
///
/// The submitter can run more than once for one callback, so the publish function treats
/// `callback_id` as an idempotency key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishRequest {
    /// The run.
    pub run_id: String,
    /// The pipeline step, such as `publish-1`.
    pub step: String,
    /// Exactly the packet's `on_approve`, in order.
    pub actions: Vec<PublishAction>,
    /// The durable callback to complete.
    pub callback_id: String,
}

/// What the publish function reports.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    /// The pull request the actions opened or pushed to, if any.
    #[serde(default)]
    pub pull_request: Option<u64>,
}

/// The names of the artifacts that hold each job's structured output, after the schema each
/// output follows.
pub mod artifact {
    /// [`Intake`](super::Intake).
    pub const INTAKE: &str = "intake.json";
    /// [`Plan`](pipelines_protocol::roles::Plan).
    pub const PLAN: &str = "plan.json";
    /// [`Critique`](pipelines_protocol::roles::Critique).
    pub const CRITIQUE: &str = "critique.json";
    /// [`LensReport`](pipelines_protocol::roles::LensReport).
    pub const FINDINGS: &str = "findings.json";
    /// [`Verification`](pipelines_protocol::roles::Verification).
    pub const VERDICTS: &str = "verdicts.json";
    /// [`FixReport`](pipelines_protocol::roles::FixReport).
    pub const FIX: &str = "fix.json";
    /// [`Ruling`](pipelines_protocol::roles::Ruling).
    pub const RULING: &str = "ruling.json";
    /// [`PortValidation`](pipelines_protocol::roles::PortValidation).
    pub const PORT_VALIDATION: &str = "port-validation.json";
    /// [`ReviewDraft`](pipelines_protocol::roles::ReviewDraft).
    pub const REVIEW_DRAFT: &str = "review-draft.json";
    /// [`GatesReport`](pipelines_protocol::gates::GatesReport).
    pub const GATES: &str = "gates.json";
}
