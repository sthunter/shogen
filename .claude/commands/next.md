---
description: Start the next Shogen task: pick it with `shogen next`, run preflight checks against its merge target, then work from `shogen prompt`
argument-hint: "[task-id] (default: what `shogen next` picks)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Bash(shogen status:*), Bash(shogen next:*), Bash(shogen show:*), Bash(shogen prompt:*), Bash(shogen plan show:*), Bash(git status:*), Bash(git branch:*), Bash(git switch:*), Bash(git log:*), Bash(git rev-parse:*), Bash(git diff:*), Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(cargo --version), Bash(rustc --version), Bash(jq:*)
---

You're starting the next Shogen task. Requested task: `$ARGUMENTS` (empty means let Shogen pick). Shogen is the source of truth: the task's spec, plan, upstream handoffs, notes, protocol and handoff template all come from `shogen prompt <id>`. Don't look for them in repo files.

If `shogen` isn't found, stop and tell the operator: `~/.cargo/bin` should be on PATH via `~/.zshenv`.

Until the preflight passes and the operator has seen the report, everything is read-only: don't fix anything, claim anything, create or switch branches, or start work. **Stop at the first failure** and report it with the relevant output.

## 1. Pick the task

- If `$ARGUMENTS` names one, use it. Otherwise use the item `shogen next` picks. If nothing is ready, stop and show `shogen status`.
- Read its fields with `shogen show <id> --json | jq '.sections[] | select(.key == "item" or .key == "plan" or .key == "readiness")'`.
- If its `kind` is `operator`, stop: it's the operator's to do.
- **Readiness.** If `readiness.ready` is false, stop and list the preconditions with `ok: false`. An item is ready only when every upstream item is accepted, and until the `merged` check exists that means landed: `/land` is the only thing that runs `shogen done`.
- **Merge target.** If the item has a plan, its target is `shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'`. If it has no plan, the target is the current branch; say so in the report.
- **Model class.** State the item's `model` class. If you're not the model for that class, say so before going further, so the operator can switch. Current mapping: `frontier` Claude Fable 5.2, `advanced` Claude Opus 5.5, `standard` Claude Sonnet 5.5, `lightweight` Claude Haiku 5.5. A `lightweight` task doubles as the cheap-model experiment: record how working from the prompt alone went, as a `finding` note.

## 2. Preflight

1. **Toolchain.** `cargo --version`. If it's not found, retry with `PATH=/opt/homebrew/opt/rustup/bin:$PATH`, and use that prefix for every cargo command this session.
2. **Clean tree.** `git status --porcelain` shows no tracked changes. Which branch you're on doesn't matter: the task branch is cut from the merge target, not from the current branch.
3. **Target exists.** `git rev-parse --verify refs/heads/<target>`.
4. **Nothing in flight.** `shogen status` shows nothing in progress. An in-progress item means the previous task hasn't landed: the operator needs to review it and run `/land` first. Work stays serial (one checkout) until Stage 2 worktrees, even when several items are ready.
5. **No stray task branches.** `git branch --list 'task/*' --no-merged <target>` is empty. Otherwise report them and stop.

Report the chosen task, its target, its model class (and whether you match it) and the preflight results in a few lines. **Then stop and wait for the operator's go-ahead.** Don't start step 3 in the same turn, even if every check passed.

## 3. Work from the prompt (after the go-ahead)

1. **Branch.** `git switch -c task/<id>-<short-slug> <target>`. Commit only on this branch; subjects start with `<id>:`. Don't push or merge.
2. **Base is green.** On the new branch, before changing anything: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `INSTA_UPDATE=no cargo test`. If any fail, stop and report: the target is broken, and that isn't this task's to fix. Leave the branch for the operator to delete.
3. **Follow the prompt.** Run `shogen prompt <id>` and follow it, including its Protocol section, with these additions for this repo:
   - **Identity.** Pass `--as <harness>-<model ID>` (e.g. `--as claude-code-claude-opus-5-5`), the format `AGENTS.md` sets, to every `shogen claim` and `shogen note`, so the store records who did the work. `/land` reads it back as the implementer.
   - **Repo rules.** `CLAUDE.md` applies in full: agreed dependencies only, `fmt --check`, `clippy -D warnings` and `test` pass before you finish, every snapshot change reviewed and listed (`cargo-insta` may be missing: review each `.snap.new` and rename it to `.snap`; never bulk-accept).
   - **Finishing.** Write the handoff using the template from the prompt, and put it in the body of your last commit: `/land` takes it from there.
     - If `shogen show <id>` lists a `merged` check, finish exactly as the prompt says, with `shogen done`.
     - Otherwise, **don't run `shogen done`**: commit and stop. The item stays in progress until the operator lands it, and `/land` runs `done` with your handoff, so done means "landed on the target". (`release` is still right if you have to stop before the work is finished.)
   - **Final message.** The handoff, then one line for the operator only (not in the commit): `Review: <recommended|optional> (<why>)`, recommended when the item has `risk: high` or you deviated from the spec in a way not agreed with the operator.
