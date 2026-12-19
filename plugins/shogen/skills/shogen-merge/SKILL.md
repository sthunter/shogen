---
name: shogen-merge
description: Merge a reviewed Shogen task branch onto its plan merge target with --no-ff, delete the branch, mark done if needed, and report the next ready task. Triggered by "shogen merge", "sgn merge", or "land T-<n>".
---

# Merge a Shogen Task (`shogen-merge` / `sgn merge`)

Merge a reviewed task branch onto its target branch and finish cleanup. Run only when the operator explicitly asks to merge/land the task (workers never touch the merge target on their own). **Stop at the first failure** without trying to fix code; abort any conflicted merge with `git merge --abort`. Never run `git push`.

## Steps

1. **Resolve the task, branch, and target:**
   - **Task ID:** Use the ID from the operator's message if given; otherwise infer `<ID>` from `git branch --show-current` (`task/<ID>-<slug>`). If neither matches, list `git branch --list 'task/*'` and stop.
   - **Branch:** Find the matching branch `git branch --list 'task/<ID>-*'`. Stop if none or multiple match.
   - **Item metadata:** Run `shogen show <ID> --raw --json` to read `title`, `state`, and `checks`, and `shogen show <ID> --json` for its plan.
   - **Target branch:** Use `target=<branch>` if given; otherwise `shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'` (default `main` if standalone).
2. **Preflight checks (stop on first failure):**
   - Clean tree: `git status --porcelain` shows no tracked changes.
   - Target exists: `git rev-parse --verify refs/heads/<target>`.
   - Up to date (or disjoint parallel wave): check `git merge-base --is-ancestor <target> <branch>`. If `<target>` is ahead, set `<base>` to `git merge-base <target> <branch>` and compare `git diff --name-only <base>..<target>` vs `git diff --name-only <base>..<branch>`:
     - If any files overlap: report how many commits `<target>` is ahead (`git rev-list --count <branch>..<target>`) and the overlapping paths, then stop.
     - If changed files are completely disjoint: proceed with `git merge --no-ff` (preserving the verified branch commit SHA for Shogen's `merged` check, still aborting on any merge conflict) and note in Step 6 that `<target>` was N commits ahead.
   - Item state matches its checks:
     - If `checks` includes `merged`: item should already be `done` (if still `in_progress`, warn and stop so the worker/operator can run `shogen done` first, or ask before proceeding).
     - If `checks` does **not** include `merged`: item must be `in_progress` (if already `done`, stop and say so).
3. **Merge onto target:**
   - `git switch <target>`
   - `git merge --no-ff <branch> -m "Merge <ID>: <title>"`
   - On any merge conflict, run `git merge --abort`, list the conflicted files, and stop.
4. **Release worktree and delete the task branch:**
   - If `<branch>` is checked out in an isolated worker workspace/worktree, follow this order: merge onto `<target>` (Step 3) → release/kill the worker holding the worktree → `git branch -d <branch>` (Git refuses to delete a branch still held by a worktree).
   - `git branch -d <branch>` (lowercase `-d`, refusing if unmerged).
5. **Finalize Shogen state:**
   - If `checks` includes `merged`: skip `shogen done` (Shogen derives `merged = pass` automatically on read).
   - Otherwise (no `merged` check, item still `in_progress`): pipe the last commit's handoff into `shogen done <ID> --handoff -` (`git log -1 --grep='^## Summary$' --format=%b HEAD^1..HEAD^2 | shogen done <ID> --handoff -`).
6. **Report:**
   - Print the target branch, merge commit SHA, deleted branch, whether `<target>` was N commits ahead (if applicable), and `shogen status` (confirming `<ID>` is accepted) plus `shogen next`.
   - Never push.
