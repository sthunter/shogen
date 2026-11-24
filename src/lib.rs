//! Shogen library: everything except argument parsing.
//!
//! The CLI (`src/main.rs` + `src/cli/`) and, later, the board call into this
//! crate. Nothing here may depend on clap or a terminal crate.

pub mod error;
pub mod output;
pub mod store;

pub use error::{Error, ErrorKind};
