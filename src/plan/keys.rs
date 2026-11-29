//! The plan format's keys, as data.
//!
//! Validation reads this table, and `shogen plan format` (T-23) will print
//! it, so the format reference can't drift from the importer. A package that
//! adds a key adds a row here.

/// Where a key may appear: the plan's metadata block or an item's block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Plan,
    Item,
}

/// The shape a key's value must have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allowed {
    /// One line of text.
    Text,
    /// One line of text, at most this many characters.
    OneLine { max_chars: usize },
    /// A positive integer.
    Integer,
    /// A list of item IDs, such as `[T-1, OP-2]`.
    IdList,
    /// A list of check names.
    CheckList,
    /// An ID: `PLAN-n` for the plan, `T-n` or `OP-n` for an item.
    Id,
    /// One of these words.
    OneOf(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy)]
pub struct KeySpec {
    pub key: &'static str,
    pub scope: Scope,
    pub allowed: Allowed,
    pub required: bool,
    /// What applies when the key is absent, in words.
    pub default: &'static str,
    pub description: &'static str,
}

/// The longest summary, in characters.
pub const SUMMARY_MAX: usize = 120;

pub const KINDS: &[&str] = &["task", "operator"];
pub const TRIAGES: &[&str] = &["ready", "backlog"];
pub const RISKS: &[&str] = &["high"];
pub const MODELS: &[&str] = &["lightweight", "standard", "advanced", "frontier"];

const fn key(
    key: &'static str,
    scope: Scope,
    allowed: Allowed,
    default: &'static str,
    description: &'static str,
) -> KeySpec {
    KeySpec {
        key,
        scope,
        allowed,
        required: false,
        default,
        description,
    }
}

const fn required(key: &'static str, scope: Scope, description: &'static str) -> KeySpec {
    KeySpec {
        key,
        scope,
        allowed: Allowed::Id,
        required: true,
        default: "",
        description,
    }
}

#[rustfmt::skip]
pub const KEYS: &[KeySpec] = &[
    required("id", Scope::Plan, "The plan's ID, such as PLAN-1"),
    key("track", Scope::Plan, Allowed::Text, "none", "A label for grouping the plan in lists"),
    key("checks", Scope::Plan, Allowed::CheckList, "[]", "The plan's own checks, which must pass once every item is accepted"),
    key("item_checks", Scope::Plan, Allowed::CheckList, "the project default ([])", "The default checks for the plan's items"),
    key("merge_target", Scope::Plan, Allowed::Text, "main", "The branch the merged check looks at"),
    key("base", Scope::Plan, Allowed::Integer, "none", "The store version this file was revised from; omitted on a first import"),

    required("id", Scope::Item, "The item's ID; must equal the heading ID"),
    key("summary", Scope::Item, Allowed::OneLine { max_chars: SUMMARY_MAX }, "none", "One line saying what the item delivers"),
    key("kind", Scope::Item, Allowed::OneOf(KINDS), "from the prefix: T-n is task, OP-n is operator", "task, or operator for a task only the operator does"),
    key("depends", Scope::Item, Allowed::IdList, "[]", "Items this one waits for; each must be accepted first"),
    key("checks", Scope::Item, Allowed::CheckList, "the plan's item_checks", "The item's checks, overriding the plan's item_checks"),
    key("risk", Scope::Item, Allowed::OneOf(RISKS), "normal", "high, for items whose results need more checking"),
    key("risk_reason", Scope::Item, Allowed::OneLine { max_chars: SUMMARY_MAX }, "none", "Why the item is high risk; required with risk"),
    key("track", Scope::Item, Allowed::Text, "none", "A label for grouping items in lists"),
    key("triage", Scope::Item, Allowed::OneOf(TRIAGES), "ready", "ready, or backlog to keep it off the board until triaged"),
    key("model", Scope::Item, Allowed::OneOf(MODELS), "none", "The recommended implementer class"),
];

/// Keys that later packages add. Until then they are unknown keys, but the
/// error says where they come from.
pub const NOT_YET: &[(&str, &str)] = &[
    ("refs", "T-16"),
    ("decisions", "T-18"),
    ("verify", "T-25"),
    ("scope", "PLAN-2"),
    ("after", "PLAN-2"),
    ("max_parallel", "PLAN-2"),
    ("touches", "PLAN-2"),
];

/// Keys that earlier revisions of the format had.
pub const REMOVED: &[(&str, &str)] = &[
    ("tags", "revision 7"),
    ("priority", "revision 7"),
    ("review", "revision 7"),
    ("review_mode", "revision 7"),
    ("acceptance", "revision 5"),
    ("acceptance_mode", "revision 5"),
];

/// Check names a later package implements, and which one. A name in a
/// plan that the build doesn't register is `check_unknown`; this table
/// only makes the message say when it arrives.
pub const PLANNED_CHECKS: &[(&str, &str)] = &[
    ("operator", "T-9"),
    ("commit", "T-11"),
    ("merged", "T-11"),
    ("code-review", "T-17"),
    ("verify", "T-25"),
];

pub fn spec(scope: Scope, key: &str) -> Option<&'static KeySpec> {
    KEYS.iter().find(|k| k.scope == scope && k.key == key)
}

/// Why `key` isn't accepted, for the `unknown_key` message.
pub fn unknown_key_message(key: &str, scope: Scope) -> String {
    let known: Vec<&str> = KEYS
        .iter()
        .filter(|k| k.scope == scope)
        .map(|k| k.key)
        .collect();
    let what = match scope {
        Scope::Plan => "plan",
        Scope::Item => "item",
    };
    if let Some((_, by)) = NOT_YET.iter().find(|(k, _)| *k == key) {
        format!("{key:?} is not part of the format yet (it arrives with {by})")
    } else if let Some((_, when)) = REMOVED.iter().find(|(k, _)| *k == key) {
        format!("{key:?} was removed from the format in {when}")
    } else {
        format!(
            "{key:?} is not a {what} key (allowed: {})",
            known.join(", ")
        )
    }
}

/// The `check_unknown` message for a name this build doesn't register.
pub fn unknown_check_message(name: &str) -> String {
    match PLANNED_CHECKS.iter().find(|(n, _)| *n == name) {
        Some((_, by)) => {
            format!("check {name:?} is not implemented in this build (it arrives with {by})")
        }
        None => format!("{name:?} is not a known check"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemKind, ModelClass, Named, Risk, Triage};

    #[test]
    fn word_lists_match_the_model_names() {
        assert_eq!(KINDS, ItemKind::names().as_slice());
        assert_eq!(TRIAGES, Triage::names().as_slice());
        assert_eq!(RISKS, Risk::names().as_slice());
        assert_eq!(MODELS, ModelClass::names().as_slice());
    }

    #[test]
    fn each_scope_has_one_row_per_key() {
        for scope in [Scope::Plan, Scope::Item] {
            let mut keys: Vec<&str> = KEYS
                .iter()
                .filter(|k| k.scope == scope)
                .map(|k| k.key)
                .collect();
            let n = keys.len();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), n, "{scope:?}");
            assert!(spec(scope, "id").is_some_and(|k| k.required));
        }
    }

    #[test]
    fn future_and_removed_keys_are_not_in_the_table() {
        for (key, _) in NOT_YET.iter().chain(REMOVED) {
            assert!(
                spec(Scope::Plan, key).is_none() && spec(Scope::Item, key).is_none(),
                "{key}"
            );
        }
        assert!(unknown_key_message("refs", Scope::Item).contains("T-16"));
        assert!(unknown_key_message("tags", Scope::Item).contains("revision 7"));
        assert!(unknown_key_message("bogus", Scope::Item).contains("allowed: id, summary"));
        assert!(unknown_check_message("merged").contains("T-11"));
    }
}
