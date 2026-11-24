//! Read-only git shell-outs. Child processes get an argv list and never go
//! through a shell, and nothing here changes a repository.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::Error;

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
    root.canonicalize()
        .map(Some)
        .map_err(|e| Error::GitFailed {
            message: format!("cannot resolve {}: {e}", root.display()),
        })
}
