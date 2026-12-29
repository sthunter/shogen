---
name: shogen-fix
description: Fix review findings on an in-progress Shogen task branch, re-verify at HEAD, commit with an updated handoff, and request a targeted re-review. Triggered by "shogen fix", "sgn fix", or "sgn fix T-<n>".
---

# Fix Review Findings (`shogen-fix` / `sgn fix`)

Close the `sgn review -> fix -> re-review` loop on an in-progress task branch for both manual sessions and `shogen-dispatch`. Never push, never touch the merge target (`<target>`), and never run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`).

## Steps

1. **Preflight (read-only):**
   - If `shogen` is not on `PATH`, stop and tell the user (`~/.local/bin`, or `~/.cargo/bin` for a Cargo install, belongs on `PATH`).
   - Resolve `<ID>` from the request, the current `task/<ID>-*` branch (`git branch --show-current`), or the single in-progress item in `shogen status`.
   - Run `shogen show <ID>` (and `shogen show <ID> --raw --json` if needed) to confirm the item is `in_progress` and has `Review (...)` finding notes. Confirm you are on `task/<ID>-*` with no unrelated tracked changes (`git status --porcelain`).
   - Capture `<pre-fix-sha>` via `git rev-parse HEAD` **before** editing any files.

2. **Scope and triage:**
   - Fix all `Review (blocking): ...` findings by default (or the specific findings the operator selected in a manual run).
   - If only `Review (minor): ...` findings exist and the operator did not name any to fix, pause and ask before editing.
   - If you disagree with a finding after inspecting the code, record a dispute note instead of silently skipping it: `shogen note <ID> --kind finding --as <actor> -` with `Review disputed: <file>:<line> — <why>` (matching your claim `--as <harness>-<model-slug>`).
   - Keep fixes inside `<ID>`'s spec and acceptance criteria; park deferred or out-of-scope follow-ups with `shogen backlog add "..." --from <ID> --type <type>` (`fix`, `chore`, `idea`, `spike`).

3. **Commit and verify at HEAD:**
   - Run the repo checks (formatting, lint, tests), then commit on `task/<ID>-*` with `<ID>:` commit subject(s) and an updated structured handoff (`## Summary`, `## What changed`, `## Verification`, `## Deviations from spec`, `## Not done`, `## Follow-ups created`, `## Gotchas`) in the last commit body. Record any unfixed `minor` findings under `## Not done` or `## Gotchas`.
   - Leave a clean working tree (`git status --porcelain`), then run `shogen verify <ID>` at the new commit HEAD. If a check fails, fix it, commit, and re-run `shogen verify <ID>`.
   - Keep the item `in_progress` — do **not** run `shogen done` (or `shogen release`) here; `shogen done` runs only after re-review passes cleanly.

4. **Handoff:**
   - Report the fix commit SHA, `shogen verify` outcome, any disputed findings or backlog items created, and print the exact next step for cold re-review:

     ```text
     sgn review <ID> since=<pre-fix-sha>
     ```
