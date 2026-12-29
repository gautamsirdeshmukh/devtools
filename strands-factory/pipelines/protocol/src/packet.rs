//! What the owner reviews.
//!
//! The face is the verdict and its headline, plus the items that need the owner. Everything else
//! is detail, shown in the Slack modal, the portal and Desktop.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::face::Face;
use crate::roles::{IssueDraft, ReviewDraft, Tier};

/// A review packet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Packet {
    /// The run.
    pub run_id: String,
    /// The pipeline: implement, port, review-own, review-others.
    pub pipeline: String,
    /// The pull request or issue the run is about.
    pub subject: Subject,
    /// The verdict.
    pub verdict: Verdict,
    /// One line of at most [`HEADLINE`](crate::face::HEADLINE) characters, such as "Ready to
    /// merge: retries timeouts in the Bedrock model (#123)".
    pub headline: String,
    /// What needs the owner's judgment. Empty when nothing does.
    pub needs_you: Vec<NeedsYou>,
    /// Collapsed detail.
    pub details: Details,
    /// What Approve does: the publish actions it will take.
    pub on_approve: Vec<PublishAction>,
    /// For a unit of an epic: the epic's run, whose digest thread the packet is posted in.
    #[serde(default)]
    pub thread: Option<String>,
}

/// The overview of an epic: its breakdown and where each unit stands. Delivery keeps one message
/// per epic up to date with it, and posts each unit's packets in that message's thread.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Digest {
    /// The epic's run.
    pub run_id: String,
    /// The issue the epic is about.
    pub subject: Subject,
    /// One line, such as "6 units: 2 published, 3 running, 1 waiting".
    pub headline: String,
    /// Why the work is split this way.
    pub summary: String,
    /// The units, in plan order.
    pub units: Vec<DigestUnit>,
    /// Requirements no unit covers, with the reason, one line each.
    pub out_of_scope: Vec<String>,
    /// Bumped on every update, so delivery can tell a stale update from a new one.
    pub version: u32,
}

/// One unit of an epic, as the digest shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DigestUnit {
    /// The unit.
    pub id: String,
    /// Its pull-request title.
    pub title: String,
    /// The units it waits for.
    pub depends_on: Vec<String>,
    /// Where it stands.
    pub status: UnitStatus,
    /// Its run, once started.
    pub run_id: Option<String>,
}

/// Where a unit of an epic stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UnitStatus {
    /// Waiting for the units it depends on.
    Waiting,
    /// Its run is in progress: planning its tests, implementing, reviewing, or waiting for the
    /// owner's decision on its packet.
    Running,
    /// The owner approved it and it was published.
    Published {
        /// The branch its pull request was opened from, which dependent units start from.
        repo: String,
        /// The branch.
        branch: String,
    },
    /// The owner discarded it.
    Discarded,
    /// The owner didn't decide in time.
    Expired,
    /// Its run failed.
    Failed {
        /// Why, as one line.
        reason: String,
    },
    /// It can't start: a unit it depends on was not published, or the epic ran out of time.
    Blocked {
        /// Why, as one line.
        reason: String,
    },
}

impl UnitStatus {
    /// Whether the unit will not change any more.
    #[must_use]
    pub fn is_final(&self) -> bool {
        !matches!(self, Self::Waiting | Self::Running)
    }
}

/// The item a run is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Subject {
    /// `owner/repo`.
    pub repo: String,
    /// The issue or PR number.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// Its URL.
    pub url: String,
}

/// The packet's verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Every gate passed and no red or yellow finding is open.
    Ready,
    /// Ready except for items that need the owner.
    NeedsDecision,
    /// The run stopped short: every angle was tried, or the bug isn't real.
    Stopped,
    /// A drafted review of someone else's PR, ready to post.
    ReviewReady,
}

/// One item that needs the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NeedsYou {
    /// Stable within the run; the owner's decision button names it.
    pub id: String,
    /// What kind of decision.
    pub kind: NeedsYouKind,
    /// One line.
    pub summary: String,
    /// Both sides, collapsed.
    pub detail: String,
    /// The choices offered, such as `side with reviewer` / `side with fixer`.
    pub choices: Vec<String>,
    /// For a design question: the question as the owner answers it, on one screen, within the
    /// [`face`](crate::face) limits. Its option labels are `choices`, in order; `summary` and
    /// `detail` keep the full text behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<Face>,
    /// The parts (units of an epic) the item affects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
}

/// The kinds of decisions a packet can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NeedsYouKind {
    /// A finding the fixer and reviewer couldn't settle.
    Dispute,
    /// A design question the agents couldn't answer.
    OpenQuestion,
    /// A risk no gate or probe could verify.
    UnverifiedRisk,
    /// The run is stuck after every angle.
    Stuck,
    /// The feature exists in another language this change leaves untouched; a choice starts a
    /// port run.
    ParityGap,
}

/// The collapsed detail of a packet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Details {
    /// What changed, in at most three bullets.
    pub changes: Vec<String>,
    /// One line per gate.
    pub checks: Vec<String>,
    /// Open findings by tier, white included.
    pub findings: Vec<PacketFinding>,
    /// Drafted issues for pre-existing bugs.
    pub issue_drafts: Vec<IssueDraft>,
    /// The drafted review, for review-others.
    pub review: Option<ReviewDraft>,
    /// The compare link for the change.
    pub diff_url: Option<String>,
}

/// A finding as the packet shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PacketFinding {
    /// The finding.
    pub id: String,
    /// Its tier.
    pub tier: Tier,
    /// Its title.
    pub title: String,
    /// open, fixed, withdrawn, or disputed.
    pub status: FindingStatus,
}

/// Where a finding stands at the end of the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FindingStatus {
    /// Still open.
    Open,
    /// Fixed, and the fix verified.
    Fixed,
    /// Withdrawn after a dispute.
    Withdrawn,
    /// Disputed, and the dispute unresolved: the owner decides.
    Disputed,
}

/// One thing Approve publishes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PublishAction {
    /// Push commits to the PR's branch.
    PushBranch {
        /// `owner/repo` of the branch.
        repo: String,
        /// The branch.
        branch: String,
        /// The commit to push.
        commit: String,
    },
    /// Open a pull request.
    OpenPullRequest {
        /// The base repository.
        repo: String,
        /// `owner:branch` of the head.
        head: String,
        /// The base branch.
        base: String,
        /// Title.
        title: String,
        /// Body.
        body: String,
    },
    /// Post a review.
    PostReview {
        /// The repository.
        repo: String,
        /// The PR.
        number: u64,
        /// The head commit the review was drafted against, which pins its inline comments.
        commit_id: String,
        /// The review.
        review: ReviewDraft,
    },
    /// Reply on a review thread.
    ReplyToThread {
        /// The repository.
        repo: String,
        /// The PR.
        number: u64,
        /// The review comment the reply answers.
        comment_id: u64,
        /// The reply.
        body: String,
    },
    /// Comment on an issue or PR.
    Comment {
        /// The repository.
        repo: String,
        /// The issue or PR.
        number: u64,
        /// The comment.
        body: String,
    },
    /// File an issue.
    FileIssue {
        /// The drafted issue.
        issue: IssueDraft,
    },
}
