//! AWS credentials that recover once the desktop signs in again.
//!
//! The desktop's profile gets its source credentials from a `credential_process` that stops working
//! when the sign-in expires. A provider chain built once at startup can keep those expired source
//! credentials and go on failing after the owner signs in again, so the worker would stay paused
//! until restarted. [`Fresh`] builds a new chain for every resolution instead. The SDK's identity
//! cache still holds working credentials until they near expiry, so a chain is built about once an
//! hour, or on the next call after a failure.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use aws_config::default_provider::credentials::DefaultCredentialsChain;
use aws_credential_types::provider::{ProvideCredentials, SharedCredentialsProvider, future};

/// Builds a fresh credentials provider.
pub type Build =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = SharedCredentialsProvider> + Send>> + Send + Sync>;

/// A credentials provider that resolves through a freshly built provider every time.
#[derive(Clone)]
pub struct Fresh {
    build: Build,
}

impl Fresh {
    /// A provider that resolves through whatever `build` returns, rebuilt on every call.
    #[must_use]
    pub fn new(build: Build) -> Self {
        Self { build }
    }

    /// The default chain in `region`, reading `profile` when given (as `aws_config` would).
    #[must_use]
    pub fn default_chain(region: String, profile: Option<String>) -> Self {
        Self::new(Arc::new(move || {
            let region = region.clone();
            let profile = profile.clone();
            Box::pin(async move {
                let mut builder =
                    DefaultCredentialsChain::builder().region(aws_config::Region::new(region));
                if let Some(profile) = &profile {
                    builder = builder.profile_name(profile);
                }
                SharedCredentialsProvider::new(builder.build().await)
            })
        }))
    }
}

impl fmt::Debug for Fresh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fresh").finish_non_exhaustive()
    }
}

impl ProvideCredentials for Fresh {
    fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
    where
        Self: 'a,
    {
        future::ProvideCredentials::new(async move {
            let provider = (self.build)().await;
            provider.provide_credentials().await
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use aws_credential_types::Credentials;
    use aws_credential_types::provider::error::CredentialsError;

    use super::*;

    /// A provider that works only once the shared sign-in flag is set, as `credential_process`
    /// does after the desktop signs in again.
    #[derive(Debug)]
    struct SignIn(Arc<AtomicBool>);

    impl ProvideCredentials for SignIn {
        fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
        where
            Self: 'a,
        {
            let signed_in = self.0.load(Ordering::SeqCst);
            future::ProvideCredentials::ready(if signed_in {
                Ok(Credentials::for_tests())
            } else {
                Err(CredentialsError::provider_error("ExpiredToken"))
            })
        }
    }

    /// A chain that, once built, keeps the sign-in state it saw at build time: the way a chain
    /// built at startup held on to expired source credentials.
    #[derive(Debug)]
    struct Frozen(bool);

    impl ProvideCredentials for Frozen {
        fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
        where
            Self: 'a,
        {
            future::ProvideCredentials::ready(if self.0 {
                Ok(Credentials::for_tests())
            } else {
                Err(CredentialsError::provider_error("ExpiredToken"))
            })
        }
    }

    fn counting(signed_in: &Arc<AtomicBool>, builds: &Arc<AtomicUsize>, frozen: bool) -> Fresh {
        let signed_in = Arc::clone(signed_in);
        let builds = Arc::clone(builds);
        Fresh::new(Arc::new(move || {
            builds.fetch_add(1, Ordering::SeqCst);
            let now = signed_in.load(Ordering::SeqCst);
            let provider = if frozen {
                SharedCredentialsProvider::new(Frozen(now))
            } else {
                SharedCredentialsProvider::new(SignIn(Arc::clone(&signed_in)))
            };
            Box::pin(async move { provider })
        }))
    }

    #[tokio::test]
    async fn credentials_work_again_after_sign_in_without_a_restart() {
        let signed_in = Arc::new(AtomicBool::new(false));
        let builds = Arc::new(AtomicUsize::new(0));
        // Even a chain that freezes its sign-in state at build time recovers, because each call
        // builds a new one.
        let fresh = counting(&signed_in, &builds, true);

        assert!(fresh.provide_credentials().await.is_err());
        assert!(fresh.provide_credentials().await.is_err());
        signed_in.store(true, Ordering::SeqCst);
        assert!(fresh.provide_credentials().await.is_ok());
        assert_eq!(
            builds.load(Ordering::SeqCst),
            3,
            "every resolution builds a fresh chain"
        );
    }
}
