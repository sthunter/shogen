---
name: shogen-start
description: Pick up and execute the next Shogen task (or a specific task ID) with preflight checks, branching, claiming, verification, and handoff. Triggered by "shogen start", "sgn start", "pick up T-<n>", or asking to start the next Shogen task.
---

# Start a Shogen Task (`shogen-start` / `sgn start`)

Pick up a Shogen task cleanly from the repo's workflow or the standard Shogen loop.

## 1. Check for repo-local harness instructions

If `harness/next.md` exists in the current workspace, read it and follow it in full, passing any task ID the user named (or letting `shogen next` pick if no ID was given).

## 2. Standard workflow (repos without `harness/next.md`)

If `shogen` is not on `PATH`, stop and tell the user (`~/.local/bin`, or `~/.cargo/bin` for a Cargo install, belongs on `PATH`). Stay read-only until preflight passes and the operator gives the go-ahead.

1. **Pick the task:** Use the task ID the user named, or run `shogen next`. If nothing is ready, stop and show `shogen status`.
2. **Inspect:** Run `shogen show <id> --json`. Stop if `kind` is `operator` or `readiness.ready` is `false` (list the failing preconditions). Find the merge target from the item's plan (`shogen plan show <plan> --json`), or note the current branch if standalone.
3. **Preflight (read-only):** Verify `git status --porcelain` has no tracked changes, the merge target branch exists, `shogen status` shows nothing in progress, and no unmerged `task/*` branches are left behind.
4. **Pause for go-ahead:** Report the chosen task, merge target, model class, and preflight results concisely, then wait for the operator's go-ahead before branching or claiming.
5. **Execute (after go-ahead):**
   - Branch `task/<id>-<short-slug>` from the merge target; commit only on this branch with `<id>:` commit subjects.
   - Run `shogen prompt <id>` and follow its protocol.
   - Claim with `shogen claim <id> --as <harness>-<model-slug>` (e.g. `antigravity-...`, `claude-code-...`, `opencode-...`, `codex-...`) and pass the same `--as <harness>-<model-slug>` to every `shogen note`, `shogen verify`, `shogen done`, and `shogen release`.
   - Decide routine choices within the item, record an `assumption` note, and carry on; ask the operator only for choices that are hard to undo or change scope. Capture unrelated ideas with `shogen backlog add "..." --from <id> --type <type>`.
   - Run repo checks, commit with the full handoff in the last commit body, and leave a clean tree, then run `shogen verify <id> --as <harness>-<model-slug>` at the final commit HEAD. If a check fails, fix it, commit, and re-run `shogen verify <id> --as <harness>-<model-slug>`.
   - Stop with the item still `in_progress`: do **not** run `shogen done` before cold review, even when `merged` is in `checks` (if blocked or stopping early, run `shogen release <id> --as <harness>-<model-slug> --handoff -`). Report the branch, commit HEAD, and verify outcome, then point to `sgn review <id>`. After review passes (and any `sgn fix <id>` rounds finish), `sgn merge <id>` runs `shogen done` at the verified branch tip before merging (or run `shogen done <id> --as <harness>-<model-slug> --handoff -` yourself if explicitly instructed after review). Never run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`) unless explicitly asked.
