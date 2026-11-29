---
description: Start the next bootstrap task: read the handoff, run preflight checks, then plan the task
argument-hint: "[task-id] (default: the next task whose dependencies have landed)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Bash(git status:*), Bash(git branch:*), Bash(git log:*), Bash(git rev-parse:*), Bash(git diff:*), Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(cargo --version), Bash(rustc --version)
---

You're starting a new bootstrap task of Shogen. Requested task: `$ARGUMENTS` (empty means pick the next one).

## 1. Read

- `CLAUDE.md` (conventions, architecture, hard constraints).
- `HANDOFF.md` at the repo root, if it exists: the previous task's handoff. Treat its Deviations and Gotchas as decisions you build on.

## 2. Preflight

Run these read-only checks. **Stop at the first failure** and report it with the relevant output. Don't fix anything, create a branch or start work until the operator responds.

1. **Toolchain.** `cargo --version`. If it's not found, retry with `PATH=/opt/homebrew/opt/rustup/bin:$PATH`, and use that prefix for every cargo command this session.
2. **On main, clean.** The current branch is `main`, and `git status --porcelain` shows no tracked changes (untracked `HANDOFF.md` is fine).
3. **Previous task landed.** If `HANDOFF.md` names a branch, it must be merged into `main` (`git branch --merged main`, or the branch no longer exists and `git log main --merges --oneline` shows `Merge <id>:`). If not, stop: the operator needs to review it and run `/land` first.
4. **No stray task branches.** List `task/*` (and legacy `wp/*`) branches not merged into `main`. Report them; they're fine only if they're a deliberate parallel task.
5. **Main is green.** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `INSTA_UPDATE=no cargo test`.

## 3. Pick the task

- If `$ARGUMENTS` names one, use it.
- Otherwise, from `docs/IMPLEMENTATION_PLAN.md`'s "Bootstrap (before cutover)" section, pick the lowest-numbered task that hasn't landed on `main` and whose `depends` have all landed. A task has landed when `git log main --merges --oneline` shows `Merge <id>:` (note: the four pre-revision-8 tasks `T-1`, `T-2`, `T-3` and `T-22` landed under their old IDs `Merge WP-1:`, `Merge WP-2:`, `Merge WP-3:` and `Merge WP-22:`).
- If that's `OP-1` (cutover), stop: it's an operator task.
- Check its `depends` have all landed; if not, stop and say which are missing.
- State the task's `model` class from its yaml block. If you're not that class (see "Reference: model classes"), say so before going further, so the operator can switch.

Report the preflight results and the chosen task in a few lines.

## 4. Plan (start in plan mode)

Read the task's spec and acceptance criteria, the plan's Goal, Constraints and Non-goals, the specs of its `depends` tasks, and the Reference sections it relies on. For each `depends` task also read the handoff in its merge commit (`git log main --merges --grep "Merge <id>:" -1 --format=%b` — or `Merge WP-<n>:` for `T-1`, `T-2`, `T-3`, `T-22`; merges made before `/land` copied handoffs have only trailers, so for those read the last commit of the merge's second parent, `git log -1 --format=%b <merge>^2`), especially Deviations, Not done and Gotchas: they are decisions and open questions you inherit, and `HANDOFF.md` only covers the previous task. Read the existing code in `src/` and `tests/`, and follow its patterns. Don't read ahead into unrelated tasks.

Before writing code, give the operator:
1. The modules and files you'll add or change.
2. The key types and function signatures, as Rust.
3. How you'll test it, including which test covers each acceptance criterion.
4. Anything in the spec that's wrong, underspecified, or in tension with `CLAUDE.md` or earlier tasks' choices (check `HANDOFF.md`).

Wait for the go-ahead.

## 5. Build

- Branch `task/<id>-<short-slug>` from `main`.
- Use only dependencies on CLAUDE.md's agreed list that the task actually needs. Ask before adding anything else.
- Only add the commands the task lists.
- Every acceptance criterion maps to at least one test.
- The operator is newer to Rust: keep it plain and idiomatic, and explain non-obvious ownership or lifetime choices under Gotchas.
- `cargo-insta` isn't installed: review each pending `.snap.new` and accept it by renaming it to `.snap`. Never bulk-accept. List every new or changed snapshot in the handoff.
- Done means `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
- Commit in small, focused commits prefixed `<id>:`. Finish with the handoff from `CLAUDE.md` as your final message, put the same text in the body of your last commit, and overwrite `HANDOFF.md` with it, first line `# <id> handoff (branch <branch>, model <your model ID>)`. Don't push or merge. After the handoff, end your final message with two lines (see `CLAUDE.md` for the rules): `Review: <recommended|optional> (<why>)` for this task, from its `risk` key and any deviations not agreed at plan time, then `Next: <id> (<model class>, <model name>)` for the task `/next` would pick once this one lands. Show them to the operator only: they go in neither `HANDOFF.md` nor the commit message.
