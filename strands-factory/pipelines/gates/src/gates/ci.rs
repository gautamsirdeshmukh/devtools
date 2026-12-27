//! `RepoCi`, `VersionMatrix` and Integration: the repository's own CI jobs, its version matrix, and
//! its live-model suites, for every affected package.

use crate::config::{Job, Package, Step, Toolchain, any_matches};
use crate::exec::Sandbox;
use crate::results::{Origin, Status};
use crate::workspace::{Blocked, Workspace};

use super::{Context, Tally, Verdict, read_results};

/// A finished CI-style job.
struct Ran {
    commands: Vec<String>,
    log: std::path::PathBuf,
    failed: Option<(String, String)>,
}

/// Runs `steps` in a fresh head checkout.
fn run_job(
    ws: &Workspace,
    package_name: &str,
    package: &Package,
    label: &str,
    toolchain: &Toolchain,
    steps: &[Step],
    vars: &[(&str, &str)],
) -> Result<Ran, Blocked> {
    run_job_at(
        ws,
        &ws.head,
        package_name,
        package,
        label,
        toolchain,
        steps,
        vars,
    )
}

/// Runs `steps` in a fresh checkout of `commit`.
#[allow(clippy::too_many_arguments)] // reason: run_job's arguments plus the commit
fn run_job_at(
    ws: &Workspace,
    commit: &str,
    package_name: &str,
    package: &Package,
    label: &str,
    toolchain: &Toolchain,
    steps: &[Step],
    vars: &[(&str, &str)],
) -> Result<Ran, Blocked> {
    let mut job = ws.job(package_name, commit, label, toolchain, &package.dir)?;
    let failed = job.run_steps(steps, vars)?;
    Ok(Ran {
        commands: job.commands.clone(),
        log: job.log.clone(),
        failed: failed.map(|(script, outcome)| (script, outcome.describe())),
    })
}

pub(super) fn slug(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn first_line(script: &str) -> &str {
    script
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(script)
        .trim()
}

/// `RepoCi`: every CI job of every affected package, each in a fresh checkout of the head, plus
/// the package's unit suite. A job that fails on the head runs again on the base: when it fails
/// at the same step there, the failure predates the change (an upstream that moved, a broken
/// main) and is reported in the summary instead of failing the gate.
pub(super) fn repo_ci(ctx: &Context<'_>) -> Verdict {
    let ws = ctx.ws;
    let mut tally = Tally::default();
    let mut ran = 0usize;
    let mut pre_existing = Vec::new();
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for (name, package) in ctx.affected() {
            for job in package.ci.iter().filter(|j| applies(j, &ws.changed)) {
                handles.push((
                    name,
                    job.name.as_str(),
                    scope.spawn(move || {
                        run_job(
                            ws,
                            name,
                            package,
                            &slug(&job.name),
                            &job.toolchain,
                            &job.steps,
                            &[],
                        )
                    }),
                ));
            }
        }
        let suites: Vec<_> = ctx
            .affected()
            .filter(|(_, p)| p.suite.is_some())
            .map(|(name, _)| (name, scope.spawn(move || ctx.head_suite(name).map(|_| ()))))
            .collect();
        for (name, ci_job, handle) in handles {
            ran += 1;
            match handle.join() {
                Ok(Ok(result)) => {
                    tally.ran(&result.commands, &result.log);
                    if let Some((script, outcome)) = result.failed {
                        if fails_on_base(ws, ctx, name, ci_job, &script, &mut tally) {
                            pre_existing.push(format!("{name} / {ci_job}"));
                            continue;
                        }
                        let job = ci_job;
                        tally.fail(
                            format!("repo-ci-{name}-{}", slug(job)),
                            format!(
                                "{name} / {job}: `{}` failed ({outcome})",
                                first_line(&script)
                            ),
                            None,
                            None,
                        );
                    }
                }
                Ok(Err(Blocked(reason))) => tally.block(format!("{name} / {ci_job}: {reason}")),
                Err(_) => tally.block(format!("{name} / {ci_job}: the job's runner panicked")),
            }
        }
        for (name, handle) in suites {
            let _ = handle.join();
            let Some(run) = ctx.head_suite(name) else {
                continue;
            };
            ran += 1;
            suite_failure(name, run, &mut tally);
        }
    });
    if ran == 0 {
        return Verdict::not_applicable("the change affects no package with CI jobs");
    }
    let packages: Vec<&str> = ctx.affected().map(|(n, _)| n.as_str()).collect();
    let mut verdict = tally.finish(
        "repo-ci",
        format!("{ran} jobs passed ({})", packages.join(", ")),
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

/// Whether the CI job `ci_job` of `name`, which failed at `script` on the head, fails at the same
/// step on the base.
fn fails_on_base(
    ws: &Workspace,
    ctx: &Context<'_>,
    name: &str,
    ci_job: &str,
    script: &str,
    tally: &mut Tally,
) -> bool {
    let Some(package) = ctx.ws.config.packages.get(name) else {
        return false;
    };
    let Some(job) = package.ci.iter().find(|j| j.name == ci_job) else {
        return false;
    };
    let label = format!("{}-base", slug(&job.name));
    match run_job_at(
        ws,
        &ws.base,
        name,
        package,
        &label,
        &job.toolchain,
        &job.steps,
        &[],
    ) {
        Ok(base) => {
            tally.ran(&base.commands, &base.log);
            base.failed.is_some_and(|(failed, _)| failed == script)
        }
        Err(_) => false,
    }
}

/// Records the head suite's run, and a failure naming its failing tests when it failed.
fn suite_failure(name: &str, run: &super::SuiteRun, tally: &mut Tally) {
    tally.ran_suite(run);
    let Ok(output) = &run.output else { return };
    let Some((script, outcome)) = &output.failed else {
        return;
    };
    let failing: Vec<String> = output.results.as_ref().map_or_else(
        |_| Vec::new(),
        |r| {
            r.tests
                .iter()
                .filter(|(_, s)| **s == Status::Failed)
                .map(|(k, _)| k.to_string())
                .collect()
        },
    );
    let detail = match failing.len() {
        0 => String::new(),
        n => {
            let shown: Vec<&str> = failing.iter().take(10).map(String::as_str).collect();
            let more = if n > shown.len() { ", …" } else { "" };
            format!(
                "; {n} failing test{}: {}{more}",
                if n == 1 { "" } else { "s" },
                shown.join(", ")
            )
        }
    };
    tally.fail(
        format!("repo-ci-{name}-suite"),
        format!(
            "{name} / suite: `{}` failed ({}){detail}",
            first_line(script),
            outcome.describe()
        ),
        None,
        None,
    );
}

fn applies(job: &Job, changed: &[String]) -> bool {
    job.if_changed.is_empty() || any_matches(&job.if_changed, changed)
}

/// `VersionMatrix`: every Python or Node.js version an affected package's CI matrix lists.
pub(super) fn version_matrix(ctx: &Context<'_>) -> Verdict {
    let ws = ctx.ws;
    let mut tally = Tally::default();
    let mut entries = Vec::new();
    for (name, package) in ctx.affected() {
        let Some(matrix) = &package.matrix else {
            continue;
        };
        let (key, versions) = if matrix.python.is_empty() {
            ("node", &matrix.node)
        } else {
            ("python", &matrix.python)
        };
        for version in versions {
            let mut toolchain = matrix.toolchain.clone();
            if key == "python" {
                toolchain.python = Some(version.clone());
            } else {
                toolchain.node = Some(version.clone());
            }
            entries.push((
                name,
                package,
                key,
                version.as_str(),
                toolchain,
                &matrix.steps,
            ));
        }
    }
    if entries.is_empty() {
        return Verdict::not_applicable("the change affects no package with a version matrix");
    }
    let total = entries.len();
    std::thread::scope(|scope| {
        let handles: Vec<_> = entries
            .iter()
            .map(|(name, package, key, version, toolchain, steps)| {
                let label = format!("{key}{version}");
                let handle = scope.spawn(move || {
                    run_job(
                        ws,
                        name,
                        package,
                        &label,
                        toolchain,
                        steps,
                        &[(key, version)],
                    )
                });
                (name, key, version, handle)
            })
            .collect();
        for (name, key, version, handle) in handles {
            match handle.join() {
                Ok(Ok(result)) => {
                    tally.ran(&result.commands, &result.log);
                    if let Some((script, outcome)) = result.failed {
                        tally.fail(
                            format!("version-matrix-{name}-{key}{version}"),
                            format!(
                                "{name} on {key} {version}: `{}` failed ({outcome})",
                                first_line(&script)
                            ),
                            None,
                            None,
                        );
                    }
                }
                Ok(Err(Blocked(reason))) => {
                    tally.block(format!("{name} on {key} {version}: {reason}"));
                }
                Err(_) => tally.block(format!("{name} on {key} {version}: the runner panicked")),
            }
        }
    });
    tally.finish("version-matrix", format!("{total} matrix entries passed"))
}

/// Integration: the live-model suite of every affected package that has one, with the runner's
/// AWS credentials.
pub(super) fn integration(ctx: &Context<'_>) -> Verdict {
    let ws = ctx.ws;
    let suites: Vec<_> = ctx
        .affected()
        .filter_map(|(name, package)| package.integration.as_ref().map(|i| (name, package, i)))
        .collect();
    if suites.is_empty() {
        return Verdict::not_applicable("the change affects no package with an integration suite");
    }
    let credentials = Sandbox::credentials();
    let mut tally = Tally::default();
    let mut summaries = Vec::new();
    std::thread::scope(|scope| {
        let handles: Vec<_> = suites
            .iter()
            .map(|&(name, package, integration)| {
                let credentials = &credentials;
                let handle = scope.spawn(move || -> Result<_, Blocked> {
                    let suite = &integration.suite;
                    let mut job = ws.job(
                        name,
                        &ws.head,
                        "integration",
                        &suite.toolchain,
                        &package.dir,
                    )?;
                    let mut failed = job.run_steps(&suite.setup, &[])?;
                    if failed.is_none() {
                        let outcome = job.run_with(&suite.run, None, credentials, None)?;
                        failed = (!outcome.success()).then(|| (suite.run.clone(), outcome));
                    }
                    let root = job.root.clone();
                    let exists = |p: &str| root.join(p).exists();
                    let origin = Origin {
                        dir: &job.dir_rel,
                        exists: &exists,
                    };
                    let results = read_results(suite, &job.dir(), &job.log, &origin);
                    Ok((job.commands.clone(), job.log.clone(), failed, results))
                });
                (name, handle)
            })
            .collect();
        for (name, handle) in handles {
            match handle.join() {
                Ok(Ok((commands, log, failed, results))) => {
                    tally.ran(&commands, &log);
                    let failing: Vec<String> = results
                        .as_ref()
                        .map(|r| {
                            r.tests
                                .iter()
                                .filter(|(_, s)| **s == Status::Failed)
                                .map(|(k, _)| k.to_string())
                                .collect()
                        })
                        .unwrap_or_default();
                    for test in &failing {
                        let path =
                            crate::selection::split(test.rsplit("] ").next().unwrap_or(test))
                                .map(|(f, _)| f);
                        tally.fail(
                            format!("integration-{test}"),
                            format!("{test} failed"),
                            path,
                            None,
                        );
                    }
                    match (&failed, failing.is_empty()) {
                        (Some((script, outcome)), true) => tally.fail(
                            format!("integration-{name}"),
                            format!(
                                "{name}: `{}` failed ({})",
                                first_line(script),
                                outcome.describe()
                            ),
                            None,
                            None,
                        ),
                        _ => {
                            if let Ok(results) = &results {
                                summaries.push(format!("{name}: {}", results.summary()));
                            }
                        }
                    }
                }
                Ok(Err(Blocked(reason))) => tally.block(format!("{name} integration: {reason}")),
                Err(_) => tally.block(format!("{name} integration: the runner panicked")),
            }
        }
    });
    tally.finish("integration", summaries.join("; "))
}
