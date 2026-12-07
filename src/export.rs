//! `export <id|plan> --to <path>`: a Markdown snapshot of an item or a plan,
//! written to a file. This is the only place Shogen writes outside
//! `SHOGEN_HOME`.
//!
//! Every export opens with a quoted header saying it is a snapshot as of a
//! time and that current state lives in Shogen. The plan importer only reads
//! headings and `yaml` blocks, so the header doesn't stop a plan export from
//! re-importing.
//!
//! - A plan is exported as plan Markdown (`plan export`), so it re-imports.
//! - An item is exported as its context, the text `show <id>` prints.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::Serialize;

use crate::derive::checks::Registry;
use crate::error::Error;
use crate::model::{ItemId, Prefix, Project, time};
use crate::plan;
use crate::slice;
use crate::store::Store;

#[derive(Debug, Clone, Serialize)]
pub struct Exported {
    /// The item or plan exported.
    pub id: ItemId,
    /// The file written, as an absolute path.
    pub path: String,
    /// The time the snapshot was taken, as written in its header.
    pub as_of: String,
    pub bytes: usize,
}

/// Render `id` as Markdown and write it to `path`, replacing any file there.
pub fn export_to(
    store: &Store,
    project: &Project,
    id: &ItemId,
    path: &Path,
    now: Timestamp,
) -> Result<Exported, Error> {
    // Check the path before rendering, so a bad path fails the same way for
    // any ID.
    let path = target_path(path)?;
    let as_of = time::format(now);
    let body = match id.prefix {
        Prefix::Plan => plan::export::export(store, project, id)?.markdown,
        _ => slice::show(store, project, id, &Registry::builtin(), now)?.text,
    };
    let text = format!("{}\n\n{body}", header(project, id, &as_of));
    std::fs::write(&path, &text).map_err(|e| Error::BadPath {
        path: path.clone(),
        reason: format!("cannot write the export: {e}"),
    })?;
    Ok(Exported {
        id: id.clone(),
        path: path.display().to_string(),
        as_of,
        bytes: text.len(),
    })
}

/// The snapshot header: a blockquote, so it reads as a note in rendered
/// Markdown and is ignored by plan import.
pub fn header(project: &Project, id: &ItemId, as_of: &str) -> String {
    let current = match id.prefix {
        Prefix::Plan => format!("shogen plan show {id}"),
        _ => format!("shogen show {id}"),
    };
    format!(
        "> Snapshot of {id} from Shogen project {name}, as of {as_of}. \
         It is not kept up to date: current state lives in Shogen (`{current}`).",
        name = project.name,
    )
}

/// The absolute file path to write: the parent directory must exist, and
/// the path must not be a directory.
fn target_path(path: &Path) -> Result<PathBuf, Error> {
    let bad = |reason: &str| Error::BadPath {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    };
    let Some(name) = path.file_name() else {
        return Err(bad("not a file name"));
    };
    if path.is_dir() {
        return Err(bad("is a directory"));
    }
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent = parent
        .canonicalize()
        .map_err(|_| bad("its directory does not exist"))?;
    Ok(parent.join(name))
}
