//! Running one declared command: an argv list, no shell, output to a file.
//!
//! The child's stdout and stderr both go to one file under `SHOGEN_HOME`,
//! not a pipe: there are no reader threads, and a child (or a grandchild it
//! left behind) can never block Shogen on a full pipe. Once the child exits
//! or is killed, the last [`OUTPUT_CAP`] bytes are read back and the file is
//! deleted.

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
    let file = OutputFile(scratch.join(unique_name()));
    let io = |source| Error::StoreIo {
        path: file.0.clone(),
        source,
    };
    let stdout = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file.0)
        .map_err(io)?;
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
    fn the_output_file_is_removed_even_when_the_program_is_missing() {
        let dir = tempfile::TempDir::new().unwrap();
        let argv = vec!["shogen-no-such-program-xyz".to_string()];
        let out = run(&argv, dir.path(), dir.path(), Duration::from_secs(5)).unwrap();
        assert!(out.error.is_some());
        assert_eq!(out.exit_code, None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
