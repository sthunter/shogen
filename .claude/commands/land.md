---
description: Land a reviewed task: check its branch, merge it into main with --no-ff, re-check, delete the branch, then mark it done in Shogen
argument-hint: "[rounds=N] [findings=B,M,D] to override inferred counts (lands the task branch you're on)"
disable-model-invocation: true
allowed-tools: Read, Bash(git status:*), Bash(git branch:*), Bash(git switch:*), Bash(git log:*), Bash(git merge:*), Bash(git rev-parse:*), Bash(git rev-list:*), Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(shogen show:*), Bash(shogen done:*), Bash(shogen next:*), Bash(shogen status:*), Bash(jq:*)
---

Arguments: `$ARGUMENTS`. Optional `rounds=N` is the number of operator review rounds (fix-up passes after the first handoff), and optional `findings=B,M,D` the review finding counts (blocking, minor, disputed); without them, step 4 infers both. There is no ID argument: the task is the branch you're currently on, and `<ID>` below means the ID taken from that branch name.

The operator has reviewed the task on the current branch and wants it landed on `main`. Do exactly the steps below, in order. **Stop at the first failure**: report what failed with the relevant output, leave the repo in a clean state (abort a failed merge with `git merge --abort`), and do not try to fix anything. Fixes belong in a session on the task branch, not here.

Run cargo with `PATH=/opt/homebrew/opt/rustup/bin:$PATH` if `cargo` isn't found. Run tests with `INSTA_UPDATE=no` so no snapshots get written. If `shogen` isn't found, stop and say so.

1. **Find the branch.** `git branch --show-current` must match `task/<ID>-<slug>` (e.g. `task/T-8-reimport` gives ID `T-8`). Otherwise stop, say which branch you're on, and list the `task/*` branches not yet merged into `main` so the operator can switch.
2. **Check the item.** `shogen show <ID> --json | jq '.sections[0] | {id, title, kind, state, owner, model, checks}'`. It must exist and be `in_progress`. If it's already `done`, or its checks include `merged`, stop: the implementing agent finishes it with `shogen done` itself, and this command only merges. (Once the `merged` check is in use, drop step 8 from this command.)
3. **Clean tree, green branch.** `git status --porcelain` must show no tracked changes. Then run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`. All must pass.
4. **Gather trailers** (before switching branches):
   - `Shogen-Item:` the ID.
   - `Model-class:` the item's `model` (omit if it has none).
   - `Implementer:` the item's `owner`, which `/next` sets to the model ID; `unknown` if it's empty or `operator`.
   - `Commits:` `git rev-list --count main..<branch>`.
   - `Review-rounds:` N from `rounds=N` if given. Otherwise infer it: every pass ends with a commit whose body carries the full handoff, so list them with `git log --format=%h --grep='^## Summary$' main..<branch>` and take that count minus one (the first handoff is not a review round). Omit the trailer if the count is zero.
   - `Review-findings: <B> blocking, <M> minor, <D> disputed`, from `findings=B,M,D` if given. Otherwise count the item's finding notes (`shogen show <ID> --json | jq '.sections[] | select(.key == "notes")'`): text starting `Review (blocking):` counts as blocking, `Review (minor):` as minor, `Review disputed:` as disputed, summed over all review rounds. Omit the trailer if there are no review notes at all.
   - The handoff excerpt: from the last commit on the branch whose body has a `## Summary` heading (`git log -1 --grep='^## Summary$' --format=%b main..<branch>`), keep only its `## Deviations from spec`, `## Not done`, `## Follow-ups created` and `## Gotchas` sections, verbatim, headings included. If there's no such commit, stop: there's no handoff to land.
5. **Merge.** Switch to `main` and run `git merge --no-ff <branch>`. Message: the subject `Merge <ID>: <title>` (the item's `title`); a blank line; the handoff excerpt; a blank line; then the trailers, one `Key: value` per line, as the last paragraph. Pass the message on stdin with `-F /dev/stdin` and a heredoc so the newlines survive (`git merge` doesn't accept `-F -`: it fails with "could not read file '-'" and merges nothing, so if the merge didn't create a commit, stop). Verify with `git log -1 --format=%(trailers)`. On a conflict, `git merge --abort` and stop, listing the conflicted files.
6. **Check main.** Run the same three cargo checks on `main`. If any fail, stop and report. Don't revert and don't run `shogen done`; the operator decides.
7. **Clean up.** `git branch -d <branch>` (lowercase `-d`: refuses if the branch isn't fully merged).
8. **Mark it done.** Pipe the full handoff into Shogen: `git log -1 --grep='^## Summary$' --format=%b HEAD^1..HEAD^2 | shogen done <ID> --handoff -`. Done means "landed on main" until the `merged` check takes over (T-11). Report any warnings it prints (such as a missing heading) without acting on them.
9. **Report** in a few lines: the merge commit, its trailers (say whether `Review-rounds` and `Review-findings` were given or inferred, and list the handoff commits `Review-rounds` was inferred from), the test counts, the branch deleted, and the `shogen done` result. Never push. End with the line `Next: <id> (<model class>)` from `shogen next`, or `Next: none` with `shogen status` if nothing is ready.
