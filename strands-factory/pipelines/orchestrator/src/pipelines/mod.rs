//! The four pipelines.
//!
//! Every run starts with intake, which resolves the subject into the code and the work items
//! the run needs. Implement and Port plan first, write the plan's tests, implement, and review
//! and fix until clean; Review (own) reviews and fixes the owner's PR from its open threads and
//! CI failures; Review (others) reviews and drafts. Each ends with a packet for the owner, and
//! nothing is published until the owner approves it.

mod change;
mod plan;
mod review_others;

use aws_durable_execution_sdk::{BoxError, DurableContext};
use pipelines_protocol::inputs::{Pipeline, StartRun};
use pipelines_protocol::job::Executor;
use serde_json::json;

use crate::artifacts::{ArtifactStore, output, read};
use crate::contract::{Intake, IntakeInput, RunRequest, artifact};
use crate::packet::Header;
use crate::publish::Publisher;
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
pub async fn run<T: Transport, L: RunLog, A: ArtifactStore, P: Publisher>(
    ctx: DurableContext,
    services: Services<T, L, A, P>,
    request: RunRequest,
) -> Result<RunOutcome, BoxError> {
    let mut run = Run::new(ctx, services, request.start.run_id.clone());
    let outcome = run.pipeline(request).await;
    if let Err(error) = &outcome {
        run.event("failed", None, json!({ "error": error.to_string() }))
            .await?;
    }
    outcome
}

/// What every stage of a run reads: the request and what intake found.
pub(crate) struct Brief {
    /// The request.
    pub start: StartRun,
    /// For a port: the target language.
    pub port_target: Option<String>,
    /// What intake found.
    pub intake: Intake,
    /// What every packet shares.
    pub header: Header,
}

impl<T: Transport, L: RunLog, A: ArtifactStore, P: Publisher> Run<T, L, A, P> {
    async fn pipeline(&mut self, request: RunRequest) -> Result<RunOutcome, BoxError> {
        let RunRequest { start, port_target } = request;
        if start.pipeline == Pipeline::Port && port_target.is_none() {
            return Err("a port run needs port_target".into());
        }
        self.event(
            "started",
            None,
            json!({ "pipeline": start.pipeline, "subject": start.subject, "trigger": start.trigger }),
        )
        .await?;
        self.start().await?;
        let intake = self.intake(&start, port_target.as_deref()).await?;
        if start.pipeline == Pipeline::Port && intake.port.is_none() {
            return Err("intake resolved no port source".into());
        }
        let header = Header::new(
            &self.id,
            start.pipeline,
            &start.subject.repo,
            start.subject.number,
            &intake,
        );
        let brief = Brief {
            start,
            port_target,
            intake,
            header,
        };
        match brief.start.pipeline {
            Pipeline::Implement | Pipeline::Port => self.implement(&brief).await,
            Pipeline::ReviewOwn => self.review_own(&brief).await,
            Pipeline::ReviewOthers => self.review_others(&brief).await,
        }
    }

    async fn intake(
        &mut self,
        start: &StartRun,
        port_target: Option<&str>,
    ) -> Result<Intake, BoxError> {
        let input = IntakeInput {
            pipeline: start.pipeline,
            subject: start.subject.clone(),
            port_target: port_target.map(str::to_owned),
        };
        let job = self.job("intake", "intake", Executor::Sandbox, &input)?;
        let result = self.run_job(job).await?;
        let uri = output("intake/intake", &result, artifact::INTAKE)?;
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
