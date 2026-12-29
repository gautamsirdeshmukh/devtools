//! Planning and plan critique, against the local durable runner.

#![expect(clippy::expect_used)] // reason: test assertions

mod common;

use common::*;
use pipelines_orchestrator::RunOutcome;
use pipelines_protocol::inputs::{
    Angle, CriticFocus, Decision, ItemChoice, Pipeline, RoleInput, StartRun,
};
use pipelines_protocol::packet::{NeedsYouKind, PublishAction, Verdict};
use pipelines_protocol::roles::{OpenQuestion, Plan};

fn implement() -> StartRun {
    request(Pipeline::Implement, 12, Some("keep it small"))
}

fn planner_revision(run: &Run, op: &str) -> pipelines_protocol::inputs::Revision {
    let RoleInput::Planner { revision, .. } = run.input(op) else {
        panic!("planner input");
    };
    revision.expect("a revision")
}

#[tokio::test]
async fn critics_judge_independently_then_in_dialogue_and_the_plan_is_revised_until_both_accept() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner("plan-1/planner", &plan());
    let objection = revise("no test covers the error path", true);
    critics(&mut h, "critique-1", &objection, &accept());
    critics(&mut h, "dialogue-1", &objection, &accept());
    plan_accepted(&mut h, 2, &plan());

    let run = h.run(implement()).await;

    assert_eq!(
        run.sent()[1..9],
        [
            "plan-1/planner",
            "critique-1/plan-critic-correctness",
            "critique-1/plan-critic-buildability",
            "dialogue-1/plan-critic-correctness",
            "dialogue-1/plan-critic-buildability",
            "plan-2/planner",
            "critique-2/plan-critic-correctness",
            "critique-2/plan-critic-buildability",
        ]
    );
    assert_eq!(run.sent()[9], "build/test-writer");
    // Each critic questions the other's independent critique.
    let peer = |op: &str| run.raw_input(op)["peer"].as_str().expect("peer").to_owned();
    assert!(
        peer("dialogue-1/plan-critic-correctness")
            .starts_with("mem://critique-1/plan-critic-buildability/")
    );
    assert!(
        peer("dialogue-1/plan-critic-buildability")
            .starts_with("mem://critique-1/plan-critic-correctness/")
    );
    let revision = planner_revision(&run, "plan-2/planner");
    assert!(revision.plan.starts_with("mem://plan-1/planner/"));
    assert_eq!(revision.critiques.len(), 2);
    assert!(revision.critiques[0].starts_with("mem://dialogue-1/plan-critic-correctness/"));
    assert_eq!(revision.angle, None);
    let RoleInput::Planner { notes, .. } = run.input("plan-2/planner") else {
        panic!("planner input");
    };
    assert_eq!(notes.as_deref(), Some("keep it small"));
}

#[tokio::test]
async fn a_blocking_objection_without_evidence_does_not_force_a_revision() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner("plan-1/planner", &plan());
    critics(
        &mut h,
        "critique-1",
        &revise("feels wrong", false),
        &accept(),
    );

    let run = h.run(implement()).await;

    assert_eq!(
        run.sent().last().map(String::as_str),
        Some("build/test-writer")
    );
    assert!(!run.sent().iter().any(|op| op.starts_with("dialogue-")));
}

#[tokio::test]
async fn the_dialogue_can_settle_an_objection_without_a_revision() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner("plan-1/planner", &plan());
    critics(
        &mut h,
        "critique-1",
        &revise("no test covers the error path", true),
        &accept(),
    );
    critics(&mut h, "dialogue-1", &accept(), &accept());

    let run = h.run(implement()).await;

    assert!(!run.sent().contains(&"plan-2/planner".to_owned()));
    assert_eq!(
        run.sent().last().map(String::as_str),
        Some("build/test-writer")
    );
}

#[tokio::test]
async fn a_bug_neither_critic_can_reproduce_is_not_implemented_and_approve_posts_the_comment() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner("plan-1/planner", &unreproduced());
    critics(&mut h, "bug-check-1", &bug_check(false), &bug_check(false));
    h.owner(1, Decision::Approve).publish(1);

    let run = h.run(implement()).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Approved { published: 1 }))
    );
    let RoleInput::PlanCritic {
        check_bug, focus, ..
    } = run.input("bug-check-1/plan-critic-correctness")
    else {
        panic!("critic input");
    };
    assert!(check_bug);
    assert_eq!(focus, CriticFocus::Correctness);
    assert!(
        !run.sent()
            .iter()
            .any(|op| op.starts_with("build/") || op.starts_with("dialogue-")),
        "nothing is implemented: {:?}",
        run.sent()
    );
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Stopped);
    let [PublishAction::Comment { number, body, .. }] = packet.on_approve.as_slice() else {
        panic!("a drafted comment: {:?}", packet.on_approve);
    };
    assert_eq!(*number, 12);
    assert!(
        body.contains("No public caller passes a timeout to the retry."),
        "{body}"
    );
    assert!(body.contains("- Couldn't reproduce it."), "{body}");
    assert_eq!(run.published(), [1]);
}

#[tokio::test]
async fn a_bug_one_critic_reproduces_sends_the_plan_back_for_revision() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner("plan-1/planner", &unreproduced());
    critics(&mut h, "bug-check-1", &bug_check(true), &bug_check(false));
    plan_accepted(&mut h, 2, &plan());

    let run = h.run(implement()).await;

    let revision = planner_revision(&run, "plan-2/planner");
    assert!(revision.critiques[0].starts_with("mem://bug-check-1/plan-critic-correctness/"));
    assert_eq!(
        run.sent().last().map(String::as_str),
        Some("build/test-writer")
    );
}

fn blocked() -> Plan {
    Plan {
        open_questions: vec![OpenQuestion {
            question: "Should a retry reset the timeout?".into(),
            blocks_design: true,
            recommendation: "Keep the remaining timeout".into(),
            face: None,
        }],
        ..plan()
    }
}

#[tokio::test]
async fn a_design_question_blocks_implementation_until_the_owner_answers_it() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    plan_accepted(&mut h, 1, &blocked());
    h.owner_items(
        1,
        send_back(""),
        vec![ItemChoice {
            id: "question-1".into(),
            choice: "Keep the remaining timeout".into(),
        }],
    );
    plan_accepted(&mut h, 2, &plan());

    let run = h.run(implement()).await;

    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Stopped);
    assert_eq!(packet.needs_you[0].kind, NeedsYouKind::OpenQuestion);
    assert_eq!(packet.needs_you[0].choices, ["Keep the remaining timeout"]);
    assert!(packet.on_approve.is_empty());
    let RoleInput::Planner { notes, .. } = run.input("plan-2/planner") else {
        panic!("planner input");
    };
    assert_eq!(
        notes.as_deref(),
        Some("keep it small\n\nShould a retry reset the timeout?: Keep the remaining timeout")
    );
    assert_eq!(
        run.sent().last().map(String::as_str),
        Some("build/test-writer")
    );
    // The blocking question wakes the agent; once answered, the accepted plan does too.
    assert_eq!(run.notices()[..2], ["needs_you", "plan_ready"]);
    assert_eq!(
        run.notice_facts(0)["items"][0],
        "Should a retry reset the timeout?"
    );
}

#[tokio::test]
async fn a_choice_the_packet_did_not_offer_is_ignored() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    plan_accepted(&mut h, 1, &blocked());
    let choice = |id: &str, choice: &str| ItemChoice {
        id: id.into(),
        choice: choice.into(),
    };
    h.owner_items(
        1,
        send_back("it reproduces with timeout=0"),
        vec![
            choice("question-1", "Reset it"),
            choice("question-9", "Keep the remaining timeout"),
        ],
    );
    plan_accepted(&mut h, 2, &plan());

    let run = h.run(implement()).await;

    let RoleInput::Planner { notes, .. } = run.input("plan-2/planner") else {
        panic!("planner input");
    };
    assert_eq!(
        notes.as_deref(),
        Some("keep it small\n\nit reproduces with timeout=0")
    );
}

#[tokio::test]
async fn critics_that_keep_objecting_get_every_angle_then_the_owner() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    let objection = revise("no test covers the error path", true);
    for p in 1..=5 {
        h.planner(&format!("plan-{p}/planner"), &plan());
        critics(&mut h, &format!("critique-{p}"), &objection, &accept());
        critics(&mut h, &format!("dialogue-{p}"), &objection, &accept());
    }
    h.owner(1, Decision::Approve);

    let run = h.run(implement()).await;

    let angle = |p: u32| planner_revision(&run, &format!("plan-{p}/planner")).angle;
    assert_eq!(angle(2), None);
    assert!(matches!(angle(3), Some(Angle::OtherModelFamily { .. })));
    assert!(matches!(angle(4), Some(Angle::FreshSession { .. })));
    assert!(matches!(angle(5), Some(Angle::Replan { .. })));
    assert!(!run.sent().contains(&"plan-6/planner".to_owned()));
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Stopped);
    assert_eq!(packet.needs_you[0].kind, NeedsYouKind::Stuck);
    assert!(
        packet.needs_you[0]
            .detail
            .contains("no test covers the error path")
    );
    assert!(packet.on_approve.is_empty());
    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Approved { published: 0 }))
    );
    assert!(
        run.published().is_empty(),
        "an empty on_approve publishes nothing"
    );
}

#[tokio::test]
async fn a_bug_judged_contrived_is_checked_by_both_critics_too() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner("plan-1/planner", &contrived());
    critics(&mut h, "bug-check-1", &bug_check(false), &bug_check(false));

    let run = h.run(implement()).await;

    assert!(
        run.sent()
            .contains(&"bug-check-1/plan-critic-buildability".to_owned())
    );
    assert_eq!(run.packet(1).verdict, Verdict::Stopped);
}

#[tokio::test]
async fn an_objection_that_returns_after_a_revision_is_a_stall_even_with_fewer_objections() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    let first = revise("no test covers the error path", true);
    let second = revise("the change map misses the client", true);
    h.planner("plan-1/planner", &plan());
    critics(&mut h, "critique-1", &first, &second);
    critics(&mut h, "dialogue-1", &first, &second);
    h.planner("plan-2/planner", &plan());
    critics(&mut h, "critique-2", &first, &accept());
    critics(&mut h, "dialogue-2", &first, &accept());
    plan_accepted(&mut h, 3, &plan());

    let run = h.run(implement()).await;

    let angle = planner_revision(&run, "plan-3/planner").angle;
    assert!(
        matches!(angle, Some(Angle::OtherModelFamily { .. })),
        "{angle:?}"
    );
}
