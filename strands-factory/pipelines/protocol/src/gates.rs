//! The deterministic checks report.
//!
//! The sandbox checks runner produces it; no agent writes it. Every hard gate appears once, so a
//! gate that could not run is visible as `blocked`, never silently absent.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Every hard gate, in the order the runner evaluates them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Gate {
    /// The repository's CI: tests, lint, format, types, security audit, build, for every package
    /// the change affects.
    RepoCi,
    /// The full supported Python and Node version matrix.
    VersionMatrix,
    /// Integration tests against real models. Runs only in a change's final round.
    Integration,
    /// The repository's own CI workflow, dispatched on the agent fork's run branch at the head:
    /// the final parity check that the checks runtime's copy of CI hasn't drifted. Runs only in a
    /// change's final round.
    UpstreamCi,
    /// Every changed executable line is executed by a test.
    ChangedLineCoverage,
    /// Mutants of changed code are killed by the tests.
    Mutation,
    /// The full suite on base and head: nothing newly failing, skipped or deleted.
    SuiteDiff,
    /// The public API diff: breaking changes only where the plan declared them.
    ApiDiff,
    /// Security and secret scan of the diff.
    Security,
    /// Test-quality lint of changed tests.
    TestQuality,
    /// The diff touches only files in the accepted change map.
    ChangeMap,
    /// No dependency the plan didn't call for.
    Dependencies,
    /// The plan's tests fail on base (test-first, before implementation).
    TestsFailFirst,
    /// The plan's tests pass on head.
    TestsPass,
    /// Property-based tests exist where the plan requires them.
    PropertyTests,
    /// Kani proofs pass for the code the plan declared critical.
    Proofs,
}

/// The result of every gate for one commit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GatesReport {
    /// The commit checked.
    pub head: String,
    /// The base it was compared with.
    pub base: String,
    /// One result per gate the job asked for.
    pub results: Vec<GateResult>,
}

impl GatesReport {
    /// Whether every gate passed or was not applicable.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.results
            .iter()
            .all(|r| matches!(r.status, GateStatus::Passed | GateStatus::NotApplicable))
    }

    /// The failing or blocked gates.
    pub fn failures(&self) -> impl Iterator<Item = &GateResult> {
        self.results
            .iter()
            .filter(|r| matches!(r.status, GateStatus::Failed | GateStatus::Blocked))
    }
}

/// One gate's result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GateResult {
    /// The gate.
    pub gate: Gate,
    /// Its status.
    pub status: GateStatus,
    /// One line for the packet, such as `412/412 passed` or `2 mutants survived`.
    pub summary: String,
    /// Individual failures, each with a stable id the fixer answers.
    pub failures: Vec<GateFailure>,
    /// Exact commands run.
    pub commands: Vec<String>,
    /// Where the full output is stored.
    pub log_uri: Option<String>,
}

/// A gate's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GateStatus {
    /// The gate ran and passed.
    Passed,
    /// The gate ran and failed.
    Failed,
    /// The gate doesn't apply to this change (for example, no Rust changed for Kani).
    NotApplicable,
    /// The gate could not run (a missing toolchain, an unreachable service). Counts as failing.
    Blocked,
}

/// One failure within a gate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GateFailure {
    /// Stable within the run, such as `mutation-3` or `coverage-src/agent.py:42`.
    pub id: String,
    /// What failed.
    pub message: String,
    /// Where, when it has a location.
    pub path: Option<String>,
    /// The line, when it has one.
    pub line: Option<u32>,
}
