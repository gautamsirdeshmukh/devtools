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

// ---------------------------------------------------------------------------------------------
// Units that start before the whole plan set is accepted

const FLICKER: &str = "b's flicker test passes on base";

/// `three()` with b's plan revised: a new risk, the same scope.
fn three_b_fixed() -> PlanSet {
    let mut set = three();
    set.units[1]
        .plan
        .risks
        .push("tmux 3.2 redraws twice".into());
    set
}

/// Plan round 1 of `three()`: the breakdown, a and c accepted; b revised, in dialogue too.
fn b_revised(h: &mut Harness) {
    h.planner_set("plan-1/planner", &three());
    critics(h, "critique-1", &accept(), &accept());
    critics(h, "critique-1-a", &accept(), &accept());
    critics(h, "critique-1-b", &revise(FLICKER, true), &accept());
    critics(h, "critique-1-c", &accept(), &accept());
    critics(h, "dialogue-1-b", &revise(FLICKER, true), &accept());
}

/// A breakdown objection, with evidence, that names `units`.
fn naming(units: &[&str]) -> Critique {
    let mut critique = revise("a and b both rebuild the image cache", true);
    critique.objections[0].section = "breakdown".into();
    critique.objections[0].units = units.iter().map(|u| (*u).to_owned()).collect();
    critique
}

fn position(run: &Run, kind: &str, job: Option<&str>, unit: Option<&str>) -> usize {
    run.events()
        .iter()
        .position(|e| {
            e.kind == kind
                && (job.is_none() || e.job.as_deref() == job)
                && unit.is_none_or(|u| e.detail["unit"] == u)
        })
        .unwrap_or_else(|| panic!("no {kind} {job:?} {unit:?}: {:?}", run.kinds()))
}

fn planner_notes(run: &Run, op: &str) -> String {
    let RoleInput::Planner { notes, .. } = run.input(op) else {
        panic!("planner input");
    };
    notes.unwrap_or_default()
}

#[tokio::test]
async fn a_unit_starts_once_its_own_plan_is_accepted_while_the_rest_revise() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    b_revised(&mut h);
    h.planner_set("plan-2/planner", &three_b_fixed());
    critics(&mut h, "critique-2", &accept(), &accept());
    critics(&mut h, "critique-2-b", &accept(), &accept());
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        Vec::new(),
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
    // a starts after round 1, before b's revision is even planned; c waits for a's publish.
    let starts = started(&run);
    let units: Vec<&str> = starts.iter().map(|s| unit_of(s).unit.as_str()).collect();
    assert_eq!(units, ["a", "b", "c"]);
    assert!(
        position(&run, "unit_started", None, Some("a"))
            < position(&run, "dispatched", Some("plan-2/planner"), None)
    );
    let early = &run.events()[position(&run, "early_start", Some("plan-1"), None)];
    assert_eq!(early.detail["units"], serde_json::json!(["a"]));
    // Each unit starts from the plan set it was accepted in.
    assert!(
        unit_of(&starts[0])
            .plan_set
            .uri
            .starts_with("mem://plan-1/")
    );
    assert!(
        unit_of(&starts[1])
            .plan_set
            .uri
            .starts_with("mem://plan-2/")
    );
    // The planner is told a runs, and keeps it.
    assert!(
        planner_notes(&run, "plan-2/planner")
            .contains("Already running from their accepted plans: a."),
        "{}",
        planner_notes(&run, "plan-2/planner")
    );
    assert!(planner_notes(&run, "plan-1/planner").is_empty());
    // The digest is posted as a starts, so its packets have a thread, and is then kept up to date.
    let digests = run.fake.digests.lock().expect("lock").clone();
    assert_eq!(
        digests.iter().map(|d| d.version).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert_eq!(
        digests[0]
            .units
            .iter()
            .map(|u| u.status.clone())
            .collect::<Vec<_>>(),
        [
            UnitStatus::Running,
            UnitStatus::Waiting,
            UnitStatus::Waiting
        ]
    );
    assert_eq!(
        digests[0].headline,
        "3 units: 0 published, 1 running, 2 waiting"
    );
    // Accepted, unchanged units aren't critiqued again.
    assert!(!run.sent().iter().any(|op| op.starts_with("critique-2-a/")));
    assert_eq!(run.notices(), ["plan_ready", "finished"]);
}

#[tokio::test]
async fn a_breakdown_objection_naming_a_unit_holds_it_back() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner_set("plan-1/planner", &three());
    critics(&mut h, "critique-1", &naming(&["b"]), &accept());
    for unit in ["a", "b", "c"] {
        critics(&mut h, &format!("critique-1-{unit}"), &accept(), &accept());
    }
    critics(&mut h, "dialogue-1", &naming(&["b"]), &accept());
    // The revision answers the breakdown objection; every unit's plan is unchanged.
    h.planner_set("plan-2/planner", &three());
    critics(&mut h, "critique-2", &accept(), &accept());
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        Vec::new(),
        vec![published("a")],
        vec![published("a"), published("b"), published("c")],
    ]);

    let run = h.run(implement()).await;

    assert!(matches!(
        run.outcome(),
        Some(Ok(RunOutcome::Epic { published: 3, .. }))
    ));
    // b's own plan was accepted in round 1, but the breakdown objection named it: only a
    // started early, and b started once the breakdown was accepted.
    let early = &run.events()[position(&run, "early_start", Some("plan-1"), None)];
    assert_eq!(early.detail["units"], serde_json::json!(["a"]));
    assert!(
        position(&run, "unit_started", None, Some("b"))
            > position(
                &run,
                "completed",
                Some("critique-2/plan-critic-buildability"),
                None
            )
    );
    assert!(!run.sent().iter().any(|op| op.starts_with("critique-2-b/")));
    let starts = started(&run);
    assert!(
        unit_of(&starts[1])
            .plan_set
            .uri
            .starts_with("mem://plan-2/")
    );
}

#[tokio::test]
async fn a_unit_with_a_design_question_does_not_start_early() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    let mut set = three();
    set.units[0]
        .plan
        .open_questions
        .push(pipelines_protocol::roles::OpenQuestion {
            question: "Which image formats besides PNG?".into(),
            blocks_design: true,
            recommendation: "PNG only".into(),
            face: Some(face(FORMATS, "PNG only")),
        });
    h.planner_set("plan-1/planner", &set);
    critics(&mut h, "critique-1", &accept(), &accept());
    critics(&mut h, "critique-1-a", &accept(), &accept());
    critics(&mut h, "critique-1-b", &revise(FLICKER, true), &accept());
    critics(&mut h, "critique-1-c", &accept(), &accept());
    critics(&mut h, "dialogue-1-b", &revise(FLICKER, true), &accept());

    // The run waits for plan-2's planner.
    let run = h.run(implement()).await;

    assert_eq!(run.outcome(), None);
    assert!(started(&run).is_empty());
    assert!(run.fake.digests.lock().expect("lock").is_empty());
}

#[tokio::test]
async fn a_revision_that_changes_a_started_unit_goes_to_the_owner() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    b_revised(&mut h);
    // The revision also moves a to another file, though a is already running.
    let mut moved = three_b_fixed();
    moved.units[0].plan = plan_on("src/images-v2.ts");
    moved.units[0].depends_on = vec!["b".into()];
    h.planner_set("plan-2/planner", &moved);
    h.owner_items(
        1,
        send_back("a stays as it is"),
        vec![pipelines_protocol::inputs::ItemChoice {
            id: "started-1".into(),
            choice: "keep it as started; move the change to a new unit".into(),
        }],
    );
    // The next revision restores a.
    h.planner_set("plan-3/planner", &three_b_fixed());
    all_accept(&mut h, 3, &["a", "b", "c"]);
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        Vec::new(),
        vec![published("a")],
        vec![published("a"), published("b"), published("c")],
    ]);

    let run = h.run(implement()).await;

    assert!(matches!(
        run.outcome(),
        Some(Ok(RunOutcome::Epic { published: 3, .. }))
    ));
    // The changed plan set goes to the owner, not to the critics.
    let packet = run.packet(1);
    assert_eq!(
        packet.verdict,
        pipelines_protocol::packet::Verdict::NeedsDecision
    );
    assert_eq!(
        packet.headline,
        "Needs your call: the revised plan changes a running unit (#6037)"
    );
    assert_eq!(packet.needs_you.len(), 1);
    assert_eq!(
        packet.needs_you[0].summary,
        "a: the revision changes its dependencies and its change map"
    );
    assert!(packet.on_approve.is_empty());
    assert!(!run.sent().iter().any(|op| op.starts_with("critique-2")));
    assert!(run.kinds().contains(&"started_changed".to_owned()));
    // The send-back revises that plan set, with the owner's choice and the running unit.
    let RoleInput::Planner {
        revision: Some(revision),
        notes,
        ..
    } = run.input("plan-3/planner")
    else {
        panic!("a revision");
    };
    assert!(
        revision.plan.starts_with("mem://plan-2/"),
        "{}",
        revision.plan
    );
    let notes = notes.unwrap_or_default();
    for part in [
        "a stays as it is",
        "keep it as started; move the change to a new unit",
        "Already running from their accepted plans: a.",
    ] {
        assert!(notes.contains(part), "{part} in {notes}");
    }
    // a never starts twice, and still runs from the plan it started with.
    let starts = started(&run);
    let units: Vec<&str> = starts.iter().map(|s| unit_of(s).unit.as_str()).collect();
    assert_eq!(units, ["a", "b", "c"]);
    assert!(
        unit_of(&starts[0])
            .plan_set
            .uri
            .starts_with("mem://plan-1/")
    );
    assert!(run.notices().contains(&"needs_you".to_owned()));
}

fn epic_steps(run: &Run) -> Vec<String> {
    run.result
        .operations()
        .iter()
        .filter_map(|op| op.name())
        .filter(|name| name.starts_with("epic/"))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn early_starts_replay_the_same_way_and_survive_a_redrive() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    b_revised(&mut h);
    h.reply(
        "plan-2/planner",
        CallbackReply::failure(aws_durable_execution_sdk::test_util::CallbackFailure::new(
            "Failed",
            "the worker lost the job",
        )),
    );
    let first = h.run(implement()).await;
    assert!(
        matches!(first.outcome(), Some(Err(_))),
        "{:?}",
        first.outcome()
    );
    // Replayed across every invocation, an early start is the same steps in the same order.
    assert!(first.result.invocation_count() > 1);
    assert_eq!(
        epic_steps(&first),
        [
            "epic/start-a",
            "epic/early-overview-1",
            "epic/early-digest-1"
        ]
    );
    let a = started(&first)[0].run_id.clone();
    let (sent, reads) = (
        first.sent().len(),
        *first.fake.report_reads.lock().expect("lock"),
    );

    // Attempt 1 reuses round 1 and replays the early start: the same unit run, started once.
    h.redrive();
    h.planner_set("plan-2/planner", &three_b_fixed());
    critics(&mut h, "critique-2", &accept(), &accept());
    critics(&mut h, "critique-2-b", &accept(), &accept());
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        Vec::new(),
        vec![published("a")],
        vec![published("a"), published("b"), published("c")],
    ]);
    let second = h.run(implement()).await;
    assert!(matches!(
        second.outcome(),
        Some(Ok(RunOutcome::Epic { published: 3, .. }))
    ));
    let steps = epic_steps(&second);
    assert_eq!(steps[..3], epic_steps(&first)[..]);
    assert!(
        !second.sent()[sent..]
            .iter()
            .any(|op| op.starts_with("critique-1")),
        "round 1 is reused"
    );
    let starts = started(&second);
    assert_eq!(starts.iter().filter(|s| unit_of(s).unit == "a").count(), 1);
    assert_eq!(starts[0].run_id, a);
    // Each read of the reports is a step: replays never read them again.
    let steps_reading = steps.iter().filter(|s| s.contains("reports-")).count();
    assert_eq!(
        *second.fake.report_reads.lock().expect("lock") - reads,
        steps_reading
    );
    // Every digest the redrive writes is newer than the first attempt's, so each one updates the
    // epic's one message instead of being dropped as older.
    let versions: Vec<u32> = second
        .fake
        .digests
        .lock()
        .expect("lock")
        .iter()
        .map(|d| d.version)
        .collect();
    let (before, after) = versions.split_at(1);
    assert_eq!(before, [1]);
    assert!(
        !after.is_empty() && after.iter().all(|v| *v > 1_000_000),
        "{versions:?}"
    );
    assert!(after.windows(2).all(|w| w[0] < w[1]), "{versions:?}");
}

// ---------------------------------------------------------------------------------------------
// Design questions go to the owner, once, while the rest of the plan set plans on

const FORMATS: &str = "Which image formats besides PNG?";
const FLICKER_Q: &str = "Should tmux 3.2 keep the old redraw?";

fn asking(
    mut plan: pipelines_protocol::roles::Plan,
    question: &str,
    recommendation: &str,
) -> pipelines_protocol::roles::Plan {
    plan.open_questions
        .push(pipelines_protocol::roles::OpenQuestion {
            question: question.into(),
            blocks_design: true,
            recommendation: recommendation.into(),
            face: Some(face(question, recommendation)),
        });
    plan
}

/// A face within the limits for `question`, recommending `recommendation`.
fn face(question: &str, recommendation: &str) -> pipelines_protocol::face::Face {
    use pipelines_protocol::face::{Face, FaceOption};
    Face {
        topic: "Design".into(),
        question: question.into(),
        options: vec![
            FaceOption {
                label: recommendation.into(),
                recommended: true,
            },
            FaceOption {
                label: "Something else".into(),
                recommended: false,
            },
        ],
        why: "It is the smallest change.".into(),
    }
}

/// `three()` with a design question on a.
fn three_asking() -> PlanSet {
    let mut set = three();
    set.units[0].plan = asking(set.units[0].plan.clone(), FORMATS, "PNG only");
    set
}

fn choice(id: &str, choice: &str) -> pipelines_protocol::inputs::ItemChoice {
    pipelines_protocol::inputs::ItemChoice {
        id: id.into(),
        choice: choice.into(),
    }
}

#[tokio::test]
async fn design_questions_go_to_the_owner_once_while_the_rest_plans_on() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner_set("plan-1/planner", &three_asking());
    critics(&mut h, "critique-1", &accept(), &accept());
    critics(&mut h, "critique-1-b", &revise(FLICKER, true), &accept());
    critics(&mut h, "critique-1-c", &accept(), &accept());
    critics(&mut h, "dialogue-1-b", &revise(FLICKER, true), &accept());
    let mut fixed = three_b_fixed();
    fixed.units[0] = three_asking().units[0].clone();
    h.planner_set("plan-2/planner", &fixed);
    critics(&mut h, "critique-2", &accept(), &accept());
    critics(&mut h, "critique-2-b", &accept(), &accept());
    // Accept every recommendation.
    h.owner(1, Decision::Approve);
    // The planner applies the answer to a.
    let mut answered = three_b_fixed();
    answered.units[0]
        .plan
        .risks
        .push("PNG only, as decided".into());
    h.planner_set("plan-3/planner", &answered);
    critics(&mut h, "critique-3", &accept(), &accept());
    critics(&mut h, "critique-3-a", &accept(), &accept());
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        Vec::new(),
        vec![published("a")],
        vec![published("a"), published("b"), published("c")],
    ]);

    let run = h.run(implement()).await;

    assert!(
        matches!(
            run.outcome(),
            Some(Ok(RunOutcome::Epic { published: 3, .. }))
        ),
        "{:?}",
        run.outcome()
    );
    // One packet, as soon as plan 1 raised the question, before any critique of it.
    assert_eq!(run.packets().len(), 1);
    let packet = run.packet(1);
    assert_eq!(
        packet.verdict,
        pipelines_protocol::packet::Verdict::NeedsDecision
    );
    assert_eq!(
        packet.headline,
        "Needs your call: 1 design questions on 1 parts (#6037)"
    );
    assert_eq!(packet.needs_you[0].summary, FORMATS);
    assert_eq!(packet.needs_you[0].choices, ["PNG only", "Something else"]);
    assert_eq!(packet.needs_you[0].face, Some(face(FORMATS, "PNG only")));
    assert_eq!(packet.needs_you[0].parts, ["a"]);
    assert_eq!(
        packet.needs_you[0].detail,
        format!("Question: {FORMATS}\nRecommendation: PNG only\nParts: a")
    );
    // A face within the limits goes straight to the owner.
    assert!(!run.sent().iter().any(|s| s.starts_with("faces-")));
    assert!(
        position(&run, "questions", Some("plan-1"), None)
            < position(
                &run,
                "dispatched",
                Some("critique-1/plan-critic-correctness"),
                None
            )
    );
    // a doesn't re-plan, and isn't critiqued, while the owner decides; b revises meanwhile.
    let sent = run.sent();
    for op in ["critique-1-a/", "critique-2-a/", "dialogue-1-a/"] {
        assert!(!sent.iter().any(|s| s.starts_with(op)), "{op} in {sent:?}");
    }
    assert!(
        planner_notes(&run, "plan-2/planner")
            .contains("Waiting for the owner's design decisions, so keep exactly as they are: a.")
    );
    // Only a re-plans, with the owner's decision.
    let notes = planner_notes(&run, "plan-3/planner");
    assert!(
        notes.contains(&format!("- {FORMATS} (a): PNG only")),
        "{notes}"
    );
    assert!(
        notes.contains("Re-plan only these units, applying those decisions: a."),
        "{notes}"
    );
    let RoleInput::Planner {
        revision: Some(revision),
        ..
    } = run.input("plan-3/planner")
    else {
        panic!("a revision");
    };
    assert!(revision.critiques.is_empty(), "nothing else goes back");
    assert!(
        run.sent()
            .contains(&"critique-3-a/plan-critic-correctness".to_owned())
    );
    assert!(run.notices().contains(&"needs_you".to_owned()));
}

/// `three()` with a design question on a whose face is `face`.
fn three_asking_with(face: Option<pipelines_protocol::face::Face>) -> PlanSet {
    let mut set = three();
    let mut plan = asking(set.units[0].plan.clone(), FORMATS, "PNG only");
    plan.open_questions[0].face = face;
    set.units[0].plan = plan;
    set
}

/// The run of `three_asking_with(face)` up to the packet, with `faces` as the shortening's reply.
async fn asked_with(face: Option<pipelines_protocol::face::Face>, faces: CallbackReply) -> Run {
    let mut h = Harness::default();
    intake_issue(&mut h);
    h.planner_set("plan-1/planner", &three_asking_with(face));
    h.reply("faces-1/planner", faces);
    critics(&mut h, "critique-1", &accept(), &accept());
    critics(&mut h, "critique-1-b", &accept(), &accept());
    critics(&mut h, "critique-1-c", &accept(), &accept());
    h.run(implement()).await
}

#[tokio::test]
async fn an_overlong_face_goes_back_to_the_planner_once_and_what_is_still_over_is_cut() {
    use pipelines_protocol::face::{Face, FaceOption};
    use pipelines_protocol::roles::{ShortFace, ShortFaces};
    let long = Face {
        topic: "Image formats for the clipboard paste path".into(),
        question: format!("{FORMATS} See src/paste/images.ts for the encoder."),
        options: vec![FaceOption {
            label: "PNG only".into(),
            recommended: true,
        }],
        why: "Smallest.".into(),
    };
    let still_long = Face {
        topic: "Image formats".into(),
        question: FORMATS.into(),
        options: vec![
            FaceOption {
                label: "PNG only".into(),
                recommended: true,
            },
            FaceOption {
                label: "PNG, JPEG, GIF, WebP, AVIF and HEIC".into(),
                recommended: false,
            },
        ],
        why: "Every terminal we support renders PNG.".into(),
    };
    let mut h = Harness::default();
    let output = ShortFaces {
        faces: vec![ShortFace {
            id: "question-1".into(),
            face: still_long.clone(),
        }],
    };
    h.job("faces-1/planner", "faces.json", &output);
    intake_issue(&mut h);
    h.planner_set("plan-1/planner", &three_asking_with(Some(long)));
    critics(&mut h, "critique-1", &accept(), &accept());
    critics(&mut h, "critique-1-b", &accept(), &accept());
    critics(&mut h, "critique-1-c", &accept(), &accept());
    let run = h.run(implement()).await;

    let RoleInput::Shorten { faces, .. } = run.input("faces-1/planner") else {
        panic!("a shorten job");
    };
    assert_eq!(faces.len(), 1);
    assert_eq!(faces[0].id, "question-1");
    assert_eq!(faces[0].recommendation, "PNG only");
    let problems: Vec<(String, String)> = faces[0]
        .violations
        .iter()
        .map(|v| (v.field.clone(), v.problem.clone()))
        .collect();
    assert!(problems.contains(&("topic".into(), "42 characters; at most 30".into())));
    assert!(problems.contains(&("question".into(), "contains a file path".into())));
    assert!(problems.contains(&("question".into(), "more than one sentence".into())));
    assert!(problems.contains(&("options".into(), "1 options; offer 2 to 4".into())));
    let packet = run.packet(1);
    let face = packet.needs_you[0].face.clone().expect("a face");
    assert_eq!(face.options[1].label, "PNG, JPEG, GIF, WebP, AVIF…");
    assert_eq!(face, still_long.fitted());
    assert_eq!(
        packet.needs_you[0].choices,
        ["PNG only", "PNG, JPEG, GIF, WebP, AVIF…"]
    );
    // Shortening is for the owner's eyes only: the critics' jobs still run.
    assert!(
        run.sent()
            .iter()
            .any(|s| s == "critique-1/plan-critic-correctness")
    );
}

#[tokio::test]
async fn a_failed_shortening_cuts_the_question_as_the_planner_wrote_it() {
    let run = asked_with(
        None,
        CallbackReply::failure(aws_durable_execution_sdk::test_util::CallbackFailure::new(
            "Failed",
            "the planner's session is gone",
        )),
    )
    .await;
    let RoleInput::Shorten { faces, .. } = run.input("faces-1/planner") else {
        panic!("a shorten job");
    };
    assert_eq!(
        (faces[0].face.clone(), faces[0].violations.len()),
        (None, 0)
    );
    let packet = run.packet(1);
    let face = packet.needs_you[0].face.clone().expect("a face");
    assert_eq!(face.question, FORMATS);
    assert_eq!(face.recommended(), Some("PNG only"));
    assert_eq!(packet.needs_you[0].choices, ["PNG only"]);
    assert!(run.kinds().iter().any(|k| k == "side_job_failed"));
}

#[tokio::test]
async fn a_partial_answer_re_plans_only_the_units_it_answers() {
    let mut h = Harness::default();
    intake_issue(&mut h);
    let mut set = three_asking();
    set.units[1].plan = asking(set.units[1].plan.clone(), FLICKER_Q, "keep it");
    h.planner_set("plan-1/planner", &set);
    critics(&mut h, "critique-1", &accept(), &accept());
    critics(&mut h, "critique-1-c", &accept(), &accept());
    // The owner answers a's question only.
    h.owner_items(1, send_back(""), vec![choice("question-1", "PNG only")]);
    let mut a_done = set.clone();
    a_done.units[0] = three().units[0].clone();
    a_done.units[0].plan.risks.push("PNG only".into());
    h.planner_set("plan-2/planner", &a_done);
    critics(&mut h, "critique-2", &accept(), &accept());
    critics(&mut h, "critique-2-a", &accept(), &accept());
    h.owner(2, Decision::Approve);
    let mut all_done = a_done.clone();
    all_done.units[1] = three().units[1].clone();
    all_done.units[1].plan.risks.push("old redraw kept".into());
    h.planner_set("plan-3/planner", &all_done);
    critics(&mut h, "critique-3", &accept(), &accept());
    critics(&mut h, "critique-3-b", &accept(), &accept());
    wake(&mut h, 1);
    wake(&mut h, 2);
    h.reports(vec![
        Vec::new(),
        vec![published("a"), published("b")],
        vec![published("a"), published("b"), published("c")],
    ]);

    let run = h.run(implement()).await;

    assert!(
        matches!(
            run.outcome(),
            Some(Ok(RunOutcome::Epic { published: 3, .. }))
        ),
        "{:?}",
        run.outcome()
    );
    // Both questions in one packet; the unanswered one is asked again, alone.
    let first = run.packet(1);
    assert_eq!(
        first
            .needs_you
            .iter()
            .map(|n| n.summary.as_str())
            .collect::<Vec<_>>(),
        [FORMATS, FLICKER_Q]
    );
    let second = run.packet(2);
    assert_eq!(
        second
            .needs_you
            .iter()
            .map(|n| n.summary.as_str())
            .collect::<Vec<_>>(),
        [FLICKER_Q]
    );
    // Only a re-plans after the first answer; b waits, uncritiqued, until its own.
    let notes = planner_notes(&run, "plan-2/planner");
    assert!(
        notes.contains("Re-plan only these units, applying those decisions: a."),
        "{notes}"
    );
    assert!(!notes.contains(FLICKER_Q), "{notes}");
    assert!(!run.sent().iter().any(|op| op.starts_with("critique-2-b/")));
    let notes = planner_notes(&run, "plan-3/planner");
    assert!(
        notes.contains("Re-plan only these units, applying those decisions: b."),
        "{notes}"
    );
    assert!(
        notes.contains(&format!("- {FLICKER_Q} (b): keep it")),
        "{notes}"
    );
}

/// Completes `op` with `artifacts` for attempt 0 of the run, as an earlier attempt that ran it
/// would have kept it.
fn seed(h: &mut Harness, op: &str, artifacts: Vec<pipelines_protocol::job::Artifact>) {
    let result = pipelines_protocol::job::JobResult {
        outcome: pipelines_protocol::job::Outcome::Completed,
        measured: pipelines_protocol::job::Measured {
            commit: None,
            exit_code: Some(0),
            hop: None,
            diff: None,
        },
        claim: None,
        artifacts,
    };
    h.fake().done.lock().expect("lock").insert(
        ("run-1".into(), op.into()),
        pipelines_orchestrator::owner::CompletedJob {
            digest: None,
            attempt: 0,
            result,
        },
    );
}

fn seed_plan(h: &mut Harness, op: &str, set: &PlanSet) {
    let mut artifacts = vec![h.store(op, PLAN, set)];
    for unit in &set.units {
        artifacts.push(h.store(op, &PlanSet::unit_file(&unit.id), &unit.plan));
    }
    seed(h, op, artifacts);
}

fn seed_critics(h: &mut Harness, step: &str, correctness: &Critique, buildability: &Critique) {
    for (role, critique) in [
        ("plan-critic-correctness", correctness),
        ("plan-critic-buildability", buildability),
    ] {
        let op = format!("{step}/{role}");
        let artifact = h.store(&op, CRITIQUE, critique);
        seed(h, &op, vec![artifact]);
    }
}

#[tokio::test]
async fn a_redrive_replays_finished_rounds_and_asks_at_the_first_unfinished_one() {
    let mut h = Harness::default();
    let artifact = h.store("intake/intake", INTAKE, &intake(BASE));
    seed(&mut h, "intake/intake", vec![artifact]);
    let ask = set_of(vec![
        (
            "a",
            "A",
            Vec::new(),
            asking(plan_on("a.py"), FORMATS, "PNG only"),
        ),
        ("b", "B", Vec::new(), plan_on("b.py")),
    ]);
    let mut fixed = ask.clone();
    fixed.units[1].plan.risks.push("fixed".into());
    // An earlier attempt, before questions went to the owner, finished round 1 and plan 2.
    seed_plan(&mut h, "plan-1/planner", &ask);
    seed_critics(&mut h, "critique-1", &accept(), &accept());
    seed_critics(&mut h, "critique-1-a", &accept(), &accept());
    seed_critics(&mut h, "critique-1-b", &revise(FLICKER, true), &accept());
    seed_critics(&mut h, "dialogue-1-b", &revise(FLICKER, true), &accept());
    seed_plan(&mut h, "plan-2/planner", &fixed);
    h.redrive();
    critics(&mut h, "critique-2", &accept(), &accept());
    critics(&mut h, "critique-2-b", &accept(), &accept());
    h.owner(1, Decision::Approve);
    let mut answered = fixed.clone();
    answered.units[0].plan = plan_on("a.py");
    h.planner_set("plan-3/planner", &answered);
    critics(&mut h, "critique-3", &accept(), &accept());
    critics(&mut h, "critique-3-a", &accept(), &accept());
    wake(&mut h, 1);
    h.reports(vec![Vec::new(), vec![published("a"), published("b")]]);

    let run = h.run(implement()).await;

    assert!(
        matches!(
            run.outcome(),
            Some(Ok(RunOutcome::Epic { published: 2, .. }))
        ),
        "{:?} {:?}",
        run.outcome(),
        run.kinds()
    );
    // Everything the earlier attempt finished is reused, round 1 as it ran then.
    let reused: Vec<String> = run
        .events()
        .iter()
        .filter(|e| e.kind == "reused")
        .filter_map(|e| e.job.clone())
        .collect();
    for op in [
        "plan-1/planner",
        "critique-1-a/plan-critic-correctness",
        "dialogue-1-b/plan-critic-buildability",
        "plan-2/planner",
    ] {
        assert!(reused.contains(&op.to_owned()), "{op} in {reused:?}");
    }
    let sent = run.sent();
    assert!(
        !sent
            .iter()
            .any(|op| op.starts_with("plan-1/") || op.starts_with("plan-2/"))
    );
    assert!(
        !sent.iter().any(|op| op.starts_with("critique-1")),
        "{sent:?}"
    );
    // The questions are asked at plan 2, the first round no attempt finished.
    let asked = &run.events()[position(&run, "questions", None, None)];
    assert_eq!(asked.job.as_deref(), Some("plan-2"));
    assert_eq!(run.packets().len(), 1);
    assert!(!sent.iter().any(|op| op.starts_with("critique-2-a/")));
}
