---
name: shogen-dispatch
description: Dispatch a parallel batch of independent ready Shogen tasks to isolated worker subagents and cold reviewers while keeping context tight and focused. Triggered by "shogen dispatch", "sgn dispatch", or asking an orchestrator to dispatch a batch or run/complete a Shogen plan.
---

# Dispatch Shogen Tasks (`shogen-dispatch` / `sgn dispatch`)

Coordinate independent Shogen tasks using your harness's native subagents and workspace isolation. **You are the coordinator, not the implementer:** never edit repo code, never paraphrase task specs, never push, and never run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`). Single-batch stop-before-merge is the default for plain `sgn dispatch`; merge clean waves only when the operator authorizes multi-wave execution (explicitly asking to run/complete a plan, or approving multi-wave at the Step 1 gate).

## Steps

1. **Preflight and select the batch (read-only):**
   - If `shogen` is not on `PATH`, stop and tell the user.
   - Confirm `git status --porcelain` has no tracked changes and check `shogen status` for anything already in flight.
   - Pull candidates from the IDs the user named, or `shogen ready --json` (default cap: 3 tasks unless the user specified another limit).
   - Inspect each candidate (`shogen show <id> --json`). Drop `operator` items (`OP-*`) and any item whose `readiness.ready` is `false`. If no ready `task` items remain (e.g., only `OP-*` items are ready), stop and hand back to the operator. Confirm all picked tasks share one merge target (`shogen plan show <plan> --json`, default `main`).
   - Enforce independence two ways:
     1. **Graph:** every picked pair must appear in `shogen show <id> --independent --json`.
     2. **Files:** from each spec, list the modules/files it will likely touch; if two candidates overlap, drop the later one and say why.
   - Present a crisp dispatch table (ID, title, model class, risk, likely files, merge target, and anything dropped) and **pause for go-ahead** unless the operator already named the tasks or explicitly authorized running the plan. When dispatching a `PLAN-<n>` without explicit multi-wave authorization, show the plan's wave roadmap and ask once: run hands-off across clean waves, or first wave only.

2. **Dispatch isolated workers (thin coordinator prompting):**
   - Spawn one fresh worker subagent per picked task in its own isolated branch/workspace (using your harness's native branch/worktree isolation — never share one working tree across editing workers). Match the task's `model` class where the harness supports model selection.
   - **Do not paste `shogen prompt` bodies into subagent prompts** (avoids truncation and `/tmp` redirects). Send only a thin coordination wrapper instructing the worker to:
     - run `shogen prompt <id>` as its first step and follow it verbatim;
     - work on branch `task/<id>-<short-slug>` cut from `<target>`, claim with `--as <harness>-<model-slug>`, and pass the same `--as` to every `note`;
     - stay strictly inside `<id>`'s acceptance criteria; send unrelated ideas/bugs to `shogen backlog add "..." --from <id> --type <type>` instead of acting on them;
     - run `shogen verify <id>` (and repo checks) at the final commit HEAD, commit with the full handoff in the last commit body, and leave a clean tree (never touch `<target>`);
     - follow `shogen prompt` and run `shogen done <id> --handoff -` when `merged` is in the item's `checks` (`item_checks`), and skip `shogen done` only when `merged` is absent so `sgn merge` finalizes the item;
     - if blocked or out of context, record a `gap` note, run `shogen release <id> --handoff -`, and stop.

3. **Cold review each finished task:**
   - As each worker finishes, check its state (`shogen show <id> --raw --json`), commit/verify status, and whether it released early. If it released or failed, report it as-is—do not debug or patch code yourself.
   - For each completed worker branch, invoke a fresh read-only `shogen-reviewer` subagent (`sgn review <id>`) with **only** the task ID and target branch—never pass worker explanations or chat history.

4. **Stop at the operator boundary (or advance clean waves if authorized):**
   - **Default (`sgn dispatch`):** Stop before merging. Return one compact dispatch report (each task's branch, `verify` outcome, review finding counts `blocking` / `minor` / `clean`, any `assumption`/`gap` notes or follow-up backlog items, and next actions such as `sgn merge <id>` or findings to triage) and wait for the operator.
   - **Authorized multi-wave mode (when asked to run/complete a plan, or approved at Step 1):**
     - If the wave is clean (`verify` passed, `0 blocking` findings across the wave, and `0` findings of any severity on `risk: high` items), merge each task onto `<target>` via `shogen-merge` (merging before releasing/killing worker worktrees and deleting branches) to unlock the next wave, then repeat from Step 1. Roll any merged-through `minor` findings (on normal-risk items) into the final summary so nothing is lost before operator sign-off.
     - **Hard-stop** and report to the operator on any `blocking` finding, any finding (including `minor`) on a `risk: high` item, failed `verify`, early worker release/failure, overlapping changed files when `<target>` has advanced, merge conflict, or when only `operator` items (`OP-*`) remain—still never pushing and never running operator verbs.
