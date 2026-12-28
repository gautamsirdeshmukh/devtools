//! Pausing on failed credentials.
//!
//! When a CLI, SQS or STS reports that credentials failed, the gate closes: polling stops and
//! running jobs wait. The gate checks the credentials on an interval and reopens on its own once
//! they work again. The owner isn't told from here: with its credentials gone the desktop can't
//! reach AWS, so the Pipelines stack notices the worker's heartbeat going stale and tells the
//! owner instead (see [`crate::liveness`]).

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::aws::Identity;

/// The credentials gate.
pub struct Gate {
    open: watch::Sender<bool>,
    identity: Arc<dyn Identity>,
    recheck: Duration,
}

impl Gate {
    /// An open gate that rechecks `identity` every `recheck` while closed.
    #[must_use]
    pub fn new(identity: Arc<dyn Identity>, recheck: Duration) -> Arc<Self> {
        Arc::new(Self {
            open: watch::Sender::new(true),
            identity,
            recheck,
        })
    }

    /// Whether the gate is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        *self.open.borrow()
    }

    /// Closes the gate because credentials failed. Only the call that closes an open gate starts
    /// rechecking.
    pub fn close(self: &Arc<Self>, reason: &str) {
        if !self
            .open
            .send_if_modified(|open| std::mem::replace(open, false))
        {
            return;
        }
        tracing::warn!(reason, "credentials failed; pausing");
        let gate = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(gate.recheck).await;
                if gate.identity.check().await.is_ok() {
                    tracing::info!("credentials work again; resuming");
                    gate.open.send_replace(true);
                    return;
                }
            }
        });
    }

    /// Waits until the gate is open.
    pub async fn opened(&self) {
        let mut open = self.open.subscribe();
        // The sender lives as long as `self`, so waiting can't fail.
        let _ = open.wait_for(|open| *open).await;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::aws::{AwsError, BoxFut};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// An identity whose credentials work when `healthy` is set; counts its checks.
    #[derive(Default)]
    pub struct FakeIdentity {
        pub healthy: AtomicBool,
        pub checks: AtomicUsize,
    }

    impl Identity for FakeIdentity {
        fn check(&self) -> BoxFut<'_, Result<(), AwsError>> {
            Box::pin(async move {
                self.checks.fetch_add(1, Ordering::SeqCst);
                if self.healthy.load(Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err(AwsError::Credentials("expired".into()))
                }
            })
        }
    }

    #[tokio::test]
    async fn closes_once_and_reopens_when_credentials_work() -> Result<(), String> {
        let identity = Arc::new(FakeIdentity::default());
        let gate = Gate::new(identity.clone(), Duration::from_millis(20));
        assert!(gate.is_open());
        gate.close("ExpiredToken from SQS");
        gate.close("claude: security token expired");
        assert!(!gate.is_open());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!gate.is_open(), "reopened while credentials still fail");
        identity.healthy.store(true, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(2), gate.opened())
            .await
            .map_err(|_| "the gate never reopened")?;
        // One recheck loop, not one per close: the second close found the gate already shut.
        let checks = identity.checks.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            identity.checks.load(Ordering::SeqCst),
            checks,
            "a recheck loop outlived it"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_later_outage_closes_it_again() -> Result<(), String> {
        let identity = Arc::new(FakeIdentity::default());
        let gate = Gate::new(identity.clone(), Duration::from_millis(10));
        identity.healthy.store(true, Ordering::SeqCst);
        gate.close("first");
        tokio::time::timeout(Duration::from_secs(2), gate.opened())
            .await
            .map_err(|_| "never reopened")?;
        gate.close("second");
        assert!(!gate.is_open());
        tokio::time::timeout(Duration::from_secs(2), gate.opened())
            .await
            .map_err(|_| "never reopened")?;
        Ok(())
    }
}
