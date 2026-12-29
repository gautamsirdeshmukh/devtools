//! One gates job from start to finish: fetch the commits, run the requested gates, store every
//! gate's log and the report, and describe the result by reference.

use std::path::{Path, PathBuf};
use std::time::Instant;

use pipelines_protocol::gates::{Gate, GateResult, GatesReport};
use pipelines_protocol::inputs::Workspace as Commits;
use pipelines_protocol::job::{Artifact, DiffStats, JobResult, Measured, Outcome};
use pipelines_protocol::roles::Plan;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::exec::Sandbox;
use crate::gates::{Context, PlanState, Verdict, evaluate, slug};
use crate::git::Repo;
use crate::workspace::{Setup, Workspace};

/// Where artifacts go and plans come from.
pub trait Store: Sync {
    /// Stores `body` under `key` (relative to the job's prefix) and returns its URI.
    ///
    /// # Errors
    ///
    /// Returns why the write failed.
    fn put(&self, key: &str, body: &[u8], content_type: &str) -> Result<String, String>;

    /// Reads the artifact at `uri`.
    ///
    /// # Errors
    ///
    /// Returns why the read failed.
    fn get(&self, uri: &str) -> Result<Vec<u8>, String>;
}

/// A [`Store`] in a local directory, for running the gates outside AWS.
pub struct DirStore(pub PathBuf);

impl Store for DirStore {
    fn put(&self, key: &str, body: &[u8], _content_type: &str) -> Result<String, String> {
        let path = self.0.join(key);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, body).map_err(|e| e.to_string())?;
        Ok(path.display().to_string())
    }

    fn get(&self, uri: &str) -> Result<Vec<u8>, String> {
        std::fs::read(uri.strip_prefix("file://").unwrap_or(uri)).map_err(|e| format!("{uri}: {e}"))
    }
}

/// The runner's directories and identity.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Caches, the git cache, checkouts and the sandbox user's home.
    pub work: PathBuf,
    /// Per-repository configs, `<owner>__<repo>.yaml`.
    pub config_dir: PathBuf,
    /// Node.js installs, `<dir>/<major>/bin`.
    pub node_dir: PathBuf,
    /// The uid and gid repository commands run as.
    pub run_as: Option<(u32, u32)>,
    /// The runner's own directory (job logs), which repository commands can't reach.
    pub private: PathBuf,
}

/// Where the commits come from.
#[derive(Clone, Debug)]
pub enum Source {
    /// GitHub: the upstream for the base, the fork for the head.
    GitHub,
    /// A local repository holding both commits.
    Local(PathBuf),
}

/// A gates job.
pub struct Request<'a> {
    /// The commits.
    pub commits: &'a Commits,
    /// The plan.
    pub plan: PlanState,
    /// The gates to run.
    pub gates: &'a [Gate],
    /// The commit holding only the plan's tests, which `TestsFailFirst` runs. `None` when the run
    /// wrote no tests.
    pub tests_commit: Option<&'a str>,
    /// When the report must be done.
    pub deadline: Instant,
    /// A name for the job's directory, unique among jobs (never the callback id).
    pub name: &'a str,
    /// The checks-exec session every repository command runs in; `None` runs them here (local
    /// runs and tests only: the checks runtime never does).
    pub exec: Option<std::sync::Arc<crate::remote::Exec>>,
}

/// Stores each gate's log and the report, and returns their artifacts, the report first.
fn store_report(
    store: &dyn Store,
    verdicts: Vec<(Gate, Verdict)>,
    head: &str,
    base: String,
) -> Result<Vec<Artifact>, String> {
    let mut artifacts = Vec::new();
    let mut results = Vec::new();
    for (gate, verdict) in verdicts {
        let log = combined_log(&verdict.logs);
        let log_uri = if log.is_empty() {
            None
        } else {
            let key = format!("logs/{}.log", slug(gate));
            let uri = store.put(&key, &log, "text/plain; charset=utf-8")?;
            artifacts.push(artifact(&key, uri.clone(), &log));
            Some(uri)
        };
        results.push(GateResult {
            gate,
            status: verdict.status,
            summary: verdict.summary,
            failures: verdict.failures,
            commands: verdict.commands,
            log_uri,
            notes: verdict.notes,
        });
    }
    let report = GatesReport {
        head: head.to_owned(),
        base,
        results,
    };
    let body = serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?;
    let uri = store.put("gates.json", &body, "application/json")?;
    artifacts.insert(0, artifact("gates.json", uri, &body));

    Ok(artifacts)
}

/// Reads the plan at `uri`.
///
/// # Errors
///
/// Returns why it can't be read or parsed.
pub fn load_plan(store: &dyn Store, uri: &str) -> Result<Plan, String> {
    let bytes = store.get(uri)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{uri} isn't a plan: {e}"))
}

/// The config of `repo` (`owner/repo`) in `dir`.
///
/// # Errors
///
/// Returns why there is none, or it's invalid or for another repository.
pub fn config_for(dir: &Path, repo: &str) -> Result<Config, String> {
    let path = dir.join(format!("{}.yaml", repo.replace('/', "__")));
    let config = Config::load(&path).map_err(|e| e.to_string())?;
    if config.repo != repo {
        return Err(format!(
            "{} configures {}, not {repo}",
            path.display(),
            config.repo
        ));
    }
    Ok(config)
}

/// Runs the job and stores its artifacts under `<run>/<step>/` in `store`.
///
/// # Errors
///
/// Returns why no report could be produced: no config, a commit that can't be fetched, or a
/// store that can't be written. Gates that can't run are blocked in the report instead.
pub fn run(
    settings: &Settings,
    source: &Source,
    request: Request<'_>,
    store: &dyn Store,
) -> Result<JobResult, String> {
    let commits = request.commits;
    let config = config_for(&settings.config_dir, &commits.repo)?;
    let home = settings.work.join("home");
    let sandbox = match &request.exec {
        Some(exec) => Sandbox::remote(exec.clone(), &home),
        None => Sandbox::new(settings.run_as, &home),
    };
    for dir in [&settings.work, &home, &settings.work.join("cache")] {
        sandbox
            .create_dir(dir)
            .map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    let repo = Repo::open(
        &settings
            .work
            .join("git")
            .join(commits.repo.replace('/', "__")),
        &sandbox,
    )
    .map_err(|e| e.to_string())?;
    for (remote, commit) in [
        (&commits.repo, &commits.base),
        (&commits.fork, &commits.head),
    ] {
        if repo.has(commit) && repo.mirror_has(commit) {
            continue;
        }
        let url = match source {
            Source::GitHub => format!("https://github.com/{remote}.git"),
            Source::Local(path) => path.display().to_string(),
        };
        repo.fetch(&url, &[commit])
            .map_err(|e| format!("fetching {commit} from {remote}: {e}"))?;
    }
    let base = repo
        .merge_base(&commits.base, &commits.head)
        .map_err(|e| e.to_string())?;
    let head = repo.resolve(&commits.head).map_err(|e| e.to_string())?;
    let (files, insertions, deletions) = repo.numstat(&base, &head).map_err(|e| e.to_string())?;
    let job_dir = settings.work.join("jobs").join(request.name);
    let ws = Workspace::new(Setup {
        repo: repo.clone(),
        sandbox: sandbox.clone(),
        config,
        base: base.clone(),
        head: head.clone(),
        dir: job_dir.clone(),
        logs: settings.private.join("logs").join(request.name),
        cache: settings.work.join("cache"),
        node_dir: settings.node_dir.clone(),
        deadline: request.deadline,
    })
    .map_err(|e| e.0)?;
    let tests_commit = request
        .tests_commit
        .map(|c| repo.resolve(c).map_err(|e| e.to_string()))
        .transpose()?;
    let ctx = Context::new(&ws, request.plan, tests_commit);
    let verdicts = evaluate(&ctx, request.gates);
    drop(ctx);
    sandbox.kill_all();

    let report_artifacts = store_report(store, verdicts, &head, base)?;
    remove_checkouts(&sandbox, &job_dir);
    let _ = std::fs::remove_dir_all(settings.private.join("logs").join(request.name));
    repo.prune_worktrees();
    Ok(JobResult {
        outcome: Outcome::Completed,
        measured: Measured {
            commit: Some(head),
            exit_code: None,
            hop: None,
            diff: Some(DiffStats {
                files,
                insertions,
                deletions,
            }),
        },
        claim: None,
        artifacts: report_artifacts,
    })
}

fn combined_log(logs: &[PathBuf]) -> Vec<u8> {
    let mut out = Vec::new();
    for log in logs {
        if let Ok(bytes) = std::fs::read(log) {
            out.extend_from_slice(
                format!(
                    "===== {} =====\n",
                    log.file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                )
                .as_bytes(),
            );
            out.extend_from_slice(&bytes);
        }
    }
    out
}

/// Lowercase hex of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            use std::fmt::Write;
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// The [`Artifact`] reference to `body` stored at `uri`.
#[must_use]
pub fn artifact(name: &str, uri: String, body: &[u8]) -> Artifact {
    let digest = Sha256::digest(body);
    Artifact {
        name: name.to_owned(),
        uri,
        sha256: hex(&digest),
        bytes: body.len() as u64,
    }
}

/// Deletes the job's checkouts and scratch files (as the sandbox user, who owns them) and then
/// the job directory.
fn remove_checkouts(sandbox: &Sandbox, job_dir: &Path) {
    if let Some(exec) = sandbox.exec() {
        let _ = exec.remove(job_dir);
    }
    let _ = sandbox
        .command("rm")
        .arg("-rf")
        .arg(job_dir.join("scratch"))
        .status();
    let _ = std::fs::remove_dir_all(job_dir);
}
