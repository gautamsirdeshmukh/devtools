//! One gates job's working area: fresh checkouts, toolchains like CI's setup actions, and command
//! jobs run under a parallelism limit and the job's deadline.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::config::{Config, Step, Toolchain, any_matches};
use crate::exec::{Outcome, Run, Sandbox};
use crate::git::{Diff, Repo};

/// Where the job's commands and checkouts live, and what they're measured against.
pub struct Workspace {
    /// The repository cache.
    pub repo: Repo,
    /// How commands run.
    pub sandbox: Sandbox,
    /// The repository's gates config.
    pub config: Config,
    /// The commit the change is measured against (the merge base of the job's base and head).
    pub base: String,
    /// The commit checked.
    pub head: String,
    /// The change.
    pub diff: Diff,
    /// Every changed path.
    pub changed: Vec<String>,
    /// Checkouts and scratch files, owned by the sandbox user.
    scratch: PathBuf,
    /// Logs, owned by the runner.
    logs: PathBuf,
    /// Shared build caches (`CARGO_TARGET_DIR` per package).
    cache: PathBuf,
    /// Node.js installs, `<dir>/<major>/bin`.
    node_dir: PathBuf,
    deadline: Instant,
    slots: Slots,
    counter: AtomicUsize,
}

/// The settings a [`Workspace`] is built from.
pub struct Setup {
    /// The repository cache.
    pub repo: Repo,
    /// How commands run.
    pub sandbox: Sandbox,
    /// The repository's gates config.
    pub config: Config,
    /// The base and head commits.
    pub base: String,
    /// The head commit.
    pub head: String,
    /// The job's own directory: `scratch/` goes here.
    pub dir: PathBuf,
    /// Where the job's logs go: under the runner's private directory, so the commands they log
    /// can't rewrite them.
    pub logs: PathBuf,
    /// The shared cache directory.
    pub cache: PathBuf,
    /// Node.js installs.
    pub node_dir: PathBuf,
    /// When the job must end.
    pub deadline: Instant,
}

/// A command job that couldn't run (a checkout failed, a toolchain is missing, the deadline
/// passed). Gates that need it are blocked.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Blocked(pub String);

/// A prepared job: a checkout with its toolchain, ready for steps.
pub struct Job<'w> {
    workspace: &'w Workspace,
    /// The checkout's root.
    pub root: PathBuf,
    /// The job's directory, repository-relative.
    pub dir_rel: String,
    /// The job's log.
    pub log: PathBuf,
    /// Every command run, as `cd <dir> && <script>`.
    pub commands: Vec<String>,
    env: BTreeMap<String, String>,
    timeout: Duration,
    started: Instant,
    slot: SlotGuard<'w>,
}

impl Job<'_> {
    /// How the job's commands run, and where the files they write are read back from.
    #[must_use]
    pub fn sandbox(&self) -> &Sandbox {
        &self.workspace.sandbox
    }

    /// The job's directory.
    #[must_use]
    pub fn dir(&self) -> PathBuf {
        self.root.join(&self.dir_rel)
    }

    /// Runs one step (`dir` repository-relative, else the job's directory) within the job's
    /// time budget. `{base}` and `{head}` in the script are the compared commits.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when the budget is spent or the shell can't start.
    pub fn run(&mut self, script: &str, dir: Option<&str>) -> Result<Outcome, Blocked> {
        self.run_with(script, dir, &BTreeMap::new(), None)
    }

    /// Like [`Job::run`], with extra environment and an optional shorter timeout.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when the budget is spent or the shell can't start.
    pub fn run_with(
        &mut self,
        script: &str,
        dir: Option<&str>,
        env: &BTreeMap<String, String>,
        timeout: Option<Duration>,
    ) -> Result<Outcome, Blocked> {
        let left = self.timeout.saturating_sub(self.started.elapsed()).min(
            self.workspace
                .deadline
                .saturating_duration_since(Instant::now()),
        );
        if left.is_zero() {
            return Err(Blocked("the job's time ran out before this step".into()));
        }
        let script = &substitute(
            script,
            &[
                ("base", &self.workspace.base),
                ("head", &self.workspace.head),
            ],
        );
        let rel = dir.unwrap_or(&self.dir_rel);
        let mut merged = self.env.clone();
        merged.extend(env.iter().map(|(k, v)| (k.clone(), v.clone())));
        self.commands.push(if rel.is_empty() {
            script.trim().to_owned()
        } else {
            format!("cd {rel} && {}", script.trim())
        });
        self.workspace
            .sandbox
            .run(&Run {
                script,
                dir: &self.root.join(rel),
                env: &merged,
                timeout: timeout.map_or(left, |t| t.min(left)),
                log: &self.log,
                cpus: self.slot.cpus().as_deref(),
            })
            .map_err(|e| Blocked(format!("couldn't run `{script}`: {e}")))
    }

    /// Runs `steps` in order, skipping those whose `if_changed`/`unless_changed` don't hold, and
    /// stops at the first that fails. Returns the failing step's outcome and script, if any.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when a step can't run.
    pub fn run_steps(
        &mut self,
        steps: &[Step],
        vars: &[(&str, &str)],
    ) -> Result<Option<(String, Outcome)>, Blocked> {
        for step in steps {
            if !self.workspace.applies(step) {
                continue;
            }
            let script = substitute(&step.run, vars);
            let outcome = self.run(&script, step.dir.as_deref())?;
            if !outcome.success() {
                return Ok(Some((script, outcome)));
            }
        }
        Ok(None)
    }
}

/// Replaces each `{name}` in `text`.
#[must_use]
pub fn substitute(text: &str, vars: &[(&str, &str)]) -> String {
    vars.iter().fold(text.to_owned(), |text, (name, value)| {
        text.replace(&format!("{{{name}}}"), value)
    })
}

impl Workspace {
    /// A workspace for the job described by `setup`, its directories created.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when the directories can't be created or the diff can't be read.
    pub fn new(setup: Setup) -> Result<Self, Blocked> {
        let scratch = setup.dir.join("scratch");
        let logs = setup.logs.clone();
        setup
            .sandbox
            .create_dir(&scratch)
            .and_then(|()| std::fs::create_dir_all(&logs))
            .map_err(|e| Blocked(format!("creating the job directory: {e}")))?;
        let diff = setup
            .repo
            .diff(&setup.base, &setup.head)
            .map_err(|e| Blocked(e.to_string()))?;
        let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let parallel = setup.config.max_parallel.unwrap_or((cpus / 4).max(1));
        Ok(Self {
            changed: diff.paths(),
            diff,
            repo: setup.repo,
            sandbox: setup.sandbox,
            config: setup.config,
            base: setup.base,
            head: setup.head,
            scratch,
            logs,
            cache: setup.cache,
            node_dir: setup.node_dir,
            deadline: setup.deadline,
            slots: Slots::new(parallel, cpus),
            counter: AtomicUsize::new(0),
        })
    }

    /// Whether `step`'s conditions hold for this change.
    #[must_use]
    pub fn applies(&self, step: &Step) -> bool {
        (step.if_changed.is_empty() || any_matches(&step.if_changed, &self.changed))
            && !any_matches(&step.unless_changed, &self.changed)
    }

    /// A unique name: `<n>-<label>`.
    fn unique(&self, label: &str) -> String {
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        let label: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        format!("{n:03}-{label}")
    }

    /// A scratch directory owned by the sandbox user, outside every checkout.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when it can't be created.
    pub fn scratch_dir(&self, label: &str) -> Result<PathBuf, Blocked> {
        let dir = self.scratch.join(self.unique(label));
        self.sandbox
            .create_dir(&dir)
            .map_err(|e| Blocked(format!("creating {}: {e}", dir.display())))?;
        Ok(dir)
    }

    /// A directory under the shared cache, owned by the sandbox user, kept across jobs.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when it can't be created.
    pub fn cache_dir(&self, name: &str) -> Result<PathBuf, Blocked> {
        let dir = self.cache.join(name);
        self.sandbox
            .create_dir(&dir)
            .map_err(|e| Blocked(format!("creating {}: {e}", dir.display())))?;
        Ok(dir)
    }

    /// A fresh checkout of `commit`.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when the checkout fails.
    pub fn checkout(&self, commit: &str, label: &str) -> Result<PathBuf, Blocked> {
        let dir = self.scratch.join(self.unique(&format!("tree-{label}")));
        self.repo
            .worktree(commit, &dir)
            .map_err(|e| Blocked(format!("checking out {commit}: {e}")))?;
        Ok(dir)
    }

    /// Waits for a slot, checks out `commit` and prepares `toolchain` for `package`'s commands.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when the deadline passed, the checkout fails or the toolchain can't be
    /// prepared.
    pub fn job(
        &self,
        package: &str,
        commit: &str,
        label: &str,
        toolchain: &Toolchain,
        default_dir: &str,
    ) -> Result<Job<'_>, Blocked> {
        let slot = self.slots.acquire(self.deadline)?;
        let root = self.checkout(commit, label)?;
        self.prepare(slot, root, package, label, toolchain, default_dir)
    }

    /// Like [`Workspace::job`], but only when a slot is free now: `None` instead of waiting.
    ///
    /// A gate that already holds a slot takes more with this, never with [`Workspace::job`]:
    /// waiting for a slot while holding one can deadlock once every slot is held by waiters.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when the checkout fails or the toolchain can't be prepared.
    pub fn try_job(
        &self,
        package: &str,
        commit: &str,
        label: &str,
        toolchain: &Toolchain,
        default_dir: &str,
    ) -> Result<Option<Job<'_>>, Blocked> {
        let Some(slot) = self.slots.try_acquire()? else {
            return Ok(None);
        };
        let root = self.checkout(commit, label)?;
        self.prepare(slot, root, package, label, toolchain, default_dir)
            .map(Some)
    }

    /// Like [`Workspace::job`], in an existing checkout.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when the deadline passed or the toolchain can't be prepared.
    pub fn job_in(
        &self,
        root: PathBuf,
        package: &str,
        label: &str,
        toolchain: &Toolchain,
        default_dir: &str,
    ) -> Result<Job<'_>, Blocked> {
        let slot = self.slots.acquire(self.deadline)?;
        self.prepare(slot, root, package, label, toolchain, default_dir)
    }

    fn prepare<'w>(
        &'w self,
        slot: SlotGuard<'w>,
        root: PathBuf,
        package: &str,
        label: &str,
        toolchain: &Toolchain,
        default_dir: &str,
    ) -> Result<Job<'w>, Blocked> {
        let name = self.unique(&format!("{package}-{label}"));
        let log = self.logs.join(format!("{name}.log"));
        let mut env = self.config.env.clone();
        env.insert(
            "CARGO_TARGET_DIR".into(),
            self.cache
                .join("target")
                .join(package)
                .display()
                .to_string(),
        );
        let mut path = env_path(&self.sandbox);
        if let Some(node) = &toolchain.node {
            let bin = self.node_dir.join(node).join("bin");
            if !bin.join("node").is_file() {
                return Err(Blocked(format!("Node.js {node} is not installed")));
            }
            path.insert(0, bin.display().to_string());
        }
        let mut job = Job {
            workspace: self,
            dir_rel: toolchain
                .dir
                .clone()
                .unwrap_or_else(|| default_dir.to_owned()),
            root,
            log,
            commands: Vec::new(),
            env,
            timeout: Duration::from_secs(
                toolchain.timeout_secs.unwrap_or(self.config.timeout_secs),
            ),
            started: Instant::now(),
            slot,
        };
        job.env.insert("PATH".into(), path.join(":"));
        if let Some(python) = &toolchain.python {
            let venv = self.scratch_dir(&format!("venv-{python}"))?;
            let script = format!(
                "uv venv --quiet --seed --python {python} {}",
                venv.display()
            );
            let outcome = job.run(&script, Some(""))?;
            if !outcome.success() {
                return Err(Blocked(format!(
                    "Python {python} is not available ({})",
                    outcome.describe()
                )));
            }
            path.insert(0, venv.join("bin").display().to_string());
            job.env.insert("PATH".into(), path.join(":"));
            job.env
                .insert("VIRTUAL_ENV".into(), venv.display().to_string());
        }
        job.env.extend(toolchain.env.clone());
        Ok(job)
    }

    /// Writes a file under a fresh scratch directory, readable by the sandbox user.
    ///
    /// # Errors
    ///
    /// Returns [`Blocked`] when it can't be written.
    pub fn write_scratch(&self, name: &str, content: &str) -> Result<PathBuf, Blocked> {
        let dir = self.scratch_dir("file")?;
        let path = dir.join(name);
        self.sandbox
            .write_file(&path, content.as_bytes())
            .map_err(|e| Blocked(format!("writing {}: {e}", path.display())))?;
        Ok(path)
    }
}

fn env_path(sandbox: &Sandbox) -> Vec<String> {
    sandbox
        .env_var("PATH")
        .unwrap_or("/usr/local/bin:/usr/bin:/bin")
        .split(':')
        .map(str::to_owned)
        .collect()
}

/// A fixed set of job slots bounding concurrent command jobs. On Linux each slot owns an equal
/// share of the CPUs and its commands are pinned to it, so tools that size their worker pools by
/// the CPUs they may use (pytest-xdist's `-n auto`, Vitest, cargo) don't each start one worker per
/// core of the machine.
struct Slots {
    free: Mutex<Vec<usize>>,
    freed: Condvar,
    cpus_per_slot: usize,
}

struct SlotGuard<'a> {
    slots: &'a Slots,
    index: usize,
}

impl SlotGuard<'_> {
    /// The CPU list (`taskset -c` syntax) the slot's commands are pinned to, on Linux.
    fn cpus(&self) -> Option<String> {
        let n = self.slots.cpus_per_slot;
        (cfg!(target_os = "linux") && n > 0)
            .then(|| format!("{}-{}", self.index * n, self.index * n + n - 1))
    }
}

impl Slots {
    fn new(n: usize, cpus: usize) -> Self {
        Self {
            free: Mutex::new((0..n).rev().collect()),
            freed: Condvar::new(),
            cpus_per_slot: if n > 1 { cpus / n } else { 0 },
        }
    }

    /// A free slot, or `None` when every slot is taken.
    fn try_acquire(&self) -> Result<Option<SlotGuard<'_>>, Blocked> {
        let mut free = self
            .free
            .lock()
            .map_err(|_| Blocked("slot lock poisoned".into()))?;
        Ok(free.pop().map(|index| SlotGuard { slots: self, index }))
    }

    fn acquire(&self, deadline: Instant) -> Result<SlotGuard<'_>, Blocked> {
        let mut free = self
            .free
            .lock()
            .map_err(|_| Blocked("slot lock poisoned".into()))?;
        loop {
            if Instant::now() >= deadline {
                return Err(Blocked(
                    "the job's time ran out while waiting to run".into(),
                ));
            }
            if let Some(index) = free.pop() {
                return Ok(SlotGuard { slots: self, index });
            }
            let wait = deadline.saturating_duration_since(Instant::now());
            free = self
                .freed
                .wait_timeout(free, wait)
                .map_err(|_| Blocked("slot lock poisoned".into()))?
                .0;
        }
    }
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut free) = self.slots.free.lock() {
            free.push(self.index);
        }
        self.slots.freed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_acquire_never_waits_and_a_released_slot_is_free_again() -> Result<(), Blocked> {
        let slots = Slots::new(1, 4);
        let held = slots.try_acquire()?;
        assert!(held.is_some());
        assert!(slots.try_acquire()?.is_none(), "the only slot is held");
        drop(held);
        assert!(slots.try_acquire()?.is_some());
        Ok(())
    }

    #[test]
    fn slots_hand_out_disjoint_cpu_shares_and_wait_when_full() -> Result<(), Blocked> {
        let slots = Slots::new(2, 8);
        let deadline = Instant::now() + Duration::from_secs(5);
        let a = slots.acquire(deadline)?;
        let b = slots.acquire(deadline)?;
        if cfg!(target_os = "linux") {
            assert_eq!(
                (a.cpus(), b.cpus()),
                (Some("0-3".into()), Some("4-7".into()))
            );
        }
        let soon = Instant::now() + Duration::from_millis(100);
        assert!(
            slots.acquire(soon).is_err(),
            "a third job waits until the deadline"
        );
        drop(a);
        assert_eq!(slots.acquire(deadline)?.index, 0);
        assert_eq!(
            Slots::new(1, 8).acquire(deadline)?.cpus(),
            None,
            "one slot isn't pinned"
        );
        Ok(())
    }
}
