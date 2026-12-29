//! Intake end to end against a fake GitHub API and local bare repositories standing in for the
//! upstream and the agent fork: each pipeline's `intake.json`, and the head pushed to the run's
//! branch on the fork.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use axum::extract::State;
use axum::http::Uri;
use pipelines_gates::intake::{
    self, FailingCheck, GitHub, Intake, IntakeInput, PushTarget, ReviewThread,
};
use pipelines_gates::runner::{DirStore, Settings};
use pipelines_protocol::inputs::{BranchRef, Pipeline, SubjectRef};
use pipelines_protocol::job::Outcome;
use serde_json::{Value, json};

type Error = Box<dyn std::error::Error>;

fn git(dir: &Path, args: &[&str]) -> Result<String, Error> {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The upstream (`up/sdk`, with `main` and PR 7's head ref) and an empty agent fork
/// (`agent/sdk`), as bare repositories under `<root>/git`. Returns (main, PR head) commits.
fn repos(root: &Path) -> Result<(String, String), Error> {
    let work = root.join("work-tree");
    std::fs::create_dir_all(&work)?;
    git(&work, &["init", "-q", "-b", "main"])?;
    std::fs::write(work.join("a.py"), "x = 1\n")?;
    git(&work, &["add", "-A"])?;
    git(&work, &["commit", "-q", "-m", "base"])?;
    let main = git(&work, &["rev-parse", "HEAD"])?;
    std::fs::write(work.join("a.py"), "x = 2\n")?;
    git(&work, &["commit", "-qam", "pr"])?;
    let pr_head = git(&work, &["rev-parse", "HEAD"])?;
    for repo in ["up/sdk", "agent/sdk"] {
        let bare = root.join("git").join(format!("{repo}.git"));
        std::fs::create_dir_all(&bare)?;
        git(&bare, &["init", "-q", "--bare", "-b", "main"])?;
    }
    let up = root.join("git/up/sdk.git").display().to_string();
    git(
        &work,
        &[
            "push",
            "-q",
            &up,
            &format!("{main}:refs/heads/main"),
            &format!("{pr_head}:refs/pull/7/head"),
        ],
    )?;
    Ok((main, pr_head))
}

async fn route(State(routes): State<Arc<HashMap<String, Value>>>, uri: Uri) -> axum::Json<Value> {
    axum::Json(
        routes
            .get(uri.path())
            .cloned()
            .unwrap_or_else(|| json!({"message": "Not Found"})),
    )
}

/// A fake GitHub API serving `routes` (by path), on a background thread. Returns its root.
fn github(routes: HashMap<String, Value>) -> Result<String, Error> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Runtime::new() else {
            return;
        };
        runtime.block_on(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                return;
            };
            let app = axum::Router::new()
                .fallback(route)
                .with_state(Arc::new(routes));
            let _ = axum::serve(listener, app).await;
        });
    });
    Ok(format!("http://{addr}"))
}

fn routes(main: &str, pr_head: &str) -> HashMap<String, Value> {
    let pr = |merged: bool| {
        json!({
            "title": "Fix streaming", "html_url": "https://github.com/up/sdk/pull/7", "merged": merged,
            "base": {"ref": "main", "sha": main},
            "head": {"ref": "fix-stream", "sha": pr_head, "repo": {"full_name": "owner/sdk"}},
        })
    };
    HashMap::from([
        ("/repos/up/sdk".into(), json!({"default_branch": "main"})),
        (
            "/repos/up/sdk/branches/main".into(),
            json!({"commit": {"sha": main}}),
        ),
        (
            "/repos/up/sdk/issues/3".into(),
            json!({"title": "Streams stall", "html_url": "https://github.com/up/sdk/issues/3"}),
        ),
        (
            "/repos/up/sdk/issues/7".into(),
            json!({"title": "Fix streaming", "pull_request": {}}),
        ),
        ("/repos/up/sdk/pulls/7".into(), pr(false)),
        ("/repos/up/sdk/pulls/9".into(), pr(true)),
        (
            "/repos/up/sdk/pulls/9/files".into(),
            json!([
                {"filename": "strands-py/src/strands/a.py", "status": "modified"},
                {"filename": "strands-py/tests/test_a.py", "status": "added"},
                {"filename": "strands-py/src/strands/old.py", "status": "removed"},
                {"filename": "docs/a.md", "status": "modified"},
            ]),
        ),
        (
            "/graphql".into(),
            json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
                "pageInfo": {"hasNextPage": false, "endCursor": null},
                "nodes": [
                    {"isResolved": false, "comments": {"nodes": [{"databaseId": 11, "body": "\n  This retries forever.\nSecond line", "path": "src/a.py", "line": 4, "author": {"__typename": "User", "login": "maintainer"}}]}},
                    {"isResolved": true, "comments": {"nodes": [{"databaseId": 12, "body": "done", "author": {"__typename": "User", "login": "maintainer"}}]}},
                    {"isResolved": false, "comments": {"nodes": [{"databaseId": 13, "body": "lint", "author": {"__typename": "Bot", "login": "bot"}}]}},
                ],
            }}}}}),
        ),
        (
            format!("/repos/up/sdk/commits/{pr_head}/check-runs"),
            json!({"check_runs": [
                {"name": "Python / Lint", "conclusion": "failure", "output": {"title": "ruff: 2 errors"}},
                {"name": "TypeScript", "conclusion": "success", "output": {"title": ""}},
                {"name": "Rust", "conclusion": "timed_out", "output": {"title": null}},
            ]}),
        ),
        (
            format!("/repos/up/sdk/commits/{pr_head}/status"),
            json!({"statuses": [{"context": "codecov/patch", "state": "failure", "description": "60% of diff hit"}, {"context": "ok", "state": "success"}]}),
        ),
    ])
}

struct Fixture {
    _tmp: tempfile::TempDir,
    root: std::path::PathBuf,
    gh: GitHub,
    main: String,
    pr_head: String,
}

fn fixture() -> Result<Fixture, Error> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().to_path_buf();
    let (main, pr_head) = repos(&root)?;
    let gh = GitHub {
        api: github(routes(&main, &pr_head))?,
        git: format!("file://{}", root.join("git").display()),
        agent_account: "agent".into(),
        owner_account: "owner".into(),
        read_token: Some("read".into()),
        agent_token: None,
    };
    Ok(Fixture {
        _tmp: tmp,
        root,
        gh,
        main,
        pr_head,
    })
}

/// Pushes a branch to the agent fork: `main` plus `files` (path, content), committed.
fn unit_branch(f: &Fixture, branch: &str, files: &[(&str, &str)]) -> Result<String, Error> {
    let work = f.root.join(format!("unit-{branch}"));
    git(
        &f.root,
        &[
            "clone",
            "-q",
            "git/up/sdk.git",
            work.to_str().ok_or("path")?,
        ],
    )?;
    for (path, content) in files {
        std::fs::write(work.join(path), content)?;
    }
    git(&work, &["add", "-A"])?;
    git(&work, &["commit", "-qm", branch])?;
    let fork = f.root.join("git/agent/sdk.git").display().to_string();
    git(
        &work,
        &["push", "-q", &fork, &format!("HEAD:refs/heads/{branch}")],
    )?;
    git(&work, &["rev-parse", "HEAD"])
}

fn run_from(f: &Fixture, run_id: &str, branches: &[&str]) -> Result<Intake, String> {
    let settings = Settings {
        work: f.root.join("work"),
        config_dir: f.root.join("configs"),
        node_dir: f.root.join("node"),
        run_as: None,
        private: f.root.join("private"),
    };
    let input = IntakeInput {
        pipeline: Pipeline::Implement,
        subject: SubjectRef {
            repo: "up/sdk".into(),
            number: 3,
            pull_request: false,
        },
        port_target: None,
        start_from: branches
            .iter()
            .map(|b| BranchRef {
                repo: "agent/sdk".into(),
                branch: (*b).into(),
            })
            .collect(),
    };
    let out = f.root.join("out").join(run_id);
    intake::run(&settings, &f.gh, &input, run_id, &DirStore(out.clone()))?;
    let body = std::fs::read(out.join("intake.json")).map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

#[test]
fn a_unit_starts_from_its_dependencies_published_branches() -> Result<(), Error> {
    let f = fixture()?;
    let one = unit_branch(&f, "unit-one", &[("b.py", "b = 1\n")])?;
    unit_branch(&f, "unit-two", &[("c.py", "c = 1\n")])?;

    // One dependency: the unit starts at its tip, and measures its change from there.
    let single = run_from(&f, "run-u1", &["unit-one"])?;
    assert_eq!(
        (
            single.workspace.base.as_str(),
            single.workspace.head.as_str()
        ),
        (one.as_str(), one.as_str())
    );
    assert_eq!(fork_branch(&f, "pipelines/run-u1")?, one);

    // Two independent dependencies: merged, so both units' files are in the start commit.
    let both = run_from(&f, "run-u2", &["unit-one", "unit-two"])?;
    assert_eq!(both.workspace.base, both.workspace.head);
    let fork = f.root.join("git/agent/sdk.git");
    let files = git(&fork, &["ls-tree", "--name-only", &both.workspace.head])?;
    assert!(files.contains("b.py") && files.contains("c.py"), "{files}");
    let parents = git(
        &fork,
        &["rev-list", "--parents", "-n1", &both.workspace.head],
    )?;
    assert_eq!(
        parents.split_whitespace().count(),
        3,
        "a merge commit: {parents}"
    );
    Ok(())
}

#[test]
fn conflicting_dependencies_fail_intake_naming_the_branch() -> Result<(), Error> {
    let f = fixture()?;
    unit_branch(&f, "unit-x", &[("a.py", "x = 10\n")])?;
    unit_branch(&f, "unit-y", &[("a.py", "x = 20\n")])?;
    let error = run_from(&f, "run-u3", &["unit-x", "unit-y"])
        .err()
        .unwrap_or_default();
    assert!(error.contains("agent/sdk:unit-y conflicts"), "{error}");
    Ok(())
}

#[test]
fn a_dependency_git_cannot_merge_fails_with_gits_reason_not_as_a_conflict() -> Result<(), Error> {
    let f = fixture()?;
    // A root commit shares no history with upstream: git refuses the merge outright.
    let work = f.root.join("unit-orphan");
    std::fs::create_dir_all(&work)?;
    git(&work, &["init", "-q", "-b", "main"])?;
    std::fs::write(work.join("b.py"), "y = 1\n")?;
    git(&work, &["add", "-A"])?;
    git(&work, &["commit", "-qm", "orphan"])?;
    let fork = f.root.join("git/agent/sdk.git").display().to_string();
    git(&work, &["push", "-q", &fork, "HEAD:refs/heads/unit-z"])?;
    let error = run_from(&f, "run-u4", &["unit-z"])
        .err()
        .unwrap_or_default();
    assert!(error.contains("merging agent/sdk:unit-z"), "{error}");
    assert!(error.contains("unrelated histories"), "{error}");
    assert!(!error.contains("conflicts"), "{error}");
    Ok(())
}

fn run(
    f: &Fixture,
    pipeline: Pipeline,
    number: u64,
    pull_request: bool,
    port_target: Option<&str>,
    run_id: &str,
) -> Result<Intake, String> {
    let settings = Settings {
        work: f.root.join("work"),
        config_dir: f.root.join("configs"),
        node_dir: f.root.join("node"),
        run_as: None,
        private: f.root.join("private"),
    };
    let input = IntakeInput {
        pipeline,
        subject: SubjectRef {
            repo: "up/sdk".into(),
            number,
            pull_request,
        },
        port_target: port_target.map(str::to_owned),
        start_from: Vec::new(),
    };
    let out = f.root.join("out").join(run_id);
    let result = intake::run(&settings, &f.gh, &input, run_id, &DirStore(out.clone()))?;
    assert_eq!(result.outcome, Outcome::Completed);
    assert_eq!(result.artifacts[0].name, "intake.json");
    let body = std::fs::read(out.join("intake.json")).map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

fn fork_branch(f: &Fixture, branch: &str) -> Result<String, Error> {
    git(
        &f.root.join("git/agent/sdk.git"),
        &["rev-parse", &format!("refs/heads/{branch}")],
    )
}

#[test]
fn an_issue_starts_from_the_default_branch_on_a_new_owner_branch() -> Result<(), Error> {
    let f = fixture()?;
    let intake = run(&f, Pipeline::Implement, 3, false, None, "run-1")?;
    assert_eq!(intake.workspace.repo, "up/sdk");
    assert_eq!(intake.workspace.fork, "agent/sdk");
    assert_eq!(intake.workspace.branch, "pipelines/run-1");
    assert_eq!(
        (
            intake.workspace.base.as_str(),
            intake.workspace.head.as_str()
        ),
        (f.main.as_str(), f.main.as_str())
    );
    assert_eq!(intake.title, "Streams stall");
    assert_eq!(
        intake.push,
        PushTarget {
            repo: "owner/sdk".into(),
            branch: "pipelines/run-1".into()
        }
    );
    assert_eq!(intake.base_branch, "main");
    assert!(intake.threads.is_empty() && intake.failing_checks.is_empty() && intake.port.is_none());
    assert_eq!(fork_branch(&f, "pipelines/run-1")?, f.main);
    Ok(())
}

#[test]
fn the_owners_pr_brings_its_head_threads_and_failing_checks() -> Result<(), Error> {
    let f = fixture()?;
    let intake = run(&f, Pipeline::ReviewOwn, 7, true, None, "run-2")?;
    assert_eq!(
        (
            intake.workspace.base.as_str(),
            intake.workspace.head.as_str()
        ),
        (f.main.as_str(), f.pr_head.as_str())
    );
    assert_eq!(
        intake.push,
        PushTarget {
            repo: "owner/sdk".into(),
            branch: "fix-stream".into()
        }
    );
    assert_eq!(
        intake.threads,
        vec![ReviewThread {
            comment_id: 11,
            summary: "src/a.py:4 @maintainer: This retries forever.".into()
        }]
    );
    assert_eq!(
        intake.failing_checks,
        vec![
            FailingCheck {
                name: "Python / Lint".into(),
                summary: "ruff: 2 errors".into()
            },
            FailingCheck {
                name: "Rust".into(),
                summary: "timed_out".into()
            },
            FailingCheck {
                name: "codecov/patch".into(),
                summary: "60% of diff hit".into()
            },
        ]
    );
    assert_eq!(
        fork_branch(&f, "pipelines/run-2")?,
        f.pr_head,
        "the PR head is on the fork"
    );

    // Someone else's PR: same workspace, no threads or checks.
    let others = run(&f, Pipeline::ReviewOthers, 7, true, None, "run-3")?;
    assert!(others.threads.is_empty() && others.failing_checks.is_empty());
    Ok(())
}

#[test]
fn a_port_resolves_its_source_from_the_merged_pr() -> Result<(), Error> {
    let f = fixture()?;
    let intake = run(&f, Pipeline::Port, 9, true, Some("rust"), "run-4")?;
    let port = intake.port.ok_or("no port")?;
    assert_eq!(port.source_language, "python");
    assert_eq!(port.target_language, "rust");
    assert_eq!(
        port.source_paths,
        [
            "strands-py/src/strands/a.py",
            "strands-py/tests/test_a.py",
            "docs/a.md"
        ]
    );
    assert_eq!(
        intake.workspace.head, f.main,
        "a port starts from the default branch"
    );
    assert_eq!(intake.push.repo, "owner/sdk");
    assert!(
        run(&f, Pipeline::Port, 7, true, Some("rust"), "run-5")
            .is_err_and(|e| e.contains("isn't merged"))
    );
    assert!(
        run(&f, Pipeline::Port, 9, true, None, "run-6").is_err_and(|e| e.contains("port_target"))
    );
    Ok(())
}

#[test]
fn subjects_must_fit_the_pipeline_and_retries_never_rewind_the_fork() -> Result<(), Error> {
    let f = fixture()?;
    assert!(
        run(&f, Pipeline::Implement, 7, true, None, "r")
            .is_err_and(|e| e.contains("starts from an issue"))
    );
    assert!(
        run(&f, Pipeline::ReviewOwn, 3, false, None, "r")
            .is_err_and(|e| e.contains("starts from a pull request"))
    );

    run(&f, Pipeline::Implement, 3, false, None, "run-7")?;
    run(&f, Pipeline::Implement, 3, false, None, "run-7")
        .map_err(|e| format!("a retry is idempotent: {e}"))?;
    // The run's branch moved on (an agent pushed work); a retried intake must not rewind it.
    let fork = f.root.join("git/agent/sdk.git");
    let spec = format!("{}:refs/heads/pipelines/run-8", f.pr_head);
    git(
        &f.root.join("git/up/sdk.git"),
        &["push", "-q", &fork.display().to_string(), &spec],
    )?;
    assert!(
        run(&f, Pipeline::Implement, 3, false, None, "run-8").is_err_and(|e| e.contains("pushing"))
    );
    assert_eq!(fork_branch(&f, "pipelines/run-8")?, f.pr_head);
    Ok(())
}

#[test]
fn one_line_keeps_the_first_line_and_caps_its_length() {
    assert_eq!(intake::one_line("\n\n  first  \nsecond"), "first");
    let long = "x".repeat(250);
    assert_eq!(intake::one_line(&long).chars().count(), 201);
}
