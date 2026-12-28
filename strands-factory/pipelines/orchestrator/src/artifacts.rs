//! Reading the structured outputs executors store as artifacts.
//!
//! A job's callback result carries only references. The orchestrator reads the output a role
//! wrote (a plan, a critique, a gates report) inside a durable step and keeps a small digest of
//! it, so a replay never reads the artifact again and no checkpoint holds the whole output.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::future::Future;
use std::sync::Arc;

use aws_durable_execution_sdk::BoxError;
use pipelines_protocol::inputs::RoleInput;
use pipelines_protocol::job::{Artifact, Job, JobResult};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

/// Reads stored artifacts by URI.
pub trait ArtifactStore: Clone + Send + Sync + 'static {
    /// The bytes stored at `uri`.
    fn get(&self, uri: &str) -> impl Future<Output = Result<Vec<u8>, BoxError>> + Send;
}

/// Reads `s3://bucket/key` artifacts.
#[derive(Clone, Debug)]
pub struct S3ArtifactStore {
    client: aws_sdk_s3::Client,
}

impl S3ArtifactStore {
    /// A store that reads with `client`.
    #[must_use]
    pub fn new(client: aws_sdk_s3::Client) -> Self {
        Self { client }
    }
}

impl ArtifactStore for S3ArtifactStore {
    async fn get(&self, uri: &str) -> Result<Vec<u8>, BoxError> {
        let (bucket, key) = uri
            .strip_prefix("s3://")
            .and_then(|path| path.split_once('/'))
            .ok_or_else(|| format!("{uri} is not an s3://bucket/key URI"))?;
        let object = self
            .client
            .get_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await?;
        Ok(object.body.collect().await?.into_bytes().to_vec())
    }
}

/// What an executor reported about each artifact it stored: its SHA-256 and size, by URI.
pub type Reported = BTreeMap<String, (String, u64)>;

/// Records every artifact `result` reports, so later reads can be checked against it.
pub fn remember(reported: &mut Reported, result: &JobResult) {
    remember_artifacts(reported, &result.artifacts);
}

/// Records `artifacts`, reported by a job of another run, such as a unit's plan its epic
/// accepted, so this run checks its reads of them too.
pub fn remember_artifacts(reported: &mut Reported, artifacts: &[Artifact]) {
    for Artifact {
        uri, sha256, bytes, ..
    } in artifacts
    {
        reported.insert(uri.clone(), (sha256.to_ascii_lowercase(), *bytes));
    }
}

/// A store that refuses an artifact whose bytes differ from what its executor reported.
///
/// An executor reports each artifact's SHA-256 and size when it completes its job. Code that runs
/// later with write access to the bucket (the code under test in the checks runtime) must not be
/// able to change what the orchestrator branches on, so every read of a reported URI is checked.
/// URIs no job reported are read unchecked.
#[derive(Clone, Debug)]
pub struct Verified<A> {
    inner: A,
    reported: Arc<Reported>,
}

impl<A> Verified<A> {
    /// `inner`, checked against `reported`.
    #[must_use]
    pub fn new(inner: A, reported: Arc<Reported>) -> Self {
        Self { inner, reported }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

impl<A: ArtifactStore> ArtifactStore for Verified<A> {
    async fn get(&self, uri: &str) -> Result<Vec<u8>, BoxError> {
        let bytes = self.inner.get(uri).await?;
        if let Some((sha256, size)) = self.reported.get(uri) {
            let actual = sha256_hex(&bytes);
            if &actual != sha256 || bytes.len() as u64 != *size {
                return Err(format!(
                    "{uri} changed after its job reported it: expected sha256 {sha256} \
                     ({size} bytes), read {actual} ({} bytes)",
                    bytes.len()
                )
                .into());
            }
        }
        Ok(bytes)
    }
}

/// Reads the artifact at `uri` and parses it as JSON.
///
/// # Errors
///
/// Returns the store's error, or the parse error when the artifact isn't a `T`.
pub async fn read<T: DeserializeOwned, A: ArtifactStore>(
    store: &A,
    uri: &str,
) -> Result<T, BoxError> {
    let bytes = store.get(uri).await?;
    serde_json::from_slice(&bytes).map_err(|error| format!("{uri}: {error}").into())
}

/// The URI of the structured output `job` returned, by the name its role input gives it
/// ([`RoleInput::output`]).
///
/// # Errors
///
/// Returns an error naming the job when its input names no output or it returned none.
pub fn output(job: &Job, result: &JobResult) -> Result<String, BoxError> {
    let name = serde_json::from_value::<RoleInput>(job.input.clone())?
        .output()
        .ok_or_else(|| format!("job {} writes no output", job.operation_name()))?;
    result
        .artifacts
        .iter()
        .find(|artifact| artifact.name == name)
        .map(|artifact| artifact.uri.clone())
        .ok_or_else(|| format!("job {} returned no {name}", job.operation_name()).into())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<HashMap<String, Vec<u8>>>>);

    impl ArtifactStore for Memory {
        async fn get(&self, uri: &str) -> Result<Vec<u8>, BoxError> {
            self.0
                .lock()
                .map_err(|_| "poisoned")?
                .get(uri)
                .cloned()
                .ok_or_else(|| format!("{uri} not found").into())
        }
    }

    fn store(entries: &[(&str, &[u8])]) -> Memory {
        let memory = Memory::default();
        if let Ok(mut map) = memory.0.lock() {
            for (uri, bytes) in entries {
                map.insert((*uri).to_owned(), bytes.to_vec());
            }
        }
        memory
    }

    fn reported(uri: &str, bytes: &[u8]) -> Arc<Reported> {
        Arc::new(Reported::from([(
            uri.to_owned(),
            (sha256_hex(bytes), bytes.len() as u64),
        )]))
    }

    #[tokio::test]
    async fn a_reported_artifact_reads_when_its_bytes_match() -> Result<(), BoxError> {
        let verified = Verified::new(store(&[("s3://b/k", b"{}")]), reported("s3://b/k", b"{}"));
        assert_eq!(verified.get("s3://b/k").await?, b"{}");
        Ok(())
    }

    #[tokio::test]
    async fn a_reported_artifact_whose_bytes_changed_is_refused() {
        let verified = Verified::new(
            store(&[("s3://b/k", b"{\"tampered\":1}")]),
            reported("s3://b/k", b"{}"),
        );
        let error = verified.get("s3://b/k").await.err().map(|e| e.to_string());
        assert!(
            error
                .as_deref()
                .is_some_and(|e| e.contains("changed after its job reported it")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn an_unreported_uri_is_read_unchecked() -> Result<(), BoxError> {
        let verified = Verified::new(
            store(&[("s3://b/other", b"x")]),
            reported("s3://b/k", b"{}"),
        );
        assert_eq!(verified.get("s3://b/other").await?, b"x");
        Ok(())
    }

    #[test]
    fn remember_lowercases_reported_digests() {
        let mut map = Reported::new();
        let result = JobResult {
            outcome: pipelines_protocol::job::Outcome::Completed,
            measured: pipelines_protocol::job::Measured::default(),
            claim: None,
            artifacts: vec![Artifact {
                name: "gates.json".into(),
                uri: "s3://b/gates.json".into(),
                sha256: "AB".repeat(32),
                bytes: 3,
            }],
        };
        remember(&mut map, &result);
        assert_eq!(map["s3://b/gates.json"], ("ab".repeat(32), 3));
    }
}
