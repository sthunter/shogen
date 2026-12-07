//! The one error type for the library.
//!
//! Every variant has a stable string code (`code()`) that agents can branch on,
//! and a kind (`kind()`) that the binary maps to an exit code. When you add a
//! variant, the compiler makes you fill in all three matches below.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::plan::Problem;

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

    /// The store directory or a file in it (the database, `-wal`, `-shm`) exists
    /// or was to be created, but this process can't access or write it. Usually
    /// a harness sandbox that hides `~`. The message tells the operator or agent
    /// to ask the harness for access, or to retry outside the sandbox.
    #[error(
        "store at {} can't be accessed or created by this process: {source}. A harness sandbox may be hiding it: request permission to read and write {} (for example `agy --add-dir {}`), or retry the command outside the sandbox. Otherwise check that the parent directory exists and is writable",
        path.display(),
        path.display(),
        path.display()
    )]
    StoreUnreachable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{} exists but is not a directory", path.display())]
    StoreNotDir { path: PathBuf },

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

    #[error(
        "refusing to attach {path}: every folder beneath it would resolve to this project; set default_project in config.toml instead"
    )]
    FolderTooBroad { path: String },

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

    #[error("only the operator can {action} (acting as {actor})")]
    OperatorOnly { action: String, actor: String },

    #[error(
        "{id} came from a plan, so it changes only through the plan: edit the plan file and re-import"
    )]
    PlanOwned { id: String },

    #[error(
        "{id} is already claimed by {} (since {})",
        owner.as_deref().unwrap_or("unknown"),
        claimed_at.as_deref().unwrap_or("unknown")
    )]
    AlreadyClaimed {
        id: String,
        owner: Option<String>,
        claimed_at: Option<String>,
    },

    #[error(
        "cannot {verb} {id}: state is {state} (allowed: {})",
        format_allowed(allowed)
    )]
    InvalidTransition {
        id: String,
        verb: &'static str,
        state: &'static str,
        allowed: Vec<&'static str>,
    },

    #[error("{id} is not ready: {}", reasons.join("; "))]
    NotReady { id: String, reasons: Vec<String> },

    #[error("handoff text cannot be empty")]
    EmptyHandoff,

    #[error("{verb} {id} requires a handoff (pass --handoff - or --handoff-file <path>)")]
    HandoffRequired { id: String, verb: &'static str },

    #[error("{verb} {id} requires --reason ({why})")]
    ReasonRequired {
        id: String,
        verb: &'static str,
        why: String,
    },

    #[error("plan not found: {id}")]
    PlanNotFound { id: String },

    #[error("cannot approve {id}: {} item(s) not yet accepted ({})", items.len(), items.join(", "))]
    PlanNotFinished { id: String, items: Vec<String> },

    #[error(
        "cannot mark {id} done: the worktree has uncommitted changes ({}); commit them, or pass --allow-dirty with --reason",
        paths.join(", ")
    )]
    DirtyWorktree { id: String, paths: Vec<String> },

    #[error("the plan has {} validation error(s):\n{}", errors.len(), format_problems(errors))]
    PlanInvalid { errors: Vec<Problem> },

    #[error("nothing to edit: pass at least one change flag")]
    NothingToEdit,

    #[error("the store holds an unreadable value: {message}")]
    StoreCorrupt { message: String },

    #[error("{id} declares no verify commands; they come from the plan's verify key")]
    NoVerifyCommands { id: String },

    /// At least one declared command failed. Every run was recorded first.
    #[error("{}", format_verify_failed(id, runs))]
    VerifyFailed {
        id: String,
        runs: Vec<crate::verify::RunReport>,
    },
}

impl Error {
    /// Stable machine-readable code. Part of the JSON contract: never rename one.
    pub fn code(&self) -> &'static str {
        match self {
            Error::DevHomeUnset => "dev_home_unset",
            Error::NoHomeDir => "no_home_dir",
            Error::Usage { .. } => "usage",
            Error::StoreIo { .. } => "store_io",
            Error::StoreUnreachable { .. } => "store_unreachable",
            Error::StoreNotDir { .. } => "store_not_dir",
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
            Error::FolderTooBroad { .. } => "folder_too_broad",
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
            Error::AlreadyClaimed { .. } => "already_claimed",
            Error::InvalidTransition { .. } => "invalid_transition",
            Error::NotReady { .. } => "not_ready",
            Error::EmptyHandoff => "empty_handoff",
            Error::HandoffRequired { .. } => "handoff_required",
            Error::ReasonRequired { .. } => "reason_required",
            Error::PlanNotFound { .. } => "plan_not_found",
            Error::PlanNotFinished { .. } => "plan_not_finished",
            Error::DirtyWorktree { .. } => "dirty_worktree",
            Error::PlanInvalid { .. } => "plan_invalid",
            Error::NothingToEdit => "nothing_to_edit",
            Error::StoreCorrupt { .. } => "store_corrupt",
            Error::NoVerifyCommands { .. } => "no_verify_commands",
            Error::VerifyFailed { .. } => "verify_failed",
        }
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::DevHomeUnset => ErrorKind::Usage,
            Error::NoHomeDir => ErrorKind::Internal,
            Error::Usage { .. } => ErrorKind::Usage,
            Error::StoreIo { .. } => ErrorKind::Internal,
            Error::StoreUnreachable { .. } => ErrorKind::Internal,
            Error::StoreNotDir { .. } => ErrorKind::Internal,
            Error::Db(_) => ErrorKind::Internal,
            Error::MigrationFailed { .. } => ErrorKind::Internal,
            Error::StoreTooNew { .. }
            | Error::OperatorOnly { .. }
            | Error::PlanOwned { .. }
            | Error::AlreadyClaimed { .. }
            | Error::InvalidTransition { .. }
            | Error::PlanNotFinished { .. }
            | Error::DirtyWorktree { .. }
            | Error::NotReady { .. }
            | Error::FolderTooBroad { .. } => ErrorKind::Refused,
            Error::PlanNotFound { .. } => ErrorKind::NotFound,
            Error::PlanInvalid { .. } => ErrorKind::Validation,
            Error::Json(_) => ErrorKind::Internal,
            Error::NoProject | Error::ProjectNotFound { .. } => ErrorKind::NotFound,
            Error::InvalidName { .. }
            | Error::RepoOwned { .. }
            | Error::DirOwned { .. }
            | Error::LabelTaken { .. }
            | Error::NotARepo { .. }
            | Error::BadPath { .. }
            | Error::ConfigInvalid { .. }
            | Error::EmptyHandoff
            | Error::HandoffRequired { .. }
            | Error::ReasonRequired { .. } => ErrorKind::Validation,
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
            Error::NoVerifyCommands { .. } => ErrorKind::Refused,
            Error::VerifyFailed { .. } => ErrorKind::Validation,
        }
    }

    /// Structured extras for JSON output. Always an object (`{}` when there's
    /// nothing to add), so callers never have to handle `null`.
    pub fn details(&self) -> Value {
        match self {
            Error::StoreIo { path, .. }
            | Error::StoreUnreachable { path, .. }
            | Error::StoreNotDir { path } => json!({ "path": path }),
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
            Error::NotARepo { path } | Error::FolderTooBroad { path } => json!({ "path": path }),
            Error::BadPath { path, .. } | Error::ConfigInvalid { path, .. } => {
                json!({ "path": path })
            }
            Error::BadRef { text, .. } => json!({ "text": text }),
            Error::InvalidValue { field, .. } => json!({ "field": field }),
            Error::ItemNotFound { id }
            | Error::UnknownTarget { id }
            | Error::SelfEdge { id }
            | Error::PlanOwned { id }
            | Error::PlanNotFound { id }
            | Error::NoVerifyCommands { id } => {
                json!({ "id": id })
            }
            Error::VerifyFailed { id, runs } => json!({ "id": id, "runs": runs }),
            Error::OperatorOnly { actor, .. } => json!({ "actor": actor }),
            Error::AlreadyClaimed {
                id,
                owner,
                claimed_at,
            } => json!({ "id": id, "owner": owner, "claimed_at": claimed_at }),
            Error::InvalidTransition {
                id,
                verb,
                state,
                allowed,
            } => json!({ "id": id, "verb": verb, "state": state, "allowed": allowed }),
            Error::NotReady { id, reasons } => json!({ "id": id, "reasons": reasons }),
            Error::PlanNotFinished { id, items } => json!({ "id": id, "items": items }),
            Error::DirtyWorktree { id, paths } => json!({ "id": id, "paths": paths }),
            Error::HandoffRequired { id, verb } => json!({ "id": id, "verb": verb }),
            Error::ReasonRequired { id, verb, why } => {
                json!({ "id": id, "verb": verb, "why": why })
            }
            Error::Cycle { path } => json!({ "path": path }),
            Error::PlanInvalid { errors } => json!({ "errors": errors }),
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
            | Error::EmptyHandoff
            | Error::NothingToEdit
            | Error::StoreCorrupt { .. }
            | Error::GitFailed { .. }
            | Error::Usage { .. }
            | Error::Db(_)
            | Error::Json(_) => json!({}),
        }
    }
}

/// One problem per line: `  line 12: unknown_key: ...`.
fn format_problems(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|p| format!("  line {}: {}: {}", p.line, p.code, p.message))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Lines of a failed command's output shown in the text message.
const FAILED_OUTPUT_LINES: usize = 20;

/// The `verify_failed` message: a summary, each run, and the end of each
/// failed run's output.
fn format_verify_failed(id: &str, runs: &[crate::verify::RunReport]) -> String {
    let failed = runs.iter().filter(|r| !r.passed).count();
    let mut lines = vec![format!(
        "{id}: {failed} of {} verify command(s) failed (every run was recorded)",
        runs.len()
    )];
    for r in runs {
        let mark = if r.passed { "passed" } else { "FAILED" };
        lines.push(format!(
            "  {mark} `{}` ({})",
            r.run.command,
            r.run.outcome_text()
        ));
        if !r.passed && !r.output.trim().is_empty() {
            let all: Vec<&str> = r.output.trim_end().lines().collect();
            let from = all.len().saturating_sub(FAILED_OUTPUT_LINES);
            for line in &all[from..] {
                lines.push(format!("    | {line}"));
            }
        }
    }
    lines.join("\n")
}

fn format_allowed(allowed: &[&str]) -> String {
    if allowed.is_empty() {
        "none".to_string()
    } else {
        allowed.join(", ")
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
            Error::StoreUnreachable {
                path: PathBuf::from("/x"),
                source: std::io::Error::other("boom"),
            },
            Error::StoreNotDir {
                path: PathBuf::from("/x"),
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
            Error::OperatorOnly {
                action: "claim OP-1".into(),
                actor: "agent-1".into(),
            },
            Error::AlreadyClaimed {
                id: "T-1".into(),
                owner: Some("agent-1".into()),
                claimed_at: Some("2026-11-28T12:00:00.000Z".into()),
            },
            Error::InvalidTransition {
                id: "T-1".into(),
                verb: "done",
                state: "open",
                allowed: vec!["claim", "triage", "cancel"],
            },
            Error::NotReady {
                id: "T-1".into(),
                reasons: vec!["triage is backlog, not ready".into()],
            },
            Error::EmptyHandoff,
            Error::PlanNotFound {
                id: "PLAN-9".into(),
            },
            Error::PlanNotFinished {
                id: "PLAN-1".into(),
                items: vec!["T-2 (open)".into()],
            },
            Error::DirtyWorktree {
                id: "T-1".into(),
                paths: vec![" M src/main.rs".into()],
            },
            Error::PlanInvalid {
                errors: vec![Problem::new(3, "unknown_key", "x")],
            },
            Error::HandoffRequired {
                id: "T-1".into(),
                verb: "done",
            },
            Error::ReasonRequired {
                id: "T-1".into(),
                verb: "cancel",
                why: "item is in_progress".into(),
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
