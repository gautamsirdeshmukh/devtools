//! `ask(role, message)`: one role of a run asking another.
//!
//! The asking agent's MCP server sends an [`AskRequest`] to its executor, which answers with an
//! [`AskAnswer`] and records the exchange as an [`AskExchange`] in the run record, at a sort key
//! at or above [`crate::EXECUTOR_SEQ_BASE`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A question to another role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AskRequest {
    /// The role asked.
    pub role: String,
    /// The question.
    pub message: String,
}

/// The answer to an [`AskRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AskAnswer {
    /// The role's answer.
    Answer(String),
    /// Why there is no answer.
    Error(String),
}

/// One recorded exchange.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AskExchange {
    /// The run.
    pub run_id: String,
    /// The asking job's step.
    pub step: String,
    /// The asking role.
    pub from: String,
    /// The role asked.
    pub to: String,
    /// The question.
    pub question: String,
    /// The answer.
    pub answer: AskAnswer,
    /// When it was asked, in microseconds since the epoch.
    pub asked_at_us: u64,
    /// When it was answered, in microseconds since the epoch.
    pub answered_at_us: u64,
}
