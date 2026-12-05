//! `backup`: clap-free result type and text rendering. The work is in the library.

use serde::Serialize;
use shogen::Error;
use shogen::output::Render;
use shogen::store::Store;
use shogen::store::backup;

use super::{Ctx, emit};

pub fn backup_store(store: &Store, ctx: &Ctx<'_>) -> Result<String, Error> {
    let outcome = backup::run(store, ctx.home)?;
    emit(
        &BackupReport {
            path: outcome.written.display().to_string(),
            retention: outcome.retention,
            removed: outcome
                .removed
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
        },
        ctx.json,
    )
}

#[derive(Debug, Serialize)]
pub struct BackupReport {
    /// The copy just written.
    pub path: String,
    /// The `backup_retention` in force.
    pub retention: u32,
    /// Older copies removed to stay within retention, oldest first.
    pub removed: Vec<String>,
}

impl Render for BackupReport {
    fn render_text(&self) -> String {
        let mut lines = vec![format!("backed up store to {}", self.path)];
        lines.extend(self.removed.iter().map(|p| format!("removed {p}")));
        lines.join("\n")
    }
}
