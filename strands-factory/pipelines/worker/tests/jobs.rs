//! Whole jobs against fake CLIs, fake AWS and local git remotes.

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use common::{Kit, LIMITS, TestResult, lock, pid_alive};
use pipelines_protocol::job::{DiffStats, JobResult, Limits, Outcome};
use pipelines_worker::agent::CONTINUE;
use pipelines_worker::aws::Store as _;
use pipelines_worker::chain::Throttle;
use tokio_util::sync::CancellationToken;

async fn run(kit: &Kit, role: &str, input: serde_json::Value, limits: Limits) -> JobResult {
    let job = Kit::job(role, "plan", input, limits);
    kit.worker.run_job(&job, &CancellationToken::new()).await
}

fn failed(result: &JobResult) -> String {
    match &result.outcome {
        Outcome::Failed { reason } => reason.clone(),
        Outcome::Completed => String::new(),
    }
}

fn names(result: &JobResult) -> Vec<String> {
    result.artifacts.iter().map(|a| a.name.clone()).collect()
}

#[tokio::test]
async fn a_planner_job_measures_its_result_and_stores_its_output() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["ok"])?;
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;

    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    assert_eq!(result.measured.commit.as_deref(), Some(kit.head.as_str()));
    assert_eq!(result.measured.exit_code, Some(0));
    assert_eq!(
        result.measured.hop.as_ref().map(|hop| hop.model.as_str()),
        Some("claude-fable-5-2")
    );
    assert_eq!(
        result.measured.diff,
        Some(DiffStats {
            files: 1,
            insertions: 1,
            deletions: 0
        })
    );
    assert_eq!(result.claim.as_deref(), Some("did ok"));
    // The plan set, and each unit's plan beside it.
    assert_eq!(
        names(&result),
        [
            "plan.json",
            "plan-change.json",
            "transcript-job-0.jsonl",
            "attempts.json"
        ]
    );
    // Under this execution's own prefix, so no later execution of the step overwrites it.
    let uri = &result.artifacts[1].uri;
    assert!(
        uri.starts_with("s3://artifacts/runs/run-1/plan/planner/")
            && uri.ends_with("/plan-change.json"),
        "{uri}"
    );
    let plan = &result.artifacts[0];
    assert!(
        plan.uri
            .starts_with("s3://artifacts/runs/run-1/plan/planner/")
            && plan.uri.ends_with("/plan.json"),
        "{}",
        plan.uri
    );
    let stored = lock(&kit.store.objects)
        .get(&plan.uri)
        .cloned()
        .unwrap_or_default();
    assert_eq!(plan.bytes, stored.len() as u64);
    assert_eq!(plan.sha256.len(), 64);

    let calls = kit.calls("claude");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0][1], "new",
        "the first job of a role starts its session"
    );
    assert_eq!(calls[0][3], "THE SKILL", "the prompt starts with the skill");
    Ok(())
}

#[tokio::test]
async fn denied_and_missing_models_fall_through_the_chain_in_one_session() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["403", "404", "ok"])?;
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;

    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    assert_eq!(
        result.measured.hop.as_ref().map(|hop| hop.model.as_str()),
        Some("claude-fable-5")
    );
    let calls = kit.calls("claude");
    let models: Vec<_> = calls.iter().map(|c| c[0].as_str()).collect();
    assert_eq!(
        models,
        ["claude-fable-5-2", "claude-fable-5-2", "claude-fable-5"]
    );
    let sessions: Vec<_> = calls.iter().map(|c| c[1].as_str()).collect();
    assert_eq!(sessions, ["new", "resume", "resume"]);
    assert!(
        calls.iter().all(|c| c[2] == calls[0][2]),
        "one session id: {calls:?}"
    );
    assert_eq!(
        calls[1][3], CONTINUE,
        "a retried session gets a continuation, not the task again"
    );
    Ok(())
}

#[tokio::test]
async fn a_replaced_model_is_stopped_at_once_and_the_next_hop_runs() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["restricted", "ok"])?;
    let started = std::time::Instant::now();
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;
    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the restricted run was not killed"
    );
    assert_eq!(kit.calls("claude").len(), 2);
    Ok(())
}

#[tokio::test]
async fn throttling_retries_each_hop_three_times_then_moves_on() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["429"])?;
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;

    assert!(
        failed(&result).contains("throttled past the retry budget"),
        "{}",
        failed(&result)
    );
    let models: Vec<_> = kit
        .calls("claude")
        .into_iter()
        .map(|c| c[0].clone())
        .collect();
    let expected: Vec<_> = ["claude-fable-5-2"; 8]
        .into_iter()
        .chain(["claude-fable-5"; 4])
        .collect();
    assert_eq!(models, expected, "1 + 3 retries on each of 3 hops");
    assert_eq!(result.measured.hop, None, "no hop completed");
    Ok(())
}

#[tokio::test]
async fn a_spent_throttle_budget_jumps_to_the_last_hop() -> TestResult {
    let kit = Kit::with_throttle(Throttle {
        retries: 3,
        backoff: Duration::from_millis(100),
        budget: Duration::from_millis(150),
    })?;
    kit.plan("claude", &["429", "429", "429", "ok"])?;
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;

    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    let models: Vec<_> = kit
        .calls("claude")
        .into_iter()
        .map(|c| c[0].clone())
        .collect();
    assert_eq!(
        models,
        [
            "claude-fable-5-2",
            "claude-fable-5-2",
            "claude-fable-5-2",
            "claude-fable-5"
        ]
    );
    let attempts: serde_json::Value = serde_json::from_slice(
        &lock(&kit.store.objects)
            .iter()
            .find(|(k, _)| k.ends_with("/plan/planner/") || k.ends_with("/attempts.json"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default(),
    )?;
    let waited: Vec<_> = attempts
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| a["waited_ms"].as_u64())
        .collect();
    assert_eq!(waited, [Some(100), Some(50), Some(0), Some(0)]);
    Ok(())
}

#[tokio::test]
async fn invalid_output_gets_one_repair_in_the_same_session() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["bad-output", "repair"])?;
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;

    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    let calls = kit.calls("claude");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1][1], "resume");
    assert!(
        calls[1][3].starts_with("Your output file"),
        "{:?}",
        calls[1]
    );
    assert!(names(&result).contains(&"transcript-repair-0.jsonl".to_owned()));
    Ok(())
}

#[tokio::test]
async fn output_still_invalid_after_the_repair_fails_the_job() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["bad-output"])?;
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;
    assert!(
        failed(&result).contains("invalid output after one repair"),
        "{}",
        failed(&result)
    );
    assert_eq!(kit.calls("claude").len(), 2, "exactly one repair");
    assert!(!names(&result).contains(&"plan.json".to_owned()));
    Ok(())
}

/// Runs a planner whose first attempt fails as `failure`, with credentials failing until the
/// job has paused, and checks it resumes on the same hop.
async fn pauses_on(failure: &str) -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &[failure, "ok"])?;
    kit.identity.healthy.store(false, Ordering::SeqCst);
    let worker = kit.worker.clone();
    let job = Kit::job("planner", "plan", kit.planner_input(), LIMITS);
    let running =
        tokio::spawn(async move { worker.run_job(&job, &CancellationToken::new()).await });
    for _ in 0..500 {
        if !kit.worker.runner.gate.is_open() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !kit.worker.runner.gate.is_open(),
        "{failure}: the gate never closed"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        kit.calls("claude").len(),
        1,
        "no retry while credentials fail"
    );
    kit.identity.healthy.store(true, Ordering::SeqCst);
    let result = running.await?;
    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    assert_eq!(
        kit.calls("claude")[1][0],
        "claude-fable-5-2",
        "the same hop runs again"
    );
    assert!(kit.worker.runner.gate.is_open());
    Ok(())
}

#[tokio::test]
async fn expired_credentials_pause_the_job_until_they_work() -> TestResult {
    pauses_on("expired").await
}

#[tokio::test]
async fn a_configured_sign_in_message_also_pauses_the_job() -> TestResult {
    pauses_on("signin").await
}

#[tokio::test]
async fn a_job_past_its_timeout_is_killed_with_its_children() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["hang"])?;
    let limits = Limits {
        timeout_secs: 6,
        heartbeat_secs: 1,
    };
    let result = run(&kit, "planner", kit.planner_input(), limits).await;
    assert!(failed(&result).contains("timed out"), "{}", failed(&result));
    let child: i32 = kit.fake_file("claude", "child.pid").trim().parse()?;
    assert!(!pid_alive(child), "the CLI's child survived");
    assert!(names(&result).contains(&"transcript-job-0.jsonl".to_owned()));
    Ok(())
}

#[tokio::test]
async fn an_implementer_commit_is_pushed_and_measured() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["commit"])?;
    kit.store
        .put(
            "runs/run-1/plan/planner/plan.json",
            common::plan().to_string().into_bytes(),
        )
        .await?;
    let result = run(&kit, "implementer", kit.implementer_input(), LIMITS).await;

    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    let commit = result.measured.commit.clone().unwrap_or_default();
    assert_ne!(commit, kit.head);
    assert_eq!(kit.fork_branch()?, commit);
    assert_eq!(
        result.measured.diff,
        Some(DiffStats {
            files: 2,
            insertions: 2,
            deletions: 0
        })
    );
    assert!(
        kit.role_dir("implementer")
            .join("inputs/0-plan.json")
            .is_file(),
        "the plan was downloaded"
    );
    Ok(())
}

#[tokio::test]
async fn uncommitted_implementer_work_is_committed_by_the_worker() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["dirty"])?;
    kit.store
        .put("runs/run-1/plan/planner/plan.json", b"{}".to_vec())
        .await?;
    let result = run(&kit, "implementer", kit.implementer_input(), LIMITS).await;
    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    assert_eq!(
        kit.fork_branch()?,
        result.measured.commit.unwrap_or_default()
    );
    let message = common::sh(
        &kit.role_dir("implementer").join("repo"),
        "git log -1 --format=%s",
    )?;
    assert_eq!(message, "plan: implementer work left uncommitted");
    Ok(())
}

#[tokio::test]
async fn a_planner_that_commits_fails_and_nothing_is_pushed() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["commit"])?;
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;
    assert!(
        failed(&result).contains("planner must not commit"),
        "{}",
        failed(&result)
    );
    assert!(kit.fork_branch().is_err(), "the run branch was pushed");
    Ok(())
}

#[tokio::test]
async fn a_codex_role_keeps_its_thread_across_jobs() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("codex", &["ok"])?;
    kit.store
        .put("runs/run-1/plan/planner/plan.json", b"{}".to_vec())
        .await?;
    let first = run(&kit, "critic", kit.critic_input(), LIMITS).await;
    assert_eq!(first.outcome, Outcome::Completed, "{}", failed(&first));
    assert_eq!(
        first.measured.hop.as_ref().map(|hop| hop.model.as_str()),
        Some("global.openai.gpt-6.2-astra")
    );
    let second = run(&kit, "critic", kit.critic_input(), LIMITS).await;
    assert_eq!(second.outcome, Outcome::Completed, "{}", failed(&second));
    let calls = kit.calls("codex");
    assert_eq!(calls[0][1], "new");
    assert_eq!(
        (calls[1][1].as_str(), calls[1][2].as_str()),
        ("resume", "thread-1")
    );
    assert_eq!(calls[1][3], "THE SKILL", "a new job sends its full task");
    Ok(())
}

#[tokio::test]
async fn codex_falls_back_on_an_invalid_model_and_reports_its_summary() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("codex", &["invalid", "ok"])?;
    kit.store
        .put("runs/run-1/plan/planner/plan.json", b"{}".to_vec())
        .await?;
    let result = run(&kit, "critic", kit.critic_input(), LIMITS).await;
    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    assert_eq!(
        result.measured.hop.as_ref().map(|hop| hop.model.as_str()),
        Some("global.openai.gpt-6.1")
    );
    assert_eq!(result.claim.as_deref(), Some("did ok"));
    Ok(())
}

#[tokio::test]
async fn jobs_the_desktop_cannot_run_fail_with_a_reason() -> TestResult {
    let kit = Kit::new()?;
    let cases = [
        ("nobody", kit.planner_input(), "no agent definition"),
        (
            "planner",
            serde_json::json!({"role": "planner"}),
            "invalid role input",
        ),
        (
            "planner",
            serde_json::json!({"role": "gates", "workspace": kit.workspace(&kit.head), "plan": null, "gates": []}),
            "doesn't run on the desktop",
        ),
        ("../planner", kit.planner_input(), "must be letters"),
    ];
    for (role, input, reason) in cases {
        let result = run(&kit, role, input, LIMITS).await;
        assert!(
            failed(&result).contains(reason),
            "{role}: {}",
            failed(&result)
        );
    }
    let inverted = Limits {
        timeout_secs: 5,
        heartbeat_secs: 5,
    };
    assert!(
        failed(&run(&kit, "planner", kit.planner_input(), inverted).await)
            .contains("heartbeat_secs")
    );
    assert!(kit.calls("claude").is_empty());
    Ok(())
}

#[tokio::test]
async fn an_agent_failure_reports_its_exit_code_and_message() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["fail"])?;
    let result = run(&kit, "planner", kit.planner_input(), LIMITS).await;
    assert_eq!(failed(&result), "boom");
    assert_eq!(result.measured.exit_code, Some(1));
    assert_eq!(
        kit.calls("claude").len(),
        1,
        "an agent failure doesn't change hops"
    );
    Ok(())
}

#[tokio::test]
async fn old_run_directories_are_swept() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["ok"])?;
    run(&kit, "planner", kit.planner_input(), LIMITS).await;
    assert_eq!(kit.worker.sweep(), 0, "a fresh run is kept");
    let old = std::time::SystemTime::now() - Duration::from_secs(7200);
    let run_dir = kit.dir.path().join("work/run-1");
    for path in [run_dir.clone(), run_dir.join("planner")] {
        std::fs::File::options()
            .write(false)
            .read(true)
            .open(&path)?
            .set_modified(old)?;
    }
    assert_eq!(kit.worker.sweep(), 1);
    assert!(!run_dir.exists());
    Ok(())
}

#[tokio::test]
async fn the_other_model_family_angle_runs_the_role_on_its_alternate() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("codex", &["ok"])?;
    kit.output("codex", &common::plan())?;
    kit.store
        .put("runs/run-1/plan/planner/plan.json", b"{}".to_vec())
        .await?;
    let angle = serde_json::json!({"kind": "other-model-family", "stuck": "the retry test"});
    let result = run(&kit, "planner", kit.replan_input(&angle), LIMITS).await;

    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    assert!(
        kit.calls("claude").is_empty(),
        "the stalled family is not run"
    );
    assert_eq!(kit.calls("codex").len(), 1);
    let hop = result.measured.hop.ok_or("no hop")?;
    assert_eq!(hop.model, "global.openai.gpt-6.2-astra");
    Ok(())
}

#[tokio::test]
async fn the_other_model_family_angle_fails_a_role_without_an_alternate() -> TestResult {
    let kit = Kit::new()?;
    let input = serde_json::json!({
        "role": "fixer", "workspace": kit.workspace(&kit.head), "plan": null, "items": [],
        "angle": {"kind": "other-model-family", "stuck": "x"},
    });
    let result = run(&kit, "implementer", input, LIMITS).await;
    assert!(
        failed(&result).contains("implementer has no alternate model family"),
        "{}",
        failed(&result)
    );
    assert!(kit.calls("claude").is_empty() && kit.calls("codex").is_empty());
    Ok(())
}

#[tokio::test]
async fn a_fresh_session_angle_starts_the_role_s_next_session_which_later_jobs_resume() -> TestResult
{
    let kit = Kit::new()?;
    kit.plan("claude", &["ok"])?;
    let first = run(&kit, "planner", kit.planner_input(), LIMITS).await;
    let angle =
        serde_json::json!({"kind": "fresh-session", "attempts": "r1: 1 open", "stuck": "x"});
    let fresh = run(&kit, "planner", kit.replan_input(&angle), LIMITS).await;
    let after = run(&kit, "planner", kit.planner_input(), LIMITS).await;

    for result in [&first, &fresh, &after] {
        assert_eq!(result.outcome, Outcome::Completed, "{}", failed(result));
    }
    let calls = kit.calls("claude");
    let sessions: Vec<(&str, &str)> = calls
        .iter()
        .map(|c| (c[1].as_str(), c[2].as_str()))
        .collect();
    assert_eq!(sessions[0].0, "new");
    assert_eq!(sessions[1].0, "new", "the angle starts a new session");
    assert_ne!(sessions[1].1, sessions[0].1);
    assert_eq!(
        sessions[2],
        ("resume", sessions[1].1),
        "later jobs resume the fresh session"
    );
    Ok(())
}

#[tokio::test]
async fn an_arbiter_job_runs_the_arbiter_skill_on_the_raising_role_s_definition() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("codex", &["ok"])?;
    kit.output(
        "codex",
        &serde_json::json!({"item": "r1", "outcome": "upheld", "reason": "still broken"}),
    )?;
    let input = serde_json::json!({
        "role": "arbiter", "workspace": kit.workspace(&kit.head),
        "item": {"id": "r1", "source": "critic", "description": "the retry drops the timeout", "detail": null},
        "dispute": "s3://artifacts/runs/run-1/fix-2/fixer/fix.json",
    });
    kit.store
        .put(
            "runs/run-1/fix-2/fixer/fix.json",
            br#"{"responses": []}"#.to_vec(),
        )
        .await?;
    let result = run(&kit, "critic", input, LIMITS).await;

    assert_eq!(result.outcome, Outcome::Completed, "{}", failed(&result));
    let calls = kit.calls("codex");
    assert_eq!(
        calls[0][0], "global.openai.gpt-6.2-astra",
        "the critic's model"
    );
    assert_eq!(calls[0][3], "THE ARBITER SKILL");
    assert!(names(&result).contains(&"ruling.json".to_owned()));
    Ok(())
}

#[tokio::test]
async fn a_later_execution_of_a_step_never_overwrites_what_an_earlier_one_stored() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("claude", &["ok", "ok"])?;
    let first = run(&kit, "planner", kit.planner_input(), LIMITS).await;
    let second = run(&kit, "planner", kit.planner_input(), LIMITS).await;
    let uris = |r: &pipelines_protocol::job::JobResult| -> Vec<String> {
        r.artifacts.iter().map(|a| a.uri.clone()).collect()
    };
    for uri in uris(&first) {
        assert!(!uris(&second).contains(&uri), "{uri} written twice");
    }
    Ok(())
}

#[tokio::test]
async fn a_session_from_another_account_is_replaced_by_a_fresh_one() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("codex", &["ok", "foreign", "ok"])?;
    kit.store
        .put("runs/run-1/plan/planner/plan.json", b"{}".to_vec())
        .await?;
    let first = run(&kit, "critic", kit.critic_input(), LIMITS).await;
    let second = run(&kit, "critic", kit.critic_input(), LIMITS).await;

    for result in [&first, &second] {
        assert_eq!(result.outcome, Outcome::Completed, "{}", failed(result));
    }
    let calls = kit.calls("codex");
    let sessions: Vec<(&str, &str)> = calls
        .iter()
        .map(|c| (c[1].as_str(), c[2].as_str()))
        .collect();
    assert_eq!(sessions[0], ("new", ""));
    assert_eq!(sessions[1], ("resume", "thread-1"));
    assert_eq!(sessions[2].0, "new", "the foreign session is not retried");
    // The fresh session gets the whole task, and later jobs resume it.
    assert_eq!(calls[2][3], calls[0][3]);
    let recorded = std::fs::read_to_string(kit.role_dir("critic").join("codex-session"))?;
    assert_eq!(recorded.trim(), "thread-3");
    Ok(())
}

#[tokio::test]
async fn a_codex_session_resumes_only_on_the_account_it_ran_on() -> TestResult {
    let kit = Kit::new()?;
    kit.plan("codex", &["ok", "ok", "ok"])?;
    kit.store
        .put("runs/run-1/plan/planner/plan.json", b"{}".to_vec())
        .await?;
    let first = run(&kit, "critic", kit.critic_input(), LIMITS).await;
    let dir = kit.role_dir("critic");
    assert_eq!(
        std::fs::read_to_string(dir.join("codex-session.account"))?,
        "shared"
    );
    let resumed = run(&kit, "critic", kit.critic_input(), LIMITS).await;
    // As if the thread had run on the owner's account: this shared hop can't read it back.
    std::fs::write(dir.join("codex-session.account"), "byoa")?;
    let elsewhere = run(&kit, "critic", kit.critic_input(), LIMITS).await;

    for result in [&first, &resumed, &elsewhere] {
        assert_eq!(result.outcome, Outcome::Completed, "{}", failed(result));
    }
    let modes: Vec<String> = kit.calls("codex").iter().map(|c| c[1].clone()).collect();
    assert_eq!(modes, ["new", "resume", "new"]);
    Ok(())
}
