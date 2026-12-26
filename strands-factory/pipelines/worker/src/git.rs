//! Checkouts and pushes.
//!
//! Every job gets a clean checkout of its head commit with its base fetched, so the agent sees
//! exactly the commit the orchestrator recorded. The bot token is passed to git through the
//! environment as an HTTP header, never written into the checkout, so agents can't read it.

use std::path::Path;

use pipelines_protocol::inputs::Workspace;
use pipelines_protocol::job::DiffStats;
use tokio::process::Command;

use crate::aws::BoxFut;

/// Git operations a job needs.
pub trait Git: Send + Sync {
    /// Replaces `repo` with a checkout of `workspace.head` on a local `workspace.branch`, with
    /// `workspace.base` fetched. Returns where the fork's branch points now, if it exists.
    fn checkout<'a>(
        &'a self,
        workspace: &'a Workspace,
        repo: &'a Path,
        token: &'a str,
    ) -> BoxFut<'a, Result<Option<String>, String>>;
    /// Commits every uncommitted change; `false` when there was none.
    fn commit_all<'a>(
        &'a self,
        repo: &'a Path,
        message: &'a str,
    ) -> BoxFut<'a, Result<bool, String>>;
    /// The commit `HEAD` points at.
    fn head<'a>(&'a self, repo: &'a Path) -> BoxFut<'a, Result<String, String>>;
    /// The size of the change from `base` to `HEAD`.
    fn diff<'a>(&'a self, repo: &'a Path, base: &'a str) -> BoxFut<'a, Result<DiffStats, String>>;
    /// Pushes `HEAD` to `workspace.branch` on the fork, only if the branch still points at
    /// `expected` (`None`: the branch must not exist).
    fn push<'a>(
        &'a self,
        workspace: &'a Workspace,
        repo: &'a Path,
        token: &'a str,
        expected: Option<&'a str>,
    ) -> BoxFut<'a, Result<(), String>>;
}

/// [`Git`] with the `git` CLI.
#[derive(Clone, Debug)]
pub struct GitCli {
    /// Where repositories live, such as `https://github.com`; `owner/repo` is appended.
    pub remote: String,
    /// The name commits are made under.
    pub author_name: String,
    /// The email commits are made under.
    pub author_email: String,
}

impl GitCli {
    async fn git(&self, repo: &Path, token: Option<&str>, args: &[&str]) -> Result<String, String> {
        let mut command = Command::new("git");
        command
            .args(args)
            .current_dir(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .kill_on_drop(true);
        if let Some(token) = token {
            let basic = aws_smithy_types::base64::encode(format!("x-access-token:{token}"));
            command
                .env("GIT_CONFIG_COUNT", "1")
                .env(
                    "GIT_CONFIG_KEY_0",
                    format!("http.{}/.extraheader", self.remote),
                )
                .env(
                    "GIT_CONFIG_VALUE_0",
                    format!("Authorization: Basic {basic}"),
                );
        }
        let output = command
            .output()
            .await
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        } else {
            Err(format!(
                "git {} failed: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }

    /// Makes `sha` present, from the fork or else upstream.
    async fn fetch(&self, repo: &Path, token: &str, sha: &str) -> Result<(), String> {
        let object = format!("{sha}^{{commit}}");
        if self
            .git(repo, None, &["cat-file", "-e", &object])
            .await
            .is_ok()
        {
            return Ok(());
        }
        let from_fork = self
            .git(
                repo,
                Some(token),
                &["fetch", "-q", "--no-tags", "origin", sha],
            )
            .await;
        if from_fork.is_ok() {
            return Ok(());
        }
        self.git(
            repo,
            Some(token),
            &["fetch", "-q", "--no-tags", "upstream", sha],
        )
        .await
        .map(drop)
        .map_err(|upstream| format!("commit {sha} is on neither the fork nor upstream: {upstream}"))
    }
}

impl Git for GitCli {
    fn checkout<'a>(
        &'a self,
        workspace: &'a Workspace,
        repo: &'a Path,
        token: &'a str,
    ) -> BoxFut<'a, Result<Option<String>, String>> {
        Box::pin(async move {
            if repo.exists() {
                tokio::fs::remove_dir_all(repo)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            tokio::fs::create_dir_all(repo)
                .await
                .map_err(|e| e.to_string())?;
            let fork = format!("{}/{}.git", self.remote, workspace.fork);
            let upstream = format!("{}/{}.git", self.remote, workspace.repo);
            for args in [
                &["init", "-q"][..],
                &["config", "user.name", &self.author_name],
                &["config", "user.email", &self.author_email],
                &["remote", "add", "origin", &fork],
                &["remote", "add", "upstream", &upstream],
            ] {
                self.git(repo, None, args).await?;
            }
            self.fetch(repo, token, &workspace.head).await?;
            self.fetch(repo, token, &workspace.base).await?;
            self.git(
                repo,
                None,
                &["checkout", "-q", "-B", &workspace.branch, &workspace.head],
            )
            .await?;
            let reference = format!("refs/heads/{}", workspace.branch);
            let tip = self
                .git(repo, Some(token), &["ls-remote", "origin", &reference])
                .await?;
            Ok(tip.split_whitespace().next().map(str::to_owned))
        })
    }

    fn commit_all<'a>(
        &'a self,
        repo: &'a Path,
        message: &'a str,
    ) -> BoxFut<'a, Result<bool, String>> {
        Box::pin(async move {
            if self
                .git(repo, None, &["status", "--porcelain"])
                .await?
                .is_empty()
            {
                return Ok(false);
            }
            self.git(repo, None, &["add", "-A"]).await?;
            self.git(repo, None, &["commit", "-q", "-m", message])
                .await?;
            Ok(true)
        })
    }

    fn head<'a>(&'a self, repo: &'a Path) -> BoxFut<'a, Result<String, String>> {
        Box::pin(self.git(repo, None, &["rev-parse", "HEAD"]))
    }

    fn diff<'a>(&'a self, repo: &'a Path, base: &'a str) -> BoxFut<'a, Result<DiffStats, String>> {
        Box::pin(async move {
            let summary = self
                .git(repo, None, &["diff", "--shortstat", base, "HEAD"])
                .await?;
            Ok(parse_shortstat(&summary))
        })
    }

    fn push<'a>(
        &'a self,
        workspace: &'a Workspace,
        repo: &'a Path,
        token: &'a str,
        expected: Option<&'a str>,
    ) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            let reference = format!("refs/heads/{}", workspace.branch);
            let lease = format!(
                "--force-with-lease={reference}:{}",
                expected.unwrap_or_default()
            );
            let target = format!("HEAD:{reference}");
            self.git(
                repo,
                Some(token),
                &["push", "-q", &lease, "origin", &target],
            )
            .await
            .map(drop)
        })
    }
}

/// Parses `git diff --shortstat`: ` 3 files changed, 10 insertions(+), 2 deletions(-)`.
fn parse_shortstat(summary: &str) -> DiffStats {
    let mut stats = DiffStats::default();
    for part in summary.split(',') {
        let mut words = part.split_whitespace();
        let (Some(count), Some(what)) = (words.next(), words.next()) else {
            continue;
        };
        let Ok(count) = count.parse() else { continue };
        match what.chars().next() {
            Some('f') => stats.files = count,
            Some('i') => stats.insertions = count,
            Some('d') => stats.deletions = count,
            _ => {}
        }
    }
    stats
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    pub(crate) fn sh(dir: &Path, script: &str) -> Result<String, String> {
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

    /// An upstream repo with two commits and a fork that has only the first.
    pub(crate) struct Remotes {
        pub dir: tempfile::TempDir,
        pub base: String,
        pub head: String,
    }

    impl Remotes {
        pub(crate) fn new() -> Result<Self, String> {
            let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
            let out = sh(
                dir.path(),
                "export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
                 git init -q -b main src && cd src
                 printf 'one\\n' > a.txt && git add a.txt && git commit -qm one && git rev-parse HEAD
                 printf 'one\\ntwo\\n' > a.txt && printf 'b\\n' > b.txt && git add -A && git commit -qm two && git rev-parse HEAD
                 mkdir -p ../owner ../bot
                 git clone -q --bare . ../owner/repo.git
                 git clone -q --bare . ../bot/repo.git
                 git -C ../bot/repo.git update-ref refs/heads/main HEAD~1",
            )?;
            let mut lines = out.lines().map(str::to_owned);
            Ok(Self {
                base: lines.next().unwrap_or_default(),
                head: lines.next().unwrap_or_default(),
                dir,
            })
        }

        pub(crate) fn git(&self) -> GitCli {
            GitCli {
                remote: format!("file://{}", self.dir.path().display()),
                author_name: "Pipelines Bot".into(),
                author_email: "bot@example.com".into(),
            }
        }

        pub(crate) fn workspace(&self, head: &str) -> Workspace {
            Workspace {
                repo: "owner/repo".into(),
                fork: "bot/repo".into(),
                branch: "run-1".into(),
                base: self.base.clone(),
                head: head.to_owned(),
            }
        }

        pub(crate) fn fork_branch(&self) -> Result<String, String> {
            sh(
                &self.dir.path().join("bot/repo.git"),
                "git rev-parse refs/heads/run-1",
            )
        }
    }

    fn checkout_dir(remotes: &Remotes) -> PathBuf {
        remotes.dir.path().join("work/repo")
    }

    #[tokio::test]
    async fn checks_out_head_from_upstream_when_the_fork_lacks_it_and_pushes_with_a_lease()
    -> Result<(), String> {
        let remotes = Remotes::new()?;
        let git = remotes.git();
        let workspace = remotes.workspace(&remotes.head);
        let repo = checkout_dir(&remotes);
        std::fs::create_dir_all(&repo).map_err(|e| e.to_string())?;
        std::fs::write(repo.join("stale.txt"), "left by the last job")
            .map_err(|e| e.to_string())?;

        let tip = git.checkout(&workspace, &repo, "token").await?;
        assert_eq!(tip, None, "the run branch doesn't exist yet");
        assert!(!repo.join("stale.txt").exists(), "the checkout is clean");
        assert_eq!(git.head(&repo).await?, remotes.head);
        assert_eq!(sh(&repo, "git branch --show-current")?, "run-1");
        assert!(
            sh(&repo, "git config --get-regexp extraheader").is_err(),
            "no token in the checkout"
        );
        assert_eq!(
            git.diff(&repo, &remotes.base).await?,
            DiffStats {
                files: 2,
                insertions: 2,
                deletions: 0
            }
        );

        assert!(!git.commit_all(&repo, "nothing").await?);
        std::fs::write(repo.join("c.txt"), "c\n").map_err(|e| e.to_string())?;
        assert!(
            git.commit_all(&repo, "implementer: leftover changes")
                .await?
        );
        assert_eq!(
            sh(&repo, "git log -1 --format=%an/%s")?,
            "Pipelines Bot/implementer: leftover changes"
        );
        let commit = git.head(&repo).await?;
        git.push(&workspace, &repo, "token", None).await?;
        assert_eq!(remotes.fork_branch()?, commit);

        let next = remotes.workspace(&commit);
        let tip = git.checkout(&next, &repo, "token").await?;
        assert_eq!(tip.as_deref(), Some(commit.as_str()));
        assert_eq!(git.head(&repo).await?, commit);
        Ok(())
    }

    #[tokio::test]
    async fn a_push_fails_when_the_branch_moved_since_checkout() -> Result<(), String> {
        let remotes = Remotes::new()?;
        let git = remotes.git();
        let workspace = remotes.workspace(&remotes.head);
        let repo = checkout_dir(&remotes);
        git.checkout(&workspace, &repo, "token").await?;
        git.push(&workspace, &repo, "token", None).await?;
        std::fs::write(repo.join("d.txt"), "d\n").map_err(|e| e.to_string())?;
        git.commit_all(&repo, "more").await?;
        let error = git
            .push(&workspace, &repo, "token", Some(&remotes.base))
            .await
            .err()
            .unwrap_or_default();
        assert!(
            error.contains("stale info") || error.contains("rejected"),
            "{error}"
        );
        assert_eq!(remotes.fork_branch()?, remotes.head);
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_commit_fails_the_checkout() -> Result<(), String> {
        let remotes = Remotes::new()?;
        let error = remotes
            .git()
            .checkout(
                &remotes.workspace(&"0".repeat(40)),
                &checkout_dir(&remotes),
                "token",
            )
            .await
            .err()
            .unwrap_or_default();
        assert!(error.contains("neither the fork nor upstream"), "{error}");
        Ok(())
    }

    #[test]
    fn shortstat_parses_every_shape() {
        assert_eq!(parse_shortstat(""), DiffStats::default());
        assert_eq!(
            parse_shortstat(" 1 file changed, 1 deletion(-)"),
            DiffStats {
                files: 1,
                insertions: 0,
                deletions: 1
            }
        );
        assert_eq!(
            parse_shortstat(" 3 files changed, 10 insertions(+), 2 deletions(-)"),
            DiffStats {
                files: 3,
                insertions: 10,
                deletions: 2
            }
        );
    }
}
