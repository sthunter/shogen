# Shogen

Local-first planning and plan-execution CLI for AI coding agents. One SQLite store in `~/.shogen/store.db`, one fast Rust binary, plain text and `--json` output.

- The operator is fluent in TypeScript and newer to Rust. Prefer plain, idiomatic code over clever abstractions (no macro-heavy designs, no trait towers, no premature generics). When an ownership or lifetime choice isn't obvious, explain it under Gotchas in your handoff.

## Engineering taste

Build high-signal software: uncompromising silhouette, mechanical weight, zero mush.

- **Radical reduction:** one sharp primitive beats ten polite wrappers. Choose a data structure so clean that half the control flow evaporates; make invalid states unrepresentable in types; delete speculative abstraction until only the real invariant remains.
- **Hydraulic weight & determinism:** machined tolerances, zero plastic rattle. Design the failure mode before the happy path; enforce sharp invariants at the boundary so the interior stays quiet and fast.
- **High-voltage conviction:** commit to the cut and own its trade-offs out loud. Reject lowest-common-denominator flexibility and apologetic flags; leave wide negative space in the API.
- **Surgical surface craft:** treat CLI verbs, flags, JSON schemas, and error diagnostics like Swiss typography—every token earns its space, speed is a texture, and the surface fits in working memory without a wiki.

**Design gut-check** (before locking in an architecture, API, or schema):
1. What can we delete so the remaining data structure or invariant carries the weight?
2. Where are we hedging instead of making a clean architectural bet?
3. What does this feel like at 10× load, on a cold start, or mid-crash?
4. Does the error path have the same craft as the happy path?
5. If someone opened only the public surface (CLI, schema, or header), would the silhouette be unmistakable?

## How work is tracked

### Shogen workflow

The installed `shogen` on `PATH` is the tracker and source of truth. Always type the full `shogen`, never the operator's `sg` alias (permission rules match on `shogen`). If `shogen` isn't found, stop and say so (`~/.local/bin`, or `~/.cargo/bin` for a Cargo install, belongs on `PATH`).

1. Run `shogen status` first.
2. Work from `shogen prompt <id>` or `shogen show <id>`. Claim before starting: `shogen claim <id> --as <harness>-<model>` and pass the same `--as <harness>-<model>` consistently to every `note`, `verify`, `done`, and `release`. Branch `task/<id>-<short-slug>` from the plan's merge target (`shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'`) and commit only there.
3. Record findings as you go (`shogen note <id> --as <harness>-<model> --kind finding "..."`). Capture unrelated ideas with `shogen backlog add "..." --from <id> --type <type>` (`idea`, `fix`, `chore`, `spike`) instead of acting on them.
4. Put the handoff in the body of your last commit, leave a clean tree, and run `shogen verify <id> --as <harness>-<model>` at HEAD when `verify` commands are declared. **Never run `shogen done` before cold review**, even when `merged` is in `checks`: stop `in_progress` and let `sgn merge` (or the idle worker after clean review) run `shogen done` at the verified branch tip before `--no-ff` merge. If stopping partway, use `shogen release <id> --as <harness>-<model> --handoff -`.
- One task at a time per checkout, even when several are ready.
- **Never** create plan, notes, todo, or eval Markdown files in the repo.
- **Never** run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`) unless asked.

### Operator attention

1. **Build for real operation.** Don't add flags, options, refusals, or guards for cases nobody has hit; prefer one good default and capture speculative edge cases with `shogen backlog add`.
2. **Decide within your item.** Make the call, record an `assumption` note (`shogen note <id> --as <harness>-<model> --kind assumption "..."`), and carry on.
3. **Ask the operator only** when a choice is hard to undo or visible outside the project, changes scope or intent, or conflicts with evidence or an earlier decision — ask one self-contained question with your recommendation.
4. **A side answer is not an approval.** Something said in passing is context, not a yes to anything else.

### Reviewing a task

When reviewing an item (via `sgn review`, `harness/review.md`, or directly):

1. **Stay read-only.** Don't edit files, commit, or switch branches. Fixes wait until the operator triages the findings.
2. **Load context.** Run `shogen show <id>` for the spec, acceptance criteria, plan constraints, upstream handoffs, and notes. Diff `<target>...<branch>` for an unmerged `task/<id>-*` branch, or `<merge>^1..<merge>` once `git log <target> --merges --grep "Merge <id>:"` finds the merge.
3. **Review** correctness, every acceptance criterion, and the architecture rules and hard constraints in this file.
4. **Record each finding** in Shogen, most severe first, as its own note via `shogen note <id> --kind finding --as review-<harness>-<model> -`:

   ```text
   Review (<severity>): <file>:<line> — <summary>
   Failure scenario: <concrete inputs or state, and what goes wrong>
   ```

   `<severity>` is `blocking` or `minor`. With no findings, record one note: `Review (clean): no findings`. Disputed findings use `Review disputed: <file>:<line> — <why>`. Keep these prefixes exact.
5. **Report** the count by severity and stop for operator triage.

### Handoff template

```markdown
## Summary
## What changed
## Verification
## Deviations from spec
## Not done
## Follow-ups created
## Gotchas
```

Every heading is required; write "None" rather than dropping one. Be specific: file paths, decisions, test names.

## Two stores: never confuse them

- **Installed `shogen`** (`curl -fsSL https://install.shogen.sh | sh`, run by the operator) uses `~/.shogen`, which holds this project's own plan. Use it only for the workflow commands above. It is the latest release, so changes on `main` don't reach it until the next one; use a dev build to try unreleased changes.
- **Dev builds** (`cargo run`, `cargo test`) use `.dev-home/` via `.cargo/config.toml`. Debug builds refuse to run without `SHOGEN_HOME` set. Don't remove or work around that guard.
- **Never** point a dev build at `~/.shogen`, and never run `cargo install` or the install script yourself.
- Tests create their own temp `SHOGEN_HOME` per test (`tempfile`). No test may depend on `.dev-home` state.

## Commands

```sh
cargo build
cargo test                                    # all tests
cargo test <name>                             # one test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo insta review                            # inspect changed snapshots
SHOGEN_HOME=.dev-home cargo run -- <args>     # try the CLI (.cargo/config.toml sets SHOGEN_HOME)
```

Before finishing, `fmt --check`, `clippy -D warnings`, and `test` must all pass.

**Snapshots:** text and JSON output are pinned with `insta`. Accept only the snapshot changes your task intends, and list every changed snapshot in your handoff. Never bulk-accept to make tests pass.

## Architecture

One package: a library plus a thin binary.

```text
src/
  main.rs        # parse args, call the library, render, map errors to exit codes
  lib.rs         # library root (no clap or terminal dependencies)
  cli/           # clap definitions and text rendering only; no SQL, no business rules
  config.rs      # SHOGEN_HOME config loading
  store/         # connection, write helper (BEGIN IMMEDIATE), migrations, queries
  model/         # types, IDs, dependency refs, transition table, edge vocabulary
  derive/        # readiness, columns, next ordering: pure functions over a snapshot
  item/          # item lifecycle operations
  plan/          # plan format parser, validation, diff, import, export, report
  slice/         # context slice builder and its text/JSON rendering
  project/       # project resolution, read-only git shell-outs
  verify/        # declared verification command runner (argv list, no shell)
  export.rs      # item/plan Markdown export (`export --to <path>`)
  output.rs      # Render trait, JSON envelope
  error.rs       # typed error enum with stable codes and exit-code mapping
migrations/      # append-only SQL migrations embedded with include_str!
plugins/         # portable agent skills, reviewer subagent, and global rule
tests/           # CLI integration tests (assert_cmd) and insta snapshots
```

Rules:
- **The library never depends on clap or a terminal crate.**
- **Derived state is never stored.** Ready, blocked, columns, and next are computed in `derive/` from a loaded snapshot. Don't add SQL views or cached status columns for them.
- **Every mutation and its `events` row go in the same transaction**, through the store's write helper.
- **The transition table is data** (`model::transitions`). Add a verb by adding a row, not an `if` in a command handler.
- **The edge vocabulary is closed** and validated in one place (target exists, allowed kinds, no cycles in `depends`). A new edge type is a schema change.
- **One result type per command**, implementing `Serialize` and `Render`. Text and `--json` come from the same value. JSON shapes are a contract: change them on purpose and say so in the handoff.
- **Errors** are one typed enum with stable string codes. Exit codes: 0 ok, 1 internal, 2 usage, 3 not found, 4 refused by state, 5 validation. With `--json`, errors go to stdout as `{"error": {"code", "message", "details"}}`.

## Hard constraints

- **No network.** No networking or async runtime crates (`tokio`, `reqwest`, `hyper`, etc.). Shogen opens no sockets.
- **No shell.** Child processes (`git`, `shogen verify` commands) run via `std::process::Command` with an argv list. Never build a shell string or interpolate item text into commands.
- **Writes only under `SHOGEN_HOME`.** Nothing may write into a repo or working directory except explicit `shogen export --to <path>`.
- **Read-only git.** Only `rev-parse`, `status --porcelain`, `diff`, and `log`.
- **No `unsafe`.** (`unsafe_code = "forbid"`.) No `unwrap`/`expect` outside tests, except documented invariants explaining why it can't fail.
- **Append-only migrations.** Never edit a migration that has already run against the real store.

## Conventions

- Rust edition 2024. `thiserror` for errors (no `anyhow`).
- **Agreed dependencies:** `clap` (derive), `rusqlite` (bundled), `serde`, `serde_json`, `yaml_serde`, `pulldown-cmark`, `thiserror`, `jiff`, `dirs`, `toml`, `sha2`. Dev: `assert_cmd`, `predicates`, `tempfile`, `insta`. **Ask before adding anything else.**
- **Times:** RFC 3339 UTC with milliseconds in storage; relative (`3h ago`) in text output, absolute in JSON.
- **IDs:** project-scoped `T-<n>`, `OP-<n>`, `PLAN-<n>`. Dependency refs are bare item IDs (`T-3`, `OP-1`); any `@` suffix is `bad_ref`. Same in CLI flags, plan files, and JSON.
- **Tests:** unit tests next to `model/` and `derive/` (table-driven); integration tests in `tests/` drive the real binary against temp homes and temp git repos.
- **Commits & git:** small, focused commits starting with `<ID>:` on your `task/<ID>-<slug>` branch only. Never push, merge, rebase, or touch `main`.
