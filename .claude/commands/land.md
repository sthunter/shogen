---
description: Land an accepted work package: check its branch, merge it into main with --no-ff, re-check, delete the branch
argument-hint: [rounds=N] to override the inferred count, e.g. rounds=1 (lands the WP branch you're on)
disable-model-invocation: true
allowed-tools: Read, Bash(git status:*), Bash(git branch:*), Bash(git switch:*), Bash(git log:*), Bash(git merge:*), Bash(git rev-parse:*), Bash(git rev-list:*), Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*)
---

Arguments: `$ARGUMENTS`. Optional `rounds=N` is the number of operator review rounds (fix-up passes after the first handoff); without it, step 4 infers the count from the branch. There is no ID argument: the package is the WP branch you're currently on, and `<ID>` below means the ID taken from that branch name.

The operator has reviewed the work package on the current branch and wants it landed on `main`. Do exactly the steps below, in order. **Stop at the first failure**: report what failed with the relevant output, leave the repo in a clean state (abort a failed merge with `git merge --abort`), and do not try to fix anything. Fixes belong in a session on the WP branch, not here.

Run cargo with `PATH=/opt/homebrew/opt/rustup/bin:$PATH` if `cargo` isn't found. Run tests with `INSTA_UPDATE=no` so no snapshots get written.

1. **Find the branch.** `git branch --show-current` must match `task/<ID>-<slug>` or legacy `wp/<ID>-<slug>` (e.g. `task/T-4-derived-state` gives ID `T-4`). Otherwise stop, say which branch you're on, and list the `task/*` and `wp/*` branches not yet merged into `main` so the operator can switch.
2. **Clean tree.** `git status --porcelain` must show no tracked changes (untracked files like `.claude/` or `HANDOFF.md` are fine). Otherwise stop.
3. **Check the branch.** Switch to it and run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`. All must pass.
4. **Gather trailers** (before switching branches):
   - `Package:` the ID.
   - `Model-class:` the `model` value in the package's yaml block in `docs/IMPLEMENTATION_PLAN.md` (omit if it has none).
   - `Implementer:` the model ID from `HANDOFF.md`'s first line (e.g. `claude-sonnet-5-5`), but only if that line names this package; otherwise `unknown`.
   - `Commits:` `git rev-list --count main..<branch>`.
   - The handoff excerpt: take the body of the branch's last commit (`git log -1 --format=%b <branch>`) and keep only its `## Deviations from spec`, `## Not done`, `## Follow-ups created` and `## Gotchas` sections, verbatim, headings included. Skip Summary and What changed: they stay in the branch's last commit, reachable on the merge's second parent. If the body lacks those headings (a fix round that left only a delta), use `HANDOFF.md` when its first line names this package, otherwise omit the excerpt and say so in the report.
   - `Review-rounds:` N from `rounds=N` in the arguments if given. Otherwise infer it: every pass ends with a commit whose body carries the full handoff, so list them with `git log --format=%h --grep='^## Summary$' main..<branch>` and take that count minus one (the first handoff is not a review round). Omit the trailer if the count is zero (no handoff commit at all). Remember whether N was given or inferred, for the report.
5. **Merge.** Switch to `main` and run `git merge --no-ff <branch>`. Message: the subject `Merge <ID>: <title>`, where the title is the WP heading in `docs/IMPLEMENTATION_PLAN.md` (e.g. `### WP-2: Projects and resolution`); a blank line; the handoff excerpt, so every package's deviations and gotchas are readable from `git log --first-parent main` (the full handoff stays on the branch's last commit); a blank line; then the trailers, one `Key: value` per line, as the last paragraph. Pass the message on stdin with `-F /dev/stdin` and a heredoc so the newlines survive (`git merge` doesn't accept `-F -`: it fails with "could not read file '-'" and merges nothing, so if the merge didn't create a commit, stop). Verify with `git log -1 --format=%(trailers)`. On a conflict, `git merge --abort` and stop, listing the conflicted files.
6. **Check main.** Run the same three checks on `main`. If any fail, stop and report. Don't revert; the operator decides.
7. **Clean up.** `git branch -d <branch>` (lowercase `-d`: refuses if the branch isn't fully merged).
8. **Report** in a few lines: the merge commit, its trailers (say whether `Review-rounds` was given or inferred, and list the handoff commits it was inferred from), the test counts, and the branch deleted. Never push. End with the single line `Next: <id> (<model class>, <model name>)` for the task `/next` would now pick (see `CLAUDE.md`: lowest-numbered task in the plan's "Bootstrap (before cutover)" section without a `Merge <id>:` on `main`, with every `depends` landed, its `model` class mapped through the plan's "Reference: model classes"; `Next: OP-1 (operator task, no model)` for the cutover).
