---
description: Start the next bootstrap work package: read the handoff, run preflight checks, then plan the package
argument-hint: "[WP-id] (default: the next package whose dependencies have landed)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Bash(git status:*), Bash(git branch:*), Bash(git log:*), Bash(git rev-parse:*), Bash(git diff:*), Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(cargo --version), Bash(rustc --version)
---

You're starting a new bootstrap work package of Shogen. Requested package: `$ARGUMENTS` (empty means pick the next one).

## 1. Read

- `CLAUDE.md` (conventions, architecture, hard constraints).
- `HANDOFF.md` at the repo root, if it exists: the previous package's handoff. Treat its Deviations and Gotchas as decisions you build on.

## 2. Preflight

Run these read-only checks. **Stop at the first failure** and report it with the relevant output. Don't fix anything, create a branch or start work until the operator responds.

1. **Toolchain.** `cargo --version`. If it's not found, retry with `PATH=/opt/homebrew/opt/rustup/bin:$PATH`, and use that prefix for every cargo command this session.
2. **On main, clean.** The current branch is `main`, and `git status --porcelain` shows no tracked changes (untracked `HANDOFF.md` is fine).
3. **Previous package landed.** If `HANDOFF.md` names a branch, it must be merged into `main` (`git branch --merged main`, or the branch no longer exists and `git log main --merges --oneline` shows `Merge <id>:`). If not, stop: the operator needs to review it and run `/land` first.
4. **No stray WP branches.** List `wp/*` branches not merged into `main`. Report them; they're fine only if they're a deliberate parallel package.
5. **Main is green.** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `INSTA_UPDATE=no cargo test`.

## 3. Pick the package

- If `$ARGUMENTS` names one, use it.
- Otherwise, from `docs/IMPLEMENTATION_PLAN.md`'s "Bootstrap (before cutover)" section, pick the lowest-numbered package that hasn't landed on `main` and whose `depends` have all landed. A package has landed when `git log main --merges --oneline` shows `Merge <id>:`.
- If that's `T-1` (cutover), stop: it's an operator task.
- Check its `depends` have all landed; if not, stop and say which are missing.
- State the package's `model` class from its yaml block. If you're not that class (see "Reference: model classes"), say so before going further, so the operator can switch.

Report the preflight results and the chosen package in a few lines.

## 4. Plan (start in plan mode)

Read the package's spec and acceptance criteria, the plan's Goal, Constraints and Non-goals, the specs of its `depends` packages, and the Reference sections it relies on. For each `depends` package also read the handoff in its merge commit (`git log main --merges --grep "Merge <id>:" -1 --format=%b`; merges made before `/land` copied handoffs have only trailers, so for those read the last commit of the merge's second parent, `git log -1 --format=%b <merge>^2`), especially Deviations, Not done and Gotchas: they are decisions and open questions you inherit, and `HANDOFF.md` only covers the previous package. Read the existing code in `src/` and `tests/`, and follow its patterns. Don't read ahead into unrelated packages.

Before writing code, give the operator:
1. The modules and files you'll add or change.
2. The key types and function signatures, as Rust.
3. How you'll test it, including which test covers each acceptance criterion.
4. Anything in the spec that's wrong, underspecified, or in tension with `CLAUDE.md` or earlier packages' choices (check `HANDOFF.md`).

Wait for the go-ahead.

## 5. Build

- Branch `wp/<id>-<short-slug>` from `main`.
- Use only dependencies on CLAUDE.md's agreed list that the package actually needs. Ask before adding anything else.
- Only add the commands the package lists.
- Every acceptance criterion maps to at least one test.
- The operator is newer to Rust: keep it plain and idiomatic, and explain non-obvious ownership or lifetime choices under Gotchas.
- `cargo-insta` isn't installed: review each pending `.snap.new` and accept it by renaming it to `.snap`. Never bulk-accept. List every new or changed snapshot in the handoff.
- Done means `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
- Commit in small, focused commits prefixed `<id>:`. Finish with the handoff from `CLAUDE.md` as your final message, put the same text in the body of your last commit, and overwrite `HANDOFF.md` with it, first line `# <id> handoff (branch <branch>, model <your model ID>)`. Don't push or merge. After the handoff, end your final message with the single line `Next: <id> (<model class>, <model name>)` for the package `/next` would pick once this one lands (see `CLAUDE.md`). Show it to the operator only: it goes in neither `HANDOFF.md` nor the commit message.
