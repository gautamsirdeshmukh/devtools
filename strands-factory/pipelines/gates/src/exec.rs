//! Running repository commands.
//!
//! Every command the repository defines (and every git call on its checkouts) runs through
//! [`Sandbox`]. When the runner is root, commands run as an unprivileged user with a cleared
//! environment, in their own process group, so code under test can't read the runner's memory or
//! environment (which hold the job's callback id), write its logs, or outlive its command. Output
//! goes to a log file the runner writes.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Environment variables passed from the runner to every command, when set.
const PASSTHROUGH: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "TZ",
    "SSL_CERT_FILE",
    "RUSTUP_HOME",
    "CARGO_HOME",
    "UV_PYTHON_INSTALL_DIR",
    "UV_TOOL_DIR",
    "UV_TOOL_BIN_DIR",
    "PLAYWRIGHT_BROWSERS_PATH",
    "KANI_HOME",
];

/// Credential variables passed only to commands that need live services (integration suites).
pub const CREDENTIALS: &[&str] = &[
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_PROFILE",
    "AWS_CONFIG_FILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN",
];

/// `CAP_CHOWN`, `CAP_SETGID` and `CAP_SETUID`: what creating directories for the sandbox user and
/// switching to it need.
const SWITCH_CAPS: u64 = 1 << 0 | 1 << 6 | 1 << 7;

/// Whether the effective capabilities in `status` (the text of `/proc/self/status`) let the runner
/// chown to and switch to the sandbox user.
#[must_use]
pub fn can_switch_user(status: &str) -> bool {
    status
        .lines()
        .find_map(|line| line.strip_prefix("CapEff:"))
        .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok())
        .is_some_and(|caps| caps & SWITCH_CAPS == SWITCH_CAPS)
}

/// How commands are isolated from the runner.
#[derive(Clone, Debug)]
pub struct Sandbox {
    /// The uid and gid commands run as, when the runner can switch to them.
    user: Option<(u32, u32)>,
    /// The environment every command starts from; `HOME` is where caches live.
    env: BTreeMap<String, String>,
}

/// One command to run.
#[derive(Clone, Debug)]
pub struct Run<'a> {
    /// A `bash` script.
    pub script: &'a str,
    /// The working directory.
    pub dir: &'a Path,
    /// Environment on top of the sandbox's.
    pub env: &'a BTreeMap<String, String>,
    /// Killed after this long.
    pub timeout: Duration,
    /// The output is appended here.
    pub log: &'a Path,
    /// CPUs to pin the command to (`taskset -c` syntax), if any.
    pub cpus: Option<&'a str>,
}

/// How a command ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The exit code; `None` when killed.
    pub code: Option<i32>,
    /// Whether it ran past its timeout.
    pub timed_out: bool,
    /// How long it ran.
    pub elapsed: Duration,
}

impl Outcome {
    /// Whether the command exited 0.
    #[must_use]
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// `exit 1`, `timed out after 60 s`, or `killed`.
    #[must_use]
    pub fn describe(&self) -> String {
        match (self.timed_out, self.code) {
            (true, _) => format!("timed out after {} s", self.elapsed.as_secs()),
            (false, Some(code)) => format!("exit {code}"),
            (false, None) => "killed".into(),
        }
    }
}

impl Sandbox {
    /// A sandbox whose commands run as `user` (`uid:gid`) when the runner is root, else as the
    /// runner's own user. `HOME` is `home`.
    #[must_use]
    pub fn new(user: Option<(u32, u32)>, home: &Path) -> Self {
        // Being uid 0 isn't enough: AgentCore runs containers in a user namespace whose root holds
        // no capabilities, where chown and setpriv fail. Switch only with the capabilities to.
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        // SAFETY: geteuid has no preconditions and can't fail.
        let root = unsafe { libc::geteuid() } == 0 && can_switch_user(&status);
        let mut env: BTreeMap<String, String> = PASSTHROUGH
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v)))
            .collect();
        env.insert("HOME".into(), home.display().to_string());
        env.insert("CI".into(), "true".into());
        env.insert("TERM".into(), "dumb".into());
        env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
        Self {
            user: user.filter(|_| root),
            env,
        }
    }

    /// A variable of the environment every command gets.
    #[must_use]
    pub fn env_var(&self, key: &str) -> Option<&str> {
        self.env.get(key).map(String::as_str)
    }

    /// The value of a runner variable in [`CREDENTIALS`], for commands that need them.
    #[must_use]
    pub fn credentials() -> BTreeMap<String, String> {
        CREDENTIALS
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v)))
            .collect()
    }

    /// A command running `program` as the sandbox user, with only the sandbox's environment.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = match self.user {
            Some((uid, gid)) => {
                let mut c = Command::new("setpriv");
                c.args([
                    format!("--reuid={uid}"),
                    format!("--regid={gid}"),
                    "--clear-groups".into(),
                    "--no-new-privs".into(),
                    "--".into(),
                ]);
                c.arg(program);
                c
            }
            None => Command::new(program),
        };
        command.env_clear().envs(&self.env).stdin(Stdio::null());
        command
    }

    /// Creates `path` (and its parents) owned by the sandbox user.
    ///
    /// # Errors
    ///
    /// Returns the I/O error.
    pub fn create_dir(&self, path: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(path)?;
        if let Some((uid, gid)) = self.user {
            std::os::unix::fs::chown(path, Some(uid), Some(gid))?;
        }
        Ok(())
    }

    /// Runs `run.script` with `bash -eo pipefail`, appending its output to `run.log`.
    ///
    /// The command runs in its own process group, which is killed when the script exits or times
    /// out, so nothing it started keeps running.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the log can't be written or the shell can't start.
    pub fn run(&self, run: &Run<'_>) -> std::io::Result<Outcome> {
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(run.log)?;
        writeln!(
            log,
            "$ cd {}\n$ {}",
            run.dir.display(),
            run.script.trim_end()
        )?;
        let (reader, writer) = std::io::pipe()?;
        let mut command = match run.cpus {
            Some(cpus) => {
                let mut c = self.command("taskset");
                c.args(["-c", cpus, "bash"]);
                c
            }
            None => self.command("bash"),
        };
        command
            .args(["--noprofile", "--norc", "-eo", "pipefail", "-c", run.script])
            .current_dir(run.dir)
            .envs(run.env)
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .process_group(0);
        let started = Instant::now();
        let mut child = command.spawn()?;
        drop(command);
        let (done_tx, done_rx) = mpsc::channel();
        let copier = log.try_clone()?;
        std::thread::spawn(move || {
            let _ = done_tx.send(copy_all(reader, copier));
        });
        let pgid = i32::try_from(child.id()).unwrap_or(0);
        let mut timed_out = false;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if started.elapsed() >= run.timeout {
                timed_out = true;
                break None;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        kill_group(pgid);
        let status = match status {
            Some(status) => status,
            None => child.wait()?,
        };
        // A process that left the group may still hold the pipe; don't wait for it forever.
        let _ = done_rx.recv_timeout(Duration::from_secs(5));
        let outcome = Outcome {
            code: if timed_out { None } else { status.code() },
            timed_out,
            elapsed: started.elapsed(),
        };
        writeln!(
            log,
            "# {} in {:.1} s\n",
            outcome.describe(),
            outcome.elapsed.as_secs_f64()
        )?;
        Ok(outcome)
    }

    /// Kills every process of the sandbox user. Run between jobs, so nothing one job's code
    /// started survives into the next.
    pub fn kill_all(&self) {
        if self.user.is_none() {
            return;
        }
        let _ = self.command("kill").args(["-KILL", "-1"]).status();
    }
}

fn copy_all(mut reader: std::io::PipeReader, mut out: File) -> std::io::Result<()> {
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        out.write_all(&buf[..n])?;
    }
}

fn kill_group(pgid: i32) {
    if pgid > 0 {
        // SAFETY: kill has no memory-safety preconditions; a negative pid names a process group.
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn only_effective_chown_setgid_and_setuid_allow_switching_users() {
        // A real root, and the AgentCore container's root, which holds no capabilities.
        assert!(super::can_switch_user(
            "Name:\tgates\nCapEff:\t000001ffffffffff\n"
        ));
        assert!(!super::can_switch_user(
            "CapInh:\t0\nCapEff:\t0000000000000000\n"
        ));
        // CAP_CHOWN without CAP_SETUID is not enough, and an unreadable status is no.
        assert!(!super::can_switch_user("CapEff:\t0000000000000001\n"));
        assert!(!super::can_switch_user(""));
    }

    use super::*;

    fn sandbox(dir: &Path) -> Sandbox {
        Sandbox::new(None, dir)
    }

    #[test]
    fn runs_with_a_cleared_environment_and_logs_output() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("log");
        // SAFETY: tests in this module don't read this variable concurrently.
        unsafe { std::env::set_var("GATES_TEST_SECRET", "s3cret") };
        let env = BTreeMap::from([("EXTRA".to_owned(), "yes".to_owned())]);
        let outcome = sandbox(dir.path()).run(&Run {
            script: "echo \"secret=${GATES_TEST_SECRET:-unset} extra=$EXTRA home=$HOME\"; echo err >&2; exit 3",
            dir: dir.path(),
            env: &env,
            timeout: Duration::from_secs(30),
            log: &log,
            cpus: None,
        })?;
        assert_eq!(outcome.code, Some(3));
        assert!(!outcome.timed_out);
        let text = std::fs::read_to_string(&log)?;
        assert!(
            text.contains(&format!(
                "secret=unset extra=yes home={}",
                dir.path().display()
            )),
            "{text}"
        );
        assert!(text.contains("err"), "{text}");
        assert!(text.contains("# exit 3"), "{text}");
        Ok(())
    }

    #[test]
    fn pipefail_and_errexit_fail_the_script() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("log");
        let env = BTreeMap::new();
        let run = |script| {
            sandbox(dir.path()).run(&Run {
                script,
                dir: dir.path(),
                env: &env,
                timeout: Duration::from_secs(30),
                log: &log,
                cpus: None,
            })
        };
        assert_eq!(run("false | true; echo after")?.code, Some(1));
        assert_eq!(run("false; echo after")?.code, Some(1));
        Ok(())
    }

    #[test]
    fn a_timeout_kills_the_whole_process_group() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("log");
        let marker = dir.path().join("survived");
        let script = format!("(sleep 2; touch {}) & sleep 30", marker.display());
        let outcome = sandbox(dir.path()).run(&Run {
            script: &script,
            dir: dir.path(),
            env: &BTreeMap::new(),
            timeout: Duration::from_millis(300),
            log: &log,
            cpus: None,
        })?;
        assert!(outcome.timed_out);
        assert_eq!(outcome.code, None);
        std::thread::sleep(Duration::from_secs(3));
        assert!(
            !marker.exists(),
            "a background process outlived its command"
        );
        Ok(())
    }

    #[test]
    fn background_processes_die_with_a_finished_command() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let marker = dir.path().join("survived");
        let script = format!("(sleep 2; touch {}) & echo started", marker.display());
        let outcome = sandbox(dir.path()).run(&Run {
            script: &script,
            dir: dir.path(),
            env: &BTreeMap::new(),
            timeout: Duration::from_secs(30),
            log: &dir.path().join("log"),
            cpus: None,
        })?;
        assert!(outcome.success());
        std::thread::sleep(Duration::from_secs(3));
        assert!(!marker.exists());
        Ok(())
    }
}
