//! Read-only git shell-outs. Child processes get an argv list and never go
//! through a shell, and nothing here changes a repository.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::derive::Snapshot;
use crate::derive::githeads::{self, GitFacts, Merged, MergedKey};
use crate::error::Error;
use crate::model::State;

/// The main repo root for any directory inside a repo or one of its
/// worktrees; `None` when `dir` isn't in a git repo.
///
/// `--git-common-dir` is the main repo's `.git` even when run from a
/// worktree, so its parent is the main root. Bare repos (no `.git` leaf)
/// have no working tree to register, so they count as "not a repo".
pub fn main_repo_root(dir: &Path) -> Result<Option<PathBuf>, Error> {
    let output = match Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
    {
        Ok(output) => output,
        // No git installed: nothing can be a repo, and directory-based
        // projects should keep working.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(Error::GitFailed {
                message: e.to_string(),
            });
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("not a git repository") {
            return Ok(None);
        }
        return Err(Error::GitFailed {
            message: stderr.trim().to_string(),
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let common_dir = PathBuf::from(stdout.trim());
    if common_dir.file_name().is_none_or(|n| n != ".git") {
        return Ok(None);
    }
    let Some(root) = common_dir.parent() else {
        return Ok(None);
    };
    root.canonicalize().map(Some).map_err(|e| Error::GitFailed {
        message: format!("cannot resolve {}: {e}", root.display()),
    })
}

// ------------------------------------------------------- HEAD, status, merged
//
// Everything below is read-only: `rev-parse`, `status --porcelain` and
// `merge-base --is-ancestor`. Each runs with an argv list, never a shell.

/// Run `git -C dir <args>`. `Ok(None)` when git isn't installed.
fn git_output(dir: &Path, args: &[&str]) -> Result<Option<std::process::Output>, Error> {
    match Command::new("git").arg("-C").arg(dir).args(args).output() {
        Ok(output) => Ok(Some(output)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::GitFailed {
            message: e.to_string(),
        }),
    }
}

fn failed(output: &std::process::Output) -> Error {
    Error::GitFailed {
        message: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    }
}

/// The full hash of HEAD in `dir`. `None` when there is nothing to record:
/// git isn't installed, or the repo has no commits yet.
pub fn head(dir: &Path) -> Result<Option<String>, Error> {
    let Some(output) = git_output(dir, &["rev-parse", "--verify", "--quiet", "HEAD"])? else {
        return Ok(None);
    };
    if output.status.success() {
        return Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ));
    }
    // `--quiet` makes an unborn HEAD exit 1 with no message; anything else is a real failure.
    if output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(None);
    }
    Err(failed(&output))
}

/// The top of the working tree `dir` is in: the repo root, or a worktree's
/// own root. `None` outside a repo (or with no git installed).
pub fn toplevel(dir: &Path) -> Result<Option<PathBuf>, Error> {
    let Some(output) = git_output(dir, &["rev-parse", "--show-toplevel"])? else {
        return Ok(None);
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("not a git repository") || stderr.contains("must be run in a work tree")
        {
            return Ok(None);
        }
        return Err(failed(&output));
    }
    let top = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    top.canonicalize().map(Some).map_err(|e| Error::GitFailed {
        message: format!("cannot resolve {}: {e}", top.display()),
    })
}

/// The paths `git status --porcelain` lists (modified, staged and untracked),
/// empty when the tree is clean.
pub fn dirty_paths(dir: &Path) -> Result<Vec<String>, Error> {
    let Some(output) = git_output(dir, &["status", "--porcelain"])? else {
        return Ok(Vec::new());
    };
    if !output.status.success() {
        return Err(failed(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim_end().to_string())
        .filter(|line| !line.is_empty())
        .collect())
}

/// Where a session's git calls run, and which repo they belong to.
#[derive(Debug, Clone)]
pub struct Workspace {
    /// The repo's label in the project (`repo_id`).
    pub repo: String,
    /// The main repo root.
    pub repo_path: PathBuf,
    /// The directory HEAD and status are read in: the session's own
    /// worktree, or the repo root.
    pub work_dir: PathBuf,
}

/// The repo a command in `cwd` works in, or `None` for a project with no
/// repo, which makes no git call at all.
///
/// With several repos, `cwd` must be inside one of them (or a worktree of
/// one). With a single repo, a `cwd` outside it falls back to the repo root.
/// With several repos and a `cwd` in none of them, there is nothing to pick,
/// so nothing is recorded.
pub fn workspace(
    conn: &rusqlite::Connection,
    project: &crate::model::Project,
    cwd: &Path,
) -> Result<Option<Workspace>, Error> {
    let repos = crate::store::projects::repos_of(conn, project.id)?;
    if repos.is_empty() {
        return Ok(None);
    }
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    if let Some(root) = main_repo_root(&cwd)?
        && let Some(repo) = repos.iter().find(|r| Path::new(&r.path) == root)
    {
        return Ok(Some(Workspace {
            repo: repo.label.clone(),
            repo_path: root,
            work_dir: cwd,
        }));
    }
    match repos.as_slice() {
        // A repo that was moved or deleted (or sits on an unmounted volume)
        // has nothing to read: record nothing rather than fail the command.
        [only] if !Path::new(&only.path).is_dir() => Ok(None),
        [only] => Ok(Some(Workspace {
            repo: only.label.clone(),
            repo_path: PathBuf::from(&only.path),
            work_dir: PathBuf::from(&only.path),
        })),
        _ => Ok(None),
    }
}

/// Ask git whether each done `merged`-checked item's done HEAD is in its
/// merge target, once per command. The target is resolved once per
/// (repo, target) pair, then each HEAD is tested with
/// `merge-base --is-ancestor`. Items that aren't done, have no recorded
/// done HEAD or don't list `merged` cause no git call.
pub fn probe_merged(snapshot: &Snapshot) -> GitFacts {
    let mut wanted: BTreeSet<MergedKey> = BTreeSet::new();
    for item in snapshot.items.values() {
        if item.state != State::Done || !item.checks.iter().any(|c| c == "merged") {
            continue;
        }
        let Some(done) = githeads::item_git(snapshot, &item.id).and_then(|g| g.done) else {
            continue;
        };
        wanted.insert(MergedKey {
            repo_path: done.repo_path,
            head: done.head,
            target: githeads::merge_target(snapshot, item),
        });
    }

    let mut targets: BTreeMap<(String, String), Result<String, String>> = BTreeMap::new();
    let mut merged = BTreeMap::new();
    for key in wanted {
        let resolved = targets
            .entry((key.repo_path.clone(), key.target.clone()))
            .or_insert_with(|| resolve_target(Path::new(&key.repo_path), &key.target));
        let answer = match resolved {
            Ok(target_sha) => is_ancestor(Path::new(&key.repo_path), &key.head, target_sha),
            Err(why) => Merged::Unknown(why.clone()),
        };
        merged.insert(key, answer);
    }
    GitFacts { merged }
}

/// Ask git about one (repo, commit, target) triple, for a commit recorded
/// just now that no snapshot has seen yet.
pub fn probe_key(key: &MergedKey) -> Merged {
    let repo = Path::new(&key.repo_path);
    match resolve_target(repo, &key.target) {
        Ok(target_sha) => is_ancestor(repo, &key.head, &target_sha),
        Err(why) => Merged::Unknown(why),
    }
}

/// The commit a branch name points at, as a hash.
fn resolve_target(repo: &Path, target: &str) -> Result<String, String> {
    // A name that starts with '-' could be read as an option.
    if target.starts_with('-') {
        return Err(format!("{target:?} is not a usable branch name"));
    }
    let spec = format!("{target}^{{commit}}");
    match git_output(repo, &["rev-parse", "--verify", "--quiet", &spec]) {
        Ok(Some(out)) if out.status.success() => {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        }
        Ok(Some(_)) => Err(format!("branch {target} not found in {}", repo.display())),
        Ok(None) => Err("git is not installed".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

fn is_ancestor(repo: &Path, head: &str, target_sha: &str) -> Merged {
    match git_output(repo, &["merge-base", "--is-ancestor", head, target_sha]) {
        Ok(Some(out)) => match out.status.code() {
            Some(0) => Merged::Yes,
            Some(1) => Merged::No,
            _ => Merged::Unknown(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        },
        Ok(None) => Merged::Unknown("git is not installed".to_string()),
        Err(e) => Merged::Unknown(e.to_string()),
    }
}
