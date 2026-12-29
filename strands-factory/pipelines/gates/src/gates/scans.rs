//! Security and `TestQuality`: static scans of the diff.

use crate::config::{Toolchain, matches};
use crate::selection::quote;
use crate::syntax;
use crate::workspace::Blocked;

use super::{Context, Tally, Verdict};

/// A finding of a scanner, new in the diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// `semgrep` or `gitleaks`.
    pub tool: &'static str,
    /// The rule.
    pub rule: String,
    /// The file.
    pub path: String,
    /// The line.
    pub line: u32,
    /// What it found.
    pub message: String,
}

/// The findings in semgrep's `--json` output.
///
/// # Errors
///
/// Returns the parse error.
pub fn parse_semgrep(json: &str) -> Result<Vec<Finding>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let results = value["results"]
        .as_array()
        .ok_or("semgrep output has no results")?;
    Ok(results
        .iter()
        .map(|r| Finding {
            tool: "semgrep",
            rule: r["check_id"].as_str().unwrap_or("unknown").to_owned(),
            path: r["path"].as_str().unwrap_or_default().to_owned(),
            line: r["start"]["line"]
                .as_u64()
                .and_then(|l| u32::try_from(l).ok())
                .unwrap_or(0),
            message: r["extra"]["message"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        })
        .collect())
}

/// The leaks in gitleaks' JSON report (secrets redacted).
///
/// # Errors
///
/// Returns the parse error.
pub fn parse_gitleaks(json: &str) -> Result<Vec<Finding>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let leaks = value.as_array().ok_or("the gitleaks report isn't a list")?;
    Ok(leaks
        .iter()
        .map(|l| Finding {
            tool: "gitleaks",
            rule: l["RuleID"].as_str().unwrap_or("unknown").to_owned(),
            path: l["File"].as_str().unwrap_or_default().to_owned(),
            line: l["StartLine"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            message: format!(
                "{} in commit {}",
                l["Description"].as_str().unwrap_or("a secret"),
                l["Commit"].as_str().map_or("", |c| &c[..12.min(c.len())])
            ),
        })
        .collect())
}

/// Security: semgrep against the base (`--baseline-commit`) and gitleaks over the commits after
/// the base, so only findings the change introduces count.
pub(super) fn security(ctx: &Context<'_>) -> Verdict {
    let ws = ctx.ws;
    let mut tally = Tally::default();
    let mut job = match ws.job("repo", &ws.head, "security", &Toolchain::default(), "") {
        Ok(job) => job,
        Err(Blocked(reason)) => return Verdict::blocked(reason),
    };
    let found = scan(ctx, &mut job);
    tally.ran(&job.commands, &job.log);
    match found {
        Ok(findings) => {
            for f in &findings {
                tally.fail(
                    format!("security-{}-{}-{}:{}", f.tool, f.rule, f.path, f.line),
                    format!("{} {}: {}", f.tool, f.rule, f.message),
                    Some(&f.path),
                    Some(f.line),
                );
            }
        }
        Err(Blocked(reason)) => tally.block(reason),
    }
    tally.finish(
        "security",
        "no new semgrep findings or leaked secrets".into(),
    )
}

fn scan(ctx: &Context<'_>, job: &mut crate::workspace::Job<'_>) -> Result<Vec<Finding>, Blocked> {
    let ws = ctx.ws;
    let out = ws.scratch_dir("security")?;
    let semgrep_out = out.join("semgrep.json");
    let configs: String = ws
        .config
        .security
        .semgrep
        .iter()
        .fold(String::new(), |out, c| out + " --config " + &quote(c));
    let semgrep = format!(
        "semgrep scan --metrics=off --quiet --json --output {} --baseline-commit {}{configs} .",
        quote(&semgrep_out.display().to_string()),
        ws.base
    );
    let leaks_out = out.join("gitleaks.json");
    let gitleaks = format!(
        "gitleaks git --no-banner --redact --exit-code 0 --report-format json --report-path {} --log-opts={} .",
        quote(&leaks_out.display().to_string()),
        quote(&format!("{}..{}", ws.base, ws.head))
    );
    let mut found = Vec::new();
    for (script, output, parse) in [
        (
            semgrep,
            semgrep_out,
            parse_semgrep as fn(&str) -> Result<Vec<Finding>, String>,
        ),
        (gitleaks, leaks_out, parse_gitleaks),
    ] {
        let outcome = job.run(&script, Some(""))?;
        if !outcome.success() {
            let tool = script.split(' ').next().unwrap_or_default();
            return Err(Blocked(format!("{tool} failed ({})", outcome.describe())));
        }
        let text = job
            .sandbox()
            .read_output_text(&output)
            .map_err(|e| Blocked(format!("reading {}: {e}", output.display())))?;
        found.extend(parse(&text).map_err(Blocked)?);
    }
    Ok(found)
}

/// `TestQuality`: the test-quality rules on the changed lines of changed test files.
pub(super) fn test_quality(ctx: &Context<'_>) -> Verdict {
    let ws = ctx.ws;
    let mut tally = Tally::default();
    let mut linted = 0usize;
    for file in ws
        .diff
        .files
        .values()
        .filter(|f| !f.deleted && !f.lines.is_empty())
    {
        let Some(lang) = syntax::lang_of(&file.path) else {
            continue;
        };
        if !ws
            .config
            .packages
            .values()
            .any(|p| matches(&p.tests, &file.path))
        {
            continue;
        }
        let Some(source) = ws.repo.show(&ws.head, &file.path) else {
            tally.block(format!("reading {} at the head", file.path));
            continue;
        };
        linted += 1;
        for finding in crate::quality::lint(lang, &file.path, &source, &file.lines) {
            tally.fail(
                format!(
                    "test-quality-{}-{}:{}",
                    finding.rule.as_str(),
                    file.path,
                    finding.line
                ),
                finding.message,
                Some(&file.path),
                Some(finding.line),
            );
        }
    }
    if linted == 0 {
        return Verdict::not_applicable("no changed test files");
    }
    tally.finish(
        "test-quality",
        format!("{linted} changed test files pass the test-quality rules"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semgrep_and_gitleaks_reports_become_findings() -> Result<(), String> {
        let semgrep = r#"{"results": [{"check_id": "python.lang.security.eval", "path": "src/a.py", "start": {"line": 7}, "extra": {"message": " eval of input \n"}}], "errors": []}"#;
        assert_eq!(
            parse_semgrep(semgrep)?,
            vec![Finding {
                tool: "semgrep",
                rule: "python.lang.security.eval".into(),
                path: "src/a.py".into(),
                line: 7,
                message: "eval of input".into()
            }]
        );
        let leaks = r#"[{"RuleID": "aws-access-token", "File": "conf.env", "StartLine": 3, "Commit": "0123456789abcdef", "Description": "AWS key", "Secret": "REDACTED"}]"#;
        assert_eq!(
            parse_gitleaks(leaks)?,
            vec![Finding {
                tool: "gitleaks",
                rule: "aws-access-token".into(),
                path: "conf.env".into(),
                line: 3,
                message: "AWS key in commit 0123456789ab".into()
            }]
        );
        assert_eq!(parse_gitleaks("[]")?, vec![]);
        assert!(parse_semgrep("{}").is_err());
        Ok(())
    }
}
