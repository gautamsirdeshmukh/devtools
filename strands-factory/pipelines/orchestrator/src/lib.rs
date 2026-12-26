//! The pipelines orchestrator: deterministic control flow for multi-agent pipelines, on Lambda
//! durable functions.
//!
//! A pipeline is plain async Rust over a [`DurableContext`](aws_durable_execution_sdk::DurableContext).
//! Every unit of agent or check work goes through [`dispatch::dispatch`], which sends a
//! [`Job`](pipelines_protocol::job::Job) to its executor and suspends until the executor completes the job's callback.
//! Every fact a pipeline records goes through [`runlog::record`]. [`pipelines::run`] runs one
//! pipeline from its request to the owner's decision.

pub mod artifacts;
pub mod contract;
pub mod dispatch;
mod items;
pub mod owner;
mod packet;
pub mod pipelines;
mod progress;
pub mod publish;
mod run;
pub mod runlog;
pub mod transport;

pub use run::{RunOutcome, Services};
