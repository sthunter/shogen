//! Text for `show` and `prompt`. It lives in the library because `claim`
//! stores the exact prompt text, and the CLI prints the same string.
//!
//! The text is Markdown: `#` for the item, `##` per section. Notes and
//! handoffs are quoted (`> `), so their own headings stay inside the quote
//! instead of breaking the slice's outline.

use jiff::Timestamp;
use serde::Serialize;

use super::{
    Capped, CommitsSection, ItemSection, PlanSection, Pointer, Pointers, Section, Slice,
    UpstreamEntry, VerifyEntry,
};
use crate::derive::checks::CheckOutcome;
use crate::derive::githeads::short;
use crate::derive::readiness::Readiness;
use crate::model::{HANDOFF_HEADINGS, ItemId, ItemKind, Named, Note, NoteKind, Risk, State, time};
use crate::plan::sha256_hex;

/// What `show` returns. Text mode prints `text` as is; JSON omits `text`
/// because `sections` already carries the structured slice.
#[derive(Debug, Clone, Serialize)]
pub struct ShowSlice {
    pub id: ItemId,
    pub sections: Vec<Section>,
    /// Rendered Markdown for plain-text `show` and `export`.
    #[serde(skip)]
    pub text: String,
    /// `text` in characters (success measure 6).
    pub size_chars: usize,
    /// Lowercase hex sha256 of `text`.
    pub sha256: String,
}

/// What `prompt` returns. Text and JSON both come from this: text mode prints
/// `text` as is, and JSON keeps `text`, `size_chars`, and `sha256`.
#[derive(Debug, Clone, Serialize)]
pub struct Rendered {
    pub id: ItemId,
    /// The prompt's opening lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preamble: Option<String>,
    pub sections: Vec<Section>,
    /// Section 8, the protocol.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    /// Exactly what text mode prints.
    pub text: String,
    /// `text` in characters (success measure 6).
    pub size_chars: usize,
    /// Lowercase hex sha256 of `text`.
    pub sha256: String,
}

impl Rendered {
    fn new(
        slice: &Slice,
        preamble: Option<String>,
        body: String,
        protocol: Option<String>,
    ) -> Rendered {
        let mut parts: Vec<&str> = Vec::new();
        if let Some(p) = &preamble {
            parts.push(p);
        }
        parts.push(&body);
        if let Some(p) = &protocol {
            parts.push(p);
        }
        let text = format!("{}\n", parts.join("\n\n"));
        Rendered {
            id: slice.id.clone(),
            preamble,
            sections: slice.sections.clone(),
            protocol,
            size_chars: text.chars().count(),
            sha256: sha256_hex(&text),
            text,
        }
    }
}

/// `show`: sections 1 to 7, with no protocol.
pub fn render_show(slice: &Slice, now: Timestamp) -> ShowSlice {
    let text = format!("{}\n", body(slice, now));
    ShowSlice {
        id: slice.id.clone(),
        sections: slice.sections.clone(),
        size_chars: text.chars().count(),
        sha256: sha256_hex(&text),
        text,
    }
}

/// `prompt`: the preamble, sections 1 to 7, then the protocol.
pub fn render_prompt(slice: &Slice, now: Timestamp) -> Rendered {
    Rendered::new(
        slice,
        Some(preamble(slice)),
        body(slice, now),
        Some(protocol(slice)),
    )
}

// ------------------------------------------------------------ sections 1-7

fn body(slice: &Slice, now: Timestamp) -> String {
    let parts: Vec<String> = slice
        .sections
        .iter()
        .map(|section| match section {
            Section::Overrides { notes } => overrides_section(notes, now),
            Section::Item(item) => item_section(item),
            Section::Commits(c) => commits_section(c),
            Section::Verify { commands } => verify_section(&slice.id, commands, now),
            Section::Plan(plan) => plan_section(plan),
            Section::Readiness(r) => readiness_section(r),
            Section::Upstream { items } => upstream_section(items, now),
            Section::ReleaseHandoffs { notes } => {
                notes_section("Earlier release handoffs", "Released", notes, now)
            }
            Section::Notes { notes } => notes_section("Notes", "", notes, now),
            Section::Pointers(p) => pointers_section(p),
        })
        .collect();
    parts.join("\n\n")
}

fn or_none(text: Option<&str>) -> &str {
    text.unwrap_or("none")
}

fn checks_line(checks: &[CheckOutcome]) -> String {
    if checks.is_empty() {
        return "Checks: none".to_string();
    }
    let each: Vec<String> = checks
        .iter()
        .map(|c| format!("{} {} ({})", c.name, c.outcome.as_str(), c.text))
        .collect();
    format!("Checks: {}", each.join("; "))
}

fn item_section(item: &ItemSection) -> String {
    let mut lines = vec![format!("# {}: {}", item.id, item.title), String::new()];
    if let Some(summary) = &item.summary {
        lines.push(format!("Summary: {summary}"));
    }
    lines.push(format!(
        "Kind: {}. State: {}. Model: {}.",
        item.kind.as_str(),
        item.state.as_str(),
        or_none(item.model.map(|m| m.as_str())),
    ));
    if let Some(item_type) = &item.item_type {
        lines.push(format!("Type: {item_type}"));
    }
    lines.push(checks_line(&item.checks));
    if let Some(origin) = &item.from {
        lines.push(format!("From: {origin}"));
    }
    if !item.spawned.is_empty() {
        let ids: Vec<String> = item.spawned.iter().map(ToString::to_string).collect();
        lines.push(format!("Spawned: {}", ids.join(", ")));
    }
    if item.risk == Some(Risk::High) {
        lines.push(format!(
            "Risk: high ({})",
            item.risk_reason.as_deref().unwrap_or("no reason given")
        ));
    }
    if let Some(rev) = &item.pending_revision {
        lines.push(format!(
            "Revision pending: {} v{} changes {}. The item started before that version, \
             so the text here is the earlier one; the operator decides whether the revision applies.",
            rev.plan,
            rev.version,
            rev.fields.join(", ")
        ));
    }
    for (title, text) in [
        ("Spec", &item.spec),
        ("Acceptance criteria", &item.criteria),
    ] {
        if !text.is_empty() {
            lines.push(String::new());
            lines.push(format!("## {title}"));
            lines.push(String::new());
            lines.push(text.clone());
        }
    }
    lines.join("\n")
}

fn plan_section(plan: &PlanSection) -> String {
    let version = plan.version.map_or(String::new(), |v| format!(" v{v}"));
    let mut lines = vec![format!("## Plan: {}{version}: {}", plan.id, plan.title)];
    for (title, part) in [
        ("Goal", &plan.goal),
        ("Constraints", &plan.constraints),
        ("Non-goals", &plan.non_goals),
        ("Success criteria", &plan.success_criteria),
    ] {
        if part.text.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(format!("### {title}"));
        lines.push(String::new());
        lines.push(capped(part, &plan.id));
    }
    lines.join("\n")
}

fn capped(part: &Capped, plan: &ItemId) -> String {
    if part.truncated {
        format!(
            "{}\n\n… (cut; full text: `shogen plan show {plan}`)",
            part.text
        )
    } else {
        part.text.clone()
    }
}

fn commits_section(c: &CommitsSection) -> String {
    let mut lines = vec![format!("## Commits (repo {})", c.repo), String::new()];
    match &c.done {
        // An empty base means the repo had no commits at claim.
        Some(done) if c.base.is_empty() => lines.push(format!(
            "- Item range: every commit up to {done} (the repo had none at claim): `git log {done}`"
        )),
        Some(done) => lines.push(format!("- Item range: `git diff {}..{done}`", c.base)),
        None if c.base.is_empty() => lines.push(
            "- Base: none (the repo had no commits at claim; `git log` shows the work so far)"
                .to_string(),
        ),
        None => lines.push(format!(
            "- Base: {} (not done yet: `git diff {}..HEAD` shows the work so far)",
            c.base, c.base
        )),
    }
    if let Some(s) = &c.session {
        match &s.done {
            // An empty claim head means the repo had no commits then.
            Some(done) if s.claim.is_empty() => lines.push(format!(
                "- Latest session: every commit up to {done} (the repo had none at its claim): `git log {done}`"
            )),
            None if s.claim.is_empty() => lines.push(
                "- Latest session started with no commits in the repo (the item was released or reopened and claimed again)"
                    .to_string(),
            ),
            Some(done) => lines.push(format!(
                "- Latest session: `git diff {}..{done}` (the item was released or reopened and claimed again)",
                s.claim
            )),
            None => lines.push(format!(
                "- Latest session started at {} (the item was released or reopened and claimed again)",
                s.claim
            )),
        }
    }
    lines.join("\n")
}

fn verify_section(id: &ItemId, commands: &[VerifyEntry], now: Timestamp) -> String {
    let mut lines = vec![
        "## Verify".to_string(),
        String::new(),
        format!(
            "Declared commands, each with its latest run. After committing, `shogen verify {id}` \
             runs them at HEAD; only runs at the done HEAD on a clean tree count for the verify check."
        ),
        String::new(),
    ];
    for entry in commands {
        let Some(latest) = &entry.latest else {
            lines.push(format!("- `{}`: not run yet", entry.command));
            continue;
        };
        let run = &latest.run;
        let result = if latest.passed { "passed" } else { "failed" };
        let head = run.head.as_deref().map_or("no commit", short);
        let tree = if run.clean { "" } else { ", dirty tree" };
        lines.push(format!(
            "- `{}`: {result} ({}) at {head}{tree}, {} by {}",
            entry.command,
            run.outcome_text(),
            time::relative(&latest.at, now),
            latest.actor
        ));
    }
    lines.join("\n")
}

fn readiness_section(r: &Readiness) -> String {
    let mut lines = vec![format!(
        "## Readiness: {}",
        if r.ready { "ready" } else { "not ready" }
    )];
    lines.push(String::new());
    for p in &r.preconditions {
        let mark = if p.ok { "x" } else { " " };
        lines.push(format!("- [{mark}] {}", p.text));
    }
    lines.join("\n")
}

fn upstream_status(up: &UpstreamEntry) -> String {
    if up.accepted {
        return format!("{}, accepted", up.state.as_str());
    }
    if up.open_checks.is_empty() {
        return format!("{}, not accepted", up.state.as_str());
    }
    let checks: Vec<String> = up
        .open_checks
        .iter()
        .map(|c| format!("{} {}", c.name, c.outcome.as_str()))
        .collect();
    format!(
        "{}, not accepted (checks: {})",
        up.state.as_str(),
        checks.join(", ")
    )
}

fn upstream_section(items: &[UpstreamEntry], now: Timestamp) -> String {
    let mut lines = vec!["## Upstream".to_string()];
    for up in items {
        lines.push(String::new());
        lines.push(format!(
            "### {}: {} ({})",
            up.id,
            up.title,
            upstream_status(up)
        ));
        lines.push(String::new());
        for note in &up.overrides {
            lines.push(format!(
                "Override (by {}, {}):",
                note.author,
                time::relative(&note.created_at, now)
            ));
            lines.push(String::new());
            lines.push(quote(&note.body));
            lines.push(String::new());
        }
        match &up.latest_handoff {
            Some(note) => {
                let subkind = note.subkind.map_or("handoff", |s| s.as_str());
                lines.push(format!(
                    "Latest handoff ({subkind}, by {}, {}):",
                    note.author,
                    time::relative(&note.created_at, now)
                ));
                lines.push(String::new());
                lines.push(quote(&note.body));
            }
            None => lines.push("No handoff yet.".to_string()),
        }
        if !up.later_findings.is_empty() {
            lines.push(String::new());
            lines.push("Later findings:".to_string());
            for note in &up.later_findings {
                lines.push(String::new());
                lines.push(format!(
                    "Finding (by {}, {}):",
                    note.author,
                    time::relative(&note.created_at, now)
                ));
                lines.push(String::new());
                lines.push(quote(&note.body));
            }
        }
    }
    lines.join("\n")
}

/// Rejections (`reopen`) and overrides (`close`) on the item, first in the slice.
fn overrides_section(notes: &[Note], now: Timestamp) -> String {
    let mut lines = vec!["## Overrides and rejections".to_string()];
    for note in notes {
        let what = match note.kind {
            NoteKind::Rejection => "Rejected (reopened)",
            _ => "Overridden (closed)",
        };
        lines.push(String::new());
        lines.push(format!(
            "### {what}, by {}, {}",
            note.author,
            time::relative(&note.created_at, now)
        ));
        lines.push(String::new());
        lines.push(quote(&note.body));
    }
    lines.join("\n")
}

/// One `###` heading per note, then the note quoted. `verb` names the note
/// ("Released"); empty means use the note's kind.
fn notes_section(title: &str, verb: &str, notes: &[Note], now: Timestamp) -> String {
    let mut lines = vec![format!("## {title}")];
    for note in notes {
        let what = match (verb, note.subkind) {
            ("", Some(sub)) => format!("Handoff ({})", sub.as_str()),
            ("", None) => capitalize(note.kind.as_str()),
            (verb, _) => verb.to_string(),
        };
        lines.push(String::new());
        lines.push(format!(
            "### {what}, by {}, {}",
            note.author,
            time::relative(&note.created_at, now)
        ));
        lines.push(String::new());
        lines.push(quote(&note.body));
    }
    lines.join("\n")
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Markdown blockquote: every line prefixed with `> `.
fn quote(text: &str) -> String {
    text.lines()
        .map(|l| {
            if l.is_empty() {
                ">".to_string()
            } else {
                format!("> {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn pointers_section(p: &Pointers) -> String {
    let mut lines = vec!["## Related items".to_string()];
    for (title, list) in [
        ("Downstream (these depend on this item)", &p.downstream),
        ("Further upstream", &p.upstream_transitive),
        (
            "In progress alongside (another session may be working nearby)",
            &p.in_progress_independent,
        ),
        ("Others in the plan", &p.siblings),
    ] {
        if list.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(format!("{title}:"));
        lines.extend(list.iter().map(pointer_line));
    }
    lines.join("\n")
}

fn pointer_line(p: &Pointer) -> String {
    format!("- {}: {}", p.id, p.title)
}

// --------------------------------------------------- preamble and protocol

fn preamble(slice: &Slice) -> String {
    let id = &slice.id;
    let p = &slice.project;
    if slice.kind == ItemKind::Operator {
        return format!(
            "You are looking at {id} in project {p}. Shogen is the source of truth for this work.\n\
             {id} is an operator item: only the operator can claim and complete it."
        );
    }
    let rule = "- Don't create plan, notes, todo or eval Markdown files in the repo. Record what \
                you learn in Shogen instead.";
    match slice.state {
        State::Open => format!(
            "You are picking up {id} in project {p}. Shogen is the source of truth for this \
             work: this prompt is your context, and the commands below are how you report back.\n\
             \n\
             - Claim it first: `shogen claim {id} --as <actor>`.\n\
             {rule}"
        ),
        State::InProgress => format!(
            "You are continuing {id} in project {p}. Shogen is the source of truth for this \
             work: this prompt is your context, and the commands below are how you report back.\n\
             \n\
             - It is already claimed{}: don't claim it again.\n\
             {rule}",
            owner_text(slice)
        ),
        State::Done | State::Cancelled => format!(
            "This is {id} in project {p}. Shogen is the source of truth for this work.\n\
             {id} is {}: there is nothing to pick up.",
            slice.state.as_str()
        ),
    }
}

/// " by agent-1", or nothing when the owner isn't recorded.
fn owner_text(slice: &Slice) -> String {
    slice
        .owner
        .as_deref()
        .map_or(String::new(), |o| format!(" by {o}"))
}

/// Section 8. It names only the agent's own verbs, all of which exist in
/// this build (a test runs `--help` on every `shogen ...` it contains and
/// checks its flags). Choosing the next item is the operator's or the
/// runner's job, so it never mentions `next`. Step 1 depends on the state:
/// claim an open item, continue an in-progress one; a done or cancelled
/// item gets one line instead of the protocol.
/// Whether the item declares verify commands (it has a Verify section).
fn declares_verify(slice: &Slice) -> bool {
    slice
        .sections
        .iter()
        .any(|s| matches!(s, Section::Verify { .. }))
}

fn protocol(slice: &Slice) -> String {
    let id = &slice.id;
    if slice.kind == ItemKind::Operator {
        return "## Protocol\n\nThis item is the operator's to complete. Don't claim it or start work on it."
            .to_string();
    }
    let first = match slice.state {
        State::Open => format!(
            "1. Claim: `shogen claim {id} --as <actor>`. If the claim fails, stop and report the error \
             instead of starting work."
        ),
        State::InProgress => format!(
            "1. Already claimed{}. Don't claim it again: carry on with the work.",
            owner_text(slice)
        ),
        State::Done | State::Cancelled => {
            return format!(
                "## Protocol\n\n{id} is {}. Don't claim it or start work on it.",
                slice.state.as_str()
            );
        }
    };
    let mut lines = vec![
        "## Protocol".to_string(),
        String::new(),
        first,
        format!(
            "2. Work from this prompt. Re-read the context at any time with `shogen show {id}`."
        ),
        format!(
            "3. Record as you go with `shogen note {id} --as <actor> --kind <kind> \"<text>\"`:"
        ),
        "   - `progress`: where you are;".to_string(),
        "   - `finding`: something you learned that the next session should know;".to_string(),
        "   - `assumption`: a question you couldn't settle, and the assumption you went ahead on;"
            .to_string(),
        "   - `gap`: something missing that stops the work.".to_string(),
        format!(
            "   An idea you capture while working this item, for later, goes in with \
             `shogen backlog add \"<title>\" --from {id}` (optional `--type <type>`); don't act on it."
        ),
        if declares_verify(slice) {
            format!(
                "4. Commit your work (with the handoff in the last commit body if your workflow \
                 has a pre-merge review step), then run `shogen verify {id} --as <actor>`: it runs \
                 the item's declared commands at HEAD and records each result. If one fails, fix \
                 it, commit and run it again. Don't commit or edit the tree between `verify` and \
                 `done`."
            )
        } else {
            "4. Commit your work (with the handoff in the last commit body if your workflow has a \
             pre-merge review step)."
                .to_string()
        },
        format!(
            "5. If your workflow has a pre-merge review step, keep {id} `in_progress` and hold \
             `shogen done` until review passes; otherwise finish with `shogen done {id} --as \
             <actor> --handoff -` (handoff on stdin). If you have to stop before you're done, use \
             `shogen release {id} --as <actor> --handoff -` instead."
        ),
        String::new(),
        format!(
            "**Keep going.** Decide within your item and record an `assumption` note \
             (`shogen note {id} --as <actor> --kind assumption`) rather than stopping. Ask the operator only \
             when a choice is hard to undo, visible outside the project, or changes scope or \
             intent, and state your recommendation. If something missing truly stops the work, \
             record a `gap` note and release with a handoff."
        ),
        String::new(),
        "**Verification.** Under the handoff's Verification heading, report what you actually \
         ran, one line per acceptance criterion: the command or check, its result, or `skipped` \
         with the reason. Report what you ran, not what should pass."
            .to_string(),
    ];
    if slice.risk == Some(Risk::High) {
        lines.push(String::new());
        lines.push(format!(
            "**This item is high risk** ({}). Name the exact commands you ran, and anything \
             you checked by hand.",
            slice.risk_reason.as_deref().unwrap_or("no reason given")
        ));
    }
    lines.push(String::new());
    lines.push(
        "**Handoff template.** Every heading is required; write \"None\" rather than dropping one:"
            .to_string(),
    );
    lines.push(String::new());
    lines.push("```markdown".to_string());
    lines.extend(HANDOFF_HEADINGS.iter().map(|h| format!("## {h}")));
    lines.push("```".to_string());
    lines.join("\n")
}

#[cfg(test)]
mod commit_tests {
    use super::*;
    use crate::slice::SessionRange;

    fn section(claim: &str, done: Option<&str>) -> String {
        commits_section(&CommitsSection {
            repo: "api".to_string(),
            base: "aaa".to_string(),
            done: None,
            session: Some(SessionRange {
                claim: claim.to_string(),
                done: done.map(str::to_string),
            }),
        })
    }

    #[test]
    fn an_unborn_claim_never_renders_a_bare_range() {
        let text = section("", Some("abc123"));
        assert!(!text.contains("git diff ..abc123"), "{text}");
        assert!(text.contains("git log abc123"), "{text}");
        assert!(!section("", None).contains("git diff .."));
    }

    #[test]
    fn a_session_with_a_claim_renders_its_range() {
        assert!(section("bbb", Some("ccc")).contains("`git diff bbb..ccc`"));
    }
}
