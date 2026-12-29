//! The structured output of each agent role.
//!
//! An agent writes its output as JSON to the path its job names. The executor validates it
//! against these types before completing the job; output that doesn't parse fails the job, so
//! the orchestrator never branches on free text.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::face::Face;

use crate::inputs::{PortInput, Workspace};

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
// Intake

/// What intake measured about the subject before any agent runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Intake {
    /// The code every later job works on. Its branch is this run's branch on the fork, and its
    /// head is where the first job starts: the base for an issue, the PR head for a PR.
    pub workspace: Workspace,
    /// The subject's title.
    pub title: String,
    /// The subject's URL.
    pub url: String,
    /// Where Approve pushes the finished work: the owner's fork for a new PR, the PR's head
    /// branch for the owner's PR.
    pub push: PushTarget,
    /// The upstream branch a new PR targets.
    pub base_branch: String,
    /// For the owner's PR: the unresolved human review threads.
    #[serde(default)]
    pub threads: Vec<ReviewThread>,
    /// For the owner's PR: the failing CI checks on its head.
    #[serde(default)]
    pub failing_checks: Vec<FailingCheck>,
    /// For a port: the source of the feature, resolved from the merged PR.
    #[serde(default)]
    pub port: Option<PortInput>,
}

/// A branch Approve pushes to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PushTarget {
    /// `owner/repo`.
    pub repo: String,
    /// The branch.
    pub branch: String,
}

/// An unresolved review thread on the owner's PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReviewThread {
    /// The thread's first review comment, which a reply answers.
    pub comment_id: u64,
    /// The comment, as one line.
    pub summary: String,
}

/// A failing CI check on the owner's PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FailingCheck {
    /// The check's name.
    pub name: String,
    /// What failed, as one line.
    pub summary: String,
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
    /// Dependencies the change adds, one package each, as its manifest names it: `httpx`,
    /// `@scope/name`, `serde`. A version or extras after the name (`httpx>=0.27`) and an
    /// ecosystem prefix (`pypi:`, `npm:`, `cargo:`) are allowed and ignored. Any dependency not
    /// listed here fails the gates.
    pub new_dependencies: Vec<String>,
    /// Whether the change touches a pure function, parser or state machine, which requires
    /// property-based tests.
    pub needs_property_tests: bool,
    /// Rust code the plan declares critical (unsafe, or a correctness core), which requires Kani
    /// proofs: a repository-relative file (`crates/x/src/parse.rs`), for which every harness in
    /// it counts, or a file and an item (`crates/x/src/parse.rs::Parser::next`), for which a
    /// harness that names the item counts. Empty when none.
    pub critical_rust: Vec<String>,
    /// Languages the feature also exists in that this change deliberately leaves untouched.
    pub parity_out_of_scope: Vec<String>,
    /// For a port: where each source file lands in the target. Empty for other changes.
    #[serde(default)]
    pub port_map: Vec<PortMapping>,
    /// For a bug fix: the reproduction and the legitimacy judgment.
    pub bug: Option<BugAssessment>,
    /// What could go wrong.
    pub risks: Vec<String>,
    /// Questions the planner could not settle from the code, the thread or a probe.
    pub open_questions: Vec<OpenQuestion>,
}

/// The planner's output: the issue broken into work units, each a full [`Plan`] that becomes its
/// own change and pull request.
///
/// A change that is one reviewable PR is one unit. The executor checks the structure with
/// [`PlanSet::check`] before the plan is accepted, and stores each unit's plan on its own as
/// `plan-<unit>.json`, which every later step of that unit reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlanSet {
    /// How the issue maps onto the units.
    pub breakdown: Breakdown,
    /// The units, each one reviewable pull request.
    pub units: Vec<WorkUnit>,
}

/// How the issue's requirements map onto the work units.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Breakdown {
    /// One paragraph: why the work is split this way, or why it is one unit.
    pub summary: String,
    /// Every requirement, checkbox or ask of the issue, the thread and the owner's notes, each
    /// either covered by a unit or explicitly out of scope.
    pub requirements: Vec<Requirement>,
}

/// One requirement of the issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Requirement {
    /// Stable within the plan, such as `r-3`.
    pub id: String,
    /// The requirement, quoted or closely paraphrased from its source.
    pub text: String,
    /// Where it comes from: `issue`, `comment:<author>` or `owner`.
    pub source: String,
    /// Which unit covers it, or why it is out of scope.
    pub coverage: Coverage,
}

/// What happens to a requirement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Coverage {
    /// The unit with this id delivers it.
    Unit {
        /// The unit.
        unit: String,
    },
    /// No unit delivers it.
    OutOfScope {
        /// Why, with evidence: already done, not reproducible, a decision for the owner, or
        /// belongs to another repository.
        reason: String,
    },
}

/// One unit of work: one change, one pull request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkUnit {
    /// Lowercase letters, digits and hyphens, at most 40 characters, unique in the plan, such as
    /// `tmux-flicker`. It names the unit's plan file and child run.
    pub id: String,
    /// The unit's pull-request title.
    pub title: String,
    /// Units that must be published before this one starts. This unit starts from their
    /// published branches.
    pub depends_on: Vec<String>,
    /// The unit's plan.
    pub plan: Plan,
}

/// A structural defect in a [`PlanSet`].
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlanSetError {
    /// There are no units.
    #[error("the plan has no units")]
    Empty,
    /// A unit id isn't lowercase letters, digits and hyphens, or is longer than 40 characters.
    #[error("unit id {0:?} must be 1-40 lowercase letters, digits or hyphens")]
    BadId(String),
    /// Two units share an id.
    #[error("unit id {0:?} is used twice")]
    DuplicateUnit(String),
    /// A unit depends on, or a requirement names, a unit that doesn't exist.
    #[error("{0} names unknown unit {1:?}")]
    UnknownUnit(String, String),
    /// The dependencies form a cycle through this unit.
    #[error("unit {0:?} depends on itself through its dependencies")]
    Cycle(String),
    /// Two independent units plan to change the same file.
    #[error("units {0:?} and {1:?} both change {2}, but neither depends on the other")]
    Overlap(String, String, String),
    /// A unit covers no requirement.
    #[error("unit {0:?} covers no requirement")]
    Uncovering(String),
}

fn valid_unit_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl PlanSet {
    /// The unit with id `id`.
    #[must_use]
    pub fn unit(&self, id: &str) -> Option<&WorkUnit> {
        self.units.iter().find(|unit| unit.id == id)
    }

    /// The file name a unit's plan is stored under.
    #[must_use]
    pub fn unit_file(id: &str) -> String {
        format!("plan-{id}.json")
    }

    /// Checks what code can check about the breakdown: ids, dependencies, coverage references,
    /// and that independent units don't change the same file. Whether the split is sensible is
    /// for the critics.
    ///
    /// # Errors
    ///
    /// Returns the first defect found.
    pub fn check(&self) -> Result<(), PlanSetError> {
        use std::collections::{BTreeMap, BTreeSet};
        if self.units.is_empty() {
            return Err(PlanSetError::Empty);
        }
        let mut ids = BTreeSet::new();
        for unit in &self.units {
            if !valid_unit_id(&unit.id) {
                return Err(PlanSetError::BadId(unit.id.clone()));
            }
            if !ids.insert(unit.id.as_str()) {
                return Err(PlanSetError::DuplicateUnit(unit.id.clone()));
            }
        }
        for unit in &self.units {
            for dep in &unit.depends_on {
                if !ids.contains(dep.as_str()) {
                    return Err(PlanSetError::UnknownUnit(
                        format!("unit {}", unit.id),
                        dep.clone(),
                    ));
                }
            }
        }
        let mut covered = BTreeSet::new();
        for requirement in &self.breakdown.requirements {
            if let Coverage::Unit { unit } = &requirement.coverage {
                if !ids.contains(unit.as_str()) {
                    return Err(PlanSetError::UnknownUnit(
                        format!("requirement {}", requirement.id),
                        unit.clone(),
                    ));
                }
                covered.insert(unit.as_str());
            }
        }
        if let Some(unit) = self.units.iter().find(|u| !covered.contains(u.id.as_str())) {
            return Err(PlanSetError::Uncovering(unit.id.clone()));
        }
        // Every unit's transitive dependencies; a unit among its own is a cycle.
        let deps: BTreeMap<&str, Vec<&str>> = self
            .units
            .iter()
            .map(|u| {
                (
                    u.id.as_str(),
                    u.depends_on.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        let mut reach: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for unit in &self.units {
            let mut seen = BTreeSet::new();
            let mut stack: Vec<&str> = deps[unit.id.as_str()].clone();
            while let Some(next) = stack.pop() {
                if next == unit.id {
                    return Err(PlanSetError::Cycle(unit.id.clone()));
                }
                if seen.insert(next) {
                    stack.extend(deps[next].iter().copied());
                }
            }
            reach.insert(unit.id.as_str(), seen);
        }
        for (i, a) in self.units.iter().enumerate() {
            for b in &self.units[i + 1..] {
                let ordered = reach[a.id.as_str()].contains(b.id.as_str())
                    || reach[b.id.as_str()].contains(a.id.as_str());
                if ordered {
                    continue;
                }
                let paths: BTreeSet<&str> =
                    a.plan.change_map.iter().map(|c| c.path.as_str()).collect();
                if let Some(shared) = b
                    .plan
                    .change_map
                    .iter()
                    .find(|c| paths.contains(c.path.as_str()))
                {
                    return Err(PlanSetError::Overlap(
                        a.id.clone(),
                        b.id.clone(),
                        shared.path.clone(),
                    ));
                }
            }
        }
        Ok(())
    }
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
    /// The test's canonical id, `<repository-relative file>::<name within the file>`, which the
    /// gates select and match results by. pytest: `pkg/tests/test_a.py::TestA::test_b[p]`.
    /// Vitest: `pkg/src/__tests__/a.test.ts::Agent > streams`. Rust:
    /// `crates/x/src/models/tests.rs::maps`.
    pub name: String,
    /// The kind of case.
    pub kind: TestKind,
    /// The explicit input.
    pub input: String,
    /// The expected output or behavior.
    pub expected: String,
    /// For a port: the source test this test reproduces.
    #[serde(default)]
    pub source_test: Option<String>,
}

/// Where one source file of a port lands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PortMapping {
    /// The source path.
    pub source: String,
    /// The target path.
    pub target: String,
    /// The construct mappings and language gaps that apply to it.
    pub notes: String,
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
    /// When the bug isn't legitimate: the comment to post on the issue, explaining what was
    /// tried and why it doesn't hold.
    #[serde(default)]
    pub issue_comment: Option<String>,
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
    /// For a design-changing question: the question as the owner answers it, on one screen,
    /// within the [`face`](crate::face) limits. The full question and recommendation above stay
    /// the detail behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<Face>,
}

/// Faces shortened by the agent that wrote them, after they broke the [`face`](crate::face)
/// limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShortFaces {
    /// One per face the input asked to shorten, by its id.
    pub faces: Vec<ShortFace>,
}

/// One shortened face.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShortFace {
    /// The id the input gave it.
    pub id: String,
    /// The face, within every limit.
    pub face: Face,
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
    /// The unit this critique judges, as its input named it; `None` for a critique of the
    /// breakdown as a whole.
    #[serde(default)]
    pub unit: Option<String>,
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
    /// The plan section it concerns: `contract`, `tests`, `change_map`, `reuse`, `risks`, `bug`,
    /// or `breakdown` for the split itself (coverage, overlap, dependencies, grouping).
    pub section: String,
    /// The units it concerns, when it is about specific units of a breakdown.
    #[serde(default)]
    pub units: Vec<String>,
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
    /// The lens's verdict on the change.
    pub verdict: LensVerdict,
    /// For the api-bar-raiser: the alternative API it proposes (3–6 lines of code) and why it is
    /// or isn't better. `None` for the other lenses.
    #[serde(default)]
    pub alternative: Option<String>,
    /// The status of every finding from earlier rounds, re-checked at this `head`.
    #[serde(default)]
    pub previous_status: Vec<PreviousStatus>,
}

/// A lens's verdict. The reviewer and adversarial-tester give `approve` or
/// `changes_requested`; the api-bar-raiser gives one of the other four.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LensVerdict {
    /// No open finding the change must address.
    Approve,
    /// At least one open finding the change must address.
    ChangesRequested,
    /// The public surface is right as it is.
    Accept,
    /// The public surface is right once the findings are addressed.
    AcceptWithConditions,
    /// The public surface needs a different design.
    Redesign,
    /// A new primitive or abstraction that needs the API meeting, not a solo approval.
    NeedsApiMeeting,
}

/// An earlier round's finding, re-checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PreviousStatus {
    /// The finding.
    pub finding: String,
    /// Its status now.
    pub status: PreviousState,
    /// How the lens established it: the probe or the code it checked, and what the fix
    /// introduced, if anything.
    pub note: String,
}

/// The status of an earlier round's finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PreviousState {
    /// Fixed, and the fix holds.
    Fixed,
    /// Fixed, but the fix introduced a new problem, reported as its own finding.
    FixedButIntroduced,
    /// Still open.
    StillOpen,
    /// The lens no longer stands by it.
    Withdrawn,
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

/// The reproduction behind a finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindingRepro {
    /// The same probe on the base and the head commit.
    BaseHead {
        /// The probe on the base commit.
        base: Probe,
        /// The probe on the head commit.
        head: Probe,
        /// Attempts and failures, for timing-sensitive results.
        repeats: Option<String>,
    },
    /// A coverage gap: a deliberate mutation that a probe catches and the existing tests miss.
    Mutation {
        /// The mutation, as a diff or a one-line description of the changed code.
        mutation: String,
        /// The probe that fails on the mutant.
        caught_by: Probe,
        /// The existing tests, passing on the same mutant.
        missed_by: Probe,
    },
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
// Implementation

/// What the test-writer and implementer report beside their commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ImplementationReport {
    /// Where the work deviates from the plan or a literal port, and why.
    pub decisions: Vec<Deviation>,
    /// For a port: constructs with no equivalent in the target, and how each was resolved.
    #[serde(default)]
    pub language_gaps: Vec<LanguageGap>,
    /// For the test-writer: why each planned test fails on the base implementation.
    #[serde(default)]
    pub tests_fail_first: Vec<FailsFirst>,
}

/// A deviation from the plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Deviation {
    /// What was done differently.
    pub what: String,
    /// Why.
    pub why: String,
    /// The alternative considered.
    pub alternative: String,
}

/// A port construct with no target equivalent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LanguageGap {
    /// The source construct.
    pub construct: String,
    /// How the target resolves it.
    pub resolution: String,
}

/// Why a planned test fails before the change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FailsFirst {
    /// The test's name.
    pub test: String,
    /// The failure it gives on the base implementation, and which wrong fix it would catch.
    pub why: String,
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
    /// Fixed, disputed, or deferred to the owner.
    pub action: FixAction,
    /// For a review thread: the reply to post on it when the owner approves.
    #[serde(default)]
    pub reply: Option<String>,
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
    /// Only the owner can settle it: a review thread asking for a decision the contract
    /// doesn't make.
    Deferred {
        /// What the owner must decide, and the fixer's recommendation.
        question: String,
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
    /// Every runner, lint and type-check command, verbatim.
    #[serde(default)]
    pub runs: Vec<Probe>,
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
    /// `approve`, `request_changes` or `comment`.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit changing `paths`, depending on `deps`.
    fn unit(id: &str, deps: &[&str], paths: &[&str]) -> WorkUnit {
        WorkUnit {
            id: id.into(),
            title: format!("Unit {id}"),
            depends_on: deps.iter().map(|d| (*d).into()).collect(),
            plan: Plan {
                contract: Contract {
                    summary: "s".into(),
                    acceptance_criteria: vec!["c".into()],
                    out_of_scope: Vec::new(),
                    rejected_claims: Vec::new(),
                },
                tests: Vec::new(),
                change_map: paths
                    .iter()
                    .map(|p| PlannedChange {
                        path: (*p).into(),
                        behavior: "b".into(),
                    })
                    .collect(),
                reuse: Vec::new(),
                public_api_changes: Vec::new(),
                new_dependencies: Vec::new(),
                needs_property_tests: false,
                critical_rust: Vec::new(),
                parity_out_of_scope: Vec::new(),
                port_map: Vec::new(),
                bug: None,
                risks: Vec::new(),
                open_questions: Vec::new(),
            },
        }
    }

    fn set(units: Vec<WorkUnit>) -> PlanSet {
        let requirements = units
            .iter()
            .map(|u| Requirement {
                id: format!("r-{}", u.id),
                text: "t".into(),
                source: "issue".into(),
                coverage: Coverage::Unit { unit: u.id.clone() },
            })
            .collect();
        PlanSet {
            breakdown: Breakdown {
                summary: "s".into(),
                requirements,
            },
            units,
        }
    }

    #[test]
    fn a_sound_breakdown_passes() {
        let ok = set(vec![
            unit("a", &[], &["x.py"]),
            unit("b", &["a"], &["x.py", "y.py"]),
            unit("c", &[], &["z.py"]),
        ]);
        assert_eq!(ok.check(), Ok(()));
        assert_eq!(PlanSet::unit_file("a"), "plan-a.json");
    }

    #[test]
    fn structural_defects_are_named() {
        assert_eq!(set(Vec::new()).check(), Err(PlanSetError::Empty));
        assert_eq!(
            set(vec![unit("Bad_Id", &[], &[])]).check(),
            Err(PlanSetError::BadId("Bad_Id".into()))
        );
        assert_eq!(
            set(vec![unit("a", &[], &[]), unit("a", &[], &[])]).check(),
            Err(PlanSetError::DuplicateUnit("a".into()))
        );
        assert_eq!(
            set(vec![unit("a", &["ghost"], &[])]).check(),
            Err(PlanSetError::UnknownUnit("unit a".into(), "ghost".into()))
        );
        assert_eq!(
            set(vec![unit("a", &["b"], &[]), unit("b", &["a"], &[])]).check(),
            Err(PlanSetError::Cycle("a".into()))
        );
        assert_eq!(
            set(vec![unit("a", &[], &["x.py"]), unit("b", &[], &["x.py"])]).check(),
            Err(PlanSetError::Overlap("a".into(), "b".into(), "x.py".into()))
        );
        // Transitively ordered units may share files.
        let chain = set(vec![
            unit("a", &[], &["x.py"]),
            unit("b", &["a"], &[]),
            unit("c", &["b"], &["x.py"]),
        ]);
        assert_eq!(chain.check(), Ok(()));
        let mut uncovered = set(vec![unit("a", &[], &[]), unit("b", &[], &[])]);
        uncovered.breakdown.requirements.pop();
        assert_eq!(uncovered.check(), Err(PlanSetError::Uncovering("b".into())));
        let mut dangling = set(vec![unit("a", &[], &[])]);
        dangling.breakdown.requirements.push(Requirement {
            id: "r-x".into(),
            text: "t".into(),
            source: "issue".into(),
            coverage: Coverage::Unit { unit: "zz".into() },
        });
        assert_eq!(
            dangling.check(),
            Err(PlanSetError::UnknownUnit(
                "requirement r-x".into(),
                "zz".into()
            ))
        );
    }
}
