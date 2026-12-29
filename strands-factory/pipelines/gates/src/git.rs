//! The repository: a bare cache the runner fetches commits into, checkouts of those commits, and
//! the diff the gates measure.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Output;

use crate::exec::Sandbox;

/// A failed git call.
#[derive(Debug, thiserror::Error)]
#[error("git {args}: {message}")]
pub struct GitError {
    args: String,
    message: String,
}

/// A bare repository the runner owns, with worktrees for each commit it checks.
#[derive(Clone, Debug)]
pub struct Repo {
    git_dir: PathBuf,
    sandbox: Sandbox,
}

/// One changed file, from the base to the head.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    /// Repository-relative path on the head side (the old path for a deletion).
    pub path: String,
    /// Whether the file is new.
    pub added: bool,
    /// Whether the file was deleted.
    pub deleted: bool,
    /// Head-side line numbers added or modified, 1-based.
    pub lines: BTreeSet<u32>,
}

/// The change under test.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    /// Every changed file, by path.
    pub files: BTreeMap<String, ChangedFile>,
}

impl Diff {
    /// Every changed path.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    /// Parses `git diff -U0 --no-renames` output.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut files = BTreeMap::new();
        let mut current: Option<ChangedFile> = None;
        let mut old_path: Option<String> = None;
        for line in text.lines() {
            if line.starts_with("diff --git ") {
                if let Some(file) = current.take() {
                    files.insert(file.path.clone(), file);
                }
                old_path = None;
                current = Some(ChangedFile {
                    path: diff_git_path(line).unwrap_or_default(),
                    added: false,
                    deleted: false,
                    lines: BTreeSet::new(),
                });
                continue;
            }
            let Some(file) = current.as_mut() else {
                continue;
            };
            if line.starts_with("new file mode") {
                file.added = true;
            } else if line.starts_with("deleted file mode") {
                file.deleted = true;
            } else if let Some(path) = line.strip_prefix("--- ") {
                old_path = path.strip_prefix("a/").map(unquote);
            } else if let Some(path) = line.strip_prefix("+++ ") {
                match path.strip_prefix("b/") {
                    Some(path) => file.path = unquote(path),
                    None => {
                        if let Some(old) = &old_path {
                            file.path.clone_from(old);
                        }
                    }
                }
            } else if let Some(hunk) = line.strip_prefix("@@ ")
                && let Some((start, count)) = hunk_new_range(hunk)
            {
                file.lines.extend(start..start + count);
            }
        }
        if let Some(file) = current {
            files.insert(file.path.clone(), file);
        }
        Self { files }
    }
}

/// The `b/` path of a `diff --git a/x b/x` line (used when the file has no `+++` header, such as
/// a binary or mode-only change).
fn diff_git_path(line: &str) -> Option<String> {
    let rest = line.strip_prefix("diff --git ")?;
    let index = rest.rfind(" b/")?;
    Some(unquote(&rest[index + 3..]))
}

fn unquote(path: &str) -> String {
    path.trim_matches('"').to_owned()
}

/// The `+start,count` range of a hunk header's new side.
fn hunk_new_range(hunk: &str) -> Option<(u32, u32)> {
    let new = hunk.split(' ').find_map(|part| part.strip_prefix('+'))?;
    let (start, count) = match new.split_once(',') {
        Some((start, count)) => (start.parse().ok()?, count.parse().ok()?),
        None => (new.parse().ok()?, 1),
    };
    Some((start, count))
}

impl Repo {
    /// The bare repository at `git_dir`, created if missing.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when it can't be created.
    pub fn open(git_dir: &Path, sandbox: &Sandbox) -> Result<Self, GitError> {
        let repo = Self {
            git_dir: git_dir.to_path_buf(),
            sandbox: sandbox.clone(),
        };
        if !git_dir.join("HEAD").is_file() {
            sandbox.create_dir(git_dir).map_err(|e| GitError {
                args: "init".into(),
                message: e.to_string(),
            })?;
            repo.git(&["init", "--bare", "--quiet"])?;
        }
        repo.mirror(&["init", "--bare", "--quiet"])?;
        Ok(repo)
    }

    /// Makes the same change to the exec session's mirror of the cache, when there is one.
    fn mirror(&self, args: &[&str]) -> Result<(), GitError> {
        self.sandbox
            .mirror_git(&self.git_dir, args)
            .map_err(|e| GitError {
                args: args.join(" "),
                message: e.to_string(),
            })
    }

    fn git(&self, args: &[&str]) -> Result<String, GitError> {
        let output = self.git_output(args)?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn git_output(&self, args: &[&str]) -> Result<Output, GitError> {
        let output = self
            .sandbox
            .command("git")
            .arg("--git-dir")
            .arg(&self.git_dir)
            .args([
                "-c",
                "core.quotePath=false",
                "-c",
                "advice.detachedHead=false",
            ])
            .args(args)
            .output()
            .map_err(|e| GitError {
                args: args.join(" "),
                message: e.to_string(),
            })?;
        if !output.status.success() {
            return Err(GitError {
                args: args.join(" "),
                message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        Ok(output)
    }

    /// The bare repository's directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.git_dir
    }

    /// Fetches `revs` (commit ids or refs) from `url`.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when the fetch fails.
    pub fn fetch(&self, url: &str, revs: &[&str]) -> Result<(), GitError> {
        let mut args = vec![
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            url,
        ];
        args.extend(revs);
        self.git(&args)?;
        self.mirror(&args)
    }

    /// Whether `commit` is present.
    /// Whether the exec session's mirror holds `commit` too (always, without one).
    #[must_use]
    pub fn mirror_has(&self, commit: &str) -> bool {
        self.mirror(&["cat-file", "-e", &format!("{commit}^{{commit}}")])
            .is_ok()
    }

    #[must_use]
    pub fn has(&self, commit: &str) -> bool {
        self.git(&["cat-file", "-e", &format!("{commit}^{{commit}}")])
            .is_ok()
    }

    /// The full id of `rev`.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when `rev` doesn't name a commit.
    pub fn resolve(&self, rev: &str) -> Result<String, GitError> {
        Ok(self
            .git(&["rev-parse", "--verify", &format!("{rev}^{{commit}}")])?
            .trim()
            .to_owned())
    }

    /// The best common ancestor of `a` and `b`.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when they share no history.
    pub fn merge_base(&self, a: &str, b: &str) -> Result<String, GitError> {
        Ok(self.git(&["merge-base", a, b])?.trim().to_owned())
    }

    /// The change from `base` to `head`, each file once (renames as a deletion and an addition).
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when the diff fails.
    pub fn diff(&self, base: &str, head: &str) -> Result<Diff, GitError> {
        let text = self.git(&[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            "--unified=0",
            base,
            head,
        ])?;
        Ok(Diff::parse(&text))
    }

    /// The commits after `base` up to `head`, oldest first, along the first-parent line.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when the walk fails.
    pub fn commits(&self, base: &str, head: &str) -> Result<Vec<String>, GitError> {
        Ok(self
            .git(&[
                "rev-list",
                "--reverse",
                "--first-parent",
                &format!("{base}..{head}"),
            ])?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// `path`'s content at `commit`, or `None` when it doesn't exist there.
    #[must_use]
    pub fn show(&self, commit: &str, path: &str) -> Option<String> {
        self.git(&["show", &format!("{commit}:{path}")]).ok()
    }

    /// Adds a detached worktree of `commit` at `dir`.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when the checkout fails.
    pub fn worktree(&self, commit: &str, dir: &Path) -> Result<(), GitError> {
        let dir_text = dir.display().to_string();
        let args = ["worktree", "add", "--quiet", "--detach", &dir_text, commit];
        self.git(&args)?;
        self.mirror(&args)
    }

    /// Forgets worktrees whose directories are gone.
    pub fn prune_worktrees(&self) {
        let _ = self.git(&["worktree", "prune"]);
        let _ = self.mirror(&["worktree", "prune"]);
    }

    /// Writes the diff from `base` to `head` to `out` (for tools that read a patch file).
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when the diff fails or the file can't be written.
    pub fn write_patch(&self, base: &str, head: &str, out: &Path) -> Result<(), GitError> {
        let output = self.git_output(&["diff", "--no-color", "--no-ext-diff", base, head])?;
        self.sandbox
            .write_file(out, &output.stdout)
            .map_err(|e| GitError {
                args: "diff > patch".into(),
                message: e.to_string(),
            })
    }

    /// `files changed, insertions, deletions` from `base` to `head`.
    ///
    /// # Errors
    ///
    /// Returns a [`GitError`] when the diff fails.
    pub fn numstat(&self, base: &str, head: &str) -> Result<(u32, u32, u32), GitError> {
        let text = self.git(&["diff", "--numstat", "--no-renames", base, head])?;
        let mut totals = (0, 0, 0);
        for line in text.lines() {
            let mut parts = line.split('\t');
            totals.0 += 1;
            totals.1 += parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            totals.2 += parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
        Ok(totals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_added_modified_and_deleted_files_with_head_side_lines() {
        let text = "\
diff --git a/src/a.py b/src/a.py
index 1..2 100644
--- a/src/a.py
+++ b/src/a.py
@@ -3 +3,2 @@ def f():
-    return 1
+    x = 1
+    return x
@@ -10,2 +11,0 @@
-gone
-gone
@@ -20 +19 @@
-a
+b
diff --git a/new.txt b/new.txt
new file mode 100644
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,3 @@
+1
+2
+3
diff --git a/old.txt b/old.txt
deleted file mode 100644
--- a/old.txt
+++ /dev/null
@@ -1 +0,0 @@
-x
diff --git a/logo.png b/logo.png
new file mode 100644
Binary files /dev/null and b/logo.png differ
";
        let diff = Diff::parse(text);
        assert_eq!(diff.paths(), ["logo.png", "new.txt", "old.txt", "src/a.py"]);
        assert_eq!(
            diff.files["src/a.py"],
            ChangedFile {
                path: "src/a.py".into(),
                added: false,
                deleted: false,
                lines: BTreeSet::from([3, 4, 19]),
            }
        );
        assert_eq!(diff.files["new.txt"].lines, BTreeSet::from([1, 2, 3]));
        assert!(diff.files["new.txt"].added);
        assert!(diff.files["old.txt"].deleted);
        assert!(diff.files["old.txt"].lines.is_empty());
        assert!(diff.files["logo.png"].added);
    }

    #[test]
    fn hunk_ranges_default_to_one_line() {
        assert_eq!(hunk_new_range("-1 +7 @@"), Some((7, 1)));
        assert_eq!(hunk_new_range("-1,2 +7,0 @@"), Some((7, 0)));
        assert_eq!(hunk_new_range("garbage"), None);
    }
}
