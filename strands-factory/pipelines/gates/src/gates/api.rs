//! `ApiDiff`: the public API from base to head, by griffe (Python), a declaration diff (TypeScript)
//! and `cargo semver-checks` (Rust). A breaking change fails unless the plan declares it breaking.

use pipelines_protocol::roles::ApiChange;

use crate::config::{Api, Package, Suite, Toolchain};
use crate::selection::quote;
use crate::workspace::{Blocked, Workspace, substitute};

use super::{Context, Tally, Verdict};

const GRIFFE_SCRIPT: &str = include_str!("../../assets/griffe_breakages.py");
const TS_SCRIPT: &str = include_str!("../../assets/ts_api_diff.mjs");

/// A breaking change a tool found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breakage {
    /// The symbol, as the tool names it (`strands.agent.agent.Agent.__init__`,
    /// `@strands-agents/sdk:Agent`, `strands_harness::models::Model`).
    pub symbol: String,
    /// What broke.
    pub detail: String,
    /// Where, when the tool says.
    pub file: Option<String>,
    /// The line, when the tool says.
    pub line: Option<u32>,
}

fn segments(symbol: &str) -> Vec<String> {
    let symbol = symbol.split('(').next().unwrap_or(symbol);
    symbol
        .replace("::", ".")
        .split(['.', ':', '/'])
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether the plan declares `breakage` breaking: a `breaking` entry names the same symbol,
/// spelled from its public path (`strands.Agent.__init__`) or by its tail (`Agent.__init__`).
///
/// The tool's path ends with the plan's symbol, or the two share their first segment (the
/// package) and the tool's path ends with the rest of the plan's symbol. Arguments after `(` are
/// ignored, and `::`, `:` and `/` separate segments like `.`.
#[must_use]
pub fn declared(plan: &[ApiChange], breakage: &Breakage) -> bool {
    let found = segments(&breakage.symbol);
    plan.iter().filter(|c| c.breaking).any(|change| {
        let planned = segments(&change.symbol);
        if planned.is_empty() {
            return false;
        }
        found.ends_with(&planned)
            || (planned.len() > 1
                && found.first() == planned.first()
                && found.ends_with(&planned[1..]))
    })
}

/// The breakages in griffe script output.
///
/// # Errors
///
/// Returns the parse error.
pub fn parse_griffe(json: &str) -> Result<Vec<Breakage>, String> {
    let value: serde_json::Value = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    let list = value.as_array().ok_or("griffe output isn't a list")?;
    Ok(list
        .iter()
        .map(|b| Breakage {
            symbol: b["path"].as_str().unwrap_or_default().to_owned(),
            detail: b["explanation"]
                .as_str()
                .or_else(|| b["kind"].as_str())
                .unwrap_or_default()
                .to_owned(),
            file: b["file"].as_str().map(str::to_owned),
            line: b["line"].as_u64().and_then(|n| u32::try_from(n).ok()),
        })
        .collect())
}

/// The breakages in the TypeScript declaration diff's output.
///
/// # Errors
///
/// Returns the parse error.
pub fn parse_ts(json: &str) -> Result<Vec<Breakage>, String> {
    let value: serde_json::Value = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    let list = value
        .as_array()
        .ok_or("the declaration diff isn't a list")?;
    Ok(list
        .iter()
        .map(|b| Breakage {
            symbol: b["symbol"].as_str().unwrap_or_default().to_owned(),
            detail: b["detail"].as_str().unwrap_or_default().to_owned(),
            file: None,
            line: None,
        })
        .collect())
}

/// The failures in `cargo semver-checks` output: each `--- failure <lint>: <what> ---` and the
/// items listed under its `Failed in:`.
#[must_use]
pub fn parse_semver_checks(output: &str) -> Vec<Breakage> {
    let mut out = Vec::new();
    let mut lint: Option<(String, String)> = None;
    let mut listing = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("--- failure ") {
            let rest = rest.trim_end_matches('-').trim();
            let (name, what) = rest.split_once(": ").unwrap_or((rest, ""));
            lint = Some((name.to_owned(), what.to_owned()));
            listing = false;
        } else if trimmed == "Failed in:" {
            listing = true;
        } else if listing && trimmed.is_empty() {
            listing = false;
        } else if listing && let Some((name, what)) = &lint {
            let item = trimmed
                .split_whitespace()
                .find(|w| w.contains("::"))
                .map(|w| w.trim_end_matches(','));
            let location = trimmed
                .rsplit(' ')
                .next()
                .and_then(|loc| loc.rsplit_once(':'));
            out.push(Breakage {
                symbol: item.unwrap_or(trimmed).to_owned(),
                detail: format!("{name}: {what} ({trimmed})"),
                file: location.map(|(file, _)| file.to_owned()),
                line: location.and_then(|(_, line)| line.parse().ok()),
            });
        }
    }
    out
}

/// `ApiDiff` for every affected package with an API check.
pub(super) fn api_diff(ctx: &Context<'_>) -> Verdict {
    let declared_changes: &[ApiChange] = match ctx.plan() {
        Ok(plan) => &plan.public_api_changes,
        Err(_) => &[],
    };
    let mut tally = Tally::default();
    let mut checked = Vec::new();
    for (name, package) in ctx.affected() {
        let Some(api) = &package.api else { continue };
        if ctx.changed_sources(package).is_empty() {
            continue;
        }
        checked.push(name.as_str());
        match check(ctx.ws, name, package, api, &mut tally) {
            Ok(found) => {
                for b in found.into_iter().filter(|b| !declared(declared_changes, b)) {
                    tally.fail(
                        format!("api-{name}-{}", b.symbol),
                        format!(
                            "{}: {} (not declared breaking in the plan)",
                            b.symbol, b.detail
                        ),
                        b.file.as_deref(),
                        b.line,
                    );
                }
            }
            Err(Blocked(reason)) => tally.block(format!("{name}: {reason}")),
        }
    }
    if checked.is_empty() {
        return Verdict::not_applicable("no package with a public API check changed its sources");
    }
    tally.finish(
        "api",
        format!("no undeclared breaking API change ({})", checked.join(", ")),
    )
}

fn check(
    ws: &Workspace,
    name: &str,
    package: &Package,
    api: &Api,
    tally: &mut Tally,
) -> Result<Vec<Breakage>, Blocked> {
    let suite = || {
        package
            .suite
            .as_ref()
            .ok_or_else(|| Blocked("the API check needs the suite's toolchain".into()))
    };
    match api {
        Api::Griffe {
            version,
            package: top,
            search,
        } => griffe(ws, name, package, (version, top, search), tally),
        Api::Typescript { build } => typescript(ws, name, package, suite()?, build, tally),
        Api::CargoSemverChecks {
            package: krate,
            args,
        } => semver_checks(ws, name, package, suite()?, krate, args, tally),
    }
}

fn griffe(
    ws: &Workspace,
    name: &str,
    package: &Package,
    (version, top, search): (&str, &str, &str),
    tally: &mut Tally,
) -> Result<Vec<Breakage>, Blocked> {
    let script = ws.write_scratch("griffe_breakages.py", GRIFFE_SCRIPT)?;
    let out = ws
        .scratch_dir(&format!("{name}-griffe"))?
        .join("breakages.json");
    let mut job = ws.job(name, &ws.head, "api", &Toolchain::default(), "")?;
    let command = format!(
        "uvx --from griffe=={version} python {} {} {} {} \"$PWD\" > {}",
        quote(&script.display().to_string()),
        quote(top),
        quote(&format!("{}/{search}", package.dir)),
        ws.base,
        quote(&out.display().to_string())
    );
    let outcome = job.run(&command, None);
    tally.ran(&job.commands, &job.log);
    let outcome = outcome?;
    if !outcome.success() {
        return Err(Blocked(format!("griffe failed ({})", outcome.describe())));
    }
    let text = job
        .sandbox()
        .read_output_text(&out)
        .map_err(|e| Blocked(e.to_string()))?;
    parse_griffe(&text).map_err(Blocked)
}

fn typescript(
    ws: &Workspace,
    name: &str,
    package: &Package,
    suite: &Suite,
    build: &str,
    tally: &mut Tally,
) -> Result<Vec<Breakage>, Blocked> {
    let mut build_side = |commit: &str, side: &str| -> Result<std::path::PathBuf, Blocked> {
        let mut job = ws.job(
            name,
            commit,
            &format!("api-{side}"),
            &suite.toolchain,
            &package.dir,
        )?;
        let failed = job.run_steps(&suite.setup, &[]).and_then(|failed| {
            if let Some(failed) = failed {
                Ok(Some(failed))
            } else {
                let outcome = job.run(build, None)?;
                Ok((!outcome.success()).then(|| (build.to_owned(), outcome)))
            }
        });
        tally.ran(&job.commands, &job.log);
        if let Some((script, outcome)) = failed? {
            return Err(Blocked(format!(
                "building the {side} declarations: `{script}` failed ({})",
                outcome.describe()
            )));
        }
        Ok(job.dir())
    };
    let base_dir = build_side(&ws.base, "base")?;
    let head_dir = build_side(&ws.head, "head")?;
    let script = ws.write_scratch("ts_api_diff.mjs", TS_SCRIPT)?;
    let out = ws
        .scratch_dir(&format!("{name}-ts-api"))?
        .join("breakages.json");
    let mut job = ws.job_in(head_dir.clone(), name, "api-diff", &suite.toolchain, "")?;
    let command = format!(
        "node {} {} {} > {}",
        quote(&script.display().to_string()),
        quote(&base_dir.display().to_string()),
        quote(&head_dir.display().to_string()),
        quote(&out.display().to_string())
    );
    let outcome = job.run(&command, Some(""));
    tally.ran(&job.commands, &job.log);
    let outcome = outcome?;
    if !outcome.success() {
        return Err(Blocked(format!(
            "the declaration diff failed ({})",
            outcome.describe()
        )));
    }
    let text = job
        .sandbox()
        .read_output_text(&out)
        .map_err(|e| Blocked(e.to_string()))?;
    parse_ts(&text).map_err(Blocked)
}

fn semver_checks(
    ws: &Workspace,
    name: &str,
    package: &Package,
    suite: &Suite,
    krate: &str,
    args: &str,
    tally: &mut Tally,
) -> Result<Vec<Breakage>, Blocked> {
    let mut job = ws.job(name, &ws.head, "api", &suite.toolchain, &package.dir)?;
    let command = substitute(
        "cargo semver-checks --package {crate} --baseline-rev {base} {args}",
        &[("crate", krate), ("base", &ws.base), ("args", args)],
    );
    let before = std::fs::metadata(&job.log).map_or(0, |m| m.len());
    let outcome = job.run(&command, None);
    tally.ran(&job.commands, &job.log);
    let outcome = outcome?;
    let log = std::fs::read(&job.log).unwrap_or_default();
    let start = usize::try_from(before).unwrap_or(0).min(log.len());
    let found = parse_semver_checks(&String::from_utf8_lossy(&log[start..]));
    if !outcome.success() && found.is_empty() {
        return Err(Blocked(format!(
            "cargo semver-checks failed without a report ({})",
            outcome.describe()
        )));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(symbol: &str, breaking: bool) -> ApiChange {
        ApiChange {
            symbol: symbol.into(),
            change: "changed".into(),
            breaking,
        }
    }

    fn breakage(symbol: &str) -> Breakage {
        Breakage {
            symbol: symbol.into(),
            detail: String::new(),
            file: None,
            line: None,
        }
    }

    #[test]
    fn a_breaking_plan_entry_matches_by_public_path_or_tail() {
        let plan = [
            change("strands.Agent.__init__(retry_strategy=)", true),
            change("Box", true),
            change("strands_harness::Model", false),
        ];
        assert!(declared(
            &plan,
            &breakage("strands.agent.agent.Agent.__init__")
        ));
        assert!(declared(&plan, &breakage("@x/pkg:Box")));
        assert!(!declared(&plan, &breakage("strands.agent.agent.Agent.run")));
        assert!(
            !declared(&plan, &breakage("other.Agent.__init__.x")),
            "a different package"
        );
        assert!(
            !declared(&plan, &breakage("strands_harness::models::Model")),
            "declared, but not breaking"
        );
        assert!(!declared(&plan, &breakage("@x/pkg:BoxLike")));
    }

    #[test]
    fn griffe_and_ts_output_parse() -> Result<(), String> {
        let griffe = r#"[{"path": "strands.f", "kind": "Parameter was removed", "explanation": "src/strands/__init__.py:1: f(b): Parameter was removed", "file": "strands-py/src/strands/__init__.py", "line": 1}]"#;
        assert_eq!(
            parse_griffe(griffe)?,
            vec![Breakage {
                symbol: "strands.f".into(),
                detail: "src/strands/__init__.py:1: f(b): Parameter was removed".into(),
                file: Some("strands-py/src/strands/__init__.py".into()),
                line: Some(1),
            }]
        );
        let ts = r#"[{"symbol": "@x/pkg:f", "kind": "incompatible", "detail": "f changed"}]"#;
        assert_eq!(
            parse_ts(ts)?,
            vec![Breakage {
                symbol: "@x/pkg:f".into(),
                detail: "f changed".into(),
                file: None,
                line: None
            }]
        );
        Ok(())
    }

    #[test]
    fn semver_checks_failures_list_each_item() {
        let output = "\
     Checking strands-harness v0.0.0 -> v0.0.0 (no change)
--- failure function_missing: pub fn removed or renamed ---

Description:
A publicly-visible function cannot be imported by its prior path.
        ref: https://doc.rust-lang.org/cargo/reference/semver.html

Failed in:
  function strands_harness::models::effort, previously in file /w/harness-rs/strands-harness/src/models.rs:40

--- failure enum_variant_added: enum variant added on exhaustive enum ---

Failed in:
  variant Mode:Fast in /w/src/lib.rs:12
";
        let found = parse_semver_checks(output);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].symbol, "strands_harness::models::effort");
        assert_eq!(
            found[0].file.as_deref(),
            Some("/w/harness-rs/strands-harness/src/models.rs")
        );
        assert_eq!(found[0].line, Some(40));
        assert!(
            found[0]
                .detail
                .starts_with("function_missing: pub fn removed or renamed")
        );
        assert_eq!(found[1].symbol, "variant Mode:Fast in /w/src/lib.rs:12");
    }
}
