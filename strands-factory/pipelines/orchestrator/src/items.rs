//! The items a fixer answers: confirmed findings, gate failures, and, for the owner's PR, review
//! threads, CI failures and the owner's notes.

use pipelines_protocol::gates::{Gate, GatesReport};
use pipelines_protocol::inputs::FixItem;
use pipelines_protocol::roles::{
    Disposition, Finding, Lens, LensReport, PortValidation, Tier, Verification,
};
use serde::{Deserialize, Serialize};

use crate::packet::{LINE, line};
use crate::progress::{fingerprint, normalize};
use pipelines_protocol::roles::{FailingCheck, ReviewThread};

/// One item open for the fixer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Item {
    /// The finding, gate failure or work item id.
    pub id: String,
    /// Who raised it.
    pub source: Source,
    /// A finding's tier.
    pub tier: Option<Tier>,
    /// One line naming what is wrong.
    pub title: String,
    /// The artifact with the full detail.
    pub detail: Option<String>,
    /// Stable across rounds: see [`fingerprint`].
    pub fingerprint: String,
}

/// Who raised an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub(crate) enum Source {
    /// A review lens.
    Lens {
        /// The lens.
        lens: Lens,
    },
    /// The port validator.
    PortValidator,
    /// The verifier, for a kept finding no lens report holds.
    Verifier,
    /// A gate.
    Gate {
        /// The gate.
        gate: Gate,
    },
    /// A human review thread on the owner's PR.
    ReviewThread {
        /// The comment a reply answers.
        comment_id: u64,
    },
    /// A failing CI check on the owner's PR.
    Ci,
    /// The owner.
    Owner,
}

/// Who rules on a disputed item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Arbiter {
    /// The agent role that raised it.
    Role(String),
    /// The owner, through the packet.
    Owner,
    /// Nobody: the next gates run decides.
    Checks,
}

impl Source {
    /// The `source` of a [`FixItem`].
    fn label(self) -> String {
        match self {
            Self::Lens { lens } => lens_role(lens),
            Self::PortValidator => "port-validator".into(),
            Self::Verifier => "verifier".into(),
            Self::Gate { .. } => "gates".into(),
            Self::ReviewThread { .. } => "review-thread".into(),
            Self::Ci => "ci".into(),
            Self::Owner => "owner".into(),
        }
    }

    /// Who rules on a dispute of an item from this source. Surviving mutants go to the
    /// adversarial-tester; other gate and CI failures are facts the next run re-measures.
    pub(crate) fn arbiter(self) -> Arbiter {
        match self {
            Self::Lens { .. } | Self::PortValidator | Self::Verifier => Arbiter::Role(self.label()),
            Self::Gate {
                gate: Gate::Mutation,
            } => Arbiter::Role(lens_role(Lens::AdversarialTester)),
            Self::Gate { .. } | Self::Ci => Arbiter::Checks,
            Self::ReviewThread { .. } | Self::Owner => Arbiter::Owner,
        }
    }

    /// Whether the fixer answers the item once, rather than the next round re-measuring it.
    pub(crate) fn one_shot(self) -> bool {
        matches!(self, Self::ReviewThread { .. } | Self::Ci | Self::Owner)
    }
}

impl Item {
    /// The item as the fixer receives it.
    pub(crate) fn fix_item(&self) -> FixItem {
        FixItem {
            id: self.id.clone(),
            source: self.source.label(),
            description: self.title.clone(),
            detail: self.detail.clone(),
        }
    }

    fn finding(source: Source, finding: &Finding, tier: Tier, detail: &str) -> Self {
        Self {
            id: finding.id.clone(),
            source,
            tier: Some(tier),
            title: line(&finding.title, LINE),
            detail: Some(detail.to_owned()),
            fingerprint: fingerprint(&[
                "finding",
                &finding.category,
                &finding.at.path,
                &normalize(&finding.title),
            ]),
        }
    }

    /// A review thread to answer.
    pub(crate) fn thread(thread: &ReviewThread) -> Self {
        let id = format!("thread-{}", thread.comment_id);
        Self {
            fingerprint: fingerprint(&["thread", &id]),
            id,
            source: Source::ReviewThread {
                comment_id: thread.comment_id,
            },
            tier: None,
            title: line(&thread.summary, LINE),
            detail: None,
        }
    }

    /// A failing CI check to fix.
    pub(crate) fn ci(check: &FailingCheck) -> Self {
        let id = format!("ci-{}", check.name);
        Self {
            fingerprint: fingerprint(&["ci", &check.name]),
            id,
            source: Source::Ci,
            tier: None,
            title: line(&format!("{}: {}", check.name, check.summary), LINE),
            detail: None,
        }
    }

    /// The owner's notes, or an owner's ruling, as a work item.
    pub(crate) fn owner(id: String, text: &str) -> Self {
        Self {
            fingerprint: fingerprint(&["owner", &id]),
            id,
            source: Source::Owner,
            tier: None,
            title: text.trim().to_owned(),
            detail: None,
        }
    }
}

/// Every failure of a failing or blocked gate. A gate that reports no individual failure counts
/// as one, named after the gate.
pub(crate) fn gate_items(report: &GatesReport, detail: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for result in report.failures() {
        let gate = kebab(&result.gate);
        let source = Source::Gate { gate: result.gate };
        if result.failures.is_empty() {
            items.push(Item {
                fingerprint: fingerprint(&["gate", &gate, &gate]),
                id: gate.clone(),
                source,
                tier: None,
                title: line(&format!("{gate}: {}", result.summary), LINE),
                detail: Some(result.log_uri.clone().unwrap_or_else(|| detail.to_owned())),
            });
        }
        for failure in &result.failures {
            items.push(Item {
                fingerprint: fingerprint(&["gate", &gate, &failure.id]),
                id: failure.id.clone(),
                source,
                tier: None,
                title: line(&format!("{gate}: {}", failure.message), LINE),
                detail: Some(detail.to_owned()),
            });
        }
    }
    items
}

/// One line per gate, for the packet.
/// A gate's notes (such as a CI job that fails on the base too) follow its line, one line each.
pub(crate) fn gate_checks(report: &GatesReport) -> Vec<String> {
    let mut checks = Vec::new();
    for result in &report.results {
        let gate = kebab(&result.gate);
        checks.push(line(
            &format!("{gate}: {} ({})", kebab(&result.status), result.summary),
            LINE,
        ));
        for note in &result.notes {
            checks.push(line(&format!("{gate}: {note}"), LINE));
        }
    }
    checks
}

/// The findings the verifier kept, split into red and yellow, which must be resolved, and white,
/// which the packet lists collapsed. `reports` pairs each lens report with its URI.
pub(crate) fn kept_findings(
    verification: &Verification,
    verification_uri: &str,
    reports: &[(LensReport, String)],
) -> (Vec<Item>, Vec<Item>) {
    let mut open = Vec::new();
    let mut white = Vec::new();
    for verdict in &verification.verdicts {
        let Disposition::Kept { tier } = verdict.disposition else {
            continue;
        };
        let found = reports.iter().find_map(|(report, uri)| {
            report
                .findings
                .iter()
                .find(|finding| finding.id == verdict.finding)
                .map(|finding| (report.lens, finding, uri))
        });
        let item = match found {
            Some((lens, finding, uri)) => Item::finding(Source::Lens { lens }, finding, tier, uri),
            None => Item {
                fingerprint: fingerprint(&["verifier", &verdict.finding]),
                id: verdict.finding.clone(),
                source: Source::Verifier,
                tier: Some(tier),
                title: line(&verdict.reason, LINE),
                detail: Some(verification_uri.to_owned()),
            },
        };
        if tier == Tier::White {
            white.push(item);
        } else {
            open.push(item);
        }
    }
    (open, white)
}

/// A failed port validation's findings, each red: a missing behavior or a fidelity break fails
/// the port's contract.
pub(crate) fn port_items(validation: &PortValidation, uri: &str) -> Vec<Item> {
    if validation.passed {
        return Vec::new();
    }
    let items: Vec<Item> = validation
        .findings
        .iter()
        .map(|finding| Item::finding(Source::PortValidator, finding, Tier::Red, uri))
        .collect();
    if items.is_empty() {
        let id = "port-validation".to_owned();
        return vec![Item {
            fingerprint: fingerprint(&["port", &id]),
            id,
            source: Source::PortValidator,
            tier: Some(Tier::Red),
            title: "the port validation failed".into(),
            detail: Some(uri.to_owned()),
        }];
    }
    items
}

/// The role that runs `lens`, such as `lens-api-bar-raiser`: its agent definition and its jobs.
pub(crate) fn lens_role(lens: Lens) -> String {
    format!("lens-{}", kebab(&lens))
}

/// The kebab-case wire name of a unit enum value, such as `api-bar-raiser` or `repo-ci`.
pub(crate) fn kebab<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use pipelines_protocol::gates::{GateResult, GateStatus};
    use pipelines_protocol::roles::{CodeRef, FindingVerdict, Reach};

    use super::*;

    fn finding(id: &str) -> Finding {
        Finding {
            id: id.into(),
            category: "correctness".into(),
            title: format!("{id} breaks"),
            at: CodeRef {
                path: "src/a.py".into(),
                line: 1,
                quote: String::new(),
            },
            explanation: String::new(),
            reach: Reach::Unclear,
            pre_existing: false,
            repro: None,
            suggestion: None,
        }
    }

    fn kept(id: &str, disposition: Disposition) -> FindingVerdict {
        FindingVerdict {
            finding: id.into(),
            disposition,
            reason: "no lens raised this".into(),
        }
    }

    #[test]
    fn kept_findings_split_by_tier_and_skip_merged_and_dropped() {
        let report = LensReport {
            lens: Lens::ApiBarRaiser,
            head: String::new(),
            base: String::new(),
            findings: ["a", "b", "c", "d"].map(finding).to_vec(),
            checked: Vec::new(),
            held: Vec::new(),
            questions: Vec::new(),
            verdict: pipelines_protocol::roles::LensVerdict::ChangesRequested,
            alternative: None,
            previous_status: Vec::new(),
        };
        let verification = Verification {
            verdicts: vec![
                kept("a", Disposition::Kept { tier: Tier::Red }),
                kept("b", Disposition::Kept { tier: Tier::White }),
                kept("c", Disposition::Merged { into: "a".into() }),
                kept("d", Disposition::Dropped),
                kept("z", Disposition::Kept { tier: Tier::Yellow }),
            ],
            issue_drafts: Vec::new(),
        };
        let (open, white) = kept_findings(&verification, "v", &[(report, "r".into())]);
        let open: Vec<(&str, Source, Option<&str>)> = open
            .iter()
            .map(|i| (i.id.as_str(), i.source, i.detail.as_deref()))
            .collect();
        assert_eq!(
            open,
            [
                (
                    "a",
                    Source::Lens {
                        lens: Lens::ApiBarRaiser
                    },
                    Some("r")
                ),
                ("z", Source::Verifier, Some("v")),
            ]
        );
        assert_eq!(white.len(), 1);
        assert_eq!(white[0].id, "b");
    }

    #[test]
    fn a_ci_job_failing_on_the_base_too_is_a_check_line_not_an_item() {
        let report = GatesReport {
            head: String::new(),
            base: String::new(),
            results: vec![GateResult {
                gate: Gate::RepoCi,
                status: GateStatus::Passed,
                summary: "4 jobs passed (strands-py)".into(),
                failures: Vec::new(),
                commands: Vec::new(),
                log_uri: None,
                notes: vec![
                    "strands-py / docs fails on the base too (not caused by this change)".into(),
                ],
            }],
        };
        assert!(gate_items(&report, "gates").is_empty());
        assert_eq!(
            gate_checks(&report),
            [
                "repo-ci: passed (4 jobs passed (strands-py))",
                "repo-ci: strands-py / docs fails on the base too (not caused by this change)"
            ]
        );
    }

    #[test]
    fn a_failing_gate_without_itemized_failures_is_one_item() {
        let report = GatesReport {
            head: String::new(),
            base: String::new(),
            results: vec![
                GateResult {
                    gate: Gate::Integration,
                    status: GateStatus::Blocked,
                    summary: "Bedrock unreachable".into(),
                    failures: Vec::new(),
                    commands: Vec::new(),
                    log_uri: Some("log".into()),
                    notes: Vec::new(),
                },
                GateResult {
                    gate: Gate::Security,
                    status: GateStatus::NotApplicable,
                    summary: String::new(),
                    failures: Vec::new(),
                    commands: Vec::new(),
                    log_uri: None,
                    notes: Vec::new(),
                },
            ],
        };
        let items = gate_items(&report, "gates");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "integration");
        assert_eq!(items[0].title, "integration: Bedrock unreachable");
        assert_eq!(items[0].detail.as_deref(), Some("log"));
        assert_eq!(
            gate_checks(&report),
            [
                "integration: blocked (Bedrock unreachable)",
                "security: not_applicable ()"
            ]
        );
    }

    #[test]
    fn disputes_go_to_the_role_that_raised_the_item() {
        let role = |source: Source| source.arbiter();
        assert_eq!(
            role(Source::Lens {
                lens: Lens::ApiBarRaiser
            }),
            Arbiter::Role("lens-api-bar-raiser".into())
        );
        assert_eq!(
            role(Source::Gate {
                gate: Gate::Mutation
            }),
            Arbiter::Role("lens-adversarial-tester".into())
        );
        assert_eq!(role(Source::Gate { gate: Gate::RepoCi }), Arbiter::Checks);
        assert_eq!(role(Source::Ci), Arbiter::Checks);
        assert_eq!(role(Source::ReviewThread { comment_id: 1 }), Arbiter::Owner);
        assert_eq!(role(Source::Owner), Arbiter::Owner);
        assert_eq!(
            role(Source::PortValidator),
            Arbiter::Role("port-validator".into())
        );
    }
}
