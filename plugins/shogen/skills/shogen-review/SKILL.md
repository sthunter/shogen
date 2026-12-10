---
name: shogen-review
description: Run an isolated, read-only code review of a Shogen task in a fresh shogen-reviewer subagent and record findings in Shogen. Triggered by "shogen review", "sgn review", or asking to review a Shogen task branch (e.g. "sgn review T-58").
---

# Review a Shogen Task (`shogen-review` / `sgn review`)

Launch a clean-context `shogen-reviewer` subagent so the review has no bias from implementation context.

## Steps

1. **Identify arguments:** Note the task ID if the user gave one, plus any optional `target=<branch>` or `since=<commit>`. If the user didn't give an ID, check `git branch --show-current` (for `task/<ID>-*`) or `shogen status` (for a single in-progress item) — or let the subagent resolve it.
2. **Invoke the fresh reviewer subagent:** Call `invoke_subagent` (or your harness's subagent tool with the `shogen-reviewer` agent in a fresh read-only context) with:
   - `TypeName`: `"shogen-reviewer"`
   - `Role`: `"Shogen Code Reviewer"`
   - `Prompt`: Pass **only** the minimal instruction, e.g.:
     `Review Shogen task <ID>` (plus `target=<branch>` / `since=<commit>` if provided; if no ID, `Review the current Shogen task`).
     **Do not** include implementation explanations, excuses, or prior conversation context in the prompt — the reviewer must judge the diff and `shogen show <ID>` cold.
3. **Wait and report:** Wait for `shogen-reviewer` to finish. When it replies, summarize the finding counts by severity and the recorded findings, then stop for the operator to triage. Do not start fixing findings automatically.
