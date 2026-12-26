//! `SuiteDiff` and `ChangedLineCoverage`: the full suite on base and head, and the head suite's
//! coverage of every changed executable line.

use std::collections::BTreeSet;

use crate::coverage::Coverage;
use crate::git::ChangedFile;
use crate::results::{Results, Status};

use super::{Context, Tally, Verdict};

/// How a test regressed from base to head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Regression {
    /// It fails on head and didn't on base.
    Failing,
    /// It's skipped on head and passed on base.
    Skipped,
    /// It ran on base and is gone on head.
    Deleted,
}

/// Every test that regressed from `base` to `head`.
#[must_use]
pub fn regressions(base: &Results, head: &Results) -> Vec<(String, Regression)> {
    let mut out = Vec::new();
    for (key, status) in &head.tests {
        let before = base.tests.get(key).copied();
        match status {
            Status::Failed if before != Some(Status::Failed) => {
                out.push((key.to_string(), Regression::Failing));
            }
            Status::Skipped if before == Some(Status::Passed) => {
                out.push((key.to_string(), Regression::Skipped));
            }
            _ => {}
        }
    }
    for key in base.tests.keys() {
        if !head.tests.contains_key(key) {
            out.push((key.to_string(), Regression::Deleted));
        }
    }
    out
}

/// `SuiteDiff`: the full suite of every affected package on base and head. Fails on anything newly
/// failing, newly skipped or deleted, or fewer collected tests.
pub(super) fn suite_diff(ctx: &Context<'_>) -> Verdict {
    let packages: Vec<&String> = ctx
        .affected()
        .filter(|(_, p)| p.suite.is_some())
        .map(|(n, _)| n)
        .collect();
    if packages.is_empty() {
        return Verdict::not_applicable("the change affects no package with a unit suite");
    }
    let mut tally = Tally::default();
    let mut summaries = Vec::new();
    std::thread::scope(|scope| {
        let handles: Vec<_> = packages
            .iter()
            .map(|name| {
                let base = scope.spawn(move || ctx.base_suite(name).map(|_| ()));
                let head = scope.spawn(move || ctx.head_suite(name).map(|_| ()));
                (name, base, head)
            })
            .collect();
        for (name, base, head) in handles {
            let _ = (base.join(), head.join());
            let (Some(base), Some(head)) = (ctx.base_suite(name), ctx.head_suite(name)) else {
                continue;
            };
            tally.ran_suite(base);
            tally.ran_suite(head);
            let (Ok(base), Ok(head)) = (&base.output, &head.output) else {
                continue;
            };
            let base = match &base.results {
                Ok(results) => results,
                Err(reason) => {
                    tally.block(format!(
                        "{name}: the base suite produced no results ({reason})"
                    ));
                    continue;
                }
            };
            let head = match &head.results {
                Ok(results) => results,
                Err(reason) => {
                    tally.fail(
                        format!("suite-diff-{name}-results"),
                        format!("{name}: the head suite produced no results ({reason}); the base reported {}", base.tests.len()),
                        None,
                        None,
                    );
                    continue;
                }
            };
            for (test, regression) in regressions(base, head) {
                let (kind, message) = match regression {
                    Regression::Failing => ("failing", "fails on head and didn't on base"),
                    Regression::Skipped => ("skipped", "is skipped on head and passed on base"),
                    Regression::Deleted => ("deleted", "ran on base and is gone on head"),
                };
                let path = crate::selection::split(test.rsplit("] ").next().unwrap_or(&test))
                    .map(|(f, _)| f.to_owned());
                tally.fail(
                    format!("suite-diff-{kind}-{test}"),
                    format!("{test} {message}"),
                    path.as_deref(),
                    None,
                );
            }
            if head.tests.len() < base.tests.len() {
                tally.fail(
                    format!("suite-diff-{name}-count"),
                    format!(
                        "{name}: {} tests collected on head, {} on base",
                        head.tests.len(),
                        base.tests.len()
                    ),
                    None,
                    None,
                );
            }
            summaries.push(format!(
                "{name}: {} → {} tests",
                base.tests.len(),
                head.tests.len()
            ));
        }
    });
    tally.finish("suite-diff", summaries.join("; "))
}

/// A changed line no test runs: `(path, Some(line))`, or `(path, None)` for a file the coverage
/// doesn't measure at all.
#[must_use]
pub fn uncovered(files: &[&ChangedFile], coverage: &Coverage) -> Vec<(String, Option<u32>)> {
    let mut out = Vec::new();
    for file in files {
        if file.lines.is_empty() {
            continue;
        }
        let Some(measured) = coverage.files.get(&file.path) else {
            out.push((file.path.clone(), None));
            continue;
        };
        for line in &file.lines {
            if measured.lines.get(line) == Some(&false) {
                out.push((file.path.clone(), Some(*line)));
            }
        }
    }
    out
}

/// How many changed lines `coverage` counts as executable.
fn executable(files: &[&ChangedFile], coverage: &Coverage) -> usize {
    files
        .iter()
        .filter_map(|f| coverage.files.get(&f.path).map(|c| (f, c)))
        .map(|(f, c)| f.lines.iter().filter(|l| c.lines.contains_key(l)).count())
        .sum()
}

/// `ChangedLineCoverage`: every changed executable source line of every affected package runs in
/// its head suite.
pub(super) fn coverage(ctx: &Context<'_>) -> Verdict {
    let mut tally = Tally::default();
    let mut measured = 0usize;
    let mut packages = BTreeSet::new();
    for (name, package) in ctx.affected() {
        let files = ctx.changed_sources(package);
        if files.iter().all(|f| f.lines.is_empty()) {
            continue;
        }
        packages.insert(name.as_str());
        let Some(run) = ctx.head_suite(name) else {
            tally.block(format!(
                "{name}: changed sources, but no suite measures coverage"
            ));
            continue;
        };
        tally.ran_suite(run);
        let Ok(output) = &run.output else { continue };
        let coverage = match &output.coverage {
            Some(Ok(coverage)) => coverage,
            Some(Err(reason)) => {
                tally.block(format!("{name}: {reason}"));
                continue;
            }
            None => {
                tally.block(format!("{name}: the suite records no coverage"));
                continue;
            }
        };
        measured += executable(&files, coverage);
        for (path, line) in uncovered(&files, coverage) {
            match line {
                Some(line) => tally.fail(
                    format!("coverage-{path}:{line}"),
                    format!("{path}:{line} is changed and no test runs it"),
                    Some(&path),
                    Some(line),
                ),
                None => tally.fail(
                    format!("coverage-{path}"),
                    format!("{path} is changed and the suite's coverage doesn't measure it"),
                    Some(&path),
                    None,
                ),
            }
        }
    }
    if packages.is_empty() {
        return Verdict::not_applicable("no changed implementation source lines");
    }
    tally.finish(
        "coverage",
        format!("{measured}/{measured} changed executable lines covered"),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::coverage::FileCoverage;
    use crate::results::TestKey;

    fn results(tests: &[(&str, Status)]) -> Results {
        Results {
            tests: tests
                .iter()
                .map(|(id, s)| {
                    (
                        TestKey {
                            variant: String::new(),
                            id: (*id).to_owned(),
                        },
                        *s,
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn regressions_are_new_failures_new_skips_and_deletions_only() {
        let base = results(&[
            ("a::still_passes", Status::Passed),
            ("a::breaks", Status::Passed),
            ("a::already_failing", Status::Failed),
            ("a::now_skipped", Status::Passed),
            ("a::was_skipped", Status::Skipped),
            ("a::deleted", Status::Passed),
        ]);
        let head = results(&[
            ("a::still_passes", Status::Passed),
            ("a::breaks", Status::Failed),
            ("a::already_failing", Status::Failed),
            ("a::now_skipped", Status::Skipped),
            ("a::was_skipped", Status::Skipped),
            ("a::new_failing", Status::Failed),
            ("a::new_passing", Status::Passed),
        ]);
        assert_eq!(
            regressions(&base, &head),
            vec![
                ("a::breaks".to_owned(), Regression::Failing),
                ("a::new_failing".to_owned(), Regression::Failing),
                ("a::now_skipped".to_owned(), Regression::Skipped),
                ("a::deleted".to_owned(), Regression::Deleted),
            ]
        );
    }

    #[test]
    fn uncovered_lines_are_executable_unrun_changed_lines() {
        let changed = ChangedFile {
            path: "src/a.py".into(),
            added: false,
            deleted: false,
            lines: BTreeSet::from([1, 2, 3, 4]),
        };
        let unmeasured = ChangedFile {
            path: "src/b.py".into(),
            ..changed.clone()
        };
        let empty = ChangedFile {
            path: "src/c.py".into(),
            lines: BTreeSet::new(),
            ..changed.clone()
        };
        let coverage = Coverage {
            files: BTreeMap::from([(
                "src/a.py".to_owned(),
                FileCoverage {
                    // line 3 is a comment: not executable, so not counted
                    lines: BTreeMap::from([(1, true), (2, false), (4, false)]),
                    tests: BTreeMap::new(),
                },
            )]),
        };
        let files = [&changed, &unmeasured, &empty];
        assert_eq!(
            uncovered(&files, &coverage),
            vec![
                ("src/a.py".to_owned(), Some(2)),
                ("src/a.py".to_owned(), Some(4)),
                ("src/b.py".to_owned(), None)
            ]
        );
        assert_eq!(executable(&files, &coverage), 3);
    }
}
