//! `UpstreamCi`: the repository's own CI workflow, dispatched on the agent fork's run branch at
//! the head, as the final parity check that the checks runtime's copy of CI hasn't drifted from
//! the real thing.
//!
//! The run is found by its head commit among the dispatch runs that weren't there before the
//! dispatch. A job that fails on the head runs again on the base (a temporary branch at the base
//! commit): failing there too, it predates the change and is named in the summary instead of
//! failing the gate. A run no runner picks up (the workflow asks for runner labels the fork
//! doesn't have) blocks the gate with those labels.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use reqwest::Method;
use serde_json::{Value, json};

use super::ci::slug;
use super::{Context, Tally, Verdict};
use crate::config::UpstreamCi;
use crate::intake::GitHub;

/// Where the gate dispatches: GitHub, the agent fork, and the run's branch on it.
#[derive(Clone, Debug)]
pub struct Upstream {
    /// GitHub, with the agent token (which needs Actions read/write on the fork).
    pub github: GitHub,
    /// The agent fork, `owner/repo`.
    pub fork: String,
    /// The run's branch on the fork, at the head.
    pub branch: String,
}

/// Job conclusions that fail the gate.
const FAILED: [&str; 6] = [
    "failure",
    "timed_out",
    "cancelled",
    "action_required",
    "startup_failure",
    "stale",
];

/// How long a dispatch may take to show up as a run.
const FIND_TIMEOUT: Duration = Duration::from_secs(180);

/// One job of a finished run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Job {
    pub name: String,
    pub conclusion: Option<String>,
}

/// A finished run.
#[derive(Clone, Debug)]
struct Run {
    url: String,
    jobs: Vec<Job>,
}

/// A job that fails the gate, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failing {
    pub name: String,
    pub why: String,
}

pub(super) fn upstream_ci(ctx: &Context<'_>) -> Verdict {
    let ws = ctx.ws;
    let Some(config) = &ws.config.upstream_ci else {
        return Verdict::not_applicable("the repository configures no upstream CI workflow");
    };
    let Some(upstream) = &ctx.upstream else {
        return Verdict::blocked("no GitHub access to the agent fork");
    };
    let Some(token) = upstream.github.agent_token.as_deref() else {
        return Verdict::blocked(
            "no agent token: dispatching the fork's CI needs Actions read/write",
        );
    };
    let deadline = ws
        .deadline()
        .min(Instant::now() + Duration::from_secs(config.timeout_secs));
    let client = Client {
        upstream,
        config,
        token,
        deadline,
    };
    match client.tip(&upstream.branch) {
        Ok(tip) if tip == ws.head => {}
        Ok(tip) => {
            return Verdict::blocked(format!(
                "{}:{} is at {}, not the checked head {}",
                upstream.fork,
                upstream.branch,
                short(&tip),
                short(&ws.head)
            ));
        }
        Err(reason) => return Verdict::blocked(reason),
    }
    let mut tally = Tally::default();
    tally.commands.push(client.describe(&upstream.branch));
    let head = match client.run(&upstream.branch, &ws.head) {
        Ok(run) => run,
        Err(reason) => return Verdict::blocked(reason),
    };
    let mut failing = judge(config, &head.jobs);
    let mut pre_existing = Vec::new();
    if !failing.is_empty() {
        let base_branch = format!("{}-base", upstream.branch);
        tally.commands.push(client.describe(&base_branch));
        if let Ok(base) = client.base_run(&base_branch, &ws.base) {
            let on_base = judge(config, &base.jobs);
            failing.retain(|job| {
                let old = on_base.iter().any(|b| b.name == job.name);
                if old {
                    pre_existing.push(job.name.clone());
                }
                !old
            });
        }
    }
    for job in &failing {
        tally.fail(
            format!("upstream-ci-{}", slug(&job.name)),
            format!("{}: {} ({})", job.name, job.why, head.url),
            None,
            None,
        );
    }
    let ran = head.jobs.len();
    let mut verdict = tally.finish(
        "upstream-ci",
        format!("{}: {ran} jobs passed ({})", config.workflow, head.url),
    );
    if !pre_existing.is_empty() {
        verdict.summary = format!(
            "{}; {} failing on the base too, not caused by the change: {}",
            verdict.summary,
            pre_existing.len(),
            pre_existing.join(", ")
        );
    }
    verdict
}

/// The jobs of a finished run that fail the gate: a failing conclusion, a skip the workflow
/// doesn't allow, a required job that didn't succeed or never ran. A required aggregate job's
/// failure is left out when the jobs it aggregates already explain it.
pub(crate) fn judge(config: &UpstreamCi, jobs: &[Job]) -> Vec<Failing> {
    let mut failing: Vec<Failing> = Vec::new();
    for job in jobs {
        if config.required_jobs.contains(&job.name) {
            continue;
        }
        let top = job.name.split(" / ").next().unwrap_or(&job.name);
        let why = match job.conclusion.as_deref() {
            Some("success" | "neutral") => continue,
            Some("skipped") if config.allowed_skips.iter().any(|s| s == top) => continue,
            Some("skipped") => "skipped, which the workflow doesn't allow".to_owned(),
            Some(failed) if FAILED.contains(&failed) => failed.to_owned(),
            Some(other) => format!("ended {other}"),
            None => "didn't finish".to_owned(),
        };
        failing.push(Failing {
            name: job.name.clone(),
            why,
        });
    }
    for required in &config.required_jobs {
        let why = match jobs.iter().find(|j| &j.name == required) {
            None => "never ran".to_owned(),
            Some(job) if job.conclusion.as_deref() == Some("success") => continue,
            Some(_) if !failing.is_empty() => continue,
            Some(job) => job
                .conclusion
                .clone()
                .unwrap_or_else(|| "didn't finish".into()),
        };
        failing.push(Failing {
            name: required.clone(),
            why,
        });
    }
    failing
}

fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

struct Client<'a> {
    upstream: &'a Upstream,
    config: &'a UpstreamCi,
    token: &'a str,
    deadline: Instant,
}

impl Client<'_> {
    fn call(
        &self,
        method: &Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String> {
        self.upstream
            .github
            .call(method, path, body, Some(self.token))
    }

    fn repo(&self) -> String {
        format!("/repos/{}", self.upstream.fork)
    }

    fn describe(&self, branch: &str) -> String {
        format!(
            "workflow_dispatch {} on {}:{branch}",
            self.config.workflow, self.upstream.fork
        )
    }

    fn sleep(&self) -> Result<(), String> {
        if Instant::now() >= self.deadline {
            return Err(format!(
                "{} on {} didn't finish before the deadline",
                self.config.workflow, self.upstream.fork
            ));
        }
        let left = self.deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(Duration::from_millis(self.config.poll_ms).min(left));
        Ok(())
    }

    /// The commit `branch` points at on the fork.
    fn tip(&self, branch: &str) -> Result<String, String> {
        let (status, body) = self.call(
            &Method::GET,
            &format!("{}/git/ref/heads/{branch}", self.repo()),
            None,
        )?;
        match (status, body["object"]["sha"].as_str()) {
            (200, Some(sha)) => Ok(sha.to_owned()),
            (404, _) => Err(format!(
                "the run branch {branch} isn't on {}",
                self.upstream.fork
            )),
            _ => Err(answer("reading the run branch", status, &body)),
        }
    }

    /// Dispatch runs of the workflow on `branch`: id, head commit and page.
    fn runs(&self, branch: &str) -> Result<Vec<(u64, String, String)>, String> {
        let path = format!(
            "{}/actions/workflows/{}/runs?event=workflow_dispatch&branch={branch}&per_page=50",
            self.repo(),
            self.config.workflow
        );
        let (status, body) = self.call(&Method::GET, &path, None)?;
        if status != 200 {
            return Err(answer("listing the workflow's runs", status, &body));
        }
        Ok(body["workflow_runs"]
            .as_array()
            .map(|runs| {
                runs.iter()
                    .filter_map(|run| {
                        Some((
                            run["id"].as_u64()?,
                            run["head_sha"].as_str()?.to_owned(),
                            run["html_url"].as_str().unwrap_or_default().to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Dispatches the workflow on `branch` and waits for the run at `sha` to finish.
    fn run(&self, branch: &str, sha: &str) -> Result<Run, String> {
        let before: BTreeSet<u64> = self.runs(branch)?.into_iter().map(|r| r.0).collect();
        let body = json!({"ref": branch, "inputs": self.config.inputs});
        let (status, answered) = self.call(
            &Method::POST,
            &format!(
                "{}/actions/workflows/{}/dispatches",
                self.repo(),
                self.config.workflow
            ),
            Some(&body),
        )?;
        if status != 204 {
            return Err(refused(
                &self.config.workflow,
                &self.upstream.fork,
                status,
                &answered,
            ));
        }
        let dispatched = Instant::now();
        let (id, url) = loop {
            let found = self
                .runs(branch)?
                .into_iter()
                .filter(|(id, head, _)| !before.contains(id) && head == sha)
                .max_by_key(|run| run.0);
            if let Some((id, _, url)) = found {
                break (id, url);
            }
            if dispatched.elapsed() > FIND_TIMEOUT {
                return Err(format!(
                    "the dispatched {} run at {} never appeared on {}",
                    self.config.workflow,
                    short(sha),
                    self.upstream.fork
                ));
            }
            self.sleep()?;
        };
        loop {
            let (status, run) = self.call(
                &Method::GET,
                &format!("{}/actions/runs/{id}", self.repo()),
                None,
            )?;
            if status != 200 {
                return Err(answer("reading the run", status, &run));
            }
            if run["status"] == "completed" {
                return Ok(Run {
                    url,
                    jobs: self
                        .jobs(id)?
                        .into_iter()
                        .map(|job| Job {
                            name: job["name"].as_str().unwrap_or_default().to_owned(),
                            conclusion: job["conclusion"].as_str().map(str::to_owned),
                        })
                        .collect(),
                });
            }
            if dispatched.elapsed() > Duration::from_secs(self.config.queue_timeout_secs) {
                let queued: Vec<Value> = self
                    .jobs(id)?
                    .into_iter()
                    .filter(|job| job["status"] == "queued")
                    .collect();
                if !queued.is_empty() {
                    let mut labels: BTreeSet<String> = BTreeSet::new();
                    for job in &queued {
                        for label in job["labels"].as_array().into_iter().flatten() {
                            if let Some(label) = label.as_str() {
                                labels.insert(label.to_owned());
                            }
                        }
                    }
                    return Err(format!(
                        "no runner took {} of {} jobs on {} within {}s; they need runners \
                         labelled {} ({url})",
                        queued.len(),
                        self.config.workflow,
                        self.upstream.fork,
                        self.config.queue_timeout_secs,
                        labels.into_iter().collect::<Vec<_>>().join(", ")
                    ));
                }
            }
            self.sleep()?;
        }
    }

    /// Every job of run `id`, its latest attempt.
    fn jobs(&self, id: u64) -> Result<Vec<Value>, String> {
        let mut jobs = Vec::new();
        for page in 1..=10 {
            let path = format!(
                "{}/actions/runs/{id}/jobs?filter=latest&per_page=100&page={page}",
                self.repo()
            );
            let (status, body) = self.call(&Method::GET, &path, None)?;
            if status != 200 {
                return Err(answer("listing the run's jobs", status, &body));
            }
            let items = body["jobs"].as_array().cloned().unwrap_or_default();
            let done = items.len() < 100;
            jobs.extend(items);
            if done {
                break;
            }
        }
        Ok(jobs)
    }

    /// Runs the workflow on `branch` set to `base`, and removes the branch after.
    fn base_run(&self, branch: &str, base: &str) -> Result<Run, String> {
        let refs = format!("{}/git/refs", self.repo());
        let (status, body) = self.call(
            &Method::POST,
            &refs,
            Some(&json!({"ref": format!("refs/heads/{branch}"), "sha": base})),
        )?;
        if status == 422 {
            let (status, body) = self.call(
                &Method::PATCH,
                &format!("{refs}/heads/{branch}"),
                Some(&json!({"sha": base, "force": true})),
            )?;
            if status != 200 {
                return Err(answer("moving the base branch", status, &body));
            }
        } else if status != 201 {
            return Err(answer("creating the base branch", status, &body));
        }
        let run = self.run(branch, base);
        let _ = self.call(&Method::DELETE, &format!("{refs}/heads/{branch}"), None);
        run
    }
}

fn message(body: &Value) -> &str {
    body["message"].as_str().unwrap_or("")
}

fn answer(what: &str, status: u16, body: &Value) -> String {
    format!("{what}: GitHub answered {status}: {}", message(body))
}

/// Why a dispatch was refused, for the common causes.
fn refused(workflow: &str, fork: &str, status: u16, body: &Value) -> String {
    let cause = match status {
        403 => "Actions are disabled on the fork, or the agent token lacks Actions write",
        404 => "the workflow isn't on the fork, or Actions are disabled there",
        422 => "the workflow has no workflow_dispatch trigger on that branch",
        _ => "the dispatch was refused",
    };
    format!(
        "dispatching {workflow} on {fork}: {cause} (GitHub answered {status}: {})",
        message(body)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> UpstreamCi {
        UpstreamCi {
            workflow: "ci.yml".into(),
            inputs: std::collections::BTreeMap::new(),
            required_jobs: vec!["CI Gate".into()],
            allowed_skips: vec!["Docs".into(), "Rust".into()],
            timeout_secs: 60,
            queue_timeout_secs: 60,
            poll_ms: 1,
        }
    }

    fn job(name: &str, conclusion: Option<&str>) -> Job {
        Job {
            name: name.into(),
            conclusion: conclusion.map(str::to_owned),
        }
    }

    fn names(failing: &[Failing]) -> Vec<(&str, &str)> {
        failing
            .iter()
            .map(|f| (f.name.as_str(), f.why.as_str()))
            .collect()
    }

    #[test]
    fn a_green_run_with_allowed_skips_passes() {
        let jobs = [
            job("Python / test (3.10)", Some("success")),
            job("Docs / build", Some("skipped")),
            job("Rust", Some("skipped")),
            job("CI Gate", Some("success")),
        ];
        assert_eq!(judge(&config(), &jobs), Vec::new());
    }

    #[test]
    fn a_failing_job_is_named_and_explains_the_aggregate() {
        let jobs = [
            job("Python / test (3.10)", Some("failure")),
            job("CI Gate", Some("failure")),
        ];
        assert_eq!(
            names(&judge(&config(), &jobs)),
            vec![("Python / test (3.10)", "failure")]
        );
    }

    #[test]
    fn a_skip_the_workflow_does_not_allow_fails() {
        let jobs = [
            job("Python / lint", Some("skipped")),
            job("CI Gate", Some("success")),
        ];
        assert_eq!(
            names(&judge(&config(), &jobs)),
            vec![("Python / lint", "skipped, which the workflow doesn't allow")]
        );
    }

    #[test]
    fn a_required_job_that_failed_alone_or_never_ran_fails() {
        assert_eq!(
            names(&judge(&config(), &[job("CI Gate", Some("failure"))])),
            vec![("CI Gate", "failure")]
        );
        assert_eq!(
            names(&judge(&config(), &[job("Python", Some("success"))])),
            vec![("CI Gate", "never ran")]
        );
    }

    #[test]
    fn unfinished_and_unknown_conclusions_fail() {
        let jobs = [
            job("A", None),
            job("B", Some("cancelled")),
            job("C", Some("weird")),
            job("CI Gate", Some("success")),
        ];
        assert_eq!(
            names(&judge(&config(), &jobs)),
            vec![
                ("A", "didn't finish"),
                ("B", "cancelled"),
                ("C", "ended weird")
            ]
        );
    }
}
