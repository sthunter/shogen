//! `export <id|plan> --to <path>`: clap arguments and text rendering. The
//! work, including the file write, is in the library (`shogen::export`).

use std::path::PathBuf;

use clap::Args;
use serde::Serialize;
use shogen::Error;
use shogen::export::{self, Exported};
use shogen::model::ItemId;
use shogen::output::Render;
use shogen::store::Store;

use super::{Ctx, emit};

#[derive(Debug, Args)]
pub struct ExportArgs {
    /// An item (`T-3`, `OP-1`) or a plan (`PLAN-1`).
    pub id: String,
    /// The file to write. An existing file is replaced; its directory must exist.
    #[arg(long, value_name = "PATH")]
    pub to: PathBuf,
}

pub fn export_cmd(store: &Store, ctx: &Ctx<'_>, args: &ExportArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse(&args.id)?;
    let exported = export::export_to(store, &project, &id, &args.to, ctx.now()?)?;
    emit(&ExportResult(exported), ctx.json)
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct ExportResult(pub Exported);

impl Render for ExportResult {
    fn render_text(&self) -> String {
        let e = &self.0;
        format!(
            "exported {} to {} (snapshot as of {})",
            e.id, e.path, e.as_of
        )
    }
}
