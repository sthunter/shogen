//! The plan format reference that `shogen plan format` prints (T-23).
//!
//! Built from the key table in `keys` and the check registry, so the
//! reference says exactly what the importer accepts. The prose about
//! document structure is written here, next to the parser it describes;
//! the example plan is a real file that a test imports.

use serde::Serialize;

use super::keys::{self, Allowed, KeySpec, Scope};
use crate::derive::checks::{CheckScope, Registry};

/// A complete plan with two items, which imports with no errors into a
/// new project (`format_example_imports_cleanly` in tests/plan_format.rs).
pub const EXAMPLE: &str = include_str!("format_example.md");

/// How a plan file is laid out, as `parse` reads it.
pub const STRUCTURE: &str = "\
A plan is one Markdown file:

1. Title: the first `# Title` heading. Required.
2. Plan metadata: a fenced ```yaml block before the first `##` heading,
   holding the plan keys below. Required; `id` is required in it.
3. Header sections, all optional: `## Goal`, `## Constraints`,
   `## Non-goals` and `## Success criteria` (matched without regard to
   case). Each runs to the next `##` heading or item heading. Other `##`
   headings are allowed and ignored, so items may sit under a heading such
   as `## Work packages`.
4. Items: a `### <ID>: <Title>` heading, where <ID> is `T-<n>` for a task,
   `OP-<n>` for a task only the operator does, or `new-<n>` for an item a
   revised plan adds (it gets its real ID on import). The title is
   required. Each item runs to the next `#`, `##` or `###` heading.
   - The first fenced ```yaml block after the heading holds the item keys
     below. Required; its `id` must equal the heading's ID.
   - The text after that block is the item's spec, kept as Markdown.
   - An optional `#### Acceptance criteria` subsection runs to the next
     heading; any later `####` subsection is part of the spec.
   A `###` heading that looks like an item but doesn't match (`WP-3: x`,
   `T-3 x`) is ignored, with a warning.

IDs and references:
- A dependency is a bare item ID (`T-3`, `OP-1`), or a `new-<n>` key from
  the same file. Every dependency waits for its upstream to be accepted.
  No self-edges, no cycles, and every target must exist in the file or the
  project.
- An ID already used in the project outside this plan is an error.
- A revised plan keeps its existing IDs, uses `new-<n>` for added items,
  and sets `base` to the version it was revised from.

Check a file with `shogen plan import <file>`: it writes nothing without
--apply, and reports every error with its line.";

/// The whole reference: one value for text and `--json`.
#[derive(Debug, Serialize)]
pub struct FormatReference {
    pub structure: &'static str,
    /// Plan keys first, then item keys, in table order.
    pub keys: Vec<KeyEntry>,
    /// Keys the importer rejects today, and the package that adds each.
    pub later_keys: Vec<LaterKey>,
    pub example: &'static str,
}

#[derive(Debug, Serialize)]
pub struct KeyEntry {
    /// `plan` or `item`.
    pub scope: &'static str,
    pub key: &'static str,
    pub required: bool,
    /// The value's shape in words, such as "a positive integer".
    pub value: String,
    /// The words a value may be, or the check names a list may hold.
    /// Empty when the value is free (text, an integer, IDs).
    pub allowed: Vec<String>,
    /// What applies when the key is absent, in words.
    pub default: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Serialize)]
pub struct LaterKey {
    pub key: &'static str,
    pub arrives_with: &'static str,
}

/// The reference for this build's key table and registered checks.
pub fn reference(registry: &Registry) -> FormatReference {
    FormatReference {
        structure: STRUCTURE,
        keys: keys::KEYS
            .iter()
            .map(|spec| entry(spec, registry))
            .collect(),
        later_keys: keys::NOT_YET
            .iter()
            .map(|&(key, arrives_with)| LaterKey { key, arrives_with })
            .collect(),
        example: EXAMPLE,
    }
}

/// Which registered checks a check-list key may name. This mirrors the
/// scope `validate` passes for each key: the plan's own `checks` take plan
/// checks; `item_checks` and an item's `checks` take item checks.
fn check_scope(spec: &KeySpec) -> CheckScope {
    if spec.scope == Scope::Plan && spec.key == "checks" {
        CheckScope::Plan
    } else {
        CheckScope::Item
    }
}

fn entry(spec: &KeySpec, registry: &Registry) -> KeyEntry {
    let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let (value, allowed) = match spec.allowed {
        Allowed::Text => ("one line of text".to_string(), Vec::new()),
        Allowed::OneLine { max_chars } => (
            format!("one line of text, at most {max_chars} characters"),
            Vec::new(),
        ),
        Allowed::Integer => ("a positive integer".to_string(), Vec::new()),
        Allowed::IdList => (
            "a list of item IDs, such as [T-1, OP-2]".to_string(),
            Vec::new(),
        ),
        Allowed::CheckList => (
            "a list of check names, such as [a, b]".to_string(),
            words(&registry.names(check_scope(spec))),
        ),
        Allowed::CommandList => (
            "a list of commands, such as [\"cargo test\"]; each is split on spaces, with quotes grouping words, and run without a shell".to_string(),
            Vec::new(),
        ),
        Allowed::Id => {
            let shape = match spec.scope {
                Scope::Plan => "a plan ID: PLAN-<n>",
                Scope::Item => "an item ID: T-<n>, OP-<n> or new-<n>",
            };
            (shape.to_string(), Vec::new())
        }
        Allowed::OneOf(list) => ("one word from the allowed list".to_string(), words(list)),
    };
    KeyEntry {
        scope: match spec.scope {
            Scope::Plan => "plan",
            Scope::Item => "item",
        },
        key: spec.key,
        required: spec.required,
        value,
        allowed,
        default: spec.default.describe(),
        description: spec.description,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_in_the_table_is_in_the_reference() {
        let r = reference(&Registry::builtin());
        assert_eq!(r.keys.len(), keys::KEYS.len());
        for (spec, entry) in keys::KEYS.iter().zip(&r.keys) {
            assert_eq!(spec.key, entry.key);
            if let Allowed::OneOf(list) = spec.allowed {
                assert_eq!(entry.allowed, list.to_vec(), "{}", spec.key);
            }
        }
    }

    #[test]
    fn check_lists_name_the_registered_checks_for_their_scope() {
        let r = reference(&Registry::builtin());
        let allowed = |scope: &str, key: &str| {
            r.keys
                .iter()
                .find(|e| e.scope == scope && e.key == key)
                .map(|e| e.allowed.clone())
                .unwrap()
        };
        assert_eq!(allowed("plan", "checks"), ["operator"]);
        assert_eq!(
            allowed("plan", "item_checks"),
            ["commit", "merged", "verify"]
        );
        assert_eq!(allowed("item", "checks"), ["commit", "merged", "verify"]);
    }
}
