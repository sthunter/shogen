//! `shogen verify <id>` (T-25): run an item's declared commands in the repo
//! the current directory is in, and record each run as a `verified` event.
//!
//! The evidence comes from here, not from the handoff: the `verify` check
//! (`derive::checks`) reads these events. Every run is recorded, pass or
//! fail, so a later failing run at the same HEAD overrides an earlier pass.

pub mod run;

use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use serde::Serialize;

use crate::derive::verify::{Run, VERIFIED_EVENT};
use crate::error::Error;
use crate::model::{ItemId, Project, command, time};
use crate::project::{git, resolve_item_actor};
use crate::store::{Store, events, home, items};

/// How long one command may run before it is killed.
pub const TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The directory under `SHOGEN_HOME` that holds output files while their
/// command runs. Empty between runs.
pub const SCRATCH_DIR: &str = "verify";

/// Everything `verify` needs besides the store and the item.
#[derive(Debug, Clone)]
pub struct VerifyRequest<'a> {
    /// `SHOGEN_HOME`: output files go in its `verify/` directory.
    pub home: &'a Path,
    /// The directory the command was run from; the repo it is in is where
    /// the commands run.
    pub cwd: &'a Path,
    /// Explicitly provided actor (`--as` or `SHOGEN_SESSION`); `None` falls
    /// back to `item.owner` when `in_progress`, else `operator`.
    pub actor: Option<&'a str>,
    /// [`TIMEOUT`], except in tests.
    pub timeout: Duration,
    pub now: Timestamp,
}

/// One command's run, as recorded, with its output tail.
#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    #[serde(flatten)]
    pub run: Run,
    pub passed: bool,
    /// The last 8 KB of stdout and stderr together.
    pub output: String,
    pub output_truncated: bool,
}

/// What `verify` ran when every command passed.
#[derive(Debug, Clone, Serialize)]
pub struct Verified {
    pub id: ItemId,
    /// The working tree the commands ran in.
    pub dir: PathBuf,
    pub runs: Vec<RunReport>,
}

impl Verified {
    /// Whether every run counts for a done at this HEAD (clean tree).
    pub fn all_clean(&self) -> bool {
        self.runs.iter().all(|r| r.run.clean)
    }
}

/// Run each of `id`'s declared commands, one after another, and record a
/// `verified` event for each as soon as it ends. `Ok` when every command
/// passed; otherwise `VerifyFailed`, with every run, after all have run.
pub fn verify(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    req: &VerifyRequest<'_>,
) -> Result<Verified, Error> {
    let item = items::find_item(store.conn(), project.id, id)?
        .ok_or_else(|| Error::ItemNotFound { id: id.to_string() })?;
    let actor = resolve_item_actor(req.actor, &item);
    if item.verify.is_empty() {
        return Err(Error::NoVerifyCommands { id: id.to_string() });
    }
    // Split them all first, so a bad one stops the run before anything runs.
    let mut argvs = Vec::with_capacity(item.verify.len());
    for text in &item.verify {
        let argv = command::split(text).map_err(|e| Error::InvalidValue {
            field: "verify".to_string(),
            message: format!("{id}: {text:?}: {e}"),
        })?;
        argvs.push(argv);
    }

    let not_a_repo = || Error::NotARepo {
        path: req.cwd.display().to_string(),
    };
    let dir = git::toplevel(req.cwd)?.ok_or_else(not_a_repo)?;
    let repo_path = git::main_repo_root(&dir)?.ok_or_else(not_a_repo)?;
    let scratch = req.home.join(SCRATCH_DIR);
    home::ensure_private_dir(&scratch)?;
    // Files left by a killed run. A live run (this build's or a test's) is
    // never older than the longer timeout, plus a minute to read and delete.
    run::sweep_stale(&scratch, TIMEOUT.max(req.timeout) + Duration::from_secs(60));
    let now = time::format(req.now);

    let mut reports = Vec::with_capacity(argvs.len());
    for (text, argv) in item.verify.iter().zip(&argvs) {
        // The tree is read before and after: a run counts as clean only if
        // nothing changed it, and HEAD stayed put, while it ran.
        let head = git::head(&dir)?;
        let clean_before = git::dirty_paths(&dir)?.is_empty();
        let outcome = run::run(argv, &dir, &scratch, req.timeout)?;
        let clean = clean_before && git::dirty_paths(&dir)?.is_empty() && git::head(&dir)? == head;

        let run = Run {
            event_id: 0,
            actor: actor.to_string(),
            at: now.clone(),
            command: text.clone(),
            exit_code: outcome.exit_code,
            timed_out: outcome.timed_out,
            duration_ms: u64::try_from(outcome.duration.as_millis()).unwrap_or(u64::MAX),
            repo_path: repo_path.to_string_lossy().into_owned(),
            head,
            clean,
            error: outcome.error,
        };
        let mut payload = serde_json::to_value(&run)?;
        payload["output"] = outcome.output.clone().into();
        payload["output_truncated"] = outcome.truncated.into();
        store.write(|tx| {
            events::insert(
                tx,
                project.id,
                Some(&id.to_string()),
                VERIFIED_EVENT,
                actor,
                &payload,
                &now,
            )
        })?;
        reports.push(RunReport {
            passed: run.passed(),
            run,
            output: outcome.output,
            output_truncated: outcome.truncated,
        });
    }

    if reports.iter().all(|r| r.passed) {
        Ok(Verified {
            id: id.clone(),
            dir,
            runs: reports,
        })
    } else {
        Err(Error::VerifyFailed {
            id: id.to_string(),
            runs: reports,
        })
    }
}
