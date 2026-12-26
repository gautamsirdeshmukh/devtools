//! Pausing on failed credentials.
//!
//! When a CLI, SQS or STS reports that credentials failed, the gate closes: polling stops,
//! running jobs wait, and the owner gets exactly one notification for the outage. The gate
//! checks the credentials on an interval and reopens on its own once they work again.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::aws::{BoxFut, Identity};

/// Sends the owner a message.
pub trait Notifier: Send + Sync {
    /// Delivers `text`.
    fn notify<'a>(&'a self, text: &'a str) -> BoxFut<'a, Result<(), String>>;
}

/// A notifier that posts `{"text": …}` to a webhook URL, such as a Slack incoming webhook.
///
/// A webhook needs no AWS credentials, so it still works when those are what failed; an SNS
/// notifier could not deliver this alert.
#[derive(Clone, Debug)]
pub struct Webhook {
    /// The client.
    pub client: reqwest::Client,
    /// The URL, which is a secret.
    pub url: String,
}

impl Notifier for Webhook {
    fn notify<'a>(&'a self, text: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            self.client
                .post(&self.url)
                .json(&serde_json::json!({ "text": text }))
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| e.without_url().to_string())?;
            Ok(())
        })
    }
}

/// The credentials gate.
pub struct Gate {
    open: watch::Sender<bool>,
    identity: Arc<dyn Identity>,
    notifier: Arc<dyn Notifier>,
    recheck: Duration,
}

impl Gate {
    /// An open gate that rechecks `identity` every `recheck` while closed and tells the owner
    /// through `notifier`.
    #[must_use]
    pub fn new(
        identity: Arc<dyn Identity>,
        notifier: Arc<dyn Notifier>,
        recheck: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            open: watch::Sender::new(true),
            identity,
            notifier,
            recheck,
        })
    }

    /// Whether the gate is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        *self.open.borrow()
    }

    /// Closes the gate because credentials failed. Only the call that closes an open gate
    /// notifies the owner and starts rechecking.
    pub fn close(self: &Arc<Self>, reason: &str) {
        if !self
            .open
            .send_if_modified(|open| std::mem::replace(open, false))
        {
            return;
        }
        tracing::warn!(reason, "credentials failed; pausing");
        let gate = Arc::clone(self);
        let text = format!(
            "Pipelines worker paused: credentials failed ({reason}). Refresh the desktop's \
             credentials and it resumes on its own."
        );
        tokio::spawn(async move {
            let notify = async {
                for attempt in 0..3_u32 {
                    match gate.notifier.notify(&text).await {
                        Ok(()) => return,
                        Err(error) => tracing::error!(%error, attempt, "notification failed"),
                    }
                    tokio::time::sleep(gate.recheck).await;
                }
            };
            let recover = async {
                loop {
                    tokio::time::sleep(gate.recheck).await;
                    if gate.identity.check().await.is_ok() {
                        tracing::info!("credentials work again; resuming");
                        gate.open.send_replace(true);
                        return;
                    }
                }
            };
            tokio::join!(notify, recover);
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
    use crate::aws::AwsError;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// An identity whose credentials work when `healthy` is set.
    #[derive(Default)]
    pub struct FakeIdentity {
        pub healthy: AtomicBool,
    }

    impl Identity for FakeIdentity {
        fn check(&self) -> BoxFut<'_, Result<(), AwsError>> {
            Box::pin(async move {
                if self.healthy.load(Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err(AwsError::Credentials("expired".into()))
                }
            })
        }
    }

    /// Records every notification.
    #[derive(Default)]
    pub struct FakeNotifier {
        pub sent: Mutex<Vec<String>>,
    }

    impl Notifier for FakeNotifier {
        fn notify<'a>(&'a self, text: &'a str) -> BoxFut<'a, Result<(), String>> {
            Box::pin(async move {
                self.sent
                    .lock()
                    .map_err(|e| e.to_string())?
                    .push(text.to_owned());
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn closes_once_notifies_once_and_reopens_when_credentials_work() -> Result<(), String> {
        let identity = Arc::new(FakeIdentity::default());
        let notifier = Arc::new(FakeNotifier::default());
        let gate = Gate::new(
            identity.clone(),
            notifier.clone(),
            Duration::from_millis(20),
        );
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
        let sent = notifier.sent.lock().map_err(|e| e.to_string())?.clone();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].contains("ExpiredToken from SQS"));
        Ok(())
    }

    #[tokio::test]
    async fn a_later_outage_notifies_again() -> Result<(), String> {
        let identity = Arc::new(FakeIdentity::default());
        let notifier = Arc::new(FakeNotifier::default());
        let gate = Gate::new(
            identity.clone(),
            notifier.clone(),
            Duration::from_millis(10),
        );
        identity.healthy.store(true, Ordering::SeqCst);
        gate.close("first");
        tokio::time::timeout(Duration::from_secs(2), gate.opened())
            .await
            .map_err(|_| "never reopened")?;
        gate.close("second");
        tokio::time::timeout(Duration::from_secs(2), gate.opened())
            .await
            .map_err(|_| "never reopened")?;
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(notifier.sent.lock().map_err(|e| e.to_string())?.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn the_webhook_posts_the_text() -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/hook", listener.local_addr()?);
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await?;
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !String::from_utf8_lossy(&request).contains("paused") {
                let read = socket.read(&mut buffer).await?;
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")
                .await?;
            std::io::Result::Ok(String::from_utf8_lossy(&request).into_owned())
        });
        let webhook = Webhook {
            client: reqwest::Client::new(),
            url,
        };
        webhook.notify("worker paused").await?;
        let request = server.await??;
        assert!(request.starts_with("POST /hook"), "{request}");
        assert!(request.contains(r#"{"text":"worker paused"}"#), "{request}");
        Ok(())
    }
}
