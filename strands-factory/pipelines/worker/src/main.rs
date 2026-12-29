//! `pipelines-worker run <config.toml>` runs the worker.
//! `pipelines-worker mcp --socket <path>` is the `ask` MCP server each agent CLI starts.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;

const USAGE: &str =
    "usage: pipelines-worker run <config.toml> | pipelines-worker mcp --socket <path>";

#[tokio::main]
async fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["run", config] => run(PathBuf::from(config)).await,
        ["mcp", "--socket", socket] => {
            let stdin = tokio::io::BufReader::new(tokio::io::stdin());
            pipelines_worker::ask::serve_mcp(&PathBuf::from(socket), stdin, tokio::io::stdout())
                .await
                .map_err(|e| e.to_string())
        }
        _ => Err(USAGE.into()),
    }
}

async fn run(config: PathBuf) -> Result<(), String> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let (poller, heartbeat) = pipelines_worker::config::Config::load(&config)?
        .build()
        .await?;
    let shutdown = CancellationToken::new();
    let mut terminate = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|e| e.to_string())?;
    let stop = shutdown.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        tracing::info!("stopping: running jobs are released for redelivery");
        stop.cancel();
    });
    let worker = Arc::clone(&poller.worker);
    let sweeping = shutdown.clone();
    tokio::spawn(async move {
        loop {
            let removed = worker.sweep();
            if removed > 0 {
                tracing::info!(removed, "removed old run directories");
            }
            tokio::select! {
                () = sweeping.cancelled() => return,
                () = tokio::time::sleep(Duration::from_secs(6 * 3600)) => {}
            }
        }
    });
    let beating = Arc::clone(&poller);
    let beating_task = tokio::spawn(heartbeat.run(move || beating.running(), shutdown.clone()));
    tracing::info!("polling for desktop jobs");
    poller.run(shutdown).await;
    // Let the heartbeat write its `stopping` beat, so a planned restart isn't reported offline.
    if tokio::time::timeout(Duration::from_secs(10), beating_task)
        .await
        .is_err()
    {
        tracing::warn!("stopping heartbeat didn't finish in time");
    }
    Ok(())
}
