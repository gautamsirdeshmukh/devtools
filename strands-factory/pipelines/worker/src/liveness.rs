//! The worker's liveness signal: a small object it rewrites on an interval.
//!
//! The desktop takes no inbound traffic and, once its sign-in expires, can't call AWS at all, so
//! it can't report its own outage. Instead it proves it is alive: every interval it writes
//! `workers/<id>/heartbeat.json` to the artifact bucket. A check on the AWS side treats a stale
//! object (or desktop jobs nobody claims) as the worker being offline and tells the owner.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;

use crate::aws::Store;
use crate::poller::{THROTTLES, pace};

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
    /// Writes the object once; `running` is how many jobs are running now, and `stopping` says
    /// the worker is shutting down on purpose (a restart), so the AWS-side check gives it a grace
    /// period before calling it offline.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub async fn beat(&self, running: usize, stopping: bool) -> Result<(), String> {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut body = serde_json::json!({ "worker": self.id, "at": at, "running": running });
        // How fast it runs, once the poller has started.
        let max = pace::MAX.load(Ordering::Relaxed);
        if max > 0 {
            body["concurrency"] = pace::LIMIT.load(Ordering::Relaxed).into();
            body["max_concurrency"] = max.into();
            body["throttles"] = THROTTLES.load(Ordering::Relaxed).into();
            body["backoffs"] = pace::BACKOFFS.load(Ordering::Relaxed).into();
            let last = pace::LAST_BACKOFF.load(Ordering::Relaxed);
            if last > 0 {
                body["last_backoff_at"] = last.into();
            }
        }
        if stopping {
            body["stopping"] = serde_json::Value::Bool(true);
        }
        self.store
            .put(&heartbeat_key(&self.id), body.to_string().into_bytes())
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// Beats until `shutdown` fires, then writes one last `stopping` beat. A failed write is
    /// logged and retried on the next beat: a missing heartbeat is exactly the signal the AWS side
    /// watches for.
    pub async fn run(self, running: impl Fn() -> usize + Send, shutdown: CancellationToken) {
        loop {
            if let Err(error) = self.beat(running(), false).await {
                tracing::warn!(%error, "heartbeat write failed");
            }
            tokio::select! {
                () = shutdown.cancelled() => break,
                () = tokio::time::sleep(self.interval) => {}
            }
        }
        if let Err(error) = self.beat(running(), true).await {
            tracing::warn!(%error, "stopping heartbeat write failed");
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
        heartbeat.beat(3, false).await?;
        let written = store.0.lock().map_err(|e| e.to_string())?.clone();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, "workers/desktop/heartbeat.json");
        let body: serde_json::Value =
            serde_json::from_slice(&written[0].1).map_err(|e| e.to_string())?;
        assert_eq!(body["worker"], "desktop");
        assert_eq!(body["running"], 3);
        assert!(body["at"].as_u64().is_some_and(|at| at > 0));
        assert!(body.get("stopping").is_none());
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
        let written = store.0.lock().map_err(|e| e.to_string())?.clone();
        assert!(written.len() >= 3, "{} beats", written.len());
        let stopping = |bytes: &[u8]| {
            serde_json::from_slice::<serde_json::Value>(bytes)
                .ok()
                .and_then(|body| body.get("stopping").and_then(serde_json::Value::as_bool))
        };
        let (last, earlier) = written.split_last().ok_or("no beats")?;
        assert_eq!(
            stopping(&last.1),
            Some(true),
            "the last beat announces the stop"
        );
        assert!(earlier.iter().all(|(_, b)| stopping(b).is_none()));
        Ok(())
    }
}
