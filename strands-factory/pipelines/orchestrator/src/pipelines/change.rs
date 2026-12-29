//! Changing code until it is clean: the test-first build of Implement and Port, and the
//! review-and-fix loop they share with Review (own).
//!
//! Each round measures the head, then hands every open item to the fixer. A review round runs
//! the gates, the three lenses (and, for a port, the port validator) in parallel, then the
//! verifier. The fixer fixes each item or disputes it; the role that raised a disputed item
//! rules on it, the adversarial-tester rules on surviving mutants, and the owner rules on review
//! threads and on disputes the agents can't settle. The loop ends clean when nothing is open,
//! or stuck when it stalls after every angle.

use std::collections::BTreeSet;

use aws_durable_execution_sdk::BoxError;
use pipelines_protocol::gates::{Gate, GatesReport};
use pipelines_protocol::inputs::{
    Angle, Notice, ParentRef, Pipeline, Revision, RoleInput, Workspace,
};
use pipelines_protocol::job::{Executor, Job};
use pipelines_protocol::packet::{Details, FindingStatus, Packet, PacketFinding, PublishAction};
use pipelines_protocol::roles::{
    FixAction, FixReport, Intake, Lens, LensReport, Plan, PortValidation, Ruling, RulingOutcome,
    Tier, Verification,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::epic::Units;
use super::plan::Planned;
use super::{Brief, merge_notes};
use crate::artifacts::{ArtifactStore, output, read, remember_artifacts};
use crate::items::{
    Arbiter, Item, Source, gate_checks, gate_items, kept_findings, lens_role, port_items,
};
use crate::owner::PacketStore;
use crate::packet::{self, DISMISS, FIX, OwnerDispute, change_verdict};
use crate::progress::{Next, Shift, Tracker, describe};
use crate::run::{Reply, Run, RunOutcome, SendBack};
use crate::runlog::RunLog;
use crate::transport::Transport;

/// The three review lenses, in the order they run and report.
pub(crate) const LENSES: [Lens; 3] = [Lens::Reviewer, Lens::ApiBarRaiser, Lens::AdversarialTester];

/// The hard gates every review round runs, in the runner's order.
const GATES: [Gate; 14] = [
    Gate::RepoCi,
    Gate::VersionMatrix,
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
/// The gates only a change's final round runs, once nothing else is open: integration tests
/// against real models.
const FINAL_GATES: [Gate; 1] = [Gate::Integration];
/// The gates that judge a change against its plan, which a run without a plan skips.
const PLAN_GATES: [Gate; 5] = [
    Gate::ChangeMap,
    Gate::Dependencies,
    Gate::TestsFailFirst,
    Gate::TestsPass,
    Gate::PropertyTests,
];
/// The gates on the tests commit, before any implementation: the tests fail on base, and the
/// two anti-slop rules the sandbox enforces.
const TEST_GATES: [Gate; 3] = [Gate::TestsFailFirst, Gate::ChangeMap, Gate::Dependencies];

/// The longest dispute argument kept, which is also the longest thread reply.
const ARGUMENT: usize = 4000;

/// What a round measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The plan's tests, before implementation: the test-first gates.
    Tests,
    /// The change: every gate, the lenses and the verifier.
    Review,
}

/// How a loop ended.
#[derive(Clone, Debug)]
enum Converged {
    /// Nothing is open.
    Clean,
    /// The loop stalled after every angle.
    Stuck {
        /// What is still open.
        open: Vec<Item>,
        /// The rounds so far.
        attempts: String,
    },
}

/// What a round measured, kept small: one line per gate and finding.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Evaluation {
    /// One line per gate.
    pub checks: Vec<String>,
    /// Failing gates.
    pub gates: Vec<Item>,
    /// Red and yellow findings the verifier kept, and failed port validation.
    pub findings: Vec<Item>,
    /// White findings.
    pub whites: Vec<Item>,
    /// Surface a port adds that no gate verifies.
    pub risks: Vec<String>,
    /// The verification, which holds the round's drafted issues.
    pub verification: Option<String>,
}

/// The fixer's answer to one item, kept small.
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Answer {
    /// Fixed, with the test that would have caught it, and a thread reply when it is one.
    Fixed { test: String, reply: Option<String> },
    /// Disputed; the item's arbiter rules on it.
    Disputed { argument: String },
    /// Only the owner can settle it.
    Deferred { question: String },
}

/// The state of a change across rounds and send-backs.
#[derive(Clone, Debug)]
pub(crate) struct Work {
    /// The code; its head moves with every commit.
    pub workspace: Workspace,
    /// The accepted plan, when the run has one.
    pub plan: Option<String>,
    /// The plan set the plan belongs to, which a re-plan revises.
    plan_set: Option<String>,
    /// For a unit of an epic: the unit, which a re-plan revises alone.
    unit: Option<String>,
    /// The implementer's report, once it has run.
    implementation: Option<String>,
    /// The commit the implementer started from, which holds only the plan's tests.
    tests_commit: Option<String>,
    /// Items the fixer answers once: review threads, CI failures, the owner's notes.
    pending: Vec<Item>,
    /// The measured items a stuck loop left open, for a send-back to resume from.
    carry: Vec<Item>,
    /// Fingerprints of items an arbiter or the owner withdrew.
    withdrawn: BTreeSet<String>,
    /// Disputes only the owner can settle.
    disputes: Vec<OwnerDispute>,
    /// Replies to review threads, by comment.
    replies: Vec<(u64, String)>,
    /// Every red and yellow finding seen, by fingerprint, with its latest status.
    ledger: Vec<(String, PacketFinding)>,
    /// The last round's measurement.
    last: Evaluation,
    /// Earlier verifications and fix reports, which lenses read to re-check rather than
    /// re-raise.
    previous: Vec<String>,
    /// Send-backs so far, which number the owner's items.
    send_backs: u32,
}

impl Work {
    /// Work starting at `workspace`'s head, with `pending` one-shot items.
    pub(crate) fn new(workspace: Workspace, plan: Option<String>, pending: Vec<Item>) -> Self {
        Self {
            workspace,
            plan,
            plan_set: None,
            unit: None,
            implementation: None,
            tests_commit: None,
            pending,
            carry: Vec::new(),
            withdrawn: BTreeSet::new(),
            disputes: Vec::new(),
            replies: Vec::new(),
            ledger: Vec::new(),
            last: Evaluation::default(),
            previous: Vec::new(),
            send_backs: 0,
        }
    }

    /// This work's plan comes from the plan set `set`, as its unit `unit` when it is one of
    /// several.
    fn in_set(mut self, set: String, unit: Option<String>) -> Self {
        self.plan_set = Some(set);
        self.unit = unit;
        self
    }

    fn record(&mut self, evaluation: Evaluation) {
        for entry in &mut self.ledger {
            let still_open = evaluation.findings.iter().any(|f| f.fingerprint == entry.0);
            if entry.1.status == FindingStatus::Open && !still_open {
                entry.1.status = FindingStatus::Fixed;
            }
        }
        for finding in &evaluation.findings {
            let row = PacketFinding {
                id: finding.id.clone(),
                tier: finding.tier.unwrap_or(Tier::Red),
                title: finding.title.clone(),
                status: FindingStatus::Open,
            };
            match self
                .ledger
                .iter_mut()
                .find(|entry| entry.0 == finding.fingerprint)
            {
                Some(entry) if entry.1.status != FindingStatus::Withdrawn => entry.1 = row,
                Some(_) => {}
                None => self.ledger.push((finding.fingerprint.clone(), row)),
            }
        }
        if let Some(uri) = &evaluation.verification {
            self.previous.push(uri.clone());
        }
        self.last = evaluation;
    }

    /// Adds the final round's gates to the last round's measurement: their checks join the
    /// round's, and their failures are its open gate items.
    fn record_final(&mut self, checks: Vec<String>, gates: Vec<Item>) {
        self.last.checks.extend(checks);
        self.last.gates = gates;
    }

    fn settled(&self, item: &Item) -> bool {
        self.withdrawn.contains(&item.fingerprint)
            || self
                .disputes
                .iter()
                .any(|d| d.item.fingerprint == item.fingerprint)
    }

    /// What the last round left open: measured items no one settled, then one-shot items.
    fn open(&self) -> Vec<Item> {
        let measured = self.last.gates.iter().chain(&self.last.findings);
        measured
            .filter(|item| !self.settled(item))
            .chain(&self.pending)
            .cloned()
            .collect()
    }

    /// What a send-back resumes with: what a stuck loop left open, then one-shot items.
    fn carried(&mut self) -> Vec<Item> {
        let mut open = std::mem::take(&mut self.carry);
        open.retain(|item| !self.settled(item));
        open.extend(self.pending.iter().cloned());
        open
    }

    fn withdraw(&mut self, item: &Item) {
        self.withdrawn.insert(item.fingerprint.clone());
        for entry in &mut self.ledger {
            if entry.0 == item.fingerprint {
                entry.1.status = FindingStatus::Withdrawn;
            }
        }
    }

    /// Takes the owner's send-back: the notes become an owner item, a dispute the owner chose
    /// to fix becomes one, and a dismissed dispute is settled for the fixer.
    pub(crate) fn send_back(&mut self, back: &SendBack) {
        self.send_backs += 1;
        let n = self.send_backs;
        if !back.notes.trim().is_empty() {
            self.pending
                .push(Item::owner(format!("owner-{n}"), &back.notes));
        }
        for choice in &back.choices {
            let Some(index) = self.disputes.iter().position(|d| d.item.id == choice.id) else {
                continue;
            };
            let dispute = self.disputes.remove(index);
            if choice.choice == FIX {
                self.pending.push(Item::owner(
                    format!("owner-{n}-{}", dispute.item.id),
                    &format!("The owner rules this must be fixed: {}", dispute.item.title),
                ));
            } else if choice.choice == DISMISS {
                if let Source::ReviewThread { comment_id } = dispute.item.source {
                    self.replies.push((comment_id, dispute.argument.clone()));
                }
                self.withdraw(&dispute.item);
            }
        }
    }

    /// Every red and yellow finding with its status, then the open white ones.
    fn findings(&self) -> Vec<PacketFinding> {
        let mut rows: Vec<PacketFinding> = self
            .ledger
            .iter()
            .map(|(fingerprint, row)| {
                let disputed = self
                    .disputes
                    .iter()
                    .any(|d| &d.item.fingerprint == fingerprint);
                PacketFinding {
                    status: if disputed {
                        FindingStatus::Disputed
                    } else {
                        row.status
                    },
                    ..row.clone()
                }
            })
            .collect();
        rows.extend(self.last.whites.iter().map(|white| PacketFinding {
            id: white.id.clone(),
            tier: Tier::White,
            title: white.title.clone(),
            status: FindingStatus::Open,
        }));
        rows
    }

    /// Replies Approve posts: one per answered thread, and a disputed thread's argument.
    fn replies(&self) -> Vec<(u64, String)> {
        let disputed = self.disputes.iter().filter_map(|d| match d.item.source {
            Source::ReviewThread { comment_id } => Some((comment_id, d.argument.clone())),
            _ => None,
        });
        self.replies.iter().cloned().chain(disputed).collect()
    }

    fn stuck(&mut self, open: Vec<Item>, tracker: &Tracker) -> Converged {
        self.carry = open
            .iter()
            .filter(|i| !i.source.one_shot())
            .cloned()
            .collect();
        Converged::Stuck {
            open,
            attempts: tracker.attempts(),
        }
    }
}

/// The gates a round in `stage` runs.
fn gates(stage: Stage, planned: bool) -> Vec<Gate> {
    match stage {
        Stage::Tests => TEST_GATES.to_vec(),
        Stage::Review => GATES
            .into_iter()
            .filter(|gate| planned || !PLAN_GATES.contains(gate))
            .collect(),
    }
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore> Run<T, L, A, P> {
    /// Implement and Port: plan, then either implement the one unit, or start every unit of a
    /// larger plan as its own run and follow them.
    pub(crate) async fn implement(&mut self, brief: &Brief) -> Result<RunOutcome, BoxError> {
        if let Some(parent) = &brief.unit {
            return self.implement_unit(brief, parent.clone()).await;
        }
        let base = &brief.intake.workspace;
        let mut notes = brief.start.notes.clone();
        // Units that start while the rest of the plan set is still being revised.
        let mut early = Units::default();
        let mut revision = None;
        let (set, units) = loop {
            let planned = self
                .plan(
                    brief,
                    base,
                    notes.clone(),
                    revision.take(),
                    true,
                    Some(&mut early),
                )
                .await?;
            let packet = match planned {
                Planned::Accepted {
                    set,
                    units,
                    blocked: false,
                } => break (set, units),
                Planned::Ended(outcome) => return Ok(outcome),
                planned => self.planning_packet(brief, planned).await?,
            };
            match self.present(&packet).await? {
                Reply::Done(outcome) => return Ok(outcome),
                Reply::SendBack(back) => {
                    notes = Some(merge_notes(notes.as_deref(), &back, &packet));
                    revision = early.revision();
                }
            }
        };
        let titles: Vec<&str> = units.iter().map(|u| u.title.as_str()).collect();
        self.notify(
            Notice::PlanReady,
            json!({ "units": units.len(), "titles": titles }),
        )
        .await?;
        if units.len() > 1 || early.any_started() {
            return self.epic(brief, set, units, early).await;
        }
        let plan = units
            .into_iter()
            .next()
            .ok_or("an accepted plan set with no units")?
            .plan;
        let work = Work::new(base.clone(), Some(plan.uri), Vec::new()).in_set(set.uri, None);
        self.build(brief, work).await
    }

    /// One unit of an epic: its plan is already accepted, so the run starts at the tests.
    async fn implement_unit(
        &mut self,
        brief: &Brief,
        parent: ParentRef,
    ) -> Result<RunOutcome, BoxError> {
        remember_artifacts(
            &mut self.reported,
            &[parent.plan.clone(), parent.plan_set.clone()],
        );
        let work = Work::new(
            brief.intake.workspace.clone(),
            Some(parent.plan.uri.clone()),
            Vec::new(),
        )
        .in_set(parent.plan_set.uri.clone(), Some(parent.unit.clone()));
        self.build(brief, work).await
    }

    /// Writes the plan's tests, then converges and delivers.
    async fn build(&mut self, brief: &Brief, mut work: Work) -> Result<RunOutcome, BoxError> {
        let input = RoleInput::TestWriter {
            workspace: work.workspace.clone(),
            plan: work.plan.clone().unwrap_or_default(),
        };
        self.commit(&mut work, "build", "test-writer", &input)
            .await?;
        self.deliver(brief, work, Stage::Tests).await
    }

    /// Review (own): the owner's PR, with its review threads, its failing CI and the owner's
    /// notes as required work. Linked issues are context the agents read, not work items.
    pub(crate) async fn review_own(&mut self, brief: &Brief) -> Result<RunOutcome, BoxError> {
        let intake = &brief.intake;
        let mut pending: Vec<Item> = intake.threads.iter().map(Item::thread).collect();
        pending.extend(intake.failing_checks.iter().map(Item::ci));
        if let Some(notes) = brief
            .start
            .notes
            .as_deref()
            .filter(|n| !n.trim().is_empty())
        {
            pending.push(Item::owner("owner-0".into(), notes));
        }
        let work = Work::new(intake.workspace.clone(), None, pending);
        self.deliver(brief, work, Stage::Review).await
    }

    /// Runs a committing job and moves the head to its commit.
    async fn commit(
        &mut self,
        work: &mut Work,
        step: &str,
        role: &str,
        input: &RoleInput,
    ) -> Result<(), BoxError> {
        let job = self.job(step, role, Executor::Desktop, input)?;
        let result = self.run_job(job.clone()).await?;
        let report = output(&job, &result)?;
        if matches!(input, RoleInput::Implementer { .. }) {
            work.implementation = Some(report);
        }
        if let Some(commit) = result.measured.commit {
            work.workspace.head = commit;
        }
        Ok(())
    }

    /// Converges from `stage` to a packet, and goes back to fixing on each send-back.
    async fn deliver(
        &mut self,
        brief: &Brief,
        mut work: Work,
        mut stage: Stage,
    ) -> Result<RunOutcome, BoxError> {
        let mut resume = false;
        loop {
            let converged = self.converge(brief, &mut work, stage, resume).await?;
            if matches!(converged, Converged::Clean) && stage == Stage::Tests {
                work.tests_commit = Some(work.workspace.head.clone());
                let input = RoleInput::Implementer {
                    workspace: work.workspace.clone(),
                    plan: work.plan.clone().unwrap_or_default(),
                    port: brief.intake.port.clone(),
                };
                self.commit(&mut work, "build", "implementer", &input)
                    .await?;
                stage = Stage::Review;
                resume = false;
                continue;
            }
            let packet = self.change_packet(brief, &work, stage, converged).await?;
            match self.present(&packet).await? {
                Reply::Done(outcome) => return Ok(outcome),
                Reply::SendBack(back) => {
                    work.send_back(&back);
                    resume = true;
                }
            }
        }
    }

    /// Rounds until nothing is open, or the loop is stuck. `resume` starts at the fix step,
    /// with what the last packet left open.
    async fn converge(
        &mut self,
        brief: &Brief,
        work: &mut Work,
        stage: Stage,
        mut resume: bool,
    ) -> Result<Converged, BoxError> {
        let mut tracker = Tracker::default();
        loop {
            self.rounds += 1;
            let r = self.rounds;
            let open = if resume {
                resume = false;
                work.carried()
            } else {
                self.evaluate(brief, work, stage, r).await?;
                let mut open = work.open();
                if open.is_empty() && stage == Stage::Review {
                    self.final_round(work, r).await?;
                    open = work.open();
                }
                open
            };
            if open.is_empty() {
                return Ok(Converged::Clean);
            }
            let round = format!("round-{r}");
            let fingerprints: Vec<String> = open.iter().map(|i| i.fingerprint.clone()).collect();
            let angle = match tracker.observe(&round, &fingerprints) {
                Next::Continue => None,
                Next::Change(shift) => {
                    let stuck: Vec<&str> = open.iter().map(|i| i.title.as_str()).collect();
                    let angle = shift.angle(&tracker.attempts(), &stuck.join("; "));
                    self.event("stalled", Some(&round), json!({ "angle": angle }))
                        .await?;
                    if shift == Shift::Replan && !self.replan(brief, work, &angle).await? {
                        return Ok(work.stuck(open, &tracker));
                    }
                    Some(angle)
                }
                Next::Escalate => {
                    self.event("escalated", Some(&round), json!({ "open": open.len() }))
                        .await?;
                    return Ok(work.stuck(open, &tracker));
                }
            };
            self.fix(work, r, &open, angle, &mut tracker).await?;
        }
    }

    /// Re-plans around the stuck point. Returns whether the critics accepted a new plan. A unit
    /// of an epic re-plans alone: the planner revises only that unit.
    async fn replan(
        &mut self,
        brief: &Brief,
        work: &mut Work,
        angle: &Angle,
    ) -> Result<bool, BoxError> {
        let (notes, revision) = if let Some(plan) = work.plan_set.as_ref().or(work.plan.as_ref()) {
            let revision = Revision {
                plan: plan.clone(),
                critiques: Vec::new(),
                angle: Some(angle.clone()),
                unit: work.unit.clone(),
            };
            (brief.start.notes.clone(), Some(revision))
        } else {
            let angle = describe(angle);
            let notes = brief
                .start
                .notes
                .iter()
                .map(String::as_str)
                .chain([angle.as_str()]);
            (Some(notes.collect::<Vec<_>>().join("\n\n")), None)
        };
        let workspace = work.workspace.clone();
        match self
            .plan(brief, &workspace, notes, revision, false, None)
            .await?
        {
            Planned::Accepted {
                set,
                units,
                blocked: false,
            } => {
                let chosen = match &work.unit {
                    Some(id) => units.into_iter().find(|unit| &unit.id == id),
                    None if units.len() == 1 => units.into_iter().next(),
                    // A re-plan that splits a one-unit change can't be followed inside this run.
                    None => None,
                };
                let Some(unit) = chosen else {
                    return Ok(false);
                };
                work.plan = Some(unit.plan.uri);
                if work.plan_set.is_some() && work.unit.is_none() {
                    work.plan_set = Some(set.uri);
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Measures the head: the gates, and in review the lenses and the verifier.
    async fn evaluate(
        &mut self,
        brief: &Brief,
        work: &mut Work,
        stage: Stage,
        r: u32,
    ) -> Result<(), BoxError> {
        let step = format!("round-{r}");
        let workspace = work.workspace.clone();
        let input = RoleInput::Gates {
            workspace: workspace.clone(),
            plan: work.plan.clone(),
            tests_commit: match stage {
                Stage::Tests => Some(workspace.head.clone()),
                Stage::Review => work.tests_commit.clone(),
            },
            gates: gates(stage, work.plan.is_some()),
        };
        let mut jobs = vec![self.job(&step, "gates", Executor::Sandbox, &input)?];
        if stage == Stage::Review {
            jobs.extend(self.lens_jobs(brief, &step, work)?);
            if let Some(port) = &brief.intake.port {
                let input = RoleInput::PortValidator {
                    workspace: workspace.clone(),
                    port: port.clone(),
                    implementation: work.implementation.clone(),
                };
                jobs.push(self.job(&step, "port-validator", Executor::Desktop, &input)?);
            }
        }
        let results = self.run_jobs(&step, jobs.clone()).await?;
        let gates = output(&jobs[0], &results[0])?;
        let mut reports = Vec::new();
        let mut port = None;
        let mut verification = None;
        if stage == Stage::Review {
            for (job, result) in jobs.iter().zip(&results).skip(1).take(LENSES.len()) {
                reports.push(output(job, result)?);
            }
            if let (Some(job), Some(result)) = (jobs.get(4), results.get(4)) {
                port = Some(output(job, result)?);
            }
            verification = Some(self.verify(brief, &step, work, &reports).await?);
        }
        let evaluation = self
            .read(format!("{step}/digest"), move |store| async move {
                let report: GatesReport = read(&store, &gates).await?;
                let mut evaluation = Evaluation {
                    checks: gate_checks(&report),
                    gates: gate_items(&report, &gates),
                    ..Evaluation::default()
                };
                if let Some(uri) = verification {
                    let verdicts: Verification = read(&store, &uri).await?;
                    let mut lens_reports = Vec::new();
                    for uri in reports {
                        lens_reports.push((read::<LensReport, _>(&store, &uri).await?, uri));
                    }
                    let (open, whites) = kept_findings(&verdicts, &uri, &lens_reports);
                    evaluation.findings = open;
                    evaluation.whites = whites;
                    evaluation.verification = Some(uri);
                }
                if let Some(uri) = port {
                    let validation: PortValidation = read(&store, &uri).await?;
                    evaluation.findings.extend(port_items(&validation, &uri));
                    evaluation.risks = validation.sensitive_surface;
                }
                Ok(evaluation)
            })
            .await?;
        work.record(evaluation);
        Ok(())
    }

    /// The final round of a clean review round `r`: the final gates on the same head. Their
    /// failures become the round's open gate items, so the loop fixes them and reaches the final
    /// round again once everything else is clean.
    async fn final_round(&mut self, work: &mut Work, r: u32) -> Result<(), BoxError> {
        let step = format!("round-{r}-final");
        let input = RoleInput::Gates {
            workspace: work.workspace.clone(),
            plan: work.plan.clone(),
            tests_commit: work.tests_commit.clone(),
            gates: FINAL_GATES.to_vec(),
        };
        let job = self.job(&step, "gates", Executor::Sandbox, &input)?;
        let result = self.run_job(job.clone()).await?;
        let gates = output(&job, &result)?;
        let (checks, items) = self
            .read(format!("{step}/digest"), move |store| async move {
                let report: GatesReport = read(&store, &gates).await?;
                Ok((gate_checks(&report), gate_items(&report, &gates)))
            })
            .await?;
        work.record_final(checks, items);
        Ok(())
    }

    /// The three lens jobs for `step`.
    pub(crate) fn lens_jobs(
        &self,
        brief: &Brief,
        step: &str,
        work: &Work,
    ) -> Result<Vec<Job>, BoxError> {
        LENSES
            .iter()
            .map(|&lens| {
                let input = RoleInput::Lens {
                    lens,
                    workspace: work.workspace.clone(),
                    subject: brief.start.subject.clone(),
                    plan: work.plan.clone(),
                    previous: work.previous.clone(),
                };
                self.job(step, &lens_role(lens), Executor::Desktop, &input)
            })
            .collect()
    }

    /// Runs the verifier over `reports` and returns its verification.
    pub(crate) async fn verify(
        &mut self,
        brief: &Brief,
        step: &str,
        work: &Work,
        reports: &[String],
    ) -> Result<String, BoxError> {
        let input = RoleInput::Verifier {
            workspace: work.workspace.clone(),
            subject: brief.start.subject.clone(),
            plan: work.plan.clone(),
            reports: reports.to_vec(),
        };
        let job = self.job(step, "verifier", Executor::Desktop, &input)?;
        let result = self.run_job(job.clone()).await?;
        output(&job, &result)
    }

    /// Hands `open` to the fixer, records its answers, and settles its disputes.
    async fn fix(
        &mut self,
        work: &mut Work,
        r: u32,
        open: &[Item],
        angle: Option<Angle>,
        tracker: &mut Tracker,
    ) -> Result<(), BoxError> {
        let step = format!("fix-{r}");
        let input = RoleInput::Fixer {
            workspace: work.workspace.clone(),
            plan: work.plan.clone(),
            items: open.iter().map(Item::fix_item).collect(),
            angle,
        };
        let job = self.job(&step, "fixer", Executor::Desktop, &input)?;
        let result = self.run_job(job.clone()).await?;
        if let Some(commit) = &result.measured.commit {
            work.workspace.head.clone_from(commit);
        }
        let report = output(&job, &result)?;
        let uri = report.clone();
        let answers: Vec<(String, Answer)> = self
            .read(format!("{step}/digest"), move |store| async move {
                let report: FixReport = read(&store, &uri).await?;
                let answers = report.responses.into_iter().map(|response| {
                    let clip = |text: String| text.chars().take(ARGUMENT).collect::<String>();
                    let answer = match response.action {
                        FixAction::Fixed { test } => Answer::Fixed {
                            test,
                            reply: response.reply.map(clip),
                        },
                        FixAction::Disputed { argument, .. } => Answer::Disputed {
                            argument: clip(argument),
                        },
                        FixAction::Deferred { question } => Answer::Deferred {
                            question: clip(question),
                        },
                    };
                    (response.item, answer)
                });
                Ok(answers.collect())
            })
            .await?;
        work.previous.push(report.clone());
        let head: String = work.workspace.head.chars().take(12).collect();
        let mut arbitrated = Vec::new();
        for item in open {
            let Some((_, answer)) = answers.iter().find(|(id, _)| *id == item.id) else {
                continue;
            };
            if item.source.one_shot() {
                work.pending.retain(|pending| pending.id != item.id);
            }
            match answer {
                Answer::Fixed { test, reply } => {
                    tracker.answered([item.fingerprint.clone()]);
                    if let Source::ReviewThread { comment_id } = item.source {
                        let reply = reply
                            .clone()
                            .unwrap_or_else(|| format!("Fixed in {head}; `{test}` covers it."));
                        work.replies.push((comment_id, reply));
                    }
                }
                Answer::Deferred { question } => work.disputes.push(OwnerDispute {
                    item: item.clone(),
                    argument: question.clone(),
                    ruling: None,
                }),
                Answer::Disputed { argument } => match item.source.arbiter() {
                    Arbiter::Role(role) => arbitrated.push((item.clone(), role, argument.clone())),
                    Arbiter::Owner => work.disputes.push(OwnerDispute {
                        item: item.clone(),
                        argument: argument.clone(),
                        ruling: None,
                    }),
                    Arbiter::Checks => {}
                },
            }
        }
        self.arbitrate(work, r, &report, arbitrated).await
    }

    /// Each disputed item's arbiter rules on it, in parallel: withdrawn items are settled,
    /// upheld ones stay open, and unresolved ones go to the owner.
    async fn arbitrate(
        &mut self,
        work: &mut Work,
        r: u32,
        report: &str,
        disputes: Vec<(Item, String, String)>,
    ) -> Result<(), BoxError> {
        if disputes.is_empty() {
            return Ok(());
        }
        let jobs = disputes
            .iter()
            .enumerate()
            .map(|(k, (item, role, _))| {
                let input = RoleInput::Arbiter {
                    workspace: work.workspace.clone(),
                    item: item.fix_item(),
                    dispute: report.to_owned(),
                };
                let step = format!("dispute-{r}-{}", k + 1);
                self.job(&step, role, Executor::Desktop, &input)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let step = format!("disputes-{r}");
        let results = self.run_jobs(&step, jobs.clone()).await?;
        let uris = jobs
            .iter()
            .zip(&results)
            .map(|(job, result)| output(job, result))
            .collect::<Result<Vec<_>, _>>()?;
        let rulings: Vec<(RulingOutcome, String)> = self
            .read(format!("{step}/digest"), move |store| async move {
                let mut rulings = Vec::new();
                for uri in uris {
                    let ruling: Ruling = read(&store, &uri).await?;
                    let reason = ruling.reason.chars().take(ARGUMENT).collect();
                    rulings.push((ruling.outcome, reason));
                }
                Ok(rulings)
            })
            .await?;
        for ((item, _, argument), (outcome, reason)) in disputes.into_iter().zip(rulings) {
            match outcome {
                RulingOutcome::Withdrawn => work.withdraw(&item),
                RulingOutcome::Upheld => {}
                RulingOutcome::Unresolved => work.disputes.push(OwnerDispute {
                    item,
                    argument,
                    ruling: Some(reason),
                }),
            }
        }
        Ok(())
    }

    /// The packet for a change: ready, ready except for the owner's decisions, or stuck.
    async fn change_packet(
        &mut self,
        brief: &Brief,
        work: &Work,
        stage: Stage,
        converged: Converged,
    ) -> Result<Packet, BoxError> {
        let header = brief.header.clone();
        let intake = brief.intake.clone();
        let port_target = brief.start.port_target.clone();
        let unit = brief.unit.clone();
        let own_pr = brief.start.pipeline == Pipeline::ReviewOwn;
        let work = work.clone();
        self.packet(move |store| async move {
            let plan = match &work.plan {
                Some(uri) => Some(read::<Plan, _>(&store, uri).await?),
                None => None,
            };
            let issue_drafts = match &work.last.verification {
                Some(uri) => read::<Verification, _>(&store, uri).await?.issue_drafts,
                None => Vec::new(),
            };
            let mut needs_you: Vec<_> = work.disputes.iter().map(packet::dispute).collect();
            let risks = work.last.risks.iter().enumerate();
            needs_you.extend(risks.map(|(index, risk)| packet::risk(index + 1, risk)));
            let gaps = plan.iter().flat_map(|plan| &plan.parity_out_of_scope);
            needs_you.extend(
                gaps.enumerate()
                    .map(|(index, gap)| packet::parity(index + 1, gap)),
            );
            let stuck = match &converged {
                Converged::Stuck { open, attempts } => {
                    let titles: Vec<String> = open.iter().map(|item| item.title.clone()).collect();
                    needs_you.push(packet::stuck(&titles, attempts));
                    Some(open.len())
                }
                Converged::Clean => None,
            };
            let what = match stuck {
                Some(open) if stage == Stage::Tests => {
                    format!("the tests are stuck on {open} open items after every angle")
                }
                Some(open) => format!("stuck on {open} open items after every angle"),
                None => header.subject.title.clone(),
            };
            let (changes, mut on_approve) = if own_pr {
                own_actions(&header.subject, &intake, &work)
            } else {
                let unit = unit.as_ref();
                let changes = plan.as_ref().map(packet::plan_changes).unwrap_or_default();
                let actions = plan
                    .as_ref()
                    .map(|plan| {
                        pr_actions(
                            plan,
                            &header.subject,
                            &intake,
                            &work,
                            port_target.as_deref(),
                            unit,
                        )
                    })
                    .unwrap_or_default();
                (changes, actions)
            };
            on_approve.extend(
                issue_drafts
                    .iter()
                    .cloned()
                    .map(|issue| PublishAction::FileIssue { issue }),
            );
            if stage == Stage::Tests {
                on_approve.clear();
            }
            let details = Details {
                changes,
                checks: work.last.checks.clone(),
                findings: work.findings(),
                issue_drafts,
                review: None,
                diff_url: Some(format!(
                    "https://github.com/{}/compare/{}...{}",
                    intake.workspace.fork, intake.workspace.base, work.workspace.head
                )),
            };
            let verdict = change_verdict(stuck.is_some(), &needs_you);
            Ok(header.packet(verdict, &what, needs_you, details, on_approve))
        })
        .await
    }
}

fn push(intake: &Intake, head: &str) -> PublishAction {
    PublishAction::PushBranch {
        repo: intake.push.repo.clone(),
        branch: intake.push.branch.clone(),
        commit: head.to_owned(),
    }
}

/// What Approve publishes for a new PR: the branch, then the PR.
fn pr_actions(
    plan: &Plan,
    subject: &pipelines_protocol::packet::Subject,
    intake: &Intake,
    work: &Work,
    port_target: Option<&str>,
    unit: Option<&ParentRef>,
) -> Vec<PublishAction> {
    let title = unit.map_or_else(|| intake.title.clone(), |unit| unit.title.clone());
    let title = match port_target {
        Some(target) => format!("{title} ({target} port)"),
        None => title,
    };
    let owner = intake.push.repo.split('/').next().unwrap_or_default();
    vec![
        push(intake, &work.workspace.head),
        PublishAction::OpenPullRequest {
            repo: subject.repo.clone(),
            head: format!("{owner}:{}", intake.push.branch),
            base: intake.base_branch.clone(),
            title,
            body: packet::pr_body(
                plan,
                subject.number,
                port_target,
                unit.map(|unit| unit.unit.as_str()),
            ),
        },
    ]
}

/// What a review of the owner's PR changed, in at most three bullets, and what Approve
/// publishes: the new commits, then the thread replies.
fn own_actions(
    subject: &pipelines_protocol::packet::Subject,
    intake: &Intake,
    work: &Work,
) -> (Vec<String>, Vec<PublishAction>) {
    let head = &work.workspace.head;
    let pushes = *head != intake.workspace.head;
    let replies = work.replies();
    let fixed = work
        .ledger
        .iter()
        .filter(|(_, row)| row.status == FindingStatus::Fixed)
        .count();
    let mut changes = Vec::new();
    let mut actions = Vec::new();
    if fixed > 0 {
        changes.push(format!("Fixed {fixed} review findings"));
    }
    if !replies.is_empty() {
        changes.push(format!("Answers {} review threads", replies.len()));
    }
    if pushes {
        let short: String = head.chars().take(12).collect();
        changes.push(format!("Pushes {short} to the PR branch"));
        actions.push(push(intake, head));
    }
    actions.extend(
        replies
            .into_iter()
            .map(|(comment_id, body)| PublishAction::ReplyToThread {
                repo: subject.repo.clone(),
                number: subject.number,
                comment_id,
                body,
            }),
    );
    (changes, actions)
}
