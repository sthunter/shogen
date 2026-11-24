# Shogen Stage 1: bootstrap and agent loop

```yaml
id: PLAN-1
track: core
```

> **How to read this document.** It is both a human-readable plan and the first file Shogen will import (`shogen plan import`). The importer reads the title, the plan metadata block above, the `Goal`, `Constraints` and `Non-goals` sections, and every `### <ID>: <Title>` heading followed by a `yaml` block. Everything else, including this note and the reference sections at the end, is commentary the importer ignores.
>
> Design reference: `docs/SCOPE.md` (scope v3.5). Section numbers like (5.5) refer to it. Where the scope and this plan differ, this plan wins for implementation.
>
> Status: 2026-11-23, draft v1.

## Goal

Get a local store and CLI good enough that Shogen tracks its own development, then finish the Stage 1 agent loop from inside Shogen. WP-1 to WP-7 are built the conventional way, with this file as the plan. T-1 is the cutover: this file is imported, and every later session starts from `shogen prompt <id>`. Everything after T-1 is deliberately coarse; it is refined inside Shogen as real use shows what matters.

## Constraints

- Shogen opens no network connections and links no networking or async runtime crates (no tokio, reqwest, hyper). Child processes such as `git` are run with an argv list, never through a shell.
- Shogen writes only under `SHOGEN_HOME` (default `~/.shogen`). It writes nothing into any repo until the explicit `export` verb exists.
- One SQLite file. Every mutation and its event row are written in the same transaction.
- Derived state (ready, blocked, columns, next) is computed on read, never stored.
- The library crate has no dependency on clap or any terminal library. The CLI parses arguments and renders results; it never writes SQL.
- Every command supports `--json`. JSON shapes are a contract and are snapshot-tested.
- Commands that create things are idempotent where the scope says so, and print exactly what they wrote.
- Debug builds never touch the real store (WP-1).

## Non-goals

- The board (TUI). Only the one-hour spike (T-2) happens during this plan.
- Worktrees, tmux, launchers and review dispatch (Stage 3).
- Revision plans, `impact`, `context --planning` (Stage 4).
- Re-import rules before cutover. Bootstrap import is create-only.
- `$EDITOR` round trips before cutover. Agents pass text on stdin.

## Bootstrap (before cutover)

### WP-1: Skeleton, store and migrations

```yaml
id: WP-1
model: advanced
review: agent+operator
track: core
tags: [bootstrap]
```

Create the cargo package and the plumbing every later package sits on.

- **Package:** `shogen`, one package with `src/lib.rs` and `src/main.rs`, edition 2024. Module layout as in `CLAUDE.md`.
- **Dependencies for this package:** clap (derive), rusqlite (`bundled`), serde, serde_json, thiserror, anyhow (binary only), jiff, dirs, toml. Dev: assert_cmd, predicates, tempfile, insta (`json` feature).
- **Home:** `SHOGEN_HOME`, else `~/.shogen`. Created with mode 0700 on first use. `store.db`, `config.toml` and `backups/` live there.
- **Dev store guard:** in debug builds (`cfg(debug_assertions)`), refuse to run when `SHOGEN_HOME` is unset, with the message `debug build: set SHOGEN_HOME to a scratch directory`. Add `.cargo/config.toml` with `[env] SHOGEN_HOME = { value = ".dev-home", relative = true }` so `cargo run` and `cargo test` get a scratch home, and add `.dev-home/` to `.gitignore`.
- **Connection:** WAL journal, `foreign_keys = ON`, `busy_timeout = 5000`, `synchronous = NORMAL`. All writes go through one helper that opens a `BEGIN IMMEDIATE` transaction and takes a closure.
- **Migrations:** an ordered list of SQL files embedded with `include_str!`, tracked with `PRAGMA user_version`. Before applying any migration to an existing non-empty store, run `VACUUM INTO '$SHOGEN_HOME/backups/store-v<from>-<timestamp>.db'`. Migration 1 is the whole bootstrap schema (see "Schema v1" below). Until cutover, edit migration 1 in place instead of adding new ones.
- **Output:** a global `--json` flag. Every command returns a result type that implements `Serialize` and a small `Render` trait for text, so text and JSON always come from the same value.
- **Errors:** one typed error enum in the library, each variant with a stable string code. The binary maps codes to exit codes (table under "Conventions" below). In `--json` mode, errors print `{"error": {"code": ..., "message": ..., "details": ...}}` to stdout, so agents read a single stream.
- **`shogen` with no arguments** prints short agent-oriented usage (placeholder text now, finalized in WP-7). `shogen --version` works.

#### Acceptance criteria

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
- On a fresh home, the first command creates the directory (0700) and a store at `user_version = 1`.
- Opening a store at an older version writes a backup before migrating (test with a throwaway second migration in a test-only list).
- A debug build with `SHOGEN_HOME` unset exits non-zero with the guard message.
- Two threads each writing 200 rows through the write helper both finish without `SQLITE_BUSY` errors.
- A snapshot test pins the JSON error shape.

### WP-2: Projects and resolution

```yaml
id: WP-2
model: standard
depends: [WP-1]
review: agent+operator
track: core
tags: [bootstrap]
```

Projects own everything; repos and directories are optional attachments used for lookup (5.10).

- **Commands:** `init [<name>]` (creates the project; when run inside a git repo, also attaches that repo; the name defaults to the repo directory name, slugified); `project create <name>`; `project add-repo [<path>] --project <name> [--as <label>]`; `project add-dir <path> --project <name>`; `project list`; `project show <name>`. Leave `move-repo`, `remove-repo` and `doctor` for WP-15.
- **Names:** `[a-z0-9][a-z0-9-]*`. Labels default to the repo directory name.
- **Repo paths** resolve to the main repo root: run `git rev-parse --path-format=absolute --git-common-dir` and take its parent, so a worktree resolves to its main repo. Canonicalize all stored paths.
- **Resolution order:** `--project` → `SHOGEN_PROJECT` → the registered repo or directory that contains the current directory (longest match wins; worktrees resolve through the main repo) → `default_project` in `config.toml` → error `no_project`.
- **Rules:** a repo belongs to exactly one project (attaching it to a second one fails with `repo_owned`; `--reassign` comes later). Commands are idempotent: repeating one prints `already registered: ...` and writes nothing. Every write prints exactly what it wrote.
- Expose resolution as one library function that the CLI and, later, the board both call.

#### Acceptance criteria

- A table-driven test covers every step of the resolution order, including the precedence between steps.
- An integration test creates a real repo and a `git worktree` in a temp dir; running from inside the worktree resolves to the project.
- Running `init` twice writes no new rows the second time and says so.
- Attaching a repo already owned by another project fails with `repo_owned` and names the owner.

### WP-3: Items, edges and events

```yaml
id: WP-3
model: standard
depends: [WP-2]
review: agent+operator
track: core
tags: [bootstrap]
```

The graph: nodes, typed references and the event log (5.1).

- **IDs** are project-scoped: `WP-<n>` for work packages, `T-<n>` for todos, `PLAN-<n>` for plans. Allocate from `id_counters`; when a literal ID is inserted (import), bump the counter past it.
- **`add "<title>"`**: `[--kind todo|wp]` (default `todo`), `[--spec -|<text>]`, `[--criteria -|<text>]`, `[--depends <ref>,...]`, `[--plan PLAN-n]`, `[--track t]`, `[--tag t]...`, `[--priority n]`, `[--model lightweight|standard|advanced|frontier]`. New items are `open` and `untriaged`.
- **Dependency refs** use one syntax everywhere (CLI, plan files, JSON): `WP-3` means `until: done`; `WP-3@accepted` means `until: accepted`.
- **`edit <id>`**: `--title`, `--spec -`, `--criteria -`, `--track`, `--tag`/`--untag`, `--priority`, `--model`, `--add-depends`, `--remove-depends`. Editing an item that came from a plan sets `locally_edited = 1` (conflict handling is WP-8).
- **`list`**: filters `--state`, `--triage`, `--plan`, `--track`, `--tag`, `--model`; a compact table (ID, state, triage, title, track).
- **`show <id> --raw`**: every field plus outgoing and incoming edges. (Plain `show` becomes the context slice in WP-7.)
- **Edge validation** lives in one module with a closed vocabulary of `(type, from_kind, to_kind)`. Bootstrap types: `depends` (item → item) and `plan` (item → plan, with an `ord` attribute). It checks that the target exists in the same project, that there are no self-edges and no cycles in `depends`. A rejected cycle error prints the path, e.g. `WP-3 → WP-5 → WP-3`.
- **Events:** every mutation writes at least one event row in the same transaction. Actor: `--as`, else `SHOGEN_SESSION`, else `operator`.

#### Acceptance criteria

- A cycle is rejected with the full path; unknown targets and edges across projects are rejected.
- IDs allocate per project and per prefix; inserting a literal `WP-40` makes the next allocated ID `WP-41`.
- Every mutating command writes events (a test asserts the event count per command).
- `list` filters compose; a snapshot test pins `show --raw --json`.

### WP-4: Derived state

```yaml
id: WP-4
model: advanced
depends: [WP-3]
review: agent+operator
track: core
tags: [bootstrap]
```

Ready, blocked and next. This is the main correctness claim (success measure 1), so it gets the most tests.

- **Compute in Rust, not in SQL views.** Load a project snapshot (items, edges, plans) and run pure functions over it. The CLI and the board share one implementation, and it is testable without a database.
- **Readiness** returns `ready: bool` plus one line per precondition (each `ok` or not, with text), which the slice prints as-is (5.5 item 4):
  - the state is `open`;
  - triage is `ready`;
  - the item has no plan, or its plan is `active`;
  - each `depends` edge is satisfied (`until: done` → upstream `done` or `accepted`; `until: accepted` → upstream `accepted`). A cancelled upstream counts as unsatisfied, with the text `upstream cancelled` (WP-10 adds the attention flag and `waive`).
- **Computed columns:** Inbox (untriaged), Ready, In progress, Blocked (open, triaged ready, at least one failed precondition), Done, Accepted. Backlog and shaping items are listed separately; cancelled and superseded items are hidden by default.
- **Parallelism is computed from `depends`, never declared.** Two pure functions over the same snapshot:
  - **waves:** each item's depth in the dependency graph (0 = no dependencies; otherwise 1 + the deepest upstream). A wave is the earliest point at which items can start together.
  - **overlap:** for an item, every other item with no dependency path in either direction. These can run alongside it at any time, which waves alone understate (an item can overlap with items in later waves).
  Two items that are independent in the graph but would collide in the code (same files) are serialized by adding a `depends` edge. A serialization need is a dependency; there's no separate field.
- **`ready [--plan p]`** lists ready items in `next` order.
- **`next [--after <id>]`** returns the top ready item and why it was picked. Order: with `--after`, ready direct dependents of that item come first; then priority (descending); then plan order; then the numeric part of the ID.
- **`status`** prints the project name; counts per column; in-progress items with owner, claim age and last-event age; and the next three ready items. **Exception:** when no project resolves, `status` prints `No Shogen project for this directory.` and exits 0, so agents can ignore Shogen cleanly (5.18).

#### Acceptance criteria

- Table-driven tests cover: a chain, a diamond, `until: accepted`, a draft plan, a cancelled upstream, an untriaged item, and an item with no plan.
- A test pins the ordering for `next --after`.
- Wave and overlap tests on a diamond and on a chain with a side branch; the side branch overlaps with items in later waves.
- Snapshot tests pin `status` text and JSON on a fixture project.
- `status` outside any project exits 0 with the exact message.

### WP-5: Lifecycle verbs

```yaml
id: WP-5
model: advanced
depends: [WP-4]
review: agent+operator
track: core
tags: [bootstrap]
```

The agent loop: claim, note, release, done (5.2, 5.6).

- **Transition table as data** in `model::transitions`: verb, allowed from-states, to-state, what it requires (handoff, reason or nothing), and the role (agent or operator). Bootstrap verbs: `claim`, `release`, `done`, `triage`. An illegal transition fails with `invalid_transition` and lists the verbs allowed from the current state. Later override verbs (WP-9) are new rows, not new code paths.
- **`claim <id>`:** inside one `BEGIN IMMEDIATE` transaction, check readiness (WP-4), then `UPDATE ... SET state = 'in_progress', owner = ?, claimed_at = ? WHERE ... AND state = 'open'`. If no row was updated, fail with `already_claimed` and name the current owner and claim time. A not-ready item fails with `not_ready` and the failing precondition lines.
- **`done <id> --handoff -`** and **`release <id> --handoff -`:** read the handoff from stdin (or `--handoff-file <path>`). Required for work packages, optional for todos. Reject empty or whitespace-only text. Warn, but don't reject, when template headings are missing. Store the handoff as a note (kind `handoff`, subkind `done` or `release`). `release` returns the item to `open` and clears the owner.
- **Handoff template headings:** `Summary`, `What changed`, `Deviations from spec`, `Not done`, `Follow-ups created`, `Gotchas`.
- **`note <id> [--kind progress|finding|gap] (-|<text>)`**, default kind `progress`.
- **`triage <id>... (ready|backlog|shaping|cancelled)`** accepts several IDs at once. `cancelled` sets the state to `cancelled`.

#### Acceptance criteria

- Concurrency: two threads claim the same item; exactly one succeeds and the other gets `already_claimed` with the winner's owner.
- `done` on a work package without a handoff fails; on a todo it succeeds.
- `release` leaves the handoff note in place and makes the item ready again (if its preconditions still hold).
- Unit tests cover every row of the transition table and at least one illegal transition per state.

### WP-6: Plan import (create-only)

```yaml
id: WP-6
model: advanced
depends: [WP-3]
review: agent+operator
track: core
tags: [bootstrap]
```

Get this document into the store. This can run in parallel with WP-4 and WP-5.

- **Parser** as defined under "Plan format v0" below, built on pulldown-cmark (headings and fenced blocks from the event stream, not regexes). For YAML: `serde_yaml` is archived. Pick a maintained fork after checking its current status, and record the choice under Deviations or Gotchas in the handoff. Add `sha2` for source hashes.
- **Validation** collects every error (not just the first) with line numbers: duplicate IDs; a heading ID that doesn't match the `yaml` id; unknown keys; bad dependency refs; dependency targets missing from both the file and the store; cycles across the combined graph; a literal ID already used in the store outside this plan.
- **`plan import <file>`** prints a dry-run diff (the plan header, then each item with kind, triage and dependencies, in file order) plus all validation errors, and writes nothing. `--apply` writes it. (WP-7 regroups this output by wave.)
- **Create-only:** if the plan ID already exists, fail with `reimport_unsupported` (WP-8 adds re-import).
- **On apply, in one transaction:** the plan (status `draft`); `plan_versions` v1 with source path, sha256 and full text; the items (`open`, with triage from yaml, default `ready`, plus `source_plan_version`); `plan` edges with `ord` in file order; `depends` edges; events; counter bumps.
- **`plan activate <id>`**, **`plan list`**, **`plan show <id>`** (the header plus items with their computed column).

#### Acceptance criteria

- A golden test parses this document (`docs/IMPLEMENTATION_PLAN.md` copied into test fixtures). The dry run shows every item and zero errors.
- Malformed fixtures produce each validation error with the right line number.
- After `--apply` and `plan activate`, `ready` lists exactly the items with no unmet dependencies.
- Importing the same plan ID again fails with `reimport_unsupported` and writes nothing.

### WP-7: Context slice and prompt

```yaml
id: WP-7
model: advanced
depends: [WP-5, WP-6]
review: agent+operator
track: core
tags: [bootstrap]
```

What an agent actually reads (5.5). After this package, `show` and `prompt` are the interface.

- **`show <id>`** builds the slice. Bootstrap sections, in this order:
  1. the item: ID, title, kind, state, triage, review and acceptance mode, model class, spec, acceptance criteria;
  2. plan header: goal, constraints, non-goals, each capped at about 1,500 characters with a pointer to `shogen plan show`;
  3. readiness lines from WP-4;
  4. direct upstream items, each with its state and latest handoff;
  5. earlier `release` handoffs on this item;
  6. notes on this item;
  7. pointers (ID and title only): downstream, plan siblings, transitive upstream beyond the direct ones, and items in progress that overlap with this one (so the agent knows another session may be working nearby);
  8. the protocol (claim, note, commit, done or release with a handoff), with the handoff template inline.

  Omit sections that are empty, except readiness and protocol. Later packages add sections (overrides and findings first, then decisions and references) without reordering these.
- **The protocol text is generated** and names only commands that exist in this build.
- **`prompt <id>`** is a short preamble followed by the slice. The preamble says: you are picking up `<id>` in project `<p>`; Shogen is the source of truth for this work; claim first; don't create plan, notes, todo or eval Markdown files in the repo.
- **`--json`** returns the slice as structured sections plus `size_chars`, the input for success measure 6.
- **Parallelism views,** built on WP-4's waves and overlap: the `plan import` dry run and `plan show` group items by wave (`wave 3: WP-4, WP-6`), and `show <id> --overlap` lists everything that can run alongside an item. Seeing the waves before `--apply` is how the operator checks a plan's shape.
- Finalize the no-argument `shogen` usage text (agent-oriented, about 20 lines).

#### Acceptance criteria

- Snapshot tests (text and JSON) cover `show` and `prompt` for two fixture items: one fresh, one with upstream handoffs and an earlier release handoff.
- Importing this document (dry run) groups items into the same waves as the table under "Reference: parallelism in this plan".
- The protocol snapshot contains no command that the CLI doesn't have (a test runs `--help` for each command named).
- Operator check (Stage 0 exit test): paste `shogen prompt WP-8` into a session on a cheap model and see whether it starts correctly without opening any repo docs.

### T-1: Cutover

```yaml
id: T-1
kind: todo
depends: [WP-1, WP-2, WP-3, WP-4, WP-5, WP-6, WP-7]
review: none
acceptance: none
track: core
tags: [bootstrap, operator]
```

Operator task. From here on, Shogen tracks its own build.

1. `cargo install --path . --locked` (the installed `shogen` is the tracker; debug builds stay on `.dev-home`). Optional: `alias sg=shogen` in your shell profile, after checking `type sg` for a clash. The alias is for you only; agent-facing text always says `shogen`.
2. In the repo: `shogen init shogen`.
3. `shogen plan import docs/IMPLEMENTATION_PLAN.md`, review the diff, re-run with `--apply`, then `shogen plan activate PLAN-1`.
4. For WP-1 through WP-7 in order: `shogen claim`, then `shogen done --handoff -`, with each handoff written from that package's PR or commit message.
5. Re-triage the post-cutover items (the triage values in this file are a first guess).
6. In `CLAUDE.md`, delete the bootstrap section and keep the Shogen workflow section.
7. `git rm docs/IMPLEMENTATION_PLAN.md`. It lives on in git history, and the current state lives in Shogen.
8. Add the personal harness instruction (user-level `~/.claude/CLAUDE.md` and the OpenCode equivalent): run `shogen status` first, and ignore Shogen when it reports no project.
9. `claim` and `done` this todo.

#### Acceptance criteria

- `shogen status` in the repo shows WP-1 to WP-7 done and offers WP-8 next.
- A fresh session given only `shogen prompt WP-8` starts work without reading repo docs.

## After cutover (refine inside Shogen)

Specs from here on are deliberately short. Expand each with `shogen edit` once WP-8 exists, or by revising this plan and re-importing it.

### WP-8: Re-import rules

```yaml
id: WP-8
model: advanced
depends: [T-1]
review: agent+operator
track: core
triage: ready
```

UC3, and the first thing you'll need when refining this plan (5.11). Match packages by stable ID; each records the plan version it last came from. Unstarted packages update in place. Started, done or accepted ones become a pending revision for the operator. Items with `locally_edited` show a conflict instead of being overwritten. Packages removed from the file are marked orphaned, never deleted. Every import shows the diff first and re-runs cycle checks. Adds `plan_versions` v2 and up.

#### Acceptance criteria

- Fixture plans cover: unstarted update, started item → pending revision, local-edit conflict, removed item → orphaned, new item added.
- The diff output names each case explicitly.

### WP-9: Operator verbs and overrides

```yaml
id: WP-9
model: standard
depends: [T-1]
review: agent+operator
track: core
triage: ready
```

`accept [--override "<reason>"]`, `reopen --reason`, `close <id> --done|--cancel --reason`, `cancel --reason` (5.2, 5.3). Each is a row in the transition table. Overrides record an event with the reason and set a flag that `show` renders as an override section at the top of the slice. Done work packages with operator acceptance appear in an "Awaiting acceptance" column.

#### Acceptance criteria

- Every new verb is covered in the transition tests.
- An override reason appears in the slice of the overridden item and in its downstream items' upstream section.

### WP-10: Blockers, holds and waivers

```yaml
id: WP-10
model: advanced
depends: [WP-9]
review: agent+operator
track: core
triage: ready
```

A `blockers` table (kinds `blocker`, `hold`; `decision` comes in WP-18). Adds `block <id> "<why>"`, `resolve <blocker>`, `attest`, `hold <id|plan> --reason` / `unhold`, and `waive <item> --dep <upstream> --reason`. When an upstream item is cancelled, its dependents are flagged ("dependency cancelled: waive, cancel or replan"). Readiness gains a line for each open blocker or hold and each waiver. A hold on a plan applies to every item in it; an in-progress item that is held gets flagged.

#### Acceptance criteria

- Readiness tests cover a blocker, an item hold, a plan hold, a waiver and a cancelled upstream.
- `status` shows held items and cancelled-upstream flags.

### WP-11: Read-only git checks

```yaml
id: WP-11
model: standard
depends: [T-1]
review: agent+operator
track: core
triage: ready
```

Record `HEAD` at claim and at done for items in a repo-attached project (5.7 item 5). `done` refuses a dirty worktree unless `--allow-dirty --reason` is given. The slice shows the commit range (`git diff <claim>..<done>`). Read-only: `rev-parse`, `status --porcelain`, nothing that writes.

#### Acceptance criteria

- Integration tests run against a real temp repo: a clean done, a dirty refusal, `--allow-dirty` with a reason, and a project with no repo (no git calls at all).

### WP-12: Capture and inbox

```yaml
id: WP-12
model: lightweight
depends: [T-1]
review: agent+operator
track: core
triage: backlog
```

`add --from <id>` records provenance (a `from` edge); `add` works from any directory via `default_project`; `list --inbox`; bulk triage. Read `default_project` from `config.toml` as part of resolution (already done in WP-2) and add `shogen config set default_project <name>`.

#### Acceptance criteria

- Capture from outside any repo lands in the default project with provenance shown in `show`.

### WP-13: Export and backup

```yaml
id: WP-13
model: standard
depends: [T-1]
review: agent+operator
track: core
triage: backlog
```

`export <id|plan> --to <path>`: Markdown with a header saying it is a snapshot as of a date and that current state lives in Shogen. This is the only verb that writes outside `SHOGEN_HOME`. `backup` uses `VACUUM INTO` with a timestamped file under `backups/`, plus a retention count.

#### Acceptance criteria

- Exporting a plan, then importing the export into a scratch store, produces the same items and edges.

### WP-14: Editor round trips

```yaml
id: WP-14
model: lightweight
depends: [T-1]
review: agent+operator
track: core
triage: backlog
```

`--handoff -` with stdin on a TTY opens `$EDITOR` with the template prefilled; `edit <id>` with no flags opens the item as Markdown. When the editor is closed without saving, nothing changes.

#### Acceptance criteria

- Tests use a fake `$EDITOR` script that writes known content.

### WP-15: Project maintenance and doctor

```yaml
id: WP-15
model: lightweight
depends: [T-1]
review: agent+operator
track: core
triage: backlog
```

`project move-repo`, `project remove-repo`, `--reassign`, and `doctor`. `doctor` lists missing repo and directory paths (each with the fix command), the store's `user_version` and size, and the age of the latest backup.

#### Acceptance criteria

- `doctor` output is snapshot-tested on a store with one missing path.

### WP-16: References

```yaml
id: WP-16
model: standard
depends: [T-1]
review: agent+operator
track: context
triage: shaping
```

Stage 1b (5.17). `ref add/edit/append/show/list`, `refs: [R-n]` links on items and plans, inline vs pointer in slices, and a size warning. Settle the link-override syntax (`R-3!inline`) before building. Until this package lands, `refs` stays out of item YAML (the importer rejects unknown keys), and specs cite scope sections inline.

**First real use:** load `docs/SCOPE.md` as references, split by topic (data model, lifecycle and overrides, slice, review loop, git and automation, and so on) so each is small enough to inline. Don't add section anchors. Then add `refs:` to this plan's open items, re-import (WP-8) and check the slices against the size budget. Once every open item links the references it needs, `docs/SCOPE.md` can leave the repo.

### WP-17: Review packages and findings

```yaml
id: WP-17
model: advanced
depends: [WP-9, WP-11]
review: agent+operator
track: review
triage: shaping
```

Stage 1b (5.7). `done` on an item with agent review creates a `REV-n` package with a `reviews` edge. `findings submit REV-n -` validates JSON against the findings schema and returns readable errors. Blocking findings reopen the item and lead its next slice. Finding responses (fixed, disputed, won't-fix); minor findings become todos in one command. No dispatch code: T-3 proves the prompt first.

### WP-18: Decision records and decision requests

```yaml
id: WP-18
model: advanced
depends: [WP-10]
review: agent+operator
track: context
triage: shaping
```

Stage 1b (5.8, 5.9). Decision records with status and scope, retrieved along the scope chain in slices. Agents propose; the operator accepts. Decision requests are blockers of kind `decision` with options, and resolving one offers "record as decision".

### WP-19: Session labels and operator guard

```yaml
id: WP-19
model: standard
depends: [WP-9, WP-10]
review: agent+operator
track: core
triage: shaping
```

Stage 1b (5.9). `SHOGEN_SESSION` / `--as` with optional parents (`orch-1/worker-3`), and a `sessions` table. Operator verbs require `--operator` or an interactive confirmation. Ship the deny-rule snippet for harness configs.

### WP-20: Cancel remaining

```yaml
id: WP-20
model: lightweight
depends: [WP-9]
review: agent+operator
track: core
triage: shaping
```

Stage 1b (5.3). `plan cancel-remaining <plan> --reason`: cancels unstarted items, lists in-progress ones for a decision, leaves done and accepted items alone.

### T-2: Board spike

```yaml
id: T-2
model: standard
kind: todo
review: none
acceptance: none
track: board
triage: ready
```

One hour, throwaway (Stage 2 note in the scope). ratatui with fake cards: click to select, click to expand, scroll, a right-click menu, a mouse-capture toggle, and a test over Sidecar on the iPad. Record what was awkward as a note on this item. This needs nothing else and can happen any time.

### T-3: Review experiment

```yaml
id: T-3
kind: todo
depends: [WP-17]
review: none
acceptance: none
track: review
triage: shaping
```

Run the reviewer by hand with each harness's headless command (Claude Code `-p`; OpenCode `run --agent`). Prove the reviewer prompt and the `findings submit` loop before any dispatch code is written. Record each run's outcome as a note.

## Reference: plan format v0

The importer's rules. Stage 0 decision; revisit after the first real use.

- The first `#` heading is the plan title.
- The first fenced `yaml` block before any `##` heading is the plan metadata. `id` is required; optional keys are `track`, `tags`, `decisions`, `refs`.
- `## Goal`, `## Constraints` and `## Non-goals` (matched case-insensitively) are the plan header, stored as Markdown.
- An item starts at any `### <ID>: <Title>` heading where `<ID>` matches `^(WP|T)-[0-9]+$`. The first fenced `yaml` block after it is the item's metadata, and its `id` must equal the heading ID. The text after that block is the spec, up to `#### Acceptance criteria` or the next heading of level 3 or above. The list under `#### Acceptance criteria` holds the criteria. Other `####` subsections stay part of the spec.
- Item keys: `id` (required); `kind` (`wp` | `todo`, defaulting from the prefix); `depends` (a list of refs, `WP-3` or `WP-3@accepted`); `review` (`none` | `agent` | `agent+operator`, default `agent+operator` for wp and `none` for todo); `acceptance` (`operator` | `none`, default `operator` for wp and `none` for todo); `track`; `tags`; `triage` (`ready` | `backlog` | `shaping`, default `ready`); `priority` (integer, default 0); `model` (`lightweight` | `standard` | `advanced` | `frontier`, optional: the recommended implementer class, see "Reference: model classes"). Unknown keys are an error.
- Everything else is ignored. A `###` heading that looks like an item but doesn't match the pattern produces a warning.

Example item:

````markdown
### WP-3: Title

```yaml
id: WP-3
model: standard
depends: [WP-1, WP-2@accepted]
track: core
```

Prose spec.

#### Acceptance criteria

- First criterion.
````

## Reference: schema v1 (bootstrap)

Migration 1. Edited in place until cutover; append-only after that. Times are RFC 3339 UTC text with milliseconds. Edges carry no foreign keys because their targets can be items or plans; WP-3's validator enforces them.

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
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  id          TEXT NOT NULL,                 -- PLAN-1
  title       TEXT NOT NULL,
  status      TEXT NOT NULL,                 -- draft|active|completed|superseded|abandoned
  goal        TEXT NOT NULL DEFAULT '',
  constraints TEXT NOT NULL DEFAULT '',
  non_goals   TEXT NOT NULL DEFAULT '',
  track       TEXT,
  tags        TEXT NOT NULL DEFAULT '[]',    -- JSON array
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL,
  PRIMARY KEY (project_id, id)
);

CREATE TABLE plan_versions (
  project_id    INTEGER NOT NULL,
  plan_id       TEXT NOT NULL,
  version       INTEGER NOT NULL,
  source_path   TEXT,
  source_sha256 TEXT NOT NULL,
  source_text   TEXT NOT NULL,
  imported_at   TEXT NOT NULL,
  PRIMARY KEY (project_id, plan_id, version),
  FOREIGN KEY (project_id, plan_id) REFERENCES plans(project_id, id)
);

CREATE TABLE items (
  project_id          INTEGER NOT NULL REFERENCES projects(id),
  id                  TEXT NOT NULL,         -- WP-12, T-3
  kind                TEXT NOT NULL,         -- work_package|todo
  title               TEXT NOT NULL,
  spec                TEXT NOT NULL DEFAULT '',
  criteria            TEXT NOT NULL DEFAULT '',
  state               TEXT NOT NULL,         -- open|in_progress|done|accepted|cancelled|superseded
  triage              TEXT NOT NULL,         -- untriaged|ready|backlog|shaping
  review_mode         TEXT NOT NULL,         -- none|agent|agent+operator
  acceptance_mode     TEXT NOT NULL,         -- operator|none
  track               TEXT,
  tags                TEXT NOT NULL DEFAULT '[]',
  priority            INTEGER NOT NULL DEFAULT 0,
  model_class         TEXT,                  -- lightweight|standard|advanced|frontier; NULL = none
  owner               TEXT,
  claimed_at          TEXT,
  done_at             TEXT,
  source_plan_version INTEGER,
  locally_edited      INTEGER NOT NULL DEFAULT 0,
  created_at          TEXT NOT NULL,
  updated_at          TEXT NOT NULL,
  PRIMARY KEY (project_id, id)
);

CREATE TABLE edges (
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  from_id     TEXT NOT NULL,
  to_id       TEXT NOT NULL,
  type        TEXT NOT NULL,                 -- closed vocabulary: depends|plan (bootstrap)
  attrs       TEXT NOT NULL DEFAULT '{}',    -- {"until":"done"}, {"ord":3}
  created_at  TEXT NOT NULL,
  PRIMARY KEY (project_id, from_id, to_id, type)
);
CREATE UNIQUE INDEX edges_one_plan_per_item ON edges(project_id, from_id) WHERE type = 'plan';
CREATE INDEX edges_by_target ON edges(project_id, to_id, type);

CREATE TABLE notes (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL,
  item_id     TEXT NOT NULL,
  kind        TEXT NOT NULL,                 -- handoff|progress|finding|gap|rejection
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
  kind        TEXT NOT NULL,                 -- created|edited|claimed|released|done|triaged|edge_added|imported|...
  actor       TEXT NOT NULL,
  payload     TEXT NOT NULL DEFAULT '{}',
  created_at  TEXT NOT NULL
);
CREATE INDEX events_by_subject ON events(project_id, subject_id, id);

CREATE TABLE id_counters (
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  prefix      TEXT NOT NULL,                 -- WP|T|PLAN
  next        INTEGER NOT NULL,
  PRIMARY KEY (project_id, prefix)
);
```

## Reference: model classes

Each item's `model` key recommends a class for the **implementer**. Reviews default to `advanced` across the whole project. The classes are stable and relative to the lineup of the day; the mapping to actual models below is the only place model names appear, and it moves to `config.toml` when launchers exist (Stage 3).

| Class | Use for | Current model (2026-11) |
|---|---|---|
| `frontier` | Rarely needed for implementation. Planning passes or reviews where maximum quality is worth the cost | Claude Fable 5.2 |
| `advanced` | Packages that set patterns later code copies (WP-1), correctness cores (derived state, lifecycle, re-import, holds), parsers, and text other models read (the slice) | Claude Opus 5.5 |
| `standard` | Well-specified work on top of established patterns, where the compiler and tests catch most mistakes | Claude Sonnet 5.5 |
| `lightweight` | Small, tightly specified packages. These double as the cheap-model experiment (success measure 7): run them from `shogen prompt` alone and record how it went as a note | Claude Haiku 5.5 |

Items without a `model` key are operator tasks (T-1, T-3) and have no recommendation. If a `lightweight` item fails, re-run it on `standard` and record a `gap` note explaining what the slice was missing. That's the signal the slice needs work, not just a bigger model.

## Reference: parallelism in this plan

Computed from `depends` (the same rules WP-4 implements); this table is the expected output for WP-7's test.

| Wave | Items |
|---|---|
| 0 | WP-1, T-2 |
| 1 | WP-2 |
| 2 | WP-3 |
| 3 | WP-4, WP-6 |
| 4 | WP-5 |
| 5 | WP-7 |
| 6 | T-1 |
| 7 | WP-8, WP-9, WP-11, WP-12, WP-13, WP-14, WP-15, WP-16 |
| 8 | WP-10, WP-17, WP-20 |
| 9 | WP-18, WP-19, T-3 |

Overlap beyond the waves: WP-6 can also run alongside WP-5, and T-2 can run alongside anything. Before cutover, the only real parallel pair is WP-6 with WP-4 or WP-5. After cutover, most of wave 7 is independent, but WP-8 (re-import) and WP-12 (capture) both touch `add` and import paths; add a `depends` edge if they collide.

## Reference: conventions

**Exit codes** (stable; agents and orchestrators branch on them):

| Code | Meaning | Example error codes |
|---|---|---|
| 0 | success | |
| 1 | internal or unexpected error | `store_io`, `migration_failed` |
| 2 | usage error | clap errors, `bad_ref` |
| 3 | not found | `no_project`, `item_not_found` |
| 4 | refused by state | `not_ready`, `already_claimed`, `invalid_transition`, `reimport_unsupported` |
| 5 | validation failed | `cycle`, `plan_invalid`, `empty_handoff`, `repo_owned` |

**Actor** for events and notes: `--as`, else `SHOGEN_SESSION`, else `operator`.

## Roadmap after this plan (not imported)

Each becomes its own small plan when the previous stage passes its go/no-go (scope section 6).

- **PLAN-2, the board (Stage 2):** computed columns, detail pane, focus tree, attention queue, triage and intervention from the board. Informed by T-2 and by the view questions in scope 8.1.
- **PLAN-3, automation (Stage 3):** worktrees, tmux, launchers, Assign, `review run`, `run --watch`, commit policy, push and draft PR.
- **PLAN-4, planning loop (Stage 4):** revision links, `impact`, `context --planning`, plan tree view. Swap with PLAN-3 if cascading revisions hurt first.

**Stage 1 exit (from the scope):** a week of real game and site work on Shogen. Continue only if errors and handoffs are clearly better (scope section 9).

## Open questions for this plan

1. **Plan IDs across plans.** This format uses literal store IDs, so a second plan written by an agent can collide with existing IDs (import catches it). The alternative is plan-local keys mapped to store IDs at import. Decide before writing PLAN-2.
2. **YAML crate:** whichever maintained fork WP-6 picks.
3. **Default triage for imported items:** `ready` (current) vs `untriaged`. The draft plan status already gates readiness, so `ready` seems safe.
4. **Empty slice sections:** omitted (current) vs always shown with "(none)" for predictability on small models. Check during the WP-7 operator test.
