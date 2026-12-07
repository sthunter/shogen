//! Running one declared command: an argv list, no shell, output to a file.
//!
//! The child's stdout and stderr both go to one file under `SHOGEN_HOME`,
//! not a pipe: there are no reader threads, and a child (or a grandchild it
//! left behind) can never block Shogen on a full pipe. Once the child exits
//! or is killed, the last [`OUTPUT_CAP`] bytes are read back and the file is
//! deleted. A file left by a run that was itself killed is removed by a later
//! run's [`sweep_stale`].

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::error::Error;

/// The most output kept from one run, in bytes: the end of it.
pub const OUTPUT_CAP: usize = 8 * 1024;

/// How often a running child is checked on.
const POLL: Duration = Duration::from_millis(50);

/// How one run ended.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// `None` when it was killed or never started.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration: Duration,
    /// Why it couldn't be started (or waited on).
    pub error: Option<String>,
    /// The last [`OUTPUT_CAP`] bytes of stdout and stderr, as text.
    pub output: String,
    /// Whether there was more output than `output` holds.
    pub truncated: bool,
}

/// The output file, deleted when this goes out of scope, whatever happened.
/// Only made for a file this run created, so it never deletes another's.
struct OutputFile(PathBuf);

impl Drop for OutputFile {
    fn drop(&mut self) {
        // Nothing to do if it is already gone.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Run `argv` in `dir`, with stdin closed and output to a file in
/// `scratch`. Killed after `timeout`; processes it started may outlive it.
/// `Err` only when the output file can't be written or read.
pub fn run(
    argv: &[String],
    dir: &Path,
    scratch: &Path,
    timeout: Duration,
) -> Result<Outcome, Error> {
    let (file, stdout) = create_output(scratch, unique_name)?;
    let io = |source| Error::StoreIo {
        path: file.0.clone(),
        source,
    };
    // A second handle on the same open file: both streams share one offset,
    // so their writes interleave instead of overwriting each other.
    let stderr = stdout.try_clone().map_err(io)?;

    let started = Instant::now();
    let (exit_code, timed_out, error) = match argv.split_first() {
        None => (None, false, Some("the command is empty".to_string())),
        Some((program, args)) => {
            let spawned = Command::new(program)
                .args(args)
                .current_dir(dir)
                .stdin(Stdio::null())
                .stdout(stdout)
                .stderr(stderr)
                .spawn();
            match spawned {
                Ok(child) => wait(child, started, timeout),
                Err(e) => (None, false, Some(e.to_string())),
            }
        }
    };
    let duration = started.elapsed();

    let (output, truncated) = tail(&file.0).map_err(io)?;
    Ok(Outcome {
        exit_code,
        timed_out,
        duration,
        error,
        output,
        truncated,
    })
}

/// Wait for `child` until `timeout` has passed since `started`, then kill it.
fn wait(
    mut child: std::process::Child,
    started: Instant,
    timeout: Duration,
) -> (Option<i32>, bool, Option<String>) {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (status.code(), false, None),
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return (
                    None,
                    false,
                    Some(format!("cannot wait for the command: {e}")),
                );
            }
        }
        let elapsed = started.elapsed();
        if elapsed >= timeout {
            // Either may fail if it exited just now; then there's nothing to kill.
            let _ = child.kill();
            let _ = child.wait();
            return (None, true, None);
        }
        std::thread::sleep(POLL.min(timeout - elapsed));
    }
}

/// How many names `create_output` tries before giving up.
const NAME_TRIES: usize = 100;

/// Create a new output file in `scratch` under the first name from `next`
/// that isn't taken. A name left by an earlier process with the same ID is
/// skipped, never reused or removed.
fn create_output(
    scratch: &Path,
    mut next: impl FnMut() -> String,
) -> Result<(OutputFile, File), Error> {
    let mut last = scratch.to_path_buf();
    for _ in 0..NAME_TRIES {
        let path = scratch.join(next());
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((OutputFile(path), file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = path,
            Err(source) => return Err(Error::StoreIo { path, source }),
        }
    }
    Err(Error::StoreIo {
        path: last,
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("no free output file name after {NAME_TRIES} tries"),
        ),
    })
}

/// Remove output files in `scratch` that no live run can own: last written
/// more than `older_than` ago. A run creates its file, writes to it for at
/// most its timeout and then deletes it, so a file older than the longest
/// timeout was left by a run that was killed (Ctrl-C, a crash). Errors are
/// ignored: a file another sweep removed first is fine, and a sweep never
/// stops a run.
pub fn sweep_stale(scratch: &Path, older_than: Duration) {
    let Ok(entries) = std::fs::read_dir(scratch) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("verify-") && name.ends_with(".out")) {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > older_than);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A name no other run uses: this process's ID and a per-process counter.
fn unique_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("verify-{}-{n}.out", std::process::id())
}

/// The last [`OUTPUT_CAP`] bytes of the file as text, and whether there was
/// more. Invalid UTF-8 (or a character cut by the cap) is replaced, and the
/// text is trimmed at the front to stay within the cap.
fn tail(path: &Path) -> std::io::Result<(String, bool)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let cap = OUTPUT_CAP as u64;
    file.seek(SeekFrom::Start(len.saturating_sub(cap)))?;
    let mut bytes = Vec::new();
    file.take(cap).read_to_end(&mut bytes)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if text.len() > OUTPUT_CAP {
        let mut cut = text.len() - OUTPUT_CAP;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text.drain(..cut);
    }
    Ok((text, len > cap))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_keeps_the_end_within_the_cap() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("out");
        // A multi-byte character straddling the cut, then the cap's worth of 'x'.
        let mut text = "start é".to_string();
        text.push_str(&"x".repeat(OUTPUT_CAP - 1));
        std::fs::write(&path, &text).unwrap();
        let (got, truncated) = tail(&path).unwrap();
        assert!(truncated);
        assert!(got.len() <= OUTPUT_CAP, "{}", got.len());
        assert!(got.ends_with('x'));
        assert!(!got.contains("start"));

        std::fs::write(&path, "short").unwrap();
        assert_eq!(tail(&path).unwrap(), ("short".to_string(), false));
    }

    #[test]
    fn a_taken_name_is_skipped_and_left_alone() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("a"), "someone else's").unwrap();
        let mut names = ["a", "a", "b"].into_iter().map(String::from);
        let (file, _) = create_output(dir.path(), || names.next().unwrap()).unwrap();
        assert_eq!(file.0, dir.path().join("b"));
        drop(file);
        assert!(!dir.path().join("b").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a")).unwrap(),
            "someone else's"
        );

        let err = create_output(dir.path(), || "a".to_string()).err().unwrap();
        assert_eq!(err.code(), "store_io");
    }

    #[test]
    fn sweep_removes_only_old_output_files() {
        let dir = tempfile::TempDir::new().unwrap();
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        for name in ["verify-1-0.out", "keep.txt"] {
            let f = File::create(dir.path().join(name)).unwrap();
            f.set_modified(hour_ago).unwrap();
        }
        File::create(dir.path().join("verify-2-0.out")).unwrap();
        sweep_stale(dir.path(), Duration::from_secs(60));
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["keep.txt", "verify-2-0.out"]);
        // A missing directory is not an error.
        sweep_stale(&dir.path().join("nope"), Duration::from_secs(60));
    }

    #[test]
    fn the_output_file_is_removed_even_when_the_program_is_missing() {
        let dir = tempfile::TempDir::new().unwrap();
        let argv = vec!["shogen-no-such-program-xyz".to_string()];
        let out = run(&argv, dir.path(), dir.path(), Duration::from_secs(5)).unwrap();
        assert!(out.error.is_some());
        assert_eq!(out.exit_code, None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
