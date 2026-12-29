//! Mutation: mutants of the changed lines only, each of which some test must kill.
//!
//! Python runs cosmic-ray one mutant at a time across worker checkouts, each mutant against only
//! the tests that cover its lines (from the head suite's coverage contexts); a mutant on a line no
//! test runs survives without a run. TypeScript runs Stryker with `--mutate` ranges of the changed
//! lines and an incremental file kept for the session. Rust runs `cargo mutants --in-diff`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use crate::config::{Mutation, Package, Suite};
use crate::coverage::FileCoverage;
use crate::git::ChangedFile;
use crate::selection::quote;
use crate::workspace::{Blocked, Workspace, substitute};

use super::{Context, Tally, Verdict};

/// A mutant no test killed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Survivor {
    /// Stable within the run: `mutant-<path>:<line>:<what>`.
    pub id: String,
    /// The file, repository-relative.
    pub path: String,
    /// The mutated line.
    pub line: u32,
    /// What the mutant changed and why it survived.
    pub message: String,
}

/// Mutation of every affected package with changed implementation lines.
pub(super) fn mutation(ctx: &Context<'_>) -> Verdict {
    let mut tally = Tally::default();
    let mut tested = 0usize;
    let mut considered = false;
    for (name, package) in ctx.affected() {
        let files: Vec<&ChangedFile> = ctx
            .changed_sources(package)
            .into_iter()
            .filter(|f| !f.lines.is_empty())
            .collect();
        if files.is_empty() {
            continue;
        }
        considered = true;
        let (Some(mutation), Some(suite)) = (&package.mutation, &package.suite) else {
            tally.block(format!(
                "{name}: changed sources, but no mutation tool is configured"
            ));
            continue;
        };
        let result = match mutation {
            Mutation::CosmicRay {
                test,
                workers,
                timeout_secs,
            } => cosmic_ray(
                ctx,
                name,
                package,
                &files,
                test,
                *workers,
                Duration::from_secs(*timeout_secs),
                &mut tally,
            ),
            Mutation::Stryker { args } => {
                stryker(ctx.ws, name, package, suite, &files, args, &mut tally)
            }
            Mutation::CargoMutants { args } => {
                cargo_mutants(ctx.ws, name, package, suite, args, &mut tally)
            }
        };
        match result {
            Ok((count, survivors)) => {
                tested += count;
                for s in survivors {
                    tally.fail(s.id, s.message, Some(&s.path), Some(s.line));
                }
            }
            Err(Blocked(reason)) => tally.block(format!("{name}: {reason}")),
        }
    }
    if !considered {
        return Verdict::not_applicable("no changed implementation source lines");
    }
    tally.finish(
        "mutant",
        format!("{tested} mutants of the changed lines, all killed"),
    )
}

/// A cosmic-ray mutation from `cosmic-ray dump`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mutant {
    /// The module path as cosmic-ray saw it (relative to the package directory).
    pub module: String,
    /// The operator.
    pub operator: String,
    /// Which occurrence of the operator in the module.
    pub occurrence: u64,
    /// The first and last mutated lines.
    pub lines: (u32, u32),
    /// The column.
    pub column: u32,
}

/// The mutations in `cosmic-ray dump` output that touch `changed` lines of their module, where
/// `changed` is keyed by module path.
#[must_use]
pub fn parse_dump(dump: &str, changed: &BTreeMap<String, BTreeSet<u32>>) -> Vec<Mutant> {
    let mut out = Vec::new();
    for line in dump.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        for m in value[0]["mutations"].as_array().into_iter().flatten() {
            let pos = |key: &str, i: usize| {
                m[key][i]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(0)
            };
            let mutant = Mutant {
                module: m["module_path"].as_str().unwrap_or_default().to_owned(),
                operator: m["operator_name"].as_str().unwrap_or_default().to_owned(),
                occurrence: m["occurrence"].as_u64().unwrap_or(0),
                lines: (pos("start_pos", 0), pos("end_pos", 0)),
                column: pos("start_pos", 1),
            };
            let touches = changed.get(&mutant.module).is_some_and(|lines| {
                lines
                    .range(mutant.lines.0..=mutant.lines.1)
                    .next()
                    .is_some()
            });
            if touches {
                out.push(mutant);
            }
        }
    }
    out
}

/// The tests that run any of `lines` in `coverage`.
#[must_use]
pub fn covering_tests(coverage: &FileCoverage, lines: (u32, u32)) -> BTreeSet<String> {
    coverage
        .tests
        .range(lines.0..=lines.1)
        .flat_map(|(_, tests)| tests.iter().cloned())
        .collect()
}

/// The verdict line of `cosmic-ray mutate-and-test`, and the `-`/`+` lines of its diff.
#[must_use]
pub fn parse_verdict(output: &str) -> Option<(String, String)> {
    let line = output
        .lines()
        .rev()
        .find_map(|l| l.find("{\"worker_outcome\"").map(|i| &l[i..]))?;
    // The verdict has no trailing newline, so the log's next text can follow it on the line.
    let value: serde_json::Value = serde_json::Deserializer::from_str(line)
        .into_iter()
        .next()?
        .ok()?;
    let outcome = value["test_outcome"].as_str()?.to_owned();
    let diff = value["diff"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .filter(|l| {
            (l.starts_with('-') || l.starts_with('+'))
                && !l.starts_with("---")
                && !l.starts_with("+++")
        })
        .collect::<Vec<_>>()
        .join(" / ");
    Some((outcome, diff))
}

#[allow(clippy::too_many_arguments)]
fn cosmic_ray(
    ctx: &Context<'_>,
    name: &str,
    package: &Package,
    files: &[&ChangedFile],
    test: &str,
    workers: usize,
    timeout: Duration,
    tally: &mut Tally,
) -> Result<(usize, Vec<Survivor>), Blocked> {
    let ws = ctx.ws;
    let suite = package
        .suite
        .as_ref()
        .ok_or_else(|| Blocked("no suite".into()))?;
    let run = ctx
        .head_suite(name)
        .ok_or_else(|| Blocked("no suite".into()))?;
    tally.ran_suite(run);
    let output = run.output.as_ref().map_err(Clone::clone)?;
    if output.failed.is_some() {
        return Err(Blocked(
            "the head suite fails, so mutants can't be judged".into(),
        ));
    }
    let coverage = match &output.coverage {
        Some(Ok(coverage)) => coverage,
        Some(Err(reason)) => return Err(Blocked(reason.clone())),
        None => {
            return Err(Blocked(
                "cosmic-ray needs the suite's coverage contexts".into(),
            ));
        }
    };
    let prefix = format!("{}/", package.dir.trim_end_matches('/'));
    let changed: BTreeMap<String, BTreeSet<u32>> = files
        .iter()
        .map(|f| {
            (
                f.path.strip_prefix(&prefix).unwrap_or(&f.path).to_owned(),
                f.lines.clone(),
            )
        })
        .collect();
    let mut first = ws.job(name, &ws.head, "mutation-0", &suite.toolchain, &package.dir)?;
    let dump = match dump_mutants(ws, name, &mut first, changed.keys(), timeout) {
        Ok(dump) => dump,
        Err(blocked) => {
            tally.ran(&first.commands, &first.log);
            return Err(blocked);
        }
    };
    let mutants = parse_dump(&dump, &changed);
    let mut survivors = Vec::new();
    let mut queued = Vec::new();
    for mutant in &mutants {
        let path = format!("{prefix}{}", mutant.module);
        let tests = coverage
            .files
            .get(&path)
            .map(|c| covering_tests(c, mutant.lines))
            .unwrap_or_default();
        if tests.is_empty() {
            survivors.push(survivor(&path, mutant, "survived: no test runs this line"));
        } else {
            queued.push(Queued {
                path,
                mutant,
                tests,
            });
        }
    }
    let mut jobs = worker_jobs(
        ws,
        name,
        package,
        &suite.toolchain,
        first,
        workers.clamp(1, queued.len().max(1)),
    )?;
    let workers = jobs.len();
    let results: Vec<Result<Vec<Survivor>, Blocked>> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter_mut()
            .enumerate()
            .map(|(n, job)| {
                let mine: Vec<_> = queued.iter().skip(n).step_by(workers).collect();
                scope.spawn(move || mutate(job, &suite.setup, test, &mine, timeout))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(Blocked("a mutation worker panicked".into())))
            })
            .collect()
    });
    for job in &jobs {
        tally.ran(&job.commands, &job.log);
    }
    for result in results {
        survivors.extend(result?);
    }
    survivors.sort_by(|a, b| a.id.cmp(&b.id));
    Ok((mutants.len(), survivors))
}

/// `first` plus up to `wanted - 1` more worker jobs, each in its own slot. The gate already holds
/// `first`'s slot, so it only takes slots that are free now: waiting for one while holding one
/// deadlocks once the gates hold every slot between them.
fn worker_jobs<'w>(
    ws: &'w Workspace,
    name: &str,
    package: &Package,
    toolchain: &crate::config::Toolchain,
    first: crate::workspace::Job<'w>,
    wanted: usize,
) -> Result<Vec<crate::workspace::Job<'w>>, Blocked> {
    let mut jobs = vec![first];
    for n in 1..wanted {
        match ws.try_job(
            name,
            &ws.head,
            &format!("mutation-{n}"),
            toolchain,
            &package.dir,
        )? {
            Some(job) => jobs.push(job),
            None => break,
        }
    }
    Ok(jobs)
}

/// Writes a cosmic-ray config for `modules`, and returns `cosmic-ray dump` of its session.
fn dump_mutants<'m>(
    ws: &Workspace,
    name: &str,
    job: &mut crate::workspace::Job<'_>,
    modules: impl Iterator<Item = &'m String>,
    timeout: Duration,
) -> Result<String, Blocked> {
    let scratch = ws.scratch_dir(&format!("{name}-cosmic-ray"))?;
    let modules: Vec<String> = modules.map(|m| format!("{m:?}")).collect();
    let config = format!(
        "[cosmic-ray]\nmodule-path = [{}]\ntimeout = {}.0\nexcluded-modules = []\ntest-command = \"false\"\n\n[cosmic-ray.distributor]\nname = \"local\"\n",
        modules.join(", "),
        timeout.as_secs()
    );
    let config_path = scratch.join("cosmic-ray.toml");
    job.sandbox()
        .write_file(&config_path, config.as_bytes())
        .map_err(|e| Blocked(format!("writing the cosmic-ray config: {e}")))?;
    let session = scratch.join("session.sqlite");
    let dump_path = scratch.join("dump.jsonl");

    let init = format!(
        "cosmic-ray init {} {} && cosmic-ray dump {} > {}",
        quote(&config_path.display().to_string()),
        quote(&session.display().to_string()),
        quote(&session.display().to_string()),
        quote(&dump_path.display().to_string())
    );
    let outcome = job.run(&init, None)?;
    if !outcome.success() {
        return Err(Blocked(format!(
            "cosmic-ray init failed ({})",
            outcome.describe()
        )));
    }
    job.sandbox()
        .read_output_text(&dump_path)
        .map_err(|e| Blocked(format!("reading the dump: {e}")))
}

/// A mutant waiting for its covering tests to run.
struct Queued<'m> {
    path: String,
    mutant: &'m Mutant,
    tests: BTreeSet<String>,
}

/// Runs `setup` in `job`, then each mutant against its covering tests (`test` with `{tests}`),
/// restoring the file after each.
fn mutate(
    job: &mut crate::workspace::Job<'_>,
    setup: &[crate::config::Step],
    test: &str,
    mutants: &[&Queued<'_>],
    timeout: Duration,
) -> Result<Vec<Survivor>, Blocked> {
    if let Some((script, outcome)) = job.run_steps(setup, &[])? {
        return Err(Blocked(format!(
            "setup `{script}` failed ({})",
            outcome.describe()
        )));
    }
    let mut found = Vec::new();
    for Queued {
        path,
        mutant,
        tests,
    } in mutants
    {
        let ids: Vec<String> = tests.iter().map(|t| quote(t)).collect();
        let command = substitute(test, &[("tests", &ids.join(" "))]);
        let module = quote(&mutant.module);
        let script = format!(
            "cosmic-ray mutate-and-test {module} {} {} {}; git checkout --quiet -- {module}",
            quote(&mutant.operator),
            mutant.occurrence,
            quote(&command),
        );
        let before = std::fs::metadata(&job.log).map_or(0, |m| m.len());
        let limit = Some(timeout + Duration::from_secs(60));
        let outcome = job.run_with(&script, None, &BTreeMap::new(), limit)?;
        if outcome.timed_out {
            // A mutant that hangs the tests is detected; the killed run left it on disk.
            job.run(&format!("git checkout --quiet -- {module}"), None)?;
            continue;
        }
        match parse_verdict(&read_from(&job.log, before)) {
            Some((verdict, diff)) if verdict == "survived" => {
                let why = format!("survived {} covering tests: {diff}", tests.len());
                found.push(survivor(path, mutant, &why));
            }
            Some(_) => {}
            None => {
                return Err(Blocked(format!(
                    "cosmic-ray gave no verdict for {} ({})",
                    mutant.module,
                    outcome.describe()
                )));
            }
        }
    }
    Ok(found)
}

fn survivor(path: &str, mutant: &Mutant, why: &str) -> Survivor {
    Survivor {
        id: format!(
            "mutant-{path}:{}:{}#{}",
            mutant.lines.0, mutant.operator, mutant.occurrence
        ),
        path: path.to_owned(),
        line: mutant.lines.0,
        message: format!(
            "{} at {path}:{}:{} {why}",
            mutant.operator, mutant.lines.0, mutant.column
        ),
    }
}

fn read_from(log: &Path, offset: u64) -> String {
    let bytes = std::fs::read(log).unwrap_or_default();
    let start = usize::try_from(offset).unwrap_or(0).min(bytes.len());
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

/// Contiguous runs of `lines`, as `start-end`.
#[must_use]
pub fn ranges(lines: &BTreeSet<u32>) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &line in lines {
        match out.last_mut() {
            Some((_, end)) if *end + 1 == line => *end = line,
            _ => out.push((line, line)),
        }
    }
    out
}

/// The surviving mutants in a Stryker JSON report (mutation-testing-report-schema) on `changed`
/// lines. `Survived` and `NoCoverage` survive; killed, timed out and non-compiling mutants don't.
#[must_use]
pub fn parse_stryker(
    json: &str,
    dir: &str,
    changed: &BTreeMap<String, BTreeSet<u32>>,
) -> Option<(usize, Vec<Survivor>)> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let files = value["files"].as_object()?;
    let mut count = 0;
    let mut survivors = Vec::new();
    for (file, data) in files {
        let path = join(dir, file);
        let Some(lines) = changed.get(&path) else {
            continue;
        };
        for m in data["mutants"].as_array().into_iter().flatten() {
            let line = m["location"]["start"]["line"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            if !lines.contains(&line) {
                continue;
            }
            count += 1;
            let status = m["status"].as_str().unwrap_or_default();
            if !matches!(status, "Survived" | "NoCoverage") {
                continue;
            }
            let column = m["location"]["start"]["column"].as_u64().unwrap_or(0);
            let mutator = m["mutatorName"].as_str().unwrap_or("mutant");
            let replacement = m["replacement"].as_str().unwrap_or_default();
            survivors.push(Survivor {
                id: format!("mutant-{path}:{line}:{column}:{mutator}"),
                path: path.clone(),
                line,
                message: format!(
                    "{mutator} at {path}:{line}:{column} ({replacement}) {}",
                    if status == "NoCoverage" {
                        "survived: no test runs it"
                    } else {
                        "survived"
                    }
                ),
            });
        }
    }
    survivors.sort_by(|a, b| a.id.cmp(&b.id));
    Some((count, survivors))
}

fn join(dir: &str, file: &str) -> String {
    if dir.is_empty() || file.starts_with(&format!("{dir}/")) {
        file.to_owned()
    } else {
        format!("{}/{file}", dir.trim_end_matches('/'))
    }
}

fn stryker(
    ws: &Workspace,
    name: &str,
    package: &Package,
    suite: &Suite,
    files: &[&ChangedFile],
    args: &str,
    tally: &mut Tally,
) -> Result<(usize, Vec<Survivor>), Blocked> {
    let mut job = ws.job(name, &ws.head, "mutation", &suite.toolchain, &package.dir)?;
    let result = (|| {
        if let Some((script, outcome)) = job.run_steps(&suite.setup, &[])? {
            return Err(Blocked(format!(
                "setup `{script}` failed ({})",
                outcome.describe()
            )));
        }
        let prefix = format!("{}/", job.dir_rel.trim_end_matches('/'));
        let mutate: Vec<String> = files
            .iter()
            .flat_map(|f| {
                let rel = f.path.strip_prefix(&prefix).unwrap_or(&f.path).to_owned();
                ranges(&f.lines)
                    .into_iter()
                    .map(move |(a, b)| format!("--mutate {}", quote(&format!("{rel}:{a}-{b}"))))
            })
            .collect();
        let scratch = ws.scratch_dir(&format!("{name}-stryker"))?;
        let report = scratch.join("report.json");
        let incremental = ws
            .cache_dir(&format!("stryker-{name}"))?
            .join("incremental.json");
        let script = substitute(
            args,
            &[
                ("mutate", &mutate.join(" ")),
                ("report", &quote(&report.display().to_string())),
                ("incremental", &quote(&incremental.display().to_string())),
            ],
        );
        let outcome = job.run(&script, None)?;
        let text = job
            .sandbox()
            .read_output_text(&report)
            .map_err(|_| Blocked(format!("Stryker wrote no report ({})", outcome.describe())))?;
        let changed: BTreeMap<String, BTreeSet<u32>> = files
            .iter()
            .map(|f| (f.path.clone(), f.lines.clone()))
            .collect();
        parse_stryker(&text, &job.dir_rel, &changed)
            .ok_or_else(|| Blocked("the Stryker report isn't a mutation report".into()))
    })();
    tally.ran(&job.commands, &job.log);
    result
}

/// The missed mutants in cargo-mutants' `outcomes.json`. `exists` says whether a
/// repository-relative path exists, to resolve file paths reported relative to `dir`.
///
/// # Errors
///
/// Returns why the baseline or the report can't be used.
pub fn parse_cargo_mutants(
    json: &str,
    dir: &str,
    exists: &dyn Fn(&str) -> bool,
) -> Result<(usize, Vec<Survivor>), String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let outcomes = value["outcomes"].as_array().ok_or("no outcomes")?;
    let mut count = 0;
    let mut survivors = Vec::new();
    for outcome in outcomes {
        let summary = outcome["summary"].as_str().unwrap_or_default();
        let scenario = &outcome["scenario"];
        if scenario.as_str() == Some("Baseline") {
            if summary != "Success" {
                return Err(format!("the unmutated tests don't pass ({summary})"));
            }
            continue;
        }
        let mutant = &scenario["Mutant"];
        if mutant.is_null() {
            continue;
        }
        count += 1;
        if summary != "MissedMutant" {
            continue;
        }
        let file = mutant["file"].as_str().unwrap_or_default();
        let path = if exists(file) {
            file.to_owned()
        } else {
            join(dir, file)
        };
        let line = mutant["span"]["start"]["line"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let column = mutant["span"]["start"]["column"].as_u64().unwrap_or(0);
        let replacement = mutant["replacement"].as_str().unwrap_or_default();
        let function = mutant["function"]["function_name"]
            .as_str()
            .unwrap_or_default();
        let genre = mutant["genre"].as_str().unwrap_or("mutant");
        survivors.push(Survivor {
            id: format!("mutant-{path}:{line}:{column}:{replacement}"),
            path: path.clone(),
            line,
            message: format!("{genre} in {function} at {path}:{line}:{column}: replaced with `{replacement}`, and no test failed"),
        });
    }
    survivors.sort_by(|a, b| a.id.cmp(&b.id));
    Ok((count, survivors))
}

fn cargo_mutants(
    ws: &Workspace,
    name: &str,
    package: &Package,
    suite: &Suite,
    args: &str,
    tally: &mut Tally,
) -> Result<(usize, Vec<Survivor>), Blocked> {
    let mut job = ws.job(name, &ws.head, "mutation", &suite.toolchain, &package.dir)?;
    let result = (|| {
        if let Some((script, outcome)) = job.run_steps(&suite.setup, &[])? {
            return Err(Blocked(format!(
                "setup `{script}` failed ({})",
                outcome.describe()
            )));
        }
        let scratch = ws.scratch_dir(&format!("{name}-cargo-mutants"))?;
        let patch = scratch.join("change.diff");
        ws.repo
            .write_patch(&ws.base, &ws.head, &patch)
            .map_err(|e| Blocked(e.to_string()))?;
        let output = scratch.join("out");
        let script = substitute(
            args,
            &[
                ("diff", &quote(&patch.display().to_string())),
                ("output", &quote(&output.display().to_string())),
            ],
        );
        let outcome = job.run(&script, None)?;
        let report = output.join("mutants.out").join("outcomes.json");
        let text = job.sandbox().read_output_text(&report).map_err(|_| {
            Blocked(format!(
                "cargo-mutants wrote no outcomes ({})",
                outcome.describe()
            ))
        })?;
        let root = job.root.clone();
        parse_cargo_mutants(&text, &job.dir_rel, &|p| root.join(p).exists()).map_err(Blocked)
    })();
    tally.ran(&job.commands, &job.log);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dump_mutations_are_kept_only_on_changed_lines() {
        let dump = r#"[{"job_id": "a", "mutations": [{"module_path": "src/m.py", "operator_name": "core/ReplaceBinaryOperator_Add_Sub", "occurrence": 0, "start_pos": [2, 13], "end_pos": [2, 14]}]}, null]
[{"job_id": "b", "mutations": [{"module_path": "src/m.py", "operator_name": "core/NumberReplacer", "occurrence": 3, "start_pos": [9, 4], "end_pos": [9, 5]}]}, null]
[{"job_id": "c", "mutations": [{"module_path": "src/other.py", "operator_name": "core/NumberReplacer", "occurrence": 0, "start_pos": [2, 0], "end_pos": [2, 1]}]}, null]"#;
        let changed = BTreeMap::from([("src/m.py".to_owned(), BTreeSet::from([2, 3]))]);
        assert_eq!(
            parse_dump(dump, &changed),
            vec![Mutant {
                module: "src/m.py".into(),
                operator: "core/ReplaceBinaryOperator_Add_Sub".into(),
                occurrence: 0,
                lines: (2, 2),
                column: 13
            }]
        );
    }

    #[test]
    fn covering_tests_union_the_mutated_lines() {
        let coverage = FileCoverage {
            lines: BTreeMap::new(),
            tests: BTreeMap::from([
                (1, BTreeSet::from(["t::a".to_owned()])),
                (2, BTreeSet::from(["t::b".to_owned()])),
                (3, BTreeSet::from(["t::a".to_owned(), "t::c".to_owned()])),
            ]),
        };
        assert_eq!(
            covering_tests(&coverage, (2, 3)),
            BTreeSet::from(["t::a".to_owned(), "t::b".to_owned(), "t::c".to_owned()])
        );
        assert!(covering_tests(&coverage, (4, 9)).is_empty());
    }

    #[test]
    fn the_verdict_is_read_from_mutate_and_test_output() {
        let output = "$ cosmic-ray mutate-and-test ...\n{\"worker_outcome\": \"normal\", \"output\": \"1 passed\", \"test_outcome\": \"survived\", \"diff\": \"--- mutation diff ---\\n--- a/m.py\\n+++ b/m.py\\n@@ -1 +1 @@\\n-    return a + b\\n+    return a - b\"}# exit 0 in 1.2 s\n";
        assert_eq!(
            parse_verdict(output),
            Some((
                "survived".into(),
                "-    return a + b / +    return a - b".into()
            ))
        );
        assert_eq!(parse_verdict("no json here"), None);
    }

    #[test]
    fn line_ranges_merge_contiguous_lines() {
        assert_eq!(
            ranges(&BTreeSet::from([1, 2, 3, 7, 9, 10])),
            vec![(1, 3), (7, 7), (9, 10)]
        );
    }

    #[test]
    fn stryker_survivors_are_survived_or_uncovered_mutants_on_changed_lines() {
        let json = r#"{"files": {"src/a.ts": {"mutants": [
            {"id": "1", "mutatorName": "ConditionalExpression", "replacement": "true", "status": "Survived", "location": {"start": {"line": 4, "column": 7}}},
            {"id": "2", "mutatorName": "StringLiteral", "replacement": "\"\"", "status": "Killed", "location": {"start": {"line": 4, "column": 9}}},
            {"id": "3", "mutatorName": "BlockStatement", "replacement": "{}", "status": "NoCoverage", "location": {"start": {"line": 5, "column": 1}}},
            {"id": "4", "mutatorName": "BlockStatement", "replacement": "{}", "status": "Survived", "location": {"start": {"line": 40, "column": 1}}}
        ]}}}"#;
        let changed = BTreeMap::from([("pkg/src/a.ts".to_owned(), BTreeSet::from([4, 5]))]);
        let (count, survivors) = parse_stryker(json, "pkg", &changed).unwrap_or_default();
        assert_eq!(count, 3);
        assert_eq!(
            survivors.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            [
                "mutant-pkg/src/a.ts:4:7:ConditionalExpression",
                "mutant-pkg/src/a.ts:5:1:BlockStatement"
            ]
        );
    }

    #[test]
    fn cargo_mutants_missed_mutants_survive_and_a_failing_baseline_blocks() -> Result<(), String> {
        let json = r#"{"outcomes": [
            {"scenario": "Baseline", "summary": "Success"},
            {"scenario": {"Mutant": {"package": "x", "file": "src/lib.rs", "function": {"function_name": "add"}, "span": {"start": {"line": 3, "column": 5}}, "replacement": "0", "genre": "FnValue"}}, "summary": "MissedMutant"},
            {"scenario": {"Mutant": {"package": "x", "file": "src/lib.rs", "span": {"start": {"line": 4, "column": 5}}, "replacement": "-", "genre": "BinaryOperator"}}, "summary": "CaughtMutant"},
            {"scenario": {"Mutant": {"package": "x", "file": "src/lib.rs", "span": {"start": {"line": 5, "column": 5}}, "replacement": "()", "genre": "FnValue"}}, "summary": "Timeout"}
        ]}"#;
        let (count, survivors) = parse_cargo_mutants(json, "crates/x", &|_| false)?;
        assert_eq!(count, 3);
        assert_eq!(survivors.len(), 1);
        assert_eq!(survivors[0].id, "mutant-crates/x/src/lib.rs:3:5:0");
        let failing = r#"{"outcomes": [{"scenario": "Baseline", "summary": "Failure"}]}"#;
        assert!(parse_cargo_mutants(failing, "", &|_| true).is_err());
        Ok(())
    }
}
