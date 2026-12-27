//! `UpstreamCi` end to end against a fake GitHub Actions API: the dispatch on the run branch, the
//! run found by its head commit, job conclusions judged against the config, the rerun on a
//! temporary base branch, and every way the gate blocks instead of guessing.

#![expect(clippy::expect_used)] // reason: test assertions

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use pipelines_gates::gates::{PlanState, Upstream};
use pipelines_gates::intake::GitHub;
use pipelines_gates::runner::{self, DirStore, Request, Settings, Source};
use pipelines_protocol::gates::{Gate, GateResult, GateStatus, GatesReport};
use pipelines_protocol::inputs::Workspace;
use serde_json::{Value, json};

type Error = Box<dyn std::error::Error>;

const FORK: &str = "agent/fixture";
const BRANCH: &str = "pipelines/run-1";
const LABEL: &str = "org_ubuntu-latest_4-core";

fn config(upstream: bool) -> String {
    let mut text = String::from(
        "repo: example/fixture\nsecurity:\n  semgrep: []\npackages:\n  pkg:\n    dir: pkg\n    \
         language: python\n    paths: [\"pkg/**\"]\n",
    );
    if upstream {
        text.push_str(
            "upstream_ci:\n  workflow: ci.yml\n  required_jobs: [CI Gate]\n  allowed_skips: [Docs]\n  \
             queue_timeout_secs: 1\n  poll_ms: 5\n",
        );
    }
    text
}

fn git(root: &Path, args: &[&str]) -> Result<String, Error> {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(root)
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A repository with a base and a head commit.
fn repo(root: &Path) -> Result<(String, String), Error> {
    std::fs::create_dir_all(root.join("pkg"))?;
    git(root, &["init", "-q"])?;
    std::fs::write(root.join("pkg/a.py"), "x = 1\n")?;
    git(root, &["add", "-A"])?;
    git(root, &["commit", "-qm", "base"])?;
    let base = git(root, &["rev-parse", "HEAD"])?;
    std::fs::write(root.join("pkg/a.py"), "x = 2\n")?;
    git(root, &["commit", "-qam", "head"])?;
    let head = git(root, &["rev-parse", "HEAD"])?;
    Ok((base, head))
}

/// What the fake answers.
#[derive(Default)]
struct Fake {
    /// Branches on the fork.
    refs: BTreeMap<String, String>,
    /// Dispatched runs: id, branch, head commit, polls so far.
    runs: Vec<(u64, String, String, u32)>,
    /// Jobs of a run at a commit, by commit.
    jobs: BTreeMap<String, Value>,
    /// The dispatch's status (204 when unset).
    dispatch_status: Option<u16>,
    /// Runs stay queued for want of a runner.
    never_start: bool,
    created: Vec<String>,
    deleted: Vec<String>,
    dispatched: Vec<String>,
}

type Shared = Arc<Mutex<Fake>>;

fn reply(status: u16, body: Value) -> Response {
    let status = StatusCode::from_u16(status).expect("status");
    if body.is_null() {
        status.into_response()
    } else {
        (status, axum::Json(body)).into_response()
    }
}

fn query(uri: &Uri, key: &str) -> Option<String> {
    uri.query()?
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")).map(str::to_owned))
}

async fn handle(State(fake): State<Shared>, method: Method, uri: Uri, body: Bytes) -> Response {
    let mut fake = fake.lock().expect("lock");
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let repo = format!("/repos/{FORK}");
    let path = uri.path().to_owned();
    if let Some(branch) = path.strip_prefix(&format!("{repo}/git/ref/heads/")) {
        return match fake.refs.get(branch) {
            Some(sha) => reply(200, json!({"object": {"sha": sha}})),
            None => reply(404, json!({"message": "Not Found"})),
        };
    }
    if path == format!("{repo}/actions/workflows/ci.yml/runs") {
        let branch = query(&uri, "branch").unwrap_or_default();
        let runs: Vec<Value> = fake
            .runs
            .iter()
            .filter(|r| r.1 == branch)
            .map(|r| json!({"id": r.0, "head_sha": r.2, "html_url": format!("https://ci/{}", r.0)}))
            .collect();
        return reply(200, json!({"workflow_runs": runs}));
    }
    if path == format!("{repo}/actions/workflows/ci.yml/dispatches") {
        let status = fake.dispatch_status.unwrap_or(204);
        if status != 204 {
            return reply(
                status,
                json!({"message": "Resource not accessible by integration"}),
            );
        }
        let branch = body["ref"].as_str().unwrap_or_default().to_owned();
        let sha = fake.refs.get(&branch).cloned().unwrap_or_default();
        let id = 100 + fake.runs.len() as u64;
        fake.runs.push((id, branch.clone(), sha, 0));
        fake.dispatched.push(branch);
        return reply(204, Value::Null);
    }
    if let Some(rest) = path.strip_prefix(&format!("{repo}/actions/runs/")) {
        let (id, jobs) = match rest.split_once('/') {
            Some((id, "jobs")) => (id, true),
            _ => (rest, false),
        };
        let id: u64 = id.parse().expect("run id");
        let never_start = fake.never_start;
        let run = fake.runs.iter_mut().find(|r| r.0 == id).expect("run");
        if jobs {
            let sha = run.2.clone();
            if never_start {
                return reply(
                    200,
                    json!({"jobs": [{"name": "Python / test", "status": "queued", "conclusion": null, "labels": [LABEL]}]}),
                );
            }
            return reply(
                200,
                json!({"jobs": fake.jobs.get(&sha).cloned().unwrap_or(json!([]))}),
            );
        }
        run.3 += 1;
        let status = if never_start {
            "queued"
        } else if run.3 >= 2 {
            "completed"
        } else {
            "in_progress"
        };
        return reply(200, json!({"id": id, "status": status}));
    }
    if path == format!("{repo}/git/refs") && method == Method::POST {
        let name = body["ref"].as_str().unwrap_or_default();
        let branch = name.trim_start_matches("refs/heads/").to_owned();
        if fake.refs.contains_key(&branch) {
            return reply(422, json!({"message": "Reference already exists"}));
        }
        fake.refs.insert(
            branch.clone(),
            body["sha"].as_str().unwrap_or_default().into(),
        );
        fake.created.push(branch);
        return reply(201, json!({}));
    }
    if let Some(branch) = path.strip_prefix(&format!("{repo}/git/refs/heads/")) {
        let branch = branch.to_owned();
        if method == Method::DELETE {
            fake.refs.remove(&branch);
            fake.deleted.push(branch);
            return reply(204, Value::Null);
        }
        fake.refs
            .insert(branch, body["sha"].as_str().unwrap_or_default().into());
        return reply(200, json!({}));
    }
    reply(
        404,
        json!({"message": format!("no route for {method} {path}")}),
    )
}

fn jobs(list: &[(&str, &str)]) -> Value {
    Value::Array(
        list.iter()
            .map(|(name, conclusion)| json!({"name": name, "status": "completed", "conclusion": conclusion}))
            .collect(),
    )
}

/// Runs `UpstreamCi` on a fresh fixture with `setup` applied to the fake, and returns the gate's
/// result and the fake.
fn gate(
    upstream: bool,
    with_access: bool,
    setup: impl FnOnce(&mut Fake, &str, &str),
) -> Result<(GateResult, Shared), Error> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("repo");
    let (base, head) = repo(&root)?;
    let configs = dir.path().join("configs");
    std::fs::create_dir_all(&configs)?;
    std::fs::write(configs.join("example__fixture.yaml"), config(upstream))?;

    let fake: Shared = Arc::default();
    {
        let mut f = fake.lock().expect("lock");
        f.refs.insert(BRANCH.into(), head.clone());
        setup(&mut f, &base, &head);
    }
    let runtime = tokio::runtime::Runtime::new()?;
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))?;
    let api = format!("http://{}", listener.local_addr()?);
    let app = axum::Router::new()
        .fallback(handle)
        .with_state(Arc::clone(&fake));
    runtime.spawn(async move { axum::serve(listener, app).await });

    let commits = Workspace {
        repo: "example/fixture".into(),
        fork: FORK.into(),
        branch: BRANCH.into(),
        base: base.clone(),
        head: head.clone(),
    };
    let out = dir.path().join("out");
    let result = runner::run(
        &Settings {
            work: dir.path().join("work"),
            config_dir: configs,
            node_dir: dir.path().join("node"),
            run_as: None,
        },
        &Source::Local(root),
        Request {
            commits: &commits,
            plan: PlanState::Absent,
            gates: &[Gate::UpstreamCi],
            tests_commit: None,
            upstream: with_access.then(|| Upstream {
                github: GitHub {
                    api,
                    git: "unused".into(),
                    agent_account: "agent".into(),
                    owner_account: "owner".into(),
                    read_token: None,
                    agent_token: Some("agent-token".into()),
                },
                fork: FORK.into(),
                branch: BRANCH.into(),
            }),
            deadline: Instant::now() + Duration::from_secs(60),
            name: "upstream",
        },
        &DirStore(out.clone()),
    )?;
    assert_eq!(result.artifacts[0].name, "gates.json");
    let report: GatesReport = serde_json::from_slice(&std::fs::read(out.join("gates.json"))?)?;
    let result = report.results.into_iter().next().ok_or("no result")?;
    assert_eq!(result.gate, Gate::UpstreamCi);
    Ok((result, fake))
}

fn ids(result: &GateResult) -> Vec<&str> {
    result.failures.iter().map(|f| f.id.as_str()).collect()
}

#[test]
fn a_green_dispatch_at_the_head_passes_and_names_its_run() -> Result<(), Error> {
    let (result, fake) = gate(true, true, |f, _, head| {
        f.jobs.insert(
            head.into(),
            jobs(&[
                ("Python / test", "success"),
                ("Docs", "skipped"),
                ("CI Gate", "success"),
            ]),
        );
    })?;
    assert_eq!(result.status, GateStatus::Passed, "{result:?}");
    assert!(
        result.summary.contains("https://ci/100"),
        "{}",
        result.summary
    );
    let fake = fake.lock().expect("lock");
    assert_eq!(fake.dispatched, vec![BRANCH.to_owned()]);
    assert!(fake.created.is_empty(), "a green run needs no base run");
    Ok(())
}

#[test]
fn a_job_the_change_broke_fails_and_the_base_branch_is_cleaned_up() -> Result<(), Error> {
    let (result, fake) = gate(true, true, |f, base, head| {
        f.jobs.insert(
            head.into(),
            jobs(&[("Python / test", "failure"), ("CI Gate", "failure")]),
        );
        f.jobs.insert(
            base.into(),
            jobs(&[("Python / test", "success"), ("CI Gate", "success")]),
        );
    })?;
    assert_eq!(result.status, GateStatus::Failed, "{result:?}");
    assert_eq!(ids(&result), vec!["upstream-ci-python-test"]);
    let fake = fake.lock().expect("lock");
    let base_branch = format!("{BRANCH}-base");
    assert_eq!(fake.created, vec![base_branch.clone()]);
    assert_eq!(fake.deleted, vec![base_branch]);
    Ok(())
}

#[test]
fn a_job_that_fails_on_the_base_too_does_not_fail_the_gate() -> Result<(), Error> {
    let (result, _) = gate(true, true, |f, base, head| {
        let broken = jobs(&[("Docs / links", "failure"), ("CI Gate", "failure")]);
        f.jobs.insert(head.into(), broken.clone());
        f.jobs.insert(base.into(), broken);
    })?;
    assert_eq!(result.status, GateStatus::Passed, "{result:?}");
    assert!(
        result
            .summary
            .contains("failing on the base too, not caused by the change: Docs / links"),
        "{}",
        result.summary
    );
    Ok(())
}

#[test]
fn a_refused_dispatch_blocks_with_the_likely_cause() -> Result<(), Error> {
    let (result, _) = gate(true, true, |f, _, _| f.dispatch_status = Some(403))?;
    assert_eq!(result.status, GateStatus::Blocked, "{result:?}");
    assert!(
        result.summary.contains("Actions are disabled on the fork"),
        "{}",
        result.summary
    );
    Ok(())
}

#[test]
fn a_run_no_runner_takes_blocks_with_the_labels_it_needs() -> Result<(), Error> {
    let (result, _) = gate(true, true, |f, _, _| f.never_start = true)?;
    assert_eq!(result.status, GateStatus::Blocked, "{result:?}");
    assert!(result.summary.contains(LABEL), "{}", result.summary);
    Ok(())
}

#[test]
fn a_run_branch_that_moved_off_the_head_blocks() -> Result<(), Error> {
    let (result, fake) = gate(true, true, |f, base, _| {
        f.refs.insert(BRANCH.into(), base.into());
    })?;
    assert_eq!(result.status, GateStatus::Blocked, "{result:?}");
    assert!(
        result.summary.contains("not the checked head"),
        "{}",
        result.summary
    );
    assert!(fake.lock().expect("lock").dispatched.is_empty());
    Ok(())
}

#[test]
fn without_access_or_config_the_gate_blocks_or_does_not_apply() -> Result<(), Error> {
    let (result, _) = gate(true, false, |_, _, _| {})?;
    assert_eq!(result.status, GateStatus::Blocked, "{result:?}");
    let (result, _) = gate(false, true, |_, _, _| {})?;
    assert_eq!(result.status, GateStatus::NotApplicable, "{result:?}");
    Ok(())
}
