---
description: Start the next Shogen task: run preflight checks, pick the task with `shogen next`, then work from `shogen prompt`
argument-hint: "[task-id] (default: what `shogen next` picks)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Bash(shogen status:*), Bash(shogen next:*), Bash(shogen show:*), Bash(shogen prompt:*), Bash(shogen list:*), Bash(git status:*), Bash(git branch:*), Bash(git log:*), Bash(git rev-parse:*), Bash(git diff:*), Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(cargo --version), Bash(rustc --version), Bash(jq:*)
---

You're starting the next Shogen task. Requested task: `$ARGUMENTS` (empty means let Shogen pick). Shogen is the source of truth: the task's spec, plan, upstream handoffs, notes, protocol and handoff template all come from `shogen prompt <id>`. Don't look for them in repo files.

If `shogen` isn't found, stop and tell the operator: `~/.cargo/bin` should be on PATH via `~/.zshenv`.

## 1. Preflight

Run these read-only checks. **Stop at the first failure** and report it with the relevant output. Don't fix anything, claim anything, create a branch or start work until the operator responds.

1. **Toolchain.** `cargo --version`. If it's not found, retry with `PATH=/opt/homebrew/opt/rustup/bin:$PATH`, and use that prefix for every cargo command this session.
2. **On main, clean.** The current branch is `main`, and `git status --porcelain` shows no tracked changes.
3. **Nothing in flight.** `shogen status` shows nothing in progress. An in-progress item means the previous task hasn't landed: the operator needs to review it and run `/land` first. Work stays serial (one checkout on `main`) until Stage 2 worktrees, even when several items are ready.
4. **No stray task branches.** List `task/*` (and legacy `wp/*`) branches not merged into `main` (`git branch --no-merged main`). If there are any, stop and report them.
5. **Main is green.** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `INSTA_UPDATE=no cargo test`.

## 2. Pick the task

- If `$ARGUMENTS` names one, use it. Otherwise use the item `shogen next` picks. If nothing is ready, stop and show `shogen status`.
- Read its fields with `shogen show <id> --json | jq '.sections[0] | {id, title, kind, state, triage, model, risk, checks}'`.
- If `kind` is `operator`, stop: it's the operator's to do.
- State the task's `model` class. If you're not the model for that class, say so before going further, so the operator can switch. Current mapping: `frontier` Claude Fable 5.2, `advanced` Claude Opus 5.5, `standard` Claude Sonnet 5.5, `lightweight` Claude Haiku 5.5. A `lightweight` task doubles as the cheap-model experiment: record how working from the prompt alone went, as a `finding` note.

Report the preflight results and the chosen task in a few lines.

## 3. Work from the prompt

Run `shogen prompt <id>` and follow it, including its Protocol section, with these additions for this repo:

- **Identity.** Pass `--as <your model ID>` (e.g. `--as claude-opus-5-5`) to every `shogen claim` and `shogen note`, so the store records who did the work. `/land` reads it back as the implementer.
- **Branch.** After claiming, create `task/<id>-<short-slug>` from `main` and commit only there. Commit subjects start with `<id>:`. Don't push or merge.
- **Repo rules.** `CLAUDE.md` applies in full: agreed dependencies only, `fmt --check`, `clippy -D warnings` and `test` pass before you finish, every snapshot change reviewed and listed (`cargo-insta` may be missing: review each `.snap.new` and rename it to `.snap`; never bulk-accept).
- **Finishing.** Write the handoff using the template from the prompt, and put it in the body of your last commit: `/land` takes it from there.
  - If `shogen show <id>` lists a `merged` check, finish exactly as the prompt says, with `shogen done`.
  - Otherwise, **don't run `shogen done`**: commit and stop. The item stays in progress until the operator lands it, and `/land` runs `done` with your handoff, so done means "landed on main". (`release` is still right if you have to stop before the work is finished.)
- **Final message.** The handoff, then one line for the operator only (not in the commit): `Review: <recommended|optional> (<why>)`, recommended when the item has `risk: high` or you deviated from the spec in a way not agreed with the operator.
