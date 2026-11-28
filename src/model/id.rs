//! IDs: `T-3`, `OP-1`, `PLAN-1`. A dependency reference is a bare item ID.

use std::fmt;

use serde::{Serialize, Serializer};

use crate::error::Error;

/// The part of an ID before the dash. The derived `Ord` follows declaration
/// order, so lists sort tasks (`T`) before operator items (`OP`) before plans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Prefix {
    T,
    Op,
    Plan,
}

impl Prefix {
    pub fn as_str(self) -> &'static str {
        match self {
            Prefix::T => "T",
            Prefix::Op => "OP",
            Prefix::Plan => "PLAN",
        }
    }
}

/// A project-scoped ID. Fields are compared prefix first, then number
/// (`derive` compares fields in order), so `T-2` sorts before `T-10`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId {
    pub prefix: Prefix,
    pub num: u32,
}

impl ItemId {
    pub fn new(prefix: Prefix, num: u32) -> ItemId {
        ItemId { prefix, num }
    }

    /// Accepts exactly the canonical spelling: `T-3`, not `t-3` or `T-03`.
    pub fn parse(s: &str) -> Result<ItemId, Error> {
        let bad = |reason: &str| Error::BadRef {
            text: s.to_string(),
            reason: reason.to_string(),
        };
        if s.contains('@') {
            return Err(bad(
                "a dependency is a bare ID: it waits until the upstream is accepted",
            ));
        }
        let (prefix, num) = s
            .split_once('-')
            .ok_or_else(|| bad("expected an ID like T-3, OP-1 or PLAN-1"))?;
        let prefix = match prefix {
            "T" => Prefix::T,
            "OP" => Prefix::Op,
            "PLAN" => Prefix::Plan,
            _ => return Err(bad("the prefix must be T, OP or PLAN")),
        };
        let num: u32 = num.parse().map_err(|_| bad("the number is not valid"))?;
        let id = ItemId { prefix, num };
        if id.to_string() != s {
            return Err(bad("write the number without a sign or leading zeros"));
        }
        Ok(id)
    }

    /// An ID that names an item (`T-n` or `OP-n`), not a plan.
    pub fn parse_item(s: &str) -> Result<ItemId, Error> {
        let id = ItemId::parse(s)?;
        if id.prefix == Prefix::Plan {
            return Err(Error::BadRef {
                text: s.to_string(),
                reason: "expected an item ID (T-n or OP-n), not a plan".to_string(),
            });
        }
        Ok(id)
    }

    /// An ID that names a plan (`PLAN-n`).
    pub fn parse_plan(s: &str) -> Result<ItemId, Error> {
        let id = ItemId::parse(s)?;
        if id.prefix != Prefix::Plan {
            return Err(Error::BadRef {
                text: s.to_string(),
                reason: "expected a plan ID like PLAN-1".to_string(),
            });
        }
        Ok(id)
    }
}

impl fmt::Display for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.prefix.as_str(), self.num)
    }
}

/// Serialized as the plain string (`"T-3"`), the same spelling as the CLI.
impl Serialize for ItemId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_id_table() {
        let cases = [
            ("T-3", true),
            ("T-12", true),
            ("OP-1", true),
            ("PLAN-1", true),
            ("T-0", true),
            ("t-3", false),
            ("op-1", false),
            ("WP-3", false),
            ("T3", false),
            ("T-", false),
            ("T-03", false),
            ("T-+3", false),
            ("T--3", false),
            ("X-3", false),
            ("", false),
            ("T-99999999999", false),
        ];
        for (input, ok) in cases {
            assert_eq!(ItemId::parse(input).is_ok(), ok, "{input:?}");
            if ok {
                assert_eq!(ItemId::parse(input).unwrap().to_string(), input);
            }
        }
    }

    #[test]
    fn ids_sort_by_prefix_then_number() {
        let mut ids: Vec<ItemId> = ["OP-1", "T-10", "PLAN-1", "T-2", "OP-2"]
            .iter()
            .map(|s| ItemId::parse(s).unwrap())
            .collect();
        ids.sort();
        let sorted: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
        assert_eq!(sorted, ["T-2", "T-10", "OP-1", "OP-2", "PLAN-1"]);
    }

    #[test]
    fn dependency_refs_are_bare_ids() {
        for ok in ["T-3", "OP-1"] {
            assert_eq!(ItemId::parse_item(ok).unwrap().to_string(), ok);
        }
        for bad in [
            "T-3@accepted",
            "T-3@done",
            "OP-1@accepted",
            "T-3@",
            "@accepted",
            "PLAN-1",
            "WP-1",
            "nope",
        ] {
            let err = ItemId::parse_item(bad).unwrap_err();
            assert_eq!(err.code(), "bad_ref", "{bad:?}");
        }
    }

    #[test]
    fn plan_and_item_parsers_check_the_prefix() {
        assert!(ItemId::parse_plan("PLAN-1").is_ok());
        assert!(ItemId::parse_plan("T-1").is_err());
        assert!(ItemId::parse_plan("OP-1").is_err());
        assert!(ItemId::parse_item("T-1").is_ok());
        assert!(ItemId::parse_item("OP-1").is_ok());
        assert!(ItemId::parse_item("PLAN-1").is_err());
    }
}
