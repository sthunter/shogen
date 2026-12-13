---
name: shogen-dispatch
description: Dispatch a parallel batch of independent ready Shogen tasks to isolated worker subagents and cold reviewers while keeping context tight and focused. Triggered by "shogen dispatch", "sgn dispatch", or asking an orchestrator to dispatch or run a parallel batch of Shogen tasks.
---

# Dispatch Shogen Tasks (`shogen-dispatch` / `sgn dispatch`)

Coordinate a parallel batch of independent Shogen tasks using your harness's native subagents and workspace isolation. **You are the coordinator, not the implementer:** never edit repo code, never paraphrase task specs, never merge, and never run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`).

## Steps

1. **Preflight and select the batch (read-only):**
   - If `shogen` is not on `PATH`, stop and tell the user.
   - Confirm `git status --porcelain` has no tracked changes and check `shogen status` for anything already in flight.
   - Pull candidates from the IDs the user named, or `shogen ready --json` (default cap: 3 tasks unless the user specified another limit).
   - Inspect each candidate (`shogen show <id> --json`). Drop `operator` items and any item whose `readiness.ready` is `false`. Confirm all picked tasks share one merge target (`shogen plan show <plan> --json`, default `main`).
   - Enforce independence two ways:
     1. **Graph:** every picked pair must appear in `shogen show <id> --independent --json`.
     2. **Files:** from each spec, list the modules/files it will likely touch; if two candidates overlap, drop the later one and say why.
   - Present a crisp dispatch table (ID, title, model class, risk, likely files, merge target, and anything dropped) and **pause for go-ahead** unless the operator already named the tasks and authorized execution.

2. **Dispatch isolated workers (after go-ahead):**
   - Spawn one fresh worker subagent per picked task in its own isolated branch/workspace (using your harness's native branch/worktree isolation — never share one working tree across editing workers). Match the task's `model` class where the harness supports model selection.
   - Pass each worker the **verbatim** output of `shogen prompt <id>` — never summarize or paraphrase the spec from chat memory. Add only a short coordination wrapper stating:
     - its branch name `task/<id>-<short-slug>` cut from `<target>`, and its `--as <harness>-<model-slug>` identity;
     - stay strictly inside this item's acceptance criteria; send unrelated ideas/bugs to `shogen backlog add "..." --from <id> --type <type>` instead of fixing them inline;
     - run `shogen verify <id>` (and repo checks), commit with the full handoff in the last commit body, leave a clean tree, and stop (do **not** run `shogen done` unless the item lists `merged`, and never touch `<target>`);
     - if blocked or out of context, record a `gap` note, run `shogen release <id> --handoff -`, and stop.

3. **Cold review each finished task:**
   - As each worker finishes, check its state (`shogen show <id> --raw --json`), commit/verify status, and whether it released early. If it released or failed, report it as-is—do not debug or patch code yourself.
   - For each completed worker branch, invoke a fresh read-only `shogen-reviewer` subagent (`sgn review <id>`) with **only** the task ID and target branch—never pass worker explanations or chat history.

4. **Stop at the operator boundary:**
   - Return one compact dispatch report: each task's branch, `verify` outcome, review finding counts (`blocking` / `minor` / `clean`), any `assumption`/`gap` notes or follow-up backlog items created, and the exact next actions (`sgn merge <id>` for clean tasks, or findings to triage).
   - Wait for the operator to triage findings, authorize any fix round, or merge.
