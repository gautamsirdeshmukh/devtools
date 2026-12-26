//! The pipelines orchestrator: deterministic control flow for multi-agent pipelines, on Lambda
//! durable functions.
//!
//! A pipeline is plain async Rust over a [`DurableContext`](aws_durable_execution_sdk::DurableContext).
//! Every unit of agent or check work goes through [`dispatch::dispatch`], which sends a
//! [`Job`](pipelines_protocol::job::Job) to its executor and suspends until the executor completes the job's callback.
//! Every fact a pipeline records goes through [`runlog::record`], and every packet waits for its
//! owner's decision in [`owner::await_owner`].

pub mod dispatch;
pub mod owner;
pub mod runlog;
pub mod transport;
