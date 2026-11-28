//! The check registry and acceptance.
//!
//! A check is a named kind with a target scope and a pure function that says
//! `passed`, `pending` or `failed`, with one line of text. Items and plans
//! store the names of their checks (resolved at creation); this module
//! evaluates them. The registry is passed in, like the migration list, so
//! tests can register kinds that later packages implement. This build
//! registers none, so every done item is accepted.

use serde::Serialize;

use super::Snapshot;
use crate::model::{Item, ItemId, Plan, State};

/// What a check kind can be attached to. T-6 uses this to reject a
/// plan-only check on an item (`check_plan_only`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckScope {
    Item,
    Plan,
}

/// What a check function returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Passed,
    Pending,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckResult {
    pub status: CheckStatus,
    /// One line, shown as is.
    pub text: String,
}

impl CheckResult {
    pub fn new(status: CheckStatus, text: impl Into<String>) -> CheckResult {
        CheckResult {
            status,
            text: text.into(),
        }
    }
}

/// What a check is being evaluated for.
#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    Item(&'a Item),
    Plan(&'a Plan),
}

impl Target<'_> {
    pub fn id(&self) -> &ItemId {
        match self {
            Target::Item(item) => &item.id,
            Target::Plan(plan) => &plan.id,
        }
    }
}

/// Everything a check function may read. Later packages add inputs here
/// (T-11 adds read-only git results) without changing every signature.
#[derive(Clone, Copy)]
pub struct CheckCtx<'a> {
    pub snapshot: &'a Snapshot,
    pub registry: &'a Registry,
}

/// A check function: pure, over the context and its target.
pub type CheckFn = fn(&CheckCtx<'_>, Target<'_>) -> CheckResult;

#[derive(Debug, Clone, Copy)]
pub struct CheckKind {
    pub name: &'static str,
    pub scope: CheckScope,
    pub eval: CheckFn,
}

/// The registered check kinds.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    kinds: Vec<CheckKind>,
}

impl Registry {
    pub fn new(kinds: Vec<CheckKind>) -> Registry {
        Registry { kinds }
    }

    /// The kinds this build ships. None yet: `operator` (T-9), `commit` and
    /// `merged` (T-11), `code-review` (T-17) and `verify` (T-25) add theirs.
    pub fn builtin() -> Registry {
        Registry::new(Vec::new())
    }

    pub fn get(&self, name: &str) -> Option<&CheckKind> {
        self.kinds.iter().find(|k| k.name == name)
    }

    /// The scope a check name is registered for; `None` if it is unknown.
    pub fn scope_of(&self, name: &str) -> Option<CheckScope> {
        self.get(name).map(|k| k.scope)
    }
}

/// The result for one named check on one item or plan, after waivers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    Pending,
    Failed,
    /// Waived by the operator (T-10). Counts as a pass.
    Waived,
}

impl Outcome {
    /// Passed or waived.
    pub fn is_pass(self) -> bool {
        matches!(self, Outcome::Passed | Outcome::Waived)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Passed => "passed",
            Outcome::Pending => "pending",
            Outcome::Failed => "failed",
            Outcome::Waived => "waived",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckOutcome {
    pub name: String,
    pub outcome: Outcome,
    pub text: String,
    /// The waiver's reason, when the check was waived.
    pub reason: Option<String>,
}

/// The event that waives a check: payload `{"check": <name>, "reason": <text>}`.
/// Written by `waive` (T-10).
pub const WAIVED_EVENT: &str = "check_waived";
/// The event `reopen` writes (T-9). Waivers before it no longer count.
pub const REOPENED_EVENT: &str = "reopened";

/// Evaluate every check on an item, in the order the item lists them.
pub fn evaluate_item(ctx: &CheckCtx<'_>, item: &Item) -> Vec<CheckOutcome> {
    evaluate_all(ctx, Target::Item(item), &item.checks)
}

/// Evaluate a plan's own checks, in order.
pub fn evaluate_plan(ctx: &CheckCtx<'_>, plan: &Plan) -> Vec<CheckOutcome> {
    evaluate_all(ctx, Target::Plan(plan), &plan.checks)
}

fn evaluate_all(ctx: &CheckCtx<'_>, target: Target<'_>, names: &[String]) -> Vec<CheckOutcome> {
    names
        .iter()
        .map(|name| evaluate_one(ctx, target, name))
        .collect()
}

fn evaluate_one(ctx: &CheckCtx<'_>, target: Target<'_>, name: &str) -> CheckOutcome {
    if let Some(reason) = waiver(ctx.snapshot, target.id(), name) {
        return CheckOutcome {
            name: name.to_string(),
            outcome: Outcome::Waived,
            text: format!("{name} waived: {reason}"),
            reason: Some(reason),
        };
    }
    let Some(kind) = ctx.registry.get(name) else {
        // Fail closed: a check this build doesn't know never passes, so an
        // item that has one is never accepted by mistake.
        return CheckOutcome {
            name: name.to_string(),
            outcome: Outcome::Pending,
            text: format!("{name}: unknown check kind in this build"),
            reason: None,
        };
    };
    let result = (kind.eval)(ctx, target);
    let outcome = match result.status {
        CheckStatus::Passed => Outcome::Passed,
        CheckStatus::Pending => Outcome::Pending,
        CheckStatus::Failed => Outcome::Failed,
    };
    CheckOutcome {
        name: name.to_string(),
        outcome,
        text: result.text,
        reason: None,
    }
}

/// The reason of the latest waiver of `check` on `subject`, if one counts.
/// A waiver counts only when it comes after the subject's latest `reopened`
/// event, so an old waiver never passes a check again after a reopen. It may
/// come before or after `done`.
fn waiver(snapshot: &Snapshot, subject: &ItemId, check: &str) -> Option<String> {
    let reopened = snapshot
        .events_for(subject)
        .filter(|e| e.kind == REOPENED_EVENT)
        .map(|e| e.id)
        .max()
        .unwrap_or(0);
    snapshot
        .events_for(subject)
        .filter(|e| e.kind == WAIVED_EVENT && e.id > reopened)
        .filter(|e| e.payload.get("check").and_then(|c| c.as_str()) == Some(check))
        .last()
        .map(|e| {
            e.payload
                .get("reason")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string()
        })
}

/// Accepted: done, and every check passed or was waived. An item with no
/// checks is accepted as soon as it is done.
pub fn is_accepted(item: &Item, checks: &[CheckOutcome]) -> bool {
    item.state == State::Done && checks.iter().all(|c| c.outcome.is_pass())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::fixture::{Fx, id, test_registry};
    use crate::model::State;
    use serde_json::json;

    fn outcomes(fx: Fx, item: &str) -> Vec<(String, Outcome)> {
        let snap = fx.build();
        let reg = test_registry();
        let ctx = CheckCtx {
            snapshot: &snap,
            registry: &reg,
        };
        evaluate_item(&ctx, snap.item(&id(item)).unwrap())
            .into_iter()
            .map(|c| (c.name, c.outcome))
            .collect()
    }

    #[test]
    fn check_outcomes_table() {
        let base = || {
            Fx::new().item("T-1", |i| {
                i.state = State::Done;
                i.checks = vec!["tests".into()];
            })
        };
        let waive = |reason: &str| json!({"check": "tests", "reason": reason});
        let cases: Vec<(&str, Fx, Outcome)> = vec![
            ("no event is pending", base(), Outcome::Pending),
            (
                "passed",
                base().event("T-1", "tests_passed", json!({})),
                Outcome::Passed,
            ),
            (
                "failed",
                base().event("T-1", "tests_failed", json!({})),
                Outcome::Failed,
            ),
            (
                "latest result wins",
                base().event("T-1", "tests_failed", json!({})).event(
                    "T-1",
                    "tests_passed",
                    json!({}),
                ),
                Outcome::Passed,
            ),
            (
                "waiver beats a failure",
                base().event("T-1", "tests_failed", json!({})).event(
                    "T-1",
                    WAIVED_EVENT,
                    waive("flaky"),
                ),
                Outcome::Waived,
            ),
            (
                "waiver before done still counts",
                base().event("T-1", WAIVED_EVENT, waive("not needed")),
                Outcome::Waived,
            ),
            (
                "waiver for another check doesn't count",
                base().event(
                    "T-1",
                    WAIVED_EVENT,
                    json!({"check": "merged", "reason": "x"}),
                ),
                Outcome::Pending,
            ),
            (
                "waiver on another item doesn't count",
                base()
                    .item("T-2", |_| {})
                    .event("T-2", WAIVED_EVENT, waive("x")),
                Outcome::Pending,
            ),
            (
                "reopen voids an earlier waiver",
                base().event("T-1", WAIVED_EVENT, waive("x")).event(
                    "T-1",
                    REOPENED_EVENT,
                    json!({}),
                ),
                Outcome::Pending,
            ),
            (
                "a waiver after the reopen counts",
                base()
                    .event("T-1", WAIVED_EVENT, waive("x"))
                    .event("T-1", REOPENED_EVENT, json!({}))
                    .event("T-1", WAIVED_EVENT, waive("y")),
                Outcome::Waived,
            ),
        ];
        for (name, fx, want) in cases {
            assert_eq!(outcomes(fx, "T-1"), [("tests".to_string(), want)], "{name}");
        }
    }

    #[test]
    fn waivers_keep_their_reason() {
        let snap = Fx::new()
            .item("T-1", |i| i.checks = vec!["tests".into()])
            .event(
                "T-1",
                WAIVED_EVENT,
                json!({"check": "tests", "reason": "covered by T-2"}),
            )
            .build();
        let reg = test_registry();
        let ctx = CheckCtx {
            snapshot: &snap,
            registry: &reg,
        };
        let got = evaluate_item(&ctx, snap.item(&id("T-1")).unwrap());
        assert_eq!(got[0].reason.as_deref(), Some("covered by T-2"));
        assert_eq!(got[0].text, "tests waived: covered by T-2");
    }

    #[test]
    fn unknown_check_kinds_fail_closed() {
        let got = outcomes(
            Fx::new().item("T-1", |i| {
                i.state = State::Done;
                i.checks = vec!["merged".into()];
            }),
            "T-1",
        );
        assert_eq!(got, [("merged".to_string(), Outcome::Pending)]);
    }

    #[test]
    fn checks_keep_the_items_order() {
        let got = outcomes(
            Fx::new()
                .item("T-1", |i| i.checks = vec!["tests".into(), "lint".into()])
                .event("T-1", "lint_passed", json!({})),
            "T-1",
        );
        assert_eq!(
            got,
            [
                ("tests".to_string(), Outcome::Pending),
                ("lint".to_string(), Outcome::Passed)
            ]
        );
    }

    #[test]
    fn no_checks_means_accepted_when_done() {
        let snap = Fx::new()
            .item("T-1", |i| i.state = State::Done)
            .item("T-2", |i| i.state = State::InProgress)
            .item("T-3", |i| i.state = State::Cancelled)
            .build();
        for (item, want) in [("T-1", true), ("T-2", false), ("T-3", false)] {
            assert_eq!(
                is_accepted(snap.item(&id(item)).unwrap(), &[]),
                want,
                "{item}"
            );
        }
    }

    #[test]
    fn builtin_registry_is_empty_and_scopes_are_declared() {
        assert!(Registry::builtin().get("merged").is_none());
        let reg = test_registry();
        assert_eq!(reg.scope_of("tests"), Some(CheckScope::Item));
        assert_eq!(reg.scope_of("signoff"), Some(CheckScope::Plan));
        assert_eq!(reg.scope_of("nope"), None);
    }
}
