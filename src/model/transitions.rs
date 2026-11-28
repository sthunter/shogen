//! The lifecycle transition table, represented as data.
//!
//! Each row names a verb, the states it may run from, the state it moves to
//! (`None` when it leaves `state` alone, as `triage` does), what extra input
//! it asks for, and its normal role. Later override verbs (T-9) add rows here
//! instead of new state-checking code paths.

use serde::Serialize;

use super::id::ItemId;
use super::item::{Named, State};
use crate::error::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verb {
    Claim,
    Release,
    Done,
    Triage,
    Cancel,
}

impl Named for Verb {
    const WHAT: &'static str = "verb";
    const TABLE: &'static [(&'static str, Verb)] = &[
        ("claim", Verb::Claim),
        ("release", Verb::Release),
        ("done", Verb::Done),
        ("triage", Verb::Triage),
        ("cancel", Verb::Cancel),
    ];
}

/// Who normally runs a verb. Recorded on the table; runtime `operator_only`
/// enforcement arrives verb by verb (T-5 enforces operator items; T-9 and
/// T-10 enforce operator override verbs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Agent,
    Operator,
}

/// What extra input a verb asks for at the table level. Context-dependent
/// rules (e.g. handoffs are optional for the `operator` actor and for
/// `operator` items; cancel reasons are required once started or in an
/// active plan) refine these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    Nothing,
    Handoff,
    ReasonWhenActiveOrStarted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    pub verb: Verb,
    pub from: &'static [State],
    /// `None` means the verb leaves `state` unchanged.
    pub to: Option<State>,
    pub requires: Requirement,
    pub role: Role,
}

pub const TRANSITIONS: &[Transition] = &[
    Transition {
        verb: Verb::Claim,
        from: &[State::Open],
        to: Some(State::InProgress),
        requires: Requirement::Nothing,
        role: Role::Agent,
    },
    Transition {
        verb: Verb::Release,
        from: &[State::InProgress],
        to: Some(State::Open),
        requires: Requirement::Handoff,
        role: Role::Agent,
    },
    Transition {
        verb: Verb::Done,
        from: &[State::InProgress],
        to: Some(State::Done),
        requires: Requirement::Handoff,
        role: Role::Agent,
    },
    Transition {
        verb: Verb::Triage,
        from: &[State::Open],
        to: None,
        requires: Requirement::Nothing,
        role: Role::Operator,
    },
    Transition {
        verb: Verb::Cancel,
        from: &[State::Open, State::InProgress, State::Done],
        to: Some(State::Cancelled),
        requires: Requirement::ReasonWhenActiveOrStarted,
        role: Role::Operator,
    },
];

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

/// Check whether `verb` may run on `id` in `state`.
/// Fails with `invalid_transition`, listing the verbs allowed from `state`.
pub fn check(verb: Verb, state: State, id: &ItemId) -> Result<&'static Transition, Error> {
    let t = row(verb);
    if t.from.contains(&state) {
        return Ok(t);
    }
    let allowed = allowed_verbs(state).into_iter().map(Verb::as_str).collect();
    Err(Error::InvalidTransition {
        id: id.to_string(),
        verb: verb.as_str(),
        state: state.as_str(),
        allowed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> ItemId {
        ItemId::parse("T-1").unwrap()
    }

    #[test]
    fn every_verb_has_a_unique_row() {
        assert_eq!(TRANSITIONS.len(), Verb::TABLE.len());
        for (_, verb) in Verb::TABLE {
            assert_eq!(row(*verb).verb, *verb);
        }
    }

    #[test]
    fn every_row_allows_its_from_states_and_matches_its_metadata() {
        let expected = [
            (
                Verb::Claim,
                vec![State::Open],
                Some(State::InProgress),
                Requirement::Nothing,
                Role::Agent,
            ),
            (
                Verb::Release,
                vec![State::InProgress],
                Some(State::Open),
                Requirement::Handoff,
                Role::Agent,
            ),
            (
                Verb::Done,
                vec![State::InProgress],
                Some(State::Done),
                Requirement::Handoff,
                Role::Agent,
            ),
            (
                Verb::Triage,
                vec![State::Open],
                None,
                Requirement::Nothing,
                Role::Operator,
            ),
            (
                Verb::Cancel,
                vec![State::Open, State::InProgress, State::Done],
                Some(State::Cancelled),
                Requirement::ReasonWhenActiveOrStarted,
                Role::Operator,
            ),
        ];

        for (verb, from, to, requires, role) in expected {
            let t = row(verb);
            assert_eq!(t.from, from.as_slice(), "{}", verb.as_str());
            assert_eq!(t.to, to, "{}", verb.as_str());
            assert_eq!(t.requires, requires, "{}", verb.as_str());
            assert_eq!(t.role, role, "{}", verb.as_str());
            for state in from {
                let got = check(verb, state, &id()).unwrap();
                assert_eq!(got.verb, verb);
            }
        }
    }

    #[test]
    fn illegal_transitions_fail_with_allowed_verbs_per_state() {
        let cases: &[(State, &[Verb], &[&str])] = &[
            (
                State::Open,
                &[Verb::Release, Verb::Done],
                &["claim", "triage", "cancel"],
            ),
            (
                State::InProgress,
                &[Verb::Claim, Verb::Triage],
                &["release", "done", "cancel"],
            ),
            (
                State::Done,
                &[Verb::Claim, Verb::Release, Verb::Done, Verb::Triage],
                &["cancel"],
            ),
            (
                State::Cancelled,
                &[
                    Verb::Claim,
                    Verb::Release,
                    Verb::Done,
                    Verb::Triage,
                    Verb::Cancel,
                ],
                &[],
            ),
        ];

        for &(state, illegal, want_allowed) in cases {
            let got_allowed: Vec<&str> =
                allowed_verbs(state).into_iter().map(Verb::as_str).collect();
            assert_eq!(got_allowed, want_allowed, "{}", state.as_str());

            for &verb in illegal {
                let err = check(verb, state, &id()).unwrap_err();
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
    }
}
