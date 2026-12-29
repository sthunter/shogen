# Next Shogen task

Start the next Shogen task: pick it with `shogen next`, run preflight checks against its merge target, then work from `shogen prompt`.

Any harness can follow this file. The task ID, if any, comes in the message that pointed you here (e.g. "follow harness/next.md for T-41"). With no ID, let Shogen pick.

Shogen is the source of truth: the task's spec, plan, upstream handoffs, notes, protocol and handoff template all come from `shogen prompt <id>`. Don't look for them in repo files.

If `shogen` isn't found, stop and tell the operator: `~/.local/bin` (or `~/.cargo/bin` for a Cargo install) should be on PATH via `~/.zshenv`.

Until the preflight passes and the operator has seen the report, everything is read-only: don't fix anything, claim anything, create or switch branches, or start work. **Stop at the first failure** and report it with the relevant output.

## 1. Pick the task

- If the message names a task, use it: passing an explicit `<id>` works for any claimable item (plan or standalone backlog). Otherwise use the item `shogen next` picks (which selects the next ready item from active plans only). If nothing is ready, stop and show `shogen status`.
- Read its fields with `shogen show <id> --json | jq '.sections[] | select(.key == "item" or .key == "plan" or .key == "readiness")'`.
- If its `kind` is `operator`, stop: it's the operator's to do.
- **Readiness.** If `readiness.ready` is false, stop and list the preconditions with `ok: false`. An item is ready only when every upstream item is accepted (`shogen done` runs at the verified branch tip after cold review before `sgn merge` lands it, so `merged` and all declared checks pass).
- **Merge target.** If the item has a plan, its target is `shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'`. If it has no plan, the target is the current branch; say so in the report.
- **Model class.** State the item's `model` class. If you're not the model for that class, say so before going further, so the operator can switch. Current mapping: `frontier` Claude Fable 5.2, `advanced` Claude Opus 5.5, `standard` Claude Sonnet 5.5, `lightweight` Claude Haiku 5.5. A `lightweight` task doubles as the cheap-model experiment: record how working from the prompt alone went, as a `finding` note.

## 2. Preflight

1. **Toolchain.** `cargo --version`. If it's not found, retry with `PATH=/opt/homebrew/opt/rustup/bin:$PATH`, and use that prefix for every cargo command this session.
2. **Clean tree.** `git status --porcelain` shows no tracked changes. Which branch you're on doesn't matter: the task branch is cut from the merge target, not from the current branch.
3. **Target exists.** `git rev-parse --verify refs/heads/<target>`.
4. **Nothing in flight.** `shogen status` shows nothing in progress. An in-progress item means the previous task hasn't landed: the operator needs to review it and run `sgn merge` first. Work stays serial (one checkout) until Stage 2 worktrees, even when several items are ready.
5. **No stray task branches.** `git branch --list 'task/*' --no-merged <target>` is empty. Otherwise report them and stop.

Report the chosen task, its target, its model class (and whether you match it) and the preflight results in a few lines. **Then stop and wait for the operator's go-ahead.** Don't start step 3 in the same turn, even if every check passed.

## 3. Work from the prompt (after the go-ahead)

1. **Branch.** `git switch -c task/<id>-<short-slug> <target>`. Commit only on this branch; subjects start with `<id>:`. Don't push or merge.
2. **Base is green.** On the new branch, before changing anything: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `INSTA_UPDATE=no cargo test`. If any fail, stop and report: the target is broken, and that isn't this task's to fix. Leave the branch for the operator to delete.
3. **Follow the prompt.** Run `shogen prompt <id>` and follow it, including its Protocol section, with these additions for this repo:
   - **Identity.** Pass `--as <harness>-<model ID>` (e.g. `--as claude-code-claude-opus-5-5` or `--as opencode-claude-sonnet-5-5`), the format `AGENTS.md` sets, consistently to every `shogen claim`, `shogen note`, `shogen verify`, `shogen done`, and `shogen release`, so the store records who did the work. `sgn merge` reads the claim owner back as the implementer.
   - **Repo rules.** `AGENTS.md` applies in full: agreed dependencies only, `fmt --check`, `clippy -D warnings` and `test` pass before you finish, every snapshot change reviewed and listed (`cargo-insta` may be missing: review each `.snap.new` and rename it to `.snap`; never bulk-accept).
   - **Finishing.** Write the handoff using the template from the prompt, put it in the body of your last commit, leave a clean tree, and run `shogen verify <id> --as <harness>-<model ID>` at HEAD (if commands are declared; if any fail, fix, commit, and re-run `verify`). **Don't run `shogen done` before cold review**, even when `merged` is in `checks`: stop with the item `in_progress` until cold review passes, then `sgn merge` (or the idle worker after clean review) runs `shogen done` at the verified branch tip before `--no-ff` merge. (`shogen release <id> --as <harness>-<model ID> --handoff -` is still right if you have to stop before the work is finished.)
   - **Final message.** The handoff, then one line for the operator only (not in the commit): `Review: <recommended|optional> (<why>)`, recommended when the item has `risk: high` or you deviated from the spec in a way not agreed with the operator.
