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
    /// A list of commands, each one line of text split into words on
    /// spaces, with quotes grouping words (`model::command::split`).
    CommandList,
    /// An ID: `PLAN-n` for the plan, `T-n` or `OP-n` for an item.
    Id,
    /// One of these words.
    OneOf(&'static [&'static str]),
}

/// What applies when a key is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDefault {
    /// No value. The text says how that reads ("none", "normal", "main").
    Empty(&'static str),
    /// This value, written as YAML. Validation reads it from the table and
    /// checks it like a written value, so the table is the only copy.
    Value(&'static str),
    /// Computed by validation from other values. The text describes the
    /// rule; `validate`'s tests pin each rule to what import does.
    Rule(&'static str),
}

impl KeyDefault {
    /// The default in words, for `plan format` (T-23).
    pub fn describe(self) -> &'static str {
        match self {
            KeyDefault::Empty(text) | KeyDefault::Value(text) | KeyDefault::Rule(text) => text,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct KeySpec {
    pub key: &'static str,
    pub scope: Scope,
    pub allowed: Allowed,
    /// Validation reports a missing required key (`missing_<key>`).
    pub required: bool,
    pub default: KeyDefault,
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
    default: KeyDefault,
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
        default: KeyDefault::Empty("none: required"),
        description,
    }
}

#[rustfmt::skip]
pub const KEYS: &[KeySpec] = &[
    required("id", Scope::Plan, "The plan's ID, such as PLAN-1"),
    key("track", Scope::Plan, Allowed::Text, KeyDefault::Empty("none"), "A label for grouping the plan in lists"),
    key("checks", Scope::Plan, Allowed::CheckList, KeyDefault::Value("[operator]"), "The plan's own checks, which must pass once every item is accepted; the default `operator` is your approval (`shogen approve`). A re-import that omits it keeps the stored checks"),
    key("item_checks", Scope::Plan, Allowed::CheckList, KeyDefault::Rule("the project default ([commit] with a repo, else [])"), "The default checks for the plan's items"),
    key("merge_target", Scope::Plan, Allowed::Text, KeyDefault::Empty("main"), "The branch the merged check looks at"),
    key("base", Scope::Plan, Allowed::Integer, KeyDefault::Empty("none"), "The store version this file was revised from; omitted on a first import"),

    required("id", Scope::Item, "The item's ID, or new-<n> for an item a revised plan adds; must equal the heading"),
    key("summary", Scope::Item, Allowed::OneLine { max_chars: SUMMARY_MAX }, KeyDefault::Empty("none"), "One line saying what the item delivers"),
    key("kind", Scope::Item, Allowed::OneOf(KINDS), KeyDefault::Rule("from the prefix: T-n is task, OP-n is operator; new-<n> is task"), "task, or operator for a task only the operator does"),
    key("depends", Scope::Item, Allowed::IdList, KeyDefault::Value("[]"), "Items this one waits for; each must be accepted first"),
    key("checks", Scope::Item, Allowed::CheckList, KeyDefault::Rule("the plan's item_checks"), "The item's checks, overriding the plan's item_checks"),
    key("risk", Scope::Item, Allowed::OneOf(RISKS), KeyDefault::Empty("normal"), "high, for items whose results need more checking"),
    key("risk_reason", Scope::Item, Allowed::Text, KeyDefault::Empty("none"), "Why the item is high risk, in one line; required with risk"),
    key("track", Scope::Item, Allowed::Text, KeyDefault::Empty("none"), "A label for grouping items in lists"),
    key("triage", Scope::Item, Allowed::OneOf(TRIAGES), KeyDefault::Value("ready"), "ready, or backlog to keep it off the board until triaged"),
    key("model", Scope::Item, Allowed::OneOf(MODELS), KeyDefault::Empty("none"), "The recommended implementer class"),
    key("verify", Scope::Item, Allowed::CommandList, KeyDefault::Empty("none"), "Commands `shogen verify` runs in the repo, without a shell; declaring any adds the verify check, which passes when each one's latest run at the done HEAD, on a clean tree, exited 0"),
];

/// Keys that later packages add. Until then they are unknown keys, but the
/// error says where they come from.
pub const NOT_YET: &[(&str, &str)] = &[
    ("refs", "T-16"),
    ("decisions", "T-18"),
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
pub const PLANNED_CHECKS: &[(&str, &str)] = &[("code-review", "T-17")];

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
        assert!(unknown_check_message("code-review").contains("T-17"));
    }
}
