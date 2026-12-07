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
use super::githeads::{self, GitHead, ItemGit, Merged, MergedKey};
use super::verify;
use crate::model::{Item, ItemId, ItemKind, Plan, State};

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
/// without changing every signature. Git answers (T-11) live in the
/// snapshot (`snapshot.git`), gathered when it was loaded.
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

    /// The kinds this build ships: `operator` (T-9), `commit` and `merged`
    /// (T-11), and `verify` (T-25). `code-review` (T-17) adds its own.
    pub fn builtin() -> Registry {
        Registry::new(vec![
            CheckKind {
                name: OPERATOR_CHECK,
                scope: CheckScope::Plan,
                eval: operator_check,
            },
            CheckKind {
                name: COMMIT_CHECK,
                scope: CheckScope::Item,
                eval: commit_check,
            },
            CheckKind {
                name: MERGED_CHECK,
                scope: CheckScope::Item,
                eval: merged_check,
            },
            CheckKind {
                name: VERIFY_CHECK,
                scope: CheckScope::Item,
                eval: verify_check,
            },
        ])
    }

    pub fn get(&self, name: &str) -> Option<&CheckKind> {
        self.kinds.iter().find(|k| k.name == name)
    }

    /// The names registered for `scope`, in registration order.
    pub fn names(&self, scope: CheckScope) -> Vec<&'static str> {
        self.kinds
            .iter()
            .filter(|k| k.scope == scope)
            .map(|k| k.name)
            .collect()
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
/// The event that lets a dependent go ahead without one upstream, written on
/// the dependent by `waive --dep` (T-10): payload
/// `{"dep": <upstream id>, "reason": <text>, "note_id": <n>}`.
pub const DEP_WAIVED_EVENT: &str = "dep_waived";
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
    latest_waiver(snapshot, subject, WAIVED_EVENT, "check", check)
}

/// The reason `dependent` may go ahead without `upstream` (`waive --dep`),
/// if a waiver counts. Like a check waiver, a reopen of the dependent voids
/// it: the reopened work is judged afresh.
pub fn dep_waiver(snapshot: &Snapshot, dependent: &ItemId, upstream: &ItemId) -> Option<String> {
    latest_waiver(
        snapshot,
        dependent,
        DEP_WAIVED_EVENT,
        "dep",
        &upstream.to_string(),
    )
}

/// The reason of the latest `kind` event on `subject` whose payload `key`
/// equals `value`, among those after the subject's latest `reopened` event.
fn latest_waiver(
    snapshot: &Snapshot,
    subject: &ItemId,
    kind: &str,
    key: &str,
    value: &str,
) -> Option<String> {
    let reopened = snapshot
        .events_for(subject)
        .filter(|e| e.kind == REOPENED_EVENT)
        .map(|e| e.id)
        .max()
        .unwrap_or(0);
    snapshot
        .events_for(subject)
        .filter(|e| e.kind == kind && e.id > reopened)
        .filter(|e| e.payload.get(key).and_then(|c| c.as_str()) == Some(value))
        .last()
        .map(|e| {
            e.payload
                .get("reason")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string()
        })
}

/// The plan check the operator approves: `approve <plan>` (T-9).
pub const OPERATOR_CHECK: &str = "operator";
/// The event `approve` writes on the plan.
pub const APPROVED_EVENT: &str = "approved";
/// Events on a plan's items that change what the operator would be approving.
/// An approval counts only if it comes after every one of them.
const ITEM_CHANGE_EVENTS: &[&str] = &[
    "claimed",
    "released",
    "done",
    "cancelled",
    REOPENED_EVENT,
    "closed",
    WAIVED_EVENT,
];

/// The `operator` check, for plans: every item is accepted or cancelled, and
/// the plan's latest `approved` event is newer than the last change to any
/// of its items. Compares `events.id`, not timestamps, so a change in the
/// same millisecond as the approval still counts, and read-time checks such
/// as `merged` can't disagree with it.
fn operator_check(ctx: &CheckCtx<'_>, target: Target<'_>) -> CheckResult {
    let Target::Plan(plan) = target else {
        // Registered for plans only (`CheckScope::Plan`), so validation never
        // attaches it to an item.
        return CheckResult::new(CheckStatus::Failed, "operator applies to plans only");
    };
    let snap = ctx.snapshot;
    let members: Vec<&ItemId> = snap
        .plan_of
        .iter()
        .filter(|(_, slot)| slot.plan == plan.id)
        .map(|(id, _)| id)
        .collect();

    let mut unfinished = 0;
    for id in &members {
        let Some(item) = snap.item(id) else { continue };
        if item.state == State::Cancelled {
            continue;
        }
        if !is_accepted(item, &evaluate_item(ctx, item)) {
            unfinished += 1;
        }
    }
    if unfinished > 0 {
        return CheckResult::new(
            CheckStatus::Pending,
            format!("{unfinished} item(s) not yet accepted"),
        );
    }

    let Some(approval) = snap
        .events_for(&plan.id)
        .filter(|e| e.kind == APPROVED_EVENT)
        .last()
    else {
        return CheckResult::new(CheckStatus::Pending, "awaiting approval");
    };
    let last_change = snap
        .events
        .iter()
        .filter(|e| ITEM_CHANGE_EVENTS.contains(&e.kind.as_str()))
        .filter(|e| e.subject.as_ref().is_some_and(|s| members.contains(&s)))
        .map(|e| e.id)
        .max()
        .unwrap_or(0);
    if approval.id > last_change {
        CheckResult::new(
            CheckStatus::Passed,
            format!("approved by {}", approval.actor),
        )
    } else {
        CheckResult::new(
            CheckStatus::Pending,
            "awaiting approval: items changed since the last approval",
        )
    }
}

/// The item check that wants a commit between claim and done.
pub const COMMIT_CHECK: &str = "commit";
/// The item check that waits for the done commit to reach the merge target.
pub const MERGED_CHECK: &str = "merged";

/// What the two git checks share: the item, its recorded range once it is
/// done, or the result to return instead.
fn git_subject<'t>(
    ctx: &CheckCtx<'_>,
    target: Target<'t>,
) -> Result<(&'t Item, ItemGit, GitHead), CheckResult> {
    let Target::Item(item) = target else {
        return Err(CheckResult::new(
            CheckStatus::Failed,
            "this check applies to items only",
        ));
    };
    // Operator items are the operator's own work, with no commit to wait for.
    if item.kind == ItemKind::Operator {
        return Err(CheckResult::new(
            CheckStatus::Passed,
            "not applicable to operator items",
        ));
    }
    if item.state != State::Done {
        return Err(CheckResult::new(CheckStatus::Pending, "not done yet"));
    }
    match githeads::item_git(ctx.snapshot, &item.id) {
        Some(git) => match git.done.clone() {
            Some(done) => Ok((item, git, done)),
            None => Err(CheckResult::new(
                CheckStatus::Failed,
                "no git HEAD was recorded at done",
            )),
        },
        None => Err(CheckResult::new(
            CheckStatus::Failed,
            "no git HEAD was recorded at claim",
        )),
    }
}

/// `commit`: the done HEAD differs from the item's `base_head`, and the tree
/// was clean at done (or `--allow-dirty` was given, with its reason). The
/// base is the first claim's HEAD, so a second session that finishes after a
/// partway release still passes.
fn commit_check(ctx: &CheckCtx<'_>, target: Target<'_>) -> CheckResult {
    let (_, git, done) = match git_subject(ctx, target) {
        Ok(subject) => subject,
        Err(result) => return result,
    };
    if done.repo != git.base.repo {
        return CheckResult::new(
            CheckStatus::Failed,
            format!(
                "claimed in repo {} but done in repo {}; run done from the repo the work was in",
                git.base.repo, done.repo
            ),
        );
    }
    if done.head == git.base.head {
        return CheckResult::new(
            CheckStatus::Failed,
            format!(
                "no commit since claim (HEAD is still {})",
                githeads::short(&done.head)
            ),
        );
    }
    let range = format!(
        "{}..{}",
        if git.base.head.is_empty() {
            "(no commits)"
        } else {
            githeads::short(&git.base.head)
        },
        githeads::short(&done.head)
    );
    match (done.clean, &done.allow_dirty_reason) {
        (true, _) => CheckResult::new(CheckStatus::Passed, format!("committed {range}")),
        (false, Some(reason)) => CheckResult::new(
            CheckStatus::Passed,
            format!("committed {range}; tree was dirty at done, allowed: {reason}"),
        ),
        (false, None) => CheckResult::new(
            CheckStatus::Failed,
            format!("committed {range}, but the tree was dirty at done"),
        ),
    }
}

/// `merged`: the done HEAD is an ancestor of the plan's merge target
/// (default `main`). Shogen merges nothing; it sees the merge `/land`, the
/// operator or the runner made. The answer comes from the snapshot's git
/// facts, asked once when the snapshot was loaded.
fn merged_check(ctx: &CheckCtx<'_>, target: Target<'_>) -> CheckResult {
    let (item, _, done) = match git_subject(ctx, target) {
        Ok(subject) => subject,
        Err(result) => return result,
    };
    let branch = githeads::merge_target(ctx.snapshot, item);
    let key = MergedKey {
        repo_path: done.repo_path.clone(),
        head: done.head.clone(),
        target: branch.clone(),
    };
    let short = githeads::short(&done.head);
    match ctx.snapshot.git.merged.get(&key) {
        Some(Merged::Yes) => {
            CheckResult::new(CheckStatus::Passed, format!("{short} is in {branch}"))
        }
        Some(Merged::No) => CheckResult::new(
            CheckStatus::Pending,
            format!("{short} is not in {branch} yet"),
        ),
        Some(Merged::Unknown(why)) => CheckResult::new(
            CheckStatus::Pending,
            format!("cannot tell whether {short} is in {branch}: {why}"),
        ),
        None => CheckResult::new(
            CheckStatus::Pending,
            format!("not yet checked against {branch}"),
        ),
    }
}

/// The item check over the declared verify commands (T-25).
pub const VERIFY_CHECK: &str = "verify";

/// `verify`: every declared command's latest run that counts for the done
/// HEAD (same repo and HEAD, clean tree) exited 0. Pending while a command
/// has no such run; failed when the latest such run failed. Runs at other
/// HEADs, and runs on a dirty tree, never count, however they ended.
fn verify_check(ctx: &CheckCtx<'_>, target: Target<'_>) -> CheckResult {
    let (item, _, done) = match git_subject(ctx, target) {
        Ok(subject) => subject,
        Err(result) => return result,
    };
    if item.verify.is_empty() {
        // Import never gives an item the check without commands.
        return CheckResult::new(CheckStatus::Failed, "no verify commands are declared");
    }
    let short = githeads::short(&done.head);
    let runs = verify::runs(ctx.snapshot, &item.id);
    let mut failed = Vec::new();
    let mut missing = Vec::new();
    for command in &item.verify {
        let latest = runs
            .iter()
            .rev()
            .find(|r| &r.command == command && r.counts_for(&done));
        match latest {
            Some(run) if run.passed() => {}
            Some(run) => failed.push(format!("`{command}` ({})", run.outcome_text())),
            None => missing.push(format!("`{command}`")),
        }
    }
    if !failed.is_empty() {
        return CheckResult::new(
            CheckStatus::Failed,
            format!("failed at {short}: {}", failed.join(", ")),
        );
    }
    if !missing.is_empty() {
        return CheckResult::new(
            CheckStatus::Pending,
            format!(
                "no run at {short} on a clean tree yet: {}; run `shogen verify {}`",
                missing.join(", "),
                item.id
            ),
        );
    }
    CheckResult::new(
        CheckStatus::Passed,
        format!("{} command(s) passed at {short}", item.verify.len()),
    )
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
    fn builtin_registry_and_scopes_are_declared() {
        let builtin = Registry::builtin();
        assert_eq!(builtin.scope_of("commit"), Some(CheckScope::Item));
        assert_eq!(builtin.scope_of("merged"), Some(CheckScope::Item));
        assert_eq!(builtin.scope_of("operator"), Some(CheckScope::Plan));
        assert_eq!(builtin.scope_of("verify"), Some(CheckScope::Item));
        let reg = test_registry();
        assert_eq!(reg.scope_of("tests"), Some(CheckScope::Item));
        assert_eq!(reg.scope_of("signoff"), Some(CheckScope::Plan));
        assert_eq!(reg.scope_of("nope"), None);
    }

    // -------------------------------------------------------------- verify

    fn verify_outcome(runs: &[serde_json::Value]) -> (CheckStatus, String) {
        let head = |phase: &str, head: &str| json!({"phase": phase, "repo": "r", "repo_path": "/repo", "head": head, "clean": true});
        let mut fx = Fx::new()
            .item("T-1", |i| {
                i.state = State::Done;
                i.checks = vec![VERIFY_CHECK.into()];
                i.verify = vec!["a".into(), "b".into()];
            })
            .event("T-1", githeads::GIT_HEAD_EVENT, head("claim", "base"))
            .event("T-1", githeads::GIT_HEAD_EVENT, head("done", "done"));
        for run in runs {
            fx = fx.event("T-1", verify::VERIFIED_EVENT, run.clone());
        }
        let snap = fx.build();
        let reg = Registry::builtin();
        let ctx = CheckCtx {
            snapshot: &snap,
            registry: &reg,
        };
        let result = verify_check(&ctx, Target::Item(snap.item(&id("T-1")).unwrap()));
        (result.status, result.text)
    }

    fn run(
        command: &str,
        exit: Option<i32>,
        f: impl FnOnce(&mut serde_json::Value),
    ) -> serde_json::Value {
        let mut v = json!({"command": command, "exit_code": exit, "timed_out": false,
            "duration_ms": 1, "repo_path": "/repo", "head": "done", "clean": true});
        f(&mut v);
        v
    }

    #[test]
    fn verify_check_table() {
        use CheckStatus::*;
        let ok = |c: &str| run(c, Some(0), |_| {});
        let fail = |c: &str| run(c, Some(1), |_| {});
        let cases: Vec<(&str, Vec<serde_json::Value>, CheckStatus)> = vec![
            ("no runs", vec![], Pending),
            ("one of two passed", vec![ok("a")], Pending),
            ("both passed", vec![ok("a"), ok("b")], Passed),
            (
                "a later failure wins",
                vec![ok("a"), ok("b"), fail("a")],
                Failed,
            ),
            (
                "a later pass wins",
                vec![fail("a"), ok("a"), ok("b")],
                Passed,
            ),
            ("a failure with another missing", vec![fail("a")], Failed),
            (
                "other HEAD",
                vec![ok("a"), run("b", Some(0), |v| v["head"] = "base".into())],
                Pending,
            ),
            (
                "other repo",
                vec![
                    ok("a"),
                    run("b", Some(0), |v| v["repo_path"] = "/elsewhere".into()),
                ],
                Pending,
            ),
            (
                "dirty",
                vec![ok("a"), run("b", Some(0), |v| v["clean"] = false.into())],
                Pending,
            ),
            (
                "a dirty failure doesn't count",
                vec![
                    ok("a"),
                    ok("b"),
                    run("b", Some(1), |v| v["clean"] = false.into()),
                ],
                Passed,
            ),
            (
                "no commits",
                vec![
                    ok("a"),
                    run("b", Some(0), |v| v["head"] = serde_json::Value::Null),
                ],
                Pending,
            ),
            (
                "timed out",
                vec![ok("a"), run("b", None, |v| v["timed_out"] = true.into())],
                Failed,
            ),
            (
                "could not start",
                vec![ok("a"), run("b", None, |v| v["error"] = "not found".into())],
                Failed,
            ),
            (
                "killed by a signal",
                vec![ok("a"), run("b", None, |_| {})],
                Failed,
            ),
            (
                "an undeclared command doesn't count",
                vec![ok("a"), ok("c")],
                Pending,
            ),
        ];
        for (name, runs, want) in cases {
            assert_eq!(verify_outcome(&runs).0, want, "{name}");
        }
        assert_eq!(
            verify_outcome(&[ok("a"), run("b", None, |v| v["timed_out"] = true.into())]).1,
            "failed at done: `b` (timed out)"
        );
        assert_eq!(
            verify_outcome(&[ok("a"), ok("b")]).1,
            "2 command(s) passed at done"
        );
    }

    #[test]
    fn verify_waits_for_done_and_its_head() {
        let snap = Fx::new()
            .item("T-1", |i| {
                i.state = State::InProgress;
                i.verify = vec!["a".into()];
            })
            .build();
        let reg = Registry::builtin();
        let ctx = CheckCtx {
            snapshot: &snap,
            registry: &reg,
        };
        let result = verify_check(&ctx, Target::Item(snap.item(&id("T-1")).unwrap()));
        assert_eq!(result.status, CheckStatus::Pending);
    }

    // ------------------------------------------------------------ operator

    fn operator_status(fx: Fx) -> (CheckStatus, String) {
        let snap = fx.build();
        let mut kinds = vec![*Registry::builtin().get(OPERATOR_CHECK).unwrap()];
        kinds.push(*test_registry().get("tests").unwrap());
        let reg = Registry::new(kinds);
        let ctx = CheckCtx {
            snapshot: &snap,
            registry: &reg,
        };
        let result = operator_check(&ctx, Target::Plan(snap.plans.get(&id("PLAN-1")).unwrap()));
        (result.status, result.text)
    }

    /// An active plan with `operator`, and T-1 and T-2 done.
    fn finished_plan() -> Fx {
        Fx::new()
            .plan("PLAN-1", crate::model::PlanStatus::Active, &["operator"])
            .item("T-1", |i| i.state = State::Done)
            .item("T-2", |i| i.state = State::Done)
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .event("T-1", "done", json!({}))
            .event("T-2", "done", json!({}))
    }

    #[test]
    fn operator_check_table() {
        use CheckStatus::*;
        let cases: Vec<(&str, Fx, CheckStatus)> = vec![
            (
                "items not accepted",
                finished_plan().state("T-2", State::InProgress),
                Pending,
            ),
            (
                "an item awaiting its own check",
                finished_plan().item("T-2", |i| {
                    i.state = State::Done;
                    i.checks = vec!["tests".into()];
                }),
                Pending,
            ),
            ("accepted but never approved", finished_plan(), Pending),
            (
                "approved after the last change",
                finished_plan().event("PLAN-1", APPROVED_EVENT, json!({})),
                Passed,
            ),
            (
                "a cancelled item doesn't hold it up",
                finished_plan()
                    .state("T-2", State::Cancelled)
                    .event("T-2", "cancelled", json!({}))
                    .event("PLAN-1", APPROVED_EVENT, json!({})),
                Passed,
            ),
            (
                "an item change after the approval voids it",
                finished_plan()
                    .event("PLAN-1", APPROVED_EVENT, json!({}))
                    .event("T-1", REOPENED_EVENT, json!({}))
                    .event("T-1", "claimed", json!({}))
                    .event("T-1", "done", json!({})),
                Pending,
            ),
            (
                "a waiver after the approval voids it",
                finished_plan()
                    .event("PLAN-1", APPROVED_EVENT, json!({}))
                    .event("T-1", WAIVED_EVENT, json!({"check": "x", "reason": "r"})),
                Pending,
            ),
            (
                "approving again after a change passes",
                finished_plan()
                    .event("PLAN-1", APPROVED_EVENT, json!({}))
                    .event("T-1", "closed", json!({}))
                    .event("PLAN-1", APPROVED_EVENT, json!({})),
                Passed,
            ),
            (
                "events on other plans' items don't count",
                finished_plan()
                    .item("T-9", |_| {})
                    .event("PLAN-1", APPROVED_EVENT, json!({}))
                    .event("T-9", "claimed", json!({})),
                Passed,
            ),
            (
                "an empty plan only needs the approval",
                Fx::new()
                    .plan("PLAN-1", crate::model::PlanStatus::Active, &["operator"])
                    .event("PLAN-1", APPROVED_EVENT, json!({})),
                Passed,
            ),
        ];
        for (name, fx, want) in cases {
            assert_eq!(operator_status(fx).0, want, "{name}");
        }
    }

    #[test]
    fn operator_check_text_says_what_is_missing() {
        assert_eq!(
            operator_status(finished_plan().state("T-2", State::Open)).1,
            "1 item(s) not yet accepted"
        );
        assert_eq!(operator_status(finished_plan()).1, "awaiting approval");
        assert_eq!(
            operator_status(finished_plan().event("PLAN-1", APPROVED_EVENT, json!({}))).1,
            "approved by operator"
        );
    }

    #[test]
    fn operator_is_registered_for_plans_only() {
        assert_eq!(
            Registry::builtin().scope_of(OPERATOR_CHECK),
            Some(CheckScope::Plan)
        );
    }
}
