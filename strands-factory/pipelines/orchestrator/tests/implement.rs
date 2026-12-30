//! Implement: issue to merge-ready PR, against the local durable runner.

#![expect(clippy::expect_used)] // reason: test assertions

mod common;

use common::*;
use pipelines_orchestrator::RunOutcome;
use pipelines_protocol::gates::Gate;
use pipelines_protocol::inputs::{Angle, Decision, Pipeline, RoleInput, StartRun};
use pipelines_protocol::packet::{FindingStatus, PublishAction, Verdict};
use pipelines_protocol::roles::Tier;

fn implement() -> StartRun {
    request(Pipeline::Implement, 12, None)
}

#[tokio::test]
async fn the_happy_path_plans_tests_first_implements_reviews_and_publishes_on_approve() {
    let mut h = Harness::default();
    built(&mut h);
    clean_round(&mut h, 2);
    h.owner(1, Decision::Approve).publish(1);

    let run = h.run(implement()).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Approved { published: 2 }))
    );
    assert_eq!(
        run.sent(),
        [
            "intake/intake",
            "plan-1/planner",
            "critique-1/plan-critic-correctness",
            "critique-1/plan-critic-buildability",
            "build/test-writer",
            "round-1/gates",
            "build/implementer",
            "round-2/gates",
            "round-2/lens-reviewer",
            "round-2/lens-api-bar-raiser",
            "round-2/lens-adversarial-tester",
            "round-2/verifier",
            "round-2-final/gates",
            "publish-1/publish",
        ]
    );
    // Test first: the tests commit gets the test-first and anti-slop gates before anything is
    // implemented, and the implementer starts from the tests commit.
    let RoleInput::Gates {
        gates,
        workspace,
        tests_commit,
        ..
    } = run.input("round-1/gates")
    else {
        panic!("gates input");
    };
    assert_eq!(
        gates,
        [Gate::TestsFailFirst, Gate::ChangeMap, Gate::Dependencies]
    );
    assert_eq!(workspace.head, "tests1");
    assert_eq!(tests_commit.as_deref(), Some("tests1"));
    let RoleInput::Implementer { workspace, .. } = run.input("build/implementer") else {
        panic!("implementer input");
    };
    assert_eq!(workspace.head, "tests1");
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Ready);
    assert_eq!(
        packet.headline,
        "Ready to merge: Retries drop the request timeout (#12)"
    );
    assert!(packet.needs_you.is_empty());
    assert_eq!(
        packet.details.changes,
        ["src/retry.py: pass the timeout to the retried call"]
    );
    assert_eq!(packet.details.checks[0], "repo-ci: passed (412/412 passed)");
    let PublishAction::OpenPullRequest {
        head,
        base,
        title,
        body,
        ..
    } = &packet.on_approve[1]
    else {
        panic!("a PR: {:?}", packet.on_approve);
    };
    assert_eq!((head.as_str(), base.as_str()), ("owner:fix-12", "main"));
    assert_eq!(title, "Retries drop the request timeout");
    assert!(body.contains("Resolves #12."), "{body}");
    assert_eq!(
        packet.on_approve[0],
        PublishAction::PushBranch {
            repo: "owner/harness-sdk".into(),
            branch: "fix-12".into(),
            commit: "impl1".into()
        }
    );
    // Approve sends one publish job for the approved packet, which publishes its on_approve.
    assert_eq!(run.published(), [1]);
    let kinds = run.kinds();
    assert_eq!(
        kinds[kinds.len() - 5..],
        ["decided", "dispatched", "completed", "ended", "notify"]
    );
    // The origin conversation hears when the plan is accepted and when everything is published;
    // a routine Ready packet is delivered as a packet, not as a notice.
    assert_eq!(run.notices(), ["plan_ready", "finished"]);
    assert_eq!(run.notice_facts(0)["units"], 1);
    assert_eq!(run.notice_facts(1)["published"], 2);
    // Each notice is stored once for delivery, under its `notify` event's seq, across replays.
    assert_eq!(run.stored_notices(), run.notify_events());
}

#[tokio::test]
async fn a_gate_failure_goes_to_the_fixer_and_the_gates_run_again_on_its_commit() {
    let mut h = Harness::default();
    built(&mut h);
    round(
        &mut h,
        2,
        &gates(vec![gate_failure(Gate::RepoCi, "test_x")]),
        Vec::new(),
        &[],
    );
    fix(&mut h, 2, "fix2", vec![fixed("test_x")]);
    clean_round(&mut h, 3);

    let run = h.run(implement()).await;

    let RoleInput::Fixer {
        items,
        workspace,
        plan,
        angle,
    } = run.input("fix-2/fixer")
    else {
        panic!("fixer input");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].id.as_str(), items[0].source.as_str()),
        ("test_x", "gates")
    );
    assert_eq!(workspace.head, "impl1");
    assert!(plan.is_some());
    assert_eq!(angle, None);
    let RoleInput::Gates { workspace, .. } = run.input("round-3/gates") else {
        panic!("gates input");
    };
    assert_eq!(workspace.head, "fix2");
    assert_eq!(run.packet(1).verdict, Verdict::Ready);
    assert_eq!(run.outcome(), None, "the run waits for the owner");
}

#[tokio::test]
async fn failing_test_first_gates_are_fixed_before_anything_is_implemented() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    plan_accepted(&mut h, 1, &plan());
    h.commit("build/test-writer", "tests1");
    h.job(
        "round-1/gates",
        GATES,
        &gates(vec![gate_failure(
            Gate::TestsFailFirst,
            "test_retry_keeps_timeout",
        )]),
    );
    fix(&mut h, 1, "tests2", vec![fixed("test_retry_keeps_timeout")]);
    h.job("round-2/gates", GATES, &pass());

    let run = h.run(implement()).await;

    let sent = run.sent();
    assert_eq!(
        sent[sent.len() - 4..],
        [
            "round-1/gates",
            "fix-1/fixer",
            "round-2/gates",
            "build/implementer"
        ]
    );
    let RoleInput::Implementer { workspace, .. } = run.input("build/implementer") else {
        panic!("implementer input");
    };
    assert_eq!(workspace.head, "tests2");
}

/// Review round 2 keeps the reviewer's `r1`, which the fixer disputes; the reviewer rules
/// `outcome`; round 3 still keeps `r1`.
fn disputed_finding(h: &mut Harness, outcome: pipelines_protocol::roles::RulingOutcome) {
    built(h);
    let r1 = || vec![finding("r1", "the retry drops the timeout")];
    round(h, 2, &pass(), r1(), &[("r1", Tier::Yellow)]);
    fix(h, 2, "fix2", vec![disputed("r1")]);
    h.job("dispute-2-1/lens-reviewer", RULING, &ruling("r1", outcome));
    round(h, 3, &pass(), r1(), &[("r1", Tier::Yellow)]);
    final_gates(h, 3, &final_pass());
}

#[tokio::test]
async fn a_dispute_the_raising_lens_withdraws_stays_closed() {
    use pipelines_protocol::roles::RulingOutcome;
    let mut h = Harness::default();
    disputed_finding(&mut h, RulingOutcome::Withdrawn);

    let run = h.run(implement()).await;

    let RoleInput::Arbiter { item, dispute, .. } = run.input("dispute-2-1/lens-reviewer") else {
        panic!("arbiter input");
    };
    assert_eq!(
        (item.id.as_str(), item.source.as_str()),
        ("r1", "lens-reviewer")
    );
    assert!(dispute.starts_with("mem://fix-2/fixer/"), "{dispute}");
    assert!(!run.sent().contains(&"fix-3/fixer".to_owned()));
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Ready);
    assert_eq!(packet.details.findings[0].status, FindingStatus::Withdrawn);
}

#[tokio::test]
async fn an_upheld_dispute_goes_back_to_the_fixer() {
    use pipelines_protocol::roles::RulingOutcome;
    let mut h = Harness::default();
    disputed_finding(&mut h, RulingOutcome::Upheld);
    fix(&mut h, 3, "fix3", vec![fixed("r1")]);
    clean_round(&mut h, 4);

    let run = h.run(implement()).await;

    let RoleInput::Fixer { items, .. } = run.input("fix-3/fixer") else {
        panic!("fixer input");
    };
    assert_eq!(items[0].id, "r1");
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Ready);
    assert_eq!(packet.details.findings[0].status, FindingStatus::Fixed);
}

#[tokio::test]
async fn an_unresolved_dispute_needs_the_owner_who_can_send_it_back_to_be_fixed() {
    use pipelines_protocol::inputs::ItemChoice;
    use pipelines_protocol::packet::NeedsYouKind;
    use pipelines_protocol::roles::RulingOutcome;
    let mut h = Harness::default();
    disputed_finding(&mut h, RulingOutcome::Unresolved);
    h.owner_items(
        1,
        send_back(""),
        vec![ItemChoice {
            id: "r1".into(),
            choice: "fix".into(),
        }],
    );
    fix(&mut h, 4, "fix4", vec![fixed("owner-1-r1")]);
    clean_round(&mut h, 5);

    let run = h.run(implement()).await;

    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::NeedsDecision);
    assert_eq!(packet.needs_you.len(), 1);
    assert_eq!(packet.needs_you[0].id, "r1");
    assert_eq!(packet.needs_you[0].kind, NeedsYouKind::Dispute);
    assert_eq!(packet.needs_you[0].choices, ["fix", "dismiss"]);
    assert_eq!(packet.details.findings[0].status, FindingStatus::Disputed);
    let RoleInput::Fixer { items, .. } = run.input("fix-4/fixer") else {
        panic!("fixer input");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].id.as_str(), items[0].source.as_str()),
        ("owner-1-r1", "owner")
    );
    let packet = run.packet(2);
    assert_eq!(packet.verdict, Verdict::Ready);
    assert!(packet.needs_you.is_empty());
}

#[tokio::test]
async fn a_redriven_run_tells_its_origin_about_a_packet_once() {
    use pipelines_protocol::roles::RulingOutcome;
    let mut h = Harness::default();
    disputed_finding(&mut h, RulingOutcome::Unresolved);
    // The first attempt reaches the owner and stops there, as a redrive's earlier attempt does.
    let first = h.run(implement()).await;
    assert_eq!(first.notices(), ["plan_ready", "needs_you"]);
    assert_eq!(first.notice_facts(1)["packet"], 1);

    // Two redrives replay to the same packet: each records its notify event, none stores one.
    for _ in 0..2 {
        h.redrive();
        disputed_finding(&mut h, RulingOutcome::Unresolved);
        h.run(implement()).await;
    }
    let notices: Vec<_> = h
        .fake()
        .notices
        .lock()
        .expect("lock")
        .iter()
        .map(|n| (n.seq, n.key.clone()))
        .collect();
    let first_seqs: Vec<u32> = first.notify_events().iter().map(|(seq, _)| *seq).collect();
    assert_eq!(
        notices,
        [
            (first_seqs[0], "plan_ready".to_owned()),
            (first_seqs[1], "needs_you/packet-1".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_surviving_mutant_argued_equivalent_goes_to_the_adversarial_tester() {
    use pipelines_protocol::roles::RulingOutcome;
    let mut h = Harness::default();
    built(&mut h);
    let survivor = || gates(vec![gate_failure(Gate::Mutation, "mutation-3")]);
    round(&mut h, 2, &survivor(), Vec::new(), &[]);
    fix(&mut h, 2, "fix2", vec![disputed("mutation-3")]);
    h.job(
        "dispute-2-1/lens-adversarial-tester",
        RULING,
        &ruling("mutation-3", RulingOutcome::Withdrawn),
    );
    round(&mut h, 3, &survivor(), Vec::new(), &[]);
    final_gates(&mut h, 3, &final_pass());

    let run = h.run(implement()).await;

    let RoleInput::Arbiter { item, .. } = run.input("dispute-2-1/lens-adversarial-tester") else {
        panic!("arbiter input");
    };
    assert_eq!(item.id, "mutation-3");
    assert_eq!(run.packet(1).verdict, Verdict::Ready);
}

#[tokio::test]
async fn a_disputed_gate_failure_has_no_arbiter_and_the_next_gates_run_decides() {
    let mut h = Harness::default();
    built(&mut h);
    round(
        &mut h,
        2,
        &gates(vec![gate_failure(Gate::RepoCi, "test_x")]),
        Vec::new(),
        &[],
    );
    fix(&mut h, 2, "fix2", vec![disputed("test_x")]);
    round(
        &mut h,
        3,
        &gates(vec![gate_failure(Gate::RepoCi, "test_x")]),
        Vec::new(),
        &[],
    );
    fix(&mut h, 3, "fix3", vec![fixed("test_x")]);
    clean_round(&mut h, 4);

    let run = h.run(implement()).await;

    assert!(
        !run.sent().iter().any(|op| op.starts_with("dispute-")),
        "{:?}",
        run.sent()
    );
    let RoleInput::Fixer { items, .. } = run.input("fix-3/fixer") else {
        panic!("fixer input");
    };
    assert_eq!(items[0].id, "test_x");
    assert_eq!(run.packet(1).verdict, Verdict::Ready);
}

#[tokio::test]
async fn a_stall_tries_every_angle_in_order_then_escalates_to_the_owner() {
    use pipelines_protocol::packet::NeedsYouKind;
    let mut h = Harness::default();
    built(&mut h);
    let r1 = || vec![finding("r1", "the retry drops the timeout")];
    for r in 2..=5 {
        round(&mut h, r, &pass(), r1(), &[("r1", Tier::Red)]);
        fix(&mut h, r, &format!("fix{r}"), vec![fixed("r1")]);
    }
    plan_accepted(&mut h, 2, &plan());
    round(&mut h, 6, &pass(), r1(), &[("r1", Tier::Red)]);
    h.owner(1, Decision::Discard);

    let run = h.run(implement()).await;

    assert_eq!(run.outcome(), Some(Ok(RunOutcome::Discarded)));
    let angle = |r: u32| {
        let RoleInput::Fixer { angle, .. } = run.input(&format!("fix-{r}/fixer")) else {
            panic!("fixer input");
        };
        angle
    };
    let stuck = "the retry drops the timeout".to_owned();
    assert_eq!(angle(2), None, "the first round makes progress");
    assert_eq!(
        angle(3),
        Some(Angle::OtherModelFamily {
            stuck: stuck.clone()
        })
    );
    let Some(Angle::FreshSession { attempts, .. }) = angle(4) else {
        panic!("a fresh session: {:?}", angle(4));
    };
    assert!(
        attempts.contains("round-2: 1 open, 0 recurring; round-3: 1 open, 1 recurring"),
        "a fresh session gets a summary of the attempts"
    );
    assert_eq!(
        angle(5),
        Some(Angle::Replan {
            stuck: stuck.clone()
        })
    );
    // The re-plan gets the stuck point, and the fixer then works from the new plan.
    let RoleInput::Planner { revision, .. } = run.input("plan-2/planner") else {
        panic!("planner input");
    };
    let revision = revision.expect("a revision");
    assert!(revision.plan.starts_with("mem://plan-1/planner/"));
    assert_eq!(revision.angle, Some(Angle::Replan { stuck }));
    let RoleInput::Fixer { plan, .. } = run.input("fix-5/fixer") else {
        panic!("fixer input");
    };
    assert!(plan.expect("plan").starts_with("mem://plan-2/planner/"));
    assert!(!run.sent().contains(&"fix-6/fixer".to_owned()));
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Stopped);
    assert_eq!(packet.needs_you[0].kind, NeedsYouKind::Stuck);
    assert_eq!(
        packet.headline,
        "Stopped: stuck on 1 open items after every angle (#12)"
    );
    let kinds = run.kinds();
    assert_eq!(kinds.iter().filter(|k| *k == "stalled").count(), 3);
    assert_eq!(kinds.iter().filter(|k| *k == "escalated").count(), 1);
    // Out of angles: the owner is told in the origin conversation, and nothing finished.
    assert_eq!(run.notices(), ["plan_ready", "needs_you"]);
    assert_eq!(
        run.notice_facts(1)["headline"],
        "Stopped: stuck on 1 open items after every angle (#12)"
    );
}

#[tokio::test]
async fn a_send_back_reenters_at_the_fix_step_with_the_notes_as_an_owner_item() {
    let mut h = Harness::default();
    built(&mut h);
    clean_round(&mut h, 2);
    h.owner(1, send_back("rename the helper"));
    fix(&mut h, 3, "fix3", vec![fixed("owner-1")]);
    clean_round(&mut h, 4);
    h.owner(2, Decision::Approve).publish(2);

    let run = h.run(implement()).await;

    let RoleInput::Fixer { items, .. } = run.input("fix-3/fixer") else {
        panic!("fixer input");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "owner-1");
    assert_eq!(items[0].source, "owner");
    assert_eq!(items[0].description, "rename the helper");
    let sent = run.sent();
    assert_eq!(
        sent[13], "fix-3/fixer",
        "nothing runs between the send-back and the fix"
    );
    let packet = run.packet(2);
    assert_eq!(run.published(), [2]);
    assert!(matches!(
        &packet.on_approve[0],
        PublishAction::PushBranch { commit, .. } if commit == "fix3"
    ));
    assert!(matches!(
        run.outcome(),
        Some(Ok(RunOutcome::Approved { published: 2, .. }))
    ));
}

#[tokio::test]
async fn discard_ends_the_run_without_publishing() {
    let mut h = Harness::default();
    built(&mut h);
    clean_round(&mut h, 2);
    h.owner(1, Decision::Discard);

    let run = h.run(implement()).await;

    assert_eq!(run.outcome(), Some(Ok(RunOutcome::Discarded)));
    assert!(run.published().is_empty());
    assert_eq!(run.kinds().last().map(String::as_str), Some("ended"));
    // The owner discarded it themselves: nothing was published, so there is no finished notice.
    assert_eq!(run.notices(), ["plan_ready"]);
}

#[tokio::test]
async fn a_gates_report_changed_after_it_was_reported_fails_the_run() {
    let mut h = Harness::default();
    built(&mut h);
    clean_round(&mut h, 2);
    h.owner(1, Decision::Discard);
    h.tamper("gates.json");

    let run = h.run(implement()).await;

    assert!(matches!(run.outcome(), Some(Err(_))), "{:?}", run.outcome());
    assert!(run.published().is_empty());
}

#[tokio::test]
async fn an_owner_wait_that_times_out_ends_the_run_without_publishing() {
    use aws_durable_execution_sdk::test_util::CallbackReply;
    let mut h = Harness::default();
    built(&mut h);
    clean_round(&mut h, 2);
    h.reply("owner/1", CallbackReply::timeout());

    let run = h.run(implement()).await;

    assert_eq!(run.outcome(), Some(Ok(RunOutcome::Expired)));
    assert!(run.published().is_empty());
}

#[tokio::test]
async fn the_packet_goes_to_delivery_with_its_callback_and_the_wait_is_logged() {
    let mut h = Harness::default();
    built(&mut h);
    clean_round(&mut h, 2);

    let run = h.run(implement()).await;

    assert_eq!(run.outcome(), None);
    let event = run
        .events()
        .into_iter()
        .find(|e| e.kind == "awaiting_owner")
        .expect("awaiting_owner");
    assert_eq!(event.job.as_deref(), Some("owner-1"));
    assert_eq!(event.detail["packet"], 1);
    assert!(
        event.detail.get("callback_id").is_none(),
        "the callback id stays in the control table"
    );
    let stored = run.stored_packets();
    assert_eq!(stored.len(), 1);
    assert_eq!((stored[0].run_id.as_str(), stored[0].seq), ("run-1", 1));
    assert!(!stored[0].callback_id.is_empty());
    let op = run.result.operation("owner/1").expect("the owner wait");
    assert!(op.is_wait_for_callback());
}

#[tokio::test]
async fn a_job_whose_heartbeat_stops_is_sent_again_after_a_wait() {
    use aws_durable_execution_sdk::test_util::CallbackReply;
    let mut h = Harness::default();
    built(&mut h);
    h.reply("round-2/gates", CallbackReply::heartbeat_timeout());
    h.job("round-2-resend-2/gates", GATES, &pass());
    lenses(&mut h, 2, Vec::new(), &[]);
    final_gates(&mut h, 2, &final_pass());

    let run = h.run(implement()).await;

    let sent = run.sent();
    assert_eq!(sent.iter().filter(|op| op.ends_with("/gates")).count(), 4);
    assert!(sent.contains(&"round-2-resend-2/gates".to_owned()));
    let wait = run
        .result
        .operation("round-2-resend-2/gates/wait")
        .expect("the wait before the resend");
    assert_eq!(
        wait.wait_duration(),
        Some(std::time::Duration::from_secs(600))
    );
    assert_eq!(run.packet(1).verdict, Verdict::Ready);
}

#[tokio::test]
async fn a_job_its_executor_could_not_finish_fails_the_run_and_is_recorded() {
    use aws_durable_execution_sdk::test_util::CallbackReply;
    use pipelines_protocol::job::{JobResult, Measured, Outcome};
    let mut h = Harness::default();
    intake_issue(&mut h);
    let failed = JobResult {
        outcome: Outcome::Failed {
            reason: "checkout failed".into(),
        },
        measured: Measured::default(),
        claim: None,
        artifacts: Vec::new(),
    };
    h.reply(
        "plan-1/planner",
        CallbackReply::success(&failed).expect("reply"),
    );

    let run = h.run(implement()).await;

    assert_eq!(
        run.outcome(),
        Some(Err("job plan-1/planner failed: checkout failed".into()))
    );
    let last = run.events().pop().expect("an event");
    assert_eq!(last.kind, "failed");
    assert_eq!(
        last.detail["error"],
        "job plan-1/planner failed: checkout failed"
    );
}

#[tokio::test]
async fn replays_send_every_job_once_and_name_every_operation_the_same_way() {
    async fn happy() -> Run {
        let mut h = Harness::default();
        built(&mut h);
        clean_round(&mut h, 2);
        h.owner(1, Decision::Approve).publish(1);
        h.run(implement()).await
    }
    let first = happy().await;
    let second = happy().await;

    assert!(first.result.invocations().len() > 10, "the run replays");
    let sent = first.sent();
    let unique: std::collections::BTreeSet<_> = sent.iter().collect();
    assert_eq!(unique.len(), sent.len(), "no job is sent twice: {sent:?}");
    assert_eq!(first.published(), [1], "publish is sent once");
    let names = |run: &Run| -> Vec<Option<String>> {
        run.result
            .operations()
            .iter()
            .map(|op| op.name().map(str::to_owned))
            .collect()
    };
    assert_eq!(names(&first), names(&second));
    // Jobs, steps and records are named `{step}/{name}`; owner and publish waits by packet.
    // Parallel branches are named after their role, inside their round's namespace.
    let operations: Vec<String> = names(&first)
        .into_iter()
        .flatten()
        .filter(|n| n.contains('/'))
        .collect();
    let distinct: std::collections::BTreeSet<&String> = operations.iter().collect();
    assert_eq!(
        distinct.len(),
        operations.len(),
        "operation names are unique: {operations:?}"
    );
    let seqs: Vec<u32> = first.events().iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        (0..u32::try_from(seqs.len()).expect("fits")).collect::<Vec<_>>()
    );
    assert_eq!(first.events(), second.events());
}

#[tokio::test]
async fn every_role_runs_on_its_executor() {
    use pipelines_protocol::job::Executor;
    let mut h = Harness::default();
    built(&mut h);
    clean_round(&mut h, 2);

    let run = h.run(implement()).await;

    for envelope in run.envelopes() {
        let expected = match envelope.job.role.as_str() {
            "intake" | "gates" => Executor::Sandbox,
            _ => Executor::Desktop,
        };
        assert_eq!(envelope.job.executor, expected, "{}", envelope.job.role);
    }
}

#[tokio::test]
async fn lenses_see_earlier_verifications_and_fix_reports() {
    use pipelines_protocol::roles::RulingOutcome;
    let mut h = Harness::default();
    disputed_finding(&mut h, RulingOutcome::Upheld);

    let run = h.run(implement()).await;

    let RoleInput::Lens { previous, plan, .. } = run.input("round-3/lens-api-bar-raiser") else {
        panic!("lens input");
    };
    assert_eq!(previous.len(), 2);
    assert!(previous[0].starts_with("mem://round-2/verifier/"));
    assert!(previous[1].starts_with("mem://fix-2/fixer/"));
    assert!(plan.is_some());
}

#[tokio::test]
async fn a_dismissed_dispute_is_settled_and_the_next_packet_is_ready() {
    use pipelines_protocol::inputs::ItemChoice;
    use pipelines_protocol::roles::RulingOutcome;
    let mut h = Harness::default();
    disputed_finding(&mut h, RulingOutcome::Unresolved);
    h.owner_items(
        1,
        send_back(""),
        vec![ItemChoice {
            id: "r1".into(),
            choice: "dismiss".into(),
        }],
    );

    let run = h.run(implement()).await;

    let packet = run.packet(2);
    assert_eq!(packet.verdict, Verdict::Ready);
    assert_eq!(packet.details.findings[0].status, FindingStatus::Withdrawn);
    assert!(!run.sent().iter().any(|op| op.starts_with("fix-4")));
}

#[tokio::test]
async fn a_send_back_of_a_stuck_run_resumes_with_what_is_open_and_fresh_angles() {
    let mut h = Harness::default();
    built(&mut h);
    let r1 = || vec![finding("r1", "the retry drops the timeout")];
    for r in 2..=5 {
        round(&mut h, r, &pass(), r1(), &[("r1", Tier::Red)]);
        fix(&mut h, r, &format!("fix{r}"), vec![fixed("r1")]);
    }
    plan_accepted(&mut h, 2, &plan());
    round(&mut h, 6, &pass(), r1(), &[("r1", Tier::Red)]);
    h.owner(1, send_back("the timeout lives on the client"));
    fix(&mut h, 7, "fix7", vec![fixed("r1"), fixed("owner-1")]);
    clean_round(&mut h, 8);

    let run = h.run(implement()).await;

    // Stuck packets still offer to publish the change as it is.
    assert!(matches!(
        run.packet(1).on_approve[0],
        PublishAction::PushBranch { .. }
    ));
    let RoleInput::Fixer { items, angle, .. } = run.input("fix-7/fixer") else {
        panic!("fixer input");
    };
    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["r1", "owner-1"]);
    assert_eq!(angle, None, "the owner's notes start a fresh loop");
    assert_eq!(run.packet(2).verdict, Verdict::Ready);
}

#[tokio::test]
async fn tests_stuck_after_every_angle_stop_with_nothing_to_publish() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    plan_accepted(&mut h, 1, &plan());
    h.commit("build/test-writer", "tests1");
    let failing = || {
        gates(vec![gate_failure(
            Gate::TestsFailFirst,
            "test_retry_keeps_timeout",
        )])
    };
    for r in 1..=4 {
        h.job(&format!("round-{r}/gates"), GATES, &failing());
        fix(
            &mut h,
            r,
            &format!("tests{r}"),
            vec![fixed("test_retry_keeps_timeout")],
        );
    }
    plan_accepted(&mut h, 2, &plan());
    h.job("round-5/gates", GATES, &failing());

    let run = h.run(implement()).await;

    assert!(!run.sent().contains(&"build/implementer".to_owned()));
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Stopped);
    assert!(packet.headline.starts_with("Stopped: the tests are stuck"));
    assert!(packet.on_approve.is_empty());
}

#[tokio::test]
async fn drafted_issues_for_pre_existing_bugs_are_filed_only_on_approve() {
    use pipelines_protocol::roles::IssueDraft;
    let mut h = Harness::default();
    built(&mut h);
    let issue = IssueDraft {
        repo: REPO.into(),
        title: "The pool leaks a connection on cancel".into(),
        body: "Location, repro, why.".into(),
    };
    let mut verification = verdicts(&[]);
    verification.issue_drafts.push(issue.clone());
    h.job("round-2/gates", GATES, &pass());
    h.job(
        "round-2/lens-reviewer",
        FINDINGS,
        &lens(pipelines_protocol::roles::Lens::Reviewer, Vec::new()),
    );
    h.job(
        "round-2/lens-api-bar-raiser",
        FINDINGS,
        &lens(pipelines_protocol::roles::Lens::ApiBarRaiser, Vec::new()),
    );
    h.job(
        "round-2/lens-adversarial-tester",
        FINDINGS,
        &lens(
            pipelines_protocol::roles::Lens::AdversarialTester,
            Vec::new(),
        ),
    );
    h.job("round-2/verifier", VERDICTS, &verification);
    final_gates(&mut h, 2, &final_pass());

    let run = h.run(implement()).await;

    let packet = run.packet(1);
    assert_eq!(packet.details.issue_drafts, std::slice::from_ref(&issue));
    assert_eq!(packet.on_approve[2], PublishAction::FileIssue { issue });
    assert!(run.published().is_empty());
}

#[tokio::test]
async fn a_parity_gap_the_plan_leaves_is_flagged_with_an_offer_to_port() {
    use pipelines_protocol::packet::NeedsYouKind;
    let mut h = Harness::default();
    intake_issue(&mut h);
    let mut gap = plan();
    gap.parity_out_of_scope = vec!["typescript".into()];
    plan_accepted(&mut h, 1, &gap);
    tests_written(&mut h, 1);
    h.commit("build/implementer", "impl1");
    clean_round(&mut h, 2);

    let run = h.run(implement()).await;

    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::NeedsDecision);
    assert_eq!(packet.needs_you[0].id, "parity-1");
    assert_eq!(packet.needs_you[0].kind, NeedsYouKind::ParityGap);
    assert_eq!(packet.needs_you[0].choices, ["start a port run"]);
}

#[tokio::test]
async fn integration_runs_only_in_the_final_round() {
    let mut h = Harness::default();
    built(&mut h);
    clean_round(&mut h, 2);
    h.owner(1, Decision::Approve).publish(1);

    let run = h.run(implement()).await;

    for op in ["round-1/gates", "round-2/gates"] {
        let RoleInput::Gates { gates, .. } = run.input(op) else {
            panic!("gates input");
        };
        assert!(!gates.contains(&Gate::Integration), "{op}: {gates:?}");
    }
    let RoleInput::Gates { gates, .. } = run.input("round-2-final/gates") else {
        panic!("final gates input");
    };
    assert_eq!(gates, [Gate::Integration]);
    let RoleInput::Gates {
        gates,
        workspace,
        tests_commit,
        ..
    } = run.input("round-2/gates")
    else {
        panic!("gates input");
    };
    assert_eq!(
        gates.len(),
        14,
        "every gate but the final round's runs on the change"
    );
    assert_eq!(workspace.head, "impl1");
    // The fail-first gate still runs on the tests commit.
    assert_eq!(tests_commit.as_deref(), Some("tests1"));

    assert_eq!(
        run.packet(1).details.checks,
        [
            "repo-ci: passed (412/412 passed)",
            "integration: passed (38/38 passed)",
        ]
    );
}

#[tokio::test]
async fn a_failing_final_round_goes_back_to_fixing_and_runs_again_once_clean() {
    let mut h = Harness::default();
    built(&mut h);
    review(&mut h, 2, &pass(), Vec::new(), &[]);
    final_gates(
        &mut h,
        2,
        &gates(vec![gate_failure(
            Gate::Integration,
            "integration-test_retry",
        )]),
    );
    fix(&mut h, 2, "fix2", vec![fixed("integration-test_retry")]);
    clean_round(&mut h, 3);
    h.owner(1, Decision::Approve).publish(1);

    let run = h.run(implement()).await;

    let sent = run.sent();
    let at = |op: &str| sent.iter().position(|s| s == op).expect(op);
    assert!(at("round-2-final/gates") < at("fix-2/fixer"));
    assert!(at("fix-2/fixer") < at("round-3/gates"));
    assert!(at("round-3/verifier") < at("round-3-final/gates"));
    let RoleInput::Fixer { items, .. } = run.input("fix-2/fixer") else {
        panic!("fixer input");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "integration-test_retry");
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Ready);
    assert_eq!(
        run.packets().len(),
        1,
        "no packet before the final round is clean"
    );
}
