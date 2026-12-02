//! Plan format v0: Markdown to a `ParsedPlan`.
//!
//! Headings and fenced blocks come from pulldown-cmark's event stream (with
//! byte offsets), never from regexes over the raw text, so a `### T-3:`
//! heading inside a code fence is just code. Text such as specs and header
//! sections is sliced from the source as is, so it stays Markdown.
//!
//! The parser checks structure only (is there a title, a metadata block,
//! valid YAML). Keys and values are checked in `validate`.

use std::collections::BTreeMap;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::Problem;

/// A fenced `yaml` block, parsed into a mapping.
#[derive(Debug, Clone)]
pub struct YamlBlock {
    /// The line of the block's first content line (just after the fence).
    pub line: usize,
    pub map: yaml_serde::Mapping,
    /// The line of each top-level key, for error messages.
    pub key_lines: BTreeMap<String, usize>,
}

impl YamlBlock {
    /// The line of `key`, or of the block if the key isn't found.
    pub fn line_of(&self, key: &str) -> usize {
        self.key_lines.get(key).copied().unwrap_or(self.line)
    }
}

#[derive(Debug, Clone)]
pub struct ParsedItem {
    pub heading_line: usize,
    /// The ID as written in the heading (`T-3`), not yet checked.
    pub heading_id: String,
    pub title: String,
    /// `None` if the item has no `yaml` block (an error) or the block is not valid YAML.
    pub meta: Option<YamlBlock>,
    pub spec: String,
    pub criteria: String,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedPlan {
    pub title: Option<String>,
    /// `None` when there is no metadata block or it is not valid YAML (both
    /// already reported in `errors`).
    pub meta: Option<YamlBlock>,
    pub goal: String,
    pub constraints: String,
    pub non_goals: String,
    pub success_criteria: String,
    pub items: Vec<ParsedItem>,
    pub errors: Vec<Problem>,
    pub warnings: Vec<Problem>,
}

/// What the event stream boils down to: headings and fenced yaml blocks.
#[derive(Debug)]
enum Block {
    Heading {
        level: usize,
        range: Range<usize>,
        text: String,
    },
    Yaml {
        range: Range<usize>,
        /// Byte offset of the first content line.
        content_start: usize,
        content: String,
    },
}

impl Block {
    fn range(&self) -> &Range<usize> {
        match self {
            Block::Heading { range, .. } | Block::Yaml { range, .. } => range,
        }
    }

    fn heading_level(&self) -> Option<usize> {
        match self {
            Block::Heading { level, .. } => Some(*level),
            Block::Yaml { .. } => None,
        }
    }
}

/// Byte offset to 1-based line number.
struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    fn new(source: &str) -> Lines {
        let mut starts = vec![0];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        Lines { starts }
    }

    fn line_of(&self, offset: usize) -> usize {
        // `partition_point` counts the line starts at or before `offset`.
        self.starts.partition_point(|&s| s <= offset)
    }
}

fn level_number(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// The heading's text as written: its first source line without the `#`
/// markers (ATX) or the underline (setext).
fn heading_text(source: &str, range: &Range<usize>) -> String {
    let raw = &source[range.clone()];
    let first = raw.lines().next().unwrap_or_default().trim();
    let without_open = first.trim_start_matches('#').trim();
    // An ATX heading may close with `#`s after a space.
    let without_close = without_open.trim_end_matches('#');
    if without_close.len() != without_open.len() && without_close.ends_with(' ') {
        without_close.trim().to_string()
    } else {
        without_open.to_string()
    }
}

fn blocks(source: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut yaml: Option<(Range<usize>, String)> = None;
    for (event, range) in Parser::new_ext(source, Options::empty()).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => out.push(Block::Heading {
                level: level_number(level),
                text: heading_text(source, &range),
                range,
            }),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                let lang = info.split_whitespace().next().unwrap_or_default();
                if lang == "yaml" {
                    yaml = Some((range, String::new()));
                }
            }
            Event::Text(text) => {
                if let Some((_, content)) = yaml.as_mut() {
                    content.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((range, content)) = yaml.take() {
                    // Content starts on the line after the opening fence.
                    let content_start = source[range.clone()]
                        .find('\n')
                        .map_or(range.end, |i| range.start + i + 1);
                    out.push(Block::Yaml {
                        range,
                        content_start,
                        content,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// Parse a yaml block's content. On failure, return a `yaml_invalid` problem.
fn parse_yaml(content: &str, first_line: usize) -> Result<YamlBlock, Problem> {
    let value: yaml_serde::Value = yaml_serde::from_str(content).map_err(|e| {
        // The location's line is 1-based within the block.
        let line = e
            .location()
            .map_or(first_line, |l| first_line + l.line().saturating_sub(1));
        Problem::new(line, "yaml_invalid", format!("not valid YAML: {e}"))
    })?;
    let map = match value {
        yaml_serde::Value::Mapping(map) => map,
        // An empty block parses as null.
        yaml_serde::Value::Null => yaml_serde::Mapping::new(),
        _ => {
            return Err(Problem::new(
                first_line,
                "yaml_invalid",
                "the yaml block must be a mapping of keys to values",
            ));
        }
    };
    let mut key_lines = BTreeMap::new();
    for (i, line) in content.lines().enumerate() {
        // Top-level keys start in column 0; nested lines are indented.
        if line.starts_with([' ', '\t', '#', '-']) {
            continue;
        }
        if let Some((key, _)) = line.split_once(':') {
            let key = key.trim().trim_matches(['"', '\'']).to_string();
            key_lines.entry(key).or_insert(first_line + i);
        }
    }
    Ok(YamlBlock {
        line: first_line,
        map,
        key_lines,
    })
}

/// `Some(id)` if a `###` heading text is an item heading (`T-3: Title`),
/// with the title. IDs must match `(T|OP|new)-[0-9]+`: `new-<n>` is the key
/// of an item a revised plan adds, which gets its real ID on import.
pub fn item_heading(text: &str) -> Option<(&str, &str)> {
    let (id, title) = text.split_once(':')?;
    let id = id.trim();
    let (prefix, num) = id.split_once('-')?;
    let prefix_ok = prefix == "T" || prefix == "OP" || prefix == "new";
    let num_ok = !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit());
    (prefix_ok && num_ok).then(|| (id, title.trim()))
}

/// A heading that looks like an item but doesn't match the pattern
/// (`WP-3: x`, `t-3: x`, `T-3 x`): letters, a dash, then a digit.
fn looks_like_item(text: &str) -> bool {
    let Some((letters, rest)) = text.split_once('-') else {
        return false;
    };
    !letters.is_empty()
        && letters.bytes().all(|b| b.is_ascii_alphabetic())
        && rest.bytes().next().is_some_and(|b| b.is_ascii_digit())
}

fn slice(source: &str, from: usize, to: usize) -> String {
    source.get(from..to).unwrap_or_default().trim().to_string()
}

pub fn parse(source: &str) -> ParsedPlan {
    let lines = Lines::new(source);
    let blocks = blocks(source);
    let mut plan = ParsedPlan::default();

    // Where the section that starts at `blocks[i]` ends: at the next heading
    // of `max_level` or above, or at the next item heading (a header section
    // such as `## Success criteria` may be followed directly by items).
    let section_end = |i: usize, max_level: usize| -> usize {
        blocks[i + 1..]
            .iter()
            .find(|b| match b {
                Block::Heading { level, text, .. } => {
                    *level <= max_level || (*level == 3 && item_heading(text).is_some())
                }
                Block::Yaml { .. } => false,
            })
            .map_or(source.len(), |b| b.range().start)
    };

    let mut seen_h2 = false;
    let mut meta_seen = false;
    for (i, block) in blocks.iter().enumerate() {
        match block {
            Block::Heading { level: 1, text, .. } if plan.title.is_none() => {
                plan.title = Some(text.clone());
            }
            Block::Heading {
                level: 2,
                text,
                range,
            } => {
                seen_h2 = true;
                let body = || slice(source, range.end, section_end(i, 2));
                match text.to_lowercase().as_str() {
                    "goal" => plan.goal = body(),
                    "constraints" => plan.constraints = body(),
                    "non-goals" => plan.non_goals = body(),
                    "success criteria" => plan.success_criteria = body(),
                    _ => {}
                }
            }
            Block::Heading {
                level: 3,
                text,
                range,
            } => {
                let line = lines.line_of(range.start);
                match item_heading(text) {
                    Some((id, title)) => {
                        let item = parse_item(source, &lines, &blocks, i, section_end(i, 3), &mut plan.errors);
                        plan.items.push(ParsedItem {
                            heading_line: line,
                            heading_id: id.to_string(),
                            title: title.to_string(),
                            ..item
                        });
                    }
                    None if looks_like_item(text) => plan.warnings.push(Problem::new(
                        line,
                        "not_an_item",
                        format!("{text:?} looks like an item heading but doesn't match \"### T-n: Title\", \"### OP-n: Title\" or \"### new-n: Title\", so it is ignored"),
                    )),
                    None => {}
                }
            }
            Block::Yaml {
                content_start,
                content,
                ..
            } if !seen_h2 && !meta_seen => {
                // Only the first block counts, even when it is invalid.
                meta_seen = true;
                match parse_yaml(content, lines.line_of(*content_start)) {
                    Ok(meta) => plan.meta = Some(meta),
                    Err(problem) => plan.errors.push(problem),
                }
            }
            _ => {}
        }
    }

    if plan.title.is_none() {
        plan.errors.push(Problem::new(
            1,
            "no_title",
            "the plan needs a \"# Title\" heading",
        ));
    }
    if !meta_seen {
        plan.errors.push(Problem::new(
            1,
            "no_plan_metadata",
            "the plan needs a yaml block with its id before the first \"##\" heading",
        ));
    }
    plan
}

/// The parts of an item between its heading (`blocks[at]`) and `end`.
fn parse_item(
    source: &str,
    lines: &Lines,
    blocks: &[Block],
    at: usize,
    end: usize,
    errors: &mut Vec<Problem>,
) -> ParsedItem {
    let heading = &blocks[at];
    let heading_line = lines.line_of(heading.range().start);
    let inside: Vec<&Block> = blocks[at + 1..]
        .iter()
        .take_while(|b| b.range().start < end)
        .collect();

    let mut meta = None;
    let mut spec_start = heading.range().end;
    match inside.iter().find(|b| matches!(b, Block::Yaml { .. })) {
        Some(Block::Yaml {
            range,
            content_start,
            content,
        }) => {
            spec_start = range.end;
            match parse_yaml(content, lines.line_of(*content_start)) {
                Ok(block) => meta = Some(block),
                Err(problem) => errors.push(problem),
            }
        }
        _ => errors.push(Problem::new(
            heading_line,
            "missing_metadata",
            "an item heading must be followed by a yaml block with its id",
        )),
    }

    let criteria_at = inside.iter().position(|b| {
        matches!(b, Block::Heading { level: 4, text, .. } if text.eq_ignore_ascii_case("acceptance criteria"))
    });
    let (spec, criteria) = match criteria_at {
        None => (slice(source, spec_start, end), String::new()),
        Some(pos) => {
            let crit = inside[pos].range();
            // The criteria run to the next heading of any level; anything
            // after that (another `####` subsection) is part of the spec.
            let crit_end = inside[pos + 1..]
                .iter()
                .find(|b| b.heading_level().is_some())
                .map_or(end, |b| b.range().start);
            let mut spec = slice(source, spec_start, crit.start);
            let rest = slice(source, crit_end, end);
            if !rest.is_empty() {
                if !spec.is_empty() {
                    spec.push_str("\n\n");
                }
                spec.push_str(&rest);
            }
            (spec, slice(source, crit.end, crit_end))
        }
    };

    ParsedItem {
        heading_line,
        heading_id: String::new(),
        title: String::new(),
        meta,
        spec,
        criteria,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "\
# My plan

```yaml
id: PLAN-3
track: core
```

Intro is ignored.

## Goal

Ship it.

### A subsection of the goal

Still the goal.

## Non-Goals

- Nothing else.

## Items

### T-1: First thing

```yaml
id: T-1
summary: \"one\"
depends:
  - T-2
```

Spec of one.

#### Notes

A note in the spec.

#### Acceptance criteria

- It works.

#### More

More spec.

### WP-9: Old style

### OP-2: Second

```yaml
id: OP-2
```

````markdown
### T-3: Inside a fence
```yaml
id: T-3
```
````

## Reference

Ignored.
";

    #[test]
    fn parses_title_metadata_header_and_items() {
        let plan = parse(DOC);
        assert_eq!(plan.errors, []);
        assert_eq!(plan.title.as_deref(), Some("My plan"));
        let meta = plan.meta.as_ref().unwrap();
        assert_eq!(meta.line, 4);
        assert_eq!(meta.line_of("track"), 5);
        assert_eq!(
            plan.goal,
            "Ship it.\n\n### A subsection of the goal\n\nStill the goal."
        );
        assert_eq!(plan.non_goals, "- Nothing else.");
        assert_eq!(plan.constraints, "");

        let ids: Vec<&str> = plan.items.iter().map(|i| i.heading_id.as_str()).collect();
        assert_eq!(ids, ["T-1", "OP-2"], "the fenced T-3 is code, not an item");

        let one = &plan.items[0];
        assert_eq!(one.heading_line, 24);
        assert_eq!(one.title, "First thing");
        let meta = one.meta.as_ref().unwrap();
        assert_eq!((meta.line, meta.line_of("depends")), (27, 29));
        assert_eq!(
            one.spec,
            "Spec of one.\n\n#### Notes\n\nA note in the spec.\n\n#### More\n\nMore spec."
        );
        assert_eq!(one.criteria, "- It works.");

        let two = &plan.items[1];
        assert_eq!(
            two.spec,
            "````markdown\n### T-3: Inside a fence\n```yaml\nid: T-3\n```\n````"
        );
        assert_eq!(two.criteria, "");

        assert_eq!(plan.warnings.len(), 1);
        assert_eq!(
            (plan.warnings[0].line, plan.warnings[0].code),
            (47, "not_an_item")
        );
    }

    #[test]
    fn structural_errors_carry_lines() {
        let plan = parse("Just text.\n\n## Goal\n\n### T-1: No block\n\nSpec.\n");
        let got: Vec<(usize, &str)> = plan.errors.iter().map(|p| (p.line, p.code)).collect();
        assert_eq!(
            got,
            [
                (5, "missing_metadata"),
                (1, "no_title"),
                (1, "no_plan_metadata")
            ]
        );

        // Line 11 is the bad one: `a: b: c` is not valid YAML.
        let plan = parse(
            "# T\n\n```yaml\nid: PLAN-1\n```\n\n### T-1: Bad\n\n```yaml\nid: T-1\nsummary: a: b\ntrack: x\n```\n",
        );
        let got: Vec<(usize, &str)> = plan.errors.iter().map(|p| (p.line, p.code)).collect();
        assert_eq!(got, [(11, "yaml_invalid")]);
        assert!(plan.items[0].meta.is_none());
    }

    #[test]
    fn header_sections_stop_at_item_headings() {
        let plan = parse(
            "# P\n\n```yaml\nid: PLAN-1\n```\n\n## Success criteria\n\n- It ships.\n\n### Not an item\n\nStill criteria.\n\n### T-1: First\n\n```yaml\nid: T-1\n```\n",
        );
        assert_eq!(plan.errors, []);
        assert_eq!(
            plan.success_criteria,
            "- It ships.\n\n### Not an item\n\nStill criteria."
        );
        assert_eq!(plan.items.len(), 1);
    }

    #[test]
    fn item_heading_pattern() {
        assert_eq!(item_heading("T-3: Title"), Some(("T-3", "Title")));
        assert_eq!(item_heading("OP-12:  Cutover "), Some(("OP-12", "Cutover")));
        assert_eq!(item_heading("new-1: Added"), Some(("new-1", "Added")));
        for no in [
            "WP-3: x",
            "t-3: x",
            "T-3 x",
            "T-: x",
            "T-3a: x",
            "PLAN-1: x",
            "New-1: x",
            "new-: x",
            "Goal",
        ] {
            assert_eq!(item_heading(no), None, "{no}");
        }
        assert!(looks_like_item("WP-3: x"));
        assert!(looks_like_item("t-3 x"));
        assert!(!looks_like_item("Reference: plan format v0"));
        assert!(!looks_like_item("Non-goals"));
    }
}
