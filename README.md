# shogen

> Execution memory and a dependency graph for AI coding agents.

Single-turn agent tasks work. Multi-session, parallel, and reviewed runs break down: git remembers *what* changed, not *why*—so downstream waves build on stale assumptions, reviewers flag deliberate trade-offs as bugs, and work that surfaces mid-plan either derails the run or gets lost in a scratch file. Harness checklists vanish when a session ends; multi-wave work needs a dependency graph and durable execution memory without repo clutter.

shogen keeps all of it in one local SQLite store (`~/.shogen/store.db`), exportable to plain Markdown on demand. The dependency graph tells you *when* a task can start; handoffs, checks, and typed notes tell the next session—and any reviewer—whether its assumptions still hold:

- **Agent-first UX.** Every command renders text and `--json` from the same typed result. Under `--json`, both results and structured errors (`code`, `message`, `details`) write to `stdout` so agents parse one stream (text errors go to `stderr`), paired with semantic exit codes (`0`–`5`) and `stdin` pipes (`-`) for multiline handoffs, notes, and reasons. Plan imports dry-run by default with wave preflight and diffs before `--apply`, bare `shogen` and `shogen plan format` self-describe the surface, and a one-line harness rule keeps base prompts lean.
- **Dependency-ordered waves.** Plans form a cycle-checked graph that derives readiness, wave boundaries, and graph-independent task sets (`--independent`) on read. Downstream tasks stay gated until every upstream task is accepted—all declared checks (`commit`, `merged`, clean-tree `verify` runs) passed or waived—then unlock automatically for serial or parallel dispatch.
- **Durable context across sessions.** Fresh sessions start from a scoped context slice (`shogen prompt <id>`: spec, direct upstream handoffs, typed notes, model tier, risk, and execution protocol) instead of replaying chat history. Because state lives in a local CLI rather than inside a single tool's session memory, plans can be paused, picked up, and resumed across any mix of Claude Code, Antigravity, Codex, OpenCode, or custom scripts. Alongside active plans, a flat backlog parks missed tasks, follow-ups, and out-of-scope findings with provenance (`--from`) so mid-run discoveries survive without derailing the active wave.
- **Evidence, not narrative.** Acting as a relay layer underneath your harness or orchestrator (`sgn dispatch`), shogen coordinates parallel workers across isolated Git worktrees while returning structured, deterministic evidence—not worker prose—to the orchestrator: verification runs, mandatory handoffs, and typed notes (`assumption`, `finding`, `gap`). Downstream waves and cold reviewers (`sgn review`) inspect that exact record to get the *why* alongside the git diff—using any model, in any harness with access to the shogen store.

Built for multi-session, multi-wave, or parallel coding runs. For a five-minute single-session edit, use your harness's built-in checklist. For team sprint boards, use an issue tracker.

## Install

Requires Rust 1.89+ (`edition = "2024"`).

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

Ensure `~/.cargo/bin` is on your `PATH`, then verify:

```sh
shogen --version
```

Attach a repository (or plain directory) with zero files written into it:

```sh
cd /path/to/your/repo
shogen init
```

### Sandbox access (`~/.shogen` only)

Sandboxed agents block writes outside the active repository by default. Grant read/write access **only** to `~/.shogen` (never your whole home directory)—or point `SHOGEN_HOME` at any dedicated directory your sandbox policy allows:

```sh
claude --add-dir ~/.shogen   # or /add-dir ~/.shogen, or permissions.additionalDirectories in ~/.claude/settings.json
agy --add-dir ~/.shogen      # Antigravity CLI
codex --add-dir ~/.shogen    # Codex CLI
```

## Authoring a Plan

`shogen plan format` prints the structure, keys, and example that `shogen plan import` accepts. Have your agent read it to draft a new plan or convert an existing Markdown spec:

- **With the plugin:** run `sgn draft <goal>` (or pass an existing plan to convert). The agent reads `shogen plan format`, drafts the file, and validates it with dry-run `shogen plan import <file>`.
- **Without the plugin:** tell your agent: *"Run `shogen plan format`, draft or convert this plan, and validate it with `shogen plan import <file>` until it passes."*

Review the wave preflight, then import and activate it:

```sh
shogen plan import --apply <file>
```

Once applied, the plan lives in `~/.shogen/store.db`—keep the source Markdown in git or delete it. To revise an active plan later, export it with `shogen plan export <PLAN-n>`, edit with `base: <version>` and `new-<n>` IDs, preview the diff with `shogen plan import <file>`, and `--apply`.

## Day-to-Day Workflow (Harness Plugin)

Most day-to-day work runs through the portable [harness plugin](https://github.com/sthunter/shogen/tree/main/plugins/shogen) in `plugins/shogen/`, using short `sgn` triggers from inside your coding harness while shogen tracks state underneath:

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
  OP-1  Cutover — deploy migration  (operator item ready)
In progress:
  T-5  Add token refresh  (claude-code-sonnet, claimed 18m ago, last event 3m ago)
Next:
  T-6  Wire refresh middleware
```

### Included skills, reviewer agent, and rule

| Trigger | Component | What it does |
| --- | --- | --- |
| `sgn draft` | `skills/shogen-draft` | Draft or revise a plan using `shogen plan format` and dry-run `shogen plan import` (never runs `--apply`). |
| `sgn start [T-<n>]` | `skills/shogen-start` | Run preflight checks, branch from the merge target, claim, execute from `shogen prompt`, verify, and commit with a structured handoff. |
| `sgn dispatch` | `skills/shogen-dispatch` | Dispatch a parallel batch of independent ready tasks to isolated worker subagents and cold reviewers while keeping orchestrator context thin. |
| `sgn review [T-<n>]` | `skills/shogen-review` + `shogen-reviewer` agent | Launch a fresh, read-only reviewer subagent against `shogen show <id>` and the git diff, recording structured findings via `shogen note`. |
| `sgn merge [T-<n>]` | `skills/shogen-merge` | Merge a reviewed task branch onto its merge target with `--no-ff`, delete the branch, mark done if needed, and report `shogen status` + `shogen next`. |
| `sgn refine` | `skills/shogen-refine` | Backfill `--type`/`--from`, tighten vague backlog items, and end on a short pull-forward / cancel decision list. |
| *(always on)* | `rules/AGENTS.md` | Global rule: check `shogen status`, settle routine choices with `assumption` notes, park side ideas in the backlog, and never run operator verbs unasked. |

### Installing the harness plugin

All methods below install in **user scope** so every shogen-tracked project gets the workflow with zero repo clutter.

#### Claude Code (skills + reviewer agent)

Install directly from GitHub with no clone required (defaults to `--scope user`):

```text
/plugin install shogen --marketplace sthunter/shogen
```

*(On older Claude Code releases, run `/plugin marketplace add sthunter/shogen` followed by `/plugin install shogen@shogen`—or run the same commands via `claude plugin` in your shell.)*

#### Codex, OpenCode, Cursor, Antigravity (skills), and other Agent Skills harnesses

Install all six skills into user scope directly from GitHub via the [Agent Skills](https://skills.sh) CLI (`-g` installs globally):

```sh
npx skills add sthunter/shogen -g
```

#### Antigravity (full bundle: skills + reviewer agent + global rule)

For skills only, `npx skills add sthunter/shogen -g` above works with no clone. To install the full Antigravity plugin bundle (`skills/`, `agents/shogen-reviewer.md`, and always-on `rules/AGENTS.md` as one user-scope unit), clone the repo and install the `plugins/shogen` subfolder:

```sh
git clone https://github.com/sthunter/shogen.git
agy plugin install ./shogen/plugins/shogen
```

*(Alternatively, symlink `plugins/shogen` into `~/.gemini/config/plugins/shogen`.)*

#### Global instruction hook (recommended outside Antigravity)

Add this one-line hook to your global instructions file (`~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md`, or `~/.config/opencode/AGENTS.md`) so every session automatically checks for a shogen project without bloating base prompts:

```markdown
Run `shogen status` first. If it reports no shogen project for this directory, ignore shogen.
```

*(Or ask your coding agent to append that line—or the fuller [`plugins/shogen/rules/AGENTS.md`](https://github.com/sthunter/shogen/blob/main/plugins/shogen/rules/AGENTS.md) covering planning assumptions, backlog capture, and operator-verb guardrails—to your global instructions file for you.)*

#### Manual / offline install (from a local clone)

From inside a clone of this repository, symlink (or `cp -R`) the skill folders into your harness's global skills directory:

```sh
SKILLS_DIR=~/.codex/skills  # or ~/.claude/skills, ~/.config/opencode/skills, ~/.agents/skills
mkdir -p "$SKILLS_DIR"
for s in shogen-draft shogen-start shogen-dispatch shogen-review shogen-merge shogen-refine; do
  ln -s "$(pwd)/plugins/shogen/skills/$s" "$SKILLS_DIR/$s"
done
```

- **Reviewer subagent:** Claude Code uses `plugins/shogen/claude/agents/shogen-reviewer.md` (`~/.claude/agents/shogen-reviewer.md`); Antigravity uses `plugins/shogen/agents/shogen-reviewer.md`.
- **Plain markdown procedures:** `harness/` (`plan.md`, `next.md`, `review.md`) holds harness-agnostic guides for any CLI-capable agent.

## Raw CLI Lifecycle

You can also drive shogen directly from any terminal, script, or custom orchestrator without the plugin:

```sh
# 1. Print the schema, dry-run validate a plan, then apply
shogen plan format
shogen plan import /tmp/feature-plan.md
shogen plan import --apply /tmp/feature-plan.md

# 2. Inspect ready waves and graph-independent peers for parallel fan-out
shogen status
shogen ready
shogen show T-1 --independent

# 3. Start an agent session from a scoped context slice
shogen prompt T-1
shogen claim T-1 --as claude-code-sonnet
shogen note T-1 --kind assumption "Kept existing retry window; changing it alters API contract"

# 4. Park missed tasks, follow-ups, or findings without derailing the active plan
shogen backlog add "Fix stale cache key in auth refresh" --from T-1 --type fix

# 5. Commit on your task branch, run declared verify commands at HEAD, then finish with a handoff
git add -A && git commit -m "T-1: ..."
shogen verify T-1
shogen done T-1 --handoff - < handoff.md

# 6. Review plan-wide outcomes, approve, or export a portable snapshot
shogen plan report PLAN-1
shogen approve PLAN-1
shogen export PLAN-1 --to docs/plan-1.md
```

*(In the `sgn` workflow above, implementers commit their handoff on the task branch and stop so `sgn review` runs cold before `sgn merge` lands the branch and runs `shogen done`.)*

## CLI Reference

Every command accepts `--json` (stdout) and `--project <NAME>`. Bare `shogen` prints a short usage summary; `shogen <command> --help` is the canonical flag reference.

### Setup & Store

| Command | Purpose |
| --- | --- |
| `shogen init [NAME]` | Create project and attach current git repo (or folder outside git) |
| `shogen project create <NAME>` | Create project without attaching a path |
| `shogen project add-repo [PATH] [--as LABEL]` | Attach git repo (resolved to main repo root) |
| `shogen project add-dir <PATH>` | Attach non-git directory |
| `shogen project list` | List projects |
| `shogen project show [NAME]` | Show project metadata, paths, and resolution source |
| `shogen backup` | Copy `store.db` to `backups/`, keeping newest `backup_retention` copies |

### Plans & Snapshots

| Command | Purpose |
| --- | --- |
| `shogen plan format` | Print full plan schema, allowed keys, defaults, and example |
| `shogen plan import <FILE> [--apply]` | Validate plan and print wave preflight/diff; `--apply` writes |
| `shogen plan list` | List plans with progress |
| `shogen plan show <PLAN-n>` | Show header, version, progress, waves, and items |
| `shogen plan export <PLAN-n>` | Print round-trippable plan Markdown to stdout |
| `shogen plan report <PLAN-n>` | Print one-page approval report (outcomes, overrides, findings, gaps) |
| `shogen export <ID\|PLAN-n> --to <PATH>` | Write item or plan Markdown snapshot to `<PATH>` |

### Inspection & Dispatch

| Command | Purpose |
| --- | --- |
| `shogen status` | Derived columns, operator blockers, in-progress work, next task |
| `shogen next` | Pick next ready plan task and explain why |
| `shogen ready [--plan PLAN-n]` | List ready items in `next` order |
| `shogen list [--state S] [--plan P] [--track T] [--type K] [--model M]` | Filter items across the project |
| `shogen show <ID> [--raw \| --independent]` | Context slice (upstream handoffs, notes, readiness), raw record, or independent peers |
| `shogen prompt <ID>` | Context slice plus execution protocol |
| `shogen backlog [--type TEXT]` | List open standalone backlog items |
| `shogen backlog add <TITLE> [OPTIONS]` | Park standalone task (`--from`, `--type`, `--summary`, `--spec`, `--criteria`, `--depends`, `--model`, `--checks`, `--kind`) |

### Execution & Memory

| Command | Purpose |
| --- | --- |
| `shogen claim <ID> [--as ACTOR]` | Claim a ready item |
| `shogen note <ID> [--kind K] <TEXT\|->` | Attach `progress`, `finding`, `gap`, or `assumption` note |
| `shogen verify <ID>` | Run declared `verify` commands at `HEAD` and record pass/fail evidence |
| `shogen done <ID> --handoff <TEXT\|->` | Mark done with handoff (`--handoff-file`; refuses dirty tree unless `--allow-dirty --reason`) |
| `shogen release <ID> --handoff <TEXT\|->` | Release in-progress item back to `open` with partial handoff |
| `shogen edit <ID> [FLAGS]` | Edit standalone items (plan items change via plan re-import) |
| `shogen cancel <ID>... [--reason TEXT]` | Cancel item(s) (`--reason` required once started or in an active plan) |

### Operator Overrides

Refused when a session identifies itself with `--as` or `SHOGEN_SESSION` as a non-operator (the default actor is `operator`):

| Command | Purpose |
| --- | --- |
| `shogen approve <PLAN-n>` | Approve plan once every item is accepted |
| `shogen reopen <ID> --reason <TEXT\|->` | Return done item to `open`; reason surfaces first to next session |
| `shogen close <ID> --reason <TEXT\|->` | Mark done when work happened elsewhere (waives remaining checks) |
| `shogen waive <ID> (--check NAME \| --dep ID) --reason <TEXT\|->` | Waive a check or proceed without an upstream |

## Data Model

- **IDs:** Project-scoped `T-<n>` (task), `OP-<n>` (operator-only), `PLAN-<n>` (plan).
- **Relationships:** `depends` links bare item IDs (`T-3`, `OP-1`) and rejects self-edges and cycles; `from` records provenance on backlog items without affecting readiness.
- **Model classes (`model`):** `lightweight` · `standard` · `advanced` · `frontier`
- **Note kinds (`note --kind`):** `progress` (default) · `finding` · `gap` · `assumption`
- **Risk (`risk`):** `normal` (default) · `high` (requires `risk_reason`)

### Derived Board Columns

Computed on read from current state:

| JSON Column | Label | Meaning |
| --- | --- | --- |
| `awaiting_upstream` | `Upcoming` | Open plan item waiting on upstream acceptance |
| `ready` | `Ready` | Open plan item with all preconditions met |
| `in_progress` | `In progress` | Claimed |
| `blocked` | `Blocked` | Open plan item with a broken precondition (e.g. cancelled upstream) |
| `awaiting_checks` | `Checking` | Done; at least one check pending, none failed |
| `check_failed` | `Check failed` | Done; at least one check failed |
| `accepted` | `Accepted` | Done; every check passed or waived |

Open items outside any plan live in **Backlog**. Cancelled items are hidden by default.

### Checks

| Check | Scope | Pass Condition |
| --- | --- | --- |
| `commit` | Item (repo default) | Done record references a valid commit |
| `merged` | Item | Done commit is reachable from `merge_target` (default `main`) |
| `verify` | Item (auto-added when `verify:` is declared) | Every declared command's latest `shogen verify` run at the `done` HEAD on a clean tree exited `0` (10m per-command timeout) |
| `operator` | Plan (default `[operator]`) | Operator ran `shogen approve <PLAN-n>` after all items reached `accepted` |

## Plan Format

One Markdown file with YAML metadata blocks. Run `shogen plan format` for the live schema, keys, and defaults:

````markdown
# Export: write a plan back to Markdown

```yaml
id: PLAN-1
track: core
merge_target: main
item_checks: [commit, merged]
```

## Goal

Export any stored plan as Markdown that re-imports without diffs.

## Constraints

- Never write outside `SHOGEN_HOME` unless `--to` is passed.

### T-1: Serialize plan header and items

```yaml
id: T-1
summary: "Print a plan as round-trippable Markdown"
model: standard
risk: high
risk_reason: "Lossy export silently drops fields on re-import"
verify: ["cargo test plan_export"]
```

Implement `shogen plan export <PLAN-n>`. Preserve specs and acceptance criteria verbatim.

#### Acceptance criteria

- Exporting and re-importing produces zero diff changes.
- Default-valued keys are omitted.

### T-2: Add snapshot file export

```yaml
id: T-2
summary: "Write item or plan snapshots via shogen export --to"
model: lightweight
depends: [T-1]
```

Implement `shogen export <id|PLAN-n> --to <path>`.
````

**Revisions:** Export with `shogen plan export PLAN-1`, keep existing IDs, add `base: <version>` to the plan header, use `new-<n>` for added items, and preview the diff with `shogen plan import <file>` before passing `--apply`.

## Storage & Configuration

All state lives under `~/.shogen` (mode `0700`, overridable via `SHOGEN_HOME`):

```text
~/.shogen/
  store.db        # Single local SQLite database (WAL mode)
  backups/        # Snapshots created by `shogen backup`
  config.toml     # Optional hand-edited config (shogen never writes it)
```

Optional `~/.shogen/config.toml`:

```toml
default_project = "my-app"
backup_retention = 10
```

| Env Variable | Effect |
| --- | --- |
| `SHOGEN_HOME` | Override store directory (default: `~/.shogen`) |
| `SHOGEN_PROJECT` | Override active project |
| `SHOGEN_SESSION` | Default `--as` actor identity (fallback: `operator`) |
| `COLUMNS` | Text listing width (default: `80`) |

**Project resolution:** `--project` → `SHOGEN_PROJECT` → registered repo or directory containing `cwd` (longest match; Git worktrees resolve through their main repo) → `default_project` in `config.toml`.

**Sandboxed agents:** shogen reads and writes only inside `~/.shogen` (`store.db`, `-wal`, `-shm`, and `backups/`), never the rest of `$HOME`—see [Sandbox access](#sandbox-access-shogen-only).

## Machine Contract

- Text and `--json` render from the same typed result.
- Times are RFC 3339 UTC with milliseconds in storage and JSON; relative (`3h ago`) in text.
- Under `--json`, errors write to **stdout** (text errors go to stderr) with stable codes:

```json
{
  "error": {
    "code": "not_ready",
    "message": "T-2 is not ready: T-1 not done (open)",
    "details": {
      "id": "T-2",
      "reasons": ["T-1 not done (open)"]
    }
  }
}
```

| Exit Code | Category | Meaning |
| --- | --- | --- |
| `0` | Ok | Command succeeded |
| `1` | Internal | I/O error, database failure, or unexpected error |
| `2` | Usage | Invalid CLI arguments or malformed reference |
| `3` | Not found | Project, plan, or item does not exist |
| `4` | Refused | Valid request refused by state or role (not ready, already claimed, dirty worktree, operator-only) |
| `5` | Validation | Failed validation (plan errors, dependency cycle, failed `verify` commands) |

## Guarantees

- **Zero repo writes.** Nothing writes to your working tree unless you explicitly run `shogen export --to <path>`.
- **Read-only Git.** Only `git rev-parse`, `status --porcelain`, `diff`, and `log`. No hooks, commits, or branch mutations.
- **No network, no daemon.** Single Rust binary with bundled SQLite. Zero sockets, zero background processes.
- **No shell execution.** `git` and `shogen verify` execute directly via argv lists—never through a shell string.

## Feedback

Shogen is shared as-is. Bug reports and questions are welcome via GitHub Issues, but I'm not accepting pull requests—feel free to fork it if you want to take it in another direction.

## License

MIT — see [LICENSE](https://github.com/sthunter/shogen/blob/main/LICENSE).
