//! The gates that read the plan: `ChangeMap`, Dependencies, `TestsFailFirst`, `TestsPass`,
//! `PropertyTests` and Proofs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use pipelines_protocol::roles::Plan;

use crate::config::{Package, Suite, matches};
use crate::manifests::{self, Ecosystem, Kind};
use crate::results::{Origin, Results, Status};
use crate::selection::{self, Crate};
use crate::syntax;
use crate::workspace::{Blocked, Workspace};

use super::{Context, Tally, Verdict, read_results};

/// The files the plan's tests live in (the file part of each canonical test id).
fn plan_test_files(plan: &Plan) -> BTreeSet<String> {
    plan.tests
        .iter()
        .filter_map(|t| selection::split(&t.name).map(|(file, _)| file.to_owned()))
        .collect()
}

/// The changed paths outside the plan: neither in `change_map` nor a file holding one of the
/// plan's tests. Test files the plan doesn't name are not exempt, so an unplanned edit to an
/// existing test (the easiest way to make a suite pass) is caught here.
#[must_use]
pub fn off_map(plan: &Plan, changed: &[String]) -> Vec<String> {
    let mapped: BTreeSet<&str> = plan.change_map.iter().map(|c| c.path.as_str()).collect();
    let tests = plan_test_files(plan);
    changed
        .iter()
        .filter(|p| !mapped.contains(p.as_str()) && !tests.contains(*p))
        .cloned()
        .collect()
}

/// `ChangeMap`: every changed path is in the plan's change map or holds one of its tests.
pub(super) fn change_map(ctx: &Context<'_>) -> Verdict {
    let plan = match ctx.plan() {
        Ok(plan) => plan,
        Err(verdict) => return verdict,
    };
    let mut tally = Tally::default();
    let outside = off_map(plan, &ctx.ws.changed);
    for path in &outside {
        tally.fail(
            format!("change-map-{path}"),
            format!("{path} is changed but not in the plan's change map"),
            Some(path),
            None,
        );
    }
    tally.finish(
        "change-map",
        format!("{} changed paths, all in the plan", ctx.ws.changed.len()),
    )
}

/// A dependency the change adds without the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unplanned {
    /// The manifest or lockfile.
    pub file: String,
    /// The dependency.
    pub name: String,
    /// Whether it comes from a lockfile.
    pub locked: bool,
}

/// The dependencies added from `before` to `after` of the changed manifests and lockfiles
/// (`(path, before, after)`) that the plan doesn't list. A lockfile's new entries are allowed
/// when the change adds a planned direct dependency in the same ecosystem, since a plan can't
/// list transitive packages.
///
/// # Errors
///
/// Returns the first file that doesn't parse.
pub fn unplanned(
    planned: &[String],
    files: &[(String, Option<String>, Option<String>)],
) -> Result<Vec<Unplanned>, String> {
    let planned: BTreeSet<String> = planned.iter().map(|p| manifests::planned_name(p)).collect();
    let mut out = Vec::new();
    let mut planned_added: BTreeSet<Ecosystem> = BTreeSet::new();
    let mut locks = Vec::new();
    for (path, before, after) in files {
        let Some(kind) = manifests::kind_of(path) else {
            continue;
        };
        let parse = |text: &Option<String>,
                     f: fn(Ecosystem, &str) -> Result<BTreeSet<String>, String>,
                     e| {
            text.as_deref()
                .map_or(Ok(BTreeSet::new()), |t| f(e, t))
                .map_err(|err| format!("{path}: {err}"))
        };
        match kind {
            Kind::Manifest(ecosystem) => {
                let added: Vec<String> = parse(after, manifests::declared, ecosystem)?
                    .difference(&parse(before, manifests::declared, ecosystem)?)
                    .cloned()
                    .collect();
                for name in added {
                    if planned.contains(&name) {
                        planned_added.insert(ecosystem);
                    } else {
                        out.push(Unplanned {
                            file: path.clone(),
                            name,
                            locked: false,
                        });
                    }
                }
            }
            Kind::Lock(ecosystem) => {
                let added: Vec<String> = parse(after, manifests::locked, ecosystem)?
                    .difference(&parse(before, manifests::locked, ecosystem)?)
                    .cloned()
                    .collect();
                locks.push((path, ecosystem, added));
            }
        }
    }
    for (path, ecosystem, added) in locks {
        if planned_added.contains(&ecosystem) {
            continue;
        }
        out.extend(
            added
                .into_iter()
                .filter(|name| !planned.contains(name))
                .map(|name| Unplanned {
                    file: path.clone(),
                    name,
                    locked: true,
                }),
        );
    }
    Ok(out)
}

/// Dependencies: the manifests' and lockfiles' additions are all planned.
pub(super) fn dependencies(ctx: &Context<'_>) -> Verdict {
    let plan = match ctx.plan() {
        Ok(plan) => plan,
        Err(verdict) => return verdict,
    };
    let ws = ctx.ws;
    let files: Vec<_> = ws
        .changed
        .iter()
        .filter(|p| manifests::kind_of(p).is_some())
        .map(|p| {
            (
                p.clone(),
                ws.repo.show(&ws.base, p),
                ws.repo.show(&ws.head, p),
            )
        })
        .collect();
    if files.is_empty() {
        return Tally::default().finish("dependency", "no manifest or lockfile changed".into());
    }
    let mut tally = Tally::default();
    match unplanned(&plan.new_dependencies, &files) {
        Ok(found) => {
            for dep in found {
                let message = if dep.locked {
                    format!(
                        "{} adds {} with no planned dependency in its ecosystem",
                        dep.file, dep.name
                    )
                } else {
                    format!(
                        "{} adds {}, which the plan doesn't list in new_dependencies",
                        dep.file, dep.name
                    )
                };
                tally.fail(
                    format!("dependency-{}-{}", dep.file, dep.name),
                    message,
                    Some(&dep.file),
                    None,
                );
            }
        }
        Err(reason) => tally.block(reason),
    }
    tally.finish(
        "dependency",
        format!(
            "{} dependency files changed, every addition planned",
            files.len()
        ),
    )
}

/// The plan's tests grouped by the package and suite that run them.
struct Group<'a> {
    package_name: &'a str,
    package: &'a Package,
    suite: &'a Suite,
    integration: bool,
    ids: Vec<String>,
}

fn groups<'a>(ws: &'a Workspace, plan: &Plan, tally: &mut PlanTests) -> Vec<Group<'a>> {
    let mut groups: BTreeMap<(&str, bool), Group<'a>> = BTreeMap::new();
    for test in &plan.tests {
        let Some((file, _)) = selection::split(&test.name) else {
            tally.invalid.push((
                test.name.clone(),
                format!("`{}` isn't a test id of the form <file>::<name>", test.name),
            ));
            continue;
        };
        let owner = ws.config.packages.iter().find_map(|(name, package)| {
            if let Some(integration) = &package.integration
                && matches(&integration.tests, file)
            {
                return Some((name, package, &integration.suite, true));
            }
            let suite = package.suite.as_ref()?;
            matches(&package.tests, file).then_some((name, package, suite, false))
        });
        let Some((name, package, suite, integration)) = owner else {
            tally
                .invalid
                .push((test.name.clone(), format!("no package's suite runs {file}")));
            continue;
        };
        groups
            .entry((name.as_str(), integration))
            .or_insert_with(|| Group {
                package_name: name,
                package,
                suite,
                integration,
                ids: Vec::new(),
            })
            .ids
            .push(test.name.clone());
    }
    groups.into_values().collect()
}

/// A plan test's outcome on one commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observed {
    /// Its reported status (worst over parameters), if it ran.
    pub status: Option<Status>,
    /// Whether the invocation that should have run it failed.
    pub invocation_failed: bool,
}

/// The status of planned test `id`: the exact test, else the worst of its parametrized cases
/// (`id[...]`).
#[must_use]
pub fn planned_status(results: &Results, id: &str) -> Option<Status> {
    results.status_of(id).or_else(|| {
        let prefix = format!("{id}[");
        results
            .tests
            .iter()
            .filter(|(k, _)| k.id.starts_with(&prefix))
            .map(|(_, s)| *s)
            .max()
    })
}

/// The plan's tests run on one commit.
#[derive(Default)]
pub struct PlanTests {
    /// Each plan test's outcome.
    pub observed: BTreeMap<String, Observed>,
    commands: Vec<String>,
    logs: Vec<std::path::PathBuf>,
    blocked: Vec<String>,
    /// Plan test names no suite can run, and why.
    invalid: Vec<(String, String)>,
}

impl PlanTests {
    /// Records the run's commands, logs, blocked work and unrunnable names in `tally`.
    fn record(&self, tally: &mut Tally) {
        for log in &self.logs {
            tally.ran(&[], log);
        }
        tally.commands.extend(self.commands.iter().cloned());
        for reason in &self.blocked {
            tally.block(reason.clone());
        }
        for (name, why) in &self.invalid {
            tally.fail(
                format!("plan-test-{name}"),
                why.clone(),
                selection::split(name).map(|(f, _)| f),
                None,
            );
        }
    }
}

/// Runs each group's tests on `commit`.
pub(super) fn run_plan_tests(ctx: &Context<'_>, commit: &str, side: &str) -> PlanTests {
    let mut run = PlanTests::default();
    let Ok(plan) = ctx.plan() else {
        return run;
    };
    let ws = ctx.ws;
    let groups = groups(ws, plan, &mut run);
    std::thread::scope(|scope| {
        let handles: Vec<_> = groups
            .iter()
            .map(|group| {
                (
                    group,
                    scope.spawn(move || run_group(ws, group, commit, side)),
                )
            })
            .collect();
        for (group, handle) in handles {
            match handle.join() {
                Ok(Ok((commands, log, found))) => {
                    run.commands.extend(commands);
                    run.logs.push(log);
                    run.observed.extend(found);
                }
                Ok(Err(Blocked(reason))) => run
                    .blocked
                    .push(format!("{} ({side}): {reason}", group.package_name)),
                Err(_) => run.blocked.push(format!(
                    "{} ({side}): the runner panicked",
                    group.package_name
                )),
            }
        }
    });
    run
}

/// Why a plan test doesn't count as failing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotFailingFirst {
    /// It doesn't fail on the tests commit (the message says how).
    Problem(&'static str),
    /// Its invocation failed on the tests commit without reporting it, and it doesn't pass on
    /// head either, so the failure may be the environment's, not the test's.
    Unknown,
}

/// Whether a plan test fails first: reported failing on the tests commit, or its invocation
/// failed there (it can't even compile or import against the base) while it passes on head.
///
/// # Errors
///
/// Returns why it doesn't count as failing first.
pub fn fails_first(tests_commit: Observed, head: Option<Observed>) -> Result<(), NotFailingFirst> {
    match (tests_commit.status, tests_commit.invocation_failed) {
        (Some(Status::Failed), _) => Ok(()),
        (Some(Status::Passed), _) => {
            Err(NotFailingFirst::Problem("passes before the implementation"))
        }
        (Some(Status::Skipped), _) => {
            Err(NotFailingFirst::Problem("is skipped on the tests commit"))
        }
        (None, false) => Err(NotFailingFirst::Problem("didn't run on the tests commit")),
        (None, true) if head.and_then(|h| h.status) == Some(Status::Passed) => Ok(()),
        (None, true) => Err(NotFailingFirst::Unknown),
    }
}

type GroupRun = (Vec<String>, std::path::PathBuf, BTreeMap<String, Observed>);

fn run_group(
    ws: &Workspace,
    group: &Group<'_>,
    commit: &str,
    side: &str,
) -> Result<GroupRun, Blocked> {
    let suite = group.suite;
    let label = format!("plan-tests-{side}");
    let mut job = ws.job(
        group.package_name,
        commit,
        &label,
        &suite.toolchain,
        &group.package.dir,
    )?;
    if let Some((script, outcome)) = job.run_steps(&suite.setup, &[])? {
        return Err(Blocked(format!(
            "setup `{script}` failed ({})",
            outcome.describe()
        )));
    }
    let root = job.root.clone();
    let crate_of = |file: &str| crate_of(&root, file);
    let env = if group.integration {
        crate::exec::Sandbox::credentials()
    } else {
        BTreeMap::new()
    };
    let mut found = BTreeMap::new();
    for id in &group.ids {
        let args = selection::invocations(
            suite.framework,
            std::slice::from_ref(id),
            &job.dir_rel,
            &crate_of,
        );
        let Some(args) = args.first() else {
            found.insert(
                id.clone(),
                Observed {
                    status: None,
                    invocation_failed: true,
                },
            );
            continue;
        };
        if let Some(file) = &suite.results {
            let _ = std::fs::remove_file(job.dir().join(file));
        }
        let log_len = std::fs::metadata(&job.log).map_or(0, |m| m.len());
        let script = crate::workspace::substitute(&suite.select, &[("args", args)]);
        let outcome = job.run_with(&script, None, &env, None)?;
        let exists = |p: &str| root.join(p).exists();
        let origin = Origin {
            dir: &job.dir_rel,
            exists: &exists,
        };
        let results = read_invocation(suite, &job.dir(), &job.log, log_len, &origin);
        found.insert(
            id.clone(),
            Observed {
                status: results.as_ref().ok().and_then(|r| planned_status(r, id)),
                invocation_failed: !outcome.success(),
            },
        );
    }
    Ok((job.commands.clone(), job.log.clone(), found))
}

/// The results of the last invocation: its `JUnit` file, or for cargo the log written since
/// `log_len`.
fn read_invocation(
    suite: &Suite,
    dir: &Path,
    log: &Path,
    log_len: u64,
    origin: &Origin<'_>,
) -> Result<Results, String> {
    if suite.framework == crate::config::Framework::Cargo {
        let text = std::fs::read(log).map_err(|e| e.to_string())?;
        let start = usize::try_from(log_len).unwrap_or(0).min(text.len());
        return Ok(crate::results::parse_libtest(
            &String::from_utf8_lossy(&text[start..]),
            origin,
        ));
    }
    read_results(suite, dir, log, origin)
}

/// The crate `file` belongs to: the nearest `Cargo.toml` with a `[package]` above it.
fn crate_of(root: &Path, file: &str) -> Option<Crate> {
    let mut dir = Path::new(file).parent();
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(root.join(d).join("Cargo.toml"))
            && let Ok(doc) = toml::from_str::<toml::Table>(&text)
            && let Some(name) = doc
                .get("package")
                .and_then(|p| p.get("name"))
                .and_then(toml::Value::as_str)
        {
            return Some(Crate {
                name: name.to_owned(),
                dir: d.display().to_string(),
            });
        }
        dir = d.parent();
    }
    None
}

/// `TestsPass`: every plan test passes on head.
pub(super) fn tests_pass(ctx: &Context<'_>) -> Verdict {
    let plan = match ctx.plan() {
        Ok(plan) => plan,
        Err(verdict) => return verdict,
    };
    if plan.tests.is_empty() {
        return Verdict::not_applicable("the plan lists no tests");
    }
    let mut tally = Tally::default();
    let run = ctx.head_plan_tests();
    run.record(&mut tally);
    let observed = &run.observed;
    for (id, seen) in observed {
        let problem = match seen.status {
            Some(Status::Passed) => continue,
            Some(Status::Failed) => "fails on head",
            Some(Status::Skipped) => "is skipped on head",
            None => "didn't run on head",
        };
        tally.fail(
            format!("tests-pass-{id}"),
            format!("{id} {problem}"),
            selection::split(id).map(|(f, _)| f),
            None,
        );
    }
    tally.finish("tests-pass", format!("{} plan tests pass", observed.len()))
}

/// `TestsFailFirst`: the first commit after the base touches only tests, and every plan test fails
/// there, against the base implementation.
pub(super) fn tests_fail_first(ctx: &Context<'_>) -> Verdict {
    let plan = match ctx.plan() {
        Ok(plan) => plan,
        Err(verdict) => return verdict,
    };
    if plan.tests.is_empty() {
        return Verdict::not_applicable("the plan lists no tests");
    }
    let ws = ctx.ws;
    let tests_commit = match ws.repo.commits(&ws.base, &ws.head) {
        Ok(commits) => match commits.into_iter().next() {
            Some(commit) => commit,
            None => return Verdict::not_applicable("no commits after the base"),
        },
        Err(e) => return Verdict::blocked(e.to_string()),
    };
    let mut tally = Tally::default();
    let touched = match ws.repo.diff(&ws.base, &tests_commit) {
        Ok(diff) => diff.paths(),
        Err(e) => return Verdict::blocked(e.to_string()),
    };
    let plan_files = plan_test_files(plan);
    for path in touched {
        let test_file = plan_files.contains(&path)
            || ws.config.packages.values().any(|p| {
                matches(&p.tests, &path)
                    || p.integration
                        .as_ref()
                        .is_some_and(|i| matches(&i.tests, &path))
            });
        if !test_file {
            tally.fail(
                format!("tests-fail-first-commit-{path}"),
                format!(
                    "the tests commit {} also changes {path}, which isn't a test file",
                    &tests_commit[..12.min(tests_commit.len())]
                ),
                Some(&path),
                None,
            );
        }
    }
    let run = run_plan_tests(ctx, &tests_commit, "tests-commit");
    run.record(&mut tally);
    let observed = &run.observed;
    // Only an invocation that failed without reporting its test needs the head run as evidence.
    let head = observed
        .values()
        .any(|seen| seen.status.is_none() && seen.invocation_failed)
        .then(|| ctx.head_plan_tests());
    for (id, seen) in observed {
        let verdict = fails_first(*seen, head.and_then(|h| h.observed.get(id).copied()));
        match verdict {
            Ok(()) => {}
            Err(NotFailingFirst::Problem(problem)) => tally.fail(
                format!("tests-fail-first-{id}"),
                format!("{id} {problem}"),
                selection::split(id).map(|(f, _)| f),
                None,
            ),
            Err(NotFailingFirst::Unknown) => tally.block(format!(
                "{id} couldn't run on the tests commit and doesn't pass on head, so whether it fails first is unknown"
            )),
        }
    }
    if let Some(head) = head {
        head.record(&mut tally);
    }
    tally.finish(
        "tests-fail-first",
        format!(
            "{} plan tests fail on the tests commit {}",
            observed.len(),
            &tests_commit[..12.min(tests_commit.len())]
        ),
    )
}

/// `PropertyTests`: when the plan calls for them, at least one new property-based test exercises a
/// changed function, method or class.
pub(super) fn property_tests(ctx: &Context<'_>) -> Verdict {
    let plan = match ctx.plan() {
        Ok(plan) => plan,
        Err(verdict) => return verdict,
    };
    if !plan.needs_property_tests {
        return Verdict::not_applicable("the plan doesn't call for property-based tests");
    }
    let ws = ctx.ws;
    let mut symbols = BTreeSet::new();
    let mut tests = Vec::new();
    for file in ws
        .diff
        .files
        .values()
        .filter(|f| !f.deleted && !f.lines.is_empty())
    {
        let Some(lang) = syntax::lang_of(&file.path) else {
            continue;
        };
        let Some(source) = ws.repo.show(&ws.head, &file.path) else {
            continue;
        };
        let is_test = ws
            .config
            .packages
            .values()
            .any(|p| matches(&p.tests, &file.path));
        if is_test {
            tests.extend(
                syntax::property_tests(lang, &source, &file.lines)
                    .into_iter()
                    .map(|t| (file.path.clone(), t)),
            );
        } else if ws
            .config
            .packages
            .values()
            .any(|p| matches(&p.sources, &file.path))
        {
            symbols.extend(syntax::changed_symbols(lang, &source, &file.lines));
        }
    }
    let touching: Vec<String> = tests
        .iter()
        .filter(|(_, t)| !t.identifiers.is_disjoint(&symbols))
        .map(|(path, t)| format!("{path}::{}", t.name))
        .collect();
    let mut tally = Tally::default();
    if touching.is_empty() {
        let found = if tests.is_empty() {
            "no new property-based test".to_owned()
        } else {
            format!(
                "{} new property-based tests, none calling a changed symbol",
                tests.len()
            )
        };
        let changed: Vec<&str> = symbols.iter().map(String::as_str).take(10).collect();
        tally.fail(
            "property-tests-missing",
            format!(
                "the plan calls for property-based tests of the changed code ({}); found {found}",
                changed.join(", ")
            ),
            None,
            None,
        );
    }
    tally.finish(
        "property-tests",
        format!(
            "property-based tests of changed code: {}",
            touching.join(", ")
        ),
    )
}

/// A Kani harness: `#[kani::proof]` on a function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Harness {
    /// The file, repository-relative.
    pub file: String,
    /// The function name.
    pub name: String,
    /// The function body's text.
    pub body: String,
}

/// The Kani harnesses in `source`.
#[must_use]
pub fn harnesses(file: &str, source: &str) -> Vec<Harness> {
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("#[kani::proof") {
        rest = &rest[at..];
        let Some(fn_at) = rest.find("fn ") else { break };
        let after = &rest[fn_at + 3..];
        let name: String = after
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let Some(open) = after.find('{') else { break };
        let mut depth = 0usize;
        let mut end = after.len();
        for (i, c) in after[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        out.push(Harness {
            file: file.to_owned(),
            name,
            body: after[open..end].to_owned(),
        });
        rest = &after[end..];
    }
    out
}

/// The harnesses that prove `entry` (`path` or `path::item`): every harness in the file for a
/// file, else those whose body names the item.
#[must_use]
pub fn proving<'h>(entry: &str, all: &'h [Harness]) -> Vec<&'h Harness> {
    match entry.split_once("::") {
        Some((_, item)) => {
            let last = item.rsplit("::").next().unwrap_or(item);
            all.iter()
                .filter(|h| contains_word(&h.body, last))
                .collect()
        }
        None => all.iter().filter(|h| h.file == entry).collect(),
    }
}

fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        let ident = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !ident(before) && !ident(after)
    })
}

/// Proofs: every Rust item the plan declares critical has a Kani harness, and every such harness
/// passes.
pub(super) fn proofs(ctx: &Context<'_>) -> Verdict {
    let plan = match ctx.plan() {
        Ok(plan) => plan,
        Err(verdict) => return verdict,
    };
    if plan.critical_rust.is_empty() {
        return Verdict::not_applicable("the plan declares no critical Rust");
    }
    let ws = ctx.ws;
    let mut tally = Tally::default();
    let mut to_run: BTreeMap<String, (String, &Package, BTreeSet<String>)> = BTreeMap::new();
    let head = match ws.checkout(&ws.head, "proofs-scan") {
        Ok(root) => root,
        Err(Blocked(reason)) => return Verdict::blocked(reason),
    };
    for entry in &plan.critical_rust {
        let path = entry.split_once("::").map_or(entry.as_str(), |(p, _)| p);
        let owner = ws
            .config
            .packages
            .iter()
            .find(|(_, p)| matches(&p.sources, path));
        let Some((name, package)) = owner else {
            tally.block(format!("no package's sources include {path}"));
            continue;
        };
        if package.proofs.is_none() {
            tally.block(format!("{name} has no proofs command"));
            continue;
        }
        let Some(krate) = crate_of(&head, path) else {
            tally.block(format!("{path} is in no crate"));
            continue;
        };
        let all = crate_harnesses(&head, &krate.dir);
        let proving = proving(entry, &all);
        if proving.is_empty() {
            tally.fail(
                format!("proofs-{entry}"),
                format!("{entry} is declared critical and no Kani harness exercises it"),
                Some(path),
                None,
            );
        }
        to_run
            .entry(krate.name.clone())
            .or_insert_with(|| (name.clone(), package, BTreeSet::new()))
            .2
            .extend(proving.into_iter().map(|h| h.name.clone()));
    }
    let mut proved = 0usize;
    for (krate, (name, package, harnesses)) in &to_run {
        let (Some(proofs), Some(suite)) = (&package.proofs, &package.suite) else {
            continue;
        };
        let mut job = match ws.job(name, &ws.head, "proofs", &suite.toolchain, &package.dir) {
            Ok(job) => job,
            Err(Blocked(reason)) => {
                tally.block(reason);
                continue;
            }
        };
        for harness in harnesses {
            let script = crate::workspace::substitute(
                &proofs.run,
                &[("crate", krate), ("harness", harness)],
            );
            match job.run(&script, None) {
                Ok(outcome) if outcome.success() => proved += 1,
                Ok(outcome) => tally.fail(
                    format!("proofs-{krate}-{harness}"),
                    format!(
                        "Kani harness {harness} in {krate} fails ({})",
                        outcome.describe()
                    ),
                    None,
                    None,
                ),
                Err(Blocked(reason)) => tally.block(reason),
            }
        }
        tally.ran(&job.commands, &job.log);
    }
    tally.finish("proofs", format!("{proved} Kani harnesses pass"))
}

fn crate_harnesses(root: &Path, dir: &str) -> Vec<Harness> {
    let mut out = Vec::new();
    let mut stack = vec![root.join(dir)];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.file_name().is_some_and(|n| n != "target") {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && let Ok(source) = std::fs::read_to_string(&path)
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.extend(harnesses(&rel.display().to_string(), &source));
            }
        }
    }
    out.sort_by(|a, b| (&a.file, &a.name).cmp(&(&b.file, &b.name)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::results::TestKey;

    #[test]
    fn failing_first_needs_a_reported_failure_or_a_test_that_passes_on_head() {
        let seen = |status, invocation_failed| Observed {
            status,
            invocation_failed,
        };
        assert_eq!(fails_first(seen(Some(Status::Failed), true), None), Ok(()));
        assert_eq!(
            fails_first(seen(Some(Status::Passed), false), None),
            Err(NotFailingFirst::Problem("passes before the implementation"))
        );
        assert_eq!(
            fails_first(seen(None, false), None),
            Err(NotFailingFirst::Problem("didn't run on the tests commit"))
        );
        // It can't import or compile against the base, and passes once implemented.
        assert_eq!(
            fails_first(seen(None, true), Some(seen(Some(Status::Passed), false))),
            Ok(())
        );
        // The environment can't run it at all: not evidence that it fails first.
        assert_eq!(
            fails_first(seen(None, true), Some(seen(None, true))),
            Err(NotFailingFirst::Unknown)
        );
        assert_eq!(
            fails_first(seen(None, true), None),
            Err(NotFailingFirst::Unknown)
        );
    }
    use pipelines_protocol::roles::{Contract, PlannedChange, PlannedTest, TestKind};

    pub(crate) fn plan(change_map: &[&str], tests: &[&str], deps: &[&str]) -> Plan {
        Plan {
            contract: Contract {
                summary: String::new(),
                acceptance_criteria: vec![],
                out_of_scope: vec![],
                rejected_claims: vec![],
            },
            tests: tests
                .iter()
                .map(|name| PlannedTest {
                    criterion: 0,
                    name: (*name).into(),
                    kind: TestKind::Normal,
                    input: String::new(),
                    expected: String::new(),
                })
                .collect(),
            change_map: change_map
                .iter()
                .map(|p| PlannedChange {
                    path: (*p).into(),
                    behavior: String::new(),
                })
                .collect(),
            reuse: vec![],
            public_api_changes: vec![],
            new_dependencies: deps.iter().map(|d| (*d).to_owned()).collect(),
            needs_property_tests: false,
            critical_rust: vec![],
            parity_out_of_scope: vec![],
            bug: None,
            risks: vec![],
            open_questions: vec![],
        }
    }

    #[test]
    fn the_plans_test_files_are_on_the_map_and_other_test_files_are_not() {
        let plan = plan(&["src/a.py"], &["tests/test_a.py::test_new"], &[]);
        let changed = [
            "src/a.py",
            "tests/test_a.py",
            "tests/test_other.py",
            "src/b.py",
        ]
        .map(String::from);
        assert_eq!(
            off_map(&plan, &changed),
            ["tests/test_other.py", "src/b.py"].map(String::from)
        );
    }

    #[test]
    fn unplanned_dependencies_and_lock_entries_are_found() -> Result<(), String> {
        let files = vec![
            (
                "pkg/pyproject.toml".to_owned(),
                Some("[project]\ndependencies = [\"a\"]\n".to_owned()),
                Some("[project]\ndependencies = [\"a\", \"httpx>=1\", \"rich\"]\n".to_owned()),
            ),
            (
                "package-lock.json".to_owned(),
                Some(r#"{"packages": {}}"#.to_owned()),
                Some(r#"{"packages": {"node_modules/left-pad": {}}}"#.to_owned()),
            ),
            (
                "uv.lock".to_owned(),
                Some(String::new()),
                Some("[[package]]\nname = \"httpx\"\n[[package]]\nname = \"h11\"\n".to_owned()),
            ),
        ];
        assert_eq!(
            unplanned(&["httpx".into()], &files)?,
            vec![
                Unplanned {
                    file: "pkg/pyproject.toml".into(),
                    name: "rich".into(),
                    locked: false
                },
                Unplanned {
                    file: "package-lock.json".into(),
                    name: "left-pad".into(),
                    locked: true
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn a_new_manifest_counts_every_dependency_as_added() -> Result<(), String> {
        let files = vec![(
            "new/package.json".to_owned(),
            None,
            Some(r#"{"dependencies": {"zod": "3"}}"#.to_owned()),
        )];
        assert_eq!(unplanned(&[], &files)?.len(), 1);
        assert!(unplanned(&["zod@3".into()], &files)?.is_empty());
        Ok(())
    }

    #[test]
    fn parametrized_cases_stand_for_their_planned_test() {
        let results = Results {
            tests: [
                ("t.py::test_x[a]", Status::Passed),
                ("t.py::test_x[b]", Status::Failed),
                ("t.py::test_xy", Status::Passed),
            ]
            .into_iter()
            .map(|(id, s)| {
                (
                    TestKey {
                        variant: String::new(),
                        id: id.into(),
                    },
                    s,
                )
            })
            .collect(),
        };
        assert_eq!(
            planned_status(&results, "t.py::test_x"),
            Some(Status::Failed)
        );
        assert_eq!(
            planned_status(&results, "t.py::test_xy"),
            Some(Status::Passed)
        );
        assert_eq!(planned_status(&results, "t.py::test_z"), None);
    }

    #[test]
    fn harnesses_are_found_and_matched_to_critical_items() {
        let source = "fn parse() {}\n#[kani::proof]\n#[kani::unwind(4)]\nfn proves_parse() { let x = kani::any(); assert!(parse_len(x) < 4); { } }\n#[kani::proof]\nfn other() { reparse(); }\n";
        let all = harnesses("src/p.rs", source);
        assert_eq!(
            all.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            ["proves_parse", "other"]
        );
        assert_eq!(
            proving("src/p.rs::parse_len", &all)
                .iter()
                .map(|h| h.name.as_str())
                .collect::<Vec<_>>(),
            ["proves_parse"]
        );
        assert!(
            proving("src/p.rs::parse", &all).is_empty(),
            "`reparse` and `parse_len` don't name `parse`"
        );
        assert_eq!(proving("src/p.rs", &all).len(), 2);
    }
}
