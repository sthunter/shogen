---
name: shogen-refine
description: Clean up and refine the Shogen backlog on demand (backfill --type and --from, recut partly covered items, tighten vague items) and end on one short pull-forward and cancel decision list. Triggered only on demand by "shogen refine", "sgn refine", or asking to refine or tidy the Shogen backlog.
---

# Refine the Shogen Backlog (`shogen-refine` / `sgn refine`)

Run a backlog refinement pass on demand (never automatically) so the backlog stays legible and the operator only has to review one short decision list.

## Guardrails

- If `shogen` is not on `PATH`, stop and say so (`~/.local/bin`, or `~/.cargo/bin` for a Cargo install, belongs on `PATH`). If `shogen status` reports no Shogen project for this directory, say so and stop.
- **Agent-level commands only:** modify backlog items only with `shogen edit` and `shogen note` (pass `--as <harness>-<model-slug>`).
- **Never run operator verbs** during a refine run: never run `shogen cancel`, `shogen plan import --apply`, `shogen approve`, `shogen close`, `shogen reopen`, or `shogen waive`. Those remain operator decisions.
- Never edit repo files or create plan, notes, or todo Markdown files in the repo.

## Steps

1. **Read current state and recent context:**
   - Run `shogen status`, `shogen backlog --json`, and `shogen plan list` (plus `shogen plan show <plan-id>` for active plans).
   - Inspect backlog items (`shogen show <id>`) and recently landed work (`shogen list --state done`, then `shogen show <id>` for recent handoffs and findings) to spot overlaps, partial coverage, or superseded work.
   - If the backlog is empty, say so and stop.

2. **Clean up with `shogen edit` and `shogen note` only:**
   - **Backfill metadata:** add missing `--type` (`fix`, `chore`, `idea`, `spike`, `enhancement`) and `--from <id>` where the origin is clear from context, handoffs, or notes.
   - **Partly covered items:** recut what remains with `shogen edit` (`--title`, `--summary`, `--spec`, `--criteria`) and attach `--from <covering-id>` to the item that covered the rest.
   - **Vague items:** tighten the title into an outcome (not an activity), add a concise `--summary` (at most 120 characters), and settle routine minor questions with `shogen note <id> --kind assumption "..."`.
   - **Fully covered, stale, overlapping, or low-payoff items:** leave the item untouched and list it under **Cancel** in step 3 (recording the reason as an `assumption` note with `shogen note <id> --kind assumption "..."` if helpful).

3. **End with one short decision list for the operator and stop:**
   - Briefly list the cleanups you applied (item IDs and what changed), then present one short decision list:
     - **Pull forward (at most 3 items):** one line per item on why now (what it unblocks, recent finding it answers, cost) and whether to run it directly (`sgn start <id>`) or batch `fix`/`chore` items into a small plan (`sgn draft`).
     - **Cancel:** items no longer needed, fully covered, stale, or too complex for the payoff — one line each on why — plus the exact copy-pasteable `shogen cancel <ids> --reason "..."` command(s).
     - **Leave parked:** brief count or note of `idea`/`spike` items intentionally left alone.
   - Stop for the operator's decision. Do not cancel items or import plans yourself.
