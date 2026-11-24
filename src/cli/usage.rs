//! What `shogen` with no arguments prints. Placeholder text; WP-7 finalizes it.

use serde::Serialize;
use shogen::output::Render;

const USAGE: &str = "\
shogen: local plan tracker for AI coding agents.

Shogen is the source of truth for planned work in this project.
Commands for agents (claim, note, done, release) arrive in later builds.

  shogen --version    print the version
  shogen --help       list options
  --json              machine-readable output on any command
";

#[derive(Debug, Serialize)]
pub struct Usage {
    pub version: &'static str,
    pub usage: &'static str,
}

impl Usage {
    pub fn new() -> Usage {
        Usage {
            version: env!("CARGO_PKG_VERSION"),
            usage: USAGE,
        }
    }
}

impl Render for Usage {
    fn render_text(&self) -> String {
        self.usage.to_string()
    }
}
