---
name: shogen-review
description: Run a cold, read-only code review of a Shogen task (via a fresh shogen-reviewer subagent when available, or inline in skill-only or fresh sessions) and record structured findings in Shogen. Triggered by "shogen review", "sgn review", or asking to review a Shogen task branch (e.g. "sgn review T-58").
---

# Review a Shogen Task (`shogen-review` / `sgn review`)

Run a cold, read-only code review of a Shogen task and record structured findings in Shogen.

## 1. Delegate to `shogen-reviewer` (preferred when available)

If your harness provides the `shogen-reviewer` subagent (especially when this session already has implementation context), delegate to it so the review runs in a clean, read-only context:

1. **Identify arguments:** Note the task ID if the user gave one, plus any optional `target=<branch>` or `since=<commit>`. If the user didn't give an ID, check `git branch --show-current` (for `task/<ID>-*`) or `shogen status` (for a single in-progress item) — or let the subagent resolve it.
2. **Invoke the fresh reviewer subagent:** Call `invoke_subagent` (or your harness's subagent tool with the `shogen-reviewer` agent in a fresh read-only context) with:
   - `TypeName`: `"shogen-reviewer"`
   - `Role`: `"Shogen Code Reviewer"`
   - `Prompt`: Pass **only** the minimal instruction, e.g.:
     `Review Shogen task <ID>` (plus `target=<branch>` / `since=<commit>` if provided; if no ID, `Review the current Shogen task`).
     **Do not** include implementation explanations, excuses, or prior conversation context in the prompt — the reviewer must judge the diff and `shogen show <ID>` cold.
3. **Wait and report:** Wait for `shogen-reviewer` to finish. When it replies, summarize the finding counts by severity and the recorded findings, then stop for the operator to triage. Do not start fixing findings automatically.

## 2. Inline read-only review (skill-only harnesses or fresh sessions)

If your harness does not provide a `shogen-reviewer` subagent (for example, skill-only installs via `npx skills add`), or this is already a dedicated fresh review session where spawning a subagent isn't needed, run the review directly here.

### Strict constraints

- **Stay read-only on the repository.** Never edit files, write repo files, commit, switch branches, or run `git checkout`.
- Never run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`).
- If `shogen` is not found on `PATH`, stop and report that (`~/.local/bin`, or `~/.cargo/bin` for a Cargo install, belongs on `PATH`).

### Procedure

1. **Check for repo instructions:** If `harness/review.md` exists in the workspace, read it and follow it (along with the "Reviewing a task" section of `AGENTS.md` if present).
2. **Find task, target, and range:**
   - **Task ID:** Use the ID from the request; else the current `task/<ID>-*` branch (`git branch --show-current`); else the single in-progress item in `shogen status`.
   - **Target branch:** Use `target=<branch>` if given; else check the item's plan (`shogen show <ID> --json`, then `shogen plan show <plan> --json` for `merge_target`); else `main`.
   - **Branch:** `git branch --list 'task/<ID>-*'`.
   - **Range:** `<merge>^1..<merge>` if `git log <target> --merges --grep "Merge <ID>:"` finds a merge; otherwise `<target>...<branch>`. Stop and say so if nothing matches.
   - **Re-reviews:** If `since=<commit>` was given, also check `git log --format='%h %s' <commit>..<branch>` and inspect all callers of functions/types touched by fix commits.
3. **Load context and inspect diff:**
   - Run `shogen show <ID>` for the spec, acceptance criteria, plan constraints, upstream handoffs, and notes.
   - Review the diff (`git diff <range>`, `git log <range>`) and relevant source files for correctness, every acceptance criterion, edge cases, callers of changed shared code, and `AGENTS.md` architecture/hard constraints (if present).
4. **Record findings in Shogen (most severe first):**
   - Record each finding as its own note via `shogen note <ID> --kind finding --as review-<harness>-<model-slug> -` with exact stdin format:

     ```text
     Review (<severity>): <file>:<line> — <summary>
     Failure scenario: <concrete inputs or state, and what goes wrong>
     ```

     where `<severity>` is `blocking` or `minor`.
   - If there are no findings, record one note via the same command: `Review (clean): no findings`.
5. **Report and stop:** Return the count by severity (`blocking`, `minor`) and a concise list of recorded findings, then stop for operator triage. Do not fix anything.
