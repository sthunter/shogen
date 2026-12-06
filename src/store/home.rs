//! Where the store lives, and the debug-build guard that keeps dev builds
//! away from the real `~/.shogen`.

use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use crate::error::Error;

/// Resolve the Shogen home from the process environment.
///
/// `SHOGEN_HOME` if set and non-empty; otherwise `~/.shogen` in release builds.
/// Debug builds refuse to fall back, so `cargo run` can never touch the real store.
pub fn home_from_env() -> Result<PathBuf, Error> {
    resolve_home(
        std::env::var_os("SHOGEN_HOME"),
        dirs::home_dir(),
        cfg!(debug_assertions),
    )
}

/// The pure part of `home_from_env`, so tests can cover every case without
/// mutating the process environment (`set_var` is `unsafe` in edition 2024).
pub fn resolve_home(
    env_home: Option<OsString>,
    user_home: Option<PathBuf>,
    debug_build: bool,
) -> Result<PathBuf, Error> {
    // An empty SHOGEN_HOME counts as unset.
    let env_home = env_home.filter(|v| !v.is_empty());

    match env_home {
        Some(value) => {
            let path = PathBuf::from(value);
            std::path::absolute(&path).map_err(|source| Error::StoreIo { path, source })
        }
        None if debug_build => Err(Error::DevHomeUnset),
        None => match user_home {
            Some(home) => Ok(home.join(".shogen")),
            None => Err(Error::NoHomeDir),
        },
    }
}

/// Create `dir` (and any missing parents) with mode 0700. An existing
/// directory is left as it is.
pub(crate) fn ensure_private_dir(dir: &Path) -> Result<(), Error> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => Ok(()),
        Err(source) => Err(create_failure(dir, source, |p| std::fs::metadata(p))),
    }
}

/// Decide which error a failed create should report. `stat` is passed in so
/// tests can simulate a sandbox that denies the stat without a real sandbox.
///
/// A sandbox that hides a directory can deny the existence check, so the
/// recursive create runs `mkdir`, which fails with `AlreadyExists`. That case
/// is checked with a stat: a denied stat means the store is unreachable, and
/// a file in the way means it is not a directory.
fn create_failure(
    dir: &Path,
    source: io::Error,
    stat: impl FnOnce(&Path) -> io::Result<std::fs::Metadata>,
) -> Error {
    let path = dir.to_path_buf();
    match source.kind() {
        ErrorKind::PermissionDenied => Error::StoreUnreachable { path, source },
        ErrorKind::AlreadyExists => match stat(dir) {
            Err(denied) if denied.kind() == ErrorKind::PermissionDenied => {
                Error::StoreUnreachable {
                    path,
                    source: denied,
                }
            }
            Ok(meta) if !meta.is_dir() => Error::StoreNotDir { path },
            _ => Error::StoreIo { path, source },
        },
        _ => Error::StoreIo { path, source },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Case {
        name: &'static str,
        env: Option<&'static str>,
        user_home: Option<&'static str>,
        debug: bool,
        /// Ok(path) or Err(error code).
        want: Result<&'static str, &'static str>,
    }

    #[rustfmt::skip]
    const CASES: &[Case] = &[
        Case { name: "unset, debug",   env: None,            user_home: Some("/home/op"), debug: true,  want: Err("dev_home_unset") },
        Case { name: "empty, debug",   env: Some(""),        user_home: Some("/home/op"), debug: true,  want: Err("dev_home_unset") },
        Case { name: "unset, release", env: None,            user_home: Some("/home/op"), debug: false, want: Ok("/home/op/.shogen") },
        Case { name: "empty, release", env: Some(""),        user_home: Some("/home/op"), debug: false, want: Ok("/home/op/.shogen") },
        Case { name: "set, debug",     env: Some("/tmp/sh"), user_home: Some("/home/op"), debug: true,  want: Ok("/tmp/sh") },
        Case { name: "set, release",   env: Some("/tmp/sh"), user_home: Some("/home/op"), debug: false, want: Ok("/tmp/sh") },
        Case { name: "no user home",   env: None,            user_home: None,             debug: false, want: Err("no_home_dir") },
        Case { name: "set, no user",   env: Some("/tmp/sh"), user_home: None,             debug: false, want: Ok("/tmp/sh") },
    ];

    #[test]
    fn resolve_home_table() {
        for case in CASES {
            let got = resolve_home(
                case.env.map(OsString::from),
                case.user_home.map(PathBuf::from),
                case.debug,
            );
            match (got, case.want) {
                (Ok(path), Ok(want)) => assert_eq!(path, PathBuf::from(want), "{}", case.name),
                (Err(e), Err(code)) => assert_eq!(e.code(), code, "{}", case.name),
                (got, want) => panic!("{}: got {got:?}, want {want:?}", case.name),
            }
        }
    }

    #[test]
    fn relative_home_is_made_absolute() {
        let path = resolve_home(Some(OsString::from("rel/home")), None, true).unwrap();
        assert!(path.is_absolute());
        assert!(path.ends_with("rel/home"));
    }

    #[test]
    fn guard_message_is_exact() {
        assert_eq!(
            Error::DevHomeUnset.to_string(),
            "debug build: set SHOGEN_HOME to a scratch directory"
        );
    }

    fn io_err(kind: ErrorKind) -> io::Error {
        io::Error::from(kind)
    }

    #[test]
    fn create_failures_table() {
        let dir = PathBuf::from("/nonexistent/store");
        // The stat result is injected; `None` means the stat is never asked for.
        let cases: &[(&str, io::ErrorKind, Option<ErrorKind>, &str)] = &[
            (
                "create denied",
                ErrorKind::PermissionDenied,
                None,
                "store_unreachable",
            ),
            (
                "exists, stat denied",
                ErrorKind::AlreadyExists,
                Some(ErrorKind::PermissionDenied),
                "store_unreachable",
            ),
            (
                "exists, stat other error",
                ErrorKind::AlreadyExists,
                Some(ErrorKind::NotFound),
                "store_io",
            ),
            ("other create error", ErrorKind::Other, None, "store_io"),
        ];
        for (name, create_kind, stat_kind, want) in cases {
            let got = create_failure(&dir, io_err(*create_kind), |_| match stat_kind {
                Some(kind) => Err(io_err(*kind)),
                None => panic!("{name}: stat should not be asked for"),
            });
            assert_eq!(got.code(), *want, "{name}");
        }
    }

    #[test]
    fn unreachable_reports_the_stat_error_not_the_create_error() {
        let dir = PathBuf::from("/nonexistent/store");
        let got = create_failure(&dir, io_err(ErrorKind::AlreadyExists), |_| {
            Err(io_err(ErrorKind::PermissionDenied))
        });
        assert_eq!(got.code(), "store_unreachable");
        assert!(
            got.to_string().contains("process: permission denied."),
            "message should name the stat error: {got}"
        );
        assert!(
            !got.to_string().contains("File exists"),
            "message should not name the create error: {got}"
        );
    }

    #[test]
    fn create_denied_message_names_the_parent_not_only_the_sandbox() {
        let dir = PathBuf::from("/nonexistent/store");
        let got = create_failure(&dir, io_err(ErrorKind::PermissionDenied), |_| {
            panic!("stat should not be asked for")
        });
        assert_eq!(got.code(), "store_unreachable");
        let message = got.to_string();
        assert!(
            message.contains("can't be accessed or created by this process"),
            "{message}"
        );
        assert!(
            message.contains("check that the parent directory exists and is writable"),
            "{message}"
        );
    }

    #[test]
    fn existing_file_at_the_home_path_is_not_a_directory() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("shogen-home");
        std::fs::write(&file, b"not a dir").unwrap();
        let got = ensure_private_dir(&file).unwrap_err();
        assert_eq!(got.code(), "store_not_dir");
        assert!(
            got.to_string().ends_with("exists but is not a directory"),
            "{got}"
        );
    }
}
