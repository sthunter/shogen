//! Shogen library: everything except argument parsing.
//!
//! The CLI (`src/main.rs` + `src/cli/`) and, later, the board call into this
//! crate. Nothing here may depend on clap or a terminal crate.

pub mod config;
pub mod derive;
pub mod error;
pub mod export;
pub mod item;
pub mod model;
pub mod output;
pub mod plan;
pub mod project;
pub mod slice;
pub mod store;
pub mod verify;

pub use error::{Error, ErrorKind};
