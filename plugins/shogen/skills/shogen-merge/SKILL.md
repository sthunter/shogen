---
name: shogen-merge
description: Merge a reviewed Shogen task branch onto its plan merge target with --no-ff, mark done at the branch tip if still in progress, delete the branch, and report the next ready task. Triggered by "shogen merge", "sgn merge", or "land T-<n>".
---

# Merge a Shogen Task (`shogen-merge` / `sgn merge`)

Merge a reviewed task branch onto its target branch and finish cleanup. Run only when the operator explicitly asks to merge/land the task (workers never touch the merge target on their own). **Stop at the first failure** without trying to fix code; abort any conflicted merge with `git merge --abort`. Never run `git push`.

## Steps

1. **Resolve the task, branch, and target:**
   - **Task ID:** Use the ID from the operator's message if given; otherwise infer `<ID>` from `git branch --show-current` (`task/<ID>-<slug>`). If neither matches, list `git branch --list 'task/*'` and stop.
   - **Branch:** Find the matching branch `git branch --list 'task/<ID>-*'`. Stop if none or multiple match.
   - **Item metadata:** Run `shogen show <ID> --raw --json` to read `title`, `state`, and `checks`, and `shogen show <ID> --json` for its `item` (`owner`), `verify`, `plan`, and (when `done`) `commits` sections.
   - **Target branch:** Use `target=<branch>` if given; otherwise `shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'` (default `main` if standalone).
2. **Preflight checks (stop on first failure):**
   - Clean tree: `git status --porcelain` shows no tracked changes.
   - Target exists: `git rev-parse --verify refs/heads/<target>`.
   - Up to date (or disjoint parallel wave): check `git merge-base --is-ancestor <target> <branch>`. If `<target>` is ahead, set `<base>` to `git merge-base <target> <branch>` and compare `git diff --name-only <base>..<target>` vs `git diff --name-only <base>..<branch>`:
     - If any files overlap: report how many commits `<target>` is ahead (`git rev-list --count <branch>..<target>`) and the overlapping paths, then stop.
     - If changed files are completely disjoint: proceed with `git merge --no-ff` (preserving the verified branch commit SHA for Shogen's `merged` check, still aborting on any merge conflict) and note in Step 6 that `<target>` was N commits ahead.
   - Item state is `in_progress` or `done` (stop on any other state, such as `open` or `cancelled`):
     - If `in_progress` (solo `sgn start` / `sgn fix` flow): confirm `<branch>` has a handoff commit (`## Summary` in its commit body) and is ready to mark done before merging. When `checks` includes `verify`, inspect the `verify` section of `shogen show <ID> --json` and confirm every declared command's `latest` run has `passed: true`, `clean: true`, and `head` matching `git rev-parse <branch>` before running `shogen done` or merging; stop if any declared command is missing (`latest: null`), failed, dirty, or stale.
     - If `done` (dispatched worker flow): confirm the `done` SHA in `shogen show <ID> --json` (`commits` section) matches `git rev-parse <branch>` (stop if extra commits landed after `done`).
3. **Mark done if `in_progress`:**
   - If `state` is `in_progress`: ensure `<branch>` is checked out (`git switch <branch>` if not already on it; if `<branch>` is held by a separate worker worktree, run `shogen done` from that worktree or via the idle worker). Read `owner` from the `item` section of `shogen show <ID> --json`. While on `<branch>` **before** switching to `<target>` or merging, pipe the branch handoff into `shogen done <ID> --as <owner> --handoff -` (explicitly passing `--as <owner>` so `SHOGEN_SESSION` in the merger's shell cannot override the implementer's attribution; omit `--as` only when `owner` is `null`; e.g. `git log -1 --grep='^## Summary$' --format=%b <target>..<branch> | shogen done <ID> --as <owner> --handoff -`) so `done` records the verified branch tip SHA and both `verify` and `merged` pass. Include any unfixed `minor` findings in the handoff if not already present. Stop on failure.
   - If `state` is already `done` at `<branch>` HEAD: skip `shogen done` and proceed directly to Step 4.
4. **Merge onto target:**
   - `git switch <target>`
   - `git merge --no-ff <branch> -m "Merge <ID>: <title>"`
   - On any merge conflict, run `git merge --abort`, list the conflicted files, and stop.
5. **Release worktree and delete the task branch:**
   - If `<branch>` is checked out in an isolated worker workspace/worktree, follow this order: merge onto `<target>` (Step 4) → release/kill the worker holding the worktree → `git branch -d <branch>` (Git refuses to delete a branch still held by a worktree).
   - `git branch -d <branch>` (lowercase `-d`, refusing if unmerged).
   - When `checks` includes `merged`, Shogen derives `merged = pass` automatically on read after the `--no-ff` merge (no post-merge `shogen done`).
6. **Report:**
   - Print the target branch, merge commit SHA, deleted branch, whether `<target>` was N commits ahead (if applicable), and `shogen status` (confirming `<ID>` is accepted) plus `shogen next`.
   - Never push.
