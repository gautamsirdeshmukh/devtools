//! The gates end to end on a fixture repository: a base commit, a tests-only commit, and a head
//! commit, with a fake suite that reports the `JUnit` results and LCOV coverage committed with each
//! commit. Each gate's verdict and failure ids are checked against what the fixture plants.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use pipelines_gates::gates::PlanState;
use pipelines_gates::runner::{self, DirStore, Request, Settings, Source};
use pipelines_protocol::gates::{Gate, GateResult, GateStatus, GatesReport};
use pipelines_protocol::inputs::Workspace;
use pipelines_protocol::roles::{Contract, Plan, PlannedChange, PlannedTest, TestKind};

type Error = Box<dyn std::error::Error>;

const CONFIG: &str = r#"
repo: example/fixture
max_parallel: 4
security:
  semgrep: []
packages:
  pkg:
    dir: pkg
    language: python
    paths: ["pkg/**"]
    exclude: ["**/*.md"]
    tests: ["pkg/tests/**"]
    sources: ["pkg/src/**"]
    ci:
      - name: Sources exist
        steps:
          - run: test -f src/calc.py
      - name: Only when docs change
        if_changed: ["docs/**"]
        steps:
          - run: "false"
      - name: Broken upstream
        steps:
          - run: exit 3
      - name: No mean yet
        steps:
          - run: "! grep -q mean src/calc.py"
    suite:
      framework: pytest
      run: |
        mkdir -p build
        cp tests/fake/junit.xml build/junit.xml
        cp tests/fake/lcov.info build/lcov.info
        exit "$(cat tests/fake/exit)"
      results: build/junit.xml
      coverage: {format: lcov, path: build/lcov.info}
      select: ": {args}; mkdir -p build && cp tests/fake/junit.xml build/junit.xml && exit \"$(cat tests/fake/exit)\""
    matrix:
      node: ["1", "2", "9"]
      steps:
        - run: node | grep -q "fake node {node}"
"#;

fn junit(tests: &[(&str, &str)]) -> String {
    let cases: String = tests
        .iter()
        .map(|(name, outcome)| {
            let inner = match *outcome {
                "failed" => "<failure message=\"boom\"/>",
                "skipped" => "<skipped/>",
                _ => "",
            };
            format!("<testcase classname=\"tests.test_calc\" name=\"{name}\">{inner}</testcase>")
        })
        .collect::<Vec<_>>()
        .concat();
    format!("<testsuites><testsuite>{cases}</testsuite></testsuites>")
}

fn lcov(lines: &[(u32, u32)]) -> String {
    let data = lines
        .iter()
        .map(|(l, h)| format!("DA:{l},{h}\n"))
        .collect::<Vec<_>>()
        .concat();
    format!("SF:src/calc.py\n{data}end_of_record\n")
}

fn write(root: &Path, files: &[(&str, String)]) -> Result<(), Error> {
    for (path, body) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().ok_or("no parent")?)?;
        std::fs::write(path, body)?;
    }
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Result<String, Error> {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(root)
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn commit(root: &Path, message: &str) -> Result<String, Error> {
    git(root, &["add", "-A"])?;
    git(root, &["commit", "-q", "-m", message])?;
    git(root, &["rev-parse", "HEAD"])
}

/// The fixture: `(clone, base, tests commit, head)`.
fn fixture(root: &Path) -> Result<(String, String, String), Error> {
    git(root, &["init", "-q"])?;
    write(
        root,
        &[
            (
                "pkg/src/calc.py",
                "def total(xs):\n    return sum(xs)\n".into(),
            ),
            (
                "pkg/tests/test_calc.py",
                "def test_sum():\n    assert total([1]) == 1\n".into(),
            ),
            (
                "pkg/pyproject.toml",
                "[project]\ndependencies = [\"attrs\"]\n".into(),
            ),
            (
                "pkg/tests/fake/junit.xml",
                junit(&[("test_sum", "passed"), ("test_old", "passed")]),
            ),
            ("pkg/tests/fake/lcov.info", lcov(&[(1, 1), (2, 1)])),
            ("pkg/tests/fake/exit", "0".into()),
        ],
    )?;
    let base = commit(root, "base")?;
    write(
        root,
        &[
            (
                "pkg/tests/test_calc.py",
                "def test_sum():\n    assert total([1]) == 1\n\n\ndef test_total():\n    result = total([1, 2])\n    assert result is not None\n\n\ndef test_mean():\n    assert mean([2, 4]) == 3\n".into(),
            ),
            (
                "pkg/tests/fake/junit.xml",
                junit(&[("test_sum", "passed"), ("test_old", "passed"), ("test_total", "failed"), ("test_mean", "passed")]),
            ),
            ("pkg/tests/fake/exit", "1".into()),
        ],
    )?;
    let tests = commit(root, "tests")?;
    write(
        root,
        &[
            ("pkg/src/calc.py", "def total(xs):\n    return sum(xs)\n\n\ndef mean(xs):\n    return total(xs) / len(xs)\n".into()),
            ("pkg/pyproject.toml", "[project]\ndependencies = [\"attrs\", \"rich>=13\"]\n".into()),
            ("pkg/notes.txt", "unplanned\n".into()),
            ("pkg/README.md", "docs only\n".into()),
            (
                "pkg/tests/fake/junit.xml",
                junit(&[("test_sum", "passed"), ("test_total", "passed"), ("test_mean", "passed"), ("test_new_broken", "failed")]),
            ),
            ("pkg/tests/fake/lcov.info", lcov(&[(1, 1), (2, 1), (5, 1), (6, 0)])),
        ],
    )?;
    let head = commit(root, "head")?;
    Ok((base, tests, head))
}

fn plan(needs_property_tests: bool) -> Plan {
    let test = |name: &str| PlannedTest {
        criterion: 0,
        name: format!("pkg/tests/test_calc.py::{name}"),
        kind: TestKind::Normal,
        input: String::new(),
        expected: String::new(),
        source_test: None,
    };
    Plan {
        contract: Contract {
            summary: "mean".into(),
            acceptance_criteria: vec![],
            out_of_scope: vec![],
            rejected_claims: vec![],
        },
        tests: vec![test("test_total"), test("test_mean")],
        change_map: [
            "pkg/src/calc.py",
            "pkg/pyproject.toml",
            "pkg/README.md",
            "pkg/tests/fake/junit.xml",
            "pkg/tests/fake/lcov.info",
            "pkg/tests/fake/exit",
        ]
        .into_iter()
        .map(|path| PlannedChange {
            path: path.into(),
            behavior: String::new(),
        })
        .collect(),
        reuse: vec![],
        public_api_changes: vec![],
        new_dependencies: vec![],
        needs_property_tests,
        critical_rust: vec![],
        parity_out_of_scope: vec![],
        port_map: vec![],
        bug: None,
        risks: vec![],
        open_questions: vec![],
    }
}

fn run(
    root: &Path,
    base: &str,
    tests_commit: Option<&str>,
    head: &str,
    plan: PlanState,
    gates: &[Gate],
) -> Result<HashMap<Gate, GateResult>, Error> {
    let dir = root.parent().ok_or("no parent")?;
    let configs = dir.join("configs");
    write(&configs, &[("example__fixture.yaml", CONFIG.into())])?;
    for version in ["1", "2"] {
        let node = dir.join("node").join(version).join("bin").join("node");
        write(
            &dir.join("node").join(version).join("bin"),
            &[("node", format!("#!/bin/sh\necho fake node {version}\n"))],
        )?;
        Command::new("chmod").arg("+x").arg(&node).status()?;
    }
    let out = dir.join(format!("out-{}", gates.len()));
    let settings = Settings {
        work: dir.join("work"),
        config_dir: configs,
        node_dir: dir.join("node"),
        run_as: None,
    };
    let commits = Workspace {
        repo: "example/fixture".into(),
        fork: "example/fixture".into(),
        branch: String::new(),
        base: base.into(),
        head: head.into(),
    };
    let result = runner::run(
        &settings,
        &Source::Local(root.to_path_buf()),
        Request {
            commits: &commits,
            plan,
            gates,
            tests_commit,
            upstream: None,
            deadline: Instant::now() + Duration::from_secs(600),
            name: "fixture",
        },
        &DirStore(out.clone()),
    )?;
    assert_eq!(result.artifacts[0].name, "gates.json");
    let report: GatesReport = serde_json::from_slice(&std::fs::read(out.join("gates.json"))?)?;
    assert_eq!(report.head, head);
    assert_eq!(report.base, base);
    assert_eq!(
        report.results.len(),
        gates.len(),
        "every requested gate has a result"
    );
    Ok(report.results.into_iter().map(|r| (r.gate, r)).collect())
}

fn ids(result: &GateResult) -> Vec<&str> {
    result.failures.iter().map(|f| f.id.as_str()).collect()
}

/// `RepoCi` on the fixture: the CI job passes, the job gated on `docs/**` is skipped, the job that also
/// fails on the base is pre-existing, the job the change breaks fails, and the suite fails.
fn assert_repo_ci(repo_ci: &GateResult) {
    assert_eq!(repo_ci.status, GateStatus::Failed);
    assert_eq!(
        ids(repo_ci),
        ["repo-ci-pkg-no-mean-yet", "repo-ci-pkg-suite"]
    );
    assert!(
        repo_ci.failures[1]
            .message
            .contains("1 failing test: pkg/tests/test_calc.py::test_new_broken")
    );
    assert!(
        repo_ci
            .summary
            .contains("1 failing on the base too, not caused by the change: pkg / Broken upstream"),
        "{}",
        repo_ci.summary
    );
    assert!(
        repo_ci
            .commands
            .iter()
            .any(|c| c == "cd pkg && test -f src/calc.py")
    );
    assert!(!repo_ci.commands.iter().any(|c| c.contains("false")));
    assert!(repo_ci.log_uri.is_some());
}

#[test]
fn every_gate_reports_what_the_fixture_plants() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("repo");
    std::fs::create_dir_all(&root)?;
    let (base, tests, head) = fixture(&root)?;
    let all = pipelines_gates::gates::ALL;
    let results = run(
        &root,
        &base,
        Some(&tests),
        &head,
        PlanState::Present(Box::new(plan(false))),
        &all,
    )?;
    let status = |g: Gate| results[&g].status;

    assert_repo_ci(&results[&Gate::RepoCi]);

    // VersionMatrix: node 1 and 2 pass on their own PATH; node 9 isn't installed.
    assert_eq!(status(Gate::VersionMatrix), GateStatus::Blocked);
    assert_eq!(
        results[&Gate::VersionMatrix].summary,
        "pkg on node 9: Node.js 9 is not installed"
    );

    // SuiteDiff: a new failure and a deleted test; more tests collected, so no count failure.
    assert_eq!(status(Gate::SuiteDiff), GateStatus::Failed);
    assert_eq!(
        ids(&results[&Gate::SuiteDiff]),
        [
            "suite-diff-failing-pkg/tests/test_calc.py::test_new_broken",
            "suite-diff-deleted-pkg/tests/test_calc.py::test_old"
        ]
    );

    // ChangedLineCoverage: line 6 is changed and unrun; line 4 (blank) isn't executable.
    assert_eq!(status(Gate::ChangedLineCoverage), GateStatus::Failed);
    assert_eq!(
        ids(&results[&Gate::ChangedLineCoverage]),
        ["coverage-pkg/src/calc.py:6"]
    );

    // ChangeMap: notes.txt is outside the plan; the plan's test file and mapped files aren't.
    assert_eq!(
        ids(&results[&Gate::ChangeMap]),
        ["change-map-pkg/notes.txt"]
    );

    // Dependencies: rich isn't planned.
    assert_eq!(
        ids(&results[&Gate::Dependencies]),
        ["dependency-pkg/pyproject.toml-rich"]
    );

    // TestsFailFirst: test_total fails on the tests commit; test_mean already passes there.
    assert_eq!(
        ids(&results[&Gate::TestsFailFirst]),
        ["tests-fail-first-pkg/tests/test_calc.py::test_mean"]
    );
    assert!(
        results[&Gate::TestsFailFirst].failures[0]
            .message
            .ends_with("passes before the implementation")
    );

    // TestsPass: both pass on head (the head suite fails on another test).
    assert_eq!(status(Gate::TestsPass), GateStatus::Passed);
    assert_eq!(results[&Gate::TestsPass].summary, "2 plan tests pass");

    // TestQuality: the new not-None assertion on a changed line.
    assert_eq!(
        ids(&results[&Gate::TestQuality]),
        ["test-quality-weak-assertion-pkg/tests/test_calc.py:7"]
    );

    // Gates that don't apply say why; one that can't run is blocked, never absent.
    for gate in [
        Gate::Integration,
        Gate::ApiDiff,
        Gate::PropertyTests,
        Gate::Proofs,
    ] {
        assert_eq!(
            status(gate),
            GateStatus::NotApplicable,
            "{gate:?}: {}",
            results[&gate].summary
        );
    }
    assert_eq!(status(Gate::Mutation), GateStatus::Blocked);
    assert!(
        results[&Gate::Mutation]
            .summary
            .contains("no mutation tool is configured")
    );
    Ok(())
}

#[test]
fn plan_gates_follow_the_plan_state() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("repo");
    std::fs::create_dir_all(&root)?;
    let (base, tests, head) = fixture(&root)?;
    let plan_gates = [Gate::ChangeMap, Gate::Dependencies, Gate::TestsPass];

    let absent = run(
        &root,
        &base,
        Some(&tests),
        &head,
        PlanState::Absent,
        &plan_gates,
    )?;
    assert!(
        absent
            .values()
            .all(|r| r.status == GateStatus::NotApplicable && r.summary == "this run has no plan")
    );

    let unreadable = run(
        &root,
        &base,
        Some(&tests),
        &head,
        PlanState::Unreadable("s3://b/p.json: no such key".into()),
        &[Gate::ChangeMap],
    )?;
    assert_eq!(unreadable[&Gate::ChangeMap].status, GateStatus::Blocked);

    let property = run(
        &root,
        &base,
        Some(&tests),
        &head,
        PlanState::Present(Box::new(plan(true))),
        &[Gate::PropertyTests],
    )?;
    assert_eq!(
        ids(&property[&Gate::PropertyTests]),
        ["property-tests-missing"]
    );
    assert!(
        property[&Gate::PropertyTests].failures[0]
            .message
            .contains("mean")
    );
    Ok(())
}

#[test]
fn tests_fail_first_does_not_apply_when_the_run_wrote_no_tests_commit() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("repo");
    std::fs::create_dir_all(&root)?;
    let (base, _tests, head) = fixture(&root)?;
    let results = run(
        &root,
        &base,
        None,
        &head,
        PlanState::Present(Box::new(plan(false))),
        &[Gate::TestsFailFirst],
    )?;
    let result = &results[&Gate::TestsFailFirst];
    assert_eq!(result.status, GateStatus::NotApplicable, "{result:?}");
    assert_eq!(result.summary, "the run wrote no tests commit");
    Ok(())
}
