//! Projects, repos and directories, plus project-name validation.

use serde::Serialize;

use crate::error::Error;

/// A validated project name: `[a-z0-9][a-z0-9-]*`.
///
/// The field is private so the only way to get one is `parse`, which means
/// any `ProjectName` in the program is known to be valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectName(String);

impl ProjectName {
    pub fn parse(s: &str) -> Result<ProjectName, Error> {
        let mut chars = s.chars();
        let first_ok = chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if first_ok && rest_ok {
            Ok(ProjectName(s.to_string()))
        } else {
            Err(Error::InvalidName {
                name: s.to_string(),
                reason: "project names use a-z, 0-9 and '-', and start with a letter or digit"
                    .to_string(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Turn arbitrary text (such as a directory name) into a valid project name:
/// lowercase, every run of other characters becomes one `-`, no leading or
/// trailing `-`. `None` when nothing usable is left.
pub fn slugify(s: &str) -> Option<String> {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Database ids are internal, so they are skipped in JSON output.
#[derive(Debug, Clone, Serialize)]
pub struct Project {
    #[serde(skip)]
    pub id: i64,
    pub name: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Repo {
    #[serde(skip)]
    pub id: i64,
    #[serde(skip)]
    pub project_id: i64,
    pub path: String,
    pub label: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Dir {
    #[serde(skip)]
    pub id: i64,
    #[serde(skip)]
    pub project_id: i64,
    pub path: String,
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_name_table() {
        let cases = [
            ("shogen", true),
            ("a", true),
            ("9lives", true),
            ("my-game-2", true),
            ("", false),
            ("-x", false),
            ("My", false),
            ("a_b", false),
            ("a b", false),
            ("é", false),
        ];
        for (input, ok) in cases {
            assert_eq!(ProjectName::parse(input).is_ok(), ok, "{input:?}");
        }
    }

    #[test]
    fn slugify_table() {
        let cases = [
            ("shogen", Some("shogen")),
            ("My Repo_2", Some("my-repo-2")),
            ("--weird!!name--", Some("weird-name")),
            (".hidden", Some("hidden")),
            ("日本", None),
            ("", None),
        ];
        for (input, want) in cases {
            assert_eq!(slugify(input).as_deref(), want, "{input:?}");
        }
    }
}
