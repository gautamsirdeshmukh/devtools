//! What each role receives in [`Job::input`](crate::job::Job::input), and the control messages
//! that start runs and carry the owner's decisions.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::gates::Gate;
use crate::roles::Lens;

/// The code a job works on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Workspace {
    /// The upstream repository, `owner/repo`.
    pub repo: String,
    /// The fork the agents push to, `owner/repo`.
    pub fork: String,
    /// The branch on the fork that holds this run's work.
    pub branch: String,
    /// The commit the change is measured against.
    pub base: String,
    /// The commit the job starts from.
    pub head: String,
}

/// A stored artifact the job reads, by URI.
pub type ArtifactUri = String;

/// The input of each role, tagged by role.
///
/// Every role that produces structured output writes it as [`RoleInput::output`] names it, and
/// validates against the schema [`RoleInput::schema`] names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "role", rename_all = "kebab-case")]
pub enum RoleInput {
    /// Measure the subject before any agent runs. Output: [`Intake`](crate::roles::Intake).
    Intake {
        /// The pipeline the run belongs to.
        pipeline: Pipeline,
        /// The issue or PR.
        subject: SubjectRef,
        /// For a port: the language to port to.
        port_target: Option<String>,
        /// For a unit of an epic: the published branches of the units it depends on, merged in
        /// order onto the base before the unit starts. Empty otherwise.
        #[serde(default)]
        start_from: Vec<BranchRef>,
    },
    /// Write or revise a plan. Output: [`PlanSet`](crate::roles::PlanSet), the work split into
    /// one or more units, each a full [`Plan`](crate::roles::Plan).
    Planner {
        /// The code.
        workspace: Workspace,
        /// The issue, or the source feature for a port.
        subject: SubjectRef,
        /// The owner's notes.
        notes: Option<String>,
        /// For a revision: the previous plan and the critiques it must answer.
        revision: Option<Revision>,
        /// For a port: the target language.
        port_target: Option<String>,
    },
    /// Critique a plan. Output: [`Critique`](crate::roles::Critique).
    PlanCritic {
        /// The code.
        workspace: Workspace,
        /// The issue.
        subject: SubjectRef,
        /// The plan to critique.
        plan: ArtifactUri,
        /// Which critique.
        focus: CriticFocus,
        /// When the planner couldn't reproduce or judged the bug contrived: check it independently.
        check_bug: bool,
        /// For the dialogue after both critics formed their verdicts: the other critic's
        /// independent critique, which this critic questions before its final verdict.
        #[serde(default)]
        peer: Option<ArtifactUri>,
        /// The unit of the plan set to judge, or `None` to judge the breakdown as a whole. A
        /// one-unit plan set has a single critique per critic, which judges both.
        #[serde(default)]
        unit: Option<String>,
    },
    /// Write the plan's tests only, committed before any implementation. Output:
    /// [`ImplementationReport`](crate::roles::ImplementationReport), beside the commit.
    TestWriter {
        /// The code.
        workspace: Workspace,
        /// The accepted plan.
        plan: ArtifactUri,
    },
    /// Implement the accepted plan on top of its tests. Output:
    /// [`ImplementationReport`](crate::roles::ImplementationReport), beside the commit.
    Implementer {
        /// The code, with the tests commit as head.
        workspace: Workspace,
        /// The accepted plan.
        plan: ArtifactUri,
        /// For a port: the source files and the port guidance.
        port: Option<PortInput>,
    },
    /// Answer review findings, gate failures and surviving mutants. Output:
    /// [`FixReport`](crate::roles::FixReport).
    Fixer {
        /// The code.
        workspace: Workspace,
        /// The accepted plan, when the run has one.
        plan: Option<ArtifactUri>,
        /// The items to answer.
        items: Vec<FixItem>,
        /// The angle this round takes, when the run is stalled.
        angle: Option<Angle>,
    },
    /// Review the change through one lens. Output: [`LensReport`](crate::roles::LensReport).
    Lens {
        /// The lens.
        lens: Lens,
        /// The code: `base` and `head` are the comparison.
        workspace: Workspace,
        /// The PR or issue the change claims to address.
        subject: SubjectRef,
        /// The accepted plan, when the run has one.
        plan: Option<ArtifactUri>,
        /// Findings from earlier rounds and their status, so the lens re-checks fixes rather than
        /// re-raising them.
        previous: Vec<ArtifactUri>,
    },
    /// Verify and tier every lens's findings. Output:
    /// [`Verification`](crate::roles::Verification).
    Verifier {
        /// The code.
        workspace: Workspace,
        /// The PR or issue the change claims to address, for checking scope findings.
        subject: SubjectRef,
        /// The accepted plan, when the run has one: the contract scope findings are held to.
        plan: Option<ArtifactUri>,
        /// Every lens report of this round.
        reports: Vec<ArtifactUri>,
    },
    /// Rule on a dispute the fixer raised against this role's item. Output:
    /// [`Ruling`](crate::roles::Ruling).
    Arbiter {
        /// The code.
        workspace: Workspace,
        /// The disputed item, as the arbiter raised it.
        item: FixItem,
        /// The fixer's dispute.
        dispute: ArtifactUri,
    },
    /// Validate a port. Output: [`PortValidation`](crate::roles::PortValidation).
    PortValidator {
        /// The code.
        workspace: Workspace,
        /// The source files and port guidance.
        port: PortInput,
        /// The implementer's report: its deviations and language gaps, which the validator
        /// judges.
        #[serde(default)]
        implementation: Option<ArtifactUri>,
    },
    /// Draft a review of someone else's PR from the verified findings. Output:
    /// [`ReviewDraft`](crate::roles::ReviewDraft).
    ReviewDrafter {
        /// The code.
        workspace: Workspace,
        /// The PR.
        subject: SubjectRef,
        /// The verification of the final round.
        verification: ArtifactUri,
        /// Every lens report the verification covers.
        reports: Vec<ArtifactUri>,
        /// The owner's notes from a send-back.
        notes: Option<String>,
    },
    /// Run the deterministic gates. Output: [`GatesReport`](crate::gates::GatesReport).
    Gates {
        /// The code.
        workspace: Workspace,
        /// The accepted plan, which the change-map, dependency, API, property and proof gates read.
        plan: Option<ArtifactUri>,
        /// The last commit before implementation, which holds only the plan's tests:
        /// `TestsFailFirst` runs them there and expects them to fail. In the tests stage it is the
        /// head. `None` when the run wrote no tests.
        #[serde(default)]
        tests_commit: Option<String>,
        /// The gates to run.
        gates: Vec<Gate>,
    },
    /// Shorten faces that broke the [`face`](crate::face) limits, once, as the agent that wrote
    /// them. Runs on the writing role's definition and session (the job's `role`), with the
    /// `shorten` skill. Output: [`ShortFaces`](crate::roles::ShortFaces).
    Shorten {
        /// The code the faces are about.
        workspace: Workspace,
        /// The faces to shorten.
        faces: Vec<FaceDraft>,
    },
    /// Publish an approved packet's actions, as the owner. Output: none beyond the result.
    Publish {
        /// The approved packet.
        packet: PacketRef,
    },
}

impl RoleInput {
    /// The artifact name of this role's structured output, such as `plan.json`, or `None` for
    /// [`RoleInput::Publish`], whose only output is its result.
    #[must_use]
    pub fn output(&self) -> Option<&'static str> {
        Some(match self {
            Self::Intake { .. } => "intake.json",
            Self::Planner { .. } => "plan.json",
            Self::PlanCritic { .. } => "critique.json",
            Self::TestWriter { .. } | Self::Implementer { .. } => "implementation.json",
            Self::Fixer { .. } => "fix.json",
            Self::Lens { .. } => "findings.json",
            Self::Verifier { .. } => "verdicts.json",
            Self::Arbiter { .. } => "ruling.json",
            Self::PortValidator { .. } => "port-validation.json",
            Self::ReviewDrafter { .. } => "review-draft.json",
            Self::Gates { .. } => "gates.json",
            Self::Shorten { .. } => "faces.json",
            Self::Publish { .. } => return None,
        })
    }

    /// The schema the output must match, as [`crate::schemas`] names it: `plan.json` follows
    /// `plan.schema.json`.
    #[must_use]
    pub fn schema(&self) -> Option<String> {
        self.output()
            .and_then(|file| file.strip_suffix(".json"))
            .map(|stem| format!("{stem}.schema.json"))
    }

    /// The workspace the job works in, or `None` for the jobs that run before or after one
    /// exists: intake and publish.
    #[must_use]
    pub fn workspace(&self) -> Option<&Workspace> {
        match self {
            Self::Planner { workspace, .. }
            | Self::PlanCritic { workspace, .. }
            | Self::TestWriter { workspace, .. }
            | Self::Implementer { workspace, .. }
            | Self::Fixer { workspace, .. }
            | Self::Lens { workspace, .. }
            | Self::Verifier { workspace, .. }
            | Self::Arbiter { workspace, .. }
            | Self::PortValidator { workspace, .. }
            | Self::ReviewDrafter { workspace, .. }
            | Self::Gates { workspace, .. }
            | Self::Shorten { workspace, .. } => Some(workspace),
            Self::Intake { .. } | Self::Publish { .. } => None,
        }
    }

    /// The angle a stalled loop asks this job to take.
    #[must_use]
    pub fn angle(&self) -> Option<&Angle> {
        match self {
            Self::Fixer { angle, .. } => angle.as_ref(),
            Self::Planner { revision, .. } => revision.as_ref().and_then(|r| r.angle.as_ref()),
            _ => None,
        }
    }
}

/// A face to shorten, with the full text it stands for and what broke the limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FaceDraft {
    /// Names the face in the output.
    pub id: String,
    /// The full question.
    pub question: String,
    /// The full recommended answer.
    pub recommendation: String,
    /// The face as written, if one was.
    pub face: Option<crate::face::Face>,
    /// What broke the limits; empty when no face was written.
    pub violations: Vec<crate::face::Violation>,
}

/// Which plan critique a critic gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CriticFocus {
    /// Does the plan solve the contract, and is it the right design.
    Correctness,
    /// Can the plan be built as written.
    Buildability,
}

/// How a stalled loop changes approach.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Angle {
    /// Run this round on the other model family than the stalled rounds. The executor switches
    /// to the role's alternate definition.
    OtherModelFamily {
        /// What the stalled rounds left open.
        stuck: String,
    },
    /// Start a fresh session instead of resuming the stalled one.
    FreshSession {
        /// One line per stalled round.
        attempts: String,
        /// What the stalled rounds left open.
        stuck: String,
    },
    /// Start over from a new plan that addresses the stuck point.
    Replan {
        /// What the stalled rounds left open.
        stuck: String,
    },
}

/// A packet of a run, by its position.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PacketRef {
    /// The run.
    pub run_id: String,
    /// The packet's position among the run's packets.
    pub seq: u32,
}

/// The item a run is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SubjectRef {
    /// `owner/repo`.
    pub repo: String,
    /// The issue or PR number.
    pub number: u64,
    /// Whether it is a pull request.
    pub pull_request: bool,
}

/// A plan revision request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Revision {
    /// The previous plan.
    pub plan: ArtifactUri,
    /// The critiques it must answer.
    pub critiques: Vec<ArtifactUri>,
    /// The angle this revision takes, when the planning loop is stalled.
    pub angle: Option<Angle>,
    /// When one unit of an epic is re-planned: that unit. The planner revises only it and
    /// returns a plan set with that one unit.
    #[serde(default)]
    pub unit: Option<String>,
}

/// One item for the fixer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FixItem {
    /// The finding, gate failure or mutant id.
    pub id: String,
    /// Where it came from: a lens, `gates`, `review-thread`, `ci`, or `owner`.
    pub source: String,
    /// What must be addressed.
    pub description: String,
    /// The artifact with full detail.
    pub detail: Option<ArtifactUri>,
}

/// What a port works from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PortInput {
    /// The source language.
    pub source_language: String,
    /// The target language.
    pub target_language: String,
    /// Source implementation and test paths.
    pub source_paths: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// Control messages

/// Starts a pipeline run. Sent by the ingress; the durable execution name is derived from
/// `dedup_key`, so the same trigger never starts two runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StartRun {
    /// The run id.
    pub run_id: String,
    /// The pipeline.
    pub pipeline: Pipeline,
    /// The issue or PR.
    pub subject: SubjectRef,
    /// The owner's notes.
    pub notes: Option<String>,
    /// What started the run: `github:review_requested`, `slack:head`, `desktop`, …
    pub trigger: String,
    /// Identifies the trigger event.
    pub dedup_key: String,
    /// For a port: the language to port to. Required by [`Pipeline::Port`].
    #[serde(default)]
    pub port_target: Option<String>,
    /// For a unit of an epic: the epic run that started it and the unit's accepted plan. The
    /// run skips planning and implements the unit.
    #[serde(default)]
    pub parent: Option<ParentRef>,
    /// Where the run was asked for: the conversation its notifications go back to. `None` is
    /// the owner's Slack DM.
    #[serde(default)]
    pub origin: Option<Origin>,
}

/// Where a run was asked for, recorded so its notifications return to that conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Origin {
    /// A Slack conversation with the agent.
    Slack {
        /// The Slack team.
        team: String,
        /// The channel, a DM for the owner.
        channel: String,
        /// The thread the request was made in.
        thread_ts: Option<String>,
        /// The agent session of that thread.
        session_id: String,
    },
    /// A GitHub issue or pull request. Notifications go to the owner's Slack DM; nothing is
    /// written to GitHub.
    Github {
        /// `owner/repo`.
        repo: String,
        /// The issue or pull request.
        number: u64,
        /// The comment that asked, when a mention asked.
        comment_id: Option<u64>,
    },
    /// A portal chat session.
    Portal {
        /// The agent session.
        session_id: String,
    },
    /// Strands Desktop or a direct API call.
    Desktop,
    /// A scheduled job.
    Schedule {
        /// The job.
        job_id: String,
    },
}

/// A run milestone that wakes the agent in the run's origin conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Notice {
    /// Both critics accepted the plan, with its units.
    PlanReady,
    /// The run needs the owner: a needs-you item, a blocking question, or every angle tried.
    NeedsYou,
    /// Everything is published, or every unit of an epic has ended.
    Finished,
}

/// A unit run's link to its epic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ParentRef {
    /// The epic's run.
    pub run_id: String,
    /// The unit.
    pub unit: String,
    /// The unit's pull-request title.
    pub title: String,
    /// The unit's accepted plan (`plan-<unit>.json`).
    pub plan: crate::job::Artifact,
    /// The epic's accepted plan set, which a re-plan of the unit revises.
    pub plan_set: crate::job::Artifact,
    /// The published branches of the units this one depends on.
    #[serde(default)]
    pub start_from: Vec<BranchRef>,
}

/// A branch on a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BranchRef {
    /// `owner/repo`.
    pub repo: String,
    /// The branch.
    pub branch: String,
}

/// The pipelines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Pipeline {
    /// Issue to merge-ready PR.
    Implement,
    /// Feature to another language, as a merge-ready PR.
    Port,
    /// The owner's PR to merge-ready.
    ReviewOwn,
    /// A drafted review of someone else's PR.
    ReviewOthers,
}

/// The owner's decision on a packet, delivered through the packet's callback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OwnerDecision {
    /// The overall decision.
    pub decision: Decision,
    /// Choices for individual needs-you items: item id to the chosen option.
    #[serde(default)]
    pub items: Vec<ItemChoice>,
    /// Who decided (the Slack or portal identity), for the record.
    pub decided_by: String,
}

/// The owner's overall decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    /// Publish exactly what the packet's `on_approve` lists.
    Approve,
    /// Go back into the pipeline with these notes.
    SendBack {
        /// The notes.
        notes: String,
    },
    /// Stop the run without publishing.
    Discard,
}

/// The owner's choice on one needs-you item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ItemChoice {
    /// The needs-you item.
    pub id: String,
    /// The chosen option, one of the item's `choices`.
    pub choice: String,
}
