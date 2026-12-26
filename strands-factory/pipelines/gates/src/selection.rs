//! Running chosen tests: a plan names its tests by canonical id (see [`crate::results`]), and
//! each framework selects them its own way.

use std::collections::BTreeMap;

use crate::config::Framework;

/// The file and the name within it of a canonical test id (`<file>::<name>`).
#[must_use]
pub fn split(id: &str) -> Option<(&str, &str)> {
    id.split_once("::")
        .filter(|(file, name)| !file.is_empty() && !name.is_empty())
}

/// A Rust crate: its package name and repository-relative directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crate {
    /// `[package] name`.
    pub name: String,
    /// The directory holding its `Cargo.toml`.
    pub dir: String,
}

/// The `{args}` of each invocation that runs `ids` from `dir` (repository-relative) with
/// `framework`. `crate_of` finds the crate a Rust file belongs to.
///
/// pytest takes every node id in one run. Vitest runs one file and full-name pattern per test.
/// `cargo test` runs one target per invocation, with exact libtest filters.
#[must_use]
pub fn invocations(
    framework: Framework,
    ids: &[String],
    dir: &str,
    crate_of: &dyn Fn(&str) -> Option<Crate>,
) -> Vec<String> {
    let relative = |file: &str| -> String {
        if dir.is_empty() {
            file.to_owned()
        } else {
            file.strip_prefix(&format!("{}/", dir.trim_end_matches('/')))
                .unwrap_or(file)
                .to_owned()
        }
    };
    match framework {
        Framework::Pytest => {
            let nodes: Vec<String> = ids
                .iter()
                .filter_map(|id| split(id))
                .map(|(file, name)| quote(&format!("{}::{name}", relative(file))))
                .collect();
            if nodes.is_empty() {
                Vec::new()
            } else {
                vec![nodes.join(" ")]
            }
        }
        Framework::Vitest => ids
            .iter()
            .filter_map(|id| split(id))
            .map(|(file, name)| {
                let pattern = format!("^{}$", escape_regex(&name.replace(" > ", " ")));
                format!("{} -t {}", quote(&relative(file)), quote(&pattern))
            })
            .collect(),
        Framework::Cargo => {
            let mut targets: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
            for (file, name) in ids.iter().filter_map(|id| split(id)) {
                let Some(krate) = crate_of(file) else {
                    continue;
                };
                let Some((target, module)) = rust_target(&krate, file) else {
                    continue;
                };
                let filter = if module.is_empty() {
                    name.to_owned()
                } else {
                    format!("{module}::{name}")
                };
                targets
                    .entry((krate.name.clone(), target))
                    .or_default()
                    .push(quote(&filter));
            }
            targets
                .into_iter()
                .map(|((krate, target), filters)| {
                    format!("-p {krate} {target} -- --exact {}", filters.join(" "))
                })
                .collect()
        }
    }
}

/// The cargo target flag of `file` in `krate`, and the module path of that file within it.
fn rust_target(krate: &Crate, file: &str) -> Option<(String, String)> {
    let rel = file.strip_prefix(&format!("{}/", krate.dir))?;
    let rel = rel.strip_suffix(".rs")?;
    if let Some(module) = rel.strip_prefix("src/") {
        let module = module.strip_suffix("/mod").unwrap_or(module);
        let module = if module == "lib" { "" } else { module };
        return Some(("--lib".into(), module.replace('/', "::")));
    }
    let test = rel.strip_prefix("tests/")?;
    let (target, module) = test.split_once('/').unwrap_or((test, ""));
    let module = module.strip_suffix("/mod").unwrap_or(module);
    let module = if module == "main" { "" } else { module };
    Some((format!("--test {target}"), module.replace('/', "::")))
}

/// `text` as one POSIX shell word.
#[must_use]
pub fn quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

fn escape_regex(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if r"\.^$|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_crate(_: &str) -> Option<Crate> {
        None
    }

    #[test]
    fn pytest_runs_every_node_relative_to_its_directory_in_one_invocation() {
        let ids = vec![
            "strands-py/tests/strands/test_a.py::test_x[1-a]".to_owned(),
            "strands-py/tests/strands/test_a.py::TestA::test_y".to_owned(),
        ];
        assert_eq!(
            invocations(Framework::Pytest, &ids, "strands-py", &no_crate),
            vec!["'tests/strands/test_a.py::test_x[1-a]' tests/strands/test_a.py::TestA::test_y"]
        );
    }

    #[test]
    fn vitest_runs_each_test_by_file_and_escaped_full_name() {
        let ids = vec!["strands-ts/src/__tests__/agent.test.ts::Agent > streams (ok)".to_owned()];
        assert_eq!(
            invocations(Framework::Vitest, &ids, "strands-ts", &no_crate),
            vec![r"src/__tests__/agent.test.ts -t '^Agent streams \(ok\)$'"]
        );
    }

    #[test]
    fn cargo_groups_tests_by_target_with_their_module_paths() {
        let crate_of = |_: &str| {
            Some(Crate {
                name: "strands-harness".into(),
                dir: "harness-rs/strands-harness".into(),
            })
        };
        let ids = vec![
            "harness-rs/strands-harness/src/models/tests.rs::maps_effort".to_owned(),
            "harness-rs/strands-harness/src/lib.rs::top".to_owned(),
            "harness-rs/strands-harness/src/agent/mod.rs::tests::runs".to_owned(),
            "harness-rs/strands-harness/tests/agent.rs::uses_tools".to_owned(),
        ];
        assert_eq!(
            invocations(Framework::Cargo, &ids, "", &crate_of),
            vec![
                "-p strands-harness --lib -- --exact models::tests::maps_effort top agent::tests::runs",
                "-p strands-harness --test agent -- --exact uses_tools",
            ]
        );
    }

    #[test]
    fn quoting_survives_single_quotes() {
        assert_eq!(quote("plain/path.py"), "plain/path.py");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn ids_without_a_file_are_skipped() {
        assert_eq!(split("test_x"), None);
        assert_eq!(split("::x"), None);
        assert!(invocations(Framework::Pytest, &["x".into()], "", &no_crate).is_empty());
    }
}
