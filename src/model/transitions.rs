//! The lifecycle transition table, represented as data.
//!
//! Each row names a verb, the states it may run from, the state it moves to
//! (`None` when it leaves `state` alone, as `triage` does), what extra input
//! it requires, and its role/enforcement. Runtime handlers call [`validate`]
//! instead of hard-coding state, role or requirement checks, so later override
//! verbs (T-9, T-10) are new rows in [`TRANSITIONS`] rather than new code paths.

use serde::Serialize;

use super::id::ItemId;
use super::item::{Item, ItemKind, Named, State};
use super::note::handoff_warnings;
use crate::error::Error;

/// The actor name for the human operator.
pub const OPERATOR: &str = "operator";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verb {
    Claim,
    Release,
    Done,
    Triage,
    Cancel,
    Reopen,
    Close,
    Waive,
}

impl Named for Verb {
    const WHAT: &'static str = "verb";
    const TABLE: &'static [(&'static str, Verb)] = &[
        ("claim", Verb::Claim),
        ("release", Verb::Release),
        ("done", Verb::Done),
        ("triage", Verb::Triage),
        ("cancel", Verb::Cancel),
        ("reopen", Verb::Reopen),
        ("close", Verb::Close),
        ("waive", Verb::Waive),
    ];
}

impl Verb {
    /// Phrase used in `operator_only` messages ("only the operator can <word> <id>").
    fn action_word(self) -> &'static str {
        match self {
            Verb::Done => "complete",
            other => other.as_str(),
        }
    }
}

/// Who normally runs a verb.
///
/// - `Agent`: any actor on `task` items; enforced `operator_only` on `operator` items.
/// - `Operator`: normally an operator verb; enforced `operator_only` on all items
///   when `Transition::enforce_role` is `true` (T-9 and T-10 flip this verb by verb).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Agent,
    Operator,
}

/// What extra input a verb requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    Nothing,
    /// Required for non-`operator` actors on `task` items; optional otherwise.
    /// When supplied, empty or whitespace-only text is always rejected.
    Handoff,
    /// Optional for open items outside an active plan; required once started
    /// (`in_progress`/`done`) or inside an `active` plan.
    ReasonWhenActiveOrStarted,
    /// Always required (an override): empty or whitespace-only text is rejected.
    Reason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    pub verb: Verb,
    pub from: &'static [State],
    /// `None` means the verb leaves `state` unchanged.
    pub to: Option<State>,
    pub requires: Requirement,
    pub role: Role,
    /// For `Role::Operator` verbs, whether non-`operator` actors are refused at
    /// runtime with `operator_only`. `false` for T-5's `triage` and `cancel`;
    /// T-9 and T-10 set `true` on enforced override verbs.
    pub enforce_role: bool,
}

pub const TRANSITIONS: &[Transition] = &[
    Transition {
        verb: Verb::Claim,
        from: &[State::Open],
        to: Some(State::InProgress),
        requires: Requirement::Nothing,
        role: Role::Agent,
        enforce_role: false,
    },
    Transition {
        verb: Verb::Release,
        from: &[State::InProgress],
        to: Some(State::Open),
        requires: Requirement::Handoff,
        role: Role::Agent,
        enforce_role: false,
    },
    Transition {
        verb: Verb::Done,
        from: &[State::InProgress],
        to: Some(State::Done),
        requires: Requirement::Handoff,
        role: Role::Agent,
        enforce_role: false,
    },
    Transition {
        verb: Verb::Triage,
        from: &[State::Open],
        to: None,
        requires: Requirement::Nothing,
        role: Role::Operator,
        enforce_role: false,
    },
    Transition {
        verb: Verb::Cancel,
        from: &[State::Open, State::InProgress, State::Done],
        to: Some(State::Cancelled),
        requires: Requirement::ReasonWhenActiveOrStarted,
        role: Role::Operator,
        enforce_role: false,
    },
    Transition {
        verb: Verb::Reopen,
        from: &[State::Done],
        to: Some(State::Open),
        requires: Requirement::Reason,
        role: Role::Operator,
        enforce_role: true,
    },
    Transition {
        verb: Verb::Close,
        from: &[State::Open, State::InProgress],
        to: Some(State::Done),
        requires: Requirement::Reason,
        role: Role::Operator,
        enforce_role: true,
    },
    // `waive --check` and `waive --dep` (T-10): a waiver counts as a pass
    // and keeps its reason. It leaves `state` alone; a cancelled item has
    // nothing left to waive.
    Transition {
        verb: Verb::Waive,
        from: &[State::Open, State::InProgress, State::Done],
        to: None,
        requires: Requirement::Reason,
        role: Role::Operator,
        enforce_role: true,
    },
];

/// Everything [`Transition::validate`] needs to evaluate role, state and requirements.
pub struct TransitionCtx<'a> {
    pub item: &'a Item,
    pub actor: &'a str,
    /// Present when the item belongs to an `active` plan.
    pub active_plan: Option<&'a ItemId>,
    pub handoff: Option<&'a str>,
    pub reason: Option<&'a str>,
}

/// Validated inputs returned by [`Transition::validate`] / [`validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validated {
    pub transition: Transition,
    /// Trimmed handoff body, when supplied and applicable.
    pub handoff: Option<String>,
    /// Non-fatal warnings (e.g. missing handoff template headings).
    pub warnings: Vec<String>,
    /// Trimmed reason text, when supplied.
    pub reason: Option<String>,
}

impl Transition {
    /// Enforce this row's `role`, `from` states and `requires` against `ctx`.
    ///
    /// Order is load-bearing:
    /// 1. Role (`operator_only`) — checked first so an agent on an `operator`
    ///    item gets `operator_only` rather than `already_claimed` or `handoff_required`.
    /// 2. State (`already_claimed` for `claim` on `in_progress`, else `invalid_transition`) —
    ///    checked before readiness and before input requirements.
    /// 3. Requirement (`handoff_required`/`empty_handoff` or `reason_required`).
    pub fn validate(&self, ctx: &TransitionCtx<'_>) -> Result<Validated, Error> {
        self.check_role(ctx)?;
        self.check_state(ctx.item)?;
        self.check_requirement(ctx)
    }

    fn check_role(&self, ctx: &TransitionCtx<'_>) -> Result<(), Error> {
        let refused = match self.role {
            Role::Agent => ctx.item.kind == ItemKind::Operator && ctx.actor != OPERATOR,
            Role::Operator => self.enforce_role && ctx.actor != OPERATOR,
        };
        if refused {
            return Err(Error::OperatorOnly {
                action: format!("{} {}", self.verb.action_word(), ctx.item.id),
                actor: ctx.actor.to_string(),
            });
        }
        Ok(())
    }

    fn check_state(&self, item: &Item) -> Result<(), Error> {
        if self.verb == Verb::Claim && item.state == State::InProgress {
            return Err(Error::AlreadyClaimed {
                id: item.id.to_string(),
                owner: item.owner.clone(),
                claimed_at: item.claimed_at.clone(),
            });
        }
        if self.from.contains(&item.state) {
            return Ok(());
        }
        let allowed = allowed_verbs(item.state)
            .into_iter()
            .map(Verb::as_str)
            .collect();
        Err(Error::InvalidTransition {
            id: item.id.to_string(),
            verb: self.verb.as_str(),
            state: item.state.as_str(),
            allowed,
        })
    }

    fn check_requirement(&self, ctx: &TransitionCtx<'_>) -> Result<Validated, Error> {
        let mut out = Validated {
            transition: *self,
            handoff: None,
            warnings: Vec::new(),
            reason: None,
        };
        match self.requires {
            Requirement::Nothing => {}
            Requirement::Handoff => match ctx.handoff {
                Some(raw) => {
                    let body = raw.trim_end();
                    if body.trim().is_empty() {
                        return Err(Error::EmptyHandoff);
                    }
                    out.warnings = handoff_warnings(body);
                    out.handoff = Some(body.to_string());
                }
                None => {
                    if ctx.item.kind == ItemKind::Task && ctx.actor != OPERATOR {
                        return Err(Error::HandoffRequired {
                            id: ctx.item.id.to_string(),
                            verb: self.verb.as_str(),
                        });
                    }
                }
            },
            Requirement::ReasonWhenActiveOrStarted => {
                let reason = trimmed_reason(ctx.reason)?;
                if reason.is_none() {
                    if matches!(ctx.item.state, State::InProgress | State::Done) {
                        return Err(Error::ReasonRequired {
                            id: ctx.item.id.to_string(),
                            verb: self.verb.as_str(),
                            why: format!("item is {}", ctx.item.state.as_str()),
                        });
                    }
                    if let Some(plan_id) = ctx.active_plan {
                        return Err(Error::ReasonRequired {
                            id: ctx.item.id.to_string(),
                            verb: self.verb.as_str(),
                            why: format!("item is in active plan {plan_id}"),
                        });
                    }
                }
                out.reason = reason;
            }
            Requirement::Reason => {
                let reason = trimmed_reason(ctx.reason)?;
                if reason.is_none() {
                    return Err(Error::ReasonRequired {
                        id: ctx.item.id.to_string(),
                        verb: self.verb.as_str(),
                        why: "an override records why".to_string(),
                    });
                }
                out.reason = reason;
            }
        }
        Ok(out)
    }
}

/// The trimmed reason, `None` when none was given; supplied text that is
/// empty or whitespace-only is always an error.
fn trimmed_reason(raw: Option<&str>) -> Result<Option<String>, Error> {
    match raw {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(Error::InvalidValue {
                    field: "reason".to_string(),
                    message: "reason cannot be empty".to_string(),
                });
            }
            Ok(Some(trimmed.to_string()))
        }
        None => Ok(None),
    }
}

/// Look up the table row for `verb`. Every `Verb` variant has a row in `TRANSITIONS`.
pub fn row(verb: Verb) -> &'static Transition {
    for t in TRANSITIONS {
        if t.verb == verb {
            return t;
        }
    }
    // Every Verb variant is listed in TRANSITIONS; verified by unit tests below.
    unreachable!("missing transition row for {}", verb.as_str())
}

/// Verbs allowed from `state`, in table order.
pub fn allowed_verbs(state: State) -> Vec<Verb> {
    TRANSITIONS
        .iter()
        .filter(|t| t.from.contains(&state))
        .map(|t| t.verb)
        .collect()
}

/// Look up `verb` in [`TRANSITIONS`] and enforce its role, state and requirements.
pub fn validate(verb: Verb, ctx: &TransitionCtx<'_>) -> Result<Validated, Error> {
    row(verb).validate(ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Triage;

    fn sample_item(id: &str, kind: ItemKind, state: State) -> Item {
        Item {
            id: ItemId::parse(id).unwrap(),
            kind,
            title: "sample".to_string(),
            summary: None,
            spec: String::new(),
            criteria: String::new(),
            state,
            triage: Triage::Ready,
            checks: vec![],
            verify: Vec::new(),
            risk: None,
            risk_reason: None,
            track: None,
            model_class: None,
            owner: (state == State::InProgress).then(|| "agent-1".to_string()),
            claimed_at: (state == State::InProgress)
                .then(|| "2026-11-28T12:00:00.000Z".to_string()),
            source_plan_version: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn ctx<'a>(item: &'a Item, actor: &'a str) -> TransitionCtx<'a> {
        TransitionCtx {
            item,
            actor,
            active_plan: None,
            handoff: None,
            reason: None,
        }
    }

    #[test]
    fn every_verb_has_a_unique_row() {
        assert_eq!(TRANSITIONS.len(), Verb::TABLE.len());
        for (_, verb) in Verb::TABLE {
            assert_eq!(row(*verb).verb, *verb);
        }
    }

    #[test]
    fn every_row_validates_its_allowed_states_and_requirements() {
        // Claim: Open -> InProgress, no extra requirement.
        let open = sample_item("T-1", ItemKind::Task, State::Open);
        let v = validate(Verb::Claim, &ctx(&open, "agent-1")).unwrap();
        assert_eq!(v.transition.to, Some(State::InProgress));

        // Release & Done: InProgress -> Open/Done, require handoff for agent on task.
        let in_prog = sample_item("T-1", ItemKind::Task, State::InProgress);
        for (verb, to) in [(Verb::Release, State::Open), (Verb::Done, State::Done)] {
            let err = validate(verb, &ctx(&in_prog, "agent-1")).unwrap_err();
            assert_eq!(err.code(), "handoff_required", "{}", verb.as_str());

            // Operator may omit handoff.
            let ok = validate(verb, &ctx(&in_prog, OPERATOR)).unwrap();
            assert_eq!(ok.transition.to, Some(to));
            assert_eq!(ok.handoff, None);

            // Agent with handoff succeeds and gets missing-heading warnings.
            let mut c = ctx(&in_prog, "agent-1");
            c.handoff = Some("## Summary\ndone\n");
            let ok = validate(verb, &c).unwrap();
            assert_eq!(ok.handoff.as_deref(), Some("## Summary\ndone"));
            assert!(!ok.warnings.is_empty());
        }

        // Triage: Open -> None (state unchanged).
        let ok = validate(Verb::Triage, &ctx(&open, "agent-1")).unwrap();
        assert_eq!(ok.transition.to, None);

        // Cancel: Open (standalone) needs no reason; active plan, InProgress and Done require one.
        let ok = validate(Verb::Cancel, &ctx(&open, "agent-1")).unwrap();
        assert_eq!(ok.transition.to, Some(State::Cancelled));

        let plan = ItemId::parse("PLAN-1").unwrap();
        let mut active_open = ctx(&open, OPERATOR);
        active_open.active_plan = Some(&plan);
        assert_eq!(
            validate(Verb::Cancel, &active_open).unwrap_err().code(),
            "reason_required"
        );
        active_open.reason = Some("cut");
        assert_eq!(
            validate(Verb::Cancel, &active_open)
                .unwrap()
                .reason
                .as_deref(),
            Some("cut")
        );

        for state in [State::InProgress, State::Done] {
            let it = sample_item("T-1", ItemKind::Task, state);
            assert_eq!(
                validate(Verb::Cancel, &ctx(&it, OPERATOR))
                    .unwrap_err()
                    .code(),
                "reason_required"
            );
            let mut with_reason = ctx(&it, OPERATOR);
            with_reason.reason = Some("superseded");
            assert_eq!(
                validate(Verb::Cancel, &with_reason).unwrap().transition.to,
                Some(State::Cancelled)
            );
        }
    }

    #[test]
    fn illegal_transitions_fail_with_allowed_verbs_per_state() {
        let cases: &[(State, &[Verb], &[&str])] = &[
            (
                State::Open,
                &[Verb::Release, Verb::Done, Verb::Reopen],
                &["claim", "triage", "cancel", "close", "waive"],
            ),
            (
                State::InProgress,
                &[Verb::Triage, Verb::Reopen],
                &["release", "done", "cancel", "close", "waive"],
            ),
            (
                State::Done,
                &[
                    Verb::Claim,
                    Verb::Release,
                    Verb::Done,
                    Verb::Triage,
                    Verb::Close,
                ],
                &["cancel", "reopen", "waive"],
            ),
            (
                State::Cancelled,
                &[
                    Verb::Claim,
                    Verb::Release,
                    Verb::Done,
                    Verb::Triage,
                    Verb::Cancel,
                    Verb::Reopen,
                    Verb::Close,
                    Verb::Waive,
                ],
                &[],
            ),
        ];

        for &(state, illegal, want_allowed) in cases {
            let got_allowed: Vec<&str> =
                allowed_verbs(state).into_iter().map(Verb::as_str).collect();
            assert_eq!(got_allowed, want_allowed, "{}", state.as_str());

            let item = sample_item("T-1", ItemKind::Task, state);
            for &verb in illegal {
                let err = validate(verb, &ctx(&item, OPERATOR)).unwrap_err();
                assert_eq!(err.code(), "invalid_transition");
                assert_eq!(err.details()["verb"], verb.as_str());
                assert_eq!(err.details()["state"], state.as_str());
                assert_eq!(err.details()["allowed"], serde_json::json!(want_allowed));
                let msg = err.to_string();
                assert!(msg.contains(verb.as_str()), "{msg}");
                assert!(msg.contains(state.as_str()), "{msg}");
                for a in want_allowed {
                    assert!(msg.contains(a), "{msg} missing {a}");
                }
                if want_allowed.is_empty() {
                    assert!(msg.contains("none"), "{msg}");
                }
            }
        }

        // Claim on InProgress reports already_claimed rather than invalid_transition.
        let in_prog = sample_item("T-1", ItemKind::Task, State::InProgress);
        let err = validate(Verb::Claim, &ctx(&in_prog, "agent-2")).unwrap_err();
        assert_eq!(err.code(), "already_claimed");
        assert_eq!(err.details()["owner"], "agent-1");
    }

    /// Proves that `requires` and `role`/`enforce_role` on a row directly govern
    /// validation rather than being dead metadata.
    #[test]
    fn row_fields_drive_runtime_enforcement() {
        let in_prog = sample_item("T-1", ItemKind::Task, State::InProgress);
        let open = sample_item("T-1", ItemKind::Task, State::Open);
        let op_item = sample_item("OP-1", ItemKind::Operator, State::Open);

        // Changing a Release row to Requirement::Nothing skips handoff enforcement.
        let mut relaxed_release = *row(Verb::Release);
        relaxed_release.requires = Requirement::Nothing;
        assert!(relaxed_release.validate(&ctx(&in_prog, "agent-1")).is_ok());

        // Giving a Triage row Requirement::Handoff enforces handoffs automatically.
        let mut handoff_triage = *row(Verb::Triage);
        handoff_triage.requires = Requirement::Handoff;
        assert_eq!(
            handoff_triage
                .validate(&ctx(&open, "agent-1"))
                .unwrap_err()
                .code(),
            "handoff_required"
        );

        // Flipping enforce_role on an Operator row blocks non-operator actors.
        let mut enforced_cancel = *row(Verb::Cancel);
        enforced_cancel.enforce_role = true;
        assert_eq!(
            enforced_cancel
                .validate(&ctx(&open, "agent-1"))
                .unwrap_err()
                .code(),
            "operator_only"
        );
        assert!(enforced_cancel.validate(&ctx(&open, OPERATOR)).is_ok());

        // Agent rows refuse non-operator actors on operator items.
        assert_eq!(
            validate(Verb::Claim, &ctx(&op_item, "agent-1"))
                .unwrap_err()
                .code(),
            "operator_only"
        );
    }

    #[test]
    fn reopen_and_close_are_operator_overrides_that_need_a_reason() {
        let done = sample_item("T-1", ItemKind::Task, State::Done);
        let open = sample_item("T-1", ItemKind::Task, State::Open);
        let in_prog = sample_item("T-1", ItemKind::Task, State::InProgress);

        // Agents are refused first, whatever the state or reason.
        for (verb, item) in [(Verb::Reopen, &done), (Verb::Close, &open)] {
            let mut c = ctx(item, "agent-1");
            c.reason = Some("why");
            let err = validate(verb, &c).unwrap_err();
            assert_eq!(err.code(), "operator_only", "{}", verb.as_str());
        }

        // The operator needs a non-blank reason.
        for (verb, item, to) in [
            (Verb::Reopen, &done, State::Open),
            (Verb::Close, &open, State::Done),
            (Verb::Close, &in_prog, State::Done),
        ] {
            let err = validate(verb, &ctx(item, OPERATOR)).unwrap_err();
            assert_eq!(err.code(), "reason_required", "{}", verb.as_str());
            let mut c = ctx(item, OPERATOR);
            c.reason = Some("  ");
            assert_eq!(validate(verb, &c).unwrap_err().code(), "invalid_value");
            c.reason = Some(" done elsewhere ");
            let ok = validate(verb, &c).unwrap();
            assert_eq!(ok.transition.to, Some(to));
            assert_eq!(ok.reason.as_deref(), Some("done elsewhere"));
        }

        // State is checked: reopen only from done, close only before done.
        let mut c = ctx(&open, OPERATOR);
        c.reason = Some("x");
        assert_eq!(
            validate(Verb::Reopen, &c).unwrap_err().code(),
            "invalid_transition"
        );
        let mut c = ctx(&done, OPERATOR);
        c.reason = Some("x");
        assert_eq!(
            validate(Verb::Close, &c).unwrap_err().code(),
            "invalid_transition"
        );
    }

    #[test]
    fn waive_is_an_operator_override_that_leaves_state_alone() {
        let cancelled = sample_item("T-1", ItemKind::Task, State::Cancelled);
        for state in [State::Open, State::InProgress, State::Done] {
            let item = sample_item("T-1", ItemKind::Task, state);
            let mut c = ctx(&item, "agent-1");
            c.reason = Some("why");
            assert_eq!(
                validate(Verb::Waive, &c).unwrap_err().code(),
                "operator_only"
            );
            assert_eq!(
                validate(Verb::Waive, &ctx(&item, OPERATOR))
                    .unwrap_err()
                    .code(),
                "reason_required"
            );
            let mut c = ctx(&item, OPERATOR);
            c.reason = Some(" check is flaky ");
            let ok = validate(Verb::Waive, &c).unwrap();
            assert_eq!(ok.transition.to, None);
            assert_eq!(ok.reason.as_deref(), Some("check is flaky"));
        }
        let mut c = ctx(&cancelled, OPERATOR);
        c.reason = Some("x");
        assert_eq!(
            validate(Verb::Waive, &c).unwrap_err().code(),
            "invalid_transition"
        );
    }
}
