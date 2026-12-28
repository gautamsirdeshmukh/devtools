//! The worker's liveness signal: a small object it rewrites on an interval.
//!
//! The desktop takes no inbound traffic and, once its sign-in expires, can't call AWS at all, so
//! it can't report its own outage. Instead it proves it is alive: every interval it writes
//! `workers/<id>/heartbeat.json` to the artifact bucket. A check on the AWS side treats a stale
//! object (or desktop jobs nobody claims) as the worker being offline and tells the owner.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;

use crate::aws::Store;

/// The heartbeat object's key for the worker `id`.
#[must_use]
pub fn heartbeat_key(id: &str) -> String {
    format!("workers/{id}/heartbeat.json")
}

/// Rewrites the heartbeat object every `interval`.
pub struct Heartbeat {
    /// Where the object is written.
    pub store: Arc<dyn Store>,
    /// The worker's id, which names the object.
    pub id: String,
    /// How often it is rewritten.
    pub interval: Duration,
}

impl Heartbeat {
    /// Writes the object once; `running` is how many jobs are running now.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub async fn beat(&self, running: usize) -> Result<(), String> {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let body = serde_json::json!({ "worker": self.id, "at": at, "running": running });
        self.store
            .put(&heartbeat_key(&self.id), body.to_string().into_bytes())
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// Beats until `shutdown` fires. A failed write is logged and retried on the next beat: a
    /// missing heartbeat is exactly the signal the AWS side watches for.
    pub async fn run(self, running: impl Fn() -> usize + Send, shutdown: CancellationToken) {
        loop {
            if let Err(error) = self.beat(running()).await {
                tracing::warn!(%error, "heartbeat write failed");
            }
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = tokio::time::sleep(self.interval) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aws::{AwsError, BoxFut};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, Vec<u8>)>>);

    impl Store for Recorder {
        fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> BoxFut<'a, Result<String, AwsError>> {
            Box::pin(async move {
                self.0
                    .lock()
                    .map_err(|e| AwsError::Other(e.to_string()))?
                    .push((key.to_owned(), bytes));
                Ok(format!("s3://bucket/{key}"))
            })
        }

        fn get<'a>(&'a self, _uri: &'a str) -> BoxFut<'a, Result<Vec<u8>, AwsError>> {
            Box::pin(async { Err(AwsError::Other("unused".into())) })
        }
    }

    #[tokio::test]
    async fn a_beat_writes_the_workers_heartbeat_object() -> Result<(), String> {
        let store = Arc::new(Recorder::default());
        let heartbeat = Heartbeat {
            store: Arc::clone(&store) as Arc<dyn Store>,
            id: "desktop".into(),
            interval: Duration::from_secs(60),
        };
        heartbeat.beat(3).await?;
        let written = store.0.lock().map_err(|e| e.to_string())?.clone();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, "workers/desktop/heartbeat.json");
        let body: serde_json::Value =
            serde_json::from_slice(&written[0].1).map_err(|e| e.to_string())?;
        assert_eq!(body["worker"], "desktop");
        assert_eq!(body["running"], 3);
        assert!(body["at"].as_u64().is_some_and(|at| at > 0));
        Ok(())
    }

    #[tokio::test]
    async fn run_beats_until_shutdown() -> Result<(), String> {
        let store = Arc::new(Recorder::default());
        let heartbeat = Heartbeat {
            store: Arc::clone(&store) as Arc<dyn Store>,
            id: "desktop".into(),
            interval: Duration::from_millis(10),
        };
        let shutdown = CancellationToken::new();
        let stop = shutdown.clone();
        let task = tokio::spawn(heartbeat.run(|| 0, shutdown));
        tokio::time::sleep(Duration::from_millis(55)).await;
        stop.cancel();
        task.await.map_err(|e| e.to_string())?;
        let beats = store.0.lock().map_err(|e| e.to_string())?.len();
        assert!(beats >= 3, "{beats} beats");
        Ok(())
    }
}
