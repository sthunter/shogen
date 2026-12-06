//! `plan import`, `plan activate`, `plan list`, `plan show`, `plan export`,
//! `plan report` and `plan format`: clap definitions and text rendering over `shogen::plan`.

use std::path::PathBuf;

use clap::{Args, Subcommand};
use jiff::Timestamp;
use serde::Serialize;
use shogen::Error;
use shogen::derive::checks::Registry;
use shogen::model::{ItemId, Named, time};
use shogen::output::Render;
use shogen::plan::export::PlanExport;
use shogen::plan::format::{self as plan_format, FormatReference};
use shogen::plan::reimport::{Change, PlanDiff};
use shogen::plan::report::{self, OverrideKind, PlanReport};
use shogen::plan::{
    self, Activated, ImportReport, ImportRequest, ItemSpec, NewId, PlanDetail, PlanHeader,
    PlanSummary, Preflight, Problem, Wave,
};
use shogen::store::Store;

use super::item::ActorArg;
use super::{Ctx, emit};

#[derive(Debug, Subcommand)]
pub enum PlanCommand {
    /// Check a plan file and show what importing it would write; --apply writes it.
    Import(ImportArgs),
    /// Show the preflight, then make a draft plan active.
    Activate(ActivateArgs),
    /// List the project's plans with their progress.
    List,
    /// Show a plan's header, version, progress and items.
    Show(ShowArgs),
    /// Print the current plan as plan Markdown that re-imports cleanly.
    Export(ShowArgs),
    /// One page to decide between approving a plan and revising it.
    Report(ShowArgs),
    /// Print the plan format: structure, every key with its allowed values, and an example.
    Format,
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The plan's Markdown file.
    pub file: PathBuf,
    /// Write the plan (without it, nothing is written).
    #[arg(long)]
    pub apply: bool,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct ActivateArgs {
    /// Plan ID, such as PLAN-1.
    pub id: String,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// Plan ID, such as PLAN-1.
    pub id: String,
}

/// `plan format` needs no project and never opens the store, so it runs
/// before `dispatch` opens one.
pub fn format(json: bool) -> Result<String, Error> {
    emit(&Format(plan_format::reference(&Registry::builtin())), json)
}

pub fn run(store: &mut Store, ctx: &Ctx<'_>, command: &PlanCommand) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let registry = Registry::builtin();
    match command {
        PlanCommand::Import(args) => {
            let actor = ctx.actor(args.actor.actor.as_deref());
            let req = ImportRequest {
                path: &args.file,
                apply: args.apply,
                actor: &actor,
                now: ctx.now()?,
            };
            let report = plan::import(store, &project, &req, &registry)?;
            emit(&Import(report), ctx.json)
        }
        PlanCommand::Activate(args) => {
            let id = ItemId::parse_plan(&args.id)?;
            let actor = ctx.actor(args.actor.actor.as_deref());
            let activated = plan::activate(store, &project, &id, &actor, ctx.now()?)?;
            emit(&Activate(activated), ctx.json)
        }
        PlanCommand::List => {
            let plans = plan::list(store, &project, &registry, ctx.now()?)?;
            emit(&List { plans }, ctx.json)
        }
        PlanCommand::Show(args) => {
            let id = ItemId::parse_plan(&args.id)?;
            let now = ctx.now()?;
            let detail = plan::show(store, &project, &id, &registry, now)?;
            emit(&Show { detail, now }, ctx.json)
        }
        PlanCommand::Export(args) => {
            let id = ItemId::parse_plan(&args.id)?;
            let export = plan::export::export(store, &project, &id)?;
            emit(&Export(export), ctx.json)
        }
        PlanCommand::Report(args) => {
            let id = ItemId::parse_plan(&args.id)?;
            let report = report::report(store, &project, &id, &registry, ctx.now()?)?;
            emit(&Report(report), ctx.json)
        }
        // Handled in `dispatch` before the store is opened.
        PlanCommand::Format => format(ctx.json),
    }
}

// ----------------------------------------------------------------- helpers

fn list_or_none(names: &[String]) -> String {
    if names.is_empty() {
        "none".to_string()
    } else {
        names.join(", ")
    }
}

fn ids_or_none(ids: &[ItemId]) -> String {
    if ids.is_empty() {
        "none".to_string()
    } else {
        ids.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Every line of `text`, indented; blank lines stay blank.
fn indent(text: &str, by: &str) -> String {
    text.lines()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("{by}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn id_width<'a>(ids: impl Iterator<Item = &'a ItemId>) -> usize {
    ids.map(|i| i.to_string().len()).max().unwrap_or(0)
}

/// `T-4  Title — summary`.
fn title_line(id: &ItemId, width: usize, title: &str, summary: Option<&str>) -> String {
    let mut line = format!("{:<width$}  {title}", id.to_string());
    if let Some(summary) = summary {
        line.push_str(" — ");
        line.push_str(summary);
    }
    line
}

fn render_preflight(p: &Preflight, out: &mut Vec<String>) {
    out.push("Preflight".to_string());
    out.push(format!("  Plan checks: {}", list_or_none(&p.plan_checks)));
    out.push(format!("  Item checks: {}", list_or_none(&p.item_checks)));
    if p.custom_checks.is_empty() {
        out.push("  Items with their own checks: none".to_string());
    } else {
        out.push("  Items with their own checks:".to_string());
        for c in &p.custom_checks {
            out.push(format!("    {}: {}", c.id, list_or_none(&c.checks)));
        }
    }
    if p.operator_items.is_empty() {
        out.push("  Operator items: none".to_string());
    } else {
        out.push("  Operator items:".to_string());
        let width = id_width(p.operator_items.iter().map(|g| &g.id));
        for gate in &p.operator_items {
            out.push(format!(
                "    {} (wave {})",
                title_line(&gate.id, width, &gate.title, None),
                gate.wave
            ));
            out.push(format!(
                "    {:width$}  waiting: {}",
                "",
                ids_or_none(&gate.waiting)
            ));
        }
    }
    if p.high_risk.is_empty() {
        out.push("  High risk: none".to_string());
    } else {
        out.push("  High risk:".to_string());
        let width = id_width(p.high_risk.iter().map(|h| &h.id));
        for h in &p.high_risk {
            out.push(format!(
                "    {:<width$}  wave {}: {}",
                h.id.to_string(),
                h.wave,
                h.reason
            ));
        }
    }
    out.push(format!(
        "  Base: {}",
        p.base.map_or("none".to_string(), |b| format!("v{b}"))
    ));
    if p.success_criteria.is_empty() {
        out.push("  Success criteria: none".to_string());
    } else {
        out.push("  Success criteria:".to_string());
        out.push(indent(&p.success_criteria, "    "));
    }
}

/// The plan header as the diff shows it. Checks, base and the success
/// criteria are in the preflight, so they aren't repeated here.
fn render_header(h: &PlanHeader, out: &mut Vec<String>) {
    out.push("Plan".to_string());
    out.push(format!("  Track: {}", h.track.as_deref().unwrap_or("none")));
    out.push(format!(
        "  Merge target: {}",
        h.merge_target.as_deref().unwrap_or("main")
    ));
    for (name, text) in [
        ("Goal", &h.goal),
        ("Constraints", &h.constraints),
        ("Non-goals", &h.non_goals),
    ] {
        if text.is_empty() {
            out.push(format!("  {name}: none"));
        } else {
            out.push(format!("  {name}:"));
            out.push(indent(text, "    "));
        }
    }
}

fn waves_heading(count: usize, waves: &[Wave]) -> String {
    let plural = if waves.len() == 1 { "" } else { "s" };
    format!("Items ({count}) in {} wave{plural}", waves.len())
}

/// The items grouped by wave; within a wave, by ID.
fn render_items(items: &[ItemSpec], waves: &[Wave], out: &mut Vec<String>) {
    out.push(waves_heading(items.len(), waves));
    let width = id_width(items.iter().map(|i| &i.id));
    for wave in waves {
        out.push(format!("  Wave {}", wave.wave));
        for id in &wave.items {
            if let Some(item) = items.iter().find(|i| &i.id == id) {
                render_item(item, width, out);
            }
        }
    }
}

fn render_item(item: &ItemSpec, width: usize, out: &mut Vec<String>) {
    out.push(format!(
        "    {}",
        title_line(&item.id, width, &item.title, item.summary.as_deref())
    ));
    let mut facts = vec![
        item.kind.as_str().to_string(),
        item.triage.as_str().to_string(),
        format!("checks: {}", list_or_none(&item.checks)),
        format!("depends: {}", ids_or_none(&item.depends)),
    ];
    if let Some(risk) = item.risk {
        facts.push(format!("risk: {}", risk.as_str()));
    }
    out.push(format!("    {:width$}  {}", "", facts.join(", ")));
}

fn render_problems(title: &str, problems: &[Problem], out: &mut Vec<String>) {
    out.push(format!("{title} ({})", problems.len()));
    for p in problems {
        out.push(format!("  line {}: {}: {}", p.line, p.code, p.message));
    }
}

/// The re-import's changes, one line per item, each naming its case.
fn render_diff(d: &PlanDiff, out: &mut Vec<String>) {
    out.push(format!(
        "Changes: v{} → v{} (base v{})",
        d.latest_version, d.version, d.base
    ));
    if d.header.is_empty() {
        out.push("  Plan header: unchanged".to_string());
    } else {
        out.push(format!("  Plan header: {} changed", d.header.join(", ")));
    }
    let width = id_width(d.items.iter().map(|c| &c.id));
    let label_width = d
        .items
        .iter()
        .map(|c| c.change.label().len())
        .max()
        .unwrap_or(0);
    for c in &d.items {
        let mut notes: Vec<String> = Vec::new();
        match c.change {
            Change::Added => {}
            Change::Restored => {
                if let Some(v) = c.withdrawn {
                    notes.push(format!(
                        "matches it as stored, so the v{v} revision of {} is dropped",
                        c.fields.join(", ")
                    ));
                }
            }
            Change::Updated => notes.push(c.fields.join(", ")),
            Change::PendingRevision => notes.push(format!(
                "{}, not overwritten; changes {}",
                c.state.as_str(),
                c.fields.join(", ")
            )),
            Change::Orphaned => notes.push(format!("{}, kept", c.state.as_str())),
            Change::RevisionWithdrawn => notes.push(format!(
                "{}; the file matches it as stored, so the v{} revision of {} is dropped",
                c.state.as_str(),
                c.withdrawn.unwrap_or_default(),
                c.fields.join(", ")
            )),
        }
        if c.restored {
            notes.push("restored".to_string());
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join("; "))
        };
        out.push(format!(
            "  {:<width$}  {:<label_width$}  {}{notes}",
            c.id.to_string(),
            c.change.label(),
            c.title
        ));
        if let Some(checks) = &c.checks {
            let mut parts: Vec<String> = Vec::new();
            if !checks.added.is_empty() {
                parts.push(format!("gains {}", checks.added.join(", ")));
            }
            if !checks.removed.is_empty() {
                parts.push(format!("loses {}", checks.removed.join(", ")));
            }
            out.push(format!(
                "  {:width$}  {:label_width$}  checks: {}; readiness changes for: {}",
                "",
                "",
                parts.join(", "),
                ids_or_none(&checks.affects)
            ));
        }
    }
    let plural = if d.unchanged == 1 { "" } else { "s" };
    out.push(format!("  Unchanged: {} item{plural}", d.unchanged));
}

fn render_new_ids(ids: &[NewId], applied: bool, out: &mut Vec<String>) {
    out.push(if applied {
        "New IDs:".to_string()
    } else {
        "New IDs (allocated on --apply):".to_string()
    });
    for n in ids {
        out.push(format!("  {} → {}", n.key, n.id));
    }
}

// -------------------------------------------------------------------- import

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Import(pub ImportReport);

impl Render for Import {
    fn render_text(&self) -> String {
        let r = &self.0;
        let id = r
            .plan
            .id
            .as_ref()
            .map_or("(no id)".to_string(), ToString::to_string);
        let mut out = vec![format!("{id}  {}", r.plan.title)];
        let reimport = r.latest_version.is_some();
        out.push(match (r.applied, r.version) {
            _ if r.unchanged => format!(
                "Unchanged: the file matches v{}. Nothing written.",
                r.latest_version.unwrap_or_default()
            ),
            (true, Some(v)) if reimport => format!("Re-imported as version {v}."),
            (true, Some(v)) => format!(
                "Imported as version {v}, status draft. Activate it with: shogen plan activate {id}"
            ),
            _ if !r.errors.is_empty() => {
                "Dry run: nothing written. Fix the errors below before --apply.".to_string()
            }
            _ if reimport => {
                "Dry run: nothing written. Re-run with --apply to re-import.".to_string()
            }
            _ => "Dry run: nothing written. Re-run with --apply to import.".to_string(),
        });
        let short: String = r.source.sha256.chars().take(12).collect();
        out.push(format!("Source: {} (sha256 {short})", r.source.path));
        out.push(String::new());
        render_header(&r.plan, &mut out);
        out.push(String::new());
        render_preflight(&r.preflight, &mut out);
        out.push(String::new());
        if let Some(diff) = &r.diff {
            render_diff(diff, &mut out);
            out.push(String::new());
        }
        if !r.new_ids.is_empty() {
            render_new_ids(&r.new_ids, r.applied, &mut out);
            out.push(String::new());
        }
        render_items(&r.items, &r.waves, &mut out);
        out.push(String::new());
        if r.errors.is_empty() {
            out.push("No errors.".to_string());
        } else {
            render_problems("Errors", &r.errors, &mut out);
        }
        if !r.warnings.is_empty() {
            render_problems("Warnings", &r.warnings, &mut out);
        }
        out.join("\n")
    }
}

// ------------------------------------------------------------------ activate

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Activate(pub Activated);

impl Render for Activate {
    fn render_text(&self) -> String {
        let mut out = Vec::new();
        render_preflight(&self.0.preflight, &mut out);
        out.push(String::new());
        out.push(format!("Activated {}.", self.0.id));
        out.join("\n")
    }
}

// ---------------------------------------------------------------------- list

#[derive(Debug, Serialize)]
pub struct List {
    pub plans: Vec<PlanSummary>,
}

fn version_text(v: Option<u32>) -> String {
    v.map_or("-".to_string(), |v| format!("v{v}"))
}

impl Render for List {
    fn render_text(&self) -> String {
        if self.plans.is_empty() {
            return "No plans.".to_string();
        }
        let width = id_width(self.plans.iter().map(|p| &p.id));
        self.plans
            .iter()
            .map(|p| {
                format!(
                    "{:<width$}  {:<17}  {:<3}  {}/{} accepted  {}",
                    p.id.to_string(),
                    p.progress.label(),
                    version_text(p.version),
                    p.accepted,
                    p.items,
                    p.title
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// ---------------------------------------------------------------------- show

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Show {
    pub detail: PlanDetail,
    /// For relative times in text.
    #[serde(skip)]
    pub now: Timestamp,
}

impl Render for Show {
    fn render_text(&self) -> String {
        let d = &self.detail;
        let p = &d.plan;
        let mut out = vec![format!("{}  {}", p.id, p.title)];
        out.push(format!(
            "Progress: {} ({} of {} items accepted, {} cancelled)",
            d.progress.label(),
            d.accepted,
            d.items,
            d.cancelled
        ));
        if let Some(v) = &d.latest_version {
            out.push(format!(
                "Version: v{}, imported {}",
                v.version,
                time::relative(&v.imported_at, self.now)
            ));
        }
        out.push(format!("Plan checks: {}", list_or_none(&p.checks)));
        out.push(format!("Item checks: {}", list_or_none(&p.item_checks)));
        out.push(format!(
            "Merge target: {}",
            p.merge_target.as_deref().unwrap_or("main")
        ));
        if let Some(track) = &p.track {
            out.push(format!("Track: {track}"));
        }
        for (name, text) in [
            ("Goal", &p.goal),
            ("Constraints", &p.constraints),
            ("Non-goals", &p.non_goals),
            ("Success criteria", &p.success_criteria),
        ] {
            if !text.is_empty() {
                out.push(String::new());
                out.push(format!("{name}:"));
                out.push(indent(text, "  "));
            }
        }
        out.push(String::new());
        out.push(waves_heading(d.rows.len(), &d.waves));
        let width = id_width(d.rows.iter().map(|r| &r.id));
        let label_width = d.rows.iter().map(|r| r.label.len()).max().unwrap_or(0);
        for wave in &d.waves {
            out.push(format!("  Wave {}", wave.wave));
            for row in wave
                .items
                .iter()
                .filter_map(|id| d.rows.iter().find(|r| &r.id == id))
            {
                let orphaned = row
                    .orphaned
                    .map_or(String::new(), |v| format!("  (orphaned in v{v})"));
                out.push(format!(
                    "    {:<width$}  {:<label_width$}  {}{orphaned}",
                    row.id.to_string(),
                    row.label,
                    match &row.summary {
                        Some(s) => format!("{} — {s}", row.title),
                        None => row.title.clone(),
                    }
                ));
            }
        }
        out.join("\n")
    }
}

// -------------------------------------------------------------------- report

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Report(pub PlanReport);

/// `check passed`, or `check waived: reason`.
fn check_line(c: &shogen::derive::checks::CheckOutcome) -> String {
    match &c.reason {
        Some(reason) => format!("{}: {} ({reason})", c.name, c.outcome.as_str()),
        None => format!("{}: {}", c.name, c.outcome.as_str()),
    }
}

fn labelled(label: &str, text: &Option<String>, out: &mut Vec<String>) {
    if let Some(text) = text {
        out.push(format!("      {label}:"));
        out.push(indent(text, "        "));
    }
}

impl Render for Report {
    fn render_text(&self) -> String {
        let r = &self.0;
        let p = &r.plan;
        let mut out = vec![format!("{}  {}", p.id, p.title)];
        out.push(format!(
            "Progress: {} ({} of {} items accepted, {} cancelled)",
            p.progress.label(),
            p.accepted,
            p.items,
            p.cancelled
        ));
        out.push(format!("Version: {}", version_text(p.version)));
        if p.checks.is_empty() {
            out.push("Plan checks: none".to_string());
        } else {
            out.push("Plan checks:".to_string());
            for c in &p.checks {
                out.push(format!("  {}", check_line(c)));
            }
        }
        if !p.success_criteria.is_empty() {
            out.push("Success criteria:".to_string());
            out.push(indent(&p.success_criteria, "  "));
        }

        if !r.high_risk.is_empty() {
            out.push(String::new());
            out.push("High risk".to_string());
            for h in &r.high_risk {
                out.push(format!("  {}  {} ({})", h.id, h.title, h.state.as_str()));
                out.push(format!("    Reason: {}", h.reason));
                match &h.verification {
                    Some(text) => {
                        out.push("    Verification:".to_string());
                        out.push(indent(text, "      "));
                    }
                    None => out.push("    Verification: none recorded".to_string()),
                }
            }
        }

        out.push(String::new());
        out.push(format!("Items ({})", r.items.len()));
        for item in &r.items {
            out.push(format!(
                "  {}  {} ({}{})",
                item.id,
                item.title,
                item.state.as_str(),
                if item.accepted { ", accepted" } else { "" }
            ));
            for c in &item.checks {
                out.push(format!("    check {}", check_line(c)));
            }
            match &item.handoff {
                None => out.push("    no handoff".to_string()),
                Some(h) => {
                    labelled("Deviations from spec", &h.deviations, &mut out);
                    labelled("Not done", &h.not_done, &mut out);
                    labelled("Follow-ups created", &h.follow_ups, &mut out);
                    labelled("Gotchas", &h.gotchas, &mut out);
                }
            }
        }

        if !r.open_notes.is_empty() {
            out.push(String::new());
            out.push(format!(
                "Open assumptions and gaps ({})",
                r.open_notes.len()
            ));
            for n in &r.open_notes {
                out.push(format!("  {} {} by {}:", n.item, n.kind.as_str(), n.author));
                out.push(indent(&n.body, "    "));
            }
        }

        if !r.overrides.is_empty() {
            out.push(String::new());
            out.push("Overrides and waivers".to_string());
            for o in &r.overrides {
                let what = match (o.kind, &o.target) {
                    (OverrideKind::Override, _) => "override".to_string(),
                    (OverrideKind::CheckWaiver, t) => {
                        format!("waived check {}", t.as_deref().unwrap_or("?"))
                    }
                    (OverrideKind::DepWaiver, t) => {
                        format!("waived upstream {}", t.as_deref().unwrap_or("?"))
                    }
                };
                out.push(format!("  {}  {what}: {}", o.item, o.reason));
            }
        }
        out.join("\n")
    }
}

// -------------------------------------------------------------------- export

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Export(pub PlanExport);

impl Render for Export {
    /// The Markdown itself, so `shogen plan export PLAN-1 > plan.md` works.
    fn render_text(&self) -> String {
        self.0.markdown.trim_end().to_string()
    }
}

// -------------------------------------------------------------------- format

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Format(pub FormatReference);

impl Render for Format {
    fn render_text(&self) -> String {
        let r = &self.0;
        let mut out = vec!["Plan format".to_string(), String::new()];
        out.push(r.structure.to_string());
        for (scope, heading) in [("plan", "Plan keys"), ("item", "Item keys")] {
            out.push(String::new());
            out.push(heading.to_string());
            for k in r.keys.iter().filter(|k| k.scope == scope) {
                out.push(String::new());
                let required = if k.required { " (required)" } else { "" };
                out.push(format!("  {}{required}", k.key));
                out.push(format!("    {}", k.description));
                out.push(format!("    Value: {}", k.value));
                if !k.allowed.is_empty() {
                    out.push(format!("    Allowed: {}", k.allowed.join(", ")));
                }
                out.push(format!("    Default: {}", k.default));
            }
        }
        if !r.later_keys.is_empty() {
            out.push(String::new());
            out.push("Not accepted yet (the importer rejects these today)".to_string());
            out.push(String::new());
            for k in &r.later_keys {
                out.push(format!("  {} (arrives with {})", k.key, k.arrives_with));
            }
        }
        out.push(String::new());
        out.push("Example plan (a complete file)".to_string());
        out.push(String::new());
        out.push(r.example.trim_end().to_string());
        out.join("\n")
    }
}
