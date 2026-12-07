//! The edge vocabulary and the pure cycle check.
//!
//! The vocabulary is closed: a new edge type is a schema change. The rules
//! are enforced in one place, `store::edges::add_edge`, which uses this
//! module's table and `find_cycle`.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::id::{ItemId, Prefix};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeType {
    Depends,
    Plan,
    /// Attaches an item to the one it came from. Information only: it never
    /// affects readiness, ordering or cycles.
    From,
}

impl EdgeType {
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeType::Depends => "depends",
            EdgeType::Plan => "plan",
            EdgeType::From => "from",
        }
    }

    pub fn parse(s: &str) -> Option<EdgeType> {
        match s {
            "depends" => Some(EdgeType::Depends),
            "plan" => Some(EdgeType::Plan),
            "from" => Some(EdgeType::From),
            _ => None,
        }
    }
}

/// What an edge endpoint can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Item,
    Plan,
}

impl NodeKind {
    pub fn of(id: &ItemId) -> NodeKind {
        match id.prefix {
            Prefix::Plan => NodeKind::Plan,
            Prefix::T | Prefix::Op => NodeKind::Item,
        }
    }
}

/// Every allowed `(type, from kind, to kind)`. Anything else is rejected.
pub const VOCABULARY: &[(EdgeType, NodeKind, NodeKind)] = &[
    (EdgeType::Depends, NodeKind::Item, NodeKind::Item),
    (EdgeType::Plan, NodeKind::Item, NodeKind::Plan),
    (EdgeType::From, NodeKind::Item, NodeKind::Item),
];

pub fn is_allowed(ty: EdgeType, from: NodeKind, to: NodeKind) -> bool {
    VOCABULARY.contains(&(ty, from, to))
}

/// Would adding the dependency `from -> to` close a cycle? If so, return the
/// path `from -> to -> ... -> from`.
///
/// `depends` holds the existing dependency edges as `(from, to)`. A cycle
/// exists exactly when `to` can already reach `from`, so this walks forward
/// from `to` looking for `from`, depth first. Neighbours are visited in sorted
/// order so the reported path is always the same.
pub fn find_cycle<'a>(
    depends: &'a [(ItemId, ItemId)],
    from: &'a ItemId,
    to: &'a ItemId,
) -> Option<Vec<ItemId>> {
    let mut next: HashMap<&ItemId, Vec<&ItemId>> = HashMap::new();
    for (a, b) in depends {
        next.entry(a).or_default().push(b);
    }
    for neighbours in next.values_mut() {
        neighbours.sort();
    }

    let mut seen: HashSet<&ItemId> = HashSet::new();
    // Each stack entry is the path walked so far, starting at `to`.
    let mut stack: Vec<Vec<&ItemId>> = vec![vec![to]];
    while let Some(path) = stack.pop() {
        let Some(&last) = path.last() else { continue };
        if last == from {
            let mut cycle = vec![from.clone()];
            cycle.extend(path.into_iter().cloned());
            return Some(cycle);
        }
        if !seen.insert(last) {
            continue;
        }
        // Reversed, so the smallest neighbour is popped (visited) first.
        for neighbour in next.get(last).into_iter().flatten().rev() {
            let mut longer = path.clone();
            longer.push(neighbour);
            stack.push(longer);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> ItemId {
        ItemId::parse(s).unwrap()
    }

    fn edges(list: &[(&str, &str)]) -> Vec<(ItemId, ItemId)> {
        list.iter().map(|(a, b)| (id(a), id(b))).collect()
    }

    fn path(p: Option<Vec<ItemId>>) -> Option<Vec<String>> {
        p.map(|p| p.iter().map(|i| i.to_string()).collect())
    }

    #[test]
    #[rustfmt::skip]
    fn find_cycle_table() {
        struct Case {
            name: &'static str,
            existing: &'static [(&'static str, &'static str)],
            add: (&'static str, &'static str),
            want: Option<&'static [&'static str]>,
        }
        let cases = [
            Case { name: "empty graph", existing: &[], add: ("T-1", "T-2"), want: None },
            Case { name: "two-cycle", existing: &[("T-2", "T-1")], add: ("T-1", "T-2"), want: Some(&["T-1", "T-2", "T-1"]) },
            Case { name: "three-cycle", existing: &[("T-2", "T-3"), ("T-3", "T-1")], add: ("T-1", "T-2"), want: Some(&["T-1", "T-2", "T-3", "T-1"]) },
            Case { name: "diamond is fine", existing: &[("T-2", "T-1"), ("T-3", "T-1"), ("T-4", "T-2")], add: ("T-4", "T-3"), want: None },
            Case { name: "long chain closes", existing: &[("T-2", "T-3"), ("T-3", "T-4"), ("T-4", "T-5"), ("T-5", "T-1")], add: ("T-1", "T-2"), want: Some(&["T-1", "T-2", "T-3", "T-4", "T-5", "T-1"]) },
            Case { name: "unrelated cycle elsewhere is not ours", existing: &[("T-8", "T-9"), ("T-9", "T-8")], add: ("T-1", "T-2"), want: None },
            Case { name: "dead ends are skipped", existing: &[("T-2", "T-7"), ("T-2", "T-3"), ("T-3", "T-1")], add: ("T-1", "T-2"), want: Some(&["T-1", "T-2", "T-3", "T-1"]) },
            Case { name: "self edge reports itself", existing: &[], add: ("T-1", "T-1"), want: Some(&["T-1", "T-1"]) },
        ];
        for case in cases {
            let existing = edges(case.existing);
            let (from, to) = (id(case.add.0), id(case.add.1));
            let got = path(find_cycle(&existing, &from, &to));
            let want = case
                .want
                .map(|p| p.iter().map(|s| s.to_string()).collect::<Vec<_>>());
            assert_eq!(got, want, "{}", case.name);
        }
    }

    #[test]
    fn vocabulary_is_closed() {
        use NodeKind::{Item, Plan};
        assert!(is_allowed(EdgeType::Depends, Item, Item));
        assert!(is_allowed(EdgeType::Plan, Item, Plan));
        assert!(!is_allowed(EdgeType::Depends, Item, Plan));
        assert!(!is_allowed(EdgeType::Plan, Item, Item));
        assert!(!is_allowed(EdgeType::Plan, Plan, Plan));
        assert!(is_allowed(EdgeType::From, Item, Item));
        assert!(!is_allowed(EdgeType::From, Item, Plan));
    }
}
