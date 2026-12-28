//! Dependencies declared by manifests (`pyproject.toml`, `package.json`, `Cargo.toml`) and
//! resolved by lockfiles (`uv.lock`, `package-lock.json`, `Cargo.lock`), so the Dependencies gate
//! can see what a change adds.

use std::collections::BTreeSet;

/// A package ecosystem.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ecosystem {
    /// `PyPI`.
    Python,
    /// npm.
    Npm,
    /// crates.io.
    Cargo,
}

/// What a file is, by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A manifest: its direct dependencies are compared with the plan.
    Manifest(Ecosystem),
    /// A lockfile: new entries need a planned dependency in the same ecosystem.
    Lock(Ecosystem),
}

/// The kind of the file at `path`, if it declares or locks dependencies.
#[must_use]
pub fn kind_of(path: &str) -> Option<Kind> {
    let name = path.rsplit('/').next().unwrap_or(path);
    Some(match name {
        "pyproject.toml" => Kind::Manifest(Ecosystem::Python),
        "package.json" => Kind::Manifest(Ecosystem::Npm),
        "Cargo.toml" => Kind::Manifest(Ecosystem::Cargo),
        "uv.lock" => Kind::Lock(Ecosystem::Python),
        "package-lock.json" => Kind::Lock(Ecosystem::Npm),
        "Cargo.lock" => Kind::Lock(Ecosystem::Cargo),
        _ => return None,
    })
}

/// A name normalized for comparison: lowercase, `_` and `.` as `-` (PEP 503; harmless for npm
/// and crates, whose names are case-insensitive or use `-`/`_` interchangeably).
#[must_use]
pub fn normalize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_dash = false;
    for c in name.trim().chars() {
        let c = if matches!(c, '_' | '.' | '-') {
            '-'
        } else {
            c.to_ascii_lowercase()
        };
        if c == '-' && last_dash {
            continue;
        }
        last_dash = c == '-';
        out.push(c);
    }
    out
}

/// The package name in a plan entry such as `httpx>=0.27`, `@scope/pkg@^2`, `serde = "1"`, or
/// `npm:zod`.
#[must_use]
pub fn planned_name(entry: &str) -> String {
    let entry = entry.trim();
    let entry = ["npm:", "pypi:", "pip:", "cargo:", "crates:", "crate:"]
        .iter()
        .find_map(|p| entry.strip_prefix(p))
        .unwrap_or(entry);
    let (scope, rest) = match entry.strip_prefix('@') {
        Some(rest) => ("@", rest),
        None => ("", entry),
    };
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')))
        .unwrap_or(rest.len());
    normalize(&format!("{scope}{}", &rest[..end]))
}

/// The direct dependency names a manifest declares (every section: runtime, optional, dev,
/// build, groups, hatch environments, workspace and target tables).
///
/// # Errors
///
/// Returns the parse error when the file isn't valid for its kind.
pub fn declared(ecosystem: Ecosystem, text: &str) -> Result<BTreeSet<String>, String> {
    match ecosystem {
        Ecosystem::Python => {
            let doc: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
            let mut names = BTreeSet::new();
            let mut add = |value: &toml::Value| {
                for item in value.as_array().into_iter().flatten() {
                    if let Some(spec) = item.as_str() {
                        names.insert(pep508_name(spec));
                    }
                }
            };
            let project = doc.get("project");
            if let Some(deps) = project.and_then(|p| p.get("dependencies")) {
                add(deps);
            }
            if let Some(groups) = project
                .and_then(|p| p.get("optional-dependencies"))
                .and_then(toml::Value::as_table)
            {
                groups.values().for_each(&mut add);
            }
            if let Some(groups) = doc.get("dependency-groups").and_then(toml::Value::as_table) {
                groups.values().for_each(&mut add);
            }
            if let Some(requires) = doc.get("build-system").and_then(|b| b.get("requires")) {
                add(requires);
            }
            if let Some(envs) = doc
                .get("tool")
                .and_then(|t| t.get("hatch"))
                .and_then(|h| h.get("envs"))
                .and_then(toml::Value::as_table)
            {
                for env in envs.values() {
                    for key in ["dependencies", "extra-dependencies"] {
                        if let Some(list) = env.get(key) {
                            add(list);
                        }
                    }
                }
            }
            names.remove("");
            Ok(names)
        }
        Ecosystem::Npm => {
            let doc: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
            Ok([
                "dependencies",
                "devDependencies",
                "peerDependencies",
                "optionalDependencies",
            ]
            .iter()
            .filter_map(|key| doc[key].as_object())
            .flat_map(|deps| deps.keys().map(|k| normalize(k)))
            .collect())
        }
        Ecosystem::Cargo => {
            let doc: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
            let mut names = BTreeSet::new();
            let mut add = |table: Option<&toml::Value>| {
                for (key, spec) in table.and_then(toml::Value::as_table).into_iter().flatten() {
                    let name = spec
                        .get("package")
                        .and_then(toml::Value::as_str)
                        .unwrap_or(key);
                    names.insert(normalize(name));
                }
            };
            let sections = ["dependencies", "dev-dependencies", "build-dependencies"];
            for section in sections {
                add(doc.get(section));
            }
            add(doc.get("workspace").and_then(|w| w.get("dependencies")));
            for target in doc
                .get("target")
                .and_then(toml::Value::as_table)
                .into_iter()
                .flatten()
            {
                for section in sections {
                    add(target.1.get(section));
                }
            }
            Ok(names)
        }
    }
}

fn pep508_name(spec: &str) -> String {
    let end = spec
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(spec.len());
    normalize(&spec[..end])
}

/// The package names a lockfile resolves.
///
/// # Errors
///
/// Returns the parse error when the file isn't valid for its kind.
pub fn locked(ecosystem: Ecosystem, text: &str) -> Result<BTreeSet<String>, String> {
    match ecosystem {
        Ecosystem::Python | Ecosystem::Cargo => {
            let doc: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
            Ok(doc
                .get("package")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| p.get("name").and_then(toml::Value::as_str))
                .map(normalize)
                .collect())
        }
        Ecosystem::Npm => {
            let doc: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let mut names = BTreeSet::new();
            if let Some(packages) = doc["packages"].as_object() {
                for key in packages.keys() {
                    if let Some((_, name)) = key.rsplit_once("node_modules/") {
                        names.insert(normalize(name));
                    }
                }
            }
            if let Some(deps) = doc["dependencies"].as_object() {
                names.extend(deps.keys().map(|k| normalize(k)));
            }
            Ok(names)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_entries_reduce_to_normalized_names() {
        assert_eq!(planned_name("httpx>=0.27"), "httpx");
        assert_eq!(planned_name("Typing_Extensions[foo]"), "typing-extensions");
        assert_eq!(
            planned_name("@fast-check/vitest@^0.2"),
            "@fast-check/vitest"
        );
        assert_eq!(planned_name("npm:zod"), "zod");
        assert_eq!(planned_name("serde_json = \"1\""), "serde-json");
        assert_eq!(planned_name("proptest"), "proptest");
    }

    #[test]
    fn pyproject_dependencies_come_from_every_section() -> Result<(), String> {
        let text = r#"
[build-system]
requires = ["hatchling", "hatch-vcs"]
[project]
dependencies = ["boto3>=1.26,<2", "typing_extensions; python_version<'3.11'"]
[project.optional-dependencies]
otel = ["opentelemetry-api>=1"]
[dependency-groups]
dev = ["pytest", {include-group = "lint"}]
[tool.hatch.envs.hatch-test]
dependencies = ["moto>=5"]
[tool.hatch.envs.lint]
extra-dependencies = ["Mypy==2"]
"#;
        assert_eq!(
            declared(Ecosystem::Python, text)?,
            [
                "boto3",
                "hatch-vcs",
                "hatchling",
                "moto",
                "mypy",
                "opentelemetry-api",
                "pytest",
                "typing-extensions"
            ]
            .map(String::from)
            .into()
        );
        Ok(())
    }

    #[test]
    fn package_json_and_cargo_dependencies_include_dev_and_renames() -> Result<(), String> {
        let npm = r#"{"dependencies": {"zod": "^3"}, "devDependencies": {"@types/node": "*"}, "peerDependencies": {"@strands-agents/sdk": "*"}}"#;
        assert_eq!(
            declared(Ecosystem::Npm, npm)?,
            ["@strands-agents/sdk", "@types/node", "zod"]
                .map(String::from)
                .into()
        );
        let cargo = r#"
[dependencies]
serde = { version = "1" }
json = { package = "serde_json", version = "1" }
[dev-dependencies]
proptest = "1"
[workspace.dependencies]
tokio = "1"
[target.'cfg(unix)'.dependencies]
libc = "0.2"
"#;
        assert_eq!(
            declared(Ecosystem::Cargo, cargo)?,
            ["libc", "proptest", "serde", "serde-json", "tokio"]
                .map(String::from)
                .into()
        );
        Ok(())
    }

    #[test]
    fn lockfiles_list_every_resolved_package() -> Result<(), String> {
        let npm = r#"{"packages": {"": {}, "node_modules/a": {}, "node_modules/a/node_modules/@s/b": {}}}"#;
        assert_eq!(
            locked(Ecosystem::Npm, npm)?,
            ["@s/b", "a"].map(String::from).into()
        );
        let cargo = "[[package]]\nname = \"serde\"\n[[package]]\nname = \"syn\"\n";
        assert_eq!(
            locked(Ecosystem::Cargo, cargo)?,
            ["serde", "syn"].map(String::from).into()
        );
        Ok(())
    }

    #[test]
    fn files_are_recognized_by_name() {
        assert_eq!(
            kind_of("strands-py/pyproject.toml"),
            Some(Kind::Manifest(Ecosystem::Python))
        );
        assert_eq!(
            kind_of("package-lock.json"),
            Some(Kind::Lock(Ecosystem::Npm))
        );
        assert_eq!(kind_of("src/Cargo.toml.bak"), None);
    }

    #[test]
    fn invalid_manifests_are_errors() {
        assert!(declared(Ecosystem::Npm, "{").is_err());
        assert!(declared(Ecosystem::Cargo, "[x").is_err());
    }
}
