//! The runtime's HTTP contract against a fake backend: invocations are answered at once,
//! rejected envelopes fail their callback, duplicates don't run twice, accepted jobs are
//! heartbeated, move the session TTL, and complete their callback with a `JobResult`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pipelines_gates::runner::{DirStore, Settings, Store};
use pipelines_gates::service::{self, Backend};
use pipelines_protocol::job::{JobResult, Outcome};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Default)]
struct Fake {
    calls: Arc<Mutex<Vec<String>>>,
    results: Arc<Mutex<Vec<(String, JobResult)>>>,
    dir: Arc<std::path::PathBuf>,
}

impl Fake {
    fn log(&self, call: String) {
        self.calls
            .lock()
            .map(|mut c| c.push(call))
            .unwrap_or_default();
    }
}

impl Backend for Fake {
    async fn heartbeat(&self, callback_id: &str) -> Result<(), String> {
        self.log(format!("heartbeat {callback_id}"));
        Ok(())
    }
    async fn succeed(&self, callback_id: &str, result: &JobResult) -> Result<(), String> {
        self.results
            .lock()
            .map(|mut r| r.push((callback_id.into(), result.clone())))
            .unwrap_or_default();
        Ok(())
    }
    async fn fail(&self, callback_id: &str, message: &str) -> Result<(), String> {
        self.log(format!("fail {callback_id}: {message}"));
        Ok(())
    }
    fn store(&self, run_id: &str, step: &str, job: &str) -> Box<dyn Store + Send> {
        // Long enough for a heartbeat tick while the job runs.
        std::thread::sleep(Duration::from_millis(1500));
        Box::new(DirStore(self.dir.join(run_id).join(step).join(job)))
    }
    async fn github(&self) -> Result<pipelines_gates::intake::GitHub, String> {
        Err("no GitHub in this test".into())
    }
    async fn bump_ttl(&self, session_id: &str) -> Result<(), String> {
        self.log(format!("ttl {session_id}"));
        Ok(())
    }
}

async fn request(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) -> String {
    let Ok(mut stream) = tokio::net::TcpStream::connect(addr).await else {
        return String::new();
    };
    let head = format!(
        "{method} {path} HTTP/1.1\r\nhost: x\r\ncontent-type: application/json\r\n{}: pipeline-run-1-gates----------------\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        service::SESSION_HEADER,
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out).await;
    out.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned()
}

fn envelope(role: &str, callback: &str) -> String {
    serde_json::json!({
        "run_id": "run-1",
        "step": "gates-1",
        "role": role,
        "executor": "sandbox",
        "input": {
            "role": "gates",
            "workspace": {"repo": "example/unconfigured", "fork": "example/unconfigured", "branch": "b", "base": "a", "head": "c"},
            "plan": null,
            "gates": ["change-map"],
        },
        "limits": {"timeout_secs": 600, "heartbeat_secs": 3},
        "callback_id": callback,
    })
    .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn invocations_are_answered_at_once_and_complete_their_callbacks()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let fake = Fake {
        dir: Arc::new(tmp.path().join("store")),
        ..Fake::default()
    };
    let settings = Settings {
        work: tmp.path().join("work"),
        config_dir: tmp.path().join("configs"),
        node_dir: tmp.path().join("node"),
        run_as: None,
        private: tmp.path().join("private"),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let app = service::app(fake.clone(), settings);
    tokio::spawn(async move { axum::serve(listener, app).await });

    let ping: serde_json::Value = serde_json::from_str(&request(addr, "GET", "/ping", "").await)?;
    assert_eq!(ping["status"], "Healthy");

    let rejected: serde_json::Value = serde_json::from_str(
        &request(addr, "POST", "/invocations", &envelope("planner", "cb-bad")).await,
    )?;
    assert_eq!(rejected["status"], "rejected");

    let accepted: serde_json::Value = serde_json::from_str(
        &request(addr, "POST", "/invocations", &envelope("gates", "cb-1")).await,
    )?;
    assert_eq!(accepted["status"], "accepted");
    let again: serde_json::Value = serde_json::from_str(
        &request(addr, "POST", "/invocations", &envelope("gates", "cb-1")).await,
    )?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while fake.results.lock().map(|r| r.is_empty()).unwrap_or(true)
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let results = fake.results.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(results.len(), 1, "the duplicate didn't run again");
    assert_eq!(again["duplicate"], true);
    let (callback, result) = &results[0];
    assert_eq!(callback, "cb-1");
    let Outcome::Failed { reason } = &result.outcome else {
        return Err("a repository without a config can't complete".into());
    };
    assert!(reason.contains("example__unconfigured.yaml"), "{reason}");
    let calls = fake.calls.lock().map(|c| c.clone()).unwrap_or_default();
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("fail cb-bad: this runtime runs the gates and intake roles")),
        "{calls:?}"
    );
    assert!(calls.iter().any(|c| c == "heartbeat cb-1"), "{calls:?}");
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("ttl pipeline-run-1-gates")),
        "{calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|c| c.contains("cb-1") && c.starts_with("fail"))
    );

    let ping: serde_json::Value = serde_json::from_str(&request(addr, "GET", "/ping", "").await)?;
    assert_eq!(ping["status"], "Healthy");
    Ok(())
}

#[tokio::test]
async fn a_runtime_that_cannot_isolate_its_commands_refuses_every_job()
-> Result<(), Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let app = service::refusing("repository commands can reach the runner: environ".into());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let ping: serde_json::Value = serde_json::from_str(&request(addr, "GET", "/ping", "").await)?;
    assert_eq!(ping["status"], "Healthy");
    let refused: serde_json::Value = serde_json::from_str(
        &request(addr, "POST", "/invocations", &envelope("gates", "cb-1")).await,
    )?;
    assert_eq!(refused["status"], "invalid");
    assert!(
        refused["error"]
            .as_str()
            .is_some_and(|e| e.contains("can reach the runner: environ")),
        "{refused}"
    );
    Ok(())
}
