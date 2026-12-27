//! `gates serve` runs the checks runtime; `gates run` runs the gates on two commits of a local
//! clone and writes the report and logs to a directory.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use pipelines_gates::gates::{ALL, PlanState, slug};
use pipelines_gates::runner::{self, DirStore, Request, Settings, Source};
use pipelines_gates::service::{self, Aws, GitHubConfig, Ttl};
use pipelines_protocol::gates::Gate;
use pipelines_protocol::inputs::Workspace;

#[derive(Parser)]
#[command(about = "The pipelines gates runner")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the `AgentCore` Runtime contract on 0.0.0.0:8080.
    Serve,
    /// Run the gates on a local clone.
    Run {
        /// The clone holding both commits.
        #[arg(long)]
        clone: PathBuf,
        /// The repository, `owner/repo`, whose config applies.
        #[arg(long)]
        repo: String,
        /// The base commit.
        #[arg(long)]
        base: String,
        /// The head commit.
        #[arg(long)]
        head: String,
        /// A plan JSON file.
        #[arg(long)]
        plan: Option<PathBuf>,
        /// The commit holding only the plan's tests.
        #[arg(long)]
        tests_commit: Option<String>,
        /// Gates to run, comma-separated slugs (default: all).
        #[arg(long, value_delimiter = ',')]
        gates: Vec<String>,
        /// Where the report and logs go.
        #[arg(long)]
        out: PathBuf,
        /// The job's time limit, in seconds.
        #[arg(long, default_value_t = 7200)]
        timeout: u64,
    },
}

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_owned())
}

fn settings() -> Result<Settings, String> {
    let run_as = env("GATES_RUN_AS", "1001:1001");
    let run_as = run_as
        .split_once(':')
        .and_then(|(u, g)| Some((u.parse().ok()?, g.parse().ok()?)))
        .ok_or_else(|| format!("GATES_RUN_AS must be uid:gid, not {run_as:?}"))?;
    Ok(Settings {
        work: env("GATES_WORK", "/mnt/workspace/gates").into(),
        config_dir: env("GATES_CONFIG_DIR", "/opt/gates/configs").into(),
        node_dir: env("GATES_NODE_DIR", "/opt/node").into(),
        run_as: Some(run_as),
    })
}

fn gates(names: &[String]) -> Result<Vec<Gate>, String> {
    if names.is_empty() {
        return Ok(ALL.to_vec());
    }
    names
        .iter()
        .map(|n| {
            ALL.into_iter()
                .find(|g| slug(*g) == n)
                .ok_or_else(|| format!("unknown gate {n:?}"))
        })
        .collect()
}

async fn serve() -> Result<(), String> {
    let settings = settings()?;
    let bucket =
        std::env::var("GATES_ARTIFACTS_BUCKET").map_err(|_| "GATES_ARTIFACTS_BUCKET is not set")?;
    let ttl = match (
        std::env::var("GATES_CAPACITY_PROVIDER_ID"),
        std::env::var("GATES_TTL_SCHEDULE_GROUP"),
        std::env::var("GATES_TTL_ROLE_ARN"),
    ) {
        (Ok(capacity_provider_id), Ok(group), Ok(role_arn)) => Some(Ttl {
            capacity_provider_id,
            group,
            role_arn,
            after: Duration::from_secs(
                env("GATES_SESSION_TTL_SECONDS", "86400")
                    .parse()
                    .map_err(|_| "GATES_SESSION_TTL_SECONDS")?,
            ),
        }),
        _ => None,
    };
    let github = GitHubConfig {
        agent_account: std::env::var("GATES_AGENT_ACCOUNT").ok(),
        owner_account: std::env::var("GATES_OWNER_ACCOUNT").ok(),
        secret_arn: std::env::var("GATES_GITHUB_SECRET_ARN").ok(),
    };
    let backend = Aws::new(bucket, env("GATES_ARTIFACTS_PREFIX", "gates/"), ttl, github).await;
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080")
        .await
        .map_err(|e| e.to_string())?;
    axum::serve(listener, service::app(backend, settings))
        .await
        .map_err(|e| e.to_string())
}

fn run_local(command: Command) -> Result<bool, String> {
    let Command::Run {
        clone,
        repo,
        base,
        head,
        plan,
        tests_commit,
        gates: names,
        out,
        timeout,
    } = command
    else {
        return Err("not a run".into());
    };
    let mut settings = settings()?;
    if std::env::var("GATES_WORK").is_err() {
        settings.work = out.join("work");
    }
    let store = DirStore(out.clone());
    let plan = match plan {
        None => PlanState::Absent,
        Some(path) => runner::load_plan(&store, &path.display().to_string())
            .map_or_else(PlanState::Unreadable, |p| PlanState::Present(Box::new(p))),
    };
    let commits = Workspace {
        repo: repo.clone(),
        fork: repo,
        branch: String::new(),
        base,
        head,
    };
    let gates = gates(&names)?;
    let started = Instant::now();
    let result = runner::run(
        &settings,
        &Source::Local(clone),
        Request {
            commits: &commits,
            plan,
            gates: &gates,
            tests_commit: tests_commit.as_deref(),
            upstream: None,
            deadline: started + Duration::from_secs(timeout),
            name: "local",
        },
        &store,
    )?;
    let report: pipelines_protocol::gates::GatesReport =
        serde_json::from_slice(&std::fs::read(out.join("gates.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    for r in &report.results {
        println!(
            "{:<20} {:<15} {}",
            slug(r.gate),
            format!("{:?}", r.status),
            r.summary
        );
        for f in r.failures.iter().take(20) {
            println!("    {}: {}", f.id, f.message);
        }
    }
    println!(
        "{} gates in {:.0} s; {} artifacts",
        report.results.len(),
        started.elapsed().as_secs_f64(),
        result.artifacts.len()
    );
    Ok(report.passed())
}

fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let cli = Cli::parse();
    let outcome = match cli.command {
        Command::Serve => tokio::runtime::Runtime::new()
            .map_err(|e| e.to_string())
            .and_then(|rt| rt.block_on(serve()))
            .map(|()| true),
        run @ Command::Run { .. } => run_local(run),
    };
    match outcome {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::from(1),
        Err(e) => {
            eprintln!("gates: {e}");
            std::process::ExitCode::from(2)
        }
    }
}
