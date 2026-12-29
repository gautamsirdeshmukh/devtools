//! Packet assembly, in deterministic code.
//!
//! A packet's face is its verdict, a headline of at most [`HEADLINE`] characters on one line, and
//! one line of at most [`LINE`] characters per needs-you item. Everything else is collapsed
//! detail. No agent writes any of it: every field is built from recorded results.

use pipelines_protocol::face::Face;
use pipelines_protocol::inputs::Pipeline;
use pipelines_protocol::packet::{
    Details, NeedsYou, NeedsYouKind, Packet, PublishAction, Subject, Verdict,
};
use pipelines_protocol::roles::{Critique, OpenQuestion, Plan};

use pipelines_protocol::roles::Intake;

use crate::items::{Item, kebab};

/// The longest headline.
pub(crate) const HEADLINE: usize = pipelines_protocol::face::HEADLINE;
/// The longest face line, check line or change bullet.
pub(crate) const LINE: usize = 100;
/// The most change bullets.
pub(crate) const CHANGES: usize = 3;
/// The longest collapsed detail of one needs-you item.
const DETAIL: usize = 2000;

/// The owner's choices on a dispute.
pub(crate) const FIX: &str = "fix";
/// See [`FIX`].
pub(crate) const DISMISS: &str = "dismiss";
/// The owner's choice on a parity gap, which the ingress acts on from the recorded decision.
pub(crate) const PORT: &str = "start a port run";

/// `text` on one line of at most `max` characters, cut with an ellipsis.
pub(crate) fn line(text: &str, max: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= max {
        return joined;
    }
    let mut cut: String = joined.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// A dispute the agents couldn't settle, or one only the owner can: the owner decides it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnerDispute {
    /// The disputed item.
    pub item: Item,
    /// The fixer's argument, which is also the reply a disputed review thread gets.
    pub argument: String,
    /// The arbiter's reason, when an arbiter ruled.
    pub ruling: Option<String>,
}

/// What every packet of a run shares.
#[derive(Clone, Debug)]
pub(crate) struct Header {
    /// The run.
    pub run_id: String,
    /// The pipeline.
    pub pipeline: Pipeline,
    /// The subject.
    pub subject: Subject,
    /// For a unit of an epic: the epic's run.
    pub thread: Option<String>,
}

impl Header {
    /// The header of a run about the subject intake found.
    pub(crate) fn new(
        run_id: &str,
        pipeline: Pipeline,
        repo: &str,
        number: u64,
        intake: &Intake,
    ) -> Self {
        Self {
            run_id: run_id.to_owned(),
            pipeline,
            subject: Subject {
                repo: repo.to_owned(),
                number,
                title: intake.title.clone(),
                url: intake.url.clone(),
            },
            thread: None,
        }
    }

    /// A packet with `verdict` and a headline of `what`.
    pub(crate) fn packet(
        &self,
        verdict: Verdict,
        what: &str,
        needs_you: Vec<NeedsYou>,
        details: Details,
        on_approve: Vec<PublishAction>,
    ) -> Packet {
        Packet {
            run_id: self.run_id.clone(),
            pipeline: kebab(&self.pipeline),
            subject: self.subject.clone(),
            verdict,
            headline: headline(verdict, what, self.subject.number),
            needs_you,
            details,
            on_approve,
            thread: self.thread.clone(),
        }
    }
}

/// The headline: the verdict, what it is about, and the subject number, on one line.
pub(crate) fn headline(verdict: Verdict, what: &str, number: u64) -> String {
    let lead = match verdict {
        Verdict::Ready => "Ready to merge",
        Verdict::NeedsDecision => "Needs your call",
        Verdict::Stopped => "Stopped",
        Verdict::ReviewReady => "Review ready",
    };
    let tail = format!(" (#{number})");
    let room = HEADLINE.saturating_sub(lead.len() + 2 + tail.len());
    format!("{lead}: {}{tail}", line(what, room))
}

/// The verdict of a change packet: stopped when stuck, ready when nothing needs the owner.
pub(crate) fn change_verdict(stuck: bool, needs_you: &[NeedsYou]) -> Verdict {
    if stuck {
        Verdict::Stopped
    } else if needs_you.is_empty() {
        Verdict::Ready
    } else {
        Verdict::NeedsDecision
    }
}

fn needs_you(
    id: String,
    kind: NeedsYouKind,
    summary: &str,
    detail: &str,
    choices: Vec<String>,
) -> NeedsYou {
    NeedsYou {
        id,
        kind,
        summary: line(summary, LINE),
        detail: detail.chars().take(DETAIL).collect(),
        choices,
        face: None,
        parts: Vec::new(),
    }
}

/// A dispute for the owner: fix the item, or dismiss it and let the fixer's argument stand.
pub(crate) fn dispute(dispute: &OwnerDispute) -> NeedsYou {
    let mut detail = format!("Fixer: {}", dispute.argument);
    if let Some(reason) = &dispute.ruling {
        detail.push_str("\nArbiter: ");
        detail.push_str(reason);
    }
    needs_you(
        dispute.item.id.clone(),
        NeedsYouKind::Dispute,
        &dispute.item.title,
        &detail,
        vec![FIX.into(), DISMISS.into()],
    )
}

/// The run is stuck on `open` after every angle.
pub(crate) fn stuck(open: &[String], attempts: &str) -> NeedsYou {
    let items: Vec<String> = open.iter().map(|title| format!("- {title}")).collect();
    needs_you(
        "stuck".into(),
        NeedsYouKind::Stuck,
        &format!("{} items still open after every angle", open.len()),
        &format!("Attempts: {attempts}\nOpen:\n{}", items.join("\n")),
        Vec::new(),
    )
}

/// A risk no gate verifies, such as surface a port adds that its source doesn't have.
pub(crate) fn risk(index: usize, risk: &str) -> NeedsYou {
    needs_you(
        format!("risk-{index}"),
        NeedsYouKind::UnverifiedRisk,
        risk,
        risk,
        Vec::new(),
    )
}

/// A language the change deliberately leaves without the feature, with an offer to port it.
pub(crate) fn parity(index: usize, language: &str) -> NeedsYou {
    needs_you(
        format!("parity-{index}"),
        NeedsYouKind::ParityGap,
        &format!("{language} keeps the old behavior: start a port run?"),
        &format!("The plan leaves {language} out of scope, so it no longer matches."),
        vec![PORT.into()],
    )
}

/// A design question that blocks implementation: its face cut to the limits, with its options as
/// the choices, or without a face, the planner's recommendation as the one choice.
pub(crate) fn question(index: usize, question: &OpenQuestion) -> NeedsYou {
    let face = question.face.as_ref().map(Face::fitted);
    let choices = face.as_ref().map_or_else(
        || vec![line(&question.recommendation, LINE)],
        |face| face.options.iter().map(|o| o.label.clone()).collect(),
    );
    let mut item = needs_you(
        format!("question-{index}"),
        NeedsYouKind::OpenQuestion,
        &question.question,
        &format!("Recommendation: {}", question.recommendation),
        choices,
    );
    item.face = face;
    item
}

/// The choices on a started unit a revision would change: either way the unit keeps the plan
/// it started from.
pub(crate) const MOVE_CHANGE: &str = "keep it as started; move the change to a new unit";
/// See [`MOVE_CHANGE`].
pub(crate) const DROP_CHANGE: &str = "keep it as started; drop the change";

/// A revision that would change a unit already running from its accepted plan.
pub(crate) fn started_changed(index: usize, change: &str) -> NeedsYou {
    needs_you(
        format!("started-{index}"),
        NeedsYouKind::OpenQuestion,
        change,
        "This unit is already running from the plan both critics accepted, which doesn't change \
         under it. Send back with a choice and the planner revises around it; Discard ends the \
         epic's planning, and units already running finish on their own.",
        vec![MOVE_CHANGE.into(), DROP_CHANGE.into()],
    )
}

/// What a plan changes, in at most [`CHANGES`] bullets.
pub(crate) fn plan_changes(plan: &Plan) -> Vec<String> {
    let mut changes: Vec<String> = plan
        .change_map
        .iter()
        .map(|change| line(&format!("{}: {}", change.path, change.behavior), LINE))
        .collect();
    if changes.len() > CHANGES {
        let more = changes.len() - (CHANGES - 1);
        changes.truncate(CHANGES - 1);
        changes.push(format!("…and {more} more files"));
    }
    changes
}

/// What a plan set's breakdown changes, in at most [`CHANGES`] bullets.
pub(crate) fn breakdown_changes(set: &pipelines_protocol::roles::PlanSet) -> Vec<String> {
    let mut changes: Vec<String> = set
        .units
        .iter()
        .map(|unit| line(&format!("{}: {}", unit.id, unit.title), LINE))
        .collect();
    if changes.len() > CHANGES {
        let more = changes.len() - (CHANGES - 1);
        changes.truncate(CHANGES - 1);
        changes.push(format!("…and {more} more units"));
    }
    changes
}

/// The body of the PR a plan's change opens.
pub(crate) fn pr_body(
    plan: &Plan,
    number: u64,
    port_target: Option<&str>,
    unit: Option<&str>,
) -> String {
    let link = match (port_target, unit) {
        // A unit delivers part of its issue: closing the issue is for the owner, not one PR.
        (Some(target), Some(unit)) => format!("Part of porting #{number} to {target} ({unit})."),
        (None, Some(unit)) => format!("Part of #{number} ({unit})."),
        (Some(target), None) => format!("Ports #{number} to {target}."),
        (None, None) => format!("Resolves #{number}."),
    };
    let criteria: Vec<String> = plan
        .contract
        .acceptance_criteria
        .iter()
        .map(|criterion| format!("- {criterion}"))
        .collect();
    format!(
        "{}\n\n{link}\n\n## Acceptance criteria\n\n{}\n",
        plan.contract.summary.trim(),
        criteria.join("\n")
    )
}

/// The issue comment for a bug that isn't treated as real: the comment the planner drafted (or,
/// without one, its reasoning), then each critic's independent check.
pub(crate) fn not_real_comment(plan: &Plan, critiques: &[Critique]) -> String {
    let mut body = String::from("We looked into this and aren't treating it as a bug for now.\n");
    if let Some(bug) = &plan.bug {
        let drafted = bug.issue_comment.as_deref().unwrap_or(&bug.reasoning);
        body.push('\n');
        body.push_str(drafted.trim());
        body.push('\n');
    }
    let checks: Vec<String> = critiques
        .iter()
        .filter_map(|critique| critique.bug_check.as_ref())
        .map(|check| format!("- {}", line(&check.reasoning, 500)))
        .collect();
    if !checks.is_empty() {
        body.push_str("\nTwo independent checks:\n\n");
        body.push_str(&checks.join("\n"));
        body.push('\n');
    }
    body.push_str(
        "\nIf you can share a reproduction (the code, the input and what you observed), we'll take \
         another look.\n",
    );
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_collapse_whitespace_and_cut_at_the_limit() {
        assert_eq!(line("a\n  b\tc", 10), "a b c");
        assert_eq!(line("abcdefghij", 10), "abcdefghij");
        assert_eq!(line("abcde fghijk", 10), "abcde fgh…");
        assert_eq!(line("abcd  efghijk", 6), "abcd…");
    }

    #[test]
    fn headlines_fit_one_line_whatever_the_title() {
        let long = "word ".repeat(80);
        let headline = headline(Verdict::Ready, &long, 12_345);
        assert!(headline.chars().count() <= HEADLINE, "{headline}");
        assert!(headline.starts_with("Ready to merge: word"));
        assert!(headline.ends_with("… (#12345)"));
        assert_eq!(
            super::headline(Verdict::Stopped, "stuck\non two items", 7),
            "Stopped: stuck on two items (#7)"
        );
    }

    #[test]
    fn a_plan_changes_at_most_three_bullets() {
        use pipelines_protocol::roles::{Contract, PlannedChange};
        let plan = Plan {
            contract: Contract {
                summary: String::new(),
                acceptance_criteria: Vec::new(),
                out_of_scope: Vec::new(),
                rejected_claims: Vec::new(),
            },
            tests: Vec::new(),
            change_map: (1..=5)
                .map(|n| PlannedChange {
                    path: format!("src/{n}.py"),
                    behavior: "changes".into(),
                })
                .collect(),
            reuse: Vec::new(),
            public_api_changes: Vec::new(),
            new_dependencies: Vec::new(),
            needs_property_tests: false,
            critical_rust: Vec::new(),
            parity_out_of_scope: Vec::new(),
            port_map: Vec::new(),
            bug: None,
            risks: Vec::new(),
            open_questions: Vec::new(),
        };
        assert_eq!(
            plan_changes(&plan),
            [
                "src/1.py: changes",
                "src/2.py: changes",
                "…and 3 more files"
            ]
        );
    }

    #[test]
    fn a_change_is_ready_only_when_nothing_needs_the_owner() {
        let risk = risk(0, "adds a subprocess call");
        assert_eq!(change_verdict(false, &[]), Verdict::Ready);
        assert_eq!(
            change_verdict(false, std::slice::from_ref(&risk)),
            Verdict::NeedsDecision
        );
        assert_eq!(change_verdict(true, &[risk]), Verdict::Stopped);
    }
}
