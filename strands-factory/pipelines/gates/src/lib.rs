//! The pipelines gates runner: the deterministic checks that decide whether a change is good
//! enough. No agent writes its report.
//!
//! [`config`] describes a repository's packages and the commands each gate runs. The runner checks
//! out the job's commits ([`git`]), runs commands in a [`exec::Sandbox`], reads their
//! [`results`] and [`coverage`], and [`gates`] turns them into a
//! [`GatesReport`](pipelines_protocol::gates::GatesReport).

pub mod config;
pub mod coverage;
pub mod exec;
pub mod gates;
pub mod git;
pub mod intake;
pub mod manifests;
pub mod quality;
pub mod remote;
pub mod results;
pub mod runner;
pub mod selection;
pub mod service;
pub mod syntax;
pub mod workspace;
