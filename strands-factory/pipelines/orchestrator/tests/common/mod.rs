//! A scripted world for pipeline tests: fake executors whose role outputs arrive through the
//! local runner's callbacks, a fake artifact store, run log and packet store, and builders for
//! every role output.

#![allow(dead_code)] // reason: each test file uses a different part of the harness

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use aws_durable_execution_sdk::test_util::{CallbackReply, LocalRunner, TestResult};
use aws_durable_execution_sdk::{BoxError, DurableContext};
use pipelines_orchestrator::artifacts::ArtifactStore;
use pipelines_orchestrator::owner::{
    CompletedJob, PacketStore, StoredNotice, StoredPacket, UnitReport,
};
use pipelines_orchestrator::runlog::{RunEvent, RunLog};
use pipelines_orchestrator::transport::Transport;
use pipelines_orchestrator::{RunOutcome, Services, pipelines};
use pipelines_protocol::gates::{Gate, GateFailure, GateResult, GateStatus, GatesReport};
use pipelines_protocol::inputs::{
    Decision, ItemChoice, OwnerDecision, Pipeline, RoleInput, StartRun, SubjectRef, Workspace,
};
use pipelines_protocol::job::{Artifact, Executor, JobEnvelope, JobResult, Measured, Outcome};
use pipelines_protocol::packet::{Digest, Packet};
use pipelines_protocol::roles::{Breakdown, Coverage, Requirement, WorkUnit};
use pipelines_protocol::roles::{
    BugAssessment, CodeRef, Contract, Critique, CritiqueVerdict, Disposition, Evidence, Finding,
    FindingVerdict, FixAction, FixReport, FixResponse, ImplementationReport, Intake, Lens,
    LensReport, LensVerdict, Objection, Plan, PlanSet, PlannedChange, PlannedTest, PushTarget,
    Reach, ReviewDraft, Ruling, RulingOutcome, TestKind, Tier, Verification,
};
use serde::Serialize;

pub const BASE: &str = "base0";
pub const INTAKE: &str = "intake.json";
pub const PLAN: &str = "plan.json";
pub const CRITIQUE: &str = "critique.json";
pub const IMPLEMENTATION: &str = "implementation.json";
pub const FINDINGS: &str = "findings.json";
pub const VERDICTS: &str = "verdicts.json";
pub const FIX: &str = "fix.json";
pub const RULING: &str = "ruling.json";
pub const PORT_VALIDATION: &str = "port-validation.json";
pub const REVIEW_DRAFT: &str = "review-draft.json";
pub const GATES: &str = "gates.json";
pub const REPO: &str = "strands-agents/harness-sdk";

/// Every outside service at once, recording what the run did.
#[derive(Clone, Default)]
pub struct Fake {
    sent: Arc<Mutex<Vec<JobEnvelope>>>,
    store: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    log: Arc<Mutex<Vec<RunEvent>>>,
    packets: Arc<Mutex<Vec<StoredPacket>>>,
    /// Every digest an epic stored, in order.
    pub digests: Arc<Mutex<Vec<Digest>>>,
    /// Every unit run an epic started, with its epic.
    pub started: Arc<Mutex<Vec<(StartRun, String)>>>,
    /// Every wake an epic armed: (epic, known).
    pub armed: Arc<Mutex<Vec<(String, usize)>>>,
    /// What each successive read of the unit reports returns; the last repeats.
    pub report_script: Arc<Mutex<Vec<Vec<UnitReport>>>>,
    /// Every report a unit run made, with its epic.
    pub reported: Arc<Mutex<Vec<(String, UnitReport)>>>,
    /// Every epic a unit run woke.
    pub woken: Arc<Mutex<Vec<String>>>,
    /// Completed jobs by run and operation, for later attempts.
    pub done: Arc<Mutex<HashMap<(String, String), CompletedJob>>>,
    /// The attempt the next execution is.
    pub attempt: Arc<Mutex<u32>>,
    /// Every notice a run stored, once per (run, seq).
    pub notices: Arc<Mutex<Vec<StoredNotice>>>,
    /// How many times the unit reports were read.
    pub report_reads: Arc<Mutex<usize>>,
    /// The packets the owner has decided, as the control table records them.
    pub decided: Arc<Mutex<Vec<u32>>>,
}

impl Transport for Fake {
    async fn send(&self, envelope: JobEnvelope) -> Result<(), BoxError> {
        self.sent.lock().expect("lock").push(envelope);
        Ok(())
    }
}

impl ArtifactStore for Fake {
    async fn get(&self, uri: &str) -> Result<Vec<u8>, BoxError> {
        self.store
            .lock()
            .expect("lock")
            .get(uri)
            .cloned()
            .ok_or_else(|| format!("no artifact {uri}").into())
    }
}

impl RunLog for Fake {
    async fn put(&self, event: RunEvent) -> Result<(), BoxError> {
        let mut log = self.log.lock().expect("lock");
        if !log.iter().any(|e| e.seq == event.seq) {
            log.push(event);
        }
        Ok(())
    }

    async fn next_seq(&self, run_id: &str) -> Result<u32, BoxError> {
        let log = self.log.lock().expect("lock");
        Ok(log
            .iter()
            .filter(|e| e.run_id == run_id)
            .map(|e| e.seq + 1)
            .max()
            .unwrap_or(0))
    }
}

impl PacketStore for Fake {
    async fn put(&self, packet: StoredPacket) -> Result<(), BoxError> {
        let mut packets = self.packets.lock().expect("lock");
        if !packets.iter().any(|p| p.seq == packet.seq) {
            packets.push(packet);
        }
        Ok(())
    }

    async fn decided(&self, _run_id: String, seq: u32) -> Result<bool, BoxError> {
        Ok(self.decided.lock().expect("lock").contains(&seq))
    }

    async fn put_digest(&self, digest: Digest) -> Result<(), BoxError> {
        self.digests.lock().expect("lock").push(digest);
        Ok(())
    }

    async fn put_notice(&self, notice: StoredNotice) -> Result<(), BoxError> {
        // As the control table: one notice per (run, seq), and per (run, key) across attempts.
        let mut notices = self.notices.lock().expect("lock");
        if !notices
            .iter()
            .any(|n| n.run_id == notice.run_id && (n.seq == notice.seq || n.key == notice.key))
        {
            notices.push(notice);
        }
        Ok(())
    }

    async fn start_run(&self, start: StartRun, parent: String) -> Result<(), BoxError> {
        let mut started = self.started.lock().expect("lock");
        if !started.iter().any(|(s, _)| s.run_id == start.run_id) {
            started.push((start, parent));
        }
        Ok(())
    }

    async fn arm(&self, epic: String, _callback_id: String, known: usize) -> Result<(), BoxError> {
        self.armed.lock().expect("lock").push((epic, known));
        Ok(())
    }

    async fn reports(&self, _epic: String) -> Result<Vec<UnitReport>, BoxError> {
        *self.report_reads.lock().expect("lock") += 1;
        let mut script = self.report_script.lock().expect("lock");
        Ok(if script.len() > 1 {
            script.remove(0)
        } else {
            script.first().cloned().unwrap_or_default()
        })
    }

    async fn report(&self, epic: String, report: UnitReport) -> Result<(), BoxError> {
        self.reported.lock().expect("lock").push((epic, report));
        Ok(())
    }

    async fn wake(&self, epic: String) -> Result<(), BoxError> {
        self.woken.lock().expect("lock").push(epic);
        Ok(())
    }

    async fn completed_job(
        &self,
        run_id: String,
        op: String,
    ) -> Result<Option<CompletedJob>, BoxError> {
        Ok(self.done.lock().expect("lock").get(&(run_id, op)).cloned())
    }

    async fn put_completed_job(
        &self,
        run_id: String,
        op: String,
        job: CompletedJob,
    ) -> Result<(), BoxError> {
        self.done.lock().expect("lock").insert((run_id, op), job);
        Ok(())
    }

    async fn attempt(&self, _run_id: String) -> Result<u32, BoxError> {
        Ok(*self.attempt.lock().expect("lock"))
    }
}

/// A run's script: the result of every job, decision and publish, queued by operation name.
pub struct Harness {
    runner: Option<LocalRunner>,
    fake: Fake,
    artifacts: usize,
}

impl Default for Harness {
    fn default() -> Self {
        Self {
            runner: Some(LocalRunner::new().max_invocations(5000)),
            fake: Fake::default(),
            artifacts: 0,
        }
    }
}

impl Harness {
    fn queue(&mut self, op: &str, reply: CallbackReply) -> &mut Self {
        let runner = self.runner.take().expect("runner");
        self.runner = Some(runner.callback_for(op, reply));
        self
    }

    /// Stores `output` as artifact `name` of the job `op`, as its executor would.
    pub fn store(&mut self, op: &str, name: &str, output: &impl Serialize) -> Artifact {
        self.artifacts += 1;
        let uri = format!("mem://{op}/{}/{name}", self.artifacts);
        let bytes = serde_json::to_vec(output).expect("encode");
        let artifact = Artifact {
            name: name.into(),
            uri: uri.clone(),
            sha256: sha256_hex(&bytes),
            bytes: bytes.len() as u64,
        };
        self.fake.store.lock().expect("lock").insert(uri, bytes);
        artifact
    }

    /// Overwrites every stored artifact named `name` after its job reported it, as code with write
    /// access to the bucket could.
    pub fn tamper(&mut self, name: &str) -> &mut Self {
        for (uri, bytes) in self.fake.store.lock().expect("lock").iter_mut() {
            if uri.ends_with(&format!("/{name}")) {
                bytes.extend_from_slice(b" ");
            }
        }
        self
    }

    /// The planner job `op` writes a one-unit plan set of `plan`.
    pub fn planner(&mut self, op: &str, plan: &Plan) -> &mut Self {
        self.planner_set(op, &one_unit(plan.clone()))
    }

    /// The planner job `op` writes `set`, with each unit's plan beside it, as the worker stores
    /// them.
    pub fn planner_set(&mut self, op: &str, set: &PlanSet) -> &mut Self {
        let mut artifacts = vec![self.store(op, PLAN, set)];
        for unit in &set.units {
            artifacts.push(self.store(op, &PlanSet::unit_file(&unit.id), &unit.plan));
        }
        self.result(op, None, artifacts)
    }

    /// Successive reads of an epic's unit reports return each of `rounds` in turn.
    pub fn reports(&mut self, rounds: Vec<Vec<UnitReport>>) -> &mut Self {
        *self.fake.report_script.lock().expect("lock") = rounds;
        self
    }

    /// The job `op` completes with `output` as its `name` artifact.
    pub fn job(&mut self, op: &str, name: &str, output: &impl Serialize) -> &mut Self {
        let artifact = self.store(op, name, output);
        self.result(op, None, vec![artifact])
    }

    /// The job `op` completes with `output` as its `name` artifact, on `commit`.
    pub fn commit_with(
        &mut self,
        op: &str,
        name: &str,
        output: &impl Serialize,
        commit: &str,
    ) -> &mut Self {
        let artifact = self.store(op, name, output);
        self.result(op, Some(commit), vec![artifact])
    }

    /// The committing job `op` completes on `commit`, with an empty implementation report.
    pub fn commit(&mut self, op: &str, commit: &str) -> &mut Self {
        let report = ImplementationReport {
            decisions: Vec::new(),
            language_gaps: Vec::new(),
            tests_fail_first: Vec::new(),
        };
        let artifact = self.store(op, IMPLEMENTATION, &report);
        self.result(op, Some(commit), vec![artifact])
    }

    fn result(&mut self, op: &str, commit: Option<&str>, artifacts: Vec<Artifact>) -> &mut Self {
        let result = JobResult {
            outcome: Outcome::Completed,
            measured: Measured {
                commit: commit.map(str::to_owned),
                exit_code: Some(0),
                hop: None,
                diff: None,
            },
            claim: Some("done".into()),
            artifacts,
        };
        self.queue(op, CallbackReply::success(&result).expect("reply"))
    }

    /// The callback of `op` gets `reply`.
    pub fn reply(&mut self, op: &str, reply: CallbackReply) -> &mut Self {
        self.queue(op, reply)
    }

    /// The owner decides packet `n`.
    pub fn owner(&mut self, n: u32, decision: Decision) -> &mut Self {
        self.owner_items(n, decision, Vec::new())
    }

    /// The owner decides packet `n`, with item choices.
    pub fn owner_items(&mut self, n: u32, decision: Decision, items: Vec<ItemChoice>) -> &mut Self {
        let decision = OwnerDecision {
            decision,
            items,
            decided_by: "owner".into(),
        };
        self.queue(
            &pipelines_orchestrator::owner::operation_name(n),
            CallbackReply::success(&decision).expect("reply"),
        )
    }

    /// The publish job of packet `n` completes.
    pub fn publish(&mut self, n: u32) -> &mut Self {
        self.result(&format!("publish-{n}/publish"), None, Vec::new())
    }

    /// A new execution of the same run against the same services, as a redrive starts: the
    /// next attempt.
    pub fn redrive(&mut self) -> &mut Self {
        self.runner = Some(LocalRunner::new().max_invocations(5000));
        *self.fake.attempt.lock().expect("lock") += 1;
        self
    }

    /// The services, to inspect or tamper with between attempts.
    pub fn fake(&self) -> &Fake {
        &self.fake
    }

    /// Runs `request` to its end, or to the first callback with no reply.
    pub async fn run(&mut self, request: StartRun) -> Run {
        let runner = self.runner.take().expect("runner");
        let fake = self.fake.clone();
        let result = runner
            .run(
                move |request: StartRun, ctx: DurableContext| {
                    let services = Services {
                        jobs: fake.clone(),
                        log: fake.clone(),
                        store: fake.clone(),
                        packets: fake.clone(),
                    };
                    async move {
                        let outcome = pipelines::run(ctx, services, request).await;
                        Ok::<_, BoxError>(outcome.map_err(|error| format!("{error:#}")))
                    }
                },
                request,
            )
            .await
            .expect("the runner drives the run");
        let run = Run {
            result,
            fake: self.fake.clone(),
        };
        for envelope in run.envelopes() {
            let job = &envelope.job;
            if job.executor == Executor::Desktop {
                assert!(
                    is_agent_role(&job.role),
                    "{} dispatches `{}`, which no skill defines",
                    job.operation_name(),
                    job.role
                );
            }
        }
        run
    }
}

/// Whether a skill defines `role`: a skill of that name, or `<skill>-<focus>` for a focus the
/// skill declares. Agent definitions, and the worker that loads them, use the same names.
fn is_agent_role(role: &str) -> bool {
    let skills = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../skills");
    let skill = |name: &str| std::fs::read_to_string(skills.join(name).join("SKILL.md")).ok();
    if role != "arbiter" && skill(role).is_some() {
        return true;
    }
    role.rsplit_once('-').is_some_and(|(name, focus)| {
        skill(name).is_some_and(|text| {
            text.lines()
                .filter_map(|line| line.strip_prefix("focus:"))
                .any(|focuses| focuses.split(',').any(|f| f.trim() == focus))
        })
    })
}

/// A finished, or suspended, run.
pub struct Run {
    pub result: TestResult<Result<RunOutcome, String>>,
    pub fake: Fake,
}

impl Run {
    /// How the run ended; `None` while it waits for a callback.
    pub fn outcome(&self) -> Option<Result<RunOutcome, String>> {
        self.result.output().cloned()
    }

    /// The operation name of every job sent, in order.
    pub fn sent(&self) -> Vec<String> {
        self.envelopes()
            .iter()
            .map(|e| e.job.operation_name())
            .collect()
    }

    pub fn envelopes(&self) -> Vec<JobEnvelope> {
        self.fake.sent.lock().expect("lock").clone()
    }

    /// The input of the job `op`.
    pub fn input(&self, op: &str) -> RoleInput {
        let envelope = self
            .envelopes()
            .into_iter()
            .find(|e| e.job.operation_name() == op)
            .unwrap_or_else(|| panic!("{op} was not sent: {:?}", self.sent()));
        serde_json::from_value(envelope.job.input).expect("a role input")
    }

    /// The raw input of the job `op`.
    pub fn raw_input(&self, op: &str) -> serde_json::Value {
        self.envelopes()
            .into_iter()
            .find(|e| e.job.operation_name() == op)
            .unwrap_or_else(|| panic!("{op} was not sent: {:?}", self.sent()))
            .job
            .input
    }

    pub fn events(&self) -> Vec<RunEvent> {
        let mut events = self.fake.log.lock().expect("lock").clone();
        events.sort_by_key(|e| e.seq);
        events
    }

    pub fn kinds(&self) -> Vec<String> {
        self.events().into_iter().map(|e| e.kind).collect()
    }

    /// The run's notices, in order: the milestones that wake the agent in the origin
    /// conversation.
    pub fn notices(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter(|e| e.kind == "notify")
            .map(|e| e.detail["notice"].as_str().expect("a notice").to_owned())
            .collect()
    }

    /// The run's `notify` events, as `(seq, notice)`.
    pub fn notify_events(&self) -> Vec<(u32, String)> {
        self.events()
            .into_iter()
            .filter(|e| e.kind == "notify")
            .map(|e| {
                (
                    e.seq,
                    e.detail["notice"].as_str().expect("a notice").to_owned(),
                )
            })
            .collect()
    }

    /// The notices the run stored for delivery, as `(seq, notice)`: one per `notify` event.
    pub fn stored_notices(&self) -> Vec<(u32, String)> {
        self.fake
            .notices
            .lock()
            .expect("lock")
            .iter()
            .map(|n| {
                (
                    n.seq,
                    pipelines_orchestrator::owner::notice_name(n.notice).to_owned(),
                )
            })
            .collect()
    }

    /// The facts of the run's `n`-th notice.
    pub fn notice_facts(&self, n: usize) -> serde_json::Value {
        self.events()
            .into_iter()
            .filter(|e| e.kind == "notify")
            .nth(n)
            .expect("a notice")
            .detail["facts"]
            .clone()
    }

    /// Every packet put in front of the owner, in order.
    pub fn packets(&self) -> Vec<Packet> {
        let mut stored = self.fake.packets.lock().expect("lock").clone();
        stored.sort_by_key(|p| p.seq);
        stored.into_iter().map(|p| p.packet).collect()
    }

    pub fn packet(&self, n: usize) -> Packet {
        self.packets()
            .get(n - 1)
            .cloned()
            .unwrap_or_else(|| panic!("no packet {n}: {:?}", self.kinds()))
    }

    /// Every packet handed to delivery, with its callback.
    pub fn stored_packets(&self) -> Vec<StoredPacket> {
        let mut stored = self.fake.packets.lock().expect("lock").clone();
        stored.sort_by_key(|p| p.seq);
        stored
    }

    /// The packets the publish jobs were sent for.
    pub fn published(&self) -> Vec<u32> {
        self.envelopes()
            .into_iter()
            .filter(|e| e.job.executor == Executor::Publish)
            .map(
                |e| match serde_json::from_value(e.job.input).expect("a role input") {
                    RoleInput::Publish { packet } => packet.seq,
                    other => panic!("a publish job with input {other:?}"),
                },
            )
            .collect()
    }
}

// ---------------------------------------------------------------------------------------------
// Requests and intake

pub fn request(pipeline: Pipeline, number: u64, notes: Option<&str>) -> StartRun {
    StartRun {
        run_id: "run-1".into(),
        pipeline,
        subject: SubjectRef {
            repo: REPO.into(),
            number,
            pull_request: !matches!(pipeline, Pipeline::Implement),
        },
        notes: notes.map(str::to_owned),
        trigger: "desktop".into(),
        dedup_key: "key".into(),
        port_target: matches!(pipeline, Pipeline::Port).then(|| "rust".to_owned()),
        parent: None,
        origin: None,
    }
}

pub fn workspace(head: &str) -> Workspace {
    Workspace {
        repo: REPO.into(),
        fork: "agent/harness-sdk".into(),
        branch: "pipelines/run-1".into(),
        base: BASE.into(),
        head: head.into(),
    }
}

pub fn intake(head: &str) -> Intake {
    Intake {
        workspace: workspace(head),
        title: "Retries drop the request timeout".into(),
        url: format!("https://github.com/{REPO}/issues/12"),
        push: PushTarget {
            repo: "owner/harness-sdk".into(),
            branch: "fix-12".into(),
        },
        base_branch: "main".into(),
        threads: Vec::new(),
        failing_checks: Vec::new(),
        port: None,
    }
}

// ---------------------------------------------------------------------------------------------
// Role outputs

/// `plan` as the only unit of a plan set.
pub fn one_unit(plan: Plan) -> PlanSet {
    set_of(vec![(
        "change",
        "Keep the timeout on retries",
        Vec::new(),
        plan,
    )])
}

/// A plan set of `units`: (id, title, depends on, plan), each covering one requirement.
pub fn set_of(units: Vec<(&str, &str, Vec<&str>, Plan)>) -> PlanSet {
    PlanSet {
        breakdown: Breakdown {
            summary: "How the work splits.".into(),
            requirements: units
                .iter()
                .map(|(id, title, _, _)| Requirement {
                    id: format!("r-{id}"),
                    text: (*title).into(),
                    source: "issue".into(),
                    coverage: Coverage::Unit { unit: (*id).into() },
                })
                .collect(),
        },
        units: units
            .into_iter()
            .map(|(id, title, deps, plan)| WorkUnit {
                id: id.into(),
                title: title.into(),
                depends_on: deps.into_iter().map(str::to_owned).collect(),
                plan,
            })
            .collect(),
    }
}

/// A plan changing only `path`.
pub fn plan_on(path: &str) -> Plan {
    let mut plan = plan();
    plan.change_map = vec![PlannedChange {
        path: path.into(),
        behavior: format!("changes {path}"),
    }];
    plan
}

pub fn plan() -> Plan {
    Plan {
        contract: Contract {
            summary: "Keep the request timeout when a call is retried.".into(),
            acceptance_criteria: vec!["A retried call keeps its timeout".into()],
            out_of_scope: Vec::new(),
            rejected_claims: Vec::new(),
        },
        tests: vec![PlannedTest {
            criterion: 0,
            name: "test_retry_keeps_timeout".into(),
            kind: TestKind::Normal,
            input: "a call with timeout=5 that fails once".into(),
            expected: "the retry has timeout=5".into(),
            source_test: None,
        }],
        change_map: vec![PlannedChange {
            path: "src/retry.py".into(),
            behavior: "pass the timeout to the retried call".into(),
        }],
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
    }
}

fn assessment(legitimate: bool, reasoning: &str) -> BugAssessment {
    BugAssessment {
        repro: None,
        reach: Reach::Unclear,
        legitimate,
        reasoning: reasoning.into(),
        issue_comment: None,
    }
}

/// A plan whose bug the planner couldn't reproduce.
pub fn unreproduced() -> Plan {
    Plan {
        bug: Some(assessment(
            false,
            "No public caller passes a timeout to the retry.",
        )),
        ..plan()
    }
}

/// A plan whose bug the planner reproduced but judged contrived.
pub fn contrived() -> Plan {
    let mut bug = assessment(false, "Only an internal caller reaches it.");
    bug.repro = Some(pipelines_protocol::roles::Probe {
        command: "pytest -k retry".into(),
        commit: BASE.into(),
        expected: "timeout=5".into(),
        observed: "timeout=None".into(),
        exit_code: 1,
    });
    Plan {
        bug: Some(bug),
        ..plan()
    }
}

pub fn accept() -> Critique {
    Critique {
        verdict: CritiqueVerdict::Accept,
        objections: Vec::new(),
        suggestions: Vec::new(),
        bug_check: None,
        unit: None,
    }
}

/// A revise verdict with one blocking objection, with evidence when `evidenced`.
pub fn revise(claim: &str, evidenced: bool) -> Critique {
    Critique {
        verdict: CritiqueVerdict::Revise,
        objections: vec![Objection {
            blocking: true,
            section: "tests".into(),
            claim: claim.into(),
            evidence: evidenced.then(|| Evidence::Code {
                at: CodeRef {
                    path: "src/retry.py".into(),
                    line: 3,
                    quote: "def retry(".into(),
                },
            }),
            units: Vec::new(),
        }],
        suggestions: Vec::new(),
        bug_check: None,
        unit: None,
    }
}

pub fn bug_check(real: bool) -> Critique {
    Critique {
        bug_check: Some(assessment(
            real,
            if real {
                "Reproduced it."
            } else {
                "Couldn't reproduce it."
            },
        )),
        ..accept()
    }
}

pub fn gate_failure(gate: Gate, id: &str) -> GateResult {
    GateResult {
        gate,
        status: GateStatus::Failed,
        summary: format!("{id} failed"),
        failures: vec![GateFailure {
            id: id.into(),
            message: format!("{id} failed"),
            path: None,
            line: None,
        }],
        commands: Vec::new(),
        log_uri: None,
        notes: Vec::new(),
    }
}

pub fn pass() -> GatesReport {
    gates(Vec::new())
}

/// A passing final round: integration tests and the repository's real CI.
pub fn final_pass() -> GatesReport {
    let passed = |gate, summary: &str| GateResult {
        gate,
        status: GateStatus::Passed,
        summary: summary.into(),
        failures: Vec::new(),
        commands: Vec::new(),
        log_uri: None,
        notes: Vec::new(),
    };
    GatesReport {
        head: "head".into(),
        base: BASE.into(),
        results: vec![passed(Gate::Integration, "38/38 passed")],
    }
}

/// A report with repo-ci passing and `failures`.
pub fn gates(failures: Vec<GateResult>) -> GatesReport {
    let mut results = vec![GateResult {
        gate: Gate::RepoCi,
        status: GateStatus::Passed,
        summary: "412/412 passed".into(),
        failures: Vec::new(),
        commands: Vec::new(),
        log_uri: None,
        notes: Vec::new(),
    }];
    results.extend(failures);
    GatesReport {
        head: "head".into(),
        base: BASE.into(),
        results,
    }
}

pub fn finding(id: &str, title: &str) -> Finding {
    Finding {
        id: id.into(),
        category: "correctness".into(),
        title: title.into(),
        at: CodeRef {
            path: "src/retry.py".into(),
            line: 10,
            quote: "retry(call)".into(),
        },
        explanation: "the timeout is dropped".into(),
        reach: Reach::Reachable {
            caller: "Agent(...)".into(),
            input: "timeout=5".into(),
        },
        pre_existing: false,
        repro: None,
        suggestion: None,
    }
}

pub fn lens(lens: Lens, findings: Vec<Finding>) -> LensReport {
    LensReport {
        lens,
        head: "head".into(),
        base: BASE.into(),
        findings,
        checked: vec!["the retry path".into()],
        held: Vec::new(),
        questions: Vec::new(),
        verdict: LensVerdict::Approve,
        alternative: None,
        previous_status: Vec::new(),
    }
}

pub fn verdicts(kept: &[(&str, Tier)]) -> Verification {
    Verification {
        verdicts: kept
            .iter()
            .map(|&(finding, tier)| FindingVerdict {
                finding: finding.into(),
                disposition: Disposition::Kept { tier },
                reason: "re-checked".into(),
            })
            .collect(),
        issue_drafts: Vec::new(),
    }
}

pub fn fixed(item: &str) -> FixResponse {
    FixResponse {
        item: item.into(),
        action: FixAction::Fixed {
            test: format!("test_{item}"),
        },
        reply: None,
    }
}

pub fn disputed(item: &str) -> FixResponse {
    FixResponse {
        item: item.into(),
        action: FixAction::Disputed {
            evidence: Evidence::Contract {
                quote: "out of scope".into(),
                source: "plan".into(),
            },
            argument: format!("{item} is out of scope"),
        },
        reply: None,
    }
}

pub fn fix_report(responses: Vec<FixResponse>) -> FixReport {
    FixReport { responses }
}

pub fn ruling(item: &str, outcome: RulingOutcome) -> Ruling {
    Ruling {
        item: item.into(),
        outcome,
        reason: "ruled".into(),
    }
}

pub fn draft(body: &str) -> ReviewDraft {
    ReviewDraft {
        event: "request_changes".into(),
        body: body.into(),
        comments: Vec::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// Common stretches of a run

/// Intake of an issue at the base.
pub fn intake_issue(h: &mut Harness) {
    h.job("intake/intake", INTAKE, &intake(BASE));
}

/// Plan round `p`, which both critics accept independently.
pub fn plan_accepted(h: &mut Harness, p: u32, plan: &Plan) {
    h.planner(&format!("plan-{p}/planner"), plan);
    critics(h, &format!("critique-{p}"), &accept(), &accept());
}

/// Both critics of `step` return their critiques.
pub fn critics(h: &mut Harness, step: &str, correctness: &Critique, buildability: &Critique) {
    h.job(
        &format!("{step}/plan-critic-correctness"),
        CRITIQUE,
        correctness,
    );
    h.job(
        &format!("{step}/plan-critic-buildability"),
        CRITIQUE,
        buildability,
    );
}

/// The tests commit, and test-first round `r` passing.
pub fn tests_written(h: &mut Harness, r: u32) {
    h.commit("build/test-writer", "tests1");
    h.job(&format!("round-{r}/gates"), GATES, &pass());
}

/// Review round `r`: `gates`, the reviewer reporting `findings`, the other lenses nothing, and
/// the verifier keeping `kept`. A round that leaves nothing open also gets a passing final round.
pub fn round(
    h: &mut Harness,
    r: u32,
    gates: &GatesReport,
    findings: Vec<Finding>,
    kept: &[(&str, Tier)],
) {
    review(h, r, gates, findings, kept);
    if gates.passed() && kept.is_empty() {
        final_gates(h, r, &final_pass());
    }
}

/// Review round `r` without its final round.
pub fn review(
    h: &mut Harness,
    r: u32,
    gates: &GatesReport,
    findings: Vec<Finding>,
    kept: &[(&str, Tier)],
) {
    h.job(&format!("round-{r}/gates"), GATES, gates);
    lenses(h, r, findings, kept);
}

/// The final round after clean review round `r`: the integration gate.
pub fn final_gates(h: &mut Harness, r: u32, gates: &GatesReport) {
    h.job(&format!("round-{r}-final/gates"), GATES, gates);
}

/// The lenses and verifier of round `r`.
pub fn lenses(h: &mut Harness, r: u32, findings: Vec<Finding>, kept: &[(&str, Tier)]) {
    h.job(
        &format!("round-{r}/lens-reviewer"),
        FINDINGS,
        &lens(Lens::Reviewer, findings),
    );
    h.job(
        &format!("round-{r}/lens-api-bar-raiser"),
        FINDINGS,
        &lens(Lens::ApiBarRaiser, Vec::new()),
    );
    h.job(
        &format!("round-{r}/lens-adversarial-tester"),
        FINDINGS,
        &lens(Lens::AdversarialTester, Vec::new()),
    );
    h.job(&format!("round-{r}/verifier"), VERDICTS, &verdicts(kept));
}

/// A review round with nothing to fix.
pub fn clean_round(h: &mut Harness, r: u32) {
    round(h, r, &pass(), Vec::new(), &[]);
}

/// Everything up to the first review round of an issue: intake, an accepted plan, the tests and
/// the implementation. The first review round is round 2.
pub fn built(h: &mut Harness) {
    intake_issue(h);
    plan_accepted(h, 1, &plan());
    tests_written(h, 1);
    h.commit("build/implementer", "impl1");
}

/// The fixer of round `r` answers on `commit`.
pub fn fix(h: &mut Harness, r: u32, commit: &str, responses: Vec<FixResponse>) {
    h.commit_with(
        &format!("fix-{r}/fixer"),
        FIX,
        &fix_report(responses),
        commit,
    );
}

pub fn send_back(notes: &str) -> Decision {
    Decision::SendBack {
        notes: notes.into(),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}
