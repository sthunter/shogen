//! IDs and dependency references: `WP-3`, `T-12`, `PLAN-1`, `WP-3@accepted`.

use std::fmt;

use serde::{Serialize, Serializer};

use crate::error::Error;

/// The part of an ID before the dash. The derived `Ord` follows declaration
/// order, so lists sort WP before T before PLAN.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Prefix {
    Wp,
    T,
    Plan,
}

impl Prefix {
    pub fn as_str(self) -> &'static str {
        match self {
            Prefix::Wp => "WP",
            Prefix::T => "T",
            Prefix::Plan => "PLAN",
        }
    }
}

/// A project-scoped ID. Fields are compared prefix first, then number
/// (`derive` compares fields in order), so `WP-2` sorts before `WP-10`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId {
    pub prefix: Prefix,
    pub num: u32,
}

impl ItemId {
    pub fn new(prefix: Prefix, num: u32) -> ItemId {
        ItemId { prefix, num }
    }

    /// Accepts exactly the canonical spelling: `WP-3`, not `wp-3` or `WP-03`.
    pub fn parse(s: &str) -> Result<ItemId, Error> {
        let bad = |reason: &str| Error::BadRef {
            text: s.to_string(),
            reason: reason.to_string(),
        };
        let (prefix, num) = s
            .split_once('-')
            .ok_or_else(|| bad("expected an ID like WP-3, T-3 or PLAN-1"))?;
        let prefix = match prefix {
            "WP" => Prefix::Wp,
            "T" => Prefix::T,
            "PLAN" => Prefix::Plan,
            _ => return Err(bad("the prefix must be WP, T or PLAN")),
        };
        let num: u32 = num.parse().map_err(|_| bad("the number is not valid"))?;
        let id = ItemId { prefix, num };
        if id.to_string() != s {
            return Err(bad("write the number without a sign or leading zeros"));
        }
        Ok(id)
    }

    /// An ID that names an item (`WP-n` or `T-n`), not a plan.
    pub fn parse_item(s: &str) -> Result<ItemId, Error> {
        let id = ItemId::parse(s)?;
        if id.prefix == Prefix::Plan {
            return Err(Error::BadRef {
                text: s.to_string(),
                reason: "expected an item ID (WP-n or T-n), not a plan".to_string(),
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

/// Serialized as the plain string (`"WP-3"`), the same spelling as the CLI.
impl Serialize for ItemId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// When a dependency stops blocking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    Done,
    Accepted,
}

impl Until {
    pub fn as_str(self) -> &'static str {
        match self {
            Until::Done => "done",
            Until::Accepted => "accepted",
        }
    }
}

/// A dependency reference: `WP-3` (until done) or `WP-3@accepted`. The same
/// spelling is used in CLI flags, plan files and JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepRef {
    pub id: ItemId,
    pub until: Until,
}

impl DepRef {
    pub fn parse(s: &str) -> Result<DepRef, Error> {
        let (id, until) = match s.split_once('@') {
            None => (s, Until::Done),
            Some((id, "done")) => (id, Until::Done),
            Some((id, "accepted")) => (id, Until::Accepted),
            Some(_) => {
                return Err(Error::BadRef {
                    text: s.to_string(),
                    reason: "after '@' write done or accepted".to_string(),
                });
            }
        };
        Ok(DepRef {
            id: ItemId::parse_item(id)?,
            until,
        })
    }
}

impl fmt::Display for DepRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.until {
            Until::Done => write!(f, "{}", self.id),
            Until::Accepted => write!(f, "{}@accepted", self.id),
        }
    }
}

impl Serialize for DepRef {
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
            ("WP-3", true),
            ("T-12", true),
            ("PLAN-1", true),
            ("WP-0", true),
            ("wp-3", false),
            ("WP3", false),
            ("WP-", false),
            ("WP-03", false),
            ("WP-+3", false),
            ("WP--3", false),
            ("X-3", false),
            ("", false),
            ("WP-99999999999", false),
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
        let mut ids: Vec<ItemId> = ["T-1", "WP-10", "PLAN-1", "WP-2"]
            .iter()
            .map(|s| ItemId::parse(s).unwrap())
            .collect();
        ids.sort();
        let sorted: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
        assert_eq!(sorted, ["WP-2", "WP-10", "T-1", "PLAN-1"]);
    }

    #[test]
    fn dep_ref_table() {
        let cases = [
            ("WP-3", Some(("WP-3", Until::Done))),
            ("WP-3@done", Some(("WP-3", Until::Done))),
            ("WP-3@accepted", Some(("WP-3", Until::Accepted))),
            ("T-4@accepted", Some(("T-4", Until::Accepted))),
            ("WP-3@", None),
            ("WP-3@later", None),
            ("PLAN-1", None),
            ("nope", None),
            ("@accepted", None),
        ];
        for (input, want) in cases {
            let got = DepRef::parse(input)
                .ok()
                .map(|d| (d.id.to_string(), d.until));
            let want = want.map(|(id, until)| (id.to_string(), until));
            assert_eq!(got, want, "{input:?}");
        }
    }

    #[test]
    fn dep_ref_displays_in_its_input_spelling() {
        for s in ["WP-3", "WP-3@accepted"] {
            assert_eq!(DepRef::parse(s).unwrap().to_string(), s);
        }
        // `@done` is the same as the bare form, so it displays bare.
        assert_eq!(DepRef::parse("WP-3@done").unwrap().to_string(), "WP-3");
    }

    #[test]
    fn plan_and_item_parsers_check_the_prefix() {
        assert!(ItemId::parse_plan("PLAN-1").is_ok());
        assert!(ItemId::parse_plan("WP-1").is_err());
        assert!(ItemId::parse_item("T-1").is_ok());
        assert!(ItemId::parse_item("PLAN-1").is_err());
    }
}
