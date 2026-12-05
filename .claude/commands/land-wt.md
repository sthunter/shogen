---
description: Land one or more reviewed worktree tasks in order, from the main checkout. Each is trial-merged and checked in a scratch worktree before the target fast-forwards to it
argument-hint: "<task-id> [task-id ...] [target=<branch>] [rounds=N] [findings=B,M,D] (rounds/findings only with a single ID)"
disable-model-invocation: true
allowed-tools: Read, Bash(git status:*), Bash(git branch:*), Bash(git log:*), Bash(git merge:*), Bash(git merge-base:*), Bash(git rev-parse:*), Bash(git rev-list:*), Bash(git fetch .:*), Bash(git worktree add:*), Bash(git worktree list:*), Bash(git worktree remove:*), Bash(git -C:*), Bash(cd:*), Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(shogen show:*), Bash(shogen plan show:*), Bash(shogen done:*), Bash(shogen note:*), Bash(shogen ready:*), Bash(shogen next:*), Bash(shogen status:*), Bash(jq:*)
---

Arguments: `$ARGUMENTS`. The operator has reviewed these tasks and wants them landed in the order given. Each is on a `task/<ID>-<slug>` branch in its own worktree, `.claude/worktrees/<ID>`, made by `/dispatch`. This is `/land` (`.claude/commands/land.md`) for worktrees. Read `land.md` first: its trailers, merge message and `shogen done` step are reused exactly. This file changes only where the merge happens, how it's checked, and how the target moves.

How it works: each task is merged into a detached scratch worktree, `.claude/worktrees/_land`, at the target's tip, and checked there. Only then does the target fast-forward to that merge commit. So the target only ever moves to a tree that passed. A task branch that's behind the target, because another task landed first, needs no rebase as long as it merges cleanly.

Run cargo with `PATH=/opt/homebrew/opt/rustup/bin:$PATH` if `cargo` isn't found, and tests with `INSTA_UPDATE=no`. If `shogen` isn't found, stop. `rounds=` and `findings=` overrides are allowed only with a single ID.

**Stop at the first failure.** Report what failed with the relevant output, leave everything clean (`git -C .claude/worktrees/_land merge --abort` if a trial merge is open), and land none of the remaining IDs. Never revert anything, never fix anything, never push.

## Before the first task

- **You're in the main checkout:** `git rev-parse --show-toplevel` is not under `.claude/worktrees/`.
- **Target:** `target=<branch>` if given, else as `land.md` step 2 finds it. All IDs share it; if they don't, stop. `git rev-parse --verify refs/heads/<target>` must succeed. With a hub target such as `hub/plan-1-trial`, `shogen done` here means "landed on the hub". The operator merges the hub into the plan's merge target later. This file never does.
- **How the target moves.** `git worktree list --porcelain` shows where `refs/heads/<target>` is checked out:
  - **Not checked out anywhere (fetch mode):** the target moves with a fast-forward-only local fetch, and the main checkout isn't touched at all. Its branch and working tree don't matter. Use this for hub branches.
  - **Checked out in the main checkout (merge mode):** the main checkout must be clean (`git status --porcelain` is empty), and the target moves with `git merge --ff-only`.
  - **Checked out in any other worktree:** stop and say where.

  Never switch the main checkout's branch.

## For each ID, in order

1. **Find it.** Exactly one branch matches `git branch --list 'task/<ID>-*'`, and `git worktree list --porcelain` shows it checked out at `.claude/worktrees/<ID>`.
2. **Check the item,** as `land.md` step 2: it exists, it's `in_progress`, and it has no `merged` check.
3. **Check the worktree.** `git -C .claude/worktrees/<ID> status --porcelain` is empty. The branch has a handoff commit: `git log --format=%h --grep='^## Summary$' <target>..<branch>` isn't empty. The worker's own checks aren't trusted: the trial merge runs them again.
4. **Gather trailers and the handoff excerpt,** exactly as `land.md` step 4 says, with `<branch>` as the task branch.
5. **Trial merge.**
   - If `.claude/worktrees/_land` doesn't exist, create it: `git worktree add --detach .claude/worktrees/_land <target>`.
   - Otherwise it must be clean: `git -C .claude/worktrees/_land status --porcelain` is empty (if not, stop and show it). Then `git -C .claude/worktrees/_land switch --detach <target>`.
   - Merge: `git -C .claude/worktrees/_land merge --no-ff --no-commit <branch>`.
   - On a conflict, list the conflicted files (`git -C .claude/worktrees/_land diff --name-only --diff-filter=U`), then abort, record the land evidence note (below), and stop. Say that the branch needs `<target>` merged in, and that `/dispatch` can relaunch its worker for that.
6. **Check the merge.** In `.claude/worktrees/_land` run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `INSTA_UPDATE=no cargo test`. `cd` there for each command, so its own `.cargo/config.toml` and `.dev-home` apply. If any fails, abort the merge, record the land evidence note, and stop: the target hasn't moved. This replaces `land.md` steps 3 and 6, because this tree is exactly what the target becomes.
7. **Commit the merge** in `.claude/worktrees/_land`, with the message `land.md` step 5 specifies: subject, handoff excerpt, trailers. Pass it with `git -C .claude/worktrees/_land commit -F /dev/stdin` and a heredoc. Check it with `git -C .claude/worktrees/_land log -1 --format=%(trailers)`. Take `<merge>` from `git -C .claude/worktrees/_land rev-parse HEAD`.
8. **Move the target.**
   - **Fetch mode:** `git fetch . "<merge>:refs/heads/<target>"`. If you hold the hash in a shell variable, write it with braces, `"${merge}:refs/heads/<target>"`: in zsh `$merge:r` is read as the `:r` history modifier, and double quotes don't stop that. Pasting the literal hash avoids the problem. Never add a leading `+`: without it, git refuses anything but a fast-forward.
   - **Merge mode:** `git merge --ff-only <merge>`.
   - Then `git rev-parse refs/heads/<target>` must equal `<merge>`. If git refused, the target moved after step 5. Stop and say so: nothing is lost, so run `/land-wt` again.
9. **Clean up.** `git worktree remove .claude/worktrees/<ID>`. It refuses if the worktree has changes; then stop and show them. Then delete the branch:
   - **Merge mode:** `git branch -d <branch>`.
   - **Fetch mode:** `git branch -d` would refuse, because it checks the branch against the main checkout's branch, not the target. Check it yourself: `git merge-base --is-ancestor <branch> <target>` must succeed. Only then run `git branch -D <branch>`. If the check fails, stop: the target doesn't contain the branch.

   Leave `_land` in place: its `target/` keeps the next landing's build fast.
10. **Mark it done,** as `land.md` step 8: `git log -1 --grep='^## Summary$' --format=%b <merge>^1..<merge>^2 | shogen done <ID> --handoff -`. Report any warnings without acting on them.
11. **Record the land evidence note** on OP-3, in the format `/dispatch` describes under "Evidence": `shogen note OP-3 --kind finding --as orchestrator-claude-code-<your model ID> -`, text starting `Dispatch <ID> (land):`, with these lines:
    - `target` and `mode` (fetch or merge);
    - `behind_target`: `git rev-list --count <branch>..<target>` at step 5;
    - `trial_merge`: `clean` or the conflicted files;
    - `checks`: pass, or which failed;
    - `test_count`;
    - `result`: landed or stopped.

    Also record it when you stop at step 5 or 6.

## Report

For each task landed, report:
- `<merge>`;
- its trailers, given or inferred, as `land.md` step 9 says;
- the test counts from the trial merge;
- the `shogen done` result.

Name any IDs you didn't get to.

Then show `shogen ready`, and say which newly ready tasks `/dispatch` could start, with the same `target=`. End with `Next: <id> (<model class>)` as `land.md` step 9 does, or `Next: none`.
