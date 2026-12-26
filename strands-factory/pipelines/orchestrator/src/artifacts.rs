//! Reading the structured outputs executors store as artifacts.
//!
//! A job's callback result carries only references. The orchestrator reads the output a role
//! wrote (a plan, a critique, a gates report) inside a durable step and keeps a small digest of
//! it, so a replay never reads the artifact again and no checkpoint holds the whole output.

use std::future::Future;

use aws_durable_execution_sdk::BoxError;
use pipelines_protocol::job::JobResult;
use serde::de::DeserializeOwned;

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

/// The URI of the artifact named `name` that the job `job` returned.
///
/// # Errors
///
/// Returns an error naming the job when it returned no such artifact.
pub fn output(job: &str, result: &JobResult, name: &str) -> Result<String, BoxError> {
    result
        .artifacts
        .iter()
        .find(|artifact| artifact.name == name)
        .map(|artifact| artifact.uri.clone())
        .ok_or_else(|| format!("job {job} returned no {name}").into())
}
