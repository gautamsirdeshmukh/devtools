//! Fakes for the worker's AWS seams, fake CLIs, and local git remotes.

#![allow(dead_code)] // reason: each test file uses a different part of the kit

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pipelines_protocol::job::{Executor, Job, JobEnvelope, Limits};
use pipelines_worker::agent::Runner;
use pipelines_worker::aws::{
    AwsError, BoxFut, Callbacks, Identity, Message, Queue, RunItem, RunLog, Store,
};
use pipelines_worker::chain::Throttle;
use pipelines_worker::cli::Clis;
use pipelines_worker::gate::Gate;
use pipelines_worker::git::GitCli;
use pipelines_worker::job::{BotToken, Services, Settings, Worker};
use serde_json::{Value, json};

pub type TestResult = Result<(), Box<dyn std::error::Error>>;

pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Default)]
pub struct MemStore {
    pub objects: Mutex<HashMap<String, Vec<u8>>>,
}

impl Store for MemStore {
    fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> BoxFut<'a, Result<String, AwsError>> {
        Box::pin(async move {
            let uri = format!("s3://artifacts/{key}");
            lock(&self.objects).insert(uri.clone(), bytes);
            Ok(uri)
        })
    }

    fn get<'a>(&'a self, uri: &'a str) -> BoxFut<'a, Result<Vec<u8>, AwsError>> {
        Box::pin(async move {
            lock(&self.objects)
                .get(uri)
                .cloned()
                .ok_or_else(|| AwsError::Other(format!("NoSuchKey {uri}")))
        })
    }
}

#[derive(Default)]
pub struct MemRunLog {
    pub items: Mutex<Vec<RunItem>>,
}

impl RunLog for MemRunLog {
    fn put_new(&self, item: RunItem) -> BoxFut<'_, Result<(), AwsError>> {
        Box::pin(async move {
            let mut items = lock(&self.items);
            if items
                .iter()
                .any(|i| i.run_id == item.run_id && i.seq == item.seq)
            {
                return Err(AwsError::Exists);
            }
            items.push(item);
            Ok(())
        })
    }
}

pub struct FakeIdentity {
    pub healthy: AtomicBool,
}

impl Identity for FakeIdentity {
    fn check(&self) -> BoxFut<'_, Result<(), AwsError>> {
        Box::pin(async move {
            if self.healthy.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(AwsError::Credentials("ExpiredToken".into()))
            }
        })
    }
}

/// A queue holding messages until they are received.
#[derive(Default)]
pub struct MemQueue {
    pub waiting: Mutex<Vec<Message>>,
    pub receives: Mutex<u32>,
    pub deleted: Mutex<Vec<String>>,
    pub visibility: Mutex<Vec<(String, i32)>>,
    /// While set, receives fail with expired credentials.
    pub expired: AtomicBool,
}

impl MemQueue {
    pub fn push(&self, body: String, receipt: &str) {
        lock(&self.waiting).push(Message {
            body,
            receipt: receipt.into(),
        });
    }
}

impl Queue for MemQueue {
    fn receive(&self, max: i32) -> BoxFut<'_, Result<Vec<Message>, AwsError>> {
        Box::pin(async move {
            *lock(&self.receives) += 1;
            if self.expired.load(Ordering::SeqCst) {
                return Err(AwsError::Credentials(
                    "ExpiredToken: the security token is expired".into(),
                ));
            }
            let taken: Vec<Message> = {
                let mut waiting = lock(&self.waiting);
                let n = waiting.len().min(usize::try_from(max).unwrap_or(0));
                waiting.drain(..n).collect()
            };
            if taken.is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Ok(taken)
        })
    }

    fn delete<'a>(&'a self, receipt: &'a str) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            lock(&self.deleted).push(receipt.to_owned());
            Ok(())
        })
    }

    fn set_visibility<'a>(
        &'a self,
        receipt: &'a str,
        secs: i32,
    ) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            lock(&self.visibility).push((receipt.to_owned(), secs));
            Ok(())
        })
    }
}

#[derive(Default)]
pub struct MemCallbacks {
    pub heartbeats: Mutex<u32>,
    /// Heartbeats per callback.
    pub beats: Mutex<std::collections::HashMap<String, u32>>,
    pub succeeded: Mutex<Vec<(String, Value)>>,
    pub failed: Mutex<Vec<(String, String)>>,
    /// Callbacks that are closed.
    pub closed: Mutex<Vec<String>>,
    /// Close every callback after this many heartbeats.
    pub close_after: Mutex<Option<u32>>,
}

impl MemCallbacks {
    fn check(&self, callback: &str) -> Result<(), AwsError> {
        if lock(&self.closed).iter().any(|c| c == callback) {
            return Err(AwsError::CallbackClosed);
        }
        Ok(())
    }
}

impl Callbacks for MemCallbacks {
    fn heartbeat<'a>(&'a self, callback: &'a str) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            let beats = {
                let mut beats = lock(&self.heartbeats);
                *beats += 1;
                *beats
            };
            *lock(&self.beats).entry(callback.to_owned()).or_default() += 1;
            if lock(&self.close_after).is_some_and(|n| beats > n) {
                lock(&self.closed).push(callback.to_owned());
            }
            self.check(callback)
        })
    }

    fn succeed<'a>(
        &'a self,
        callback: &'a str,
        result: Vec<u8>,
    ) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            self.check(callback)?;
            let result =
                serde_json::from_slice(&result).map_err(|e| AwsError::Other(e.to_string()))?;
            lock(&self.succeeded).push((callback.to_owned(), result));
            lock(&self.closed).push(callback.to_owned());
            Ok(())
        })
    }

    fn fail<'a>(&'a self, callback: &'a str, reason: &'a str) -> BoxFut<'a, Result<(), AwsError>> {
        Box::pin(async move {
            self.check(callback)?;
            lock(&self.failed).push((callback.to_owned(), reason.to_owned()));
            Ok(())
        })
    }
}

pub fn sh(dir: &Path, script: &str) -> Result<String, String> {
    let output = std::process::Command::new("bash")
        .arg("-ec")
        .arg(script)
        .current_dir(dir)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

pub const PLANNER: &str = r#"
role = "planner"
harness = "claude"
skill = "plan"
tools = ["read", "shell", "ask"]
timeout_secs = 60
heartbeat_secs = 10
chain = [
  { model = "claude-fable-5-2", account = "shared", effort = "xhigh" },
  { model = "claude-fable-5-2", account = "byoa", effort = "xhigh" },
  { model = "claude-fable-5", account = "shared", effort = "xhigh" },
]
alternate = { harness = "codex", chain = [{ model = "global.openai.gpt-6.2-astra", account = "shared", effort = "xhigh" }] }
"#;

const CRITIC: &str = r#"
role = "critic"
harness = "codex"
skill = "plan"
tools = ["read", "shell", "ask"]
timeout_secs = 60
heartbeat_secs = 10
chain = [
  { model = "global.openai.gpt-6.2-astra", account = "shared", effort = "xhigh" },
  { model = "global.openai.gpt-6.1", account = "shared", effort = "high" },
]
alternate = { harness = "claude", chain = [{ model = "claude-opus-5-6", account = "shared", effort = "xhigh" }] }
"#;

const IMPLEMENTER: &str = r#"
role = "implementer"
harness = "claude"
skill = "plan"
tools = ["read", "shell", "edit", "ask"]
timeout_secs = 60
heartbeat_secs = 10
chain = [{ model = "claude-opus-5-6", account = "shared", effort = "xhigh" }]
"#;

/// A valid one-unit plan set, which the fake CLIs copy to the output file on `ok`.
pub fn plan() -> Value {
    json!({
        "breakdown": {"summary": "one change", "requirements": [
            {"id": "r-1", "text": "t", "source": "issue", "coverage": {"kind": "unit", "unit": "change"}},
        ]},
        "units": [{"id": "change", "title": "The change", "depends_on": [], "plan": {
            "contract": {"summary": "s", "acceptance_criteria": ["c"], "out_of_scope": [], "rejected_claims": []},
            "tests": [], "change_map": [], "reuse": [], "public_api_changes": [], "new_dependencies": [],
            "needs_property_tests": false, "critical_rust": [], "parity_out_of_scope": [], "port_map": [], "bug": null,
            "risks": [], "open_questions": [],
        }}],
    })
}

/// A valid implementation report.
pub fn implementation() -> Value {
    json!({"decisions": [], "language_gaps": [], "tests_fail_first": []})
}

/// A valid critique.
pub fn critique() -> Value {
    json!({"verdict": "accept", "objections": [], "suggestions": [], "bug_check": null})
}

/// Real CLIs, and the definitions and skills to run them with.
pub struct Live {
    pub clis: Clis,
    /// Files written over the fixtures, relative to the kit's root.
    pub files: &'static [(&'static str, &'static str)],
}

/// A worker wired to fakes, fake CLIs and local git remotes.
pub struct Kit {
    pub dir: tempfile::TempDir,
    pub worker: Arc<Worker>,
    pub store: Arc<MemStore>,
    pub runlog: Arc<MemRunLog>,
    pub identity: Arc<FakeIdentity>,
    pub base: String,
    pub head: String,
}

impl Kit {
    pub fn new() -> Result<Self, String> {
        Self::with_throttle(Throttle {
            retries: 3,
            backoff: Duration::from_millis(10),
            budget: Duration::from_secs(1),
        })
    }

    pub fn with_throttle(throttle: Throttle) -> Result<Self, String> {
        Self::build(throttle, None)
    }

    /// A kit whose CLIs are `live`'s real ones, with `live`'s definitions and skills.
    pub fn build(throttle: Throttle, live: Option<Live>) -> Result<Self, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = dir.path();
        let (base, head) = fixtures(root)?;
        let mut clis = Clis {
            claude: root.join("bin/claude"),
            codex: root.join("bin/codex"),
            byoa_profile: "owner".into(),
            claude_home: root.join("claude/home"),
            credential_signs: vec!["please sign in again".into()],
        };
        if let Some(live) = live {
            for (name, contents) in live.files {
                let path = root.join(name);
                std::fs::create_dir_all(path.parent().unwrap_or(root))
                    .map_err(|e| e.to_string())?;
                std::fs::write(path, contents).map_err(|e| e.to_string())?;
            }
            clis = live.clis;
        }
        let agents = pipelines_worker::agents::load(&root.join("agents"), &root.join("skills"))
            .map_err(|e| e.to_string())?;
        let store = Arc::new(MemStore::default());
        let runlog = Arc::new(MemRunLog::default());
        let identity = Arc::new(FakeIdentity {
            healthy: AtomicBool::new(true),
        });
        let gate = Gate::new(identity.clone(), Duration::from_millis(20));
        let runner = Runner {
            clis,
            throttle,
            grace: Duration::from_millis(300),
            gate,
        };
        let services = Services {
            git: Arc::new(GitCli {
                remote: format!("file://{}", root.join("git").display()),
                author_name: "Pipelines Bot".into(),
                author_email: "bot@example.com".into(),
            }),
            store: store.clone(),
            runlog: runlog.clone(),
        };
        let worker = Worker::new(
            agents,
            runner,
            services,
            BotToken::File(root.join("token")),
            Settings {
                work_root: root.join("work"),
                socket_dir: root.join("s"),
                mcp_program: PathBuf::from(env!("CARGO_BIN_EXE_pipelines-worker")),
                ask_timeout: Duration::from_secs(30),
                retain: Duration::from_secs(3600),
            },
        );
        std::fs::create_dir_all(root.join("s")).map_err(|e| e.to_string())?;
        let kit = Self {
            dir,
            worker: Arc::new(worker),
            store,
            runlog,
            identity,
            base,
            head,
        };
        kit.output("claude", &plan())?;
        kit.output("codex", &critique())?;
        for cli in ["claude", "codex"] {
            kit.output_named(cli, "implementation.json", &implementation())?;
        }
        Ok(kit)
    }

    /// Sets the fake CLI's behaviors, one per run; the last repeats.
    pub fn plan(&self, cli: &str, behaviors: &[&str]) -> Result<(), String> {
        let dir = self.dir.path().join(cli);
        let _ = std::fs::remove_file(dir.join("count"));
        std::fs::write(dir.join("plan"), behaviors.join("\n") + "\n").map_err(|e| e.to_string())
    }

    /// Sets what the fake CLI writes as its output.
    pub fn output(&self, cli: &str, value: &Value) -> Result<(), String> {
        std::fs::write(
            self.dir.path().join(cli).join("output.json"),
            value.to_string(),
        )
        .map_err(|e| e.to_string())
    }

    /// Sets what the fake CLI writes when its output file is named `name`.
    pub fn output_named(&self, cli: &str, name: &str, value: &Value) -> Result<(), String> {
        let dir = self.dir.path().join(cli).join("outputs");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(name), value.to_string()).map_err(|e| e.to_string())
    }

    /// Every call to the fake CLI: model, session mode, session id, first prompt line.
    pub fn calls(&self, cli: &str) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.dir.path().join(cli).join("calls"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.split('\t').map(str::to_owned).collect())
            .collect()
    }

    pub fn fake_file(&self, cli: &str, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(cli).join(name)).unwrap_or_default()
    }

    pub fn workspace(&self, head: &str) -> Value {
        json!({"repo": "owner/repo", "fork": "bot/repo", "branch": "run-1", "base": self.base, "head": head})
    }

    pub fn subject() -> Value {
        json!({"repo": "owner/repo", "number": 7, "pull_request": false})
    }

    pub fn planner_input(&self) -> Value {
        json!({"role": "planner", "workspace": self.workspace(&self.head), "subject": Self::subject(),
               "notes": null, "revision": null, "port_target": null})
    }

    /// A planner revising its plan, taking `angle`.
    /// The URI of the last plan a planner job stored, else the fixed one tests seed.
    pub fn stored_plan(&self) -> String {
        lock(&self.store.objects)
            .keys()
            .filter(|k| {
                k.starts_with("s3://artifacts/runs/run-1/plan/planner/")
                    && k.ends_with("/plan.json")
            })
            .max()
            .cloned()
            .unwrap_or_else(|| "s3://artifacts/runs/run-1/plan/planner/plan.json".into())
    }

    pub fn replan_input(&self, angle: &Value) -> Value {
        json!({"role": "planner", "workspace": self.workspace(&self.head), "subject": Self::subject(),
               "notes": null, "port_target": null,
               "revision": {"plan": self.stored_plan(), "critiques": [], "angle": angle}})
    }

    pub fn critic_input(&self) -> Value {
        json!({"role": "plan-critic", "workspace": self.workspace(&self.head), "subject": Self::subject(),
               "plan": "s3://artifacts/runs/run-1/plan/planner/plan.json", "focus": "correctness", "check_bug": false})
    }

    pub fn implementer_input(&self) -> Value {
        json!({"role": "implementer", "workspace": self.workspace(&self.head),
               "plan": "s3://artifacts/runs/run-1/plan/planner/plan.json", "port": null})
    }

    pub fn job(role: &str, step: &str, input: Value, limits: Limits) -> Job {
        Job {
            run_id: "run-1".into(),
            step: step.into(),
            role: role.into(),
            executor: Executor::Desktop,
            input,
            limits,
        }
    }

    pub fn envelope(job: Job, callback: &str) -> String {
        serde_json::to_string(&JobEnvelope {
            job,
            callback_id: callback.into(),
        })
        .unwrap_or_default()
    }

    pub fn fork_branch(&self) -> Result<String, String> {
        sh(
            &self.dir.path().join("git/bot/repo.git"),
            "git rev-parse refs/heads/run-1",
        )
    }

    pub fn role_dir(&self, role: &str) -> PathBuf {
        self.dir.path().join("work/run-1").join(role)
    }
}

/// Writes the git remotes, definitions, skill, token and fake CLI wrappers under `root`, and
/// returns the base and head commits.
fn fixtures(root: &Path) -> Result<(String, String), String> {
    let commits = sh(
        root,
        "export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
         git init -q -b main src && cd src
         echo one > a.txt && git add a.txt && git commit -qm one && git rev-parse HEAD
         echo two >> a.txt && git commit -qam two && git rev-parse HEAD
         mkdir -p ../git/owner ../git/bot
         git clone -q --bare . ../git/owner/repo.git
         git clone -q --bare . ../git/bot/repo.git",
    )?;
    let mut lines = commits.lines().map(str::to_owned);
    let (base, head) = (
        lines.next().unwrap_or_default(),
        lines.next().unwrap_or_default(),
    );
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake");
    for (name, contents) in [
        ("agents/planner.toml", PLANNER),
        ("agents/critic.toml", CRITIC),
        ("agents/implementer.toml", IMPLEMENTER),
        ("skills/plan/SKILL.md", "THE SKILL"),
        ("skills/arbiter/SKILL.md", "THE ARBITER SKILL"),
        ("token", "secret-token\n"),
    ] {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap_or(root)).map_err(|e| e.to_string())?;
        std::fs::write(path, contents).map_err(|e| e.to_string())?;
    }
    for cli in ["claude", "codex"] {
        std::fs::create_dir_all(root.join(cli)).map_err(|e| e.to_string())?;
        let script = format!(
            "#!/bin/sh\nFAKE_DIR={} exec bash {} \"$@\"\n",
            root.join(cli).display(),
            fake.join(format!("{cli}.sh")).display()
        );
        let bin = root.join(format!("bin/{cli}"));
        std::fs::create_dir_all(root.join("bin")).map_err(|e| e.to_string())?;
        std::fs::write(&bin, script).map_err(|e| e.to_string())?;
        sh(root, &format!("chmod +x {}", bin.display()))?;
    }
    Ok((base, head))
}

pub const LIMITS: Limits = Limits {
    timeout_secs: 60,
    heartbeat_secs: 9,
};

pub fn pid_alive(pid: i32) -> bool {
    (0..40).all(|_| {
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success());
        if alive {
            std::thread::sleep(Duration::from_millis(50));
        }
        alive
    })
}
