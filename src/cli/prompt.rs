//! `prompt <id>`: what a fresh agent session starts from.

use clap::Args;
use shogen::Error;
use shogen::derive::checks::Registry;
use shogen::model::ItemId;
use shogen::slice;
use shogen::store::Store;

use super::item::SliceText;
use super::{Ctx, emit};

#[derive(Debug, Args)]
pub struct PromptArgs {
    /// Item ID, such as T-8.
    pub id: String,
}

pub fn prompt(store: &Store, ctx: &Ctx<'_>, args: &PromptArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let rendered = slice::prompt(store, &project, &id, &Registry::builtin(), ctx.now()?)?;
    emit(&SliceText(rendered), ctx.json)
}
