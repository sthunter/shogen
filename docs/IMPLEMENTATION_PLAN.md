# Shogen Stage 1: bootstrap and agent loop

```yaml
id: PLAN-1
track: core
```

> **How to read this document.** It is both a human-readable plan and the first file Shogen will import (`shogen plan import`). The importer reads the title, the plan metadata block above, the `Goal`, `Constraints`, `Non-goals` and `Success criteria` sections, and every `### <ID>: <Title>` heading followed by a `yaml` block. Everything else, including this note, the revision log and the reference sections at the end, is commentary the importer ignores.
>
> Design references: `docs/SCOPE.md` is the charter (scope v4.4) and `docs/DESIGN.md` holds the design notes. Section numbers like (5.5) and design 8 refer to the design notes, which keep the scope's old numbering; section numbers 1 to 3, 6, 7 and 9 and the success measures refer to the charter. Where either differs from this plan, this plan wins for implementation.
>
> Status: 2026-11-28, revision 8. (Document revisions predate the store. When OP-1 imports this file it becomes store version v1.)

## Revision log

**Revision 8 (2026-11-28).** Tightening pass after WP-22 and before T-4, addressing spec gaps and simplifying the item model:

- **Two item kinds: `task` (`T-n`) and `operator` (`OP-n`).** Collapses `work_package` (`WP-n`) and `todo` (`T-n`) into `task` (`T-n`), with `operator` items taking `OP-n`. Every kind now maps 1:1 to a prefix, and CLI/YAML/DB/JSON share the exact same strings (`task`, `operator`). Standalone tasks created with `shogen add` use the same machinery as planned tasks (readiness, checks, parallel runs), differing only by plan ownership and editability. In this file, `WP-1..WP-26` become `T-1..T-26`, `T-1`/`T-3`/`T-4` become `OP-1`/`OP-2`/`OP-3`, and `T-2` (TUI spike) becomes `T-27`. The four already-landed bootstrap items (`T-1`, `T-2`, `T-3`, `T-22`) appear in git history as `Merge WP-1:`..`Merge WP-22:`; a pre-T-4 pass carries the `task`/`operator` change into them.
- **No `--plan` on `add`:** enforces "the plan owns its items" without hybrids. Plan items come only from `plan import` (immutable via `edit`); `shogen add` creates standalone tasks (editable via `edit`, and they can still `--depends` on plan items).
- **Cut `shaping` from `triage`:** just `ready` and `backlog` (`shaping` had no behavioral difference from `backlog`).
- **One `cancel` verb (`T-5`, `T-9`):** `cancel <id>... [--reason]` replaces `triage ... cancelled` and `close --cancel`. `triage <id>... (ready|backlog)` only mutates `triage`, and `close <id> --reason` means only "done elsewhere, waive remaining checks" (no `--done|--cancel` flags).
- **Split `show` from `prompt` (`T-7`):** `show <id>` renders sections 1–7 (pure context for humans and mid-session agents, without protocol boilerplate); `prompt <id>` adds the preamble and section 8 (generated protocol + handoff template), and `claim` snapshots `prompt`.
- **Derived plan completion (T-4, Schema v1):** stored `plans.status` is `draft | active` only (drop `completed`); `awaiting approval` and `complete` are purely derived on read, matching item `accepted` so check-less plans and `reopen` never go stale.
- **T-4 snapshot & check registry:** snapshot events carry monotonic `events.id` (for causal checks in T-9); `load_snapshot` stays lean (skipping heavy event payloads like T-7 slice text or T-25 verify output); each registered check declares its target scope (`item` or `plan`) so T-6 validates `check_plan_only` directly from the registry.
- **T-5 handoffs:** required when a non-`operator` actor runs `done` or `release` on a `task`; optional for `operator` items and when `operator` runs `done`/`close`.
- **T-8 gains `plan export` (stdout):** renders the current plan from structured store tables as valid re-importable Markdown with allocated IDs and `base: <v>` so cutover's `git rm docs/IMPLEMENTATION_PLAN.md` never strands the edit-and-reimport loop. T-13 stays in backlog for `--to <path>` file/single-item export (PR bodies, ADRs, references).
- **T-9, T-10, T-11, T-17, T-25, OP-3 fixes:** T-9's `operator` plan check compares `events.id` rather than wall-clock timestamps; T-10 makes `waive` `operator_only` right away; T-11 tracks initial `base_head` alongside per-session `claim_head` so release+reclaim and remediation keep the full diff; T-17 stores `REV-n` in its own `reviews` table and requires re-reviewer agreement or operator escalation for `won't-fix` on blocking findings; T-25 kills process groups on timeout and handles non-repo projects; OP-3 checks streaming output flags and denied-tool behavior in headless mode.

**Revision 7 (2026-11-27).** An editorial pass against the core use case: deterministic, plan-driven orchestration that the operator or an agent can run, with parallel scopes, durable context and handoffs backed by evidence (charter v4.4). WP-1 to WP-3 are done; WP-22 carries every change to them, and every other changed package is unstarted.

- **Evidence:** new WP-25 adds the `verify` item key and the `verify` check. Shogen runs the declared commands and records the results, and `plan report` sets them next to the handoff's claims (ideas I-3).
- **The plan owns its items:** `edit` refuses items that came from a plan; changes go through the plan and a re-import. `locally_edited` and WP-8's conflict case are gone (WP-22, WP-8).
- **Code review is a check only:** the check is `code-review` (renamed from `review`), and `review_mode` and the advisory mode are gone (WP-22, WP-17). Terms (charter section 1): *code review* checks one item and *remediation* fixes its blocking findings, each automated or manual; *approval* is only the end-of-plan sign-off, and a plan waiting for it is `awaiting approval`; a *checkpoint* is a pause to check in.
- **Cut:** `priority` and `tags` (WP-22), `block`, holds and `waive --plan` (WP-10), item-level `operator` checks and `approve <item>` (WP-9), the `superseded` item state and the `superseded` and `abandoned` plan statuses (WP-22).
- **`add` creates backlog items,** so nothing an agent captures is dispatched until the operator triages it. The `untriaged` state and the Inbox column wait for WP-12.
- **Backlog:** WP-12, WP-13 (now export only), WP-14, WP-16, WP-18, WP-19 and WP-24 move to "Later (backlog)" with `triage: backlog`, along with new WP-26 (project maintenance and `doctor`, split from WP-15). WP-15 keeps `init` outside a repo and gains `backup` (split from WP-13).
- **Operator items:** a new item kind, `operator`, for tasks only the operator does, such as the cutover. The runner never dispatches one, `next` skips them, and only the `operator` actor can claim or complete one (WP-22, WP-4, WP-5). T-1, T-3 and T-4 become operator items.
- **Checkpoints (PLAN-2) replace holds and item approvals:** the operator stores a checkpoint on an item or between waves, at any time; reaching it pauses the plan's auto mode and clears the checkpoint, and resuming continues. Auto is a per-plan selection the operator can switch at any time. Plans never declare them. So WP-10 drops holds, and the `operator` check becomes plan-only (WP-9): no item-level approval gates. The stage report for a checkpoint (`plan report --since/--through`) comes with PLAN-2.
- **Summaries:** a new optional item key, `summary` (one line, at most 120 characters), shown in `list`, `plan show`, `ready`, `next`, `status` and the slice (WP-22, WP-6, WP-4, WP-7). Every item in this plan has one.
- **Renamed:** WP-4's graph `overlap` becomes `independent`, so it doesn't clash with scope overlap; `show --overlap` becomes `show --independent`.
- **Roadmap:** PLAN-2 is the runner with a stored auto toggle per plan and stored checkpoints, interactive launches, and a TUI plan overview, kickoff and monitor; PLAN-3 is the interactive board; the planning loop waits for evidence. T-2 compares renderings for the plan overview.

Revisions 1 to 6 are in git history.

## Goal

Get a local store and CLI good enough that Shogen tracks its own development, then finish the Stage 1 agent loop from inside Shogen. T-1 to T-7, plus T-22 (the changes from revisions 2 to 7 to the finished packages), are built the conventional way, with this file as the plan. OP-1 is the cutover: this file is imported, and every later session starts from `shogen prompt <id>`. Everything after OP-1 is deliberately coarse; it is refined inside Shogen as real use shows what matters.

## Constraints

- Shogen opens no network connections and links no networking or async runtime crates (no tokio, reqwest, hyper). Child processes such as `git` and declared verify commands are run with an argv list, never through a shell.
- Shogen writes only under `SHOGEN_HOME` (default `~/.shogen`). It writes nothing into any repo until the explicit `export` verb exists.
- One SQLite file. Every mutation and its event row are written in the same transaction.
- Derived state (accepted, ready, blocked, columns, next, plan progress) is computed on read, never stored. It is computed from a snapshot and an explicit current time; derived-state functions never read the clock.
- The library crate has no dependency on clap or any terminal library. The CLI parses arguments and renders results; it never writes SQL.
- Every command supports `--json`. JSON shapes are a contract and are snapshot-tested.
- Commands that create things are idempotent where the scope says so, and print exactly what they wrote.
- Debug builds never touch the real store (T-1).
- Agents never create gates. A gate is a check, declared in a plan and shown at preflight, or (from PLAN-2) a checkpoint, set by the operator. No item check waits on a person; the plan's own `operator` check is the end-of-plan approval.
- Items that came from a plan change only through the plan and a re-import. `edit` applies only to items created with `add`.

## Non-goals

- The TUI. Only the one-hour spike (T-27) happens during this plan.
- The runner: auto mode and checkpoints, worktrees, launchers, scopes, and verification, code review and remediation dispatch (Stage 2).
- Revision plans, `impact`, `context --planning` (Stage 4, on evidence).
- Re-import rules before cutover. Bootstrap import is create-only.
- `$EDITOR` round trips and interactive confirmations. Agents pass text on stdin.

## Success criteria

- Shogen tracks its own build: after OP-1, every session in this repo starts from `shogen prompt <id>`, and no plan, notes or todo Markdown files are added to the repo.
- A fresh session given only `shogen prompt T-8` starts work without reading repo docs.
- At least one `lightweight` package is completed from `shogen prompt` alone, with a note recording how it went.

## Bootstrap (before cutover)

### T-1: Skeleton, store and migrations

```yaml
id: T-1
summary: "Cargo package, a store in SHOGEN_HOME with migrations and backups, JSON output and typed errors"
model: advanced
track: core
```

Create the cargo package and the plumbing every later package sits on.

- **Package:** `shogen`, one package with `src/lib.rs` and `src/main.rs`, edition 2024. Module layout as in `CLAUDE.md`.
- **Dependencies for this package:** clap (derive), rusqlite (`bundled`), serde, serde_json, thiserror, jiff, dirs. Dev: assert_cmd, predicates, tempfile, insta (`json` feature). Add each crate in the package that first uses it, not earlier (`toml` arrives with T-2). No `anyhow`: `main.rs` matches on the library's error enum to choose the exit code.
- **Home:** `SHOGEN_HOME`, else `~/.shogen`. Created with mode 0700 on first use. `store.db`, `config.toml` and `backups/` live there. Home resolution takes its environment as an input (an explicit path or an env-lookup function), never global state. Edition 2024 makes `std::env::set_var` unsafe, so tests must never mutate the process environment: unit tests pass a temp home directly, and integration tests set `SHOGEN_HOME` on the child process.
- **Only commands that need the store open it.** The no-argument usage text and `--version` never create the home or open the store, and never trip the guard below.
- **Dev store guard:** in debug builds (`cfg(debug_assertions)`), any command that opens the store refuses to run when `SHOGEN_HOME` is unset, with error code `dev_home_unset` and the message `debug build: set SHOGEN_HOME to a scratch directory`. Add `.cargo/config.toml` with `[env] SHOGEN_HOME = { value = ".dev-home", relative = true }` so `cargo run` and `cargo test` get a scratch home, and add `.dev-home/` to `.gitignore`.
- **Connection:** WAL journal, `foreign_keys = ON`, `busy_timeout = 5000`, `synchronous = NORMAL`. All writes go through one helper that opens a `BEGIN IMMEDIATE` transaction and takes a closure.
- **Migrations:** an ordered list of SQL files embedded with `include_str!`, tracked with `PRAGMA user_version`. Before applying any migration to an existing non-empty store, run `VACUUM INTO '$SHOGEN_HOME/backups/store-v<from>-<timestamp>.db'`, with a compact UTC timestamp such as `20261124T054400Z` (no colons in filenames). Then migrate inside one `BEGIN IMMEDIATE` transaction that re-reads `user_version` first and does nothing if it is already current. Several sessions may open an old store at once right after an install: exactly one migrates, and a duplicate backup from a racing process does no harm. Migration 1 is the whole bootstrap schema (see "Schema v1" below). Until cutover, edit migration 1 in place instead of adding new ones.
- **Output:** a global `--json` flag. Every command returns a result type that implements `Serialize` and a small `Render` trait for text, so text and JSON always come from the same value.
- **Errors:** one typed error enum in the library, each variant with a stable string code. The binary maps codes to exit codes (table under "Conventions" below). In `--json` mode, errors print `{"error": {"code": ..., "message": ..., "details": ...}}` to stdout, so agents read a single stream.
- **Clap's own output:** parse with `try_parse`. Help and version requests come back as clap errors, but they print normally and exit 0. Real usage errors exit 2; if `--json` appears anywhere in argv, wrap them in the error envelope with code `usage`; otherwise leave clap's text on stderr.
- **`shogen` with no arguments** prints short agent-oriented usage (placeholder text now, finalized in T-7) and exits 0. `shogen --version` works.
- **`shogen store info`:** prints the home path, the store path, `user_version`, the store size and whether this is a debug or release build. It is the only T-1 command that opens the store, so it is what the criteria below exercise. It also lets the operator or an agent check which store a binary is pointing at. `doctor` (T-26) extends it.

#### Acceptance criteria

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
- On a fresh home, `store info` creates the directory (0700) and a store at `user_version = 1`. Running `shogen` with no arguments or with `--version` on a fresh home creates nothing.
- Opening a store at an older version writes a backup before migrating (test with a throwaway second migration in a test-only list, so the migration list must be passed in, not hard-wired).
- Two connections opening an old store at the same time: exactly one migration runs, and both connections end at the new version.
- A debug build running `store info` with `SHOGEN_HOME` removed from its environment exits 2 with `dev_home_unset`.
- Two threads, each with its own connection, writing 200 rows apiece through the write helper both finish without `SQLITE_BUSY` errors.
- Snapshot tests pin the JSON error shape (`store info --json` with the guard tripped) and a `--json` usage error.
- `--help` and `--version` exit 0.

### T-2: Projects and resolution

```yaml
id: T-2
summary: "Projects with attached repos and folders, and finding the current project from any directory"
model: standard
depends: [T-1]
track: core
```

Projects own everything; repos and directories are optional attachments used for lookup (5.10).

- **Commands:** `init [<name>]` (creates the project; when run inside a git repo, also attaches that repo; the name defaults to the repo directory name, slugified); `project create <name>`; `project add-repo [<path>] --project <name> [--as <label>]`; `project add-dir <path> --project <name>`; `project list`; `project show <name>`. Leave `move-repo`, `remove-repo` and `doctor` for later (T-26).
- **Names:** `[a-z0-9][a-z0-9-]*`. Labels default to the repo directory name.
- **Repo paths** resolve to the main repo root: run `git rev-parse --path-format=absolute --git-common-dir` and take its parent, so a worktree resolves to its main repo. Canonicalize all stored paths.
- **Dependency:** add `toml` here, for reading `config.toml`.
- **Resolution order:** `--project` → `SHOGEN_PROJECT` → the registered repo or directory that contains the current directory (longest match wins; worktrees resolve through the main repo) → `default_project` in `config.toml` → error `no_project`.
- **Rules:** a repo belongs to exactly one project (attaching it to a second one fails with `repo_owned`; `--reassign` comes later). Commands are idempotent: repeating one prints `already registered: ...` and writes nothing. Every write prints exactly what it wrote.
- Expose resolution as one library function that the CLI and, later, the TUI both call.

#### Acceptance criteria

- A table-driven test covers every step of the resolution order, including the precedence between steps.
- An integration test creates a real repo and a `git worktree` in a temp dir; running from inside the worktree resolves to the project.
- Running `init` twice writes no new rows the second time and says so.
- Attaching a repo already owned by another project fails with `repo_owned` and names the owner.

### T-3: Items, edges and events

```yaml
id: T-3
summary: "Items, dependency and plan edges with cycle checks, and an event row for every change"
model: standard
depends: [T-2]
track: core
```

The graph: nodes, typed references and the event log (5.1). (This task is done. Revision 3 removes the `@accepted` ref form described below; revision 5 removes the stored `accepted` state; revision 7 removes `--priority`, `--tag`, `--untag` and `list --tag`, the `untriaged` default and `locally_edited`, and makes `edit` refuse plan-sourced items; revision 8 simplifies kinds to `task` (`T-n`) and `operator` (`OP-n`). T-22 and the revision 8 pass carry all of them.)

- **IDs** are project-scoped: `WP-<n>` for work packages, `T-<n>` for todos, `PLAN-<n>` for plans. Allocate from `id_counters`; when a literal ID is inserted (import), bump the counter past it.
- **`add "<title>"`**: `[--kind todo|wp]` (default `todo`), `[--spec -|<text>]`, `[--criteria -|<text>]`, `[--depends <ref>,...]`, `[--plan PLAN-n]`, `[--track t]`, `[--tag t]...`, `[--priority n]`, `[--model lightweight|standard|advanced|frontier]`. New items are `open` and `untriaged`.
- **Dependency refs** use one syntax everywhere (CLI, plan files, JSON): `T-3` means `until: done`; `T-3@accepted` means `until: accepted`.
- **`edit <id>`**: `--title`, `--spec -`, `--criteria -`, `--track`, `--tag`/`--untag`, `--priority`, `--model`, `--add-depends`, `--remove-depends`. Editing an item that came from a plan sets `locally_edited = 1` (conflict handling is T-8).
- **`list`**: filters `--state`, `--triage`, `--plan`, `--track`, `--tag`, `--model`; a compact table (ID, state, triage, title, track).
- **`show <id> --raw`**: every field plus outgoing and incoming edges. (Plain `show` becomes the context slice in T-7.)
- **Edge validation** lives in one module with a closed vocabulary of `(type, from_kind, to_kind)`. Bootstrap types: `depends` (item → item) and `plan` (item → plan, with an `ord` attribute). It checks that the target exists in the same project, that there are no self-edges and no cycles in `depends`. A rejected cycle error prints the path, e.g. `T-3 → T-5 → T-3`.
- **Events:** every mutation writes at least one event row in the same transaction. Actor: `--as`, else `SHOGEN_SESSION`, else `operator`.

#### Acceptance criteria

- A cycle is rejected with the full path; unknown targets and edges across projects are rejected.
- IDs allocate per project and per prefix; inserting a literal `T-40` makes the next allocated ID `T-41`.
- Every mutating command writes events (a test asserts the event count per command).
- `list` filters compose; a snapshot test pins `show --raw --json`.

### T-22: Schema and defaults for revisions 2 to 7

```yaml
id: T-22
summary: "Schema and defaults for revisions 2 to 7, applied to the finished T-1 to T-3"
model: standard
depends: [T-3]
track: core
```

Carries revisions 2 to 7 into the finished T-1 to T-3. Cutover hasn't happened, so migration 1 is still edited in place.

- **Schema** (as in "Schema v1" below):
  - items gain `summary` (one line, NULL when absent), `risk` (NULL or `high`), `risk_reason` and `checks` (a JSON array of check names, default `[]`);
  - plans gain `success_criteria`, `checks` (the plan's own checks), `item_checks` (the default for its items) and `merge_target` (NULL means `main`);
  - `plan_versions` gains `base_version` (the version a file says it was revised from; NULL when absent);
  - **removed (revision 7):** `review_mode`, `priority`, `tags` and `locally_edited` from items, and `tags` from plans.
- **Stored states.** Items: `open`, `in_progress`, `done`, `cancelled`. `accepted` is derived from checks (revision 5, T-4), and `superseded` waits for the planning loop (revision 7). Plans: `draft`, `active` (completion is derived on read, revision 8). Drop `acceptance_mode` from items and plans. If T-3 writes or reads the `accepted` state or `acceptance_mode` anywhere, remove it.
- **Drop `done_at` from items (revision 4).** The time an item was done comes from its latest `done` event, so nothing has to keep a copy in step when an item is reopened or closed. `claimed_at` stays, alongside `owner`. If T-3 writes or reads `done_at` anywhere, switch it to the event.
- **Defaults are resolved when an item or plan is created and stored**, so a later package that adds a check kind never changes the checks of existing items. `add` creates items with the project's default checks, which are `[]` until T-11 lands. Check whether T-3 hard-codes `agent+operator` for work packages, and remove it.
- **`add` creates backlog items (revision 7/8).** New items get triage `backlog` instead of `untriaged`, so nothing an agent captures is dispatched until the operator runs `triage <id> ready`. Valid triage values are `ready` and `backlog` (`shaping` cut in revision 8; `untriaged` returns with T-12).
- **Operator items (revision 7/8).** `kind` is `task` (`T-n`) or `operator` (`OP-n`): an operator item is a task only the operator does, such as the cutover. `add --kind operator` refuses any actor other than `operator` with `operator_only` (exit 4), because an operator task holds up the items that depend on it, and only the operator creates gates. T-4 and T-5 add the rest of their behavior.
- **The plan owns its items (revision 7/8).** `edit` refuses any item with a `source_plan_version`, with `plan_owned` (exit 4) and a message saying to change the plan and re-import. `edit` on items created with `add` is unchanged. `add` has no `--plan` flag: plan items come only from `plan import`.
- **Removed flags (revision 7/8):** `--plan` on `add`, `--priority`, `--tag` and `--untag` on `add` and `edit`, and `--tag` on `list`.
- **Summaries (revision 7):** `add` and `edit` gain `--summary <text>` (one line, at most 120 characters). `list` shows each item's summary after its title, truncated to the terminal width, and `show --raw` includes it.
- **Bare dependency refs (revision 3):** remove the `@accepted` ref form and the `until` attribute on `depends` edges that T-3 added. A dependency ref is a bare item ID; any ref with an `@` suffix fails with `bad_ref`. `depends` edges carry no attributes. Every dependency waits for its upstream to be accepted (T-4).
- **Housekeeping:** delete `.dev-home` and let the new migration rebuild it; re-pin snapshots.
- Apart from `--summary`, no new CLI flags. Risk and checks are set only by import, and change by re-import.

#### Acceptance criteria

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
- A fresh store at `user_version = 1` has the new columns, and no `done_at`, `acceptance_mode`, `review_mode`, `priority`, `tags` or `locally_edited` column.
- `add --kind wp` creates an item with checks `[]` and triage `backlog` (the `show --raw --json` snapshot is re-pinned).
- `add --depends T-1@accepted` fails with `bad_ref`; `add --depends T-1` writes a `depends` edge with empty attributes.
- `edit` on an item with a `source_plan_version` (inserted directly in the test, since import doesn't exist yet) fails with `plan_owned` and writes nothing.
- `add --priority 1` and `add --tag x` are usage errors.
- `add "x" --summary "one line"` stores the summary, `list` shows it, and a summary over 120 characters or with a newline fails with `usage`.
- `add --kind operator` succeeds as `operator` and fails with `operator_only` when `SHOGEN_SESSION` names another actor.

### T-4: Derived state

```yaml
id: T-4
summary: "Derived state: accepted, ready, columns, next, plan progress, waves and independence"
model: advanced
depends: [T-3, T-22]
track: core
risk: high
risk_reason: "readiness errors send agents to work that isn't ready (success measure 1)"
```

Accepted, ready, columns, next and plan progress. This is the main correctness claim (success measure 1), so it gets the most tests.

- **Compute in Rust, not in SQL views.** Load a project snapshot (items, edges, plans, and the events checks and `status` need) and run pure functions over it. The CLI, the TUI and the Stage 2 runner share one implementation, and it is testable without a database. Snapshot events carry their monotonic `events.id` (used by causal checks in T-9), and `load_snapshot` stays lean by skipping heavy event payloads that derived state never inspects (such as T-7's claim slices and T-25's verify output tails).
- **Time is an input.** Derived-state functions take the current time as a parameter and never read the clock; the CLI reads it once per command and passes it in. Nothing in readiness uses time yet, but `status` ages do, and later stall detection and the runner will reuse these functions. The runner's decisions must be the same for the same snapshot, config and time (charter section 1, "Deterministic orchestration").
- **Accepted is derived.** `done` means the agent finished its task. An item is **accepted** when it is done and every check in its `checks` list has passed or been waived. An item with no checks is accepted as soon as it is done, so auto-accept is the default.
  - **Checks are a registry of kinds.** Each kind declares its target scope (`item` or `plan`, which T-6 uses to reject plan-only checks on items with `check_plan_only`) and a pure function over the snapshot (plus, for git kinds, read-only git results) that returns `passed`, `pending` or `failed`, with one line of text. The registry is passed in, like the migration list, so tests can register kinds that later packages implement.
  - **Kinds and the packages that add them:** `operator` (T-9, plans only), `commit` and `merged` (T-11), `code-review` (T-17), `verify` (T-25). This package ships the framework with no kinds registered, so before cutover every done item is accepted.
  - A waiver (T-10) counts as a pass and keeps its reason.
- **Readiness** returns `ready: bool` plus one line per precondition (each `ok` or not, with text), which the slice prints as-is (5.5):
  - the state is `open`;
  - triage is `ready`;
  - the item has no plan, or its plan is `active`;
  - each upstream in `depends` is accepted. A done upstream with a pending check fails with the check's line, e.g. `T-3 done, awaiting check: merged`. A cancelled upstream counts as unsatisfied, with the text `upstream cancelled` (T-10 adds the attention flag and `waive`).
- **Gates are only what was declared:** checks on items, none of which wait on a person, and the plan's own checks. Checkpoints arrive with the runner (PLAN-2) and affect dispatch, not readiness.
- **Computed columns.** The JSON names are a contract; the display labels can change without breaking snapshots or scripts:

  | JSON name | Label | Meaning |
  |---|---|---|
  | `awaiting_upstream` | Upcoming | open, triaged ready; every failing precondition is an upstream not yet accepted |
  | `ready` | Ready | ready to claim |
  | `in_progress` | In progress | claimed |
  | `blocked` | Blocked | open and triaged ready, with a precondition that means something is wrong: a cancelled upstream |
  | `awaiting_checks` | Checking | done, with at least one check pending and none failed |
  | `check_failed` | Check failed | done, with at least one check failed |
  | `accepted` | Accepted | done, every check passed or waived |

  Backlog items are listed separately; cancelled items are hidden by default.
- **Plan progress** (computed, never stored; stored `plans.status` is `draft | active` only): an active plan shows `awaiting approval` once every item is accepted or cancelled and the plan's own checks are pending, and `complete` once those pass too. A plan with no checks of its own is complete as soon as its items are. Reopening an item returns a complete plan to active progress automatically, without mutating `plans.status`.
- **Parallelism is computed from `depends`, never declared.** Two pure functions over the same snapshot:
  - **waves:** each item's depth in the dependency graph (0 = no dependencies; otherwise 1 + the deepest upstream). A wave is the earliest point at which items can start together.
  - **independent:** for an item, every other item with no dependency path in either direction. These can run alongside it at any time, which waves alone understate (an item can be independent of items in later waves).
  Until scopes exist (PLAN-2), two items that are independent in the graph but would collide in the code (same files) are serialized by adding a `depends` edge. Once the runner keeps overlapping scopes apart, that ordering edge isn't needed.
- **Operator items** (`kind: operator`) follow the same readiness rules, but they are the operator's work: `ready` lists them with an `(operator)` marker, and `next` never returns one. Their dependents wait for them like any upstream.
- **`ready [--plan p]`** lists ready items in `next` order.
- **Summaries:** `ready`, `next` and `status` show each item's summary, when it has one, after its ID and title.
- **`next [--after <id>]`** returns the top ready item that isn't an operator item, and why it was picked. Order: with `--after`, ready direct dependents of that item come first; then plan order; then the numeric part of the ID.
- **`status`** prints the project name; counts per column; a "needs you" line (ready operator items, plans awaiting approval, and items with a failed check); in-progress items with owner, claim age and last-event age; and the next three ready items. **Exception:** when no project resolves, `status` prints `No Shogen project for this directory.` and exits 0, so agents can ignore Shogen cleanly (5.18).

#### Acceptance criteria

- Table-driven tests cover: a chain, a diamond, an upstream with a pending test-registered check (its dependents are Upcoming while it is done and Checking, and ready once the check passes), a failed check, a waived check, a draft plan, a cancelled upstream, a backlog item, and an item with no plan.
- An item with no checks is accepted the moment it is done.
- Column tests: an item waiting only on upstream is `awaiting_upstream`, not `blocked`; an item with a cancelled upstream is `blocked`.
- Plan progress tests: a plan with a pending plan-level check shows `awaiting approval` once all items are accepted; with no plan checks it shows `complete`; a cancelled item doesn't hold either up.
- A test pins the ordering for `next` and `next --after`.
- An operator-item fixture: an operator item depending on two items, with a third item depending on it. Once the two are accepted, the operator item is ready and listed under "needs you", `next` skips it, and the third item stays Upcoming until the operator item is done.
- Wave and independence tests on a diamond and on a chain with a side branch; the side branch is independent of items in later waves.
- Derived-state functions take the current time as a parameter; the `status` snapshot tests pass a fixed time, so claim and last-event ages are stable.
- Snapshot tests pin `status` text and JSON on a fixture project.
- `status` outside any project exits 0 with the exact message.

### T-5: Lifecycle verbs

```yaml
id: T-5
summary: "Agent lifecycle verbs: claim, note, release and done with handoffs, plus triage and cancel"
model: advanced
depends: [T-4]
track: core
```

The agent loop: claim, note, release, done, plus triage and cancel (5.2, 5.6).

- **Transition table as data** in `model::transitions`: verb, allowed from-states, to-state, what it requires (handoff, reason or nothing), and the role (agent or operator). Bootstrap verbs: `claim`, `release`, `done`, `triage`, `cancel`. An illegal transition fails with `invalid_transition` and lists the verbs allowed from the current state. Later override verbs (T-9) are new rows, not new code paths.
- **`claim <id>`:** inside one `BEGIN IMMEDIATE` transaction, check in this order: if the item is `in_progress`, fail with `already_claimed` and name the current owner and claim time; if it is in any other state but `open`, fail with `invalid_transition`; then check readiness (T-4), failing with `not_ready` and the failing precondition lines; then `UPDATE ... SET state = 'in_progress', owner = ?, claimed_at = ? WHERE ... AND state = 'open'`. The state check must come first: readiness requires `open`, so checking it first would give the losing thread of a race `not_ready` instead of `already_claimed`.
- **Operator items:** `claim`, `release` and `done` on an item with `kind: operator` refuse any actor other than `operator` with `operator_only`, so an agent session told to work through `ready` can't pick up the cutover.
- **`done <id> --handoff -`** and **`release <id> --handoff -`:** read the handoff from stdin (or `--handoff-file <path>`). Required whenever a non-`operator` actor finishes or releases a `task` (standalone or planned); optional for `operator` items and when the `operator` actor runs `done` or `release`. Reject empty or whitespace-only text when given. Warn, but don't reject, when template headings are missing. Store the handoff as a note (kind `handoff`, subkind `done` or `release`). `release` returns the item to `open` and clears the owner. `done` records that the session finished; whether the item is accepted is derived from its checks (T-4), so with no checks it is accepted at once.
- **Handoff template headings:** `Summary`, `What changed`, `Verification`, `Deviations from spec`, `Not done`, `Follow-ups created`, `Gotchas`. Under `Verification`, one line per acceptance criterion: the command or check, its result, or `skipped` with the reason. It reports what was actually run, not what should pass. (T-25 adds recorded runs, which are the evidence; this section is the agent's account.)
- **`note <id> [--kind progress|finding|gap|assumption] (-|<text>)`**, default kind `progress`. An `assumption` note records a question the agent couldn't settle and the assumption it went ahead on. A `gap` note records something missing that stopped the work, before a `release`. `plan report` (T-21) collects both for the operator.
- **`triage <id>... (ready|backlog)`** accepts several IDs at once and only changes `triage` (never `state`).
- **`cancel <id>... [--reason <text>]`** is the single verb to cancel one or more items (`state = 'cancelled'`). `--reason` is optional on standalone backlog items and required once an item is started (`in_progress`/`done`) or belongs to an active plan (recording an override reason when given).

#### Acceptance criteria

- Concurrency: two threads claim the same item; exactly one succeeds and the other gets `already_claimed` with the winner's owner.
- `claim` on an in-progress item fails with `already_claimed` even when its readiness would also fail.
- `done` on a `task` by an agent session (`SHOGEN_SESSION` set) without a handoff fails; on an `operator` item or when run as `operator` it succeeds.
- `claim` and `done` on an operator item fail with `operator_only` when `SHOGEN_SESSION` names an agent session, and succeed as `operator`.
- A handoff without a `Verification` heading is stored, with a warning that names the missing heading.
- `release` leaves the handoff note in place and makes the item ready again (if its preconditions still hold).
- Unit tests cover every row of the transition table and at least one illegal transition per state.

### T-6: Plan import (create-only)

```yaml
id: T-6
summary: "Create-only plan import with full validation, a preflight summary and a dry-run diff"
model: advanced
depends: [T-3, T-22]
track: core
```

Get this document into the store. This can run in parallel with T-4 and T-5.

- **Parser** as defined under "Plan format v0" below, built on pulldown-cmark (headings and fenced blocks from the event stream, not regexes). For YAML: `serde_yaml` is archived. Pick a maintained fork after checking its current status, and record the choice under Deviations or Gotchas in the handoff. Add `sha2` for source hashes.
- **Keys as data:** define the plan and item keys as one table in the library (key, allowed values, default, one-line description). Validation reads it, and `shogen plan format` (T-23) prints it, so the format reference can never drift from the importer. Allowed check names come from T-4's check registry. Later packages add keys as rows in this table.
- **Validation** collects every error (not just the first) with line numbers: duplicate IDs; a heading ID that doesn't match the `yaml` id; a `kind` that conflicts with the ID prefix (`T-n` is `task`, `OP-n` is `operator`); unknown keys or values; a check name this build doesn't implement (`check_unknown`, naming the package that adds it); `operator` (or any plan-only check from T-4's registry) in an item's checks or a plan's `item_checks` (`check_plan_only`); bad dependency refs (including the `@accepted` form, removed in revision 3); dependency targets missing from both the file and the store; cycles across the combined graph; a literal ID already used in the store outside this plan; `risk` without `risk_reason`; a `summary` longer than 120 characters or spanning lines.
- **`plan import <file>`** prints a dry run and writes nothing. `--apply` writes it. The dry run has two parts (T-7 regroups both by wave):
  - **Preflight:** the plan's own checks; the default item checks; the success criteria; every item whose checks differ from the default; every operator item, listing the items that wait on it; every high-risk item with its reason; and `base`, if the file declares one.
  - **Diff:** the plan header, then each item with its summary, kind, triage, checks and dependencies, in file order, plus all validation errors.
- **Create-only:** if the plan ID already exists, fail with `reimport_unsupported` (T-8 adds re-import). A declared `base` is stored in `plan_versions.base_version` but not checked.
- **On apply, in one transaction:** the plan (status `draft`, with its success criteria, checks, item checks and merge target); `plan_versions` v1 with source path, sha256 and full text; the items (`open`, with triage from yaml, default `ready`, plus `source_plan_version`, summary, checks resolved and stored, and risk); `plan` edges with `ord` in file order; `depends` edges; events; counter bumps.
- **`plan activate <id>`** prints the same preflight summary, then activates. There's no confirmation prompt.
- **`plan list`**, **`plan show <id>`** (the header, version, plan progress, plus items with their summary and computed column).

#### Acceptance criteria

- A golden test parses this document (`docs/IMPLEMENTATION_PLAN.md` copied into test fixtures). The dry run shows every item and zero errors, and its preflight shows no checks (none are implemented before cutover), the operator items OP-1, OP-2 and OP-3 (with everything after cutover waiting on OP-1), and the high-risk items T-4, T-8 and T-25 with their reasons.
- Malformed fixtures produce each validation error with the right line number, including `risk` without a reason, an `@accepted` dependency ref, an unimplemented check name, a `decisions` or `refs` key (not yet part of the format), and a `tags`, `priority` or `review` key (removed in revision 7).
- A fixture with one operator item shows it in the preflight with the items that wait on it. With a test registry that includes `operator`, an item with `checks: [operator]` fails with `check_plan_only`, and a plan with `checks: [operator]` is accepted.
- After `--apply` and `plan activate`, `ready` lists exactly the items with triage `ready` and no unmet dependencies.
- Importing the same plan ID again fails with `reimport_unsupported` and writes nothing.

### T-7: Context slice and prompt

```yaml
id: T-7
summary: "The context slice and prompt an agent session reads, snapshotted at claim"
model: advanced
depends: [T-5, T-6]
track: core
```

What an agent actually reads (5.5). After this package, `show` and `prompt` are the interface.

- **`show <id>`** builds the context slice (sections 1 to 7, without agent protocol boilerplate, so it stays clean for both humans inspecting a task and mid-session agents re-reading it):
  1. the item: ID, title, summary, kind, state, triage, its checks and their status, risk and its reason (if high), model class, spec, acceptance criteria;
  2. plan header: the plan ID and store version (`PLAN-1 v3`), goal, constraints, non-goals and success criteria, each capped at about 1,500 characters with a pointer to `shogen plan show`;
  3. readiness lines from T-4;
  4. direct upstream items, each with its state, whether it is accepted (and which check is pending if not), and its latest handoff;
  5. earlier `release` handoffs on this item;
  6. notes on this item;
  7. pointers (ID and title only): downstream, plan siblings, transitive upstream beyond the direct ones, and in-progress items independent of this one (so the agent knows another session may be working nearby).

  Omit sections that are empty, except readiness. Later packages add sections (overrides and findings first, then declared verification from T-25) without reordering these.
- **`prompt <id>`** is what a fresh agent session starts from: a short preamble (you are picking up `<id>` in project `<p>`; Shogen is the source of truth for this work; claim first; don't create plan, notes, todo or eval Markdown files in the repo), followed by the `show <id>` context slice, followed by section 8: the generated protocol (claim, note, commit, done or release with a handoff) with the handoff template inline. For an operator item, section 8 is replaced by one line saying it is the operator's to complete.
- **The protocol text is generated** and names only commands that exist in this build. It names the agent's own verbs only; choosing the next item is the operator's or the runner's job, so it doesn't mention `next`. It includes:
  - **Keep going:** when you hit a question you can't settle, record it and the assumption you're proceeding on with `shogen note <id> --kind assumption`, then continue. Don't stop to wait for the operator, and don't add gates. If something missing truly stops the work, record a `gap` note and release with a handoff.
  - **Verification:** report what you actually ran, one line per acceptance criterion. For a high-risk item, name the exact commands and anything you checked by hand. (Once T-25 lands, the protocol also says to commit and then run `shogen verify <id>` before `done`.)
- **`--json`** returns the slice (or prompt) as structured sections plus `size_chars`, the input for success measure 6.
- **Prompt snapshot at claim:** once this package lands, `claim` builds the item's `prompt` (preamble + slice + protocol) and stores its text, sha256 and `size_chars` in the `claimed` event's payload. That is the record of what the session actually saw, for success measures 5 to 7, for explaining a run (UC16) and for comparing against `gap` notes, even after the store moves on. `show` and `prompt` stay read-only, so previewing a prompt writes nothing. A verb to display a stored snapshot comes later.
- **Parallelism views,** built on T-4's waves and independence: the `plan import` dry run (preflight and diff) and `plan show` group items by wave (`wave 3: T-4, T-6`), with gates and high-risk items shown at their wave. `show <id> --independent` lists everything that can run alongside an item. Seeing the waves and gates before `--apply` is how the operator checks a plan's shape.
- Finalize the no-argument `shogen` usage text (agent-oriented, about 20 lines).

#### Acceptance criteria

- Snapshot tests (text and JSON) cover `show` (no protocol) and `prompt` (with preamble and protocol) for three fixture items: one fresh, one with upstream handoffs and an earlier release handoff, and one high-risk item (its prompt protocol includes the detailed-verification line).
- Importing this document (dry run) groups items into the same waves as the table under "Reference: parallelism in this plan".
- The protocol snapshot contains no command that the CLI doesn't have (a test runs `--help` for each command named).
- `claim` stores a prompt snapshot whose sha256 matches `prompt --json` for the same item just before the claim; `prompt` and `show` write no rows.
- Operator check (Stage 0 exit test): paste `shogen prompt T-8` into a session on a cheap model and see whether it starts correctly without opening any repo docs.

### OP-1: Cutover

```yaml
id: OP-1
summary: "Cutover: import this plan so Shogen tracks its own build"
kind: operator
depends: [T-1, T-2, T-3, T-22, T-4, T-5, T-6, T-7]
track: core
```

Operator task. From here on, Shogen tracks its own build.

1. `cargo install --path . --locked` (the installed `shogen` is the tracker; debug builds stay on `.dev-home`). Optional: `alias sg=shogen` in your shell profile, after checking `type sg` for a clash. The alias is for you only; agent-facing text always says `shogen`.
2. In the repo: `shogen init shogen`.
3. `shogen plan import docs/IMPLEMENTATION_PLAN.md`, check the preflight and diff, re-run with `--apply`, then `shogen plan activate PLAN-1`.
4. For T-1, T-2, T-3, T-22, T-4, T-5, T-6 and T-7, in that order: `shogen claim`, then `shogen done --handoff -`, with each handoff written from that package's PR or commit message. No checks exist yet, so each is accepted as soon as it is done.
5. Re-triage the post-cutover items if needed (the triage values in this file are a first guess; backlog items stay backlog until real use asks for them).
6. In `CLAUDE.md`, delete the bootstrap section and keep the Shogen workflow section.
7. `git rm docs/IMPLEMENTATION_PLAN.md`. It lives on in git history, and the current state lives in Shogen. From here on, plan changes are made by exporting or editing a copy of the plan and re-importing it (T-8).
8. Add the personal harness instruction (user-level `~/.claude/CLAUDE.md` and the OpenCode equivalent): run `shogen status` first, and ignore Shogen when it reports no project. While planning, don't offer to implement; end on what is still undecided.
9. `claim` and `done` this item (as `operator`).

#### Acceptance criteria

- `shogen status` in the repo shows T-1 to T-7 and T-22 accepted and offers T-8 next.
- A fresh session given only `shogen prompt T-8` starts work without reading repo docs.

## After cutover (refine inside Shogen)

Specs from here on are deliberately short. Expand each by revising this plan and re-importing it (T-8).

### T-8: Re-import rules

```yaml
id: T-8
summary: "Re-import a revised plan without overwriting started work"
model: advanced
depends: [OP-1]
track: core
triage: ready
risk: high
risk_reason: "re-import can overwrite started work"
```

UC3, and the first thing you'll need when refining this plan (5.11). Match packages by stable ID; each records the plan version it last came from. Unstarted packages update in place. Started or done ones become a pending revision for the operator. Plan-sourced items can't be edited locally (T-22), so the plan and its items never conflict. Packages removed from the file are marked orphaned, never deleted. Every import shows the preflight and diff first and re-runs cycle checks. Adds `plan_versions` v2 and up.

- **Versions are assigned by the store.** A file whose sha256 matches the latest version reports `unchanged` and writes nothing.
- **Stale base:** when the file's `base` is behind the latest version, warn before applying and list what changed in the versions in between, so a stale revision can't silently undo newer changes. A re-import with no `base` warns and is treated as written against the latest version.
- **New items** in a revised plan may use `new-<n>` keys in their heading and in `depends` refs within the file (`### new-1: Title`, `depends: [new-1]`; `kind` defaults to `task`, allocating `T-n`, or `OP-n` when `kind: operator`). Apply allocates real IDs and prints the mapping. Existing items keep their IDs.
- **Check changes** show in the diff: an item gaining or losing a check (or, once T-25 exists, changing its `verify` commands) lists the items whose readiness changes because of it.
- **`plan export <plan>` (stdout):** renders the current plan from the structured store tables (not raw `plan_versions.source_text`, so allocated `new-<n>` IDs and `base: <latest version>` are always accurate) as valid, re-importable plan Markdown, so deleting `docs/IMPLEMENTATION_PLAN.md` at cutover never strands the edit-and-reimport loop. (`export <id|plan> --to <path>` for writing files and single-item exports stays in T-13.)

#### Acceptance criteria

- Fixture plans cover: unstarted update, started item → pending revision, removed item → orphaned, new item added.
- Fixtures also cover: an unchanged file (no new version), a stale `base` (warning names the versions in between), and `new-<n>` keys with a dependency between two new items.
- `plan export <plan>` prints valid plan Markdown with `base` and allocated IDs that dry-run imports cleanly with zero errors (and matches the latest state after a `new-<n>` import).
- The diff output names each case explicitly.

### T-9: Operator verbs and the operator check

```yaml
id: T-9
summary: "Operator verbs (approve a plan, reopen, close) and the plan-level operator check"
model: standard
depends: [OP-1]
track: core
triage: ready
```

`approve <plan>`, `reopen --reason`, `close <id> --reason` (5.2, 5.3; `cancel` already lives in T-5). Each is a row in the transition table. Overrides record an event with the reason and set a flag that `show` renders as an override section at the top of the slice.

- **Registers the `operator` check, for plans only** (T-4). It passes when every item in the plan currently evaluates as `accepted` or `cancelled`, and the plan has an `approved` event whose monotonic `events.id` is greater than the max `events.id` of state-changing events on the plan's items (comparing `events.id`, not wall-clock timestamps, works with read-time git checks like `merged` and avoids same-millisecond ties). There is no item-level approval: an item you want to check gets a checkpoint (PLAN-2), which carries across runs until reached.
- **`approve <plan>`** records that event, usually after reading `plan report`. Only the `operator` actor can run it (`operator_only`). It refuses while items are open, in progress or not yet accepted, and lists them.
- **Plan defaults from here on:** new plans get `checks: [operator]` (approved as a whole once every item is accepted) unless they say otherwise. Plans imported earlier keep the checks they were imported with.
- **`reopen --reason`** returns a done item to `open` and stores the reason as a `rejection` note. Rejection and override notes share the section at the top of the slice, so the next session sees first why the work came back. If the criteria were wrong, correct them in the plan and re-import.
- **`close <id> --reason`** is for work that happened elsewhere: it sets `done` and waives any remaining checks with the same reason. (To cancel an item, use `cancel`.)

#### Acceptance criteria

- Every new verb is covered in the transition tests.
- `approve PLAN-n` run with `SHOGEN_SESSION` set to an agent session fails with `operator_only`.
- `approve PLAN-n` on a plan awaiting approval completes it in one command; on a plan with unaccepted items it refuses and lists them.
- An override reason appears in the slice of the overridden item and in its downstream items' upstream section.
- A reopened item's slice opens with its rejection note.

### T-10: Waivers and upstream flags

```yaml
id: T-10
summary: "Waivers for checks and dependencies, and flags when an upstream is cancelled or reopened"
model: advanced
depends: [T-9]
track: core
triage: ready
```

Adds `waive <item> --dep <upstream> --reason` and `waive <item> --check <name> --reason`. (Holds were cut in revision 7: stopping work is a checkpoint or a plan's auto switched off, both from PLAN-2. Before the runner exists, you start every session by hand, so there is nothing to hold.)

- **Agents don't block their own work:** an agent that can't continue records a `gap` note and releases with a handoff.
- **Waivers** count as a pass and keep their reason. `waive --check`: the work is right, but a check is wrong or not worth waiting for. `waive --dep`: a dependent can go ahead without that upstream. Like `approve`, waivers are `operator_only` (exit 4 for any actor other than `operator`), so no agent session can waive a gate.
- **Upstream changes are flagged, never silent:** when an upstream is cancelled, its dependents are flagged ("dependency cancelled: waive, cancel or replan"). When an accepted upstream is reopened, it is no longer accepted, and any dependent already in progress is flagged ("upstream reopened"). Readiness gains a line for each waiver.

#### Acceptance criteria

- Readiness tests cover a dependency waiver, a check waiver, a cancelled upstream and a reopened upstream with an in-progress dependent.
- `waive --check` and `waive --dep` fail with `operator_only` when `SHOGEN_SESSION` names any agent session, and succeed as `operator`.
- `status` shows cancelled- and reopened-upstream flags.

### T-11: Read-only git checks

```yaml
id: T-11
summary: "Read-only git: HEAD at claim and done, and the commit and merged checks"
model: standard
depends: [OP-1]
track: core
triage: ready
```

Record git `HEAD` at claim and at done for items in a repo-attached project (5.7 item 5): record both the item's initial `base_head` (at its first claim, preserved across `release`/reclaim and `reopen`/remediation) and each session's `claim_head`, plus the resolved `repo_id` when a project has multiple repos. `done` refuses a dirty worktree unless `--allow-dirty --reason` is given. The slice shows the full item commit range (`git diff <base>..<done>`), and when reopened/reclaimed also notes the latest session's `<claim>..<done>`. Read-only: `rev-parse`, `status --porcelain`, `merge-base --is-ancestor`, nothing that writes. Projects with no attached repo make no git calls.

- **Registers the `commit` check:** passes when the item's done `HEAD` differs from its initial `base_head` (so a second session finishing after a partway release still passes) and the tree was clean at done (or `--allow-dirty` was given with a reason).
- **Registers the `merged` check:** passes when the item's done `HEAD` is an ancestor of the merge target (the plan's `merge_target`, default `main`). Shogen doesn't merge anything; it sees the merge that `/land`, the operator or (Stage 2) the runner made. Evaluated at read time, with the target resolved once per command.
- **Project default from here on:** new items in a repo-attached project get `checks: [commit]` unless their plan or the item says otherwise. Items created earlier keep their checks.
- **First real use:** re-import this plan (T-8) with `item_checks: [merged]` in its metadata, so each task's dependents start only once it has landed on `main`. That replaces OP-3's "`/land` runs `done`" convention.

#### Acceptance criteria

- Integration tests run against a real temp repo: a clean done, a dirty refusal, `--allow-dirty` with a reason, a release+reclaim with no additional commit after session 1 committed (still passes `commit` and preserves `base_head..done_head`), and a project with no repo (no git calls at all).
- The `commit` check passes after a new commit and fails for a done with no commit since claim.
- The `merged` check is pending while the done commit is only on its branch and passes once it is merged into the target.

### T-15: Init outside a repo, and backup

```yaml
id: T-15
summary: "Init outside a git repo, and timestamped store backups with retention"
model: lightweight
depends: [OP-1]
track: core
triage: ready
```

- **`init` outside a git repo** attaches the current folder as a plain directory (the same row `project add-dir` writes), so commands run there resolve to the new project. The name defaults to the folder name, slugified. It refuses to attach the home folder or the filesystem root, because every directory beneath them would resolve to that project and agents could no longer ignore Shogen cleanly; the error suggests setting `default_project` in `config.toml` instead.
- **`backup`** writes `VACUUM INTO` to a timestamped file under `backups/` (the same naming as T-1's pre-migration backups) and keeps the newest N, with N from `config.toml` (default 10).
- Scanning child folders for several repos to attach at once is deferred until a real project needs it.

#### Acceptance criteria

- `init` in a non-repo temp folder creates the project and attaches the folder; `status` run from a subfolder resolves to it.
- `init` in the home folder (a temp `HOME` passed to the child process) refuses and writes nothing.
- `backup` run three times with a retention of 2 leaves the two newest backups, and each opens as a valid store.

### T-17: Code review and remediation

```yaml
id: T-17
summary: "Code review packages, validated findings, the code-review check, and remediation by reopening"
model: advanced
depends: [T-9, T-11]
track: code-review
triage: backlog
```

Code review is a check (5.7): `code-review` in an item's `checks`. `done` on such an item creates a code review record `REV-n` in its own `reviews` table (not `items`, so `ready`, `next`, `plan progress` and `item_checks` never have to filter review packages) linked to the reviewed item. A code review can be automated (a reviewer agent; OP-2 proves the prompt by hand, and the runner dispatches it from Stage 2) or manual (the operator, or the `/review` command, reviews the diff). Either way findings go through `findings submit REV-n -`, which validates JSON against the findings schema and returns readable errors. No dispatch code in this package.

- **Findings schema, starting point:** the format the operator's `/review` command already uses: a `findings` array, each with `severity` (`blocking` | `minor`), `file`, `line`, `summary` and `failure_scenario`. Extend it only when OP-2 shows a need.
- **Registers the `code-review` check:** passes when the item's latest code review package has no unresolved blocking findings.
- **Remediation reopens the item:** blocking findings reopen it and lead its next slice, so the fix stays on the same item and branch. The remediating session answers each finding as `fixed`, `disputed` or `won't-fix`, and its `done` creates the next code review package (the re-review). Remediation is automated when the runner re-dispatches the item (Stage 2), or manual when the operator fixes it or launches a session. A `disputed` or `won't-fix` finding on a blocking issue requires re-reviewer agreement or operator escalation (going to the attention queue alongside reaching the round cap, default 2); an agent can never self-clear a blocking finding.
- **Minor findings** become notes on the item, and backlog tasks in one command. They never block.

### T-20: Cancel remaining

```yaml
id: T-20
summary: "Cancel a plan's unstarted items in one command"
model: lightweight
depends: [T-9]
track: core
triage: backlog
```

(5.3) `plan cancel-remaining <plan> --reason`: cancels unstarted items, lists in-progress ones for a decision, leaves done items alone.

### T-21: Plan report

```yaml
id: T-21
summary: "Plan report: one page to decide between approving a plan and revising it"
model: standard
depends: [OP-1]
track: core
triage: ready
```

The operator's end-of-plan approval, which replaces gates on individual items. `plan report <plan>` builds one page from the store:

1. the plan header: ID, version, plan progress, the plan's own checks, success criteria;
2. high-risk items first, each with its reason and the `Verification` section of its latest done handoff;
3. then every item: title, state, each check and its status (with waiver reasons), and from its handoffs the `Deviations from spec`, `Not done`, `Follow-ups created` and `Gotchas` sections;
4. open `assumption` and `gap` notes across the plan;
5. overrides and waivers, once T-9 and T-10 exist.

Empty sections are omitted. Items with no handoff are listed as "no handoff". `--json` returns the same structure. T-25 adds recorded verification next to each item's claimed verification; PLAN-2 adds stage filters for checkpoints.

#### Acceptance criteria

- A snapshot test (text and JSON) on a fixture plan with a high-risk item, a deviation, an assumption note and an item with no handoff.

### T-23: Plan format command and planning skill

```yaml
id: T-23
summary: "`shogen plan format` prints the importer's rules; a thin planning skill points at it"
model: standard
depends: [OP-1]
track: core
triage: ready
```

A planning session should never have to guess the plan format, and the format should have one source of truth: the importer.

- **`shogen plan format`** prints the plan format reference from T-6's key table: the document structure (title, metadata block, header sections, item headings, the acceptance criteria subsection), every plan and item key with its allowed values, default and one-line description, and one complete example plan with two items. `--json` returns the key table. It needs no project and never opens the store.
- **The `shogen-plan` skill** lives in this repo at `skills/shogen-plan/SKILL.md`. It doesn't restate the format; it tells the planning agent to run `shogen plan format` and follow it. Its own content is the planning practice a CLI can't enforce:
  - don't offer to implement while planning; end on what is still undecided;
  - write titles as outcomes, give every item a one-line `summary` of what it delivers (it shows in listings), and size each item for its model class;
  - set `risk: high` with a one-line reason where a mistake is costly, and add `merged` where dependents need the code on the target branch. Don't add item-level gates: where to stop and check in is the operator's call (checkpoints);
  - declare `verify` commands for every acceptance criterion a command can check, when `plan format` lists the key;
  - until `plan format` lists scope keys, serialize items that would touch the same files with a `depends` edge;
  - in a revised plan, keep existing IDs, use `new-<n>` keys for new items and set `base`;
  - before handing the plan back, run `shogen plan import <file>` (dry run) and fix every error.
- **Install is the operator's job:** copy or symlink the skill into the user-level skills folder (`~/.claude/skills/shogen-plan/`), or into a repo if wanted. Shogen itself doesn't write it anywhere (see the `SHOGEN_HOME` constraint).

#### Acceptance criteria

- A test checks that every key the importer accepts appears in `plan format` output, with its allowed values.
- The example plan printed by `plan format` imports (dry run) with zero errors.
- A test runs `--help` for every `shogen` command the skill names.
- Operator check: in a fresh session with the skill installed, ask for a small plan and import it; record how many errors the first dry run had as a note on this item.

### T-25: Verify check and evidence

```yaml
id: T-25
summary: "Verify check: Shogen runs each item's declared commands and records the evidence"
model: advanced
depends: [T-11, T-21]
track: core
triage: ready
risk: high
risk_reason: "a wrong pass lets unverified work through as accepted"
```

Verification evidence comes from the execution environment, not from the handoff (charter: "Evidence, not narrative"; success measure 18; ideas I-3).

- **Plan format:** a new item key `verify`: a list of commands, each a string split into argv with POSIX word rules (quotes and backslashes; no expansion, pipes or redirects) and run without a shell. Example: `verify: ["cargo test -p shogen", "cargo clippy --all-targets -- -D warnings"]`. Declaring `verify` adds the `verify` check to the item's checks. The key is a row in T-6's key table, so `plan format` prints it.
- **`shogen verify <id>`** runs each declared command in turn as a child process in the item's repo (in Stage 2, its worktree; in a non-repo project, the registered dir or cwd, skipping git HEAD and clean-tree checks), with a timeout (default 10 minutes, `--timeout`). Each child runs in its own process group (`process_group(0)` on Unix) and timeout kills `-pgid` so grandchild processes (such as test binaries spawned by `cargo test`) cannot hold pipes open and hang Shogen. It records one `verified` event per command: the argv, exit code, duration, HEAD (null in non-repo projects), whether the tree was clean, the actor, and the last 8 KB of combined stdout and stderr. It exits 0 when every command passed, otherwise 5 with `verify_failed`, listing the failures.
- **Ad hoc runs:** `shogen verify <id> -- <argv...>` runs and records one command. Ad hoc runs show in `plan report` as evidence but never satisfy the check.
- **Registers the `verify` check:** passes when, for every declared command, the latest recorded run at the item's done HEAD exited 0 on a clean tree (or, in a non-repo project, the latest recorded run after the item was claimed exited 0). Pending when a declared command has no matching run; failed when its latest matching run failed.
- **Who runs it:** in Stage 1 the agent, as part of the protocol (commit, `shogen verify <id>`, then `done`; T-7's generated protocol gains the step). In Stage 2 the runner runs it after `done` when the session didn't.
- **Slice:** section 1 lists the item's declared commands with their latest recorded status.
- **`plan report` (T-21):** each item's recorded runs sit next to its handoff's `Verification` lines. Flagged: a handoff claiming a pass for a command whose latest recorded run failed; high-risk items with no recorded run; accepted items whose `verify` check was waived.

#### Acceptance criteria

- Integration tests in a temp repo: a passing and a failing command, a timeout, a command with quoted arguments, a dirty tree (recorded, but doesn't pass the check), and a run at an older HEAD (doesn't count).
- A `|` in a declared command reaches the program as a literal argument (no shell).
- The check is pending, passed and failed in the right cases; an item without `verify` has no `verify` check.
- The output tail is capped at 8 KB.
- A `plan report` snapshot (text and JSON) on a fixture where a handoff claims a pass that the recorded run contradicts shows the mismatch.

### T-27: TUI spike

```yaml
id: T-27
summary: "One-hour TUI spike comparing plan renderings and run controls over fake data"
model: standard
track: board
triage: ready
```

One hour, throwaway. ratatui over fake data: click to select, click to expand, scroll, a mouse-capture toggle, and a test over Sidecar on the iPad. Spend most of the hour comparing renderings of the same fake plan for the Stage 2 plan overview and monitor:

- a **graph gutter** like `git log --graph`: a list with rails on the left showing where the plan branches, and the done prefix collapsed to a count;
- a **plan strip** above it: one glyph per item, grouped by wave (`✓✓✓✓✓ ● ○○ ○`);
- minimal **kanban columns**, for comparison;
- the **run controls** on the plan overview (fake ones): click an item or a wave gap to set a checkpoint, and an auto toggle.

Record which rendering read best, and what was awkward, as notes on this item. This needs nothing else and can happen any time.

### OP-2: Code review experiment

```yaml
id: OP-2
summary: "Run the code reviewer by hand on both harnesses before any dispatch code"
kind: operator
depends: [T-17]
track: code-review
triage: backlog
```

Run the reviewer by hand with each harness's headless command (Claude Code `-p`; OpenCode `run --agent`). Prove the reviewer prompt and the `findings submit` loop before any dispatch code is written. Record each run's outcome as a note.

### OP-3: Port harness commands to Shogen

```yaml
id: OP-3
summary: "Make /next, /land and /review thin wrappers over Shogen"
kind: operator
depends: [OP-1]
track: core
triage: ready
```

Operator task. The existing Claude Code commands `/next`, `/land` and `/review` become thin wrappers over Shogen, so the same habits write into the store.

- **`/next`** keeps its preflight checks (on `main`, clean tree, tests green), then runs `shogen next` and `shogen prompt <id>`. Until T-11's `merged` check is on this plan, it tells the implementing agent to commit and stop, without running `shogen done`.
- **`/land`** merges, then runs `shogen done <id> --handoff -` with the handoff taken from the branch's last commit body. That makes done mean "landed on main" until the `merged` check takes over (T-11, first real use); after that, the agent can run `done` itself. Keep the `Shogen-Item` trailer, and add `Review-findings: <n> blocking, <n> minor, <n> disputed` so success measure 8 has data before T-17.
- **`/review`** writes each finding as `shogen note <id> --kind finding` until T-17; after that it is the manual code review, submitting findings with `shogen findings submit`.
- **Keep the commands thin:** take the handoff template and protocol from Shogen's output, never from a copy inside the command.
- **Stay serial** until Stage 2 worktrees: `/next` assumes one checkout on `main`, so don't run two packages at once even when the waves allow it.
- Optional shell function to start a session in one step: `claude "$(shogen prompt <id>)"`.
- This is a trial run for Stage 2 launchers. Record as notes on both Claude Code and OpenCode: (a) whether each harness follows the prompt better from argv or stdin, (b) what streaming output flags (such as `--output-format stream-json --verbose`) are needed so healthy long-running headless sessions grow their log file instead of buffering until exit (required for Stage 2 liveness), and (c) exact behavior when a tool is outside `--allowedTools` in headless mode.

## Later (backlog)

Deferred in revision 7 (ideas I-11). These are imported with triage `backlog`, so they are tracked in Shogen but never dispatched until the operator triages them ready. Pick one up when real use shows the need, and revise its spec first.

### T-12: Capture and inbox

```yaml
id: T-12
summary: "Capture with provenance, an inbox and bulk triage"
model: lightweight
depends: [OP-1]
track: core
triage: backlog
```

`add --from <id>` records provenance (a `from` edge); `add` works from any directory via `default_project`; the `untriaged` state returns, with an Inbox column, `list --inbox` and bulk triage. Read `default_project` from `config.toml` as part of resolution (already done in T-2) and add `shogen config set default_project <name>`.

#### Acceptance criteria

- Capture from outside any repo lands in the default project with provenance shown in `show`.

### T-13: Export

```yaml
id: T-13
summary: "Export items and plans as Markdown; exported plans re-import cleanly"
model: standard
depends: [OP-1]
track: core
triage: backlog
```

`export <id|plan> --to <path>`: writes Markdown to a file with a header saying it is a snapshot as of a date and that current state lives in Shogen. T-8's stdout `plan export <plan>` already handles the plan edit-and-reimport loop (and shell redirection); this package adds explicit `--to <path>` file exports for single items, PR bodies (Stage 2), ADRs and references (Stage 4). This is the only verb that writes outside `SHOGEN_HOME`.

#### Acceptance criteria

- Exporting a plan, then importing the export into a scratch store, produces the same items, edges, checks, verify commands and risk keys.

### T-14: Editor round trips

```yaml
id: T-14
summary: "$EDITOR round trips for handoffs and edits"
model: lightweight
depends: [OP-1]
track: core
triage: backlog
```

`--handoff -` with stdin on a TTY opens `$EDITOR` with the template prefilled; `edit <id>` with no flags opens an item created with `add` as Markdown. When the editor is closed without saving, nothing changes.

#### Acceptance criteria

- Tests use a fake `$EDITOR` script that writes known content.

### T-16: References

```yaml
id: T-16
summary: "Project reference docs, linked from items and inlined into slices"
model: standard
depends: [OP-1]
track: context
triage: backlog
```

(5.17) `ref add/edit/append/show/list`, `refs: [R-n]` links on items and plans, inline vs pointer in slices, and a size warning. Settle the link-override syntax (`R-3!inline`) before building. This package adds the `refs` key to plan and item YAML; until it lands, the importer rejects `refs` as an unknown key, and specs cite design sections inline.

**First real use:** load `docs/DESIGN.md` as references, split by topic (data model, lifecycle and overrides, slice, code review and remediation, git and automation, and so on) so each is small enough to inline. Don't add section anchors. Then add `refs:` to this plan's open items, re-import (T-8) and check the slices against the size budget. Once every open item links the references it needs, `docs/DESIGN.md` can leave the repo. The charter (`docs/SCOPE.md`) stays.

### T-18: Decision records and decision requests

```yaml
id: T-18
summary: "Decision records and non-blocking decision requests"
model: advanced
depends: [T-10]
track: context
triage: backlog
```

(5.8, 5.9) Decision records with status and scope, retrieved along the scope chain in slices. Agents propose; the operator accepts. This package adds the `decisions: [D-n]` key to plan and item YAML.

- **Decision requests don't block by default.** A request records the question, options, the agent's recommendation and the assumption it is proceeding on, and appears in the attention queue while work continues. An `assumption` note can be promoted to a request in one command.
- Only the operator can mark a request `--blocking`, which keeps the item from being dispatched until the request is answered.
- Resolving a request offers "record as decision".

### T-19: Operator guard and session parents

```yaml
id: T-19
summary: "Operator guard, a deny-rule snippet and parent session labels"
model: standard
depends: [T-9, T-10]
track: core
triage: backlog
```

(5.9) Operator verbs require `--operator` or an interactive confirmation. Ship the deny-rule snippet for harness configs. Session labels gain optional parents (`orch-1/worker-3`). The `sessions` table itself arrives with the runner (PLAN-2), which records every launch.

### T-24: Next-step hints

```yaml
id: T-24
summary: "Next-step hints at the end of every command's output"
model: standard
depends: [OP-1, T-21, T-23]
track: core
triage: backlog
```

No command leaves a user or agent at a dead end. A result may carry up to two next steps, each a command and a short reason. Text output ends with one `next:` line; JSON gains a `next_steps` array of `{command, why}`. Hints are computed from state and only name commands that exist in this build.

- `init`, or `status` on a project with no items: `shogen plan format` (to write a plan) and `shogen add "<title>"`.
- `status` with ready items: `shogen prompt <next id>`. With a plan awaiting approval: `shogen plan report <plan>`, then `shogen approve <plan>`.
- `plan import` dry run with no errors: the same command with `--apply`. With errors: none. After `--apply`: `shogen plan activate <plan>`.
- `plan activate`: `shogen next`.
- `done`: `shogen plan report <plan>` when this item completed its plan.
- `status` outside any project is unchanged: the exact message, no hint, exit 0.

#### Acceptance criteria

- Snapshot tests (text and JSON) cover each case above; existing snapshots are re-pinned.
- A test runs `--help` for every command any hint can name.

### T-26: Project maintenance and doctor

```yaml
id: T-26
summary: "Project maintenance commands and doctor"
model: lightweight
depends: [OP-1]
track: core
triage: backlog
```

`project move-repo`, `project remove-repo`, `--reassign`, and `doctor`. `doctor` extends `store info`: missing repo and directory paths (each with the fix command), the store's `user_version` and size, the age of the latest backup, and (once launchers exist) each launcher's binary.

#### Acceptance criteria

- `doctor` output is snapshot-tested on a store with one missing path.

## Reference: plan format v0

The importer's rules. Stage 0 decision; revisit after the first real use. Once T-23 lands, `shogen plan format` prints the current rules from the importer's own key table, and this section is history.

- The first `#` heading is the plan title.
- The first fenced `yaml` block before any `##` heading is the plan metadata. `id` is required. Optional keys:
  - `track`;
  - `checks`: the plan's own checks, which must pass for the plan to be complete once every item is accepted. Default `[operator]` once T-9 lands (you approve the plan after `plan report`), `[]` before;
  - `item_checks`: the default checks for the plan's items. Default: the project default (`[commit]` in a repo-attached project once T-11 lands, otherwise `[]`);
  - `merge_target`: the branch the `merged` check looks at. Default `main`;
  - `base`: integer, the store version this file was revised from; omitted on a first import.

  `scope`, `after` and `max_parallel` arrive with the runner (PLAN-2). `refs` and `decisions` arrive with T-16 and T-18, for plans and items alike. Until then they are unknown keys.
- `## Goal`, `## Constraints`, `## Non-goals` and `## Success criteria` (matched case-insensitively) are the plan header, stored as Markdown.
- An item starts at any `### <ID>: <Title>` heading where `<ID>` matches `^(T|OP)-[0-9]+$` (from T-8, a revised plan may also use `new-<n>` keys for new items). The first fenced `yaml` block after it is the item's metadata, and its `id` must equal the heading ID. The text after that block is the spec, up to `#### Acceptance criteria` or the next heading of level 3 or above. The list under `#### Acceptance criteria` holds the criteria. Other `####` subsections stay part of the spec.
- Item keys:
  - `id` (required);
  - `summary` (optional): one line, at most 120 characters, saying what the item delivers. Listings show it after the title;
  - `kind` (`task` | `operator`, defaulting from the prefix: `T-n` → `task`, `OP-n` → `operator`; a mismatch between prefix and `kind` is a validation error). An `operator` item is a task only the operator does, such as the cutover; the runner never dispatches it;
  - `depends` (a list of item IDs, such as `[T-1, T-2]`). Every dependency waits until its upstream is accepted: done, with every check passed or waived;
  - `checks` (a list of check names; overrides the plan's `item_checks`). Kinds: `commit` and `merged` (T-11), `code-review` (T-17), `verify` (T-25). A name this build doesn't implement is an error. `operator` is a plan check only (the end-of-plan approval); on an item it is an error, since stopping to review an item is the operator's call (a checkpoint);
  - `verify` (T-25): a list of commands Shogen runs and records as evidence; declaring it adds the `verify` check;
  - `risk` (`high`, the only value; omit for normal risk) and `risk_reason` (required with `risk`: one line, such as "touches auth");
  - `track`; `triage` (`ready` | `backlog`, default `ready`);
  - `model` (`lightweight` | `standard` | `advanced` | `frontier`, optional: the recommended implementer class, see "Reference: model classes").

  `touches` arrives with the runner (PLAN-2). Unknown keys or values are an error. Defaults are resolved at import and stored with each item.
- Everything else is ignored. A `###` heading that looks like an item but doesn't match the pattern produces a warning.

Example item:

````markdown
### T-3: Title

```yaml
id: T-3
summary: "One line on what this delivers"
model: standard
depends: [T-1, T-2]
checks: [merged]
track: core
risk: high
risk_reason: "migrates real data"
```

Prose spec.

#### Acceptance criteria

- First criterion.
````

(T-3 starts once T-1 and T-2 are accepted. Once T-3 is done, its own dependents wait until it has landed on the merge target.)

## Reference: schema v1 (bootstrap)

Migration 1. Edited in place until cutover (T-22 is the last edit); append-only after that. Times are RFC 3339 UTC text with milliseconds. Edges carry no foreign keys because their targets can be items or plans; T-3's validator enforces them.

```sql
CREATE TABLE projects (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE,
  created_at  TEXT NOT NULL
);

CREATE TABLE repos (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  path        TEXT NOT NULL UNIQUE,          -- canonical main repo root
  label       TEXT NOT NULL,
  created_at  TEXT NOT NULL,
  UNIQUE (project_id, label)
);

CREATE TABLE dirs (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  path        TEXT NOT NULL UNIQUE,
  created_at  TEXT NOT NULL
);

CREATE TABLE plans (
  project_id       INTEGER NOT NULL REFERENCES projects(id),
  id               TEXT NOT NULL,            -- PLAN-1
  title            TEXT NOT NULL,
  status           TEXT NOT NULL,            -- draft|active (awaiting_approval and complete are derived)
  checks           TEXT NOT NULL DEFAULT '[]',    -- JSON array: the plan's own checks (resolved at import)
  item_checks      TEXT NOT NULL DEFAULT '[]',    -- JSON array: default checks for its items (resolved at import)
  merge_target     TEXT,                     -- branch for the merged check; NULL = main
  goal             TEXT NOT NULL DEFAULT '',
  constraints      TEXT NOT NULL DEFAULT '',
  non_goals        TEXT NOT NULL DEFAULT '',
  success_criteria TEXT NOT NULL DEFAULT '',
  track            TEXT,
  created_at       TEXT NOT NULL,
  updated_at       TEXT NOT NULL,
  PRIMARY KEY (project_id, id)
);

CREATE TABLE plan_versions (
  project_id    INTEGER NOT NULL,
  plan_id       TEXT NOT NULL,
  version       INTEGER NOT NULL,              -- assigned by the store, in import order
  base_version  INTEGER,                       -- the file's declared base; NULL when absent
  source_path   TEXT,
  source_sha256 TEXT NOT NULL,
  source_text   TEXT NOT NULL,
  imported_at   TEXT NOT NULL,
  PRIMARY KEY (project_id, plan_id, version),
  FOREIGN KEY (project_id, plan_id) REFERENCES plans(project_id, id)
);

CREATE TABLE items (
  project_id          INTEGER NOT NULL REFERENCES projects(id),
  id                  TEXT NOT NULL,         -- T-12, OP-1
  kind                TEXT NOT NULL,         -- task|operator
  title               TEXT NOT NULL,
  summary             TEXT,                  -- one line, at most 120 characters; NULL = none
  spec                TEXT NOT NULL DEFAULT '',
  criteria            TEXT NOT NULL DEFAULT '',
  state               TEXT NOT NULL,         -- open|in_progress|done|cancelled (accepted is derived)
  triage              TEXT NOT NULL,         -- ready|backlog (untriaged returns with T-12)
  checks              TEXT NOT NULL DEFAULT '[]',    -- JSON array of check names (resolved at creation)
  risk                TEXT,                  -- high; NULL = normal
  risk_reason         TEXT,                  -- required when risk is set (validator)
  track               TEXT,
  model_class         TEXT,                  -- lightweight|standard|advanced|frontier; NULL = none
  owner               TEXT,                  -- current claim; cleared by release
  claimed_at          TEXT,                  -- current claim; cleared by release
  source_plan_version INTEGER,               -- set for plan-sourced items; edit refuses them
  created_at          TEXT NOT NULL,
  updated_at          TEXT NOT NULL,
  PRIMARY KEY (project_id, id)
);
-- No done_at (revision 4): when an item was done comes from its latest `done` event.
-- No stored acceptance (revision 5): check results come from events (approved, check_waived, verified),
-- code review packages and read-only git, and are evaluated on read.
-- No review_mode, priority, tags or locally_edited (revision 7).

CREATE TABLE edges (
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  from_id     TEXT NOT NULL,
  to_id       TEXT NOT NULL,
  type        TEXT NOT NULL,                 -- closed vocabulary: depends|plan (bootstrap)
  attrs       TEXT NOT NULL DEFAULT '{}',    -- plan: {"ord":3}; depends: {} (no attributes since revision 3)
  created_at  TEXT NOT NULL,
  PRIMARY KEY (project_id, from_id, to_id, type)
);
CREATE UNIQUE INDEX edges_one_plan_per_item ON edges(project_id, from_id) WHERE type = 'plan';
CREATE INDEX edges_by_target ON edges(project_id, to_id, type);

CREATE TABLE notes (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL,
  item_id     TEXT NOT NULL,
  kind        TEXT NOT NULL,                 -- handoff|progress|finding|gap|assumption|rejection (rejection: written by reopen, T-9)
  subkind     TEXT,                          -- handoff: done|release
  body        TEXT NOT NULL,
  author      TEXT NOT NULL,
  created_at  TEXT NOT NULL,
  FOREIGN KEY (project_id, item_id) REFERENCES items(project_id, id)
);

CREATE TABLE events (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  subject_id  TEXT,                          -- item or plan ID; NULL for project-level
  kind        TEXT NOT NULL,                 -- created|edited|claimed|released|done|approved|check_waived|verified|triaged|edge_added|imported|...
  actor       TEXT NOT NULL,
  payload     TEXT NOT NULL DEFAULT '{}',
  created_at  TEXT NOT NULL
);
CREATE INDEX events_by_subject ON events(project_id, subject_id, id);

CREATE TABLE id_counters (
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  prefix      TEXT NOT NULL,                 -- T|OP|PLAN
  next        INTEGER NOT NULL,
  PRIMARY KEY (project_id, prefix)
);
```

## Reference: model classes

Each item's `model` key recommends a class for the **implementer**. Code reviews default to `advanced` across the whole project. The classes are stable and relative to the lineup of the day; the mapping to actual models below is the only place model names appear, and it moves to `config.toml` when launchers exist (Stage 2).

| Class | Use for | Current model (2026-11) |
|---|---|---|
| `frontier` | Rarely needed for implementation. Planning passes or code reviews where maximum quality is worth the cost | Claude Fable 5.2 |
| `advanced` | Packages that set patterns later code copies (T-1), correctness cores (derived state, lifecycle, re-import, waivers, verification), parsers, and text other models read (the slice) | Claude Opus 5.5 |
| `standard` | Well-specified work on top of established patterns, where the compiler and tests catch most mistakes | Claude Sonnet 5.5 |
| `lightweight` | Small, tightly specified packages. These double as the cheap-model experiment (success measure 7): run them from `shogen prompt` alone and record how it went as a note | Claude Haiku 5.5 |

Operator items (OP-1, OP-2, OP-3) have no `model` key, because no agent implements them. If a `lightweight` item fails, re-run it on `standard` and record a `gap` note explaining what the slice was missing. That's the signal the slice needs work, not just a bigger model.

**Model class and risk are separate signals.** The model class tracks difficulty: who should execute. `risk` tracks consequences: how much checking the result gets. A parser can be hard but low-risk because tests catch it; a small change to auth can be easy but high-risk. You still pick the model when you assign.

## Reference: parallelism in this plan

Computed from `depends` (the same rules T-4 implements); this table is the expected output for T-7's test. Waves include backlog items, which aren't ready until triaged.

| Wave | Items |
|---|---|
| 0 | T-1, T-27 |
| 1 | T-2 |
| 2 | T-3 |
| 3 | T-22 |
| 4 | T-4, T-6 |
| 5 | T-5 |
| 6 | T-7 |
| 7 | OP-1 |
| 8 | T-8, T-9, T-11, T-12, T-13, T-14, T-15, T-16, T-21, T-23, T-26, OP-3 |
| 9 | T-10, T-17, T-20, T-24, T-25 |
| 10 | T-18, T-19, OP-2 |

Independence beyond the waves: T-6 can also run alongside T-5, and T-27 can run alongside anything. Before cutover, the only real parallel pair is T-6 with T-4 or T-5. After cutover, most of the ready items in wave 8 are independent, but watch two collisions and add a `depends` edge if they bite: T-8 and T-23 both touch the importer's key table (`new-<n>` keys), and T-25 adds the `verify` key to the same table, so keep it apart from both. Until Stage 2, OP-3 keeps everything serial anyway.

## Reference: conventions

**Exit codes** (stable; agents and orchestrators branch on them):

| Code | Meaning | Example error codes |
|---|---|---|
| 0 | success | |
| 1 | internal or unexpected error | `store_io`, `migration_failed` |
| 2 | usage or configuration error | `usage` (clap), `bad_ref`, `dev_home_unset` |
| 3 | not found | `no_project`, `item_not_found` |
| 4 | refused by state | `not_ready`, `already_claimed`, `invalid_transition`, `reimport_unsupported`, `plan_owned`, `operator_only` |
| 5 | validation failed | `cycle`, `plan_invalid`, `empty_handoff`, `repo_owned`, `check_unknown`, `check_plan_only`, `verify_failed` |

**Actor** for events and notes: `--as`, else `SHOGEN_SESSION`, else `operator`.

## Roadmap after this plan (not imported)

Each becomes its own small plan when the previous stage passes its go/no-go (charter section 6).

- **PLAN-2, the runner and monitor (Stage 2):**
  - **The runner as one deterministic step** (ideas I-5): `shogen run --once [--plan p]` reads a snapshot, the config and the current time, decides, records each decision with its reasons, then acts. `--watch` repeats it; `--dry` decides without recording or acting; `shogen why <id>` explains an item from its decisions. An item becoming accepted dispatches its newly ready dependents. A failed check reopens the item with a rejection note, up to the round cap, then goes to the attention queue.
  - **Auto and checkpoints, both stored** (replace revision 5's manual and auto modes, and holds): each plan has an auto selection the operator can switch at any time; a newly activated plan starts with the last selection in the project (off the first time), and `step` dispatches one item while auto is off. Checkpoints are rows the operator sets or clears at any time, on an item or between two waves, and they carry across runs until reached. Reaching one pauses the whole plan (the selection is unchanged), clears the checkpoint, shows the stage report and a test worktree pinned to the hub commit at that moment; resuming is one action. Other plans keep running. Every change is an event, so stops are explained like any other decision. The runner never dispatches an operator item.
  - **Interactive launches:** `shogen launch <id>` claims a ready item, creates its worktree and runs the launcher's interactive form in the foreground of your terminal; from the TUI, the TUI suspends until the session exits. No tmux.
  - **Plan keys:** `scope` and item `touches` (I-4: overlapping scopes never run at once; unscoped items overlap everything), `after: [PLAN-n]` (I-8: the plan's items wait until that plan is complete), `max_parallel` (I-6).
  - **Headless launches on both harnesses** (design 5.13): child processes in Shogen's worktrees, logs under `~/.shogen/runs/`, and a `sessions` table recording each launch's exact argv, injected prompt, pid and log path. Stall detection from events and log growth (I-7). OP-3's notes feed the launcher design.
  - **Stage report:** `plan report --through <id|wave:N>` limits T-21's report to that item's transitive upstream (or waves 0 to N), and `--since <id|wave:N>` drops what an earlier checkpoint covered, so a checkpoint shows the report for its own stage.
  - **Verification, code review and remediation dispatch:** the runner runs `shogen verify` after `done` when the session didn't, dispatches an automated code review for items with the `code-review` check, and re-dispatches remediation when blocking findings reopen an item. All of it follows the plan's auto like any other work; there is no separate setting.
  - **Branches:** hub-and-spoke by default. Each plan gets a hub branch; each item gets a spoke branch cut from the hub's tip once its dependencies have merged, and merges back into the hub when its other checks pass, with `merge_target` set to the hub. A single linear branch is the simple mode for serial plans. The hub reaches `main` through a PR the operator merges.
  - **Merging:** Shogen may merge only into hub branches it created, never into `main` or the operator's checkout (design 5.16). A conflict leaves the `merged` check failed and becomes a fix item or an attention card; agents never resolve conflicts silently.
  - **TUI:** a plan overview (waves, gates, scopes, high-risk items, overlaps with other active plans) where you click checkpoints, switch auto on or off, resume, and step, plus an interactive session on a ready item; and a read-only monitor with plan strips, a roster sorted needs-you first, and the attention queue. Informed by T-27.
  - **Build order** (the exit test stays the whole stage): (1) a serial runner on one plan, with auto, step and checkpoints, headless on Claude Code, in a worktree; (2) parallel dispatch with scopes, hub branches and merging; (3) the TUI plan overview, run controls and monitor; (4) OpenCode launchers and interactive launches; (5) several plans at once (`after`, `max_parallel`); (6) push and draft PR. Each step is usable on its own, so real runs start at step 1.
- **PLAN-3, the board (Stage 3):** intervention, triage and assignment from the TUI's cards; attaching to running headless sessions.
- **Later, on evidence (Stage 4):** the planning loop (revision links, `impact`, `context --planning`, plan tree view), and the backlog items above as real use asks for them.

**Stage 1 exit (from the charter):** a week of real game and site work on Shogen. Continue only if errors and handoffs are clearly better (charter section 9).

## Open questions for this plan

1. ~~**Plan IDs across plans.**~~ Resolved in revision 2: existing items keep their literal IDs, and new items in a revised plan use `new-<n>` keys that Shogen maps to real IDs at import (T-8).
2. **YAML crate:** whichever maintained fork T-6 picks.
3. ~~**Default triage.**~~ Resolved in revision 7: imported items default to `ready` (the draft plan gates them until activation); `add` creates `backlog` items.
4. **Empty slice sections:** omitted (current) vs always shown with "(none)" for predictability on small models. Check during the T-7 operator test.
5. **Code review default after OP-2:** whether high-risk items get `code-review` in their checks by default.
6. **Per-dependency waits:** every dependency waits for its upstream to be accepted. If real use needs one dependent to start at done while another waits for acceptance, that is the evidence for an option on the edge.
7. **Skill installation:** the `shogen-plan` skill ships in this repo and the operator installs it. Whether Shogen should ever install it itself (a write outside `SHOGEN_HOME`) stays open.
8. **Merge target default:** `main`, or the repo's default branch detected by T-11. Settle when T-11 is built.
9. ~~**More check kinds.**~~ Resolved in revision 7: `verify` (T-25).
10. **Verify limits:** the output tail size and the default timeout (8 KB and 10 minutes to start), and whether long-running commands need a separate limit.
