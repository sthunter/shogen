//! What `shogen` with no arguments prints: a short, agent-oriented guide.

use serde::Serialize;
use shogen::output::Render;

const USAGE: &str = "\
shogen: local plan tracker for AI coding agents.

Shogen is the source of truth for planned work in this project. Don't keep
plans, notes or todo lists in Markdown files in the repo; record them here.

Starting work on an item:
  shogen prompt <id>                  your context and protocol; start here
  shogen claim <id>                   claim it before you start
  shogen show <id>                    re-read the context at any time
  shogen note <id> --kind <kind> ...  progress, finding, assumption or gap
  shogen verify <id>                  after committing, run its declared commands
  shogen done <id> --handoff -        finish, with the handoff on stdin
  shogen release <id> --handoff -     stop early and hand it back

Looking around:
  shogen status                       the project at a glance
  shogen list | ready                 items, or the ones that can start now
  shogen plan list | plan show <id>   plans and their waves

Planning:
  shogen plan format                  plan file structure, keys and example
  shogen plan import <file>           validate a plan; --apply writes it

Every command takes --json. shogen <command> --help explains each one.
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
