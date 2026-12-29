//! Plans with several units: the breakdown's critique, each unit as its own run started in
//! dependency order, the digest, and a unit's run reporting back. Against the local durable runner.

#![expect(clippy::expect_used)] // reason: test assertions

mod common;

use aws_durable_execution_sdk::test_util::CallbackReply;
use common::*;
use pipelines_orchestrator::RunOutcome;
use pipelines_orchestrator::owner::UnitReport;
use pipelines_protocol::inputs::{
    BranchRef, Decision, Origin, ParentRef, Pipeline, RoleInput, StartRun,
};
use pipelines_protocol::packet::{PublishAction, UnitStatus};
use pipelines_protocol::roles::{Critique, PlanSet};

fn implement() -> StartRun {
    StartRun {
        origin: Some(Origin::Slack {
            team: "T1".into(),
            channel: "D1".into(),
            thread_ts: Some("1798495420.345359".into()),
            session_id: "slack-T1-D1-1798495420-345359".into(),
        }),
        ..request(Pipeline::Implement, 6037, None)
    }
}

/// Three units: `a` and `b` independent, `c` building on `a`.
fn three() -> PlanSet {
    set_of(vec![
        (
            "a",
            "Support PNG images",
            Vec::new(),
            plan_on("src/images.ts"),
        ),
        (
            "b",
            "Fix tmux flicker",
            Vec::new(),
            plan_on("src/render.ts"),
        ),
        ("c", "Paste images", vec!["a"], plan_on("src/images.ts")),
    ])
}

/// Every scope of plan round `p` accepted: the breakdown and each of `units`.
fn all_accept(h: &mut Harness, p: u32, units: &[&str]) {
    critics(h, &format!("critique-{p}"), &accept(), &accept());
    for unit in units {
        critics(h, &format!("critique-{p}-{unit}"), &accept(), &accept());
    }
}

fn published(unit: &str) -> UnitReport {
    UnitReport {
        unit: unit.into(),
        status: UnitStatus::Published {
            repo: "owner/harness-sdk".into(),
            branch: format!("pipelines/{unit}"),
        },
    }
}

fn wake(h: &mut Harness, k: u32) {
    h.reply(
        &format!("epic/wake-{k}"),
        CallbackReply::success(&serde_json::Value::Null).expect("reply"),
    );
}

fn started(run: &Run) -> Vec<StartRun> {
    run.fake
        .started
        .lock()
        .expect("lock")
        .iter()
        .map(|(start, _)| start.clone())
        .collect()
}

fn unit_of(start: &StartRun) -> &ParentRef {
    start.parent.as_ref().expect("a unit run")
}

#[tokio::test]
async fn units_run_in_parallel_dependents_start_from_published_work_and_the_digest_follows() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner_set("plan-1/planner", &three());
    all_accept(&mut h, 1, &["a", "b", "c"]);
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        vec![published("a")],
        vec![published("a"), published("b"), published("c")],
    ]);

    let run = h.run(implement()).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Epic {
            published: 3,
            units: 3
        }))
    );
    // The breakdown and every unit are critiqued, all in one parallel round, and nothing is
    // implemented in the epic's own run.
    let sent = run.sent();
    for op in [
        "critique-1/plan-critic-correctness",
        "critique-1-a/plan-critic-correctness",
        "critique-1-b/plan-critic-buildability",
        "critique-1-c/plan-critic-buildability",
    ] {
        assert!(sent.contains(&op.to_owned()), "{op} in {sent:?}");
    }
    assert!(!sent.iter().any(|op| op.starts_with("build/")), "{sent:?}");
    // Replays send nothing twice.
    let unique: std::collections::BTreeSet<&String> = sent.iter().collect();
    assert_eq!(unique.len(), sent.len(), "{sent:?}");
    let RoleInput::PlanCritic { unit, .. } = run.input("critique-1-c/plan-critic-correctness")
    else {
        panic!("critic input");
    };
    assert_eq!(unit.as_deref(), Some("c"));
    let RoleInput::PlanCritic { unit, .. } = run.input("critique-1/plan-critic-correctness") else {
        panic!("critic input");
    };
    assert_eq!(unit, None);

    // a and b start at once; c waits for a, then starts from a's published branch.
    let starts = started(&run);
    let units: Vec<&str> = starts.iter().map(|s| unit_of(s).unit.as_str()).collect();
    assert_eq!(units, ["a", "b", "c"]);
    assert!(unit_of(&starts[0]).start_from.is_empty());
    assert_eq!(
        unit_of(&starts[2]).start_from,
        [BranchRef {
            repo: "owner/harness-sdk".into(),
            branch: "pipelines/a".into()
        }]
    );
    let a = unit_of(&starts[0]);
    assert_eq!(a.run_id, "run-1");
    assert_eq!(a.title, "Support PNG images");
    assert_eq!(a.plan.name, "plan-a.json");
    assert_eq!(a.plan_set.name, "plan.json");
    assert_eq!(starts[0].pipeline, Pipeline::Implement);
    assert_eq!(starts[0].dedup_key, "run-1/a");
    assert_eq!(starts[0].trigger, "epic:run-1");
    assert!(starts[0].run_id.starts_with("u-"));

    assert_digests(&run, &starts);
    // One plan-ready for the whole breakdown and one finished for the whole epic; the units
    // report to the epic, not to the owner.
    assert_eq!(run.notices(), ["plan_ready", "finished"]);
    assert_eq!(run.notice_facts(0)["units"], 3);
    assert_eq!(run.notice_facts(1)["published"], 3);
    assert_eq!(run.notice_facts(1)["units"], 3);
    // Each unit run carries the epic's origin, so its own needs-you notices go back there.
    assert!(starts.iter().all(|s| s.origin == implement().origin));
}

/// The digests of the three-unit epic: c waiting, then running, then everything published, and
/// each wake armed with the reports the epic already saw.
fn assert_digests(run: &Run, starts: &[StartRun]) {
    // The digest: c waiting, then running, then everything published.
    let digests = run.fake.digests.lock().expect("lock").clone();
    let statuses: Vec<Vec<UnitStatus>> = digests
        .iter()
        .map(|d| d.units.iter().map(|u| u.status.clone()).collect())
        .collect();
    assert_eq!(
        statuses[0],
        [
            UnitStatus::Running,
            UnitStatus::Running,
            UnitStatus::Waiting
        ]
    );
    assert_eq!(statuses[1][2], UnitStatus::Running);
    assert!(
        statuses[2]
            .iter()
            .all(|s| matches!(s, UnitStatus::Published { .. }))
    );
    assert_eq!(
        digests.iter().map(|d| d.version).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(
        digests[0].headline,
        "3 units: 0 published, 2 running, 1 waiting"
    );
    assert_eq!(digests[2].headline, "3 units: 3 published");
    assert_eq!(digests[0].units[2].run_id, None);
    assert_eq!(
        digests[1].units[2].run_id.as_deref(),
        Some(starts[2].run_id.as_str())
    );
    // Each wake is armed with the reports the epic already saw.
    let armed: Vec<usize> = run
        .fake
        .armed
        .lock()
        .expect("lock")
        .iter()
        .map(|(_, k)| *k)
        .collect();
    assert_eq!(armed, [0, 1]);
}

#[tokio::test]
async fn a_unit_that_fails_blocks_its_dependents_but_not_its_siblings() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner_set("plan-1/planner", &three());
    all_accept(&mut h, 1, &["a", "b", "c"]);
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        vec![UnitReport {
            unit: "a".into(),
            status: UnitStatus::Discarded,
        }],
        vec![
            UnitReport {
                unit: "a".into(),
                status: UnitStatus::Discarded,
            },
            published("b"),
        ],
    ]);

    let run = h.run(implement()).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Epic {
            published: 1,
            units: 3
        }))
    );
    let starts = started(&run);
    assert_eq!(starts.len(), 2, "c never starts");
    let digests = run.fake.digests.lock().expect("lock").clone();
    let last = digests.last().expect("a digest");
    assert_eq!(last.units[0].status, UnitStatus::Discarded);
    assert!(matches!(last.units[1].status, UnitStatus::Published { .. }));
    assert_eq!(
        last.units[2].status,
        UnitStatus::Blocked {
            reason: "a was not published".into()
        }
    );
    // b kept running while c was blocked.
    assert_eq!(digests[1].units[1].status, UnitStatus::Running);
}

#[tokio::test]
async fn a_wake_that_times_out_reads_the_reports_again() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner_set(
        "plan-1/planner",
        &set_of(vec![
            ("a", "A", Vec::new(), plan_on("a.py")),
            ("b", "B", Vec::new(), plan_on("b.py")),
        ]),
    );
    all_accept(&mut h, 1, &["a", "b"]);
    h.reply("epic/wake-1", CallbackReply::timeout());
    h.reports(vec![vec![published("a"), published("b")]]);

    let run = h.run(implement()).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Epic {
            published: 2,
            units: 2
        }))
    );
}

fn uncovered() -> Critique {
    let mut critique = revise("r-6 (Gemini voice) maps to no unit", true);
    critique.objections[0].section = "breakdown".into();
    critique
}

#[tokio::test]
async fn a_breakdown_revision_re_critiques_the_breakdown_and_only_changed_units() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    let set = set_of(vec![
        ("a", "A", Vec::new(), plan_on("a.py")),
        ("b", "B", Vec::new(), plan_on("b.py")),
    ]);
    h.planner_set("plan-1/planner", &set);
    critics(&mut h, "critique-1", &uncovered(), &accept());
    critics(&mut h, "critique-1-a", &accept(), &accept());
    critics(&mut h, "critique-1-b", &accept(), &accept());
    // In dialogue the correctness critic keeps its objection.
    critics(&mut h, "dialogue-1", &uncovered(), &accept());
    // The revision adds a third unit; a and b are unchanged.
    let mut revised = set.clone();
    revised.units.push(
        set_of(vec![(
            "voice",
            "Gemini voice",
            Vec::new(),
            plan_on("voice.py"),
        )])
        .units
        .remove(0),
    );
    revised.breakdown = three_requirements(&revised);
    h.planner_set("plan-2/planner", &revised);
    critics(&mut h, "critique-2", &accept(), &accept());
    critics(&mut h, "critique-2-voice", &accept(), &accept());
    wake(&mut h, 1);
    h.reports(vec![vec![
        published("a"),
        published("b"),
        published("voice"),
    ]]);

    let run = h.run(implement()).await;

    assert!(matches!(
        run.outcome(),
        Some(Ok(RunOutcome::Epic { units: 3, .. }))
    ));
    let ops = run.sent();
    assert!(ops.contains(&"dialogue-1/plan-critic-correctness".to_owned()));
    assert!(
        !ops.iter().any(|op| op.starts_with("dialogue-1-")),
        "only the objected scope has dialogue: {ops:?}"
    );
    assert!(
        !ops.iter()
            .any(|op| op.starts_with("critique-2-a/") || op.starts_with("critique-2-b/")),
        "accepted, unchanged units aren't critiqued again: {ops:?}"
    );
    let RoleInput::Planner {
        revision: Some(revision),
        ..
    } = run.input("plan-2/planner")
    else {
        panic!("a revision");
    };
    assert_eq!(
        revision.critiques.len(),
        2,
        "the breakdown's final critiques"
    );
    assert!(
        revision
            .critiques
            .iter()
            .all(|c| c.starts_with("mem://dialogue-1/"))
    );
}

fn three_requirements(set: &PlanSet) -> pipelines_protocol::roles::Breakdown {
    set_of(
        set.units
            .iter()
            .map(|u| (u.id.as_str(), u.title.as_str(), Vec::new(), u.plan.clone()))
            .collect(),
    )
    .breakdown
}

#[tokio::test]
async fn overlapping_independent_units_fail_the_plan_check() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner_set(
        "plan-1/planner",
        &set_of(vec![
            ("a", "A", Vec::new(), plan_on("same.py")),
            ("b", "B", Vec::new(), plan_on("same.py")),
        ]),
    );

    let run = h.run(implement()).await;

    let error = run
        .outcome()
        .expect("ended")
        .expect_err("the plan check fails");
    assert!(error.contains("both change same.py"), "{error}");
}

#[tokio::test]
async fn thirty_units_fan_out_within_the_checkpoint_limits() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    let ids: Vec<String> = (1..=30).map(|n| format!("unit-{n}")).collect();
    let set = set_of(
        ids.iter()
            .map(|id| {
                (
                    id.as_str(),
                    "A unit of the release",
                    Vec::new(),
                    plan_on(&format!("src/{id}.ts")),
                )
            })
            .collect(),
    );
    h.planner_set("plan-1/planner", &set);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    all_accept(&mut h, 1, &refs);
    wake(&mut h, 1);
    h.reports(vec![ids.iter().map(|id| published(id)).collect()]);

    let run = h.run(implement()).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Epic {
            published: 30,
            units: 30
        }))
    );
    assert_eq!(started(&run).len(), 30);
    let sizes: Vec<usize> = run
        .result
        .operations()
        .iter()
        .filter_map(|op| op.result().map(str::len))
        .collect();
    let largest = sizes.iter().max().copied().unwrap_or_default();
    let total: usize = sizes.iter().sum();
    assert!(largest < 256 * 1024, "largest checkpoint {largest} bytes");
    assert!(total < 4 * 1024 * 1024, "all checkpoints {total} bytes");
}

/// A unit run: its plan comes from the epic, so it starts at the tests.
fn unit_request(h: &mut Harness, unit: &str) -> StartRun {
    let plan = h.store("epic", &format!("plan-{unit}.json"), &plan());
    let set = h.store("epic", "plan.json", &one_unit(plan_on("src/images.ts")));
    StartRun {
        run_id: "u-1".into(),
        trigger: "epic:run-0".into(),
        dedup_key: format!("run-0/{unit}"),
        parent: Some(ParentRef {
            run_id: "run-0".into(),
            unit: unit.into(),
            title: "Support PNG images".into(),
            plan,
            plan_set: set,
            start_from: vec![BranchRef {
                repo: "owner/harness-sdk".into(),
                branch: "pipelines/u-0".into(),
            }],
        }),
        ..implement()
    }
}

#[tokio::test]
async fn a_unit_run_skips_planning_threads_its_packet_and_reports_its_publish() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    tests_written(&mut h, 1);
    h.commit("build/implementer", "impl1");
    clean_round(&mut h, 2);
    h.owner(1, Decision::Approve).publish(1);

    let request = unit_request(&mut h, "png");
    let run = h.run(request).await;

    assert_eq!(
        run.outcome(),
        Some(Ok(RunOutcome::Approved { published: 2 }))
    );
    let sent = run.sent();
    assert_eq!(sent[0], "intake/intake");
    assert_eq!(sent[1], "build/test-writer");
    let RoleInput::Intake { start_from, .. } = run.input("intake/intake") else {
        panic!("intake input");
    };
    assert_eq!(start_from[0].branch, "pipelines/u-0");
    let RoleInput::TestWriter { plan, .. } = run.input("build/test-writer") else {
        panic!("test-writer input");
    };
    assert!(
        plan.starts_with("mem://epic/") && plan.ends_with("/plan-png.json"),
        "{plan}"
    );
    let packet = run.packet(1);
    assert_eq!(packet.thread.as_deref(), Some("run-0"));
    let Some(PublishAction::OpenPullRequest { title, body, .. }) = packet.on_approve.get(1) else {
        panic!("a PR: {:?}", packet.on_approve);
    };
    assert_eq!(title, "Support PNG images");
    assert!(body.contains("Part of #6037 (png)."), "{body}");
    assert!(!body.contains("Resolves"), "{body}");
    let reported = run.fake.reported.lock().expect("lock").clone();
    assert_eq!(
        reported,
        [(
            "run-0".to_owned(),
            UnitReport {
                unit: "png".into(),
                status: UnitStatus::Published {
                    repo: "owner/harness-sdk".into(),
                    branch: "fix-12".into()
                }
            }
        )]
    );
    assert_eq!(*run.fake.woken.lock().expect("lock"), ["run-0"]);
    // A unit publishes on its own but never tells the owner it finished: the epic does, once.
    assert!(run.notices().is_empty(), "{:?}", run.notices());
}

#[tokio::test]
async fn a_unit_run_reports_a_discard_and_a_failure() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    tests_written(&mut h, 1);
    h.commit("build/implementer", "impl1");
    clean_round(&mut h, 2);
    h.owner(1, Decision::Discard);
    let request = unit_request(&mut h, "png");
    let run = h.run(request).await;
    assert_eq!(run.outcome(), Some(Ok(RunOutcome::Discarded)));
    assert_eq!(
        run.fake.reported.lock().expect("lock")[0].1.status,
        UnitStatus::Discarded
    );

    let mut h = Harness::default();
    h.reply(
        "intake/intake",
        CallbackReply::failure(aws_durable_execution_sdk::test_util::CallbackFailure::new(
            "Conflict",
            "owner/harness-sdk:pipelines/u-0 conflicts",
        )),
    );
    let request = unit_request(&mut h, "png");
    let run = h.run(request).await;
    assert!(matches!(run.outcome(), Some(Err(_))));
    let status = run.fake.reported.lock().expect("lock")[0].1.status.clone();
    assert!(
        matches!(&status, UnitStatus::Failed { reason } if reason.contains("conflicts")),
        "{status:?}"
    );
    assert_eq!(*run.fake.woken.lock().expect("lock"), ["run-0"]);
}

#[tokio::test]
async fn a_redriven_epic_reuses_its_planning_and_carries_on_with_its_units() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner_set("plan-1/planner", &three());
    all_accept(&mut h, 1, &["a", "b", "c"]);
    wake(&mut h, 1);
    h.reply(
        "epic/wake-2",
        CallbackReply::failure(aws_durable_execution_sdk::test_util::CallbackFailure::new(
            "Failed",
            "the epic's execution was stopped",
        )),
    );
    h.reports(vec![vec![published("a")]]);
    let first = h.run(implement()).await;
    assert!(
        matches!(first.outcome(), Some(Err(_))),
        "{:?}",
        first.outcome()
    );
    let before = first.sent().len();
    let started_before = started(&first).len();
    assert!(started_before >= 2, "a and b started before the stop");

    // Attempt 1: no planner or critic replies; only the units' reports.
    h.redrive();
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        vec![published("a")],
        vec![published("a"), published("b"), published("c")],
    ]);
    let second = h.run(implement()).await;
    assert_eq!(
        second.outcome(),
        Some(Ok(RunOutcome::Epic {
            published: 3,
            units: 3
        }))
    );
    let resent = second.sent()[before..].to_vec();
    assert!(
        resent.is_empty(),
        "planning is reused, not sent again: {resent:?}"
    );
    assert!(
        second
            .events()
            .iter()
            .any(|e| e.kind == "reused" && e.job.as_deref() == Some("plan-1/planner"))
    );
    // Unit runs are started by run id, so starting a started unit again is a no-op.
    let units: Vec<String> = started(&second)
        .iter()
        .map(|s| unit_of(s).unit.clone())
        .collect();
    assert!(units.contains(&"c".to_owned()), "{units:?}");
}
