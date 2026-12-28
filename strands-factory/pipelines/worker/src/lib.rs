//! The pipelines desktop worker.
//!
//! The cloud desktop takes no inbound traffic, so the orchestrator puts desktop jobs on an SQS
//! queue that this worker long-polls ([`poller`]). Each job runs one role's CLI agent
//! ([`job`]) through the role's fallback chain ([`chain`]) under supervision ([`process`]),
//! heartbeating and completing the job's durable callback. Agents reach other roles through
//! the `ask` MCP tool ([`ask`]).

pub mod agent;
pub mod agents;
pub mod ask;
pub mod aws;
pub mod chain;
pub mod cli;
pub mod config;
pub mod credentials;
pub mod gate;
pub mod git;
pub mod job;
pub mod liveness;
pub mod output;
pub mod poller;
pub mod process;
