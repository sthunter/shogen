//! `verify <id>`: clap definition and text rendering.

use clap::Args;
use serde::Serialize;
use shogen::Error;
use shogen::derive::githeads::short;
use shogen::model::ItemId;
use shogen::output::Render;
use shogen::store::Store;
use shogen::verify::{self, Verified, VerifyRequest};

use super::item::ActorArg;
use super::{Ctx, current_dir, emit};

#[derive(Debug, Args)]
pub struct VerifyArgs {
    /// Item ID whose declared verify commands to run.
    pub id: String,
    #[command(flatten)]
    pub actor: ActorArg,
}

pub fn verify(store: &mut Store, ctx: &Ctx<'_>, args: &VerifyArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let actor = ctx.explicit_actor(args.actor.actor.as_deref());
    let cwd = current_dir()?;
    let verified = verify::verify(
        store,
        &project,
        &id,
        &VerifyRequest {
            home: ctx.home,
            cwd: &cwd,
            actor: actor.as_deref(),
            timeout: timeout()?,
            now: ctx.now()?,
        },
    )?;
    emit(&VerifyResult(verified), ctx.json)
}

/// The fixed timeout. Debug builds take `SHOGEN_VERIFY_TIMEOUT_SECS`
/// instead when it is set, so tests don't wait ten minutes.
fn timeout() -> Result<std::time::Duration, Error> {
    #[cfg(debug_assertions)]
    if let Some(text) = std::env::var("SHOGEN_VERIFY_TIMEOUT_SECS")
        .ok()
        .filter(|s| !s.is_empty())
    {
        let secs: u64 = text.parse().map_err(|e| Error::Usage {
            message: format!("SHOGEN_VERIFY_TIMEOUT_SECS is not a number of seconds: {e}"),
        })?;
        return Ok(std::time::Duration::from_secs(secs));
    }
    Ok(verify::TIMEOUT)
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct VerifyResult(pub Verified);

impl Render for VerifyResult {
    fn render_text(&self) -> String {
        let v = &self.0;
        let head = v
            .runs
            .first()
            .and_then(|r| r.run.head.as_deref())
            .map_or("no commit".to_string(), |h| short(h).to_string());
        let mut lines = vec![format!(
            "verified {}: {} command(s) passed at {head} in {}",
            v.id,
            v.runs.len(),
            v.dir.display()
        )];
        for r in &v.runs {
            let tree = if r.run.clean { "" } else { ", dirty tree" };
            lines.push(format!(
                "  passed `{}` ({}, {:.1}s{tree})",
                r.run.command,
                r.run.outcome_text(),
                r.run.duration_ms as f64 / 1000.0
            ));
        }
        if !v.all_clean() {
            lines.push(
                "The tree was dirty or changed during a run, so those runs don't count for the \
                 verify check: commit, then run `shogen verify` again."
                    .to_string(),
            );
        }
        lines.join("\n")
    }
}
