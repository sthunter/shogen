# shogen

**Run coding plans across AI agents without losing the thread.**

Coding agents are good at one task in one session. Give them a project that takes ten, and someone has to be the project manager: briefing each session, tracking what's finished, and checking whether "all tests pass" is true. Hand that job to a lead agent and its context fills up until details get lost.

shogen is a local CLI that keeps the plan outside any one agent's context. It tracks which tasks are ready, briefs each agent, and records what was done, why, and whether it passed.

- **Keep your lead agent focused.** It hands out task IDs, not walls of context. Workers pull their own brief from shogen and write their results back. To keep a long run moving, the lead just needs to know what passed, what's blocked, and what's ready next.
- **Step away during long runs.** Approve a multi-stage run once, and your lead agent can build, review, and merge its way through the plan. It stops for failed checks, blocking review findings, merge conflicts, or any checkpoint you've reserved for yourself.
- **Check the work, not the claim.** shogen runs each task's test commands and records the result against the commit. A fresh agent can review the code without the worker's chat history. Dependent tasks stay locked until the declared checks pass or you waive them.
- **Start fresh without starting over.** If a session dies or you switch tools, the next one picks up the plan, with the spec, earlier handoffs, and notes it needs to continue. Build in Claude Code, review in Codex, finish in Antigravity.

**Run it from your coding agent.** With the [plugin installed](#installing-the-harness-plugin), type these inside Claude Code, Codex, or another supported harness. They're prompts for your agent, not shell commands.

```text
sgn draft       # turn a goal into a plan
sgn dispatch    # run ready tasks in parallel, each reviewed by a fresh agent
sgn merge T-5   # land a reviewed task yourself (approved long runs do this for you)
```

Prefer one session at a time? `sgn start` works through the same plan task by task. See the [full workflow](#day-to-day-workflow-harness-plugin).

At any point, `shogen status` shows what's done, what's running, and what needs you:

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

One Rust binary and one SQLite file. No server, no account, and no tracking files in your repo.

**Use it when** work spans several tasks, sessions, or agents. It adds a few steps per task, so for a quick edit, your agent's built-in checklist is enough.

## Install

On macOS or Linux, install a prebuilt binary to `~/.local/bin` (no Rust needed):

```sh
curl -fsSL https://install.shogen.sh | sh
```

Run it again to update. Set `SHOGEN_VERSION` (a release tag, e.g. `v0.2.0`) to install a specific release, or `SHOGEN_INSTALL_DIR` to install somewhere else:

```sh
curl -fsSL https://install.shogen.sh | SHOGEN_VERSION=v0.2.0 SHOGEN_INSTALL_DIR=~/bin sh
```

To build from source instead (Rust 1.89+), install from crates.io:

```sh
cargo install shogen
```

Or from a local checkout:

```sh
git clone https://github.com/sthunter/shogen.git
cd shogen
cargo install --path . --locked
```

Ensure the install folder is on your `PATH` (`~/.local/bin` for the install script, `~/.cargo/bin` for `cargo install`), then verify:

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

# 3. Run ready tasks in parallel, each in its own worker with a cold review
sgn dispatch           # or a single task: sgn start T-5

# 4. After sgn start, run a cold review (optionally in another harness or model)
sgn review T-5

# 5. If review finds blocking issues, fix, re-verify, and re-review
sgn fix T-5

# 6. Merge the reviewed branch onto target with --no-ff and finish T-5
sgn merge T-5

# 7. Tidy standalone backlog items into one short pull-forward / cancel list
sgn refine
```

### Included skills, reviewer agent, and rule

| Trigger | Component | What it does |
| --- | --- | --- |
| `sgn draft` | `skills/shogen-draft` | Draft or revise a plan using `shogen plan format` and dry-run `shogen plan import` (never runs `--apply`). |
| `sgn start [T-<n>]` | `skills/shogen-start` | Run preflight checks, branch from the merge target, claim, execute from `shogen prompt`, commit with a structured handoff, and verify at HEAD—holding `shogen done` until after cold review. |
| `sgn dispatch` | `skills/shogen-dispatch` | Run independent ready tasks in isolated workers, each followed by a cold review. Stops before merging unless you authorize a multi-wave run, which runs up to 2 fix rounds on normal-risk blocking findings, merges clean waves, and stops when something needs you. Never pushes. |
| `sgn review [T-<n>]` | `skills/shogen-review` + `shogen-reviewer` agent | Launch a fresh, read-only reviewer subagent against `shogen show <id>` and the git diff, recording structured findings via `shogen note`. |
| `sgn fix [T-<n>]` | `skills/shogen-fix` | Fix blocking review findings on an in-progress task branch, re-verify at HEAD, commit an updated handoff, and request targeted re-review (`since=<pre-fix-sha>`). |
| `sgn merge [T-<n>]` | `skills/shogen-merge` | Merge a reviewed task branch onto its merge target with `--no-ff`, marking done at the branch tip if still `in_progress`, deleting the branch, and reporting `shogen status` + `shogen next`. |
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

Install all seven skills into user scope directly from GitHub via the [Agent Skills](https://skills.sh) CLI (`-g` installs globally):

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
for s in shogen-draft shogen-start shogen-dispatch shogen-review shogen-fix shogen-merge shogen-refine; do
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

*(In the `sgn` workflow above, `sgn start` and `sgn fix` keep the item `in_progress` through `sgn review`. Once review passes—or only unfixed minor findings remain on a normal-risk item—`shogen done` runs at the verified branch tip before `sgn merge` lands the branch with `--no-ff`: via the idle worker in `sgn dispatch`, or by `sgn merge` itself in solo `sgn start` / `sgn fix` flows.)*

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
- `-` reads handoffs, notes, and reasons from stdin.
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
