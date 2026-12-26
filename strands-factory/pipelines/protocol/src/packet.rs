//! What the owner reviews.
//!
//! The face is the verdict and its headline, plus the items that need the owner. Everything else
//! is detail, shown in the Slack modal, the portal and Desktop.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
    /// One line, such as "Ready to merge: retries timeouts in the Bedrock model (#123)".
    pub headline: String,
    /// What needs the owner's judgment. Empty when nothing does.
    pub needs_you: Vec<NeedsYou>,
    /// Collapsed detail.
    pub details: Details,
    /// What Approve does: the publish actions it will take.
    pub on_approve: Vec<PublishAction>,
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
