# shogen

Local-first plan tracker, context-slice builder, and cross-harness relay layer for one operator running AI coding agents.

Shogen keeps plans, dependency graphs, readiness, notes, verification runs, and handoffs in a single local SQLite store (`~/.shogen/store.db`) instead of scattered Markdown files in your repositories. It opens no network connections, runs git read-only, and works across any coding-agent harness via plain text or `--json`.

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

> **Note for contributors:** Release builds default to `~/.shogen` (overridable with `SHOGEN_HOME`). Debug builds (`cargo run`) refuse to start unless `SHOGEN_HOME` is explicitly set, protecting `~/.shogen` during development (`.cargo/config.toml` sets `SHOGEN_HOME=.dev-home` automatically inside this repo).

## Quickstart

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

Start an agent session from a self-contained context slice (`prompt` bundles the spec, acceptance criteria, plan constraints, upstream handoffs, notes, and protocol):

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

Backlog items can also be claimed directly (`shogen claim T-<n>`) once their declared dependencies are accepted.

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
- `shogen show <ID>` — inspect an item's spec, readiness preconditions, upstream handoffs, and notes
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

## Harness Plugin & Skills

`plugins/shogen/` in the GitHub repository ships a portable harness driver bundle built on the open Agent Skills format:

- **`shogen-draft`** (`sgn draft`) — draft or revise a Shogen plan using `shogen plan format` and dry-run `shogen plan import`.
- **`shogen-start`** (`sgn start`) — pick up and execute the next ready task (or a specific `T-<n>`) with preflight checks, branching, claiming, verification, and handoff.
- **`shogen-dispatch`** (`sgn dispatch`) — dispatch a parallel batch of independent ready tasks to isolated worker subagents and cold reviewers while keeping context tight on `shogen prompt <id>` slices.
- **`shogen-review`** (`sgn review`) + **`agents/shogen-reviewer.md`** — run a clean-context, read-only code review in a fresh subagent and record findings with `shogen note`.
- **`shogen-merge`** (`sgn merge`) — merge a reviewed task branch onto its merge target with `--no-ff`, delete the branch, and finalize Shogen state.
- **`shogen-refine`** (`sgn refine`) — tidy the backlog on demand with agent-level edits (`shogen edit`, `shogen note`) and end on one short pull-forward and cancel decision list.
- **`rules/AGENTS.md`** — global project rule ("Shogen (every project)") and operator-attention / assumption guidelines.

### Agent-assisted install (any harness)

From a clone of this repository (or by pointing your agent at `plugins/shogen/`), prompt your coding agent:

> Install the Shogen harness plugin from `plugins/shogen/` in this repository into my agent harness configuration (copy or symlink the plugin bundle if supported, or install the `skills/shogen-*` directories, `agents/shogen-reviewer.md`, and `rules/AGENTS.md` into the appropriate global paths for this harness).

### Manual install (copy or symlink)

Replace `ln -s "$(pwd)/plugins/shogen..."` with `cp -R` if you prefer a static copy over a live symlink to your checkout.

#### Antigravity

Antigravity loads the entire bundle (`plugin.json`, `skills/`, `agents/`, and `rules/AGENTS.md`) as a single plugin:

```sh
mkdir -p ~/.gemini/config/plugins
ln -s "$(pwd)/plugins/shogen" ~/.gemini/config/plugins/shogen
```

#### Claude Code, Codex, OpenCode, and other Agent Skills harnesses

Install the individual skill folders into your harness's global skills directory (for example `~/.claude/skills/`, `~/.codex/skills/`, or `~/.config/opencode/skills/`):

```sh
SKILLS_DIR=~/.claude/skills  # or ~/.codex/skills, ~/.config/opencode/skills
mkdir -p "$SKILLS_DIR"
for s in shogen-draft shogen-start shogen-dispatch shogen-review shogen-merge shogen-refine; do
  ln -s "$(pwd)/plugins/shogen/skills/$s" "$SKILLS_DIR/$s"
done
```

Optionally install the reviewer agent and global rule:
- **Reviewer subagent:** copy or symlink `plugins/shogen/agents/shogen-reviewer.md` into your harness's agents directory (e.g. `~/.claude/agents/shogen-reviewer.md`).
- **Global rule:** append `plugins/shogen/rules/AGENTS.md` to your global instructions file (e.g. `~/.claude/CLAUDE.md` or `~/.codex/AGENTS.md`).

## License

MIT — see [LICENSE](LICENSE).
