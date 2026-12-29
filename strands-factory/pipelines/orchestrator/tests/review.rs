//! Review (own), Review (others) and Port, against the local durable runner.

#![expect(clippy::expect_used)] // reason: test assertions

mod common;

use aws_durable_execution_sdk::test_util::CallbackReply;
use common::*;
use pipelines_orchestrator::RunOutcome;
use pipelines_protocol::gates::Gate;
use pipelines_protocol::inputs::{Decision, Pipeline, PortInput, RoleInput, StartRun};
use pipelines_protocol::job::Executor;
use pipelines_protocol::packet::{NeedsYouKind, PublishAction, Verdict};
use pipelines_protocol::roles::{
    FailingCheck, Intake, Lens, PortValidation, PushTarget, ReviewThread, Tier,
};

fn own_pr() -> Intake {
    Intake {
        threads: vec![ReviewThread {
            comment_id: 901,
            summary: "Use the shared helper".into(),
        }],
        failing_checks: vec![FailingCheck {
            name: "lint".into(),
            summary: "ruff E501".into(),
        }],
        push: PushTarget {
            repo: "owner/harness-sdk".into(),
            branch: "feature".into(),
        },
        ..intake("pr1")
    }
}

fn review_own() -> StartRun {
    request(Pipeline::ReviewOwn, 34, Some("also update the docs"))
}

#[tokio::test]
async fn review_own_fixes_threads_ci_and_notes_then_pushes_replies_and_watches_the_pr() {
    let mut h = Harness::default();
    h.job("intake/intake", INTAKE, &own_pr());
    clean_round(&mut h, 1);
    fix(
        &mut h,
        1,
        "own2",
        vec![fixed("thread-901"), fixed("ci-lint"), fixed("owner-0")],
    );
    clean_round(&mut h, 2);
    h.owner(1, Decision::Approve).publish(1);

    let run = h.run(review_own()).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Approved { published: 2 }))
    );
    assert!(
        !run.sent()
            .iter()
            .any(|op| op.contains("planner") || op.starts_with("build/"))
    );
    let RoleInput::Gates {
        gates,
        plan,
        tests_commit,
        workspace,
    } = run.input("round-1/gates")
    else {
        panic!("gates input");
    };
    assert_eq!(workspace.head, "pr1");
    assert_eq!(plan, None);
    assert_eq!(tests_commit, None);
    assert!(!gates.contains(&Gate::ChangeMap) && !gates.contains(&Gate::TestsFailFirst));
    assert!(gates.contains(&Gate::RepoCi) && gates.contains(&Gate::Mutation));
    let RoleInput::Fixer { items, .. } = run.input("fix-1/fixer") else {
        panic!("fixer input");
    };
    let items: Vec<(&str, &str)> = items
        .iter()
        .map(|i| (i.id.as_str(), i.source.as_str()))
        .collect();
    assert_eq!(
        items,
        [
            ("thread-901", "review-thread"),
            ("ci-lint", "ci"),
            ("owner-0", "owner")
        ]
    );
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::Ready);
    assert_eq!(
        packet.on_approve,
        [
            PublishAction::PushBranch {
                repo: "owner/harness-sdk".into(),
                branch: "feature".into(),
                commit: "own2".into()
            },
            PublishAction::ReplyToThread {
                repo: REPO.into(),
                number: 34,
                comment_id: 901,
                body: "Fixed in own2; `test_thread-901` covers it.".into()
            },
        ]
    );
    assert_eq!(run.published(), [1]);
}

#[tokio::test]
async fn review_own_puts_a_disputed_review_thread_to_the_owner_and_approve_posts_the_reply() {
    let mut h = Harness::default();
    h.job(
        "intake/intake",
        INTAKE,
        &Intake {
            failing_checks: Vec::new(),
            ..own_pr()
        },
    );
    clean_round(&mut h, 1);
    fix(
        &mut h,
        1,
        "own2",
        vec![disputed("thread-901"), fixed("owner-0")],
    );
    clean_round(&mut h, 2);
    h.owner(1, Decision::Approve).publish(1);

    let run = h.run(review_own()).await;

    assert!(!run.sent().iter().any(|op| op.starts_with("dispute-")));
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::NeedsDecision);
    assert_eq!(packet.needs_you[0].kind, NeedsYouKind::Dispute);
    assert_eq!(packet.needs_you[0].id, "thread-901");
    assert!(packet.on_approve.contains(&PublishAction::ReplyToThread {
        repo: REPO.into(),
        number: 34,
        comment_id: 901,
        body: "thread-901 is out of scope".into()
    }));
}

#[tokio::test]
async fn review_others_drafts_one_review_and_redrafts_with_the_owners_notes() {
    let mut h = Harness::default();
    h.job("intake/intake", INTAKE, &intake("theirs"));
    lenses(
        &mut h,
        1,
        vec![
            finding("r1", "the retry drops the timeout"),
            finding("w1", "a name could be clearer"),
        ],
        &[("r1", Tier::Red), ("w1", Tier::White)],
    );
    h.job(
        "review-draft-1/review-drafter",
        REVIEW_DRAFT,
        &draft("first"),
    );
    h.owner(1, send_back("be more concise"));
    h.job(
        "review-draft-2/review-drafter",
        REVIEW_DRAFT,
        &draft("second"),
    );
    h.owner(2, Decision::Approve).publish(2);

    let run = h.run(request(Pipeline::ReviewOthers, 56, None)).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Approved { published: 1 }))
    );
    assert!(
        !run.sent()
            .iter()
            .any(|op| op.ends_with("/gates") || op.contains("fixer"))
    );
    let drafter = run
        .envelopes()
        .into_iter()
        .find(|e| e.job.role == "review-drafter")
        .expect("drafter");
    assert_eq!(drafter.job.executor, Executor::Desktop);
    let RoleInput::ReviewDrafter {
        notes,
        reports,
        verification,
        ..
    } = run.input("review-draft-2/review-drafter")
    else {
        panic!("drafter input");
    };
    assert_eq!(notes.as_deref(), Some("be more concise"));
    assert_eq!(reports.len(), 3);
    assert!(verification.starts_with("mem://round-1/verifier/"));
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::ReviewReady);
    assert_eq!(
        packet.headline,
        "Review ready: request changes with 1 🔴 and 0 🟡 (#56)"
    );
    assert_eq!(packet.details.findings.len(), 2);
    let packet = run.packet(2);
    assert_eq!(packet.details.review, Some(draft("second")));
    assert_eq!(
        packet.on_approve,
        [PublishAction::PostReview {
            repo: REPO.into(),
            number: 56,
            commit_id: "theirs".into(),
            review: draft("second")
        }]
    );
    assert_eq!(run.published(), [2]);
}

fn port_intake() -> Intake {
    Intake {
        port: Some(PortInput {
            source_language: "python".into(),
            target_language: "rust".into(),
            source_paths: vec!["src/retry.py".into()],
        }),
        ..intake(BASE)
    }
}

fn validation(
    passed: bool,
    findings: Vec<pipelines_protocol::roles::Finding>,
    risks: &[&str],
) -> PortValidation {
    PortValidation {
        passed,
        matrix: Vec::new(),
        sensitive_surface: risks.iter().map(|&r| r.to_owned()).collect(),
        findings,
        runs: Vec::new(),
    }
}

#[tokio::test]
async fn a_port_plans_for_its_target_validates_alongside_the_lenses_and_flags_new_surface() {
    let mut h = Harness::default();
    h.job("intake/intake", INTAKE, &port_intake());
    plan_accepted(&mut h, 1, &plan());
    tests_written(&mut h, 1);
    h.commit("build/implementer", "impl1");
    clean_round(&mut h, 2);
    h.job(
        "round-2/port-validator",
        PORT_VALIDATION,
        &validation(
            false,
            vec![finding("p1", "the retry loses its jitter")],
            &[],
        ),
    );
    fix(&mut h, 2, "fix2", vec![fixed("p1")]);
    clean_round(&mut h, 3);
    h.job(
        "round-3/port-validator",
        PORT_VALIDATION,
        &validation(true, Vec::new(), &["spawns a subprocess"]),
    );
    h.owner(1, Decision::Approve).publish(1);

    let run = h.run(request(Pipeline::Port, 45, None)).await;

    let RoleInput::Planner { port_target, .. } = run.input("plan-1/planner") else {
        panic!("planner input");
    };
    assert_eq!(port_target.as_deref(), Some("rust"));
    let RoleInput::Implementer { port, .. } = run.input("build/implementer") else {
        panic!("implementer input");
    };
    assert_eq!(port, port_intake().port);
    let RoleInput::PortValidator { implementation, .. } = run.input("round-2/port-validator")
    else {
        panic!("validator input");
    };
    assert!(
        implementation
            .expect("the implementer's report")
            .starts_with("mem://build/implementer/"),
        "the validator judges the implementer's deviations"
    );
    let RoleInput::Fixer { items, .. } = run.input("fix-2/fixer") else {
        panic!("fixer input");
    };
    assert_eq!(
        (items[0].id.as_str(), items[0].source.as_str()),
        ("p1", "port-validator")
    );
    let packet = run.packet(1);
    assert_eq!(packet.verdict, Verdict::NeedsDecision);
    assert_eq!(packet.needs_you[0].kind, NeedsYouKind::UnverifiedRisk);
    assert_eq!(packet.needs_you[0].summary, "spawns a subprocess");
    let PublishAction::OpenPullRequest { title, body, .. } = &packet.on_approve[1] else {
        panic!("a PR");
    };
    assert_eq!(title, "Retries drop the request timeout (rust port)");
    assert!(body.contains("Ports #45 to rust."));
    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Approved { published: 2 }))
    );
}

#[tokio::test]
async fn a_port_dispute_goes_to_the_port_validator() {
    use pipelines_protocol::roles::RulingOutcome;
    let mut h = Harness::default();
    h.job("intake/intake", INTAKE, &port_intake());
    plan_accepted(&mut h, 1, &plan());
    tests_written(&mut h, 1);
    h.commit("build/implementer", "impl1");
    let failing = || {
        validation(
            false,
            vec![finding("p1", "the retry loses its jitter")],
            &[],
        )
    };
    clean_round(&mut h, 2);
    h.job("round-2/port-validator", PORT_VALIDATION, &failing());
    fix(&mut h, 2, "fix2", vec![disputed("p1")]);
    h.job(
        "dispute-2-1/port-validator",
        RULING,
        &ruling("p1", RulingOutcome::Withdrawn),
    );
    clean_round(&mut h, 3);
    h.job("round-3/port-validator", PORT_VALIDATION, &failing());

    let run = h.run(request(Pipeline::Port, 45, None)).await;

    assert!(
        run.sent()
            .contains(&"dispute-2-1/port-validator".to_owned())
    );
    assert_eq!(run.packet(1).verdict, Verdict::Ready);
}

#[tokio::test]
async fn a_port_without_a_target_or_a_source_fails_before_any_agent_runs() {
    let mut request_without_target = request(Pipeline::Port, 45, None);
    request_without_target.port_target = None;
    let run = Harness::default().run(request_without_target).await;
    assert_eq!(
        run.outcome(),
        Some(Err("a port run needs port_target".into()))
    );
    assert!(run.sent().is_empty());

    let mut h = Harness::default();
    h.job("intake/intake", INTAKE, &intake(BASE));
    let run = h.run(request(Pipeline::Port, 45, None)).await;
    assert_eq!(
        run.outcome(),
        Some(Err("intake resolved no port source".into()))
    );
    assert_eq!(run.sent(), ["intake/intake"]);
}

#[tokio::test]
async fn role_outputs_larger_than_a_checkpoint_stay_out_of_the_checkpoints() {
    let mut h = Harness::default();
    built(&mut h);
    let mut huge = finding("r1", "the retry drops the timeout");
    huge.explanation = "x".repeat(2 * 1024 * 1024);
    h.job("round-2/gates", GATES, &pass());
    h.job(
        "round-2/lens-reviewer",
        FINDINGS,
        &lens(Lens::Reviewer, vec![huge]),
    );
    h.job(
        "round-2/lens-api-bar-raiser",
        FINDINGS,
        &lens(Lens::ApiBarRaiser, Vec::new()),
    );
    h.job(
        "round-2/lens-adversarial-tester",
        FINDINGS,
        &lens(Lens::AdversarialTester, Vec::new()),
    );
    h.job(
        "round-2/verifier",
        VERDICTS,
        &verdicts(&[("r1", Tier::Red)]),
    );

    let run = h.run(request(Pipeline::Implement, 12, None)).await;

    assert!(!run.result.is_failure(), "{:?}", run.result.error_message());
    assert!(run.sent().contains(&"fix-2/fixer".to_owned()));
}

#[tokio::test]
async fn review_own_carries_an_unanswered_thread_to_the_next_fix() {
    let mut h = Harness::default();
    h.job("intake/intake", INTAKE, &own_pr());
    clean_round(&mut h, 1);
    fix(&mut h, 1, "own2", vec![fixed("owner-0")]);
    clean_round(&mut h, 2);
    fix(
        &mut h,
        2,
        "own3",
        vec![fixed("thread-901"), fixed("ci-lint")],
    );
    clean_round(&mut h, 3);

    let run = h.run(review_own()).await;

    let RoleInput::Fixer { items, angle, .. } = run.input("fix-2/fixer") else {
        panic!("fixer input");
    };
    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["thread-901", "ci-lint"]);
    assert_eq!(angle, None, "fewer open items is progress");
    assert_eq!(run.packet(1).verdict, Verdict::Ready);
}

#[tokio::test]
async fn a_dismissed_thread_dispute_still_posts_its_reply() {
    use pipelines_protocol::inputs::ItemChoice;
    let mut h = Harness::default();
    h.job(
        "intake/intake",
        INTAKE,
        &Intake {
            failing_checks: Vec::new(),
            ..own_pr()
        },
    );
    clean_round(&mut h, 1);
    fix(
        &mut h,
        1,
        "own2",
        vec![disputed("thread-901"), fixed("owner-0")],
    );
    clean_round(&mut h, 2);
    h.owner_items(
        1,
        send_back(""),
        vec![ItemChoice {
            id: "thread-901".into(),
            choice: "dismiss".into(),
        }],
    );

    let run = h.run(review_own()).await;

    let packet = run.packet(2);
    assert!(packet.needs_you.is_empty());
    assert!(packet.on_approve.contains(&PublishAction::ReplyToThread {
        repo: REPO.into(),
        number: 34,
        comment_id: 901,
        body: "thread-901 is out of scope".into()
    }));
}

#[tokio::test]
async fn a_redriven_run_appends_to_its_log_instead_of_overwriting_it() {
    let failed = || {
        CallbackReply::failure(aws_durable_execution_sdk::test_util::CallbackFailure::new(
            "Failed",
            "creating /mnt/workspace/gates: Operation not permitted",
        ))
    };
    let mut h = Harness::default();
    h.reply("intake/intake", failed());
    let first = h.run(review_own()).await;
    assert!(matches!(first.outcome(), Some(Err(_))));
    assert_eq!(first.kinds(), ["started", "dispatched", "failed"]);

    h.redrive().reply("intake/intake", failed());
    let second = h.run(review_own()).await;
    assert!(matches!(second.outcome(), Some(Err(_))));
    let seqs: Vec<u32> = second.events().iter().map(|e| e.seq).collect();
    assert_eq!(seqs, [0, 1, 2, 3, 4, 5]);
    assert_eq!(
        second.kinds(),
        [
            "started",
            "dispatched",
            "failed",
            "started",
            "dispatched",
            "failed"
        ]
    );
}

fn failed_job() -> CallbackReply {
    CallbackReply::failure(aws_durable_execution_sdk::test_util::CallbackFailure::new(
        "Failed",
        "the agent wrote no output",
    ))
}

/// Attempt 0 of a review of the owner's PR: intake and round 1 complete, the fixer fails.
async fn failed_at_the_fix(h: &mut Harness) -> usize {
    h.job("intake/intake", INTAKE, &own_pr());
    clean_round(h, 1);
    h.reply("fix-1/fixer", failed_job());
    let first = h.run(review_own()).await;
    assert!(matches!(first.outcome(), Some(Err(_))));
    first.sent().len()
}

fn after_the_fix(h: &mut Harness) {
    fix(
        h,
        1,
        "own2",
        vec![fixed("thread-901"), fixed("ci-lint"), fixed("owner-0")],
    );
    clean_round(h, 2);
    h.owner(1, Decision::Approve).publish(1);
}

#[tokio::test]
async fn a_redrive_reuses_every_job_an_earlier_attempt_completed_and_resumes_at_the_first_that_didnt()
 {
    let mut h = Harness::default();
    let before = failed_at_the_fix(&mut h).await;
    // Attempt 1 gets replies only from the fix on: anything sent again would wait forever.
    h.redrive();
    after_the_fix(&mut h);
    let second = h.run(review_own()).await;
    assert_eq!(
        second.outcome(),
        Some(Ok(RunOutcome::Approved { published: 2 }))
    );
    let resent = second.sent()[before..].to_vec();
    assert_eq!(
        resent.first().map(String::as_str),
        Some("fix-1/fixer"),
        "{resent:?}"
    );
    assert!(
        !resent
            .iter()
            .any(|op| op == "intake/intake" || op.starts_with("round-1/")),
        "{resent:?}"
    );
    let reused: Vec<_> = second
        .events()
        .into_iter()
        .filter(|e| e.kind == "reused")
        .collect();
    assert!(reused.len() >= 2, "{reused:?}");
    assert!(
        reused
            .iter()
            .all(|e| e.detail["from_attempt"] == 0 && e.detail["attempt"] == 1)
    );
}

#[tokio::test]
async fn a_job_whose_input_changed_runs_again_and_nothing_after_it_is_reused() {
    let mut h = Harness::default();
    let before = failed_at_the_fix(&mut h).await;
    // Round 1's recorded inputs no longer match: it, and everything after it, runs again.
    for ((_, op), done) in h.fake().done.lock().expect("lock").iter_mut() {
        if op.starts_with("round-1/") {
            done.digest = Some("0".repeat(64));
        }
    }
    h.redrive();
    clean_round(&mut h, 1);
    after_the_fix(&mut h);
    let second = h.run(review_own()).await;
    assert!(
        matches!(second.outcome(), Some(Ok(_))),
        "{:?}",
        second.outcome()
    );
    let resent = second.sent()[before..].to_vec();
    assert!(!resent.contains(&"intake/intake".to_owned()), "{resent:?}");
    assert!(
        resent.iter().any(|op| op.starts_with("round-1/")),
        "{resent:?}"
    );
    assert!(resent.contains(&"fix-1/fixer".to_owned()), "{resent:?}");
}

#[tokio::test]
async fn a_tampered_artifact_is_never_reused() {
    let mut h = Harness::default();
    let before = failed_at_the_fix(&mut h).await;
    h.tamper(INTAKE);
    h.redrive();
    h.job("intake/intake", INTAKE, &own_pr());
    clean_round(&mut h, 1);
    after_the_fix(&mut h);
    let second = h.run(review_own()).await;
    assert!(
        matches!(second.outcome(), Some(Ok(_))),
        "{:?}",
        second.outcome()
    );
    let resent = second.sent()[before..].to_vec();
    assert_eq!(
        resent.first().map(String::as_str),
        Some("intake/intake"),
        "{resent:?}"
    );
    assert!(
        !second.events().iter().any(|e| e.kind == "reused"),
        "nothing after a job that ran again is reused"
    );
}
