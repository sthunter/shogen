//! CLI integration tests for `plan format` and the `shogen-plan` skill (T-23).

mod common;

use common::{World, make_repo};
use serde_json::Value;
use shogen::derive::checks::{CheckScope, Registry};
use shogen::plan::format::EXAMPLE;
use shogen::plan::keys::{self, Allowed, Scope};

const SKILL: &str = include_str!("../skills/shogen-plan/SKILL.md");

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

/// Every `shogen ...` command the skill names, as its subcommand words:
/// `shogen plan import <file>` is ["plan", "import"].
fn skill_commands() -> Vec<Vec<String>> {
    let mut found: Vec<Vec<String>> = Vec::new();
    for span in SKILL.split('`').skip(1).step_by(2) {
        let Some(rest) = span.strip_prefix("shogen ") else {
            continue;
        };
        let words: Vec<String> = rest
            .split_whitespace()
            .take_while(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase()))
            .map(str::to_string)
            .collect();
        if !found.contains(&words) {
            found.push(words);
        }
    }
    found
}

#[test]
fn every_command_the_skill_names_has_help() {
    let commands = skill_commands();
    for want in [
        vec!["plan", "format"],
        vec!["plan", "import"],
        vec!["status"],
    ] {
        assert!(
            commands.contains(&want.iter().map(|s| s.to_string()).collect()),
            "{want:?}"
        );
    }
    let w = World::new();
    for words in commands {
        let out = w
            .shogen(&w.root())
            .args(&words)
            .arg("--help")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "shogen {} --help failed: {}",
            words.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
