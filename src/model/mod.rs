//! Plain types shared by the store, the library and the CLI.

pub mod project;
pub mod time;

pub use project::{Dir, Project, ProjectName, Repo, slugify};
