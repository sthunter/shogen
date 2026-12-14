# shogen

Deterministic state, context-slice builder, and cross-harness relay layer for one operator running AI coding agents.

Shogen stores plans, dependency graphs, readiness, notes, verification runs, and handoffs in one local SQLite database (`~/.shogen/store.db`) instead of scattered Markdown files in your repositories. One fast Rust CLI, zero network calls, read-only git, plain text or `--json` everywhere.

## Why Shogen

- **Carry plans and backlog across harnesses.** Start a plan in Claude Code, pick up a task in Antigravity, review in Codex, or query from OpenCode—every harness reads and writes the same `~/.shogen/store.db` with zero plan or todo Markdown clutter in your repos.
- **Implement in one harness, review in another.** Run a cold, read-only `shogen-reviewer` pass in a separate session or model with zero implementation chat bias; structured findings and clean verdicts are recorded directly on the item via `shogen note`.
- **Run orchestrators on thin context and fan out in waves.** An orchestrator queries `shogen ready --json` and `shogen show <id> --independent --json` (or runs `sgn dispatch`) to fan out independent wave tasks across isolated subagent workers in parallel. Workers start from a bounded `shogen prompt <id>` slice and write results back to Shogen instead of bloating the orchestrator's context window with full specs, diffs, or prose summaries.
- **Capture decisions, deviations, and handoffs out of chat transcripts.** Agents record routine judgment calls as `assumption` notes, log `finding` and `gap` notes as they go, and leave structured handoffs (including explicit `Deviations from spec`) on `done` or `release`—rolling up into one `shogen plan report` for end-of-plan operator review.
- **Deterministic checks, local-only.** Built-in `commit`, `merged`, and verified-at-`HEAD` (`shogen verify`) checks derive readiness and acceptance from real repo state—no background daemon, no cloud sync, no network sockets, and read-only git.

## Install

Requires Rust 1.85 or newer (`edition = "2024"`).

From crates.io:

```sh
cargo install shogen
```

From a local checkout:

```sh
git clone https://github.com/sthunter/shogen.git
cd shogen
cargo install --path . --locked
```

Ensure Cargo's bin directory (`~/.cargo/bin`) is on your `PATH`, then verify:

```sh
shogen --version
```

## Day-to-Day Workflow (Harness Plugin)

Most day-to-day work runs through the portable [Agent Skills](https://github.com/sthunter/shogen/tree/main/plugins/shogen) bundle in `plugins/shogen/`, using short `sgn` triggers from inside your coding harness while Shogen enforces state underneath:

```text
# 1. Draft or revise a plan (dry-run validated with `shogen plan import`)
sgn draft

# 2. Operator imports and activates the plan in one step
shogen plan import --apply /tmp/shogen-plans/auth-refresh.md

# 3. Execute one ready task serially, or fan out an independent wave in parallel
sgn start              # or: sgn start T-5 / sgn dispatch

# 4. Run a cold, read-only review (optionally in another harness or model)
sgn review T-5

# 5. Merge the reviewed branch onto target with --no-ff and mark T-5 done
sgn merge T-5

# 6. Tidy standalone backlog items into one short pull-forward / cancel list
sgn refine
```

At any point, `shogen status` gives one deterministic view across every harness and worktree:

```text
$ shogen status
Project: my-app
Upcoming 2 · Ready 2 · In progress 1 · Blocked 0 · Checking 0 · Check failed 0 · Accepted 4 · Backlog 3
Needs you:
  OP-1    Cutover — deploy migration  (operator item ready)
In progress:
  T-5  Add token refresh  (claude-code-sonnet, claimed 18m ago, last event 3m ago)
Next:
  T-6  Wire refresh middleware
```

### Included skills, agent, and rule

| Trigger | Component | What it does |
| --- | --- | --- |
| `sgn draft` | `skills/shogen-draft` | Draft or revise a plan using `shogen plan format` and dry-run `shogen plan import` (never runs `--apply`). |
| `sgn start [T-<n>]` | `skills/shogen-start` | Run preflight checks, branch from the merge target, claim, execute from `shogen prompt`, verify, and commit with a structured handoff. |
| `sgn dispatch` | `skills/shogen-dispatch` | Dispatch a parallel batch of independent ready tasks to isolated worker subagents and cold reviewers while keeping context on `shogen prompt` slices. |
| `sgn review [T-<n>]` | `skills/shogen-review` + `agents/shogen-reviewer.md` | Launch a fresh, read-only reviewer subagent against `shogen show <id>` and the git diff, recording structured findings with `shogen note`. |
| `sgn merge [T-<n>]` | `skills/shogen-merge` | Merge a reviewed task branch onto its merge target with `--no-ff`, delete the branch, mark done if needed, and report `shogen status` + `shogen next`. |
| `sgn refine` | `skills/shogen-refine` | Backfill `--type`/`--from`, tighten vague backlog items via `shogen edit`/`shogen note`, and end on a short pull-forward / cancel decision list. |
| *(always on)* | `rules/AGENTS.md` | Global "Shogen (every project)" rule: check `shogen status`, settle routine decisions with `assumption` notes, capture side ideas in the backlog, and never run operator verbs unasked. |

### Installing the harness plugin

#### Agent-assisted install (any harness)

From a clone of this repository (or by pointing your agent at `plugins/shogen/`), prompt your coding agent:

> Install the Shogen harness plugin from `plugins/shogen/` in this repository into my agent harness configuration (copy or symlink the plugin bundle if supported, or install the `skills/shogen-*` directories, `agents/shogen-reviewer.md`, and `rules/AGENTS.md` into the appropriate global paths for this harness).

#### Manual install (copy or symlink)

Replace `ln -s "$(pwd)/plugins/shogen..."` with `cp -R` if you prefer a static copy over a live symlink to your checkout.

**Antigravity** loads the entire bundle (`plugin.json`, `skills/`, `agents/`, and `rules/AGENTS.md`) as a single plugin:

```sh
mkdir -p ~/.gemini/config/plugins
ln -s "$(pwd)/plugins/shogen" ~/.gemini/config/plugins/shogen
```

**Claude Code, Codex, OpenCode, and other Agent Skills harnesses** install each skill folder into your global skills directory:

```sh
SKILLS_DIR=~/.claude/skills  # or ~/.codex/skills, ~/.config/opencode/skills
mkdir -p "$SKILLS_DIR"
for s in shogen-draft shogen-start shogen-dispatch shogen-review shogen-merge shogen-refine; do
  ln -s "$(pwd)/plugins/shogen/skills/$s" "$SKILLS_DIR/$s"
done
```

Optionally install the reviewer subagent and global rule:
- **Reviewer subagent:** copy or symlink `plugins/shogen/agents/shogen-reviewer.md` into your harness's agents directory (e.g. `~/.claude/agents/shogen-reviewer.md`).
- **Global rule:** append `plugins/shogen/rules/AGENTS.md` to your global instructions file (e.g. `~/.claude/CLAUDE.md` or `~/.codex/AGENTS.md`).

## Raw CLI Quickstart

You can also drive Shogen directly from any terminal, script, or custom orchestrator without the plugin.

### 1. Initialize a project

Inside a git repository (or any working directory):

```sh
shogen init
```

This creates a project named after the repo/folder and attaches the directory so future `shogen` commands resolve it automatically (including from git worktrees).

### 2. Import a plan

Inspect the Markdown/YAML plan format and a complete example:

```sh
shogen plan format
```

Validate a plan file with a dry run, then apply it (plans activate directly on `--apply`):

```sh
shogen plan import /path/to/plan.md
shogen plan import --apply /path/to/plan.md
```

### 3. Execute work

Check project status, wave-ordered ready items, and the next task to pick up:

```sh
shogen status
shogen ready
shogen next
```

Start an agent session from a self-contained context slice:

```sh
shogen prompt T-1
shogen claim T-1 --as <harness>-<model>
shogen note T-1 --kind finding "Observed X while implementing Y"
```

After committing on your task branch, run declared verification commands at `HEAD` and finish with a handoff (or `release` if stopping partway):

```sh
shogen verify T-1
shogen done T-1 --handoff - <<'EOF'
## Summary
...
EOF
```

### 4. Capture standalone backlog items

Active plans drive `ready` and `next` in dependency-wave order. Standalone ideas, bugs, chores, and spikes live in the backlog with optional free-text `--type` tags:

```sh
shogen backlog add "Investigate cold-start time" --type spike --from T-1
shogen backlog
shogen backlog --type spike
```

Backlog items can be claimed directly (`shogen claim T-<n>`) once their declared dependencies are accepted.

## CLI Reference

Every command supports `--json` for machine-readable output and `--project <NAME>` to override directory/`SHOGEN_PROJECT` resolution. Run `shogen <command> --help` for full flags.

### Projects
- `shogen init [NAME]` — create a project and attach the current git repo or directory
- `shogen project create | add-repo | add-dir | list | show` — manage projects and attached paths

### Plans
- `shogen plan format` — print the plan Markdown/YAML schema and an example
- `shogen plan import [--apply] <FILE>` — dry-run or apply (and activate) a plan or plan revision
- `shogen plan list` — list plans with progress counts
- `shogen plan show <PLAN-n>` — show a plan's header, version, waves, and items
- `shogen plan export <PLAN-n>` — export a plan as re-importable Markdown
- `shogen plan report <PLAN-n>` — single-page review report for approving or revising a plan

### Execution & Context
- `shogen status` — project overview: column counts, items needing operator attention, in-progress work, and next up
- `shogen ready [--plan <PLAN-n>]` — ready plan items in wave-first execution order
- `shogen next` — pick the single next ready task and explain why
- `shogen show <ID>` — inspect an item's spec, readiness preconditions, upstream handoffs, and notes (`--raw`, `--independent`)
- `shogen prompt <ID>` — print the full agent session prompt (context slice + protocol)
- `shogen claim <ID>` — claim a ready item (enforces dependencies for both plan and standalone items)
- `shogen note <ID> [--kind progress|finding|gap|assumption] <TEXT|->` — record a note
- `shogen verify <ID>` — run declared verification commands at `HEAD` and record results
- `shogen done <ID> --handoff <TEXT|->` — mark an in-progress item done with a handoff
- `shogen release <ID> --handoff <TEXT|->` — return an in-progress item to `open` with a handoff

### Backlog & Queries
- `shogen backlog [--type <TEXT>]` — list open standalone items, optionally filtered by type
- `shogen backlog add <TITLE> [--type <TEXT>] [--from <ID>] [--depends <REF>]` — add a standalone task or operator item
- `shogen list` — list items with filters
- `shogen edit <ID>` — update a standalone item's fields
- `shogen cancel <ID>...` — cancel one or more items
- `shogen export <ID|PLAN-n> --to <PATH>` — write a Markdown snapshot of an item or plan

### Operator & Store
- `shogen approve <PLAN-n>` — record operator approval of a finished plan
- `shogen reopen <ID> --reason <TEXT|->` — return a done item to `open` with a reason
- `shogen close <ID> --reason <TEXT|->` — mark an item done when the work happened elsewhere
- `shogen waive <ID> (--check <NAME> | --dep <ID>) --reason <TEXT|->` — waive a check or upstream dependency on an item
- `shogen backup` — copy the SQLite store into `backups/` (retaining `backup_retention` copies)

## Storage & Configuration

- **Store location:** `~/.shogen/store.db` (override with `SHOGEN_HOME`). Shogen never writes into your repositories except when explicitly asked via `shogen export --to <PATH>`.
- **Environment variables:**
  - `SHOGEN_HOME` — directory for `store.db`, `backups/`, and `config.toml`
  - `SHOGEN_PROJECT` — default project name (overridden by `--project`)
  - `SHOGEN_SESSION` — default `--as <ACTOR>` identity when not passed on the CLI
- **Optional config (`~/.shogen/config.toml`):**

```toml
default_project = "my-project"
backup_retention = 10
```

> **Note for contributors:** Release builds default to `~/.shogen` (overridable with `SHOGEN_HOME`). Debug builds (`cargo run`) refuse to start unless `SHOGEN_HOME` is explicitly set, protecting `~/.shogen` during development (`.cargo/config.toml` sets `SHOGEN_HOME=.dev-home` automatically inside this repo).

## License

MIT — see [LICENSE](https://github.com/sthunter/shogen/blob/main/LICENSE).
