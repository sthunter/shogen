# Shogen

Deterministic state, context-slice, and cross-harness relay layer for one operator running AI coding agents. One SQLite store in `~/.shogen`, one fast Rust CLI (and later a read-only TUI monitor).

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

The installed `shogen` on PATH is the tracker and the source of truth for this work. Always type the full `shogen`, never the operator's `sg` alias: permission rules match on `shogen`. If `shogen` isn't found, stop and say so: `~/.cargo/bin` belongs on PATH.

1. Run `shogen status` first.
2. Work from `shogen prompt <id>` or `shogen show <id>`. Claim before starting: `shogen claim <id> --as <harness>-<model ID>` (e.g. `--as opencode-claude-sonnet-5-5`), and pass the same `--as` to every `note`. Then branch `task/<id>-<short-slug>` from the plan's merge target (`shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'`) and commit only there.
3. Record findings as you go: `shogen note <id> --kind finding "..."`. Capture unrelated ideas with `shogen backlog add "..." --from <id> --type <type>` (e.g. `idea`, `fix`, `chore`, `spike`; no title-prefix convention) instead of acting on them.
4. Commit, with the handoff in the body of your last commit. **Don't run `shogen done`** unless `shogen show <id>` lists a `merged` check, even though `shogen prompt` says to: until then the operator lands the branch with `/land`, which runs `done` with your handoff, so done means landed. If you're stopping partway (context running out, blocked), use `shogen release <id> --handoff -`.
- One task at a time per checkout, even when several are ready.
- **Never** create plan, notes, todo or eval Markdown files in the repo. That's what Shogen replaces.
- **Never** run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`) unless the operator asks you to.

### Operator attention

1. **Build for real operation.** Don't add flags, options, refusals, or guards for cases nobody has hit; prefer one good default and capture speculative edge cases with `shogen backlog add`.
2. **Decide within your item.** Make the call, record an `assumption` note (`shogen note <id> --kind assumption "..."`), and carry on.
3. **Ask the operator only** when the choice is hard to undo or visible outside the project, changes the plan's scope or intent, or conflicts with evidence or an earlier operator decision — ask one self-contained question with your recommendation.
4. **A side answer is not an approval.** Something said in passing is context, not a yes to anything else.

### Reviewing a task

When asked to review an item, whether through `/review`, `harness/review.md` or directly:

1. **Stay read-only.** Don't edit files, commit or switch branches. Fixes wait until the operator has triaged the findings.
2. **Load the context.** `shogen show <id>` for the spec, acceptance criteria, plan constraints, upstream handoffs and notes. Diff `<target>...<branch>` for an unmerged `task/<id>-*` branch, or `<merge>^1..<merge>` once `git log <target> --merges --grep "Merge <id>:"` finds the merge. The target is the plan's merge target, as in step 2 above.
3. **Review** correctness, every acceptance criterion, and the hard constraints and architecture rules in this file.
4. **Record each finding** in Shogen, most severe first, as its own note: `shogen note <id> --kind finding --as review-<harness>-<model ID> -`, with this text on stdin:

   ```
   Review (<severity>): <file>:<line> — <summary>
   Failure scenario: <concrete inputs or state, and what goes wrong>
   ```

   `<severity>` is `blocking` or `minor`. With no findings, record one note: `Review (clean): no findings`. When the operator disputes a finding, it's recorded as `Review disputed: <file>:<line> — <why>`. `/land` counts these prefixes for its `Review-findings` trailer, so keep them exact. Once `shogen findings --help` succeeds (T-17), use `shogen findings submit` instead.
5. **Report** the count by severity, and stop. The operator triages each finding (fix, dispute or ignore).

### Handoff template

```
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

- **Installed `shogen`** (`cargo install --path . --locked`, run by the operator at known-good points) uses the real `~/.shogen`, which holds this project's own plan. Use it only for the workflow commands above.
- **Dev builds** (`cargo run`, `cargo test`) use `.dev-home/` through `.cargo/config.toml`. Debug builds refuse to run without `SHOGEN_HOME` set. Don't remove or work around that guard.
- **Never** point a dev build at `~/.shogen`, and never run `cargo install` yourself.
- Tests create their own temp `SHOGEN_HOME` per test (`tempfile`). No test may depend on `.dev-home` state.

## Commands

```sh
cargo build
cargo test                                    # all tests
cargo test <name>                             # one test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo insta review                            # inspect changed snapshots
SHOGEN_HOME=.dev-home cargo run -- <args>     # try the CLI (the env is already set by .cargo/config.toml)
```

Before finishing, `fmt --check`, `clippy -D warnings` and `test` must all pass.

**Snapshots:** text and JSON output are pinned with insta. Accept only the snapshot changes your package intends, and list every changed snapshot in your handoff. Never bulk-accept to make tests pass.

## Architecture

One package: a library plus a thin binary.

```
src/
  main.rs        # parse args, call the library, render, map errors to exit codes
  lib.rs
  cli/           # clap definitions and text rendering only; no SQL, no business rules
  store/         # connection, write helper (BEGIN IMMEDIATE), migrations, queries
  model/         # types, IDs, dependency refs, the transition table, the edge vocabulary
  derive/        # readiness, columns, next ordering: pure functions over a snapshot
  plan/          # plan format parser, validation, diff, import
  slice/         # context slice builder and its text/JSON rendering
  project/       # project resolution, git shell-outs (read-only)
  output.rs      # Render trait, JSON envelope
migrations/      # 0001_init.sql, ... embedded with include_str!
tests/           # CLI integration tests (assert_cmd) and insta snapshots
```

Rules:
- **The library never depends on clap or a terminal crate.** The board will call the same functions as the CLI.
- **Derived state is never stored.** Ready, blocked, columns and next are computed in `derive/` from a loaded snapshot. Don't add SQL views or cached status columns for them.
- **Every mutation and its `events` row go in the same transaction**, through the store's write helper.
- **The transition table is data** (`model::transitions`). Add a verb by adding a row, not an `if` in a command handler.
- **The edge vocabulary is closed** and validated in one place (target exists, allowed kinds, no cycles in `depends`). A new edge type is a schema change.
- **One result type per command**, implementing `Serialize` and `Render`. Text and `--json` come from the same value. JSON shapes are a contract: change them on purpose and say so in the handoff.
- **Errors** are one typed enum with stable string codes. Exit codes: 0 ok, 1 internal, 2 usage, 3 not found, 4 refused by state, 5 validation. With `--json`, errors go to stdout as `{"error": {"code", "message", "details"}}`.

## Hard constraints

- **No network.** No networking or async runtime crates (tokio, reqwest, hyper, etc.). Shogen opens no sockets.
- **No shell.** Child processes (`git` now; harnesses later) are run with `std::process::Command` and an argv list. Never build a shell string, and never interpolate item text into commands.
- **Shogen writes only under `SHOGEN_HOME`.** Nothing in this code may write into a repo or the working directory, except the future `export --to <path>` verb.
- **Git is read-only** for now: `rev-parse`, `status --porcelain`, `diff`, `log`. Writing git operations arrive only with Shogen-managed worktrees (Stage 3).
- **No `unsafe`.** No `unwrap`/`expect` outside tests, except for documented invariants (with a comment saying why it can't fail).
- **Migrations:** before cutover, edit `0001_init.sql` in place. After cutover, migrations are append-only: never edit one that has run against the real store.

## Conventions

- Rust edition 2024. `thiserror` in the library, `anyhow` only in `main.rs`.
- **Agreed dependencies:** clap (derive), rusqlite (bundled), serde, serde_json, a maintained serde YAML fork, pulldown-cmark, thiserror, anyhow, jiff, dirs, toml, sha2. Dev: assert_cmd, predicates, tempfile, insta. **Ask before adding anything else.**
- **Times:** stored as RFC 3339 UTC text with milliseconds; rendered relative ("3h ago") in text output and absolute in JSON.
- **IDs:** project-scoped, `T-<n>` (tasks), `OP-<n>` (operator items), `PLAN-<n>` (plans). A dependency ref is a bare item ID (`T-3`, `OP-1`): every dependency waits for its upstream to be accepted, and any `@` suffix is a `bad_ref`. The same in CLI flags, plan files and JSON.
- **Tests:** unit tests next to the code for `model/` and `derive/` (table-driven); integration tests in `tests/` drive the real binary against a temp home; real temp git repos for anything touching `project/`.
- **Commits:** small and focused; start the subject line with the task ID (`T-4: add check registry and readiness`).
- **Git:** commit on your own branch only. Don't push, merge, rebase or touch `main`; the operator does that.