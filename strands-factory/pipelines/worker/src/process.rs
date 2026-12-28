//! Running a CLI in its own process group, streaming its output, and killing the whole group.

use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// One line of output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line<'a> {
    /// From stdout.
    Out(&'a str),
    /// From stderr.
    Err(&'a str),
}

/// Why a run was stopped before the process exited on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The cancel token fired.
    Cancelled,
    /// The deadline passed.
    TimedOut,
    /// The line handler asked to stop.
    Requested,
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    /// The exit code, when the process exited on its own with one.
    pub exit_code: Option<i32>,
    /// Why it was stopped, when it was.
    pub stop: Option<Stop>,
}

/// What bounds a run.
#[derive(Clone, Copy, Debug)]
pub struct Bounds<'a> {
    /// Stops the run.
    pub cancel: &'a CancellationToken,
    /// When the run is stopped.
    pub deadline: Instant,
    /// How long the process group gets between SIGTERM and SIGKILL.
    pub grace: Duration,
}

/// Runs `command` in a new process group with `stdin` as its input, writing stdout to `log`
/// and stderr next to it (`.stderr`), and passing each line to `on_line`, which returns `true`
/// to stop the run.
///
/// However the run ends, every process left in the group gets SIGTERM, then SIGKILL after
/// the grace period, so nothing the CLI started outlives it.
///
/// # Errors
///
/// Returns the I/O error when the process can't be started or its logs can't be written.
pub async fn run(
    mut command: Command,
    stdin: Vec<u8>,
    log: &Path,
    bounds: &Bounds<'_>,
    mut on_line: impl FnMut(Line<'_>) -> bool,
) -> io::Result<Ended> {
    let Bounds {
        cancel,
        deadline,
        grace,
    } = *bounds;
    command
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn()?;
    let group = child
        .id()
        .and_then(|id| libc::pid_t::try_from(id).ok())
        .ok_or_else(|| io::Error::other("the process has no id"))?;
    if let Some(mut pipe) = child.stdin.take() {
        tokio::spawn(async move {
            // A CLI that exits without reading its prompt closes the pipe; that is its own error.
            let _ = pipe.write_all(&stdin).await;
        });
    }
    let mut out = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no stdout"))?,
    )
    .lines();
    let mut err = BufReader::new(
        child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("no stderr"))?,
    )
    .lines();
    let mut out_log = tokio::fs::File::create(log).await?;
    let mut err_log = tokio::fs::File::create(log.with_extension("stderr")).await?;

    let mut stop = None;
    let mut exit_code = None;
    let (mut out_open, mut err_open) = (true, true);
    loop {
        tokio::select! {
            () = cancel.cancelled() => { stop = Some(Stop::Cancelled); break; }
            () = tokio::time::sleep_until(deadline) => { stop = Some(Stop::TimedOut); break; }
            line = out.next_line(), if out_open => match line? {
                Some(line) => {
                    write_line(&mut out_log, &line).await?;
                    if on_line(Line::Out(&line)) { stop = Some(Stop::Requested); break; }
                }
                None => out_open = false,
            },
            line = err.next_line(), if err_open => match line? {
                Some(line) => {
                    write_line(&mut err_log, &line).await?;
                    if on_line(Line::Err(&line)) { stop = Some(Stop::Requested); break; }
                }
                None => err_open = false,
            },
            status = child.wait() => { exit_code = status?.code(); break; }
        }
    }
    terminate(group, &mut child, grace).await;
    if stop.is_none() {
        // The process exited; its last lines may still be buffered.
        let drain = async {
            while out_open {
                match out.next_line().await? {
                    Some(line) => {
                        write_line(&mut out_log, &line).await?;
                        on_line(Line::Out(&line));
                    }
                    None => out_open = false,
                }
            }
            while let Some(line) = err.next_line().await? {
                write_line(&mut err_log, &line).await?;
                on_line(Line::Err(&line));
            }
            io::Result::Ok(())
        };
        if tokio::time::timeout(grace, drain).await.is_err() {
            tracing::warn!("output pipes stayed open after the process group ended");
        }
    }
    Ok(Ended { exit_code, stop })
}

async fn write_line(file: &mut tokio::fs::File, line: &str) -> io::Result<()> {
    file.write_all(line.as_bytes()).await?;
    file.write_all(b"\n").await
}

/// Sends SIGTERM to every process in `group`, waits up to `grace` for all of them to exit, then
/// sends SIGKILL. Reaps `leader` along the way.
async fn terminate(group: libc::pid_t, leader: &mut Child, grace: Duration) {
    signal(group, libc::SIGTERM);
    let start = Instant::now();
    loop {
        let _ = leader.try_wait();
        if !alive(group) {
            return;
        }
        if start.elapsed() >= grace {
            signal(group, libc::SIGKILL);
            let _ = leader.wait().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn signal(group: libc::pid_t, signal: libc::c_int) {
    // SAFETY: killpg only sends a signal; an invalid or empty group yields ESRCH.
    unsafe {
        libc::killpg(group, signal);
    }
}

fn alive(group: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks whether the group has members.
    let result = unsafe { libc::killpg(group, 0) };
    result == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `pid` still exists two seconds from now; orphans take a moment to be reaped.
    fn pid_alive(pid: libc::pid_t) -> bool {
        (0..40).all(|_| {
            // SAFETY: signal 0 only checks whether the process exists.
            let exists = unsafe { libc::kill(pid, 0) == 0 };
            if exists {
                std::thread::sleep(Duration::from_millis(50));
            }
            exists
        })
    }

    async fn run_script(
        script: &str,
        cancel: &CancellationToken,
        deadline: Instant,
        stop_on: Option<&str>,
    ) -> io::Result<(Ended, Vec<String>, tempfile::TempDir)> {
        let dir = tempfile::tempdir()?;
        let mut command = Command::new("bash");
        command.arg("-c").arg(script).current_dir(dir.path());
        let mut lines = Vec::new();
        let ended = run(
            command,
            b"the prompt\n".to_vec(),
            &dir.path().join("out.log"),
            &Bounds {
                cancel,
                deadline,
                grace: Duration::from_millis(300),
            },
            |line| {
                let text = match line {
                    Line::Out(l) => format!("out:{l}"),
                    Line::Err(l) => format!("err:{l}"),
                };
                let stop = stop_on.is_some_and(|s| text == s);
                lines.push(text);
                stop
            },
        )
        .await?;
        Ok((ended, lines, dir))
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[tokio::test]
    async fn streams_both_pipes_reads_stdin_and_reports_the_exit_code() -> io::Result<()> {
        let (ended, lines, dir) = run_script(
            "read prompt; echo \"got $prompt\"; echo warn >&2; exit 3",
            &CancellationToken::new(),
            far(),
            None,
        )
        .await?;
        assert_eq!(
            ended,
            Ended {
                exit_code: Some(3),
                stop: None
            }
        );
        assert!(
            lines.contains(&"out:got the prompt".to_owned()),
            "{lines:?}"
        );
        assert!(lines.contains(&"err:warn".to_owned()), "{lines:?}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("out.log"))?,
            "got the prompt\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("out.stderr"))?,
            "warn\n"
        );
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_kills_the_cli_and_its_children() -> io::Result<()> {
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            trigger.cancel();
        });
        let (ended, _, dir) = run_script(
            "sleep 300 & echo $! > child.pid; echo $$ > leader.pid; wait",
            &cancel,
            far(),
            None,
        )
        .await?;
        assert_eq!(ended.stop, Some(Stop::Cancelled));
        for file in ["child.pid", "leader.pid"] {
            let pid: libc::pid_t = std::fs::read_to_string(dir.path().join(file))?
                .trim()
                .parse()
                .map_err(io::Error::other)?;
            assert!(!pid_alive(pid), "{file} {pid} survived");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_group_that_ignores_sigterm_is_killed_after_the_grace_period() -> io::Result<()> {
        let started = Instant::now();
        let (ended, _, dir) = run_script(
            "trap '' TERM; (trap '' TERM; sleep 300) & echo $! > child.pid; sleep 300",
            &CancellationToken::new(),
            Instant::now() + Duration::from_millis(400),
            None,
        )
        .await?;
        assert_eq!(ended.stop, Some(Stop::TimedOut));
        assert!(
            started.elapsed() >= Duration::from_millis(700),
            "grace was skipped"
        );
        let pid: libc::pid_t = std::fs::read_to_string(dir.path().join("child.pid"))?
            .trim()
            .parse()
            .map_err(io::Error::other)?;
        assert!(!pid_alive(pid));
        Ok(())
    }

    #[tokio::test]
    async fn the_line_handler_can_stop_the_run() -> io::Result<()> {
        let (ended, lines, _dir) = run_script(
            "echo one; echo stop; sleep 300",
            &CancellationToken::new(),
            far(),
            Some("out:stop"),
        )
        .await?;
        assert_eq!(ended.stop, Some(Stop::Requested));
        assert_eq!(lines, ["out:one", "out:stop"]);
        Ok(())
    }

    #[tokio::test]
    async fn children_left_behind_by_a_finished_cli_are_killed() -> io::Result<()> {
        let (ended, lines, dir) = run_script(
            "sleep 300 > /dev/null 2>&1 & echo $! > child.pid; echo done",
            &CancellationToken::new(),
            far(),
            None,
        )
        .await?;
        assert_eq!(
            ended,
            Ended {
                exit_code: Some(0),
                stop: None
            }
        );
        assert_eq!(lines, ["out:done"]);
        let pid: libc::pid_t = std::fs::read_to_string(dir.path().join("child.pid"))?
            .trim()
            .parse()
            .map_err(io::Error::other)?;
        assert!(!pid_alive(pid));
        Ok(())
    }
}
