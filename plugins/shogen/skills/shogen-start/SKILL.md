---
name: shogen-start
description: Pick up and execute the next Shogen task (or a specific task ID) with preflight checks, branching, claiming, verification, and handoff. Triggered by "shogen start", "sgn start", "pick up T-<n>", or asking to start the next Shogen task.
---

# Start a Shogen Task (`shogen-start` / `sgn start`)

Pick up a Shogen task cleanly from the repo's workflow or the standard Shogen loop.

## 1. Check for repo-local harness instructions

If `harness/next.md` exists in the current workspace, read it and follow it in full, passing any task ID the user named (or letting `shogen next` pick if no ID was given).

## 2. Standard workflow (repos without `harness/next.md`)

If `shogen` is not on `PATH`, stop and tell the user (`~/.cargo/bin` belongs on `PATH`). Stay read-only until preflight passes and the operator gives the go-ahead.

1. **Pick the task:** Use the task ID the user named, or run `shogen next`. If nothing is ready, stop and show `shogen status`.
2. **Inspect:** Run `shogen show <id> --json`. Stop if `kind` is `operator` or `readiness.ready` is `false` (list the failing preconditions). Find the merge target from the item's plan (`shogen plan show <plan> --json`), or note the current branch if standalone.
3. **Preflight (read-only):** Verify `git status --porcelain` has no tracked changes, the merge target branch exists, `shogen status` shows nothing in progress, and no unmerged `task/*` branches are left behind.
4. **Pause for go-ahead:** Report the chosen task, merge target, model class, and preflight results concisely, then wait for the operator's go-ahead before branching or claiming.
5. **Execute (after go-ahead):**
   - Branch `task/<id>-<short-slug>` from the merge target; commit only on this branch with `<id>:` commit subjects.
   - Run `shogen prompt <id>` and follow its protocol.
   - Claim with `shogen claim <id> --as <harness>-<model-slug>` (e.g. `antigravity-...`, `claude-code-...`, `opencode-...`, `codex-...`) and pass the same `--as` to every `shogen note`.
   - Decide routine choices within the item, record an `assumption` note, and carry on; ask the operator only for choices that are hard to undo or change scope. Capture unrelated ideas with `shogen backlog add "..." --from <id> --type <type>`.
   - Run declared verification (`shogen verify <id>`) and repo checks before finishing.
   - Commit with the full handoff in the last commit body. Run `shogen done <id> --handoff -` if the item lists the `merged` check (or follow the repo's `AGENTS.md`). Never run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`) unless explicitly asked.
