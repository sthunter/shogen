//! `init` and `project …`: clap definitions, result types and text rendering.

use std::path::{Path, PathBuf};

use clap::Subcommand;
use jiff::Timestamp;
use serde::Serialize;
use shogen::Error;
use shogen::model::{Project, ProjectName, time};
use shogen::output::Render;
use shogen::project::{
    self, InitOutcome, Registered, ResolveInput, Resolved, Via, resolve_actor, resolve_project,
};
use shogen::store::Store;

use super::emit;

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Create a project.
    Create { name: String },
    /// Attach a git repo (resolved to its main repo root) to a project.
    AddRepo {
        /// Any path inside the repo; defaults to the current directory.
        path: Option<PathBuf>,
        /// Label for the repo; defaults to the repo directory name.
        #[arg(long = "as", value_name = "LABEL")]
        label: Option<String>,
    },
    /// Attach a plain directory to a project.
    AddDir { path: PathBuf },
    /// List projects.
    List,
    /// Show a project; without a name, the one resolved from here.
    Show { name: Option<String> },
}

/// What the commands need besides the store.
pub struct Ctx<'a> {
    pub home: &'a Path,
    pub project_flag: Option<&'a str>,
    pub json: bool,
}

impl Ctx<'_> {
    fn actor(&self) -> String {
        // `--as` is the repo label on add-repo, so there is no actor flag yet.
        resolve_actor(None, std::env::var("SHOGEN_SESSION").ok().as_deref())
    }

    /// The project for commands that act on "the current project".
    fn resolve(&self, store: &Store) -> Result<Resolved, Error> {
        let cwd = current_dir()?;
        let env = std::env::var("SHOGEN_PROJECT").ok();
        resolve_project(
            store,
            &ResolveInput {
                flag: self.project_flag,
                env: env.as_deref(),
                cwd: &cwd,
                home: self.home,
            },
        )
    }
}

fn current_dir() -> Result<PathBuf, Error> {
    std::env::current_dir().map_err(|e| Error::BadPath {
        path: PathBuf::from("."),
        reason: format!("cannot read the current directory: {e}"),
    })
}

pub fn init(store: &mut Store, ctx: &Ctx<'_>, name: Option<&str>) -> Result<String, Error> {
    let cwd = current_dir()?;
    let InitOutcome { project, repo } = project::init(store, name, &cwd, &ctx.actor())?;
    let mut result = ChangeSet {
        project: project.value.name.clone(),
        changes: vec![Change::project(&project)],
    };
    if let Some(repo) = repo {
        result.changes.push(Change::Repo {
            path: repo.value.path,
            label: repo.value.label,
            created: repo.created,
        });
    }
    emit(&result, ctx.json)
}

pub fn run(store: &mut Store, ctx: &Ctx<'_>, cmd: &ProjectCommand) -> Result<String, Error> {
    match cmd {
        ProjectCommand::Create { name } => {
            let name = ProjectName::parse(name)?;
            let project = project::create_project(store, &name, &ctx.actor())?;
            emit(
                &ChangeSet {
                    project: project.value.name.clone(),
                    changes: vec![Change::project(&project)],
                },
                ctx.json,
            )
        }
        ProjectCommand::AddRepo { path, label } => {
            let target = ctx.resolve(store)?.project;
            let path = match path {
                Some(p) => p.clone(),
                None => current_dir()?,
            };
            let repo = project::attach_repo(store, &target, &path, label.as_deref(), &ctx.actor())?;
            emit(
                &ChangeSet {
                    project: target.name,
                    changes: vec![Change::Repo {
                        path: repo.value.path,
                        label: repo.value.label,
                        created: repo.created,
                    }],
                },
                ctx.json,
            )
        }
        ProjectCommand::AddDir { path } => {
            let target = ctx.resolve(store)?.project;
            let dir = project::attach_dir(store, &target, path, &ctx.actor())?;
            emit(
                &ChangeSet {
                    project: target.name,
                    changes: vec![Change::Dir {
                        path: dir.value.path,
                        created: dir.created,
                    }],
                },
                ctx.json,
            )
        }
        ProjectCommand::List => {
            let projects = project::list_projects(store)?
                .into_iter()
                .map(|s| ListEntry {
                    name: s.project.name,
                    repos: s.repos,
                    dirs: s.dirs,
                })
                .collect();
            emit(&ProjectList { projects }, ctx.json)
        }
        ProjectCommand::Show { name } => {
            let (target, via) = match name {
                Some(name) => (project::find_project(store, name)?, None),
                None => {
                    let Resolved { project, via } = ctx.resolve(store)?;
                    (project, Some(via))
                }
            };
            let detail = project::project_detail(store, target)?;
            emit(
                &ProjectShow {
                    name: detail.project.name,
                    created_at: detail.project.created_at,
                    repos: detail
                        .repos
                        .into_iter()
                        .map(|r| RepoEntry {
                            label: r.label,
                            path: r.path,
                        })
                        .collect(),
                    dirs: detail.dirs.into_iter().map(|d| d.path).collect(),
                    resolved_via: via.as_ref().map(ViaEntry::from_via),
                },
                ctx.json,
            )
        }
    }
}

// ------------------------------------------------------------------- results

/// Result of every command that writes: what was registered, and what was
/// already there (and so not written).
#[derive(Debug, Serialize)]
pub struct ChangeSet {
    pub project: String,
    pub changes: Vec<Change>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "entity", rename_all = "snake_case")]
pub enum Change {
    Project {
        name: String,
        created: bool,
    },
    Repo {
        path: String,
        label: String,
        created: bool,
    },
    Dir {
        path: String,
        created: bool,
    },
}

impl Change {
    fn project(p: &Registered<Project>) -> Change {
        Change::Project {
            name: p.value.name.clone(),
            created: p.created,
        }
    }
}

impl Render for ChangeSet {
    fn render_text(&self) -> String {
        let mut lines = Vec::new();
        for change in &self.changes {
            let (created, thing) = match change {
                Change::Project { name, created } => (*created, format!("project {name}")),
                Change::Repo {
                    path,
                    label,
                    created,
                } => (*created, format!("repo {path} (label {label})")),
                Change::Dir { path, created } => (*created, format!("dir {path}")),
            };
            lines.push(if created {
                format!("added {thing}")
            } else {
                format!("already registered: {thing}")
            });
        }
        lines.join("\n")
    }
}

#[derive(Debug, Serialize)]
pub struct ProjectList {
    pub projects: Vec<ListEntry>,
}

#[derive(Debug, Serialize)]
pub struct ListEntry {
    pub name: String,
    pub repos: usize,
    pub dirs: usize,
}

impl Render for ProjectList {
    fn render_text(&self) -> String {
        if self.projects.is_empty() {
            return "no projects".to_string();
        }
        self.projects
            .iter()
            .map(|p| format!("{}  ({} repos, {} dirs)", p.name, p.repos, p.dirs))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, Serialize)]
pub struct ProjectShow {
    pub name: String,
    pub created_at: String,
    pub repos: Vec<RepoEntry>,
    pub dirs: Vec<String>,
    /// How the project was found; `null` when it was named explicitly.
    pub resolved_via: Option<ViaEntry>,
}

#[derive(Debug, Serialize)]
pub struct RepoEntry {
    pub label: String,
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct ViaEntry {
    pub kind: &'static str,
    /// The registered path that matched, for `kind = "path"`.
    pub path: Option<String>,
}

impl ViaEntry {
    fn from_via(via: &Via) -> ViaEntry {
        ViaEntry {
            kind: via.kind(),
            path: match via {
                Via::Path { matched } => Some(matched.display().to_string()),
                _ => None,
            },
        }
    }
}

impl Render for ProjectShow {
    fn render_text(&self) -> String {
        let age = time::relative(&self.created_at, Timestamp::now());
        let mut lines = vec![format!("{} (created {age})", self.name)];
        for r in &self.repos {
            lines.push(format!("  repo {}: {}", r.label, r.path));
        }
        for d in &self.dirs {
            lines.push(format!("  dir {d}"));
        }
        if self.repos.is_empty() && self.dirs.is_empty() {
            lines.push("  (no repos or directories)".to_string());
        }
        if let Some(via) = &self.resolved_via {
            let how = match (&via.path, via.kind) {
                (Some(p), _) => format!("registered path {p}"),
                (None, "flag") => "--project".to_string(),
                (None, "env") => "SHOGEN_PROJECT".to_string(),
                (None, _) => "default_project in config.toml".to_string(),
            };
            lines.push(format!("resolved via {how}"));
        }
        lines.join("\n")
    }
}
