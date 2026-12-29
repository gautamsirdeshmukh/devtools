//! Repository commands in the checks-exec runtime, driven from the runner.
//!
//! The runner never runs repository code. It keeps its own git cache and checkouts (git reads
//! no repository code) to read sources and diffs, and mirrors every change of that state (the
//! cache's fetches, checkouts, scratch files) into the run's session of the checks-exec runtime,
//! at the same paths. Every repository command runs there, through `InvokeAgentRuntimeCommand`,
//! as the sandbox user, with its output streamed back into the runner's own log and its exit code
//! taken from the command service, not from anything the command could write. Result files
//! (`JUnit`, coverage, mutants, API dumps) come back through [`Exec::read`]: one file under the
//! workspace, resolved on the far side (no symlink out), size-capped, base64 on the wire, parsed
//! only in the runner.
//!
//! Everything that comes back is untrusted: a command that kills another step's processes, or
//! itself, fails that step (a signal is no exit code 0), and nothing it writes can become another
//! command's exit code.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The largest command the service takes.
pub const MAX_COMMAND: usize = 65_536;
/// The largest result file read back.
pub const MAX_READ: usize = 64 << 20;
/// Base64 bytes per pushed chunk, well under [`MAX_COMMAND`].
const PUSH_CHUNK: usize = 48_000;
/// Time a short bookkeeping command may take.
const SHORT: Duration = Duration::from_secs(600);
/// Environment variables of the exec container itself that every command keeps: the region and
/// the metadata endpoint its role's credentials (Bedrock invoke only) come from.
const KEEP: &[&str] = &[
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "AWS_EC2_METADATA_SERVICE_ENDPOINT",
];

/// Which stream output came on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// How a command ended, as the command service reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop {
    /// Its exit code; `None` when the service reported none.
    pub code: Option<i32>,
    /// The service stopped it at its timeout.
    pub timed_out: bool,
}

/// Runs one shell command in the exec session and streams its output.
pub trait Commander: Send + Sync {
    /// Runs `command` (a `/bin/sh -c` string), giving each chunk of output to `sink`.
    ///
    /// # Errors
    ///
    /// Returns the transport's error; a command that ran and failed is a [`Stop`].
    fn command(
        &self,
        command: &str,
        timeout: Duration,
        sink: &mut dyn FnMut(Stream, &[u8]),
    ) -> std::io::Result<Stop>;
}

/// `text` as one `sh` word.
#[must_use]
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn quote_path(path: &Path) -> String {
    quote(&path.display().to_string())
}

/// A remote path the runner may name: absolute, under `root`, with no `..`.
fn checked<'p>(root: &Path, path: &'p Path) -> std::io::Result<&'p Path> {
    let clean = path.is_absolute()
        && path.starts_with(root)
        && path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    if clean {
        Ok(path)
    } else {
        Err(std::io::Error::other(format!(
            "{} is outside the workspace",
            path.display()
        )))
    }
}

/// The checks-exec session of one run, and how commands become the sandbox user there.
pub struct Exec {
    commander: Arc<dyn Commander>,
    /// The workspace both sides share: every path named is under it.
    root: PathBuf,
    /// The prefix that runs a program as the sandbox user, e.g. `/usr/local/bin/gates-sandbox`.
    switch: Vec<String>,
}

impl std::fmt::Debug for Exec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Exec")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Exec {
    /// The session behind `commander`, for paths under `root`; commands start with `switch`.
    #[must_use]
    pub fn new(commander: Arc<dyn Commander>, root: PathBuf, switch: Vec<String>) -> Self {
        Self {
            commander,
            root,
            switch,
        }
    }

    /// `script` as a command run by bash as the sandbox user.
    fn as_sandbox(&self, script: &str) -> String {
        let mut words: Vec<String> = self.switch.iter().map(|w| quote(w)).collect();
        words.extend(["/bin/bash", "--noprofile", "--norc", "-c"].map(str::to_owned));
        words.push(quote(script));
        words.join(" ")
    }

    fn short(&self, script: &str) -> std::io::Result<(Stop, Vec<u8>, Vec<u8>)> {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let stop =
            self.commander
                .command(&self.as_sandbox(script), SHORT, &mut |stream, bytes| {
                    let buf = match stream {
                        Stream::Stdout => &mut out,
                        Stream::Stderr => &mut err,
                    };
                    if buf.len() < MAX_READ * 2 {
                        buf.extend_from_slice(bytes);
                    }
                })?;
        Ok((stop, out, err))
    }

    fn must(&self, what: &str, script: &str) -> std::io::Result<Vec<u8>> {
        let (stop, out, err) = self.short(script)?;
        if stop.code == Some(0) {
            Ok(out)
        } else {
            Err(std::io::Error::other(format!(
                "{what} in the exec session: {} ({})",
                String::from_utf8_lossy(&err).trim(),
                describe(stop)
            )))
        }
    }

    /// Whether the session answers.
    ///
    /// # Errors
    ///
    /// Returns why it doesn't.
    pub fn reachable(&self) -> std::io::Result<()> {
        self.must("checking the session", "true").map(drop)
    }

    /// The command [`Exec::run`] sends: `script` under `bash -eo pipefail` in `dir`, with only
    /// `env` (and [`KEEP`]), in its own session, whose every process is killed when it exits or
    /// after `timeout`.
    #[must_use]
    pub fn step_script(
        dir: &Path,
        env: &BTreeMap<String, String>,
        script: &str,
        timeout: Duration,
        cpus: Option<&str>,
    ) -> String {
        let mut words = vec!["env".to_owned(), "-i".to_owned()];
        for key in KEEP {
            words.push(format!("{key}=\"${{{key}:-}}\""));
        }
        words.extend(env.iter().map(|(k, v)| quote(&format!("{k}={v}"))));
        if let Some(cpus) = cpus {
            words.extend(["taskset".to_owned(), "-c".to_owned(), quote(cpus)]);
        }
        words.extend(
            [
                "setsid",
                "bash",
                "--noprofile",
                "--norc",
                "-eo",
                "pipefail",
                "-c",
            ]
            .map(str::to_owned),
        );
        words.push(quote(script));
        format!(
            "cd -- {dir} || exit 125\n\
             {command} </dev/null 2>&1 &\n\
             pid=$!\n\
             (sleep {secs}; kill -KILL -- -$pid) >/dev/null 2>&1 &\n\
             watchdog=$!\n\
             wait $pid; rc=$?\n\
             kill -KILL -- -$pid >/dev/null 2>&1\n\
             kill $watchdog >/dev/null 2>&1\n\
             exit $rc\n",
            dir = quote_path(dir),
            command = words.join(" "),
            secs = timeout.as_secs().max(1),
        )
    }

    /// Runs one repository step and streams its output to `sink`.
    ///
    /// # Errors
    ///
    /// Returns the transport's error, or a step too large to send.
    pub fn run(
        &self,
        dir: &Path,
        env: &BTreeMap<String, String>,
        script: &str,
        timeout: Duration,
        cpus: Option<&str>,
        sink: &mut dyn FnMut(&[u8]),
    ) -> std::io::Result<(Option<i32>, bool, Duration)> {
        checked(&self.root, dir)?;
        let command = self.as_sandbox(&Self::step_script(dir, env, script, timeout, cpus));
        if command.len() > MAX_COMMAND {
            return Err(std::io::Error::other("the step is too long to send"));
        }
        let started = Instant::now();
        let stop = self.commander.command(
            &command,
            timeout + Duration::from_secs(60),
            &mut |_, bytes| sink(bytes),
        )?;
        let elapsed = started.elapsed();
        let timed_out = stop.timed_out || elapsed >= timeout;
        Ok((if timed_out { None } else { stop.code }, timed_out, elapsed))
    }

    /// Creates `path` and its parents.
    ///
    /// # Errors
    ///
    /// Returns why it couldn't.
    pub fn mkdir(&self, path: &Path) -> std::io::Result<()> {
        checked(&self.root, path)?;
        self.must("mkdir", &format!("mkdir -p -- {}", quote_path(path)))
            .map(drop)
    }

    /// Removes `path`, recursively.
    ///
    /// # Errors
    ///
    /// Returns why it couldn't.
    pub fn remove(&self, path: &Path) -> std::io::Result<()> {
        checked(&self.root, path)?;
        self.must("rm", &format!("rm -rf -- {}", quote_path(path)))
            .map(drop)
    }

    /// Writes `bytes` to `path`.
    ///
    /// # Errors
    ///
    /// Returns why it couldn't.
    pub fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        checked(&self.root, path)?;
        let target = quote_path(path);
        let partial = quote(&format!("{}.partial", path.display()));
        self.must(
            "writing",
            &format!("mkdir -p -- \"$(dirname -- {target})\" && : > {partial}"),
        )?;
        let encoded = base64(bytes);
        for chunk in encoded.as_bytes().chunks(PUSH_CHUNK) {
            let chunk = std::str::from_utf8(chunk).map_err(std::io::Error::other)?;
            self.must(
                "writing",
                &format!("printf %s {} | base64 -d >> {partial}", quote(chunk)),
            )?;
        }
        self.must("writing", &format!("mv -f -- {partial} {target}"))
            .map(drop)
    }

    /// Reads the regular file `path`, at most `cap` bytes. It must resolve (symlinks followed on
    /// the far side) to a file under the workspace.
    ///
    /// # Errors
    ///
    /// Returns why it couldn't: missing, outside the workspace, larger than `cap`, or garbled.
    pub fn read(&self, path: &Path, cap: usize) -> std::io::Result<Vec<u8>> {
        checked(&self.root, path)?;
        let cap = cap.min(MAX_READ);
        let script = format!(
            "p=$(realpath -e -- {path}) || exit 2\n\
             case \"$p\" in {root}/*) ;; *) echo outside the workspace >&2; exit 3;; esac\n\
             [ -f \"$p\" ] || {{ echo not a file >&2; exit 4; }}\n\
             head -c {limit} -- \"$p\" | base64 -w0\n",
            path = quote_path(path),
            root = quote_path(&self.root),
            limit = cap + 1,
        );
        let out = self.must(&format!("reading {}", path.display()), &script)?;
        let bytes = unbase64(&out)
            .ok_or_else(|| std::io::Error::other(format!("{}: garbled", path.display())))?;
        if bytes.len() > cap {
            return Err(std::io::Error::other(format!(
                "{} is larger than {cap} bytes",
                path.display()
            )));
        }
        Ok(bytes)
    }

    /// Whether `path` exists.
    #[must_use]
    pub fn exists(&self, path: &Path) -> bool {
        checked(&self.root, path).is_ok()
            && self
                .short(&format!("[ -e {} ]", quote_path(path)))
                .is_ok_and(|(stop, _, _)| stop.code == Some(0))
    }

    /// Runs git on the session's mirror of the cache at `git_dir`.
    ///
    /// # Errors
    ///
    /// Returns git's error.
    pub fn git(&self, git_dir: &Path, args: &[String]) -> std::io::Result<()> {
        checked(&self.root, git_dir)?;
        let words: Vec<String> = args.iter().map(|a| quote(a)).collect();
        self.must(
            &format!("git {}", args.join(" ")),
            &format!(
                "GIT_TERMINAL_PROMPT=0 git --git-dir {} -c core.quotePath=false \
                 -c advice.detachedHead=false {}",
                quote_path(git_dir),
                words.join(" ")
            ),
        )
        .map(drop)
    }

    /// Kills every process the sandbox user has in the session but the service's own.
    pub fn kill_all(&self) {
        let _ = self.short(
            "me=$(ps -o sid= -p $$ | tr -d ' ')\n\
             ps -o pid=,sid= -u \"$(id -u)\" | while read -r pid sid; do\n\
               [ \"$sid\" = \"$me\" ] || kill -KILL \"$pid\" 2>/dev/null\n\
             done\n\
             true\n",
        );
    }
}

fn describe(stop: Stop) -> String {
    match (stop.code, stop.timed_out) {
        (_, true) => "timed out".into(),
        (Some(code), false) => format!("exit {code}"),
        (None, false) => "no exit code".into(),
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Strict base64: the standard alphabet, padded, nothing else but trailing whitespace.
fn unbase64(text: &[u8]) -> Option<Vec<u8>> {
    let text = text.trim_ascii_end();
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let value = |c: u8| {
        ALPHABET
            .iter()
            .position(|&a| a == c)
            .and_then(|v| u32::try_from(v).ok())
    };
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    for (index, quad) in text.chunks(4).enumerate() {
        let last = index == text.len() / 4 - 1;
        let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for (i, &c) in quad.iter().enumerate() {
            let v = if i >= 4 - pad { 0 } else { value(c)? };
            n |= v << (18 - 6 * i);
        }
        let bytes = n.to_be_bytes();
        out.extend_from_slice(&bytes[1..4 - pad]);
    }
    Some(out)
}

/// The [`Commander`] of a checks-exec session: `InvokeAgentRuntimeCommand`.
pub struct AgentCoreCommander {
    client: aws_sdk_bedrockagentcore::Client,
    runtime_arn: String,
    session: String,
    runtime: tokio::runtime::Handle,
}

impl AgentCoreCommander {
    /// Commands in `session` of the runtime `runtime_arn`, sent from blocking threads of `runtime`.
    #[must_use]
    pub fn new(
        client: aws_sdk_bedrockagentcore::Client,
        runtime_arn: String,
        session: String,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            client,
            runtime_arn,
            session,
            runtime,
        }
    }
}

impl Commander for AgentCoreCommander {
    fn command(
        &self,
        command: &str,
        timeout: Duration,
        sink: &mut dyn FnMut(Stream, &[u8]),
    ) -> std::io::Result<Stop> {
        use aws_sdk_bedrockagentcore::types::{
            CommandExecutionStatus, InvokeAgentRuntimeCommandRequestBody,
            InvokeAgentRuntimeCommandStreamOutput,
        };
        let body = InvokeAgentRuntimeCommandRequestBody::builder()
            .command(command)
            .timeout(i32::try_from(timeout.as_secs().max(1)).unwrap_or(i32::MAX))
            .build()
            .map_err(std::io::Error::other)?;
        self.runtime.block_on(async {
            let mut output = self
                .client
                .invoke_agent_runtime_command()
                .agent_runtime_arn(&self.runtime_arn)
                .runtime_session_id(&self.session)
                .body(body)
                .send()
                .await
                .map_err(|e| {
                    std::io::Error::other(
                        aws_sdk_bedrockagentcore::error::DisplayErrorContext(e).to_string(),
                    )
                })?;
            loop {
                let event = output.stream.recv().await.map_err(|e| {
                    std::io::Error::other(
                        aws_sdk_bedrockagentcore::error::DisplayErrorContext(e).to_string(),
                    )
                })?;
                let Some(event) = event else {
                    return Err(std::io::Error::other(
                        "the command stream ended without a stop",
                    ));
                };
                let InvokeAgentRuntimeCommandStreamOutput::Chunk(chunk) = event else {
                    continue;
                };
                if let Some(delta) = chunk.content_delta() {
                    if let Some(text) = delta.stdout() {
                        sink(Stream::Stdout, text.as_bytes());
                    }
                    if let Some(text) = delta.stderr() {
                        sink(Stream::Stderr, text.as_bytes());
                    }
                }
                if let Some(stop) = chunk.content_stop() {
                    return Ok(Stop {
                        code: Some(stop.exit_code()),
                        timed_out: matches!(stop.status(), CommandExecutionStatus::TimedOut),
                    });
                }
            }
        })
    }
}

/// A [`Commander`] that runs commands with `/bin/sh -c` on this machine, as the command service
/// does in the session: for tests, and for local runs.
pub struct LocalCommander;

impl Commander for LocalCommander {
    fn command(
        &self,
        command: &str,
        timeout: Duration,
        sink: &mut dyn FnMut(Stream, &[u8]),
    ) -> std::io::Result<Stop> {
        use std::io::Read;
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", command])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("stdout"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| std::io::Error::other("stderr"))?;
        let err = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        });
        let started = Instant::now();
        let mut buf = vec![0u8; 65_536];
        loop {
            let n = stdout.read(&mut buf)?;
            if n == 0 {
                break;
            }
            sink(Stream::Stdout, &buf[..n]);
        }
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if started.elapsed() >= timeout {
                let _ = child.kill();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let err = err.join().unwrap_or_default();
        if !err.is_empty() {
            sink(Stream::Stderr, &err);
        }
        Ok(Stop {
            code: status.and_then(|s| s.code()),
            timed_out: status.is_none(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exec(root: &Path) -> Exec {
        Exec::new(Arc::new(LocalCommander), root.to_path_buf(), Vec::new())
    }

    fn run(
        exec: &Exec,
        dir: &Path,
        script: &str,
        secs: u64,
    ) -> std::io::Result<(Option<i32>, bool, String)> {
        let mut out = Vec::new();
        let (code, timed_out, _) = exec.run(
            dir,
            &BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
            script,
            Duration::from_secs(secs),
            None,
            &mut |b| out.extend_from_slice(b),
        )?;
        Ok((code, timed_out, String::from_utf8_lossy(&out).into_owned()))
    }

    #[test]
    fn base64_round_trips_and_rejects_garbage() {
        for len in 0..70u8 {
            let bytes: Vec<u8> = (0..len).map(|i: u8| i.wrapping_mul(37)).collect();
            assert_eq!(unbase64(base64(&bytes).as_bytes()), Some(bytes));
        }
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        for bad in ["Zm9", "Zm9v!mFy", "Zg==Zm9v", "Z===", "Zm9vYmFy\nZg=="] {
            assert_eq!(unbase64(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn a_step_runs_in_its_directory_with_only_its_environment() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let e = exec(dir.path());
        // SAFETY: tests in this module don't read this variable concurrently.
        unsafe { std::env::set_var("GATES_RUNNER_SECRET", "s3cret") };
        let (code, timed_out, out) = run(
            &e,
            dir.path(),
            "pwd; echo \"secret=${GATES_RUNNER_SECRET:-unset}\"; echo it\\'s; exit 3",
            30,
        )?;
        assert_eq!((code, timed_out), (Some(3), false));
        assert!(out.contains(&dir.path().display().to_string()), "{out}");
        assert!(
            out.contains("secret=unset") && out.contains("it's"),
            "{out}"
        );
        Ok(())
    }

    #[test]
    fn a_step_killed_from_inside_fails_and_never_passes() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let e = exec(dir.path());
        // Code under test that kills its own shell, or every process it can, is no success.
        for script in ["kill -KILL $$", "kill -KILL 0", "kill -TERM $$; sleep 5"] {
            let (code, _, _) = run(&e, dir.path(), script, 30)?;
            assert_ne!(code, Some(0), "{script}");
        }
        // Nor can it make the step's exit code: writing an "rc" anywhere changes nothing.
        let (code, _, _) = run(&e, dir.path(), "echo 0 > rc; echo 0 > ../rc; false", 30)?;
        assert_eq!(code, Some(1));
        Ok(())
    }

    #[test]
    fn a_step_past_its_timeout_and_what_it_left_running_are_killed() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let e = exec(dir.path());
        let marker = dir.path().join("survived");
        let script = format!("(sleep 3; touch {}) & sleep 60", marker.display());
        let started = Instant::now();
        let (code, timed_out, _) = run(&e, dir.path(), &script, 1)?;
        assert!(timed_out && code.is_none());
        assert!(started.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_secs(4));
        assert!(!marker.exists(), "a background process outlived its step");
        Ok(())
    }

    #[test]
    fn result_files_come_back_capped_and_only_from_inside_the_workspace() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("work");
        std::fs::create_dir_all(&root)?;
        let e = exec(&root);
        let file = root.join("junit.xml");
        e.write(&file, b"<testsuite tests=\"1\"/>\n")?;
        assert_eq!(e.read(&file, 1024)?, b"<testsuite tests=\"1\"/>\n");
        assert!(e.exists(&file) && !e.exists(&root.join("missing")));
        // Larger than the cap.
        std::fs::write(root.join("big"), vec![b'x'; 2048])?;
        assert!(e.read(&root.join("big"), 1024).is_err());
        // A symlink out of the workspace, `..`, and paths outside are refused.
        std::fs::write(dir.path().join("secret"), "s3cret")?;
        std::os::unix::fs::symlink(dir.path().join("secret"), root.join("link"))?;
        assert!(e.read(&root.join("link"), 1024).is_err());
        assert!(e.read(&root.join("../secret"), 1024).is_err());
        assert!(e.read(&dir.path().join("secret"), 1024).is_err());
        assert!(e.write(&dir.path().join("x"), b"").is_err());
        assert!(e.remove(&root.join("..")).is_err());
        // A pushed file larger than one command.
        let big: Vec<u8> = (0..200_000u32)
            .map(|i| u8::try_from(i % 251).unwrap_or(0))
            .collect();
        e.write(&root.join("d/patch"), &big)?;
        assert_eq!(e.read(&root.join("d/patch"), 1 << 20)?, big);
        Ok(())
    }

    #[test]
    fn words_are_quoted_for_sh() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert!(checked(Path::new("/w"), Path::new("/w/a/../b")).is_err());
        assert!(checked(Path::new("/w"), Path::new("/w/a/b")).is_ok());
        assert!(checked(Path::new("/w"), Path::new("/wx/a")).is_err());
    }
}
