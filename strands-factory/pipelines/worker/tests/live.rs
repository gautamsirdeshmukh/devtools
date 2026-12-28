//! The real `claude` and `codex` CLIs, end to end: a denied model falling back, output
//! validation, and a codex critic asking a claude planner through the real MCP server.
//!
//! Ignored by default. On a desktop where both CLIs are signed in:
//! `cargo test -p pipelines-worker --test live -- --ignored --nocapture`

mod common;

use std::time::Duration;

use common::{Kit, Live, TestResult, lock};
use pipelines_protocol::job::{Limits, Outcome};
use pipelines_worker::aws::Store as _;
use pipelines_worker::chain::Throttle;
use pipelines_worker::cli::Clis;
use tokio_util::sync::CancellationToken;

const PLANNER: &str = r#"
role = "planner"
harness = "claude"
skill = "planner"
tools = ["read", "ask"]
timeout_secs = 600
heartbeat_secs = 60
chain = [
  { model = "claude-fable-5-2", account = "shared", effort = "low" },
  { model = "claude-fable-5", account = "shared", effort = "low" },
]
"#;

const CRITIC: &str = r#"
role = "critic"
harness = "codex"
skill = "critic"
tools = ["read", "ask"]
timeout_secs = 600
heartbeat_secs = 60
chain = [{ model = "global.openai.gpt-6.2-astra", account = "shared", effort = "low" }]
"#;

const PLANNER_SKILL: &str = r#"This is a test of the pipelines worker. Do not explore the repository.
Write exactly this JSON to the output file this prompt names, then reply with one sentence saying
the plan's summary is "tiny".

{"breakdown": {"summary": "tiny", "requirements": [{"id": "r-1", "text": "t", "source": "issue",
 "coverage": {"kind": "unit", "unit": "change"}}]},
 "units": [{"id": "change", "title": "tiny", "depends_on": [], "plan":
 {"contract": {"summary": "tiny", "acceptance_criteria": ["c"], "out_of_scope": [], "rejected_claims": []},
 "tests": [], "change_map": [], "reuse": [], "public_api_changes": [], "new_dependencies": [],
 "needs_property_tests": false, "critical_rust": [], "parity_out_of_scope": [], "port_map": [], "bug": null,
 "risks": [], "open_questions": []}}]}
"#;

const CRITIC_SKILL: &str = r#"This is a test of the pipelines worker. Do not explore the repository.
First write exactly this JSON to the output file this prompt names:
{"verdict": "accept", "objections": [], "suggestions": [], "bug_check": null}
Then call the `ask` tool once with role "planner" and message "What is your plan's summary, in
one word?". Finally reply with the planner's answer, verbatim."#;

fn live() -> Result<Kit, String> {
    let home = std::env::var("HOME").map_err(|e| e.to_string())?;
    Kit::build(
        Throttle::default(),
        Some(Live {
            clis: Clis {
                claude: "claude".into(),
                codex: "codex".into(),
                byoa_profile: "default".into(),
                claude_home: format!("{home}/.claude").into(),
                credential_signs: Vec::new(),
            },
            files: &[
                ("agents/planner.toml", PLANNER),
                ("agents/critic.toml", CRITIC),
                ("skills/planner/SKILL.md", PLANNER_SKILL),
                ("skills/critic/SKILL.md", CRITIC_SKILL),
            ],
        }),
    )
}

#[tokio::test]
#[ignore = "runs the real claude and codex CLIs"]
async fn real_clis_fall_back_validate_and_ask() -> TestResult {
    let kit = live()?;
    let limits = Limits {
        timeout_secs: 600,
        heartbeat_secs: 60,
    };
    let planner = Kit::job("planner", "plan", kit.planner_input(), limits);
    let result = kit
        .worker
        .run_job(&planner, &CancellationToken::new())
        .await;
    let attempts = lock(&kit.store.objects)
        .get("s3://artifacts/runs/run-1/plan/planner/attempts.json")
        .cloned()
        .unwrap_or_default();
    println!("planner attempts: {}", String::from_utf8_lossy(&attempts));
    assert_eq!(result.outcome, Outcome::Completed);
    assert_eq!(
        result.measured.hop.as_ref().map(|hop| hop.model.as_str()),
        Some("claude-fable-5"),
        "fell back past the denied hop"
    );

    kit.store
        .put(
            "runs/run-1/plan/planner/plan.json",
            common::plan().to_string().into_bytes(),
        )
        .await?;
    let critic = Kit::job("critic", "critique", kit.critic_input(), limits);
    let result = kit.worker.run_job(&critic, &CancellationToken::new()).await;
    println!("critic claim: {:?}", result.claim);
    assert_eq!(result.outcome, Outcome::Completed);
    let items = lock(&kit.runlog.items).clone();
    assert_eq!(items.len(), 1, "one recorded ask");
    assert_eq!(items[0].detail["answered"], true);
    let claim = result.claim.unwrap_or_default().to_lowercase();
    assert!(
        claim.contains("tiny"),
        "the critic relayed the planner's answer: {claim}"
    );
    tokio::time::sleep(Duration::from_millis(10)).await;
    Ok(())
}
