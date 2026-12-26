//! The structured output of each agent role.
//!
//! An agent writes its output as JSON to the path its job names. The executor validates it
//! against these types before completing the job; output that doesn't parse fails the job, so
//! the orchestrator never branches on free text.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A place in the code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CodeRef {
    /// Repository-relative path.
    pub path: String,
    /// 1-based line.
    pub line: u32,
    /// The quoted code or text at that place.
    pub quote: String,
}

/// How a real caller reaches a behavior through the public surface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reach {
    /// A public caller with realistic input reaches it.
    Reachable {
        /// The public entry point, such as `Agent(...)` or an exported function.
        caller: String,
        /// The input a real caller would produce.
        input: String,
    },
    /// Only an internal call, impossible input, or input the upstream API rejects reaches it.
    Unreachable {
        /// Why no user gets there.
        reason: String,
    },
    /// Not established.
    Unclear,
}

/// A command that was run, and what it did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Probe {
    /// The exact command.
    pub command: String,
    /// The commit it ran against.
    pub commit: String,
    /// What should happen.
    pub expected: String,
    /// What did happen.
    pub observed: String,
    /// The process exit code.
    pub exit_code: i32,
}

// ---------------------------------------------------------------------------------------------
// Plan

/// The planner's output: the contract every later step is held to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Plan {
    /// What the change must do.
    pub contract: Contract,
    /// The tests that prove the contract, written to fail before the change.
    pub tests: Vec<PlannedTest>,
    /// Every file the change will touch.
    pub change_map: Vec<PlannedChange>,
    /// Existing helpers and sibling APIs the change must reuse.
    pub reuse: Vec<CodeRef>,
    /// Public API the change adds, changes or removes. Breaking entries must be listed here.
    pub public_api_changes: Vec<ApiChange>,
    /// Dependencies the change adds. Any dependency not listed here fails the gates.
    pub new_dependencies: Vec<String>,
    /// Whether the change touches a pure function, parser or state machine, which requires
    /// property-based tests.
    pub needs_property_tests: bool,
    /// Rust code the plan declares critical (unsafe, or a correctness core), which requires Kani
    /// proofs. Empty when none.
    pub critical_rust: Vec<String>,
    /// Languages the feature also exists in that this change deliberately leaves untouched.
    pub parity_out_of_scope: Vec<String>,
    /// For a bug fix: the reproduction and the legitimacy judgment.
    pub bug: Option<BugAssessment>,
    /// What could go wrong.
    pub risks: Vec<String>,
    /// Questions the planner could not settle from the code, the thread or a probe.
    pub open_questions: Vec<OpenQuestion>,
}

/// What the change must do, built from verified claims.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Contract {
    /// One-paragraph statement of the change.
    pub summary: String,
    /// Each criterion the change must meet.
    pub acceptance_criteria: Vec<String>,
    /// What the change must not do.
    pub out_of_scope: Vec<String>,
    /// Claims from the issue that did not hold against the code or a probe.
    pub rejected_claims: Vec<RejectedClaim>,
}

/// An issue claim the planner checked and rejected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RejectedClaim {
    /// The claim, quoted.
    pub claim: String,
    /// Why it doesn't hold, with evidence.
    pub evidence: String,
}

/// One planned test.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlannedTest {
    /// The acceptance criterion it proves (index into `acceptance_criteria`).
    pub criterion: usize,
    /// The test's name as it will appear in the suite.
    pub name: String,
    /// The kind of case.
    pub kind: TestKind,
    /// The explicit input.
    pub input: String,
    /// The expected output or behavior.
    pub expected: String,
}

/// The kind of a planned test case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    /// Normal operation.
    Normal,
    /// A boundary or unusual-but-valid input.
    Edge,
    /// An error path.
    Error,
    /// A property-based test.
    Property,
    /// An integration test against real services.
    Integration,
}

/// One file the change will touch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlannedChange {
    /// Repository-relative path.
    pub path: String,
    /// The behavior change in this file.
    pub behavior: String,
}

/// A public API change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApiChange {
    /// The symbol, such as `strands.Agent.__init__(retry_strategy=)`.
    pub symbol: String,
    /// Added, changed or removed.
    pub change: String,
    /// Whether existing callers break.
    pub breaking: bool,
}

/// The planner's assessment of a reported bug.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BugAssessment {
    /// The reproduction on the current code. `None` when it could not be reproduced.
    pub repro: Option<Probe>,
    /// How a real caller reaches the bug.
    pub reach: Reach,
    /// Whether the bug is worth fixing: reproduced and reachable with realistic input.
    pub legitimate: bool,
    /// The reasoning behind `legitimate`.
    pub reasoning: String,
}

/// A question the planner could not settle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OpenQuestion {
    /// The question.
    pub question: String,
    /// Whether the answer changes the design. A design-changing question blocks implementation.
    pub blocks_design: bool,
    /// The planner's recommended answer.
    pub recommendation: String,
}

// ---------------------------------------------------------------------------------------------
// Plan critique

/// A plan critic's verdict.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Critique {
    /// Accept the plan, or require a revision.
    pub verdict: CritiqueVerdict,
    /// Objections. Only blocking ones with evidence force a revision.
    pub objections: Vec<Objection>,
    /// Non-blocking suggestions for the planner.
    pub suggestions: Vec<String>,
    /// For a bug the planner couldn't reproduce or judged contrived: the critic's own attempt.
    pub bug_check: Option<BugAssessment>,
}

/// A critic's verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CritiqueVerdict {
    /// The plan can be implemented as written.
    Accept,
    /// The plan must change.
    Revise,
}

/// An objection to a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Objection {
    /// Whether it blocks the plan.
    pub blocking: bool,
    /// The plan section it concerns: contract, tests, change_map, reuse, risks, bug.
    pub section: String,
    /// What is wrong.
    pub claim: String,
    /// The evidence. A blocking objection without evidence is treated as a suggestion.
    pub evidence: Option<Evidence>,
}

/// Concrete evidence for a claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Evidence {
    /// The code shows it.
    Code {
        /// Where.
        at: CodeRef,
    },
    /// A probe shows it.
    Probe {
        /// What ran.
        probe: Probe,
    },
    /// The contract or thread shows it.
    Contract {
        /// The quoted text and its source.
        quote: String,
        /// Where the quote comes from.
        source: String,
    },
}

// ---------------------------------------------------------------------------------------------
// Review lenses and verification

/// The review lenses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Lens {
    /// Correctness, scope, safety, tests, model-facing surface, docs, maintainability.
    Reviewer,
    /// Public API design.
    ApiBarRaiser,
    /// Runnable repros against the change.
    AdversarialTester,
}

/// One lens's report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LensReport {
    /// The lens.
    pub lens: Lens,
    /// The commit reviewed.
    pub head: String,
    /// The base it was compared with.
    pub base: String,
    /// Findings, most severe first.
    pub findings: Vec<Finding>,
    /// What the lens checked, so "nothing found" is auditable.
    pub checked: Vec<String>,
    /// Attacks or checks that held.
    pub held: Vec<String>,
    /// Design or intent questions with no code defect.
    pub questions: Vec<String>,
}

/// One finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Finding {
    /// Stable within the run, such as `reviewer-3`.
    pub id: String,
    /// correctness, scope, safety, test, llm-context, docs, maintainability, api, bug, coverage.
    pub category: String,
    /// One-line title naming what breaks.
    pub title: String,
    /// Where.
    pub at: CodeRef,
    /// Caller and input, expected versus observed, and the consequence.
    pub explanation: String,
    /// How a user reaches it.
    pub reach: Reach,
    /// Whether it is already true on the base commit.
    pub pre_existing: bool,
    /// A runnable reproduction, required for adversarial-tester bugs.
    pub repro: Option<FindingRepro>,
    /// A fix for the cause.
    pub suggestion: Option<String>,
}

/// A base-versus-head reproduction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FindingRepro {
    /// The probe on the base commit.
    pub base: Probe,
    /// The probe on the head commit.
    pub head: Probe,
    /// Attempts and failures, for timing-sensitive results.
    pub repeats: Option<String>,
}

/// The verifier's output: every finding kept or dropped, and tiered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Verification {
    /// One verdict per finding from every lens.
    pub verdicts: Vec<FindingVerdict>,
    /// Pre-existing bugs that pass the filing gate, as drafted issues.
    pub issue_drafts: Vec<IssueDraft>,
}

/// The verifier's verdict on one finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FindingVerdict {
    /// The finding.
    pub finding: String,
    /// Kept with a tier, merged into another finding, or dropped.
    pub disposition: Disposition,
    /// Why, after re-checking the code.
    pub reason: String,
}

/// What the verifier did with a finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Disposition {
    /// Kept, with its tier.
    Kept {
        /// Its tier.
        tier: Tier,
    },
    /// Same root cause as another finding.
    Merged {
        /// The finding it merged into.
        into: String,
    },
    /// Unreachable, pre-existing, linter-owned, a restatement, or didn't hold.
    Dropped,
}

/// A finding's tier, by reachability.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Reachable publicly, consequence worse than a clear error, failure shown.
    Red,
    /// Reachable, bounded consequence.
    Yellow,
    /// Contrived, hypothetical or style.
    White,
}

/// A drafted GitHub issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IssueDraft {
    /// The repository it belongs to.
    pub repo: String,
    /// Title.
    pub title: String,
    /// Body: location, repro, why.
    pub body: String,
}

// ---------------------------------------------------------------------------------------------
// Fixing and disputes

/// The fixer's answer to each finding it was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FixReport {
    /// One response per finding.
    pub responses: Vec<FixResponse>,
}

/// The fixer's response to one finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FixResponse {
    /// The finding, a gate failure id, or a surviving mutant id.
    pub item: String,
    /// Fixed, or disputed.
    pub action: FixAction,
}

/// How the fixer handled an item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FixAction {
    /// Fixed, with the test that would have caught it.
    Fixed {
        /// The test's name.
        test: String,
    },
    /// The item is wrong, or the mutant is equivalent.
    Disputed {
        /// Why, with evidence.
        evidence: Evidence,
        /// The argument.
        argument: String,
    },
}

/// The ruling on a dispute, by the role that raised the item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Ruling {
    /// The disputed item.
    pub item: String,
    /// Whether the dispute stands.
    pub outcome: RulingOutcome,
    /// Why.
    pub reason: String,
}

/// The outcome of a dispute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RulingOutcome {
    /// The fixer is right; the item is withdrawn.
    Withdrawn,
    /// The item stands and must be fixed.
    Upheld,
    /// The two roles can't agree; the owner decides.
    Unresolved,
}

// ---------------------------------------------------------------------------------------------
// Port and others' reviews

/// The port validator's output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PortValidation {
    /// Pass, or findings.
    pub passed: bool,
    /// Every source test and its target counterpart.
    pub matrix: Vec<TraceRow>,
    /// Anything in the target the source doesn't have: credentials, network, subprocess, deps.
    pub sensitive_surface: Vec<String>,
    /// Missing behavior, fidelity breaks.
    pub findings: Vec<Finding>,
}

/// One row of a port traceability matrix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TraceRow {
    /// The source test.
    pub source_test: String,
    /// The target test, or `None` for missing behavior.
    pub target_test: Option<String>,
    /// pass, fail or missing.
    pub status: String,
}

/// A drafted review of someone else's pull request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReviewDraft {
    /// approve, request_changes, or comment.
    pub event: String,
    /// The TL;DR body: verdict and headline visible, detail collapsed.
    pub body: String,
    /// Inline comments, only for red and the top yellow findings.
    pub comments: Vec<InlineComment>,
}

/// One inline review comment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InlineComment {
    /// Repository-relative path.
    pub path: String,
    /// The line on the head side.
    pub line: u32,
    /// The comment, at most 15 visible lines, evidence collapsed.
    pub body: String,
}
