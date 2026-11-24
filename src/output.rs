//! Output plumbing shared by the CLI and, later, the board.
//!
//! Every command returns one result type that implements both `Serialize`
//! (for `--json`) and `Render` (for text), so the two can't drift apart.
//! On success, JSON output is the bare result value. On failure, it is the
//! `ErrorEnvelope` below: `{"error": {"code", "message", "details"}}`.

use serde::Serialize;

use crate::error::Error;

/// Plain-text rendering of a command result.
///
/// Returns a `String` rather than writing to a terminal so the library stays
/// free of terminal crates and the board can reuse the same text.
pub trait Render {
    fn render_text(&self) -> String;
}

/// The JSON error shape. A contract: agents parse it.
#[derive(Debug, Serialize)]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: &'static str,
    pub message: String,
    pub details: serde_json::Value,
}

impl ErrorEnvelope {
    pub fn from_error(e: &Error) -> ErrorEnvelope {
        ErrorEnvelope {
            error: ErrorBody {
                code: e.code(),
                message: e.to_string(),
                details: e.details(),
            },
        }
    }
}

/// Serialize a result or error envelope as pretty JSON.
pub fn to_json<T: Serialize>(value: &T) -> Result<String, Error> {
    // serde_json only fails on non-string map keys or a failing Serialize impl;
    // our types have neither, but surface it as an internal error rather than panic.
    Ok(serde_json::to_string_pretty(value)?)
}
