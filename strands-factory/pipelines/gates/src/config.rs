//! The per-repository gates configuration: which packages exist, which paths affect them, and the
//! exact commands each gate runs for them.
//!
//! The runner knows nothing about any repository; everything repository-specific lives in this
//! file, usually `gates/<owner>__<repo>.yaml` next to the image.

use std::collections::BTreeMap;
use std::path::Path;

use globset::{GlobSet, GlobSetBuilder};
use serde::Deserialize;

/// The configuration of one repository.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The repository this file describes, `owner/repo`. A job for another repository is refused.
    pub repo: String,
    /// Environment set for every command, before job and step environment.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// How many command jobs run at once. Defaults to a quarter of the CPUs, at least one.
    #[serde(default)]
    pub max_parallel: Option<usize>,
    /// The default limit for one command job, in seconds.
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// The security scanners.
    pub security: Security,
    /// The packages, by name.
    pub packages: BTreeMap<String, Package>,
    /// The repository's own CI workflow, which [`UpstreamCi`](pipelines_protocol::gates::Gate::UpstreamCi)
    /// dispatches on the agent fork. Without it, that gate doesn't apply.
    #[serde(default)]
    pub upstream_ci: Option<UpstreamCi>,
}

fn default_timeout() -> u64 {
    3600
}

/// The repository's CI workflow, run for real on the agent fork.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamCi {
    /// The workflow file, such as `ci.yml`. It must have a `workflow_dispatch` trigger.
    pub workflow: String,
    /// `workflow_dispatch` inputs.
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// Jobs that must run and succeed, by name: typically the workflow's aggregate gate job.
    pub required_jobs: Vec<String>,
    /// Jobs allowed to be skipped, by the name of their top-level job (the part before ` / `):
    /// the workflow's own allowed skips, such as path-filtered jobs. Any other skipped job fails.
    #[serde(default)]
    pub allowed_skips: Vec<String>,
    /// The longest wait for the run to finish, in seconds.
    #[serde(default = "default_upstream_timeout")]
    pub timeout_secs: u64,
    /// How long a job may stay queued before the gate decides no runner will take it.
    #[serde(default = "default_queue_timeout")]
    pub queue_timeout_secs: u64,
    /// How often the run is polled, in milliseconds.
    #[serde(default = "default_poll_ms")]
    pub poll_ms: u64,
}

fn default_upstream_timeout() -> u64 {
    7200
}

fn default_queue_timeout() -> u64 {
    900
}

fn default_poll_ms() -> u64 {
    15_000
}

/// The security scanners run on the diff.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Security {
    /// Semgrep rule configs (`p/python`, a path, …), passed as `--config` each.
    pub semgrep: Vec<String>,
}

/// One package: a unit the repository's CI builds and tests on its own.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    /// The package directory, repository-relative. Commands run here unless a job says otherwise.
    pub dir: String,
    /// The language whose tools the static gates use.
    pub language: Language,
    /// A changed path matching one of these (and none of `exclude`) affects the package.
    pub paths: Vec<String>,
    /// Paths that never affect the package, such as docs.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Test files: what `TestQuality` lints and what a tests-only commit may touch.
    #[serde(default)]
    pub tests: Vec<String>,
    /// Implementation sources: what coverage, mutation and property tests are measured on.
    #[serde(default)]
    pub sources: Vec<String>,
    /// The CI jobs, each in a fresh checkout of the head commit (`RepoCi`).
    #[serde(default)]
    pub ci: Vec<Job>,
    /// The unit suite: `RepoCi`'s test job, and the run `SuiteDiff`, coverage and the plan's tests use.
    #[serde(default)]
    pub suite: Option<Suite>,
    /// The version matrix (`VersionMatrix`).
    #[serde(default)]
    pub matrix: Option<Matrix>,
    /// The live-model integration suite (Integration).
    #[serde(default)]
    pub integration: Option<Integration>,
    /// Mutation testing of the diff (Mutation).
    #[serde(default)]
    pub mutation: Option<Mutation>,
    /// Public API checking (`ApiDiff`).
    #[serde(default)]
    pub api: Option<Api>,
    /// Kani proofs (Proofs).
    #[serde(default)]
    pub proofs: Option<Proofs>,
}

/// A package's language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// Python.
    Python,
    /// TypeScript.
    Typescript,
    /// Rust.
    Rust,
    /// Anything else (docs, markdown, scripts): CI jobs only.
    Other,
}

/// The toolchain and place a job's commands run with, like a CI job's setup actions.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Toolchain {
    /// A Python version: the job runs in a fresh virtual environment of it, as after
    /// `actions/setup-python`.
    #[serde(default)]
    pub python: Option<String>,
    /// A Node.js major version, as after `actions/setup-node`.
    #[serde(default)]
    pub node: Option<String>,
    /// Where the commands run, repository-relative. Defaults to the package directory.
    #[serde(default)]
    pub dir: Option<String>,
    /// Environment for every step.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// A limit for the whole job, in seconds, below the config's default.
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

/// One command, run with `bash -eo pipefail`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// The script.
    pub run: String,
    /// Run only when a changed path matches one of these.
    #[serde(default)]
    pub if_changed: Vec<String>,
    /// Run only when no changed path matches any of these.
    #[serde(default)]
    pub unless_changed: Vec<String>,
    /// Where the step runs, repository-relative, instead of the job's directory.
    #[serde(default)]
    pub dir: Option<String>,
}

/// A CI job.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    /// The job's name, as CI shows it.
    pub name: String,
    /// Toolchain and place.
    #[serde(flatten)]
    pub toolchain: Toolchain,
    /// Run the job only when a changed path matches one of these.
    #[serde(default)]
    pub if_changed: Vec<String>,
    /// The steps.
    pub steps: Vec<Step>,
}

/// The test frameworks whose results the runner reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Framework {
    /// pytest, read from `JUnit` XML.
    Pytest,
    /// Vitest, read from `JUnit` XML.
    Vitest,
    /// `cargo test` (libtest), read from the command's output.
    Cargo,
}

/// A unit or integration suite.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    /// The framework.
    pub framework: Framework,
    /// Toolchain and place.
    #[serde(flatten)]
    pub toolchain: Toolchain,
    /// Install steps, run before the suite and before a selection of tests.
    #[serde(default)]
    pub setup: Vec<Step>,
    /// The full suite.
    pub run: String,
    /// The `JUnit` XML file the run writes, relative to the job directory. Ignored for `cargo`,
    /// whose results are read from the output.
    #[serde(default)]
    pub results: Option<String>,
    /// The coverage data the run writes.
    #[serde(default)]
    pub coverage: Option<CoverageData>,
    /// Runs chosen tests: `{args}` is replaced with the framework's selection arguments.
    pub select: String,
}

/// Where a suite writes coverage.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageData {
    /// The format.
    pub format: CoverageFormat,
    /// The file, relative to the job directory.
    pub path: String,
}

/// Coverage formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoverageFormat {
    /// `coverage json --show-contexts` output: lines and the tests that ran them.
    CoveragePy,
    /// LCOV tracefile (c8/istanbul `lcov`, `cargo llvm-cov --lcov`).
    Lcov,
}

/// A version matrix.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Matrix {
    /// Python versions; `{python}` in the steps is the entry's version.
    #[serde(default)]
    pub python: Vec<String>,
    /// Node.js versions; `{node}` in the steps is the entry's version.
    #[serde(default)]
    pub node: Vec<String>,
    /// Toolchain and place (its `python`/`node` is replaced by the entry's).
    #[serde(flatten)]
    pub toolchain: Toolchain,
    /// The steps of each entry.
    pub steps: Vec<Step>,
}

/// An integration suite against live models.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    /// The suite.
    pub suite: Suite,
    /// Integration test files; plan tests in them are selected with this suite's `select`.
    pub tests: Vec<String>,
}

/// Mutation testing of the diff.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "tool", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Mutation {
    /// cosmic-ray, one mutant at a time per worker checkout, each against the tests that cover
    /// its line (from the suite's coverage contexts).
    CosmicRay {
        /// The test command: `{tests}` is replaced with the covering pytest node ids.
        test: String,
        /// Worker checkouts.
        workers: usize,
        /// The limit for one mutant's test run, in seconds.
        timeout_secs: u64,
    },
    /// Stryker, with `--mutate` ranges of the changed lines.
    Stryker {
        /// Stryker arguments: test runner, its options, concurrency.
        args: String,
    },
    /// `cargo mutants --in-diff`.
    CargoMutants {
        /// cargo-mutants arguments: package and test options.
        args: String,
    },
}

/// Public API checking.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "tool", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Api {
    /// griffe's breaking-change detection.
    Griffe {
        /// The griffe version.
        version: String,
        /// The top-level package.
        package: String,
        /// The search path, relative to the package directory.
        search: String,
    },
    /// The TypeScript declaration diff: every export of each `exports` entry of `package.json`.
    Typescript {
        /// Builds the declarations (after the suite's setup).
        build: String,
    },
    /// `cargo semver-checks`.
    CargoSemverChecks {
        /// The crate.
        package: String,
        /// More arguments, such as `--all-features`.
        #[serde(default)]
        args: String,
    },
}

/// Kani proofs.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proofs {
    /// Runs one harness: `{crate}` and `{harness}` are replaced.
    pub run: String,
}

/// A config that can't be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file couldn't be read.
    #[error("reading {path}: {source}")]
    Read {
        /// The file.
        path: String,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// The YAML didn't parse into a config.
    #[error("parsing the gates config: {0}")]
    Parse(String),
    /// A value is invalid.
    #[error("invalid gates config: {0}")]
    Invalid(String),
}

impl Config {
    /// Reads and validates the config at `path`.
    ///
    /// # Errors
    ///
    /// Returns a [`ConfigError`] when the file can't be read, doesn't parse, or is invalid.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(&text)
    }

    /// Parses and validates a config.
    ///
    /// # Errors
    ///
    /// Returns a [`ConfigError`] when the text doesn't parse or is invalid.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let config: Self =
            serde_saphyr::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |m: String| Err(ConfigError::Invalid(m));
        if self.packages.is_empty() {
            return invalid("no packages".into());
        }
        for (name, package) in &self.packages {
            if package.paths.is_empty() {
                return invalid(format!("{name}: no paths"));
            }
            for globs in [
                &package.paths,
                &package.exclude,
                &package.tests,
                &package.sources,
            ] {
                globs_of(globs).map_err(|e| ConfigError::Invalid(format!("{name}: {e}")))?;
            }
            if let Some(matrix) = &package.matrix
                && matrix.python.is_empty() == matrix.node.is_empty()
            {
                return invalid(format!(
                    "{name}: a matrix lists either python or node versions"
                ));
            }
            if let Some(suite) = &package.suite {
                if suite.framework != Framework::Cargo && suite.results.is_none() {
                    return invalid(format!("{name}: the suite needs a results file"));
                }
                if !suite.select.contains("{args}") {
                    return invalid(format!("{name}: the suite's select needs {{args}}"));
                }
            }
            if let Some(Mutation::CosmicRay { workers: 0, .. }) = package.mutation {
                return invalid(format!("{name}: cosmic-ray needs at least one worker"));
            }
        }
        if let Some(upstream) = &self.upstream_ci {
            if upstream.workflow.trim().is_empty() {
                return invalid("upstream_ci: no workflow".into());
            }
            if upstream.required_jobs.is_empty() {
                return invalid("upstream_ci: no required jobs".into());
            }
        }
        Ok(())
    }
}

/// Compiles `patterns` into one matcher. `**` crosses directories; `*` doesn't.
///
/// # Errors
///
/// Returns the first pattern that isn't a valid glob.
pub fn globs_of(patterns: &[String]) -> Result<GlobSet, globset::Error> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(
            globset::GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()?,
        );
    }
    builder.build()
}

/// Whether any of `paths` matches any of `patterns`. Invalid patterns were rejected at load.
#[must_use]
pub fn any_matches(patterns: &[String], paths: &[String]) -> bool {
    globs_of(patterns).is_ok_and(|set| paths.iter().any(|p| set.is_match(p)))
}

/// Whether `path` matches one of `patterns`.
#[must_use]
pub fn matches(patterns: &[String], path: &str) -> bool {
    globs_of(patterns).is_ok_and(|set| set.is_match(path))
}

impl Package {
    /// Whether the changed `paths` affect this package.
    #[must_use]
    pub fn affected_by(&self, paths: &[String]) -> bool {
        paths
            .iter()
            .any(|p| matches(&self.paths, p) && !matches(&self.exclude, p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HARNESS_SDK: &str = include_str!("../configs/strands-agents__harness-sdk.yaml");

    fn affected(config: &Config, paths: &[&str]) -> Vec<String> {
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        config
            .packages
            .iter()
            .filter(|(_, p)| p.affected_by(&paths))
            .map(|(n, _)| n.clone())
            .collect()
    }

    #[test]
    fn the_harness_sdk_config_maps_changes_to_ci_yml_jobs() -> Result<(), ConfigError> {
        let config = Config::parse(HARNESS_SDK)?;
        assert_eq!(config.repo, "strands-agents/harness-sdk");
        // An SDK source change also runs the harness (against the local SDK) and the docs.
        assert_eq!(
            affected(&config, &["strands-py/src/strands/models/sagemaker.py"]),
            ["docs", "harness-py", "strands-py"]
        );
        // A harness-only Rust change runs the Rust workspace jobs, the harness against the
        // published strands, the conformance fixtures and the docs.
        assert_eq!(
            affected(&config, &["harness-rs/strands-harness/src/models.rs"]),
            ["docs", "harness-rs", "rust-conformance", "strands-rs"]
        );
        // TypeScript sources regenerate the Rust fixtures but don't run the Rust build.
        assert_eq!(
            affected(&config, &["harness-ts/src/agent.ts"]),
            ["harness-ts", "rust-conformance"]
        );
        // Docs-only changes run the markdown check and nothing else.
        assert_eq!(affected(&config, &["strands-py/README.md"]), ["markdown"]);
        let strands_rs = &config.packages["strands-rs"];
        let shared = &strands_rs.ci[0].steps;
        assert!(
            shared
                .iter()
                .any(|s| s.run.contains("--exclude strands-harness"))
        );
        Ok(())
    }

    #[test]
    fn invalid_configs_are_rejected() {
        let base = "repo: o/r\nsecurity: {semgrep: []}\npackages:\n  p:\n    dir: p\n    language: python\n    paths: [\"p/**\"]\n";
        assert!(Config::parse(base).is_ok());
        assert!(Config::parse(&base.replace("paths: [\"p/**\"]", "paths: []")).is_err());
        assert!(Config::parse(&base.replace("paths: [\"p/**\"]", "paths: [\"p/[\"]")).is_err());
        assert!(Config::parse(&format!("{base}    unknown: 1\n")).is_err());
        let matrix = format!(
            "{base}    matrix:\n      python: [\"3.10\"]\n      node: [\"22\"]\n      steps: []\n"
        );
        assert!(Config::parse(&matrix).is_err());
        let suite = format!(
            "{base}    suite:\n      framework: pytest\n      run: pytest\n      results: r.xml\n      select: pytest\n"
        );
        assert!(Config::parse(&suite).is_err(), "select without {{args}}");
    }
}
