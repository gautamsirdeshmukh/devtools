//! Review (others): the lenses and the verifier review someone else's PR, the review-drafter
//! drafts one review from the verified findings, and Approve posts it. A send-back redrafts
//! with the owner's notes.

use aws_durable_execution_sdk::BoxError;
use pipelines_protocol::inputs::RoleInput;
use pipelines_protocol::job::{Executor, Job};
use pipelines_protocol::packet::{Details, PacketFinding, PublishAction, Verdict};
use pipelines_protocol::roles::{LensReport, ReviewDraft, Tier, Verification};

use super::change::Work;
use super::{Brief, merge_notes};
use crate::artifacts::{ArtifactStore, output, read};
use crate::contract::artifact;
use crate::items::kept_findings;
use crate::publish::Publisher;
use crate::run::{Reply, Run, RunOutcome, Watch};
use crate::runlog::RunLog;
use crate::transport::Transport;

impl<T: Transport, L: RunLog, A: ArtifactStore, P: Publisher> Run<T, L, A, P> {
    pub(crate) async fn review_others(&mut self, brief: &Brief) -> Result<RunOutcome, BoxError> {
        self.rounds += 1;
        let step = format!("round-{}", self.rounds);
        let work = Work::new(brief.intake.workspace.clone(), None, Vec::new());
        let jobs = self.lens_jobs(brief, &step, &work)?;
        let names: Vec<String> = jobs.iter().map(Job::operation_name).collect();
        let results = self.run_jobs(&step, jobs).await?;
        let reports = names
            .iter()
            .zip(&results)
            .map(|(name, result)| output(name, result, artifact::FINDINGS))
            .collect::<Result<Vec<_>, _>>()?;
        let verification = self.verify(&step, &work.workspace, &reports).await?;
        let mut notes = brief.start.notes.clone();
        let mut draft = 0;
        loop {
            draft += 1;
            let step = format!("review-draft-{draft}");
            let input = RoleInput::ReviewDrafter {
                workspace: work.workspace.clone(),
                subject: brief.start.subject.clone(),
                verification: verification.clone(),
                reports: reports.clone(),
                notes: notes.clone(),
            };
            let job = self.job(&step, "review-drafter", Executor::Harness, &input)?;
            let result = self.run_job(job).await?;
            let review = output(
                &format!("{step}/review-drafter"),
                &result,
                artifact::REVIEW_DRAFT,
            )?;
            let header = brief.header.clone();
            let verification = verification.clone();
            let reports = reports.clone();
            let packet = self
                .packet(move |store| async move {
                    let review: ReviewDraft = read(&store, &review).await?;
                    let verdicts: Verification = read(&store, &verification).await?;
                    let mut lens_reports = Vec::new();
                    for uri in reports {
                        lens_reports.push((read::<LensReport, _>(&store, &uri).await?, uri));
                    }
                    let (open, whites) = kept_findings(&verdicts, &verification, &lens_reports);
                    let count = |tier| open.iter().filter(|item| item.tier == Some(tier)).count();
                    let what = format!(
                        "{} with {} 🔴 and {} 🟡",
                        review.event.replace('_', " "),
                        count(Tier::Red),
                        count(Tier::Yellow)
                    );
                    let findings = open
                        .iter()
                        .chain(&whites)
                        .map(|item| PacketFinding {
                            id: item.id.clone(),
                            tier: item.tier.unwrap_or(Tier::White),
                            title: item.title.clone(),
                            status: "open".into(),
                        })
                        .collect();
                    let subject = &header.subject;
                    let mut on_approve = vec![PublishAction::PostReview {
                        repo: subject.repo.clone(),
                        number: subject.number,
                        review: review.clone(),
                    }];
                    on_approve.extend(
                        verdicts
                            .issue_drafts
                            .iter()
                            .cloned()
                            .map(|issue| PublishAction::FileIssue { issue }),
                    );
                    let details = Details {
                        findings,
                        issue_drafts: verdicts.issue_drafts,
                        review: Some(review),
                        ..Details::default()
                    };
                    Ok(header.packet(Verdict::ReviewReady, &what, Vec::new(), details, on_approve))
                })
                .await?;
            match self.present(&packet, Watch::Nothing).await? {
                Reply::Done(outcome) => return Ok(outcome),
                Reply::SendBack(back) => {
                    notes = Some(merge_notes(notes.as_deref(), &back, &packet));
                }
            }
        }
    }
}
