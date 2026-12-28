//! The contract between the orchestrator and every executor.
//!
//! The orchestrator sends a [`JobEnvelope`]; the executor answers the envelope's callback with a
//! [`JobResult`]. Results carry references, never code or logs: a callback result is capped at
//! 1 MB, and the git commit is the artifact.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Where a job runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Executor {
    /// The cloud desktop worker, which runs the internal CLI agents. Reached through SQS.
    Desktop,
    /// The sandbox runtime, which runs intake and the deterministic checks on a fresh checkout.
    Sandbox,
    /// The publish function, the only holder of the owner's GitHub token. It publishes exactly
    /// an approved packet's actions.
    Publish,
}

/// The `AgentCore` session a job runs in: one per run and role, so a role's later jobs in the
/// same run resume its session. `AgentCore` requires at least 33 characters.
#[must_use]
pub fn runtime_session_id(run_id: &str, role: &str) -> String {
    format!("{:-<33}", format!("pipeline-{run_id}-{role}"))
}

/// How long a job may run, and how long it may go silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// The job fails as timed out after this many seconds.
    pub timeout_secs: u64,
    /// The job fails as lost when no heartbeat arrives for this many seconds.
    pub heartbeat_secs: u64,
}

impl Limits {
    /// Checks that both limits are positive and the heartbeat window is shorter than the timeout.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidLimits`] naming the violated rule.
    pub fn validate(self) -> Result<Self, InvalidLimits> {
        if self.timeout_secs == 0 || self.heartbeat_secs == 0 {
            return Err(InvalidLimits(
                "timeout_secs and heartbeat_secs must be positive",
            ));
        }
        if self.heartbeat_secs >= self.timeout_secs {
            return Err(InvalidLimits(
                "heartbeat_secs must be shorter than timeout_secs",
            ));
        }
        Ok(self)
    }
}

/// A [`Limits`] value that can never bound a job.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid job limits: {0}")]
pub struct InvalidLimits(&'static str);

/// One unit of work for one role.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// The pipeline run this job belongs to.
    pub run_id: String,
    /// The pipeline step, such as `plan` or `review-round-2`.
    pub step: String,
    /// The agent role or check suite, such as `planner` or `gates`.
    pub role: String,
    /// Where the job runs.
    pub executor: Executor,
    /// Role-specific input: references such as the repository, base and head commits, and
    /// artifact URIs.
    pub input: serde_json::Value,
    /// Time bounds for the job.
    pub limits: Limits,
}

impl Job {
    /// The durable operation name of this job, unique per step and role.
    #[must_use]
    pub fn operation_name(&self) -> String {
        format!("{}/{}", self.step, self.role)
    }
}

/// What an executor receives: the job and the callback it must complete.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobEnvelope {
    /// The job to run.
    #[serde(flatten)]
    pub job: Job,
    /// The durable callback the executor heartbeats and completes.
    pub callback_id: String,
}

/// What an executor reports when the job ends.
///
/// `measured` is filled in by the executor's own code (the wrapper around the agent), never by
/// the agent. `claim` is the agent's own account of what it did, kept as a claim.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobResult {
    /// Whether the executor completed the job.
    pub outcome: Outcome,
    /// Facts the executor's code measured.
    pub measured: Measured,
    /// The agent's summary, if the job ran an agent. Not evidence.
    #[serde(default)]
    pub claim: Option<String>,
    /// Out-of-band outputs: reports, logs, transcripts.
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
}

/// Whether the executor completed a job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    /// The job ran to its end. Whether its output is good enough is for the pipeline to judge.
    Completed,
    /// The job could not run to its end.
    Failed {
        /// Why, in the executor's words.
        reason: String,
    },
}

/// Facts an executor measured about a finished job.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measured {
    /// The commit the job ended on, if it produced or checked one.
    #[serde(default)]
    pub commit: Option<String>,
    /// The exit code of the agent or check process.
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// The model hop that actually ran, after any fallback.
    #[serde(default)]
    pub hop: Option<Hop>,
    /// The size of the change relative to the job's base commit.
    #[serde(default)]
    pub diff: Option<DiffStats>,
}

/// A model hop that ran a job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Hop {
    /// The full model id.
    pub model: String,
    /// Who paid for it.
    pub account: Account,
}

/// Which account pays for a model hop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Account {
    /// The CLI's own shared account.
    Shared,
    /// The owner's account.
    Byoa,
}

/// The size of a change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffStats {
    /// Files changed.
    pub files: u32,
    /// Lines added.
    pub insertions: u32,
    /// Lines removed.
    pub deletions: u32,
}

/// A stored output of a job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Artifact {
    /// What the artifact is, such as `plan.md` or `gates.json`.
    pub name: String,
    /// Where it is stored.
    pub uri: String,
    /// Its SHA-256, hex-encoded.
    pub sha256: String,
    /// Its size in bytes.
    pub bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> Job {
        Job {
            run_id: "run-1".into(),
            step: "plan".into(),
            role: "planner".into(),
            executor: Executor::Desktop,
            input: serde_json::json!({"repo": "strands-agents/harness-sdk"}),
            limits: Limits {
                timeout_secs: 3600,
                heartbeat_secs: 300,
            },
        }
    }

    #[test]
    fn session_ids_meet_the_agentcore_minimum_and_stay_stable() {
        let short = runtime_session_id("r", "x");
        assert_eq!(short.len(), 33);
        assert!(short.starts_with("pipeline-r-x"));
        assert_eq!(
            runtime_session_id("0193b1c2-7d4e-7a00-9f00-123456789abc", "planner"),
            "pipeline-0193b1c2-7d4e-7a00-9f00-123456789abc-planner"
        );
    }

    #[test]
    fn limits_reject_zero_and_inverted_windows() {
        assert!(
            Limits {
                timeout_secs: 0,
                heartbeat_secs: 1
            }
            .validate()
            .is_err()
        );
        assert!(
            Limits {
                timeout_secs: 60,
                heartbeat_secs: 0
            }
            .validate()
            .is_err()
        );
        assert!(
            Limits {
                timeout_secs: 60,
                heartbeat_secs: 60
            }
            .validate()
            .is_err()
        );
        assert_eq!(
            Limits {
                timeout_secs: 60,
                heartbeat_secs: 30
            }
            .validate(),
            Ok(Limits {
                timeout_secs: 60,
                heartbeat_secs: 30
            })
        );
    }

    #[test]
    fn envelope_flattens_the_job_next_to_the_callback() -> Result<(), serde_json::Error> {
        let envelope = JobEnvelope {
            job: job(),
            callback_id: "cb-1".into(),
        };
        let value = serde_json::to_value(&envelope)?;
        assert_eq!(
            value,
            serde_json::json!({
                "run_id": "run-1",
                "step": "plan",
                "role": "planner",
                "executor": "desktop",
                "input": {"repo": "strands-agents/harness-sdk"},
                "limits": {"timeout_secs": 3600, "heartbeat_secs": 300},
                "callback_id": "cb-1",
            })
        );
        assert_eq!(serde_json::from_value::<JobEnvelope>(value)?, envelope);
        Ok(())
    }

    #[test]
    fn result_parses_with_only_the_required_fields() -> Result<(), serde_json::Error> {
        let result: JobResult = serde_json::from_value(serde_json::json!({
            "outcome": {"status": "failed", "reason": "checkout failed"},
            "measured": {},
        }))?;
        assert_eq!(
            result,
            JobResult {
                outcome: Outcome::Failed {
                    reason: "checkout failed".into()
                },
                measured: Measured::default(),
                claim: None,
                artifacts: vec![],
            }
        );
        Ok(())
    }
}
