//! The worker's configuration file, and wiring it to AWS.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::agent::Runner;
use crate::aws::{DynamoRunLog, LambdaCallbacks, S3Store, SqsQueue, StsIdentity};
use crate::chain::Throttle;
use crate::cli::Clis;
use crate::gate::Gate;
use crate::git::GitCli;
use crate::job::{BotToken, Services, Settings, Worker};
use crate::liveness::Heartbeat;
use crate::poller::Poller;

/// The configuration file. Paths must be absolute.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The AWS region of the pipelines deployment.
    pub region: String,
    /// The AWS profile for the worker's own calls; the default chain when absent.
    #[serde(default)]
    pub aws_profile: Option<String>,
    /// The desktop job queue.
    pub queue_url: String,
    /// The queue's visibility timeout.
    #[serde(default = "default_visibility")]
    pub visibility_secs: u64,
    /// How many jobs run at once.
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    /// The artifact bucket.
    pub artifact_bucket: String,
    /// The run table.
    pub run_table: String,
    /// The agent definitions.
    pub agents_dir: PathBuf,
    /// The skills the definitions name.
    pub skills_dir: PathBuf,
    /// Where run checkouts and logs live.
    pub work_root: PathBuf,
    /// Where job sockets live; keep the path short.
    pub socket_dir: PathBuf,
    /// Run directories older than this are removed.
    #[serde(default = "default_retain")]
    pub retain_days: u64,
    /// The `claude` executable.
    pub claude: PathBuf,
    /// The `codex` executable.
    pub codex: PathBuf,
    /// Claude's configuration directory.
    pub claude_home: PathBuf,
    /// The AWS profile claude uses for `byoa` hops.
    pub byoa_profile: String,
    /// Where repositories live.
    #[serde(default = "default_github")]
    pub git_remote: String,
    /// The name worker and agent commits are made under.
    pub commit_name: String,
    /// The email worker and agent commits are made under.
    pub commit_email: String,
    /// The bot token's Secrets Manager secret. Exactly one of this and `bot_token_file`.
    #[serde(default)]
    pub bot_token_secret_arn: Option<String>,
    /// A file holding the bot token.
    #[serde(default)]
    pub bot_token_file: Option<PathBuf>,
    /// The worker's id, which names its heartbeat object.
    #[serde(default = "default_worker_id")]
    pub worker_id: String,
    /// How often the heartbeat object is rewritten.
    #[serde(default = "default_heartbeat")]
    pub heartbeat_secs: u64,
    /// More messages that mean the CLIs' credentials failed, such as the sign-in tool's own.
    #[serde(default)]
    pub credential_signs: Vec<String>,
    /// How often failed credentials are rechecked.
    #[serde(default = "default_recheck")]
    pub credential_recheck_secs: u64,
    /// How long a stopped CLI gets between SIGTERM and SIGKILL.
    #[serde(default = "default_grace")]
    pub kill_grace_secs: u64,
    /// The longest one ask may take.
    #[serde(default = "default_ask_timeout")]
    pub ask_timeout_secs: u64,
}

fn default_worker_id() -> String {
    "desktop".into()
}
fn default_heartbeat() -> u64 {
    60
}
fn default_visibility() -> u64 {
    300
}
fn default_concurrency() -> usize {
    8
}
fn default_retain() -> u64 {
    14
}
fn default_github() -> String {
    "https://github.com".into()
}
fn default_recheck() -> u64 {
    60
}
fn default_grace() -> u64 {
    10
}
fn default_ask_timeout() -> u64 {
    30 * 60
}

impl Config {
    /// Reads and checks the file at `path`.
    ///
    /// # Errors
    ///
    /// Returns what is unreadable or invalid.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let config: Self = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        for (name, dir) in [
            ("agents_dir", &config.agents_dir),
            ("skills_dir", &config.skills_dir),
            ("work_root", &config.work_root),
            ("socket_dir", &config.socket_dir),
            ("claude_home", &config.claude_home),
        ] {
            if !dir.is_absolute() {
                return Err(format!("{name} must be an absolute path"));
            }
        }
        if config.bot_token_secret_arn.is_some() == config.bot_token_file.is_some() {
            return Err("set exactly one of bot_token_secret_arn and bot_token_file".into());
        }
        if config.visibility_secs < 30 {
            return Err("visibility_secs must be at least 30".into());
        }
        Ok(config)
    }

    /// Connects to AWS and builds the poller.
    ///
    /// # Errors
    ///
    /// Returns why the definitions or the directories can't be used.
    pub async fn build(self) -> Result<(Arc<Poller>, Heartbeat), String> {
        // A fresh credentials chain per resolution, so expired source credentials recover after
        // the desktop signs in again, without a restart (see `credentials`).
        let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest())
            .region(aws_config::Region::new(self.region.clone()))
            .credentials_provider(crate::credentials::Fresh::default_chain(
                self.region.clone(),
                self.aws_profile.clone(),
            ));
        if let Some(profile) = &self.aws_profile {
            loader = loader.profile_name(profile);
        }
        let aws = loader.load().await;
        let agents =
            crate::agents::load(&self.agents_dir, &self.skills_dir).map_err(|e| e.to_string())?;
        for dir in [&self.work_root, &self.socket_dir] {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let gate = Gate::new(
            Arc::new(StsIdentity {
                client: aws_sdk_sts::Client::new(&aws),
            }),
            Duration::from_secs(self.credential_recheck_secs),
        );
        let runner = Runner {
            clis: Clis {
                claude: self.claude,
                codex: self.codex,
                byoa_profile: self.byoa_profile,
                claude_home: self.claude_home,
                credential_signs: self.credential_signs,
            },
            throttle: Throttle::default(),
            grace: Duration::from_secs(self.kill_grace_secs),
            gate,
        };
        let token = match (self.bot_token_secret_arn, self.bot_token_file) {
            (Some(arn), _) => BotToken::Secret {
                client: aws_sdk_secretsmanager::Client::new(&aws),
                arn,
            },
            (None, Some(path)) => BotToken::File(path),
            (None, None) => return Err("no bot token configured".into()),
        };
        let store: Arc<dyn crate::aws::Store> = Arc::new(S3Store {
            client: aws_sdk_s3::Client::new(&aws),
            bucket: self.artifact_bucket,
        });
        let heartbeat = Heartbeat {
            store: Arc::clone(&store),
            id: self.worker_id,
            interval: Duration::from_secs(self.heartbeat_secs),
        };
        let services = Services {
            git: Arc::new(GitCli {
                remote: self.git_remote,
                author_name: self.commit_name,
                author_email: self.commit_email,
            }),
            store: Arc::clone(&store),
            runlog: Arc::new(DynamoRunLog {
                client: aws_sdk_dynamodb::Client::new(&aws),
                table: self.run_table,
            }),
        };
        let worker = Worker::new(
            agents,
            runner,
            services,
            token,
            Settings {
                work_root: self.work_root,
                socket_dir: self.socket_dir,
                mcp_program: std::env::current_exe().map_err(|e| e.to_string())?,
                ask_timeout: Duration::from_secs(self.ask_timeout_secs),
                retain: Duration::from_secs(self.retain_days * 24 * 3600),
            },
        );
        let poller = Poller::new(
            Arc::new(worker),
            Arc::new(SqsQueue {
                client: aws_sdk_sqs::Client::new(&aws),
                url: self.queue_url,
            }),
            Arc::new(LambdaCallbacks {
                client: aws_sdk_lambda::Client::new(&aws),
            }),
            self.concurrency,
            Duration::from_secs(self.visibility_secs),
        );
        Ok((poller, heartbeat))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../deploy/worker.example.toml");

    fn load(text: &str) -> Result<Config, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = dir.path().join("worker.toml");
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        Config::load(&path)
    }

    #[test]
    fn the_example_config_loads_with_its_defaults() -> Result<(), String> {
        let config = load(EXAMPLE)?;
        assert_eq!(config.concurrency, 8);
        assert_eq!(config.visibility_secs, 300);
        assert_eq!(config.git_remote, "https://github.com");
        assert!(config.bot_token_secret_arn.is_some());
        Ok(())
    }

    #[test]
    fn rejects_relative_paths_and_ambiguous_tokens() {
        let relative = EXAMPLE.replace("work_root = \"/", "work_root = \"");
        assert!(load(&relative).is_err_and(|e| e.contains("work_root must be an absolute path")));
        let both = format!("{EXAMPLE}\nbot_token_file = \"/x\"\n");
        assert!(load(&both).is_err_and(|e| e.contains("exactly one")));
        assert!(
            load(&format!("{EXAMPLE}\nunknown = 1\n")).is_err_and(|e| e.contains("unknown field"))
        );
    }
}
