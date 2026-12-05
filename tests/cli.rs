//! CLI integration tests: drive the real debug binary against a temp home.

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

/// The binary with a fresh temp SHOGEN_HOME. Returns the TempDir so it lives
/// as long as the test (dropping it deletes the directory).
fn shogen() -> (Command, TempDir) {
    let home = TempDir::new().unwrap();
    let mut cmd = Command::cargo_bin("shogen").unwrap();
    cmd.env("SHOGEN_HOME", home.path());
    (cmd, home)
}

/// The binary with SHOGEN_HOME removed. `.cargo/config.toml` exports it to
/// test processes, so it has to be removed explicitly.
fn shogen_without_home() -> Command {
    let mut cmd = Command::cargo_bin("shogen").unwrap();
    cmd.env_remove("SHOGEN_HOME");
    cmd
}

fn stdout_json(output: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).expect("stdout is JSON")
}

#[test]
fn no_args_prints_usage() {
    let (mut cmd, _home) = shogen();
    let out = cmd.assert().success().get_output().clone();
    insta::assert_snapshot!(String::from_utf8(out.stdout).unwrap());
}

#[test]
fn no_args_json_prints_usage() {
    let (mut cmd, _home) = shogen();
    let out = cmd.arg("--json").assert().success().get_output().clone();
    let mut value = stdout_json(&out);
    // Keep the snapshot stable across version bumps.
    value["version"] = "[version]".into();
    insta::assert_json_snapshot!(value);
}

#[test]
fn no_args_does_not_create_a_store() {
    let (mut cmd, home) = shogen();
    cmd.assert().success();
    assert!(!home.path().join("store.db").exists());
}

#[test]
fn version_prints_version() {
    let (mut cmd, _home) = shogen();
    cmd.arg("--version")
        .assert()
        .success()
        .stdout(format!("shogen {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn debug_build_without_home_exits_with_guard_message() {
    shogen_without_home()
        .assert()
        .code(2)
        .stdout("")
        .stderr("error: debug build: set SHOGEN_HOME to a scratch directory\n");
}

#[test]
fn debug_build_with_empty_home_is_refused() {
    shogen_without_home()
        .env("SHOGEN_HOME", "")
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "debug build: set SHOGEN_HOME to a scratch directory",
        ));
}

#[test]
fn json_error_shape_guard() {
    let out = shogen_without_home()
        .arg("--json")
        .assert()
        .code(2)
        .stderr("")
        .get_output()
        .clone();
    insta::assert_json_snapshot!(stdout_json(&out));
}

#[test]
fn json_error_shape_usage() {
    let (mut cmd, _home) = shogen();
    let out = cmd
        .args(["bogus", "--json"])
        .assert()
        .code(2)
        .stderr("")
        .get_output()
        .clone();
    insta::assert_json_snapshot!(stdout_json(&out));
}

/// A directory set to mode 000, restored to 0700 on drop, so a panic in the
/// test still lets `TempDir` remove it. Declare it after the `TempDir` so it
/// drops first.
#[cfg(unix)]
struct LockedDir(std::path::PathBuf);

#[cfg(unix)]
impl LockedDir {
    fn new(dir: std::path::PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        LockedDir(dir)
    }
}

#[cfg(unix)]
impl Drop for LockedDir {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        // Errors can't be reported from drop; the TempDir cleanup shows any leftover.
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

#[cfg(unix)]
#[test]
fn json_error_shape_store_unreachable() {
    // A home under a mode-000 parent: this process can't stat or create it,
    // the same failure as a harness sandbox that hides `~`.
    let tmp = TempDir::new().unwrap();
    let parent = tmp.path().join("locked");
    std::fs::create_dir(&parent).unwrap();
    let _locked = LockedDir::new(parent.clone());
    if std::fs::create_dir(parent.join("probe")).is_ok() {
        // Root ignores the mode; nothing to test here.
        eprintln!("skipped: mode 000 does not restrict this process (running as root?)");
        return;
    }
    let home = parent.join("shogen-home");
    let output = Command::cargo_bin("shogen")
        .unwrap()
        .env("SHOGEN_HOME", &home)
        .args(["--json", "status"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let mut value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout is JSON");
    // The temp path differs per run; keep the shape and the code.
    let home_text = home.display().to_string();
    let message = value["error"]["message"]
        .as_str()
        .unwrap()
        .replace(&home_text, "[home]");
    value["error"]["message"] = message.into();
    value["error"]["details"]["path"] = "[home]".into();
    insta::assert_json_snapshot!(value);
}

#[test]
fn usage_error_in_text_mode_goes_to_stderr() {
    let (mut cmd, _home) = shogen();
    cmd.arg("bogus")
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::contains("bogus"));
}
