//! The gates. Each turns the workspace (and the plan, when the job has one) into a [`Verdict`];
//! [`evaluate`] runs the requested gates concurrently and gives every one a result, so a gate that
//! can't run is blocked, never absent.

mod api;
mod ci;
mod mutation;
mod plan;
mod scans;
mod suites;
mod upstream;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use pipelines_protocol::gates::{Gate, GateFailure, GateStatus};
use pipelines_protocol::roles::Plan;

use crate::config::{CoverageFormat, Framework, Package, Suite};
use crate::coverage::{Coverage, parse_coverage_py, parse_lcov};
use crate::exec::Outcome;
use crate::results::{Origin, Results, parse_junit, parse_libtest};
use crate::workspace::{Blocked, Workspace};

pub use upstream::Upstream;

/// The plan the job names, if any.
#[derive(Clone, Debug)]
pub enum PlanState {
    /// The job has no plan (a review of an existing PR).
    Absent,
    /// The job names a plan that couldn't be read or parsed.
    Unreadable(String),
    /// The plan.
    Present(Box<Plan>),
}

/// What the gates share: the workspace, the plan, and suite runs more than one gate reads.
pub struct Context<'w> {
    /// The workspace.
    pub ws: &'w Workspace,
    /// The plan.
    pub plan: PlanState,
    /// The commit holding only the plan's tests, resolved. `None` when the run wrote no tests.
    pub tests_commit: Option<String>,
    /// Where `UpstreamCi` dispatches. `None` without GitHub access, which blocks that gate.
    pub upstream: Option<Upstream>,
    head_suites: BTreeMap<String, OnceLock<SuiteRun>>,
    base_suites: BTreeMap<String, OnceLock<SuiteRun>>,
    head_plan_tests: OnceLock<plan::PlanTests>,
}

/// One gate's outcome, before its logs are stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// The status.
    pub status: GateStatus,
    /// One line for the packet.
    pub summary: String,
    /// Each failure, with a stable id.
    pub failures: Vec<GateFailure>,
    /// Every command run for the gate.
    pub commands: Vec<String>,
    /// The logs of those commands.
    pub logs: Vec<PathBuf>,
}

impl Verdict {
    /// The gate doesn't apply, because `reason`.
    #[must_use]
    pub fn not_applicable(reason: impl Into<String>) -> Self {
        Self {
            status: GateStatus::NotApplicable,
            summary: reason.into(),
            failures: Vec::new(),
            commands: Vec::new(),
            logs: Vec::new(),
        }
    }

    /// The gate couldn't run, because `reason`.
    #[must_use]
    pub fn blocked(reason: impl Into<String>) -> Self {
        Self {
            status: GateStatus::Blocked,
            ..Self::not_applicable(reason)
        }
    }
}

/// Collects a gate's failures, blocked work, commands and logs.
#[derive(Default)]
pub(crate) struct Tally {
    failures: Vec<GateFailure>,
    blocked: Vec<String>,
    pub(crate) commands: Vec<String>,
    logs: Vec<PathBuf>,
}

impl Tally {
    /// Records a failure.
    pub(crate) fn fail(
        &mut self,
        id: impl Into<String>,
        message: impl Into<String>,
        path: Option<&str>,
        line: Option<u32>,
    ) {
        self.failures.push(GateFailure {
            id: id.into(),
            message: message.into(),
            path: path.map(str::to_owned),
            line,
        });
    }

    /// Records work that couldn't run.
    pub(crate) fn block(&mut self, reason: impl Into<String>) {
        self.blocked.push(reason.into());
    }

    /// Records the commands and log of a command job.
    pub(crate) fn ran(&mut self, commands: &[String], log: &Path) {
        self.commands.extend(commands.iter().cloned());
        if !self.logs.iter().any(|l| l == log) {
            self.logs.push(log.to_path_buf());
        }
    }

    /// Records a suite run.
    pub(crate) fn ran_suite(&mut self, run: &SuiteRun) {
        self.ran(&run.commands, &run.log);
        if let Err(Blocked(reason)) = &run.output {
            self.block(format!("{}: {reason}", run.label));
        }
    }

    /// Failed with every failure (blocked work listed as failures too), else blocked, else
    /// passed with `passed`.
    pub(crate) fn finish(mut self, gate: &str, passed: String) -> Verdict {
        let status = if !self.failures.is_empty() {
            for (n, reason) in self.blocked.iter().enumerate() {
                self.failures.push(GateFailure {
                    id: format!("{gate}-blocked-{n}"),
                    message: format!("could not run: {reason}"),
                    path: None,
                    line: None,
                });
            }
            GateStatus::Failed
        } else if !self.blocked.is_empty() {
            GateStatus::Blocked
        } else {
            GateStatus::Passed
        };
        let summary = match status {
            GateStatus::Failed => {
                let n = self.failures.len();
                format!("{n} failure{}", if n == 1 { "" } else { "s" })
            }
            GateStatus::Blocked => self.blocked.join("; "),
            _ => passed,
        };
        Verdict {
            status,
            summary,
            failures: self.failures,
            commands: self.commands,
            logs: self.logs,
        }
    }
}

/// A suite run on one commit.
pub struct SuiteRun {
    /// `<package> suite (<commit>)`.
    pub label: String,
    /// The commands run.
    pub commands: Vec<String>,
    /// The log.
    pub log: PathBuf,
    /// What it produced, or why it couldn't run.
    pub output: Result<SuiteOutput, Blocked>,
}

/// What a suite run produced.
pub struct SuiteOutput {
    /// The checkout it ran in.
    pub root: PathBuf,
    /// The setup or suite step that failed, if any.
    pub failed: Option<(String, Outcome)>,
    /// The test results, or why there are none.
    pub results: Result<Results, String>,
    /// The coverage, when the suite records it.
    pub coverage: Option<Result<Coverage, String>>,
}

impl<'w> Context<'w> {
    /// A context for `ws`, `plan` and the run's tests commit.
    #[must_use]
    pub fn new(ws: &'w Workspace, plan: PlanState, tests_commit: Option<String>) -> Self {
        let suites = || {
            ws.config
                .packages
                .iter()
                .filter(|(_, p)| p.suite.is_some())
                .map(|(name, _)| (name.clone(), OnceLock::new()))
                .collect()
        };
        Self {
            ws,
            tests_commit,
            upstream: None,
            plan,
            head_suites: suites(),
            base_suites: suites(),
            head_plan_tests: OnceLock::new(),
        }
    }

    /// The context, with `UpstreamCi` dispatching on `upstream`.
    #[must_use]
    pub fn with_upstream(mut self, upstream: Option<Upstream>) -> Self {
        self.upstream = upstream;
        self
    }

    /// The packages the change affects.
    pub fn affected(&self) -> impl Iterator<Item = (&'w String, &'w Package)> {
        let changed = &self.ws.changed;
        self.ws
            .config
            .packages
            .iter()
            .filter(move |(_, package)| package.affected_by(changed))
    }

    /// The package's suite on the head commit, run once however many gates read it.
    #[must_use]
    pub fn head_suite(&self, name: &str) -> Option<&SuiteRun> {
        let (package, suite) = self.suite_of(name)?;
        let cell = self.head_suites.get(name)?;
        Some(cell.get_or_init(|| run_suite(self.ws, name, package, suite, &self.ws.head, "head")))
    }

    /// The package's suite on the base commit.
    #[must_use]
    pub fn base_suite(&self, name: &str) -> Option<&SuiteRun> {
        let (package, suite) = self.suite_of(name)?;
        let cell = self.base_suites.get(name)?;
        Some(cell.get_or_init(|| run_suite(self.ws, name, package, suite, &self.ws.base, "base")))
    }

    /// The plan's tests on the head commit, run once for `TestsPass` and `TestsFailFirst`.
    pub fn head_plan_tests(&self) -> &plan::PlanTests {
        self.head_plan_tests
            .get_or_init(|| plan::run_plan_tests(self, &self.ws.head, "head"))
    }

    fn suite_of(&self, name: &str) -> Option<(&'w Package, &'w Suite)> {
        let package = self.ws.config.packages.get(name)?;
        Some((package, package.suite.as_ref()?))
    }

    /// The plan.
    ///
    /// # Errors
    ///
    /// Returns the verdict a plan-reading gate gives without one: not applicable when the run has
    /// no plan, blocked when the plan is unreadable.
    pub fn plan(&self) -> Result<&Plan, Verdict> {
        match &self.plan {
            PlanState::Present(plan) => Ok(plan),
            PlanState::Absent => Err(Verdict::not_applicable("this run has no plan")),
            PlanState::Unreadable(reason) => Err(Verdict::blocked(format!(
                "the plan is unreadable: {reason}"
            ))),
        }
    }

    /// The changed, non-deleted files that are `package`'s implementation sources.
    #[must_use]
    pub fn changed_sources(&self, package: &Package) -> Vec<&'w crate::git::ChangedFile> {
        self.ws
            .diff
            .files
            .values()
            .filter(|f| {
                !f.deleted
                    && crate::config::matches(&package.sources, &f.path)
                    && !crate::config::matches(&package.tests, &f.path)
            })
            .collect()
    }
}

/// Runs `suite` of `package` on `commit`: its setup, then the suite, then reads results and
/// coverage (also after a failure, since a failing suite still reports).
pub fn run_suite(
    ws: &Workspace,
    name: &str,
    package: &Package,
    suite: &Suite,
    commit: &str,
    side: &str,
) -> SuiteRun {
    let label = format!("{name} suite ({side})");
    let mut job = match ws.job(
        name,
        commit,
        &format!("suite-{side}"),
        &suite.toolchain,
        &package.dir,
    ) {
        Ok(job) => job,
        Err(blocked) => {
            return SuiteRun {
                label,
                commands: Vec::new(),
                log: PathBuf::new(),
                output: Err(blocked),
            };
        }
    };
    let ran = job.run_steps(&suite.setup, &[]).and_then(|failed| {
        if let Some(failed) = failed {
            Ok(Some(failed))
        } else {
            let outcome = job.run(&suite.run, None)?;
            Ok((!outcome.success()).then(|| (suite.run.clone(), outcome)))
        }
    });
    let output = ran.map(|failed| {
        let dir = job.dir();
        let root = job.root.clone();
        let exists = |p: &str| root.join(p).exists();
        let origin = Origin {
            dir: &job.dir_rel,
            exists: &exists,
        };
        let results = read_results(suite, &dir, &job.log, &origin);
        let checkout = root.display().to_string();
        let coverage = suite.coverage.as_ref().map(|data| {
            let text = std::fs::read_to_string(dir.join(&data.path))
                .map_err(|e| format!("reading {}: {e}", data.path))?;
            match data.format {
                CoverageFormat::Lcov => Ok(parse_lcov(&text, &checkout, &job.dir_rel)),
                CoverageFormat::CoveragePy => {
                    parse_coverage_py(&text, &checkout, &job.dir_rel).map_err(|e| e.to_string())
                }
            }
        });
        SuiteOutput {
            root: root.clone(),
            failed,
            results,
            coverage,
        }
    });
    SuiteRun {
        label,
        commands: job.commands.clone(),
        log: job.log.clone(),
        output,
    }
}

/// Reads the results a run of `suite` left: its `JUnit` file, or for cargo its output.
pub(crate) fn read_results(
    suite: &Suite,
    dir: &Path,
    log: &Path,
    origin: &Origin<'_>,
) -> Result<Results, String> {
    match (suite.framework, &suite.results) {
        (Framework::Cargo, _) => {
            let output = std::fs::read_to_string(log).map_err(|e| e.to_string())?;
            let results = parse_libtest(&output, origin);
            if results.tests.is_empty() {
                Err("the run reported no tests".into())
            } else {
                Ok(results)
            }
        }
        (_, Some(file)) => {
            let xml = std::fs::read_to_string(dir.join(file))
                .map_err(|e| format!("reading {file}: {e}"))?;
            parse_junit(&xml, origin).map_err(|e| e.to_string())
        }
        (_, None) => Err("the suite names no results file".into()),
    }
}

/// The stable slug of a gate, the prefix of its failure ids.
#[must_use]
pub fn slug(gate: Gate) -> &'static str {
    match gate {
        Gate::RepoCi => "repo-ci",
        Gate::VersionMatrix => "version-matrix",
        Gate::Integration => "integration",
        Gate::UpstreamCi => "upstream-ci",
        Gate::ChangedLineCoverage => "coverage",
        Gate::Mutation => "mutant",
        Gate::SuiteDiff => "suite-diff",
        Gate::ApiDiff => "api",
        Gate::Security => "security",
        Gate::TestQuality => "test-quality",
        Gate::ChangeMap => "change-map",
        Gate::Dependencies => "dependency",
        Gate::TestsFailFirst => "tests-fail-first",
        Gate::TestsPass => "tests-pass",
        Gate::PropertyTests => "property-tests",
        Gate::Proofs => "proofs",
    }
}

/// Every gate, in evaluation order.
pub const ALL: [Gate; 16] = [
    Gate::RepoCi,
    Gate::VersionMatrix,
    Gate::Integration,
    Gate::UpstreamCi,
    Gate::ChangedLineCoverage,
    Gate::Mutation,
    Gate::SuiteDiff,
    Gate::ApiDiff,
    Gate::Security,
    Gate::TestQuality,
    Gate::ChangeMap,
    Gate::Dependencies,
    Gate::TestsFailFirst,
    Gate::TestsPass,
    Gate::PropertyTests,
    Gate::Proofs,
];

/// Runs `gates` (each once, in [`ALL`] order) concurrently. A gate that panics is blocked.
#[must_use]
pub fn evaluate(ctx: &Context<'_>, gates: &[Gate]) -> Vec<(Gate, Verdict)> {
    let wanted: Vec<Gate> = ALL.into_iter().filter(|g| gates.contains(g)).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = wanted
            .iter()
            .map(|&gate| (gate, scope.spawn(move || run_gate(ctx, gate))))
            .collect();
        handles
            .into_iter()
            .map(|(gate, handle)| {
                let verdict = handle
                    .join()
                    .unwrap_or_else(|_| Verdict::blocked("the gate's runner panicked"));
                (gate, verdict)
            })
            .collect()
    })
}

fn run_gate(ctx: &Context<'_>, gate: Gate) -> Verdict {
    match gate {
        Gate::RepoCi => ci::repo_ci(ctx),
        Gate::VersionMatrix => ci::version_matrix(ctx),
        Gate::Integration => ci::integration(ctx),
        Gate::UpstreamCi => upstream::upstream_ci(ctx),
        Gate::ChangedLineCoverage => suites::coverage(ctx),
        Gate::Mutation => mutation::mutation(ctx),
        Gate::SuiteDiff => suites::suite_diff(ctx),
        Gate::ApiDiff => api::api_diff(ctx),
        Gate::Security => scans::security(ctx),
        Gate::TestQuality => scans::test_quality(ctx),
        Gate::ChangeMap => plan::change_map(ctx),
        Gate::Dependencies => plan::dependencies(ctx),
        Gate::TestsFailFirst => plan::tests_fail_first(ctx),
        Gate::TestsPass => plan::tests_pass(ctx),
        Gate::PropertyTests => plan::property_tests(ctx),
        Gate::Proofs => plan::proofs(ctx),
    }
}
