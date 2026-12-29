//! The four pipelines.
//!
//! Every run starts with intake, which resolves the subject into the code and the work items
//! the run needs. Implement and Port plan first, write the plan's tests, implement, and review
//! and fix until clean; Review (own) reviews and fixes the owner's PR from its open threads and
//! CI failures; Review (others) reviews and drafts. Each ends with a packet for the owner, and
//! nothing is published until the owner approves it.

mod change;
mod epic;
mod plan;
mod questions;
mod review_others;

use aws_durable_execution_sdk::{BoxError, DurableContext};
use pipelines_protocol::inputs::{ParentRef, Pipeline, RoleInput, StartRun};
use pipelines_protocol::job::Executor;
use pipelines_protocol::roles::Intake;
use serde_json::json;

use crate::artifacts::{ArtifactStore, output, read};
use crate::owner::PacketStore;
use crate::packet::Header;
use crate::run::{Run, RunOutcome, SendBack, Services};
use crate::runlog::RunLog;
use crate::transport::Transport;

/// Runs the pipeline `request` names to its end.
///
/// A failure that ends the run early, such as a job its executor could not run, is recorded as
/// a `failed` run event before the execution fails with it.
///
/// # Errors
///
/// Returns the error that ended the run.
pub async fn run<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore>(
    ctx: DurableContext,
    services: Services<T, L, A, P>,
    request: StartRun,
) -> Result<RunOutcome, BoxError> {
    let parent = request.parent.clone();
    let mut run = Run::new(ctx, services, request.run_id.clone());
    run.unit = parent.is_some();
    let outcome = run.pipeline(request).await;
    if let Err(error) = &outcome {
        // The alternate form carries a failed step's own error, not only "step failed".
        run.event("failed", None, json!({ "error": format!("{error:#}") }))
            .await?;
    }
    if let Some(parent) = parent {
        run.report_to_epic(&parent, &outcome).await?;
    }
    outcome
}

/// What every stage of a run reads: the request and what intake found.
pub(crate) struct Brief {
    /// The request.
    pub start: StartRun,
    /// What intake found.
    pub intake: Intake,
    /// What every packet shares.
    pub header: Header,
    /// For a unit of an epic: its link to the epic.
    pub unit: Option<ParentRef>,
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: PacketStore> Run<T, L, A, P> {
    async fn pipeline(&mut self, start: StartRun) -> Result<RunOutcome, BoxError> {
        if start.pipeline == Pipeline::Port && start.port_target.is_none() {
            return Err("a port run needs port_target".into());
        }
        self.resume().await?;
        self.event(
            "started",
            None,
            json!({ "pipeline": start.pipeline, "subject": start.subject, "trigger": start.trigger }),
        )
        .await?;
        self.start().await?;
        let intake = self.intake(&start).await?;
        if start.pipeline == Pipeline::Port && intake.port.is_none() {
            return Err("intake resolved no port source".into());
        }
        let mut header = Header::new(
            &self.id,
            start.pipeline,
            &start.subject.repo,
            start.subject.number,
            &intake,
        );
        header.thread = start.parent.as_ref().map(|parent| parent.run_id.clone());
        self.push = Some(intake.push.clone());
        let unit = start.parent.clone();
        let brief = Brief {
            start,
            intake,
            header,
            unit,
        };
        match brief.start.pipeline {
            Pipeline::Implement | Pipeline::Port => self.implement(&brief).await,
            Pipeline::ReviewOwn => self.review_own(&brief).await,
            Pipeline::ReviewOthers => self.review_others(&brief).await,
        }
    }

    async fn intake(&mut self, start: &StartRun) -> Result<Intake, BoxError> {
        let input = RoleInput::Intake {
            pipeline: start.pipeline,
            subject: start.subject.clone(),
            port_target: start.port_target.clone(),
            start_from: start
                .parent
                .as_ref()
                .map(|parent| parent.start_from.clone())
                .unwrap_or_default(),
        };
        let job = self.job("intake", "intake", Executor::Sandbox, &input)?;
        let result = self.run_job(job.clone()).await?;
        let uri = output(&job, &result)?;
        self.read("intake/digest".into(), move |store| async move {
            read(&store, &uri).await
        })
        .await
    }
}

/// The owner's notes so far, followed by the notes and choices of a send-back. The owner's
/// latest word comes last.
pub(crate) fn merge_notes(
    notes: Option<&str>,
    back: &SendBack,
    packet: &pipelines_protocol::packet::Packet,
) -> String {
    let mut merged: Vec<String> = notes.map(str::to_owned).into_iter().collect();
    if !back.notes.trim().is_empty() {
        merged.push(back.notes.trim().to_owned());
    }
    for choice in &back.choices {
        if let Some(item) = packet.needs_you.iter().find(|item| item.id == choice.id) {
            merged.push(format!("{}: {}", item.summary, choice.choice));
        }
    }
    merged.join("\n\n")
}
