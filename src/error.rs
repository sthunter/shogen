//! The one error type for the library.
//!
//! Every variant has a stable string code (`code()`) that agents can branch on,
//! and a kind (`kind()`) that the binary maps to an exit code. When you add a
//! variant, the compiler makes you fill in all three matches below.

use std::path::PathBuf;

use serde_json::{Value, json};

/// Broad failure category. The binary maps each kind to a process exit code;
/// the library never deals in exit codes directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Exit 1: a bug, I/O failure or something unexpected.
    Internal,
    /// Exit 2: the caller used the CLI wrongly.
    Usage,
    /// Exit 3: the thing asked for doesn't exist.
    NotFound,
    /// Exit 4: the request is valid but the current state refuses it.
    Refused,
    /// Exit 5: input failed validation.
    Validation,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("debug build: set SHOGEN_HOME to a scratch directory")]
    DevHomeUnset,

    #[error("cannot determine the home directory; set SHOGEN_HOME")]
    NoHomeDir,

    /// Argument parsing failed. Only constructed by the binary, from clap's
    /// message, so `--json` callers get the usual error envelope.
    #[error("{message}")]
    Usage { message: String },

    #[error("I/O error at {}: {source}", path.display())]
    StoreIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("migration {version} failed: {source}")]
    MigrationFailed {
        version: u32,
        #[source]
        source: rusqlite::Error,
    },

    #[error("store is at schema version {found}; this build supports up to {supported}")]
    StoreTooNew { found: u32, supported: u32 },

    #[error("cannot serialize output: {0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    /// Stable machine-readable code. Part of the JSON contract: never rename one.
    pub fn code(&self) -> &'static str {
        match self {
            Error::DevHomeUnset => "dev_home_unset",
            Error::NoHomeDir => "no_home_dir",
            Error::Usage { .. } => "usage",
            Error::StoreIo { .. } => "store_io",
            Error::Db(_) => "store_io",
            Error::MigrationFailed { .. } => "migration_failed",
            Error::StoreTooNew { .. } => "store_too_new",
            Error::Json(_) => "internal",
        }
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::DevHomeUnset => ErrorKind::Usage,
            Error::NoHomeDir => ErrorKind::Internal,
            Error::Usage { .. } => ErrorKind::Usage,
            Error::StoreIo { .. } => ErrorKind::Internal,
            Error::Db(_) => ErrorKind::Internal,
            Error::MigrationFailed { .. } => ErrorKind::Internal,
            Error::StoreTooNew { .. } => ErrorKind::Refused,
            Error::Json(_) => ErrorKind::Internal,
        }
    }

    /// Structured extras for JSON output. Always an object (`{}` when there's
    /// nothing to add), so callers never have to handle `null`.
    pub fn details(&self) -> Value {
        match self {
            Error::StoreIo { path, .. } => json!({ "path": path }),
            Error::MigrationFailed { version, .. } => json!({ "version": version }),
            Error::StoreTooNew { found, supported } => {
                json!({ "found": found, "supported": supported })
            }
            Error::DevHomeUnset
            | Error::NoHomeDir
            | Error::Usage { .. }
            | Error::Db(_)
            | Error::Json(_) => json!({}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_is_always_an_object() {
        let errors = [
            Error::DevHomeUnset,
            Error::NoHomeDir,
            Error::Usage {
                message: "bad".into(),
            },
            Error::StoreIo {
                path: PathBuf::from("/x"),
                source: std::io::Error::other("boom"),
            },
            Error::Db(rusqlite::Error::InvalidQuery),
            Error::MigrationFailed {
                version: 2,
                source: rusqlite::Error::InvalidQuery,
            },
            Error::StoreTooNew {
                found: 9,
                supported: 1,
            },
        ];
        for e in &errors {
            assert!(
                e.details().is_object(),
                "{} details not an object",
                e.code()
            );
        }
    }
}
