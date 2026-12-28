//! `Fresh::default_chain` against the real AWS default chain: a profile whose `credential_process`
//! fails until the desktop signs in again starts working without rebuilding the worker.

#![expect(clippy::expect_used)] // reason: test assertions

use std::os::unix::fs::PermissionsExt;

use aws_credential_types::provider::ProvideCredentials;
use pipelines_worker::credentials::Fresh;

#[tokio::test]
async fn a_profile_whose_sign_in_expired_recovers_after_signing_in_again() {
    let dir = tempfile::tempdir().expect("tempdir");
    let signed_in = dir.path().join("signed-in");
    let process = dir.path().join("credential-process.sh");
    std::fs::write(
        &process,
        format!(
            "#!/bin/sh\n[ -f '{}' ] || {{ echo 'sign-in expired: sign in again' >&2; exit 1; }}\n\
             echo '{{\"Version\":1,\"AccessKeyId\":\"AKIDTEST\",\"SecretAccessKey\":\"secret\",\"SessionToken\":\"token\"}}'\n",
            signed_in.display()
        ),
    )
    .expect("write process");
    std::fs::set_permissions(&process, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let config = dir.path().join("config");
    std::fs::write(
        &config,
        format!(
            "[profile desktop]\ncredential_process = {}\n",
            process.display()
        ),
    )
    .expect("write config");
    // SAFETY: this test binary runs only this test, so nothing reads the environment concurrently.
    unsafe {
        std::env::set_var("AWS_CONFIG_FILE", &config);
        std::env::set_var("AWS_SHARED_CREDENTIALS_FILE", dir.path().join("none"));
        for key in [
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "AWS_PROFILE",
        ] {
            std::env::remove_var(key);
        }
    }

    let fresh = Fresh::default_chain("us-east-1".into(), Some("desktop".into()));
    assert!(
        fresh.provide_credentials().await.is_err(),
        "the expired sign-in must fail first"
    );

    std::fs::write(&signed_in, "").expect("sign in");
    let credentials = fresh
        .provide_credentials()
        .await
        .expect("credentials work again after signing in, with the same provider");
    assert_eq!(credentials.access_key_id(), "AKIDTEST");
}
