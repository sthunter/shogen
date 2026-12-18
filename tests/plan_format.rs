//! CLI integration tests for `plan format` and the shipped `plugins/shogen` skills (T-23, T-65).

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use common::{World, make_repo};
use serde_json::Value;
use shogen::derive::checks::{CheckScope, Registry};
use shogen::plan::format::EXAMPLE;
use shogen::plan::keys::{self, Allowed, Scope};

fn format_text(w: &World) -> String {
    let out = w
        .shogen(&w.root())
        .args(["plan", "format"])
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

/// The lines of one key's entry in the text output: from its `  <key>`
/// line to the next blank line, inside the plan or item section.
fn key_entry<'a>(text: &'a str, scope: Scope, key: &str) -> Vec<&'a str> {
    let (start, end) = match scope {
        Scope::Plan => ("Plan keys", "Item keys"),
        Scope::Item => ("Item keys", "Not accepted yet"),
    };
    let section = text
        .split_once(&format!("\n{start}\n"))
        .and_then(|(_, rest)| rest.split_once(&format!("\n{end}")))
        .map(|(section, _)| section)
        .unwrap_or_else(|| panic!("no {start} section"));
    let mut lines = section.lines().skip_while(|l| {
        let name = l.strip_prefix("  ").unwrap_or_default();
        name != key && name != format!("{key} (required)")
    });
    let first = lines
        .next()
        .unwrap_or_else(|| panic!("{key} is missing from {start}"));
    std::iter::once(first)
        .chain(lines.take_while(|l| !l.is_empty()))
        .collect()
}

/// The values a key's entry must list, straight from the importer's table
/// and the check registry it validates against.
fn allowed_values(spec: &keys::KeySpec) -> Vec<&'static str> {
    let registry = Registry::builtin();
    match spec.allowed {
        Allowed::OneOf(words) => words.to_vec(),
        Allowed::CheckList if spec.scope == Scope::Plan && spec.key == "checks" => {
            registry.names(CheckScope::Plan)
        }
        Allowed::CheckList => registry.names(CheckScope::Item),
        _ => Vec::new(),
    }
}

#[test]
fn every_key_the_importer_accepts_is_listed_with_its_allowed_values() {
    let w = World::new();
    let text = format_text(&w);
    for spec in keys::KEYS {
        let entry = key_entry(&text, spec.scope, spec.key);
        assert_eq!(
            entry[0].ends_with("(required)"),
            spec.required,
            "{}",
            spec.key
        );
        assert!(
            entry.contains(&format!("    {}", spec.description).as_str()),
            "{}: {entry:?}",
            spec.key
        );
        assert!(
            entry.contains(&format!("    Default: {}", spec.default.describe()).as_str()),
            "{}: {entry:?}",
            spec.key
        );
        let want = allowed_values(spec);
        if !want.is_empty() {
            let line = format!("    Allowed: {}", want.join(", "));
            assert!(entry.contains(&line.as_str()), "{}: {entry:?}", spec.key);
        }
    }
    for (key, by) in keys::NOT_YET {
        assert!(
            text.contains(&format!("  {key} (arrives with {by})")),
            "{key}"
        );
    }
}

#[test]
fn json_is_the_key_table() {
    let w = World::new();
    let (code, value) = w.json(&w.root(), &["plan", "format"]);
    assert_eq!(code, 0);
    let entries = value["keys"].as_array().unwrap();
    assert_eq!(entries.len(), keys::KEYS.len());
    for (spec, entry) in keys::KEYS.iter().zip(entries) {
        let scope = match spec.scope {
            Scope::Plan => "plan",
            Scope::Item => "item",
        };
        assert_eq!(entry["scope"], scope);
        assert_eq!(entry["key"], spec.key);
        assert_eq!(entry["required"], spec.required);
        assert_eq!(entry["default"], spec.default.describe());
        let allowed: Vec<&str> = entry["allowed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(allowed, allowed_values(spec), "{}", spec.key);
    }
    assert_eq!(value["example"], EXAMPLE);
    insta::assert_json_snapshot!("plan_format_json", value);
}

#[test]
fn text_output_snapshot() {
    let w = World::new();
    insta::assert_snapshot!("plan_format_text", format_text(&w));
}

#[test]
fn format_needs_no_project_and_never_opens_the_store() {
    let w = World::new();
    // No project exists, and the current directory is not a repo.
    let out = w
        .shogen(&w.root())
        .args(["plan", "format"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        !w.home.path().join("store.db").exists(),
        "plan format created the store"
    );
    // A home that can't hold a store doesn't matter either.
    let missing = w.root().join("no-such-dir").join("home");
    w.shogen(&w.root())
        .env("SHOGEN_HOME", &missing)
        .args(["plan", "format"])
        .assert()
        .success();
    assert!(!missing.exists());
}

#[test]
fn format_does_not_list_removed_triage_key() {
    let w = World::new();
    let text = format_text(&w);
    assert!(!text.contains("triage"), "{text}");
    let (code, v) = w.json(&w.root(), &["plan", "format"]);
    assert_eq!(code, 0, "{v}");
    let keys: Vec<&str> = v["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["key"].as_str().unwrap())
        .collect();
    assert!(!keys.contains(&"triage"), "{keys:?}");
}

/// The dry run of the example, in a fresh project `alpha`.
fn dry_run_example(w: &World, cwd: &std::path::Path) -> Value {
    let path = w.root().join("example.md");
    std::fs::write(&path, EXAMPLE).unwrap();
    let (code, report) = w.json(
        cwd,
        &[
            "--project",
            "alpha",
            "plan",
            "import",
            path.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{report}");
    report
}

#[test]
fn example_plan_imports_with_no_errors() {
    // A project with no repo (item checks default to []).
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    let report = dry_run_example(&w, &w.root());
    assert_eq!(report["errors"], Value::Array(Vec::new()), "{report}");
    assert_eq!(report["warnings"], Value::Array(Vec::new()), "{report}");

    // A project with a repo (item checks default to [commit]).
    let w = World::new();
    let repo = make_repo(&w.root(), "alpha");
    w.shogen(&repo).arg("init").assert().success();
    let report = dry_run_example(&w, &repo);
    assert_eq!(report["errors"], Value::Array(Vec::new()), "{report}");
    assert_eq!(report["warnings"], Value::Array(Vec::new()), "{report}");
}

/// One `shogen ...` invocation named in a plugin skill/agent/rule file:
/// its subcommand path (`["plan", "import"]`) and any long flags (`["--apply"]`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct NamedCommand {
    path: Vec<String>,
    flags: Vec<String>,
}

/// Recursively collect every `.md` file under `dir`, sorted by path.
fn collect_markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_markdown_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
            out.push(path);
        }
    }
}

/// Every inline `` `shogen ...` `` command named outside fenced code blocks.
fn extract_shogen_commands(text: &str) -> BTreeSet<NamedCommand> {
    let mut found = BTreeSet::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        for span in line.split('`').skip(1).step_by(2) {
            let Some(rest) = span.strip_prefix("shogen ") else {
                continue;
            };
            let cmd = rest.split('|').next().unwrap_or(rest);
            let words: Vec<&str> = cmd.split_whitespace().collect();
            let path: Vec<String> = words
                .iter()
                .take_while(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase()))
                .map(ToString::to_string)
                .collect();
            let flags: Vec<String> = words
                .iter()
                .filter(|w| w.len() > 2 && w.starts_with("--"))
                .map(ToString::to_string)
                .collect();
            if !path.is_empty() {
                found.insert(NamedCommand { path, flags });
            }
        }
    }
    found
}

/// Commands explicitly guarded by a runtime `If shogen findings --help succeeds`
/// probe in `plugins/shogen/agents/shogen-reviewer.md` until T-17 lands.
const REVIEWER_PLANNED_COMMANDS: &[&[&str]] = &[&["findings"], &["findings", "submit"]];

fn is_planned_reviewer_command(rel_path: &Path, path: &[String]) -> bool {
    (rel_path == Path::new("agents/shogen-reviewer.md")
        || rel_path == Path::new("claude/agents/shogen-reviewer.md"))
        && REVIEWER_PLANNED_COMMANDS.iter().any(|planned| {
            planned.len() == path.len() && planned.iter().zip(path).all(|(a, b)| a == b)
        })
}

#[test]
fn every_command_the_skill_names_has_help() {
    let plugin_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/shogen");
    let mut files = Vec::new();
    collect_markdown_files(&plugin_root, &mut files);

    let rel_paths: BTreeSet<PathBuf> = files
        .iter()
        .map(|p| p.strip_prefix(&plugin_root).unwrap().to_path_buf())
        .collect();
    assert!(
        rel_paths.contains(Path::new("skills/shogen-draft/SKILL.md")),
        "missing shogen-draft skill in {rel_paths:?}"
    );
    assert!(
        rel_paths.contains(Path::new("agents/shogen-reviewer.md")),
        "missing shogen-reviewer agent in {rel_paths:?}"
    );

    let w = World::new();
    let mut help_cache: BTreeMap<Vec<String>, String> = BTreeMap::new();

    for file in files {
        let rel = file.strip_prefix(&plugin_root).unwrap();
        let content = std::fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", file.display()));
        let commands = extract_shogen_commands(&content);
        assert!(
            !commands.is_empty(),
            "{} named no `shogen` commands",
            rel.display()
        );

        if rel == Path::new("skills/shogen-draft/SKILL.md") {
            let paths: BTreeSet<Vec<String>> = commands.iter().map(|c| c.path.clone()).collect();
            for want in [
                vec!["plan", "format"],
                vec!["plan", "import"],
                vec!["status"],
            ] {
                let want: Vec<String> = want.into_iter().map(str::to_string).collect();
                assert!(
                    paths.contains(&want),
                    "shogen-draft missing expected command {want:?} (found {paths:?})"
                );
            }
        }

        if rel == Path::new("skills/shogen-review/SKILL.md") {
            let paths: BTreeSet<Vec<String>> = commands.iter().map(|c| c.path.clone()).collect();
            for want in [
                vec!["status"],
                vec!["show"],
                vec!["plan", "show"],
                vec!["note"],
            ] {
                let want: Vec<String> = want.into_iter().map(str::to_string).collect();
                assert!(
                    paths.contains(&want),
                    "shogen-review missing expected command {want:?} (found {paths:?})"
                );
            }
        }

        for cmd in commands {
            if is_planned_reviewer_command(rel, &cmd.path) {
                continue;
            }
            let help = help_cache.entry(cmd.path.clone()).or_insert_with(|| {
                let out = w
                    .shogen(&w.root())
                    .args(&cmd.path)
                    .arg("--help")
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}: `shogen {} --help` failed: {}",
                    rel.display(),
                    cmd.path.join(" "),
                    String::from_utf8_lossy(&out.stderr)
                );
                String::from_utf8(out.stdout).unwrap()
            });
            for flag in &cmd.flags {
                assert!(
                    help.contains(flag.as_str()),
                    "{}: `shogen {}` help does not list {flag}",
                    rel.display(),
                    cmd.path.join(" ")
                );
            }
        }
    }
}
