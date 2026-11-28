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

    #[error(
        "no project found: pass --project, set SHOGEN_PROJECT, run inside a registered repo or directory, or set default_project in config.toml"
    )]
    NoProject,

    #[error("project not found: {name}")]
    ProjectNotFound { name: String },

    #[error("invalid name {name:?}: {reason}")]
    InvalidName { name: String, reason: String },

    #[error("repo {path} already belongs to project {owner}")]
    RepoOwned { path: String, owner: String },

    #[error("directory {path} already belongs to project {owner}")]
    DirOwned { path: String, owner: String },

    #[error("label {label:?} is already used in project {project}")]
    LabelTaken { label: String, project: String },

    #[error("{path} is not inside a git repository")]
    NotARepo { path: String },

    #[error("bad path {}: {reason}", path.display())]
    BadPath { path: PathBuf, reason: String },

    #[error("git failed: {message}")]
    GitFailed { message: String },

    #[error("invalid config at {}: {message}", path.display())]
    ConfigInvalid { path: PathBuf, message: String },

    #[error("bad reference {text:?}: {reason}")]
    BadRef { text: String, reason: String },

    #[error("invalid {field}: {message}")]
    InvalidValue { field: String, message: String },

    #[error("item not found: {id}")]
    ItemNotFound { id: String },

    #[error("{id} does not exist in this project")]
    UnknownTarget { id: String },

    #[error("{id} cannot depend on itself")]
    SelfEdge { id: String },

    #[error("dependency cycle: {}", path.join(" → "))]
    Cycle { path: Vec<String> },

    #[error("a {edge_type} edge from {from} to {to} is not allowed")]
    EdgeKindNotAllowed {
        edge_type: String,
        from: String,
        to: String,
    },

    #[error("{from} already has a {edge_type} edge that conflicts with {to}")]
    EdgeExists {
        edge_type: String,
        from: String,
        to: String,
    },

    #[error("only the operator can create an operator item (acting as {actor})")]
    OperatorOnly { actor: String },

    #[error(
        "{id} came from a plan, so it changes only through the plan: edit the plan file and re-import"
    )]
    PlanOwned { id: String },

    #[error("nothing to edit: pass at least one change flag")]
    NothingToEdit,

    #[error("the store holds an unreadable value: {message}")]
    StoreCorrupt { message: String },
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
            Error::NoProject => "no_project",
            Error::ProjectNotFound { .. } => "project_not_found",
            Error::InvalidName { .. } => "invalid_name",
            Error::RepoOwned { .. } => "repo_owned",
            Error::DirOwned { .. } => "dir_owned",
            Error::LabelTaken { .. } => "label_taken",
            Error::NotARepo { .. } => "not_a_repo",
            Error::BadPath { .. } => "bad_path",
            Error::GitFailed { .. } => "git_failed",
            Error::ConfigInvalid { .. } => "config_invalid",
            Error::BadRef { .. } => "bad_ref",
            Error::InvalidValue { .. } => "invalid_value",
            Error::ItemNotFound { .. } => "item_not_found",
            Error::UnknownTarget { .. } => "unknown_target",
            Error::SelfEdge { .. } => "self_edge",
            Error::Cycle { .. } => "cycle",
            Error::EdgeKindNotAllowed { .. } => "edge_kind_not_allowed",
            Error::EdgeExists { .. } => "edge_exists",
            Error::OperatorOnly { .. } => "operator_only",
            Error::PlanOwned { .. } => "plan_owned",
            Error::NothingToEdit => "nothing_to_edit",
            Error::StoreCorrupt { .. } => "store_corrupt",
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
            Error::StoreTooNew { .. } | Error::OperatorOnly { .. } | Error::PlanOwned { .. } => {
                ErrorKind::Refused
            }
            Error::Json(_) => ErrorKind::Internal,
            Error::NoProject | Error::ProjectNotFound { .. } => ErrorKind::NotFound,
            Error::InvalidName { .. }
            | Error::RepoOwned { .. }
            | Error::DirOwned { .. }
            | Error::LabelTaken { .. }
            | Error::NotARepo { .. }
            | Error::BadPath { .. }
            | Error::ConfigInvalid { .. } => ErrorKind::Validation,
            Error::GitFailed { .. } => ErrorKind::Internal,
            Error::BadRef { .. } | Error::NothingToEdit => ErrorKind::Usage,
            Error::ItemNotFound { .. } => ErrorKind::NotFound,
            Error::InvalidValue { .. }
            | Error::UnknownTarget { .. }
            | Error::SelfEdge { .. }
            | Error::Cycle { .. }
            | Error::EdgeKindNotAllowed { .. }
            | Error::EdgeExists { .. } => ErrorKind::Validation,
            Error::StoreCorrupt { .. } => ErrorKind::Internal,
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
            Error::ProjectNotFound { name } => json!({ "name": name }),
            Error::InvalidName { name, .. } => json!({ "name": name }),
            Error::RepoOwned { path, owner } | Error::DirOwned { path, owner } => {
                json!({ "path": path, "owner": owner })
            }
            Error::LabelTaken { label, project } => json!({ "label": label, "project": project }),
            Error::NotARepo { path } => json!({ "path": path }),
            Error::BadPath { path, .. } | Error::ConfigInvalid { path, .. } => {
                json!({ "path": path })
            }
            Error::BadRef { text, .. } => json!({ "text": text }),
            Error::InvalidValue { field, .. } => json!({ "field": field }),
            Error::ItemNotFound { id }
            | Error::UnknownTarget { id }
            | Error::SelfEdge { id }
            | Error::PlanOwned { id } => {
                json!({ "id": id })
            }
            Error::OperatorOnly { actor } => json!({ "actor": actor }),
            Error::Cycle { path } => json!({ "path": path }),
            Error::EdgeKindNotAllowed {
                edge_type,
                from,
                to,
            }
            | Error::EdgeExists {
                edge_type,
                from,
                to,
            } => json!({ "type": edge_type, "from": from, "to": to }),
            Error::DevHomeUnset
            | Error::NoHomeDir
            | Error::NoProject
            | Error::NothingToEdit
            | Error::StoreCorrupt { .. }
            | Error::GitFailed { .. }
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
