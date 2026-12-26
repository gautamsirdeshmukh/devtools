//! `ask` end to end: a fake CLI calls the real MCP server binary, which reaches the worker.

mod common;

use common::{Kit, LIMITS, TestResult, lock};
use pipelines_protocol::job::{JobResult, Outcome};
use pipelines_worker::ask::EXECUTOR_SEQ_BASE;
use pipelines_worker::aws::Store as _;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

async fn run(kit: &Kit, role: &str, step: &str, input: Value) -> JobResult {
    let job = Kit::job(role, step, input, LIMITS);
    kit.worker.run_job(&job, &CancellationToken::new()).await
}

fn replies(kit: &Kit) -> Vec<Value> {
    kit.fake_file("codex", "ask-replies")
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|r| r["result"].clone())
        .collect()
}

async fn with_plan(kit: &Kit) -> TestResult {
    kit.store
        .put(
            "runs/run-1/plan/planner/plan.json",
            common::plan().to_string().into_bytes(),
        )
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_critic_asks_the_planner_after_its_verdict_and_the_exchange_is_recorded() -> TestResult {
    let kit = Kit::new()?;
    with_plan(&kit).await?;
    kit.plan("claude", &["ok"])?;
    assert_eq!(
        run(&kit, "planner", "plan", kit.planner_input())
            .await
            .outcome,
        Outcome::Completed
    );

    kit.plan("codex", &["ask:planner"])?;
    let result = run(&kit, "critic", "critique", kit.critic_input()).await;
    assert_eq!(result.outcome, Outcome::Completed, "{result:?}");

    let replies = replies(&kit);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["isError"], false, "{replies:?}");
    assert_eq!(replies[0]["content"][0]["text"], "did ok");
    let calls = kit.calls("claude");
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[1][1], "resume",
        "the planner's own idle session answers"
    );
    assert_eq!(calls[1][2], calls[0][2]);

    let items = lock(&kit.runlog.items).clone();
    assert_eq!(items.len(), 1);
    assert!(items[0].seq >= EXECUTOR_SEQ_BASE);
    assert_eq!(
        (items[0].kind.as_str(), items[0].job.as_str()),
        ("ask", "critique/critic")
    );
    assert_eq!(items[0].detail["to"], "planner");
    let ask = result
        .artifacts
        .iter()
        .find(|a| a.name.starts_with("ask-"))
        .ok_or("the exchange is not in the job's artifacts")?;
    assert_eq!(items[0].detail["artifact"], ask.uri.as_str());
    let stored: Value = serde_json::from_slice(
        &lock(&kit.store.objects)
            .get(&ask.uri)
            .cloned()
            .unwrap_or_default(),
    )?;
    assert_eq!(
        (stored["question"].as_str(), stored["answer"].as_str()),
        (Some("why?"), Some("did ok"))
    );
    Ok(())
}

#[tokio::test]
async fn a_critic_cannot_ask_before_its_own_verdict_exists() -> TestResult {
    let kit = Kit::new()?;
    with_plan(&kit).await?;
    kit.plan("claude", &["ok"])?;
    run(&kit, "planner", "plan", kit.planner_input()).await;
    kit.plan("codex", &["ask-first:planner"])?;
    let result = run(&kit, "critic", "critique", kit.critic_input()).await;
    assert_eq!(result.outcome, Outcome::Completed);
    let replies = replies(&kit);
    assert_eq!(replies[0]["isError"], true);
    assert!(
        replies[0]["content"][0]["text"]
            .as_str()
            .is_some_and(|t| t.contains("verdict"))
    );
    assert_eq!(kit.calls("claude").len(), 1, "the planner was never asked");
    Ok(())
}

#[tokio::test]
async fn a_busy_session_is_forked_to_answer() -> TestResult {
    let kit = Kit::new()?;
    with_plan(&kit).await?;
    kit.plan("claude", &["ok", "hang", "ok"])?;
    run(&kit, "planner", "plan", kit.planner_input()).await;
    let stop = CancellationToken::new();
    let busy = {
        let (worker, stop) = (kit.worker.clone(), stop.clone());
        let job = Kit::job("planner", "revise", kit.planner_input(), LIMITS);
        tokio::spawn(async move { worker.run_job(&job, &stop).await })
    };
    while kit.calls("claude").len() < 2 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    kit.plan("codex", &["ask:planner"])?;
    run(&kit, "critic", "critique", kit.critic_input()).await;
    stop.cancel();
    busy.await?;
    let calls = kit.calls("claude");
    assert_eq!(calls[2][1], "fork", "{calls:?}");
    assert_eq!(
        calls[2][2], calls[0][2],
        "forked from the planner's session"
    );
    assert_eq!(replies(&kit)[0]["isError"], false);
    Ok(())
}

#[tokio::test]
async fn harness_roles_are_asked_through_agentcore() -> TestResult {
    let kit = Kit::new()?;
    with_plan(&kit).await?;
    kit.plan("codex", &["ask:packer"])?;
    run(&kit, "critic", "critique", kit.critic_input()).await;
    assert_eq!(replies(&kit)[0]["content"][0]["text"], "from the harness");
    let calls = lock(&kit.runtime.calls).clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "pipeline-run-1-packer------------");
    assert_eq!(
        calls[0].1,
        serde_json::json!({"ask": {"run_id": "run-1", "from": "critic", "to": "packer", "message": "why?"}})
    );
    Ok(())
}

#[tokio::test]
async fn unknown_roles_roles_without_a_session_and_self_asks_are_refused() -> TestResult {
    let kit = Kit::new()?;
    with_plan(&kit).await?;
    for (role, needle) in [
        ("nobody", "No role"),
        ("planner", "has not run"),
        ("critic", "itself"),
    ] {
        let _ = std::fs::remove_file(kit.dir.path().join("codex/ask-replies"));
        kit.plan("codex", &[&format!("ask:{role}")])?;
        run(&kit, "critic", "critique", kit.critic_input()).await;
        let reply = replies(&kit).pop().unwrap_or_default();
        assert_eq!(reply["isError"], true, "{role}");
        assert!(
            reply["content"][0]["text"]
                .as_str()
                .is_some_and(|t| t.contains(needle)),
            "{role}: {reply}"
        );
    }
    Ok(())
}
