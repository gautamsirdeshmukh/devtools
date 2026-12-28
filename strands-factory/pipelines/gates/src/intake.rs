//! The intake job: what a run starts from, measured from GitHub before any agent runs.
//!
//! It resolves the subject (an issue or a pull request) into the [`Intake`] every later job reads:
//! the workspace (upstream, agent fork, the run's branch, base and head), where Approve pushes,
//! and, for the owner's PR, its unresolved human review threads and failing checks; for a port,
//! the source PR's files. It then pushes the head to the run's branch on the agent fork, so every
//! executor can fetch it there. GitHub is only read, with the read token; the one write is that
//! push, with the agent token.

use std::collections::BTreeMap;
use std::process::Command;

use pipelines_protocol::inputs::{BranchRef, Pipeline, PortInput, SubjectRef, Workspace};
use pipelines_protocol::job::{JobResult, Measured, Outcome};
pub use pipelines_protocol::roles::{FailingCheck, Intake, PushTarget, ReviewThread};
use serde_json::Value;

use crate::exec::Sandbox;
use crate::git::Repo;
use crate::runner::{Settings, Store, artifact};

/// The intake job's request: the fields of [`RoleInput::Intake`](pipelines_protocol::inputs::RoleInput::Intake).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntakeInput {
    /// The pipeline the run belongs to.
    pub pipeline: Pipeline,
    /// The issue or PR.
    pub subject: SubjectRef,
    /// For a port: the language to port to.
    pub port_target: Option<String>,
    /// For a unit of an epic: the published branches of the units it depends on, merged in
    /// order onto the head before the unit starts.
    pub start_from: Vec<BranchRef>,
}

/// Where GitHub is, and the accounts and tokens intake uses.
#[derive(Clone, Debug)]
pub struct GitHub {
    /// The REST and GraphQL API root, `https://api.github.com`.
    pub api: String,
    /// The git host root, `https://github.com`.
    pub git: String,
    /// The account that owns the agent forks.
    pub agent_account: String,
    /// The owner's account, whose fork a new PR comes from.
    pub owner_account: String,
    /// A token for reads; anonymous when `None`.
    pub read_token: Option<String>,
    /// The agent token, for the push to the agent fork.
    pub agent_token: Option<String>,
}

impl GitHub {
    fn client() -> Result<reqwest::blocking::Client, String> {
        reqwest::blocking::Client::builder()
            .user_agent("strands-factory-pipelines-gates")
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())
    }

    fn request(&self, builder: reqwest::blocking::RequestBuilder) -> Result<Value, String> {
        let builder = builder
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28");
        let builder = match &self.read_token {
            Some(token) => builder.bearer_auth(token),
            None => builder,
        };
        let response = builder.send().map_err(|e| e.without_url().to_string())?;
        let status = response.status();
        let body: Value = response.json().map_err(|e| e.without_url().to_string())?;
        if !status.is_success() {
            return Err(format!(
                "GitHub answered {status}: {}",
                body["message"].as_str().unwrap_or("")
            ));
        }
        Ok(body)
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        self.request(Self::client()?.get(format!("{}{path}", self.api)))
            .map_err(|e| format!("GET {path}: {e}"))
    }

    /// Every item of a paginated list (`key` names the list in an object answer).
    fn list(&self, path: &str, key: Option<&str>) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        for page in 1..=10 {
            let sep = if path.contains('?') { '&' } else { '?' };
            let body = self.get(&format!("{path}{sep}per_page=100&page={page}"))?;
            let items = match key {
                Some(key) => body[key].as_array().cloned().unwrap_or_default(),
                None => body.as_array().cloned().unwrap_or_default(),
            };
            let done = items.len() < 100;
            out.extend(items);
            if done {
                break;
            }
        }
        Ok(out)
    }

    fn graphql(&self, query: &str, variables: &Value) -> Result<Value, String> {
        let body = self.request(
            Self::client()?
                .post(format!("{}/graphql", self.api))
                .json(&serde_json::json!({"query": query, "variables": variables})),
        )?;
        if let Some(errors) = body["errors"].as_array().filter(|e| !e.is_empty()) {
            return Err(format!(
                "GraphQL: {}",
                errors[0]["message"].as_str().unwrap_or("error")
            ));
        }
        Ok(body["data"].clone())
    }

    fn git_url(&self, repo: &str) -> String {
        format!("{}/{repo}.git", self.git.trim_end_matches('/'))
    }
}

/// The run's branch on the agent fork.
#[must_use]
pub fn run_branch(run_id: &str) -> String {
    format!("pipelines/{run_id}")
}

/// A comment or check text as one line of at most 200 characters.
#[must_use]
pub fn one_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut out: String = line.chars().take(200).collect();
    if line.chars().count() > 200 {
        out.push('…');
    }
    out
}

/// The language of a file, by extension, for a port's source.
fn language_of(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?;
    Some(match ext {
        "py" => "python",
        "ts" | "tsx" | "mts" | "cts" => "typescript",
        "rs" => "rust",
        _ => return None,
    })
}

/// What intake resolved, and the ref on the upstream that holds the head.
struct Resolved {
    intake: Intake,
    head_ref: String,
}

fn resolve(gh: &GitHub, input: &IntakeInput, run_id: &str) -> Result<Resolved, String> {
    let subject = &input.subject;
    let repo = &subject.repo;
    let wants_pr = !matches!(input.pipeline, Pipeline::Implement);
    if subject.pull_request != wants_pr {
        let kind = if wants_pr {
            "a pull request"
        } else {
            "an issue"
        };
        return Err(format!(
            "the {:?} pipeline starts from {kind}",
            input.pipeline
        ));
    }
    if !wants_pr {
        let issue = gh.get(&format!("/repos/{repo}/issues/{}", subject.number))?;
        if issue.get("pull_request").is_some() {
            return Err(format!(
                "#{} is a pull request, not an issue",
                subject.number
            ));
        }
        return fresh(
            gh,
            repo,
            run_id,
            text(&issue, &["title"]),
            text(&issue, &["html_url"]),
            None,
        );
    }
    let pr = gh.get(&format!("/repos/{repo}/pulls/{}", subject.number))?;
    let (title, url) = (text(&pr, &["title"]), text(&pr, &["html_url"]));
    if matches!(input.pipeline, Pipeline::Port) {
        if pr["merged"].as_bool() != Some(true) {
            return Err(format!(
                "the port's source PR #{} isn't merged",
                subject.number
            ));
        }
        let target = input
            .port_target
            .clone()
            .ok_or("a port needs port_target")?;
        let port = port_source(gh, repo, subject.number, target)?;
        return fresh(gh, repo, run_id, title, url, Some(port));
    }
    let head = text(&pr, &["head", "sha"]);
    let mut intake = Intake {
        workspace: workspace(gh, repo, run_id, &text(&pr, &["base", "sha"]), &head)?,
        title,
        url,
        push: PushTarget {
            repo: text(&pr, &["head", "repo", "full_name"]),
            branch: text(&pr, &["head", "ref"]),
        },
        base_branch: text(&pr, &["base", "ref"]),
        threads: Vec::new(),
        failing_checks: Vec::new(),
        port: None,
    };
    if matches!(input.pipeline, Pipeline::ReviewOwn) {
        intake.threads = review_threads(gh, repo, subject.number)?;
        intake.failing_checks = failing_checks(gh, repo, &head)?;
    }
    Ok(Resolved {
        intake,
        head_ref: format!("refs/pull/{}/head", subject.number),
    })
}

/// The string at `path` in `value`, or empty.
fn text(value: &Value, path: &[&str]) -> String {
    path.iter()
        .fold(value, |v, k| &v[*k])
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// The workspace on `repo` and the run's branch on the agent fork.
fn workspace(
    gh: &GitHub,
    repo: &str,
    run_id: &str,
    base: &str,
    head: &str,
) -> Result<Workspace, String> {
    let name = repo
        .split_once('/')
        .map(|(_, n)| n)
        .ok_or_else(|| format!("{repo} isn't owner/repo"))?;
    Ok(Workspace {
        repo: repo.to_owned(),
        fork: format!("{}/{name}", gh.agent_account),
        branch: run_branch(run_id),
        base: base.to_owned(),
        head: head.to_owned(),
    })
}

/// New work (an issue, a port): it starts from the default branch's head and goes to a new branch
/// of the owner's fork.
fn fresh(
    gh: &GitHub,
    repo: &str,
    run_id: &str,
    title: String,
    url: String,
    port: Option<PortInput>,
) -> Result<Resolved, String> {
    let default = gh.get(&format!("/repos/{repo}"))?["default_branch"]
        .as_str()
        .unwrap_or("main")
        .to_owned();
    let sha = gh.get(&format!("/repos/{repo}/branches/{default}"))?["commit"]["sha"]
        .as_str()
        .ok_or("the default branch has no commit")?
        .to_owned();
    let workspace = workspace(gh, repo, run_id, &sha, &sha)?;
    let name = repo.split_once('/').map_or(repo, |(_, n)| n);
    Ok(Resolved {
        intake: Intake {
            push: PushTarget {
                repo: format!("{}/{name}", gh.owner_account),
                branch: workspace.branch.clone(),
            },
            workspace,
            title,
            url,
            base_branch: default.clone(),
            threads: Vec::new(),
            failing_checks: Vec::new(),
            port,
        },
        head_ref: format!("refs/heads/{default}"),
    })
}

/// A port's source: the merged PR's files (not deleted ones), and the language most of them are in.
fn port_source(gh: &GitHub, repo: &str, number: u64, target: String) -> Result<PortInput, String> {
    let paths: Vec<String> = gh
        .list(&format!("/repos/{repo}/pulls/{number}/files"), None)?
        .iter()
        .filter(|f| f["status"].as_str() != Some("removed"))
        .filter_map(|f| f["filename"].as_str().map(str::to_owned))
        .collect();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for lang in paths.iter().filter_map(|p| language_of(p)) {
        *counts.entry(lang).or_default() += 1;
    }
    let source = counts
        .iter()
        .max_by_key(|(lang, n)| (**n, std::cmp::Reverse(**lang)))
        .map(|(lang, _)| (*lang).to_owned())
        .ok_or("the source PR changes no Python, TypeScript or Rust file")?;
    Ok(PortInput {
        source_language: source,
        target_language: target,
        source_paths: paths,
    })
}

const THREADS: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      reviewThreads(first: 100, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes { isResolved comments(first: 1) { nodes { databaseId body path line author { __typename login } } } }
      }
    }
  }
}";

/// The unresolved review threads a person (not a bot) started.
fn review_threads(gh: &GitHub, repo: &str, number: u64) -> Result<Vec<ReviewThread>, String> {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let mut out = Vec::new();
    let mut after = Value::Null;
    loop {
        let vars =
            serde_json::json!({"owner": owner, "name": name, "number": number, "after": after});
        let data = gh.graphql(THREADS, &vars)?;
        let threads = &data["repository"]["pullRequest"]["reviewThreads"];
        for thread in threads["nodes"].as_array().into_iter().flatten() {
            let comment = &thread["comments"]["nodes"][0];
            if thread["isResolved"].as_bool() != Some(false)
                || comment["author"]["__typename"].as_str() != Some("User")
            {
                continue;
            }
            let Some(id) = comment["databaseId"].as_u64() else {
                continue;
            };
            let place = match (comment["path"].as_str(), comment["line"].as_u64()) {
                (Some(path), Some(line)) => format!("{path}:{line} "),
                (Some(path), None) => format!("{path} "),
                _ => String::new(),
            };
            let who = comment["author"]["login"].as_str().unwrap_or("someone");
            out.push(ReviewThread {
                comment_id: id,
                summary: one_line(&format!(
                    "{place}@{who}: {}",
                    one_line(comment["body"].as_str().unwrap_or(""))
                )),
            });
        }
        if threads["pageInfo"]["hasNextPage"].as_bool() != Some(true) {
            return Ok(out);
        }
        after = threads["pageInfo"]["endCursor"].clone();
    }
}

/// The check runs and commit statuses failing on `sha`.
fn failing_checks(gh: &GitHub, repo: &str, sha: &str) -> Result<Vec<FailingCheck>, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for run in gh.list(
        &format!("/repos/{repo}/commits/{sha}/check-runs"),
        Some("check_runs"),
    )? {
        let conclusion = run["conclusion"].as_str().unwrap_or_default();
        if !matches!(conclusion, "failure" | "timed_out" | "startup_failure") {
            continue;
        }
        let name = run["name"].as_str().unwrap_or("check").to_owned();
        let title = run["output"]["title"]
            .as_str()
            .filter(|t| !t.is_empty())
            .unwrap_or(conclusion);
        out.insert(name, one_line(title));
    }
    let status = gh.get(&format!("/repos/{repo}/commits/{sha}/status"))?;
    for s in status["statuses"].as_array().into_iter().flatten() {
        let state = s["state"].as_str().unwrap_or_default();
        if !matches!(state, "failure" | "error") {
            continue;
        }
        let name = s["context"].as_str().unwrap_or("status").to_owned();
        let what = s["description"]
            .as_str()
            .filter(|d| !d.is_empty())
            .unwrap_or(state);
        out.entry(name).or_insert_with(|| one_line(what));
    }
    Ok(out
        .into_iter()
        .map(|(name, summary)| FailingCheck { name, summary })
        .collect())
}

/// Resolves the subject, pushes the head to the run's branch on the agent fork, and stores
/// `intake.json`.
///
/// # Errors
///
/// Returns why intake couldn't finish: the subject doesn't fit the pipeline, GitHub can't be
/// read, the head can't be fetched or pushed, or the store can't be written.
pub fn run(
    settings: &Settings,
    gh: &GitHub,
    input: &IntakeInput,
    run_id: &str,
    store: &dyn Store,
) -> Result<JobResult, String> {
    let Resolved {
        mut intake,
        head_ref,
    } = resolve(gh, input, run_id)?;
    let sandbox = Sandbox::new(settings.run_as, &settings.work.join("home"));
    for dir in [&settings.work, &settings.work.join("home")] {
        sandbox
            .create_dir(dir)
            .map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    let ws = &intake.workspace;
    let repo = Repo::open(
        &settings.work.join("git").join(ws.repo.replace('/', "__")),
        &sandbox,
    )
    .map_err(|e| e.to_string())?;
    if !repo.has(&ws.head) {
        repo.fetch(&gh.git_url(&ws.repo), &[&head_ref])
            .map_err(|e| e.to_string())?;
    }
    let mut head = repo
        .resolve(&ws.head)
        .map_err(|e| format!("{head_ref} doesn't hold {}: {e}", ws.head))?;
    if !input.start_from.is_empty() {
        head = start_from(&repo, gh, &head, &input.start_from)?;
        // The unit's own change is measured from its dependencies' work, not from the default
        // branch, so its diff, change map and gates cover only what it adds.
        intake.workspace.base.clone_from(&head);
        intake.workspace.head.clone_from(&head);
    }
    let ws = &intake.workspace;
    push(&repo, &gh.git_url(&ws.fork), &head, &ws.branch, gh)?;
    let body = serde_json::to_vec_pretty(&intake).map_err(|e| e.to_string())?;
    let uri = store.put("intake.json", &body, "application/json")?;
    Ok(JobResult {
        outcome: Outcome::Completed,
        measured: Measured {
            commit: Some(head),
            ..Measured::default()
        },
        claim: None,
        artifacts: vec![artifact("intake.json", uri, &body)],
    })
}

/// Merges each of `branches`, in order, onto `head` and returns the result: a branch that already
/// contains the head replaces it, one the head already contains is skipped, and any other is
/// merged with a merge commit. A conflict fails intake, naming the branch.
fn start_from(
    repo: &Repo,
    gh: &GitHub,
    head: &str,
    branches: &[BranchRef],
) -> Result<String, String> {
    let mut head = head.to_owned();
    for branch in branches {
        let name = format!("refs/heads/{}", branch.branch);
        let local = format!(
            "refs/pipelines/start-from/{}/{}",
            branch.repo, branch.branch
        );
        let fetched = git(repo, gh)
            .args(["fetch", "--quiet", "--no-tags", &gh.git_url(&branch.repo)])
            .arg(format!("+{name}:{local}"))
            .output()
            .map_err(|e| format!("git fetch: {e}"))?;
        if !fetched.status.success() {
            return Err(format!(
                "fetching {}:{}: {}",
                branch.repo,
                branch.branch,
                String::from_utf8_lossy(&fetched.stderr).trim()
            ));
        }
        let tip = git_text(repo, gh, &["rev-parse", &local])?;
        if is_ancestor(repo, gh, &head, &tip)? {
            head = tip;
        } else if !is_ancestor(repo, gh, &tip, &head)? {
            let merged = git(repo, gh)
                .args(["merge-tree", "--write-tree", &head, &tip])
                .output()
                .map_err(|e| format!("git merge-tree: {e}"))?;
            match merged.status.code() {
                Some(0) => {}
                // merge-tree exits 1 for a clean "these conflict" answer; anything else is git
                // failing to merge at all (unrelated histories, missing objects).
                Some(1) => {
                    return Err(format!(
                        "{}:{} conflicts with the units merged before it",
                        branch.repo, branch.branch
                    ));
                }
                _ => {
                    return Err(format!(
                        "merging {}:{}: {}",
                        branch.repo,
                        branch.branch,
                        String::from_utf8_lossy(&merged.stderr).trim()
                    ));
                }
            }
            let tree = String::from_utf8_lossy(&merged.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned();
            let message = format!("Merge {}:{} for this unit", branch.repo, branch.branch);
            head = git_committer(repo, gh)
                .args([
                    "commit-tree",
                    &tree,
                    "-p",
                    &head,
                    "-p",
                    &tip,
                    "-m",
                    &message,
                ])
                .output()
                .map_err(|e| format!("git commit-tree: {e}"))
                .and_then(|out| {
                    if out.status.success() {
                        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
                    } else {
                        Err(format!(
                            "git commit-tree: {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        ))
                    }
                })?;
        }
    }
    Ok(head)
}

fn is_ancestor(repo: &Repo, gh: &GitHub, ancestor: &str, of: &str) -> Result<bool, String> {
    let status = git(repo, gh)
        .args(["merge-base", "--is-ancestor", ancestor, of])
        .status()
        .map_err(|e| format!("git merge-base: {e}"))?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "git merge-base --is-ancestor {ancestor} {of} failed"
        )),
    }
}

fn git_text(repo: &Repo, gh: &GitHub, args: &[&str]) -> Result<String, String> {
    let out = git(repo, gh)
        .args(args)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// [`git`] with a fixed author and committer, for the merge commits intake makes.
fn git_committer(repo: &Repo, gh: &GitHub) -> Command {
    let mut command = git(repo, gh);
    for (key, value) in [
        ("GIT_AUTHOR_NAME", "pipelines"),
        ("GIT_AUTHOR_EMAIL", "pipelines@users.noreply.github.com"),
        ("GIT_COMMITTER_NAME", "pipelines"),
        ("GIT_COMMITTER_EMAIL", "pipelines@users.noreply.github.com"),
    ] {
        command.env(key, value);
    }
    command
}

/// Pushes `commit` to `branch` of `url`. The agent token goes to git in the runner's own
/// environment (never a command line or the sandbox user's environment). A branch that already
/// holds the commit is left alone; any other existing branch fails the push, so a retried intake
/// never rewinds a run's work.
fn push(repo: &Repo, url: &str, commit: &str, branch: &str, gh: &GitHub) -> Result<(), String> {
    let output = git(repo, gh)
        .args([
            "push",
            "--quiet",
            url,
            &format!("{commit}:refs/heads/{branch}"),
        ])
        .output()
        .map_err(|e| format!("git push: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let remote = git(repo, gh)
        .args(["ls-remote", url, &format!("refs/heads/{branch}")])
        .output()
        .map_err(|e| format!("git ls-remote: {e}"))?;
    if String::from_utf8_lossy(&remote.stdout)
        .split_whitespace()
        .next()
        == Some(commit)
    {
        return Ok(());
    }
    Err(format!(
        "pushing {commit} to {branch}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// Git on `repo` as the runner, with the agent token as an HTTP header for the git host.
fn git(repo: &Repo, gh: &GitHub) -> Command {
    let mut command = Command::new("git");
    command
        .args(["-c", "safe.directory=*", "--git-dir"])
        .arg(repo.path());
    command
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(token) = &gh.agent_token {
        command
            .env("GIT_CONFIG_COUNT", "1")
            .env(
                "GIT_CONFIG_KEY_0",
                format!("http.{}/.extraheader", gh.git.trim_end_matches('/')),
            )
            .env(
                "GIT_CONFIG_VALUE_0",
                format!(
                    "AUTHORIZATION: basic {}",
                    base64(&format!("x-access-token:{token}"))
                ),
            );
    }
    command
}

/// Standard base64, padded.
fn base64(text: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}
