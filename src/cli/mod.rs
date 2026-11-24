//! Argument definitions and text rendering only: no SQL, no business rules.
//! This module belongs to the binary, so the library never sees clap.

pub mod usage;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "shogen",
    version,
    about = "Local-first plan tracker for AI coding agents"
)]
pub struct Cli {
    /// Print the result (or error) as JSON on stdout.
    #[arg(long, global = true)]
    pub json: bool,
    // Subcommands arrive with WP-2 onwards. With none given, `shogen` prints usage.
}
