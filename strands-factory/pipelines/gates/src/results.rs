//! Test results, read from `JUnit` XML (pytest, Vitest) or libtest output (`cargo test`).
//!
//! Every test gets a canonical id, `<repository-relative file>::<name within the file>`, so a
//! base run and a head run compare test by test, and a plan's test names (written in the same
//! form) find their results. pytest: `strands-py/tests/x/test_a.py::TestA::test_b[p]`. Vitest:
//! `strands-ts/src/__tests__/a.test.ts::Agent > streams`. Rust: `harness-rs/x/src/models/tests.rs::maps`.

use std::collections::BTreeMap;

use quick_xml::events::Event;

/// A test's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// It passed.
    Passed,
    /// It was skipped or ignored.
    Skipped,
    /// It failed or errored.
    Failed,
}

/// One test, by variant (a Vitest project, empty otherwise) and canonical id.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TestKey {
    /// The Vitest project, or empty.
    pub variant: String,
    /// The canonical id.
    pub id: String,
}

impl std::fmt::Display for TestKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.variant.is_empty() {
            f.write_str(&self.id)
        } else {
            write!(f, "[{}] {}", self.variant, self.id)
        }
    }
}

/// A suite run's results. A test reported twice keeps its worst outcome.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Results {
    /// Every test.
    pub tests: BTreeMap<TestKey, Status>,
}

impl Results {
    fn add(&mut self, variant: &str, id: String, status: Status) {
        let entry = self
            .tests
            .entry(TestKey {
                variant: variant.to_owned(),
                id,
            })
            .or_insert(status);
        *entry = (*entry).max(status);
    }

    /// The outcome of the test `id` in any variant: failed if it failed in one.
    #[must_use]
    pub fn status_of(&self, id: &str) -> Option<Status> {
        self.tests
            .iter()
            .filter(|(key, _)| key.id == id)
            .map(|(_, status)| *status)
            .max()
    }

    /// How many tests have `status`.
    #[must_use]
    pub fn count(&self, status: Status) -> usize {
        self.tests.values().filter(|s| **s == status).count()
    }

    /// `412 passed, 3 skipped, 1 failed`.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} passed, {} skipped, {} failed",
            self.count(Status::Passed),
            self.count(Status::Skipped),
            self.count(Status::Failed)
        )
    }
}

/// Where a run happened, for turning reported names into canonical ids.
pub struct Origin<'a> {
    /// The run's directory, repository-relative (`""` for the root).
    pub dir: &'a str,
    /// Whether a repository-relative path exists in the checkout that ran.
    pub exists: &'a dyn Fn(&str) -> bool,
}

impl Origin<'_> {
    fn path(&self, rel: &str) -> String {
        let rel = rel.trim_start_matches("./");
        if self.dir.is_empty() {
            rel.to_owned()
        } else {
            format!("{}/{rel}", self.dir.trim_end_matches('/'))
        }
    }
}

/// A `JUnit` file that couldn't be read.
#[derive(Debug, thiserror::Error)]
#[error("reading JUnit XML: {0}")]
pub struct JunitError(String);

/// Parses pytest or Vitest `JUnit` XML.
///
/// # Errors
///
/// Returns a [`JunitError`] when the XML is malformed.
pub fn parse_junit(xml: &str, origin: &Origin<'_>) -> Result<Results, JunitError> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut results = Results::default();
    let mut open: Option<(BTreeMap<String, String>, Status)> = None;
    loop {
        match reader.read_event().map_err(|e| JunitError(e.to_string()))? {
            Event::Start(e) if e.name().as_ref() == "testcase" => {
                open = Some((attributes(&e)?, Status::Passed));
            }
            Event::Empty(e) if e.name().as_ref() == "testcase" => {
                let attrs = attributes(&e)?;
                let (variant, id) = junit_id(&attrs, origin);
                results.add(&variant, id, Status::Passed);
            }
            Event::Start(e) | Event::Empty(e) => {
                if let Some((_, status)) = open.as_mut() {
                    match e.name().as_ref() {
                        "failure" | "error" => *status = Status::Failed,
                        "skipped" => *status = (*status).max(Status::Skipped),
                        _ => {}
                    }
                }
            }
            Event::End(e) if e.name().as_ref() == "testcase" => {
                if let Some((attrs, status)) = open.take() {
                    let (variant, id) = junit_id(&attrs, origin);
                    results.add(&variant, id, status);
                }
            }
            Event::Eof => return Ok(results),
            _ => {}
        }
    }
}

fn attributes(
    e: &quick_xml::events::BytesStart<'_>,
) -> Result<BTreeMap<String, String>, JunitError> {
    e.attributes()
        .map(|a| {
            let a = a.map_err(|e| JunitError(e.to_string()))?;
            let value = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|e| JunitError(e.to_string()))?
                .into_owned();
            Ok((a.key.as_ref().to_owned(), value))
        })
        .collect()
}

/// `(variant, canonical id)` of a `JUnit` test case.
fn junit_id(attrs: &BTreeMap<String, String>, origin: &Origin<'_>) -> (String, String) {
    let classname = attrs.get("classname").map_or("", String::as_str);
    let name = attrs.get("name").map_or("", String::as_str);
    // Vitest: the classname is the file, optionally prefixed by the project.
    if let Some((variant, file)) = vitest_file(classname, origin) {
        return (variant, format!("{}::{name}", origin.path(&file)));
    }
    // pytest: `file` when the family records it, else resolved from the dotted classname.
    if let Some(file) = attrs.get("file").filter(|f| {
        std::path::Path::new(f.as_str())
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("py"))
    }) {
        let module = file[..file.len() - 3].replace('/', ".");
        let class = classname
            .strip_prefix(&module)
            .map_or("", |c| c.trim_start_matches('.'));
        return (String::new(), pytest_id(&origin.path(file), class, name));
    }
    let segments: Vec<&str> = classname.split('.').filter(|s| !s.is_empty()).collect();
    for k in (1..=segments.len()).rev() {
        let file = format!("{}.py", segments[..k].join("/"));
        if (origin.exists)(&origin.path(&file)) {
            let class = segments[k..].join("::");
            return (String::new(), pytest_id(&origin.path(&file), &class, name));
        }
    }
    let class = if classname.is_empty() {
        String::new()
    } else {
        format!("{classname}::")
    };
    (String::new(), format!("{}{class}{name}", origin.path("")))
}

fn pytest_id(file: &str, class: &str, name: &str) -> String {
    let class = class.replace('.', "::");
    if class.is_empty() {
        format!("{file}::{name}")
    } else {
        format!("{file}::{class}::{name}")
    }
}

fn vitest_file(classname: &str, origin: &Origin<'_>) -> Option<(String, String)> {
    let is_ts = |f: &str| {
        [".ts", ".tsx", ".mts", ".cts", ".js", ".mjs"]
            .iter()
            .any(|ext| f.ends_with(ext))
    };
    if !is_ts(classname) {
        return None;
    }
    if (origin.exists)(&origin.path(classname)) {
        return Some((String::new(), classname.to_owned()));
    }
    let (variant, file) = classname.split_once('/')?;
    Some((variant.to_owned(), file.to_owned()))
}

/// Parses `cargo test` output: each `Running <target>` line names the target its tests belong to.
#[must_use]
pub fn parse_libtest(output: &str, origin: &Origin<'_>) -> Results {
    let mut results = Results::default();
    let mut target: Option<String> = None;
    let mut doc_seen: BTreeMap<String, u32> = BTreeMap::new();
    for line in output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Running ") {
            let path = rest.strip_prefix("unittests ").unwrap_or(rest);
            let path = path.split(" (").next().unwrap_or(path);
            target = Some(resolve_target(path, origin));
            continue;
        }
        if line.starts_with("Doc-tests ") {
            target = None;
            continue;
        }
        let Some(rest) = line.strip_prefix("test ") else {
            continue;
        };
        let Some((name, verdict)) = rest.rsplit_once(" ... ") else {
            continue;
        };
        let status = match verdict {
            "ok" => Status::Passed,
            "FAILED" => Status::Failed,
            v if v.starts_with("ignored") => Status::Skipped,
            _ => continue,
        };
        let id = match (&target, name.split_once(" - ")) {
            (None, Some((file, item))) => {
                let item = item.split(" (line ").next().unwrap_or(item);
                let key = format!("{file}::{item}");
                let n = doc_seen.entry(key.clone()).or_insert(0);
                *n += 1;
                let file = resolve_target(file, origin);
                format!("{file}::doc {item} #{n}")
            }
            (Some(target), _) => rust_id(target, name, origin),
            (None, None) => continue,
        };
        results.add("", id, status);
    }
    results
}

fn resolve_target(path: &str, origin: &Origin<'_>) -> String {
    let joined = origin.path(path);
    if (origin.exists)(&joined) {
        joined
    } else {
        path.to_owned()
    }
}

/// The canonical id of libtest test `name` in `target` (a crate root such as `x/src/lib.rs`, or
/// an integration test file): the most specific module file that exists, then the rest of the
/// path.
fn rust_id(target: &str, name: &str, origin: &Origin<'_>) -> String {
    let segments: Vec<&str> = name.split("::").collect();
    if let Some(src) = target
        .strip_suffix("/lib.rs")
        .or_else(|| target.strip_suffix("/main.rs"))
    {
        for k in (1..segments.len()).rev() {
            let module = segments[..k].join("/");
            for file in [
                format!("{src}/{module}.rs"),
                format!("{src}/{module}/mod.rs"),
            ] {
                if (origin.exists)(&file) {
                    return format!("{file}::{}", segments[k..].join("::"));
                }
            }
        }
    }
    format!("{target}::{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    type Exists<'a> = Box<dyn Fn(&str) -> bool + 'a>;

    fn origin<'a>(dir: &'a str, files: &'a [&'a str]) -> (String, Exists<'a>) {
        (dir.to_owned(), Box::new(move |p: &str| files.contains(&p)))
    }

    #[test]
    fn pytest_ids_resolve_the_module_file_and_class() -> Result<(), JunitError> {
        let files = ["strands-py/tests/strands/models/test_sagemaker.py"];
        let (dir, exists) = origin("strands-py", &files);
        let origin = Origin {
            dir: &dir,
            exists: &*exists,
        };
        let xml = r#"<?xml version="1.0"?><testsuites><testsuite>
            <testcase classname="tests.strands.models.test_sagemaker" name="test_a[x-1]" time="0.1"/>
            <testcase classname="tests.strands.models.test_sagemaker.TestModel" name="test_b"><failure message="boom"/></testcase>
            <testcase classname="tests.strands.models.test_sagemaker" name="test_c"><skipped/></testcase>
            <testcase classname="" name="tests.strands.broken"><error message="collection failure"/></testcase>
            <testcase classname="tests.strands.models.test_sagemaker" name="test_d" file="tests/strands/models/test_sagemaker.py"/>
        </testsuite></testsuites>"#;
        let results = parse_junit(xml, &origin)?;
        let got: Vec<(String, Status)> = results
            .tests
            .iter()
            .map(|(k, s)| (k.id.clone(), *s))
            .collect();
        let file = "strands-py/tests/strands/models/test_sagemaker.py";
        assert_eq!(
            got,
            vec![
                ("strands-py/tests.strands.broken".to_owned(), Status::Failed),
                (format!("{file}::TestModel::test_b"), Status::Failed),
                (format!("{file}::test_a[x-1]"), Status::Passed),
                (format!("{file}::test_c"), Status::Skipped),
                (format!("{file}::test_d"), Status::Passed),
            ]
        );
        Ok(())
    }

    #[test]
    fn vitest_ids_keep_the_project_as_the_variant() -> Result<(), JunitError> {
        let files = ["strands-ts/src/__tests__/agent.test.ts"];
        let (dir, exists) = origin("strands-ts", &files);
        let origin = Origin {
            dir: &dir,
            exists: &*exists,
        };
        let xml = r#"<testsuites>
            <testcase classname="unit-node/src/__tests__/agent.test.ts" name="Agent &gt; streams"></testcase>
            <testcase classname="unit-browser/src/__tests__/agent.test.ts" name="Agent &gt; streams"><failure/></testcase>
            <testcase classname="src/__tests__/agent.test.ts" name="plain"/>
        </testsuites>"#;
        let results = parse_junit(xml, &origin)?;
        let id = "strands-ts/src/__tests__/agent.test.ts::Agent > streams";
        assert_eq!(results.status_of(id), Some(Status::Failed));
        assert_eq!(
            results
                .tests
                .keys()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            vec![
                "strands-ts/src/__tests__/agent.test.ts::plain".to_owned(),
                format!("[unit-browser] {id}"),
                format!("[unit-node] {id}"),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_test_reported_twice_keeps_its_worst_outcome() -> Result<(), JunitError> {
        let (dir, exists) = origin("", &[]);
        let origin = Origin {
            dir: &dir,
            exists: &*exists,
        };
        let xml = r#"<testsuites><testcase classname="m" name="t"/><testcase classname="m" name="t"><failure/></testcase><testcase classname="m" name="t"/></testsuites>"#;
        assert_eq!(
            parse_junit(xml, &origin)?.status_of("m::t"),
            Some(Status::Failed)
        );
        Ok(())
    }

    #[test]
    fn libtest_ids_map_modules_to_their_files() {
        let files = [
            "harness-rs/strands-harness/src/lib.rs",
            "harness-rs/strands-harness/src/models.rs",
            "harness-rs/strands-harness/src/models/tests.rs",
            "harness-rs/strands-harness/tests/agent.rs",
        ];
        let (dir, exists) = origin("", &files);
        let origin = Origin {
            dir: &dir,
            exists: &*exists,
        };
        let output = "\
     Running unittests harness-rs/strands-harness/src/lib.rs (target/debug/deps/strands_harness-1a)

running 4 tests
test models::tests::maps_effort ... ok
test models::helper_test ... FAILED
test top_level ... ok
test models::tests::slow ... ignored, needs network
     Running harness-rs/strands-harness/tests/agent.rs (target/debug/deps/agent-2b)
test runs_tools ... ok
   Doc-tests strands_harness
test harness-rs/strands-harness/src/lib.rs - Agent::new (line 12) ... ok
test harness-rs/strands-harness/src/lib.rs - Agent::new (line 40) ... ok
";
        let results = parse_libtest(output, &origin);
        let ids: Vec<String> = results.tests.keys().map(|k| k.id.clone()).collect();
        let base = "harness-rs/strands-harness";
        assert_eq!(
            ids,
            vec![
                format!("{base}/src/lib.rs::doc Agent::new #1"),
                format!("{base}/src/lib.rs::doc Agent::new #2"),
                format!("{base}/src/lib.rs::top_level"),
                format!("{base}/src/models.rs::helper_test"),
                format!("{base}/src/models/tests.rs::maps_effort"),
                format!("{base}/src/models/tests.rs::slow"),
                format!("{base}/tests/agent.rs::runs_tools"),
            ]
        );
        assert_eq!(
            results.status_of(&format!("{base}/src/models.rs::helper_test")),
            Some(Status::Failed)
        );
        assert_eq!(
            results.status_of(&format!("{base}/src/models/tests.rs::slow")),
            Some(Status::Skipped)
        );
        assert_eq!(results.summary(), "5 passed, 1 skipped, 1 failed");
    }
}
