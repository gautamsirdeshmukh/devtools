//! Line coverage, read from coverage.py JSON (with the tests that ran each line) or LCOV.

use std::collections::{BTreeMap, BTreeSet};

/// One file's coverage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileCoverage {
    /// Every executable line, and whether a test ran it.
    pub lines: BTreeMap<u32, bool>,
    /// The tests (pytest node ids, relative to the run's directory) that ran each line, when the
    /// format records them.
    pub tests: BTreeMap<u32, BTreeSet<String>>,
}

/// Coverage of a run, by repository-relative path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Every measured file.
    pub files: BTreeMap<String, FileCoverage>,
}

/// Coverage data that couldn't be read.
#[derive(Debug, thiserror::Error)]
#[error("reading coverage: {0}")]
pub struct CoverageError(String);

/// Turns a reported path into a repository-relative one: absolute paths lose the checkout root,
/// relative ones are under the run's directory.
fn repo_path(path: &str, checkout: &str, dir: &str) -> String {
    if let Some(rel) = path.strip_prefix(checkout) {
        return rel.trim_start_matches('/').to_owned();
    }
    let path = path.trim_start_matches("./");
    if dir.is_empty() {
        path.to_owned()
    } else {
        format!("{}/{path}", dir.trim_end_matches('/'))
    }
}

/// Parses an LCOV tracefile. `checkout` is the absolute checkout root, `dir` the run's
/// repository-relative directory.
#[must_use]
pub fn parse_lcov(text: &str, checkout: &str, dir: &str) -> Coverage {
    let mut coverage = Coverage::default();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("SF:") {
            current = Some(repo_path(path.trim(), checkout, dir));
        } else if let Some(data) = line.strip_prefix("DA:") {
            let Some(file) = &current else { continue };
            let mut parts = data.split(',');
            let (Some(Ok(line)), Some(Ok(hits))) = (
                parts.next().map(str::parse::<u32>),
                parts.next().map(|h| h.trim().parse::<f64>()),
            ) else {
                continue;
            };
            let hit = coverage
                .files
                .entry(file.clone())
                .or_default()
                .lines
                .entry(line)
                .or_insert(false);
            *hit |= hits > 0.0;
        } else if line.trim() == "end_of_record" {
            current = None;
        }
    }
    coverage
}

/// Parses `coverage json --show-contexts` output. Dynamic contexts name the pytest node that ran
/// a line (`tests/x.py::test_a|run`, possibly after a static context).
///
/// # Errors
///
/// Returns a [`CoverageError`] when the JSON isn't a coverage.py report.
pub fn parse_coverage_py(json: &str, checkout: &str, dir: &str) -> Result<Coverage, CoverageError> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| CoverageError(e.to_string()))?;
    let files = value["files"]
        .as_object()
        .ok_or_else(|| CoverageError("no `files` object".into()))?;
    let mut coverage = Coverage::default();
    for (path, data) in files {
        let mut file = FileCoverage::default();
        let lines = |key: &str| {
            data[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_u64)
                .filter_map(|n| u32::try_from(n).ok())
                .collect::<Vec<_>>()
        };
        for line in lines("missing_lines") {
            file.lines.insert(line, false);
        }
        for line in lines("executed_lines") {
            file.lines.insert(line, true);
        }
        if let Some(contexts) = data["contexts"].as_object() {
            for (line, names) in contexts {
                let Ok(line) = line.parse::<u32>() else {
                    continue;
                };
                let tests: BTreeSet<String> = names
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_str)
                    .filter_map(test_of_context)
                    .collect();
                if !tests.is_empty() {
                    file.tests.insert(line, tests);
                }
            }
        }
        coverage.files.insert(repo_path(path, checkout, dir), file);
    }
    Ok(coverage)
}

/// The pytest node id in a coverage context such as `thread|tests/a.py::test_b|run`.
fn test_of_context(context: &str) -> Option<String> {
    let node = context.split('|').find(|part| part.contains("::"))?;
    Some(node.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcov_paths_become_repository_relative_and_hits_merge() {
        let text = "\
TN:
SF:/work/trees/head/harness-rs/x/src/lib.rs
DA:1,0
DA:2,5
DA:2,0
end_of_record
SF:src/agent.ts
DA:10,1
DA:11,0,abc
end_of_record
";
        let coverage = parse_lcov(text, "/work/trees/head", "strands-ts");
        assert_eq!(
            coverage.files["harness-rs/x/src/lib.rs"].lines,
            BTreeMap::from([(1, false), (2, true)])
        );
        assert_eq!(
            coverage.files["strands-ts/src/agent.ts"].lines,
            BTreeMap::from([(10, true), (11, false)])
        );
    }

    #[test]
    fn coverage_py_records_lines_and_the_tests_that_ran_them() -> Result<(), CoverageError> {
        let json = r#"{"meta": {}, "files": {"src/strands/a.py": {
            "executed_lines": [1, 2], "missing_lines": [3], "excluded_lines": [9],
            "contexts": {"1": [""], "2": ["thread|tests/strands/test_a.py::test_x|run", "tests/strands/test_a.py::TestA::test_y[1]|setup"]}
        }}}"#;
        let coverage = parse_coverage_py(json, "/work/head", "strands-py")?;
        let file = &coverage.files["strands-py/src/strands/a.py"];
        assert_eq!(
            file.lines,
            BTreeMap::from([(1, true), (2, true), (3, false)])
        );
        assert_eq!(
            file.tests,
            BTreeMap::from([(
                2,
                BTreeSet::from([
                    "tests/strands/test_a.py::TestA::test_y[1]".to_owned(),
                    "tests/strands/test_a.py::test_x".to_owned(),
                ])
            )])
        );
        Ok(())
    }

    #[test]
    fn coverage_py_rejects_other_json() {
        assert!(parse_coverage_py("{}", "/w", "").is_err());
    }
}
