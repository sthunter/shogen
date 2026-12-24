//! Project operations and resolution. The CLI and, later, the board call
//! these functions; nothing here knows about clap or terminals.

pub mod git;

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::json;

use crate::config;
use crate::error::Error;
use crate::model::{Dir, Item, OPERATOR, Project, ProjectName, Repo, State, slugify, time};
use crate::store::{Store, events, projects};

/// A written thing, plus whether this call created it. `created == false`
/// means it was already registered and nothing was written.
#[derive(Debug)]
pub struct Registered<T> {
    pub value: T,
    pub created: bool,
}

// ---------------------------------------------------------------- resolution

/// How a project was found, kept so `project show` can explain itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Via {
    Flag,
    Env,
    /// The registered repo or directory that contains the current directory.
    Path {
        matched: PathBuf,
    },
    ConfigDefault,
}

impl Via {
    pub fn kind(&self) -> &'static str {
        match self {
            Via::Flag => "flag",
            Via::Env => "env",
            Via::Path { .. } => "path",
            Via::ConfigDefault => "default_project",
        }
    }
}

#[derive(Debug)]
pub struct Resolved {
    pub project: Project,
    pub via: Via,
}

/// Everything resolution needs from the outside world, passed in so tests
/// can cover every case without touching the process environment.
pub struct ResolveInput<'a> {
    /// `--project`
    pub flag: Option<&'a str>,
    /// `SHOGEN_PROJECT`
    pub env: Option<&'a str>,
    pub cwd: &'a Path,
    /// Where `config.toml` lives (only read when earlier steps find nothing).
    pub home: &'a Path,
}

/// `--project` → `SHOGEN_PROJECT` → registered repo/dir containing `cwd`
/// (longest match wins, worktrees resolve through their main repo) →
/// `default_project` in config.toml → `no_project`.
pub fn resolve_project(store: &Store, input: &ResolveInput<'_>) -> Result<Resolved, Error> {
    let conn = store.conn();

    // An empty value counts as unset, like SHOGEN_HOME.
    if let Some(name) = input.flag.filter(|s| !s.is_empty()) {
        return by_name(conn, name, Via::Flag);
    }
    if let Some(name) = input.env.filter(|s| !s.is_empty()) {
        return by_name(conn, name, Via::Env);
    }
    if let Some((project, matched)) = match_path(conn, input.cwd)? {
        return Ok(Resolved {
            project,
            via: Via::Path { matched },
        });
    }
    if let Some(name) = config::load(input.home)?.default_project {
        return by_name(conn, &name, Via::ConfigDefault);
    }
    Err(Error::NoProject)
}

fn by_name(conn: &Connection, name: &str, via: Via) -> Result<Resolved, Error> {
    match projects::find_project(conn, name)? {
        Some(project) => Ok(Resolved { project, via }),
        None => Err(Error::ProjectNotFound {
            name: name.to_string(),
        }),
    }
}

fn match_path(conn: &Connection, cwd: &Path) -> Result<Option<(Project, PathBuf)>, Error> {
    // Stored paths are canonical, so canonicalize the cwd too (macOS temp
    // dirs live behind a symlink). If the cwd vanished, use it as given.
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let mut starts = vec![cwd.clone()];
    // From inside a worktree, also try the main repo root, which is what is registered.
    if let Some(root) = git::main_repo_root(&cwd)? {
        starts.push(root);
    }

    let mut best: Option<(PathBuf, i64)> = None;
    for (path, project_id) in projects::registered_paths(conn)? {
        if !starts.iter().any(|start| start.starts_with(&path)) {
            continue;
        }
        // Strictly longer wins, so on an exact tie the first (a repo) stays.
        let longer = best
            .as_ref()
            .is_none_or(|(b, _)| path.as_os_str().len() > b.as_os_str().len());
        if longer {
            best = Some((path, project_id));
        }
    }
    match best {
        Some((path, id)) => Ok(Some((projects::project_by_id(conn, id)?, path))),
        None => Ok(None),
    }
}

/// Explicit actor from `--as` or `SHOGEN_SESSION`, ignoring empty values.
pub fn explicit_actor<'a>(flag: Option<&'a str>, session_env: Option<&'a str>) -> Option<&'a str> {
    [flag, session_env]
        .into_iter()
        .flatten()
        .find(|s| !s.is_empty())
}

/// Actor for events and notes: `--as`, else `SHOGEN_SESSION`, else `operator`.
pub fn resolve_actor(flag: Option<&str>, session_env: Option<&str>) -> String {
    explicit_actor(flag, session_env)
        .unwrap_or(OPERATOR)
        .to_string()
}

/// Actor for lifecycle commands that inherit claim ownership (`verify`,
/// `done`, `release`): explicit `--as` or `SHOGEN_SESSION`, else `item.owner`
/// when the item is `in_progress`, else `operator`.
pub fn resolve_item_actor<'a>(explicit: Option<&'a str>, item: &'a Item) -> &'a str {
    if let Some(actor) = explicit.filter(|s| !s.is_empty()) {
        return actor;
    }
    if item.state == State::InProgress
        && let Some(owner) = item.owner.as_deref().filter(|s| !s.is_empty())
    {
        return owner;
    }
    OPERATOR
}

// ------------------------------------------------------------------- queries

pub fn find_project(store: &Store, name: &str) -> Result<Project, Error> {
    projects::find_project(store.conn(), name)?.ok_or_else(|| Error::ProjectNotFound {
        name: name.to_string(),
    })
}

#[derive(Debug)]
pub struct ProjectSummary {
    pub project: Project,
    pub repos: usize,
    pub dirs: usize,
}

pub fn list_projects(store: &Store) -> Result<Vec<ProjectSummary>, Error> {
    let conn = store.conn();
    let mut out = Vec::new();
    for project in projects::list_projects(conn)? {
        let (repos, dirs) = projects::counts(conn, project.id)?;
        out.push(ProjectSummary {
            project,
            repos,
            dirs,
        });
    }
    Ok(out)
}

#[derive(Debug)]
pub struct ProjectDetail {
    pub project: Project,
    pub repos: Vec<Repo>,
    pub dirs: Vec<Dir>,
}

pub fn project_detail(store: &Store, project: Project) -> Result<ProjectDetail, Error> {
    let conn = store.conn();
    let repos = projects::repos_of(conn, project.id)?;
    let dirs = projects::dirs_of(conn, project.id)?;
    Ok(ProjectDetail {
        project,
        repos,
        dirs,
    })
}

// ----------------------------------------------------------------- mutations
//
// Each public mutation is one `Store::write`, so a failure part-way (say, a
// repo owned elsewhere during `init`) rolls the whole thing back.

pub fn create_project(
    store: &mut Store,
    name: &ProjectName,
    actor: &str,
) -> Result<Registered<Project>, Error> {
    store.write(|tx| ensure_project(tx, name, actor))
}

/// Attach the repo containing `path` (resolved to its main repo root).
pub fn attach_repo(
    store: &mut Store,
    project: &Project,
    path: &Path,
    label: Option<&str>,
    actor: &str,
) -> Result<Registered<Repo>, Error> {
    let path = canonical(path)?;
    let root = git::main_repo_root(&path)?.ok_or_else(|| Error::NotARepo {
        path: path.display().to_string(),
    })?;
    store.write(|tx| attach_repo_tx(tx, project, &root, label, actor))
}

pub fn attach_dir(
    store: &mut Store,
    project: &Project,
    path: &Path,
    actor: &str,
) -> Result<Registered<Dir>, Error> {
    let path = canonical(path)?;
    store.write(|tx| attach_dir_tx(tx, project, &path, actor))
}

/// `path` must already be canonical.
fn attach_dir_tx(
    conn: &Connection,
    project: &Project,
    path: &Path,
    actor: &str,
) -> Result<Registered<Dir>, Error> {
    let path_text = path_str(path)?;
    if let Some(existing) = projects::find_dir_by_path(conn, path_text)? {
        if existing.project_id == project.id {
            return Ok(Registered {
                value: existing,
                created: false,
            });
        }
        return Err(Error::DirOwned {
            path: path_text.to_string(),
            owner: projects::project_by_id(conn, existing.project_id)?.name,
        });
    }
    let now = time::now();
    let dir = projects::insert_dir(conn, project.id, path_text, &now)?;
    events::insert(
        conn,
        project.id,
        None,
        "dir_added",
        actor,
        &json!({ "path": path_text }),
        &now,
    )?;
    Ok(Registered {
        value: dir,
        created: true,
    })
}

/// What `init` attached: the git repo, or the folder itself outside one.
#[derive(Debug)]
pub enum Attached {
    Repo(Registered<Repo>),
    Dir(Registered<Dir>),
}

#[derive(Debug)]
pub struct InitOutcome {
    pub project: Registered<Project>,
    pub attached: Attached,
}

/// `init [<name>]`: create the project and attach what's here. Inside a git
/// repo that is the repo; outside one it is the current folder, as a plain
/// directory. The name defaults to the slugified folder name.
///
/// `user_home` is the user's home folder. What would be attached (the repo
/// root, or the folder itself outside a repo) is refused when it is the
/// filesystem root, the home folder, or an ancestor of home, because every
/// folder beneath those would then resolve to this project.
pub fn init(
    store: &mut Store,
    name: Option<&str>,
    cwd: &Path,
    user_home: Option<&Path>,
    actor: &str,
) -> Result<InitOutcome, Error> {
    let cwd = canonical(cwd)?;
    let root = git::main_repo_root(&cwd)?;
    let folder = root.as_deref().unwrap_or(&cwd);
    refuse_broad_folder(folder, user_home)?;

    let name = match name {
        Some(given) => ProjectName::parse(given)?,
        None => default_project_name(folder)?,
    };

    store.write(|tx| {
        let project = ensure_project(tx, &name, actor)?;
        let attached = match &root {
            Some(root) => Attached::Repo(attach_repo_tx(tx, &project.value, root, None, actor)?),
            None => Attached::Dir(attach_dir_tx(tx, &project.value, &cwd, actor)?),
        };
        Ok(InitOutcome { project, attached })
    })
}

fn default_project_name(folder: &Path) -> Result<ProjectName, Error> {
    let dir_name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let slug = slugify(&dir_name).ok_or_else(|| Error::InvalidName {
        name: dir_name.clone(),
        reason: "cannot derive a project name from the folder name; pass one".to_string(),
    })?;
    ProjectName::parse(&slug)
}

/// Refuse `folder` (already canonical) when it is the filesystem root, the
/// user's home folder, or an ancestor of home. `Path::starts_with` compares
/// whole components, so `/Users` is an ancestor of `/Users/me` but `/Us` is
/// not. Home is canonicalized so symlinked homes compare correctly.
fn refuse_broad_folder(folder: &Path, user_home: Option<&Path>) -> Result<(), Error> {
    let is_root = folder.parent().is_none();
    let home_or_above = user_home
        .map(|home| home.canonicalize().unwrap_or_else(|_| home.to_path_buf()))
        .is_some_and(|home| home.starts_with(folder));
    if is_root || home_or_above {
        return Err(Error::FolderTooBroad {
            path: path_str(folder)?.to_string(),
        });
    }
    Ok(())
}

fn ensure_project(
    conn: &Connection,
    name: &ProjectName,
    actor: &str,
) -> Result<Registered<Project>, Error> {
    if let Some(existing) = projects::find_project(conn, name.as_str())? {
        return Ok(Registered {
            value: existing,
            created: false,
        });
    }
    let now = time::now();
    let project = projects::insert_project(conn, name.as_str(), &now)?;
    events::insert(
        conn,
        project.id,
        None,
        "project_created",
        actor,
        &json!({ "name": name.as_str() }),
        &now,
    )?;
    Ok(Registered {
        value: project,
        created: true,
    })
}

fn attach_repo_tx(
    conn: &Connection,
    project: &Project,
    root: &Path,
    label: Option<&str>,
    actor: &str,
) -> Result<Registered<Repo>, Error> {
    let path_text = path_str(root)?;
    if let Some(existing) = projects::find_repo_by_path(conn, path_text)? {
        if existing.project_id == project.id {
            return Ok(Registered {
                value: existing,
                created: false,
            });
        }
        return Err(Error::RepoOwned {
            path: path_text.to_string(),
            owner: projects::project_by_id(conn, existing.project_id)?.name,
        });
    }

    // Labels default to the repo directory name.
    let label = match label {
        Some(l) if !l.is_empty() => l.to_string(),
        Some(_) => {
            return Err(Error::InvalidName {
                name: String::new(),
                reason: "a label cannot be empty".to_string(),
            });
        }
        None => root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path_text.to_string()),
    };
    if projects::repo_label_taken(conn, project.id, &label)? {
        return Err(Error::LabelTaken {
            label,
            project: project.name.clone(),
        });
    }

    let now = time::now();
    let repo = projects::insert_repo(conn, project.id, path_text, &label, &now)?;
    events::insert(
        conn,
        project.id,
        None,
        "repo_added",
        actor,
        &json!({ "path": path_text, "label": label }),
        &now,
    )?;
    Ok(Registered {
        value: repo,
        created: true,
    })
}

fn canonical(path: &Path) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|e| Error::BadPath {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })
}

fn path_str(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| Error::BadPath {
        path: path.to_path_buf(),
        reason: "path is not valid UTF-8".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    struct Case {
        name: &'static str,
        flag: Option<&'static str>,
        env: Option<&'static str>,
        /// Relative to the temp root.
        cwd: &'static str,
        /// Use the home that has `default_project = "cfg"`.
        with_config: bool,
        /// Ok((project, via kind)) or Err(code).
        want: Result<(&'static str, &'static str), &'static str>,
    }

    #[rustfmt::skip]
    const CASES: &[Case] = &[
        Case { name: "flag beats everything", flag: Some("flagp"), env: Some("envp"), cwd: "a/sub/x", with_config: true, want: Ok(("flagp", "flag")) },
        Case { name: "env beats path and config", flag: None, env: Some("envp"), cwd: "a/sub/x", with_config: true, want: Ok(("envp", "env")) },
        Case { name: "empty flag and env are unset", flag: Some(""), env: Some(""), cwd: "a/y", with_config: false, want: Ok(("outer", "path")) },
        Case { name: "longest path match wins", flag: None, env: None, cwd: "a/sub/x", with_config: true, want: Ok(("inner", "path")) },
        Case { name: "shorter match when not inside the inner dir", flag: None, env: None, cwd: "a/y", with_config: true, want: Ok(("outer", "path")) },
        Case { name: "path beats config", flag: None, env: None, cwd: "a", with_config: true, want: Ok(("outer", "path")) },
        Case { name: "config default when nothing matches", flag: None, env: None, cwd: "elsewhere", with_config: true, want: Ok(("cfg", "default_project")) },
        Case { name: "nothing matches, no config", flag: None, env: None, cwd: "elsewhere", with_config: false, want: Err("no_project") },
        Case { name: "unknown flag project", flag: Some("nope"), env: None, cwd: "a", with_config: false, want: Err("project_not_found") },
        Case { name: "unknown env project", flag: None, env: Some("nope"), cwd: "a", with_config: false, want: Err("project_not_found") },
        Case { name: "a sibling with the same prefix does not match", flag: None, env: None, cwd: "a-other", with_config: false, want: Err("no_project") },
    ];

    #[test]
    fn resolution_table() {
        let root = TempDir::new().unwrap();
        for dir in ["a/sub/x", "a/y", "a-other", "elsewhere"] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        let store_home = TempDir::new().unwrap();
        let mut store = Store::open(store_home.path()).unwrap();

        for name in ["flagp", "envp", "outer", "inner", "cfg"] {
            create_project(&mut store, &ProjectName::parse(name).unwrap(), "t").unwrap();
        }
        let outer = find_project(&store, "outer").unwrap();
        let inner = find_project(&store, "inner").unwrap();
        attach_dir(&mut store, &outer, &root.path().join("a"), "t").unwrap();
        attach_dir(&mut store, &inner, &root.path().join("a/sub"), "t").unwrap();

        let config_home = TempDir::new().unwrap();
        std::fs::write(
            config_home.path().join(config::CONFIG_FILE),
            "default_project = \"cfg\"\n",
        )
        .unwrap();
        let empty_home = TempDir::new().unwrap();

        for case in CASES {
            let cwd = root.path().join(case.cwd);
            let input = ResolveInput {
                flag: case.flag,
                env: case.env,
                cwd: &cwd,
                home: if case.with_config {
                    config_home.path()
                } else {
                    empty_home.path()
                },
            };
            match (resolve_project(&store, &input), &case.want) {
                (Ok(got), Ok((project, via))) => {
                    assert_eq!(&got.project.name, project, "{}", case.name);
                    assert_eq!(got.via.kind(), *via, "{}", case.name);
                }
                (Err(e), Err(code)) => assert_eq!(e.code(), *code, "{}", case.name),
                (got, want) => panic!("{}: got {got:?}, want {want:?}", case.name),
            }
        }
    }

    #[test]
    fn actor_order() {
        assert_eq!(explicit_actor(Some("a"), Some("s")), Some("a"));
        assert_eq!(explicit_actor(None, Some("s")), Some("s"));
        assert_eq!(explicit_actor(Some(""), Some("")), None);
        assert_eq!(explicit_actor(None, None), None);
        assert_eq!(resolve_actor(Some("a"), Some("s")), "a");
        assert_eq!(resolve_actor(None, Some("s")), "s");
        assert_eq!(resolve_actor(Some(""), Some("")), "operator");
        assert_eq!(resolve_actor(None, None), "operator");
    }

    #[test]
    fn item_actor_inherits_in_progress_owner() {
        use crate::model::{ItemId, ItemKind};
        let make = |state: State, owner: Option<&str>| Item {
            id: ItemId::parse("T-1").unwrap(),
            kind: ItemKind::Task,
            title: "t".into(),
            summary: None,
            spec: String::new(),
            criteria: String::new(),
            state,
            owner: owner.map(str::to_string),
            claimed_at: None,
            checks: Vec::new(),
            verify: Vec::new(),
            track: None,
            item_type: None,
            model_class: None,
            risk: None,
            risk_reason: None,
            source_plan_version: None,
            created_at: "t".into(),
            updated_at: "t".into(),
        };

        let claimed = make(State::InProgress, Some("agent-1"));
        assert_eq!(resolve_item_actor(Some("agent-2"), &claimed), "agent-2");
        assert_eq!(resolve_item_actor(Some(""), &claimed), "agent-1");
        assert_eq!(resolve_item_actor(None, &claimed), "agent-1");

        let unclaimed = make(State::InProgress, None);
        assert_eq!(resolve_item_actor(None, &unclaimed), "operator");

        let empty_owner = make(State::InProgress, Some(""));
        assert_eq!(resolve_item_actor(None, &empty_owner), "operator");

        let done = make(State::Done, Some("agent-1"));
        assert_eq!(resolve_item_actor(None, &done), "operator");
        assert_eq!(resolve_item_actor(Some("agent-2"), &done), "agent-2");

        let open = make(State::Open, Some("agent-1"));
        assert_eq!(resolve_item_actor(None, &open), "operator");
    }
}
