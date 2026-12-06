//! Notes attached to items, including `done` and `release` handoffs.

use serde::Serialize;

use super::id::ItemId;
use super::item::Named;
use crate::error::Error;

/// Every value stored in `notes.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    Handoff,
    Progress,
    Finding,
    Gap,
    Assumption,
    Rejection,
    /// Why an operator override (`close`, later `waive`) was made.
    Override,
}

impl Named for NoteKind {
    const WHAT: &'static str = "note kind";
    const TABLE: &'static [(&'static str, NoteKind)] = &[
        ("handoff", NoteKind::Handoff),
        ("progress", NoteKind::Progress),
        ("finding", NoteKind::Finding),
        ("gap", NoteKind::Gap),
        ("assumption", NoteKind::Assumption),
        ("rejection", NoteKind::Rejection),
        ("override", NoteKind::Override),
    ];
}

impl NoteKind {
    /// The kinds a user or agent may pass to `shogen note --kind`.
    pub const USER_KINDS: &'static [(&'static str, NoteKind)] = &[
        ("progress", NoteKind::Progress),
        ("finding", NoteKind::Finding),
        ("gap", NoteKind::Gap),
        ("assumption", NoteKind::Assumption),
    ];

    pub fn user_names() -> Vec<&'static str> {
        Self::USER_KINDS.iter().map(|(name, _)| *name).collect()
    }

    pub fn parse_user(s: &str) -> Result<NoteKind, Error> {
        Self::USER_KINDS
            .iter()
            .find(|(name, _)| *name == s)
            .map(|(_, kind)| *kind)
            .ok_or_else(|| Error::InvalidValue {
                field: Self::WHAT.to_string(),
                message: format!("{s:?} is not one of: {}", Self::user_names().join(", ")),
            })
    }
}

/// Stored in `notes.subkind` when `kind = 'handoff'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffSubkind {
    Done,
    Release,
}

impl Named for HandoffSubkind {
    const WHAT: &'static str = "handoff subkind";
    const TABLE: &'static [(&'static str, HandoffSubkind)] = &[
        ("done", HandoffSubkind::Done),
        ("release", HandoffSubkind::Release),
    ];
}

/// One row of `notes`.
#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub id: i64,
    pub item_id: ItemId,
    pub kind: NoteKind,
    pub subkind: Option<HandoffSubkind>,
    pub body: String,
    pub author: String,
    pub created_at: String,
}

/// The template headings expected in a handoff (T-5, reused by T-7's prompt).
pub const HANDOFF_HEADINGS: &[&str] = &[
    "Summary",
    "What changed",
    "Verification",
    "Deviations from spec",
    "Not done",
    "Follow-ups created",
    "Gotchas",
];

/// Return the template headings missing from `body`, in template order.
/// Recognizes ATX Markdown headings (`#`..`######`) outside fenced code blocks,
/// compared case-insensitively.
pub fn missing_handoff_headings(body: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    let mut fence: Option<(char, usize)> = None;

    for raw_line in body.lines() {
        let line = raw_line.trim_end_matches('\r');
        // Up to three leading spaces may precede a fence or ATX heading in CommonMark.
        let stripped = strip_up_to_three_spaces(line);

        if let Some((fence_char, fence_len)) = fence {
            if is_closing_fence(stripped, fence_char, fence_len) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = opening_fence(stripped) {
            fence = Some(opened);
            continue;
        }
        if let Some(title) = atx_heading(stripped) {
            found.push(title);
        }
    }

    HANDOFF_HEADINGS
        .iter()
        .copied()
        .filter(|expected| !found.iter().any(|h| h.eq_ignore_ascii_case(expected)))
        .collect()
}

/// Produce human-readable warning lines for missing template headings, if any.
pub fn handoff_warnings(body: &str) -> Vec<String> {
    let missing = missing_handoff_headings(body);
    match missing.as_slice() {
        [] => Vec::new(),
        [only] => vec![format!("handoff is missing heading: {only}")],
        many => vec![format!("handoff is missing headings: {}", many.join(", "))],
    }
}

/// The text under the first heading named `name` (case-insensitive, any
/// level), up to the next heading of the same or a higher level. Headings in
/// fenced code blocks don't count. Trimmed; `None` when the heading is
/// missing or its section is empty.
pub fn handoff_section(body: &str, name: &str) -> Option<String> {
    let mut fence: Option<(char, usize)> = None;
    // The level of the heading we are collecting under, and its lines.
    let mut level: Option<usize> = None;
    let mut lines: Vec<&str> = Vec::new();

    for raw_line in body.lines() {
        let line = raw_line.trim_end_matches('\r');
        let stripped = strip_up_to_three_spaces(line);
        if let Some((fence_char, fence_len)) = fence {
            if is_closing_fence(stripped, fence_char, fence_len) {
                fence = None;
            }
            if level.is_some() {
                lines.push(line);
            }
            continue;
        }
        if let Some(opened) = opening_fence(stripped) {
            fence = Some(opened);
            if level.is_some() {
                lines.push(line);
            }
            continue;
        }
        if let Some(title) = atx_heading(stripped) {
            let hashes = stripped.bytes().take_while(|&b| b == b'#').count();
            match level {
                Some(open) if hashes <= open => break,
                Some(_) => lines.push(line),
                None if title.eq_ignore_ascii_case(name) => level = Some(hashes),
                None => {}
            }
            continue;
        }
        if level.is_some() {
            lines.push(line);
        }
    }

    let text = lines.join("\n").trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn strip_up_to_three_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < 3 && i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    &line[i..]
}

fn opening_fence(line: &str) -> Option<(char, usize)> {
    let first = line.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = line.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    // CommonMark: backtick info strings may not contain backticks.
    if first == '`' && line[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(line: &str, fence_char: char, min_len: usize) -> bool {
    let count = line.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && line[count..].trim().is_empty()
}

fn atx_heading(line: &str) -> Option<&str> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &line[hashes..];
    // ATX headings require a space or tab after `#` (or end of line).
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let trimmed = rest.trim();
    // Optional closing `#` sequence preceded by whitespace.
    let without_closing = trimmed.trim_end_matches('#');
    let title = if without_closing.len() < trimmed.len()
        && (without_closing.is_empty() || without_closing.ends_with([' ', '\t']))
    {
        without_closing.trim_end()
    } else {
        trimmed
    };
    if title.is_empty() { None } else { Some(title) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_handoff() -> String {
        HANDOFF_HEADINGS
            .iter()
            .map(|h| format!("## {h}\nNone\n"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn full_template_has_no_warnings() {
        let body = full_handoff();
        assert!(missing_handoff_headings(&body).is_empty());
        assert!(handoff_warnings(&body).is_empty());
    }

    #[test]
    fn missing_verification_heading_is_reported() {
        let body = full_handoff().replace("## Verification\nNone\n", "");
        assert_eq!(missing_handoff_headings(&body), ["Verification"]);
        assert_eq!(
            handoff_warnings(&body),
            ["handoff is missing heading: Verification"]
        );
    }

    #[test]
    fn headings_inside_fenced_code_blocks_do_not_count() {
        let body =
            "## Summary\nok\n\n```markdown\n## Verification\n```\n\n~~~md\n## Gotchas\n~~~\n";
        let missing = missing_handoff_headings(body);
        assert!(missing.contains(&"Verification"));
        assert!(missing.contains(&"Gotchas"));
        assert!(!missing.contains(&"Summary"));
    }

    #[test]
    fn headings_match_case_insensitively_and_at_any_level() {
        let body = "# summary\n### WHAT CHANGED ###\n## verification\n\
                    ## deviations from spec\n## Not Done\n## follow-ups created\n#### gotchas";
        assert!(missing_handoff_headings(body).is_empty());
    }

    #[test]
    fn sections_stop_at_the_next_heading_and_skip_fences() {
        let body = "## Summary\nok\n\n## Verification\n- ran it\n```\n## Not done\n```\n### Sub\nmore\n\n## Not done\nthe rest\n";
        assert_eq!(
            handoff_section(body, "verification").as_deref(),
            Some("- ran it\n```\n## Not done\n```\n### Sub\nmore")
        );
        assert_eq!(
            handoff_section(body, "Not done").as_deref(),
            Some("the rest")
        );
        assert_eq!(handoff_section(body, "Gotchas"), None);
        assert_eq!(handoff_section("## Gotchas\n\n## Next\nx", "Gotchas"), None);
    }

    #[test]
    fn user_note_kinds_exclude_handoff_and_rejection() {
        for ok in ["progress", "finding", "gap", "assumption"] {
            assert!(NoteKind::parse_user(ok).is_ok());
        }
        for bad in ["handoff", "rejection", "other"] {
            assert!(NoteKind::parse_user(bad).is_err());
        }
    }
}
