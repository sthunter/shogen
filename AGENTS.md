# Shogen

Local-first planning and plan-execution assistant for one operator running AI coding agents. One SQLite store in `~/.shogen`, a CLI that agents and the operator both use, and later a TUI board. Rust.

- Design references: `docs/SCOPE.md` is the charter (goals, principles, use cases, stages, success measures) and `docs/DESIGN.md` holds the design notes. `docs/IMPLEMENTATION_PLAN.md` wins where they differ. In the plan, section numbers like (5.5) and "design 8" refer to the design notes; sections 1 to 3, 6, 7 and 9 and the success measures refer to the charter.
- The operator is fluent in TypeScript and newer to Rust. Prefer plain, idiomatic code over clever abstractions (no macro-heavy designs, no trait towers, no premature generics). When an ownership or lifetime choice isn't obvious, explain it under Gotchas in your handoff.

## How work is tracked

<!-- BOOTSTRAP: delete this section at cutover (OP-1) -->
### Bootstrap mode (until cutover)

Shogen can't track itself yet. The plan is `docs/IMPLEMENTATION_PLAN.md`.

- You will be given one task (`T-n`). Read its spec and criteria, the plan's Goal/Constraints/Non-goals, and the specs of its `depends` tasks. Don't read ahead into unrelated tasks.
- Work on a branch named `task/<id>-<short-slug>`, e.g. `task/T-4-derived-state`, cut from `main` (not from another task branch).
- **Don't edit the plan file.** If the spec is wrong or incomplete, do the sensible thing, then record it under "Deviations from spec". If it's a real design question, stop and ask.
- Finish with a handoff (template below) as your final message, and put the same text in the body of your last commit message.
- End your final message with two extra lines after the handoff, in this order:
  - `Review: <recommended|optional> (<why>)`, for the task you just did. It's a rule, not a judgment: `recommended (risk: high — <risk_reason>)` when the task's yaml block has `risk: high`; else `recommended (unplanned deviations)` when "Deviations from spec" lists anything the operator didn't agree at plan time; else `optional (no risk flag)`.
  - `Next: <id> (<model class>, <current model name>)`, e.g. `Next: T-5 (advanced, Claude Opus 5.5)`. It's the next task by the `/next` rule (lowest-numbered not yet landed, counting this one as landed, with its `depends` satisfied), with its `model` class mapped to a model via the plan's "Reference: model classes". For OP-1, write `Next: OP-1 (operator task, no model)`.

  Both lines are shown to the operator only: don't put them in `HANDOFF.md` or the commit message.
- Also write that handoff to `HANDOFF.md` at the repo root, **overwriting** whatever is there (never append). Start it with a line naming the task, branch and your model ID, e.g. `# T-4 handoff (branch task/T-4-derived-state, model claude-opus-5-5)`. If you stop partway (context running out, blocked), still write it, saying so in "Not done". `HANDOFF.md` is git-ignored: don't commit it. It's how the operator passes your handoff to the next session, and the one Markdown file allowed in the repo before cutover.
- At the start of a session, read `HANDOFF.md` if it exists: it's the previous task's handoff.
<!-- /BOOTSTRAP -->

### Shogen workflow (after cutover)

The installed `shogen` on PATH is the tracker and the source of truth for this work. Always type the full `shogen`, never the operator's `sg` alias: permission rules match on `shogen`.

1. Run `shogen status` first.
2. Work from `shogen prompt <id>` or `shogen show <id>`. Claim before starting: `shogen claim <id>`.
3. Record findings as you go: `shogen note <id> --kind finding "..."`. Capture unrelated ideas with `shogen add "..."` instead of acting on them.
4. Commit, then `shogen done <id> --handoff -` with the handoff on stdin. If you're stopping partway (context running out, blocked), use `shogen release <id> --handoff -`.
- **Never** create plan, notes, todo or eval Markdown files in the repo. That's what Shogen replaces.
- **Never** run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `triage`, `plan import --apply`, `plan activate`) unless the operator asks you to.

### Handoff template

```
## Summary
## What changed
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