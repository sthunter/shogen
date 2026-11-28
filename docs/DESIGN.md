# Shogen: Design notes

Status: 2026-11-28, v3. Brought in line with implementation plan revision 8 and charter v4.4: two item kinds (`task` as `T-n` and `operator` as `OP-n`), and Stage 2 runner/liveness/git architecture notes added. The runner and monitor are Stage 2, the board is Stage 3, and everything else waits for evidence (Stage 4).

- **What this is:** design intent and the reasoning behind it, mainly for stages not yet planned in detail (the runner and monitor, the board). It is **not authoritative.** Where the implementation plan covers something, the plan wins, and the section here names the package instead of restating it.
- **Numbering:** sections keep the numbers the plan cites (5.1 to 5.18, 8). The old section 8.1 ("Under consideration") moved to `SHOGEN_IDEAS.md` as I-10. The charter is `docs/SCOPE.md`.
- **Lifetime:** once references exist (T-16, now in the plan's backlog), these sections are loaded into Shogen as references split by topic, and this file leaves the repo. Until then it stays.
- **Keeping it honest:** when a later plan builds a section, cut the section down to a pointer at that plan's packages plus any reasoning the plan doesn't carry.

## 5. Design

### 5.1 Data model: nodes, typed references, labels

**Built:** T-3 and T-22 (schema v1 in the plan).

**Nodes** (things with IDs): plan (`PLAN-n`), task (`T-n`), operator item (`OP-n`); later, decision (`D-n`) and reference (`R-n`). A **task** (`kind: task`) is any agent-executable unit of work—standalone (created with `shogen add`, editable directly) or inside a plan (plan-owned, ordered in waves). An **operator item** (`kind: operator`) is a task only the operator does, such as the cutover. The runner never dispatches one, and only the `operator` actor can create, claim, release or complete it (T-22, T-5). Code review packages (`REV-n`) live in their own `reviews` table (T-17), not `items`, so readiness, `next` and plan progress never have to filter them. Checkpoints are not items: they are records the operator sets on an item or between two waves of a plan (5.13). **Records attached to a node:** notes, checkpoints, verification runs, code review findings, events.

**Edges** are structured field references, the same in plan files, CLI flags and the store, written as rows in one `edges` table. The vocabulary is closed and validated; a new edge type is a schema change.

| Reference | From → to | Meaning | Arrives |
|---|---|---|---|
| `depends` | item → item | execution order: waits until the upstream is accepted | T-3 |
| `plan` | item → plan | membership | T-3 |
| `reviews` | code review package → item | code review link | T-17 |
| `from` | item → item | where a captured item was discovered | later (T-12) |
| `refs` | item or plan → reference | reference material used | later (T-16) |
| `decisions` | item or plan → decision | decision in force | later (T-18) |
| `spawned_from` | plan → plan or item | sub-plan origin | later (Stage 4) |
| `revises` / `supersedes` | plan or item → item | revision after acceptance | later (Stage 4) |

Ordering between plans (`after`) is a plan key read by the runner, not an edge (PLAN-2, ideas I-8).
**Everything else is derived:** accepted, ready, blocked, stale, plan progress, impact, and backlinks such as "referenced by" (a query over `edges`, never a stored field).

**Summary:** an optional one-line `summary` per item, shown in `list`, `plan show`, `status` and the TUI roster (T-22, T-6).

**Labels:** `track` (single-valued, for grouping in lists and the monitor) and `risk` (`high` with a one-line reason). Risk is a signal, never a gate: it decides how much checking a result gets, while the `model` class decides who executes. Both are set in the plan and change by re-import.

**Scope** is a runner input, not a label: a plan's `scope` and an item's `touches` (which replaces the plan's scope for that item). Restrict scope syntax to directory prefixes (`audio/**`) and exact file paths (`Cargo.toml`)—not arbitrary globs—so overlap checks are exact, trivial and easy to explain in `shogen why`. An item with neither overlaps everything. Overlapping items never run at the same time (5.13). Arrives with PLAN-2.

### 5.2 Lifecycle and the board

**Built:** stored states (`open`, `in_progress`, `done`, `cancelled`, the same for every kind, including operator items) and the transition table (T-5, with operator verbs from T-9 and T-10); computed columns (T-4).

**The monitor (Stage 2)** shows T-4's computed columns read-only, alongside the plan strips and roster (5.15).

**For the board (Stage 3):**
- The only pick-and-place moves are operator transitions: triage (Backlog → Ready), approve and reopen. Everything else is a verb: a detail-pane button, the right-click menu or a key.
- Rows are optional: group by track, plan or owner, or not at all.
- Checkpoints show on their item or as a band between waves. Reached checkpoints, ready operator items, failed checks, stalled sessions and plans awaiting approval appear in the attention queue.

### 5.3 Gates, operator overrides and intervention

**Built:** the check registry (T-4); `approve <plan>`, `reopen`, `close`, `cancel` (T-9); waivers and upstream flags (T-10); `plan cancel-remaining` (T-20).

**The reasoning:**
- **Why gates are declared, never defaulted:** hard gates on every step eat velocity and leave stuck blockers behind, such as an attestation nobody remembers or a code review that never ran.
- **Checkpoints are the operator's.** They decide how long a plan runs on its own, so only the operator sets them; plans never declare or suggest them. They are stored, so they carry across runs until reached, and they can be set or cleared at any time (5.13). Reaching one pauses the plan's auto mode and clears the checkpoint; resuming continues. If the live test finds a problem, reopen the item that broke, or revise the plan with a fix item and re-import, then resume.
- **One stop mechanism.** Checkpoints replace holds (a plan hold is auto off; an item hold is a checkpoint) and item-level `operator` checks (an item you want to check gets a checkpoint, which carries across runs until reached). The plan's own `operator` check, the end-of-plan approval, is the only check that waits on a person.
- **Overrides:** every computed state has an override verb with a required reason. It is recorded in `events`, badged on the card and shown in the next agent's slice.
- **Invalid verification:** when an agent claims done on a check it encoded wrongly, use `waive --check` if the work is right and the check is wrong. If the work isn't done, `reopen --reason`, correct the criteria in the plan and re-import.
- **Agents don't block:** an agent that can't continue records a `gap` note and releases with a handoff. Stopping work is the operator's: auto off or a checkpoint.
- **Upstream changes are flagged, never silent:** a cancelled upstream flags its dependents; a reopened upstream flags dependents already in progress (T-10).

### 5.4 Mouse (clicks only)

- **Stage 2 TUI:** click to select, click again to expand in place, scroll, and the controls on the plan overview: a click on an item or on the gap between two waves to set or clear a checkpoint, the auto toggle, resume at a reached checkpoint, and step. Also: an interactive session on a ready item. A key toggles mouse capture off so you can select text natively.
- **Stage 3 (board):** right-click verb menus that show key bindings, triage buttons and attention-card options, each intervention with a reason prompt.
- No drag.

### 5.5 Context slice

**Built:** T-7 (section order, generated protocol, snapshot at claim).

**The reasoning:**
- Implementers get the slice pushed, because cheaper models follow injected context more reliably than an instruction to fetch it.
- Pointers rely on the agent noticing it needs more, so the slice leans toward completeness for anything the spec references, and the protocol is spelled out rather than assumed.
- Later sections join without reordering the existing ones: overrides, rejections and findings at the top (T-9, T-17); declared verification and its latest status (T-25); decisions and references once those leave the backlog (T-18, T-16).

### 5.6 Handoffs and evidence

**Built:** the template and the `Verification` heading (T-5), `plan report` (T-21). The `$EDITOR` round trip is in the backlog (T-14).

**Evidence (T-25):** items declare `verify` commands in the plan. Shogen runs them as child processes (argv, never a shell) and records the command, exit code, duration, HEAD, tree state and an output tail. The `verify` check passes on a recorded passing run of each declared command at the done commit. The handoff explains; the recorded run proves. `plan report` sets them side by side and flags mismatches. In Stage 1 the agent runs `shogen verify <id>` as part of the protocol; in Stage 2 the runner runs it after `done` when the session didn't.

### 5.7 Code review and remediation (harness-agnostic)

**Planned:** T-17 (code review packages, findings, the `code-review` check, remediation), OP-2 (manual experiment), Stage 2 (dispatch).

- **Terms:** *code review* checks one item's code and produces findings; *remediation* fixes its blocking findings. Each can be automated (agents the runner dispatches) or manual (the operator). *Approval* is only the end-of-plan sign-off (5.3), a checkpoint is a pause to check in, and checking a draft plan is preflight. None of these is a review.
- **Code review is a check:** `code-review` in an item's `checks`. There is no advisory mode: minor findings never block, so a code review that must pass already lets the small things through. The default is no code review.
- **Automated or manual:** an automated code review is a reviewer agent; a manual one is the operator (or the `/review` command) submitting findings with the same `shogen findings submit`, so both feed the same check. The runner dispatches automated code review and remediation like any other work, when the plan's auto is on; there is no separate setting. `shogen review run REV-n` runs the reviewer agent by hand (OP-2 does that before any dispatch code exists).

1. `done` on an item with the `code-review` check creates a linked code review package (`reviews: T-12`) and queues it. It doesn't run inline, because a multi-minute nested review would block the implementer's own tool call.
2. An automated code review runs as `shogen review run REV-n`: a headless child process in the item's worktree (5.13), launching the configured reviewer harness with a fixed prompt.
3. **The CLI is the adapter.** The reviewer prompt tells the agent to run `shogen show REV-n` for its context, review the code with read-only tools, and submit with `shogen findings submit REV-n -`. Shogen validates the JSON and returns readable errors, so the agent fixes and resubmits within the same run. This works the same for Claude Code and OpenCode.
4. **Reviewer permissions:** read tools, git read commands, `shogen show` and `shogen findings submit`, which is its only write path and accepts findings only for its own open code review package.
   - Claude Code: `--tools` plus pattern-based `--allowedTools`.
   - OpenCode: a custom read-only agent selected with `--agent`. Verify how `run` handles permissions in your version.
5. **Code range:** initial `base_head` (at first claim, preserved across `release`/reclaim and `reopen`/remediation), per-session `claim_head`, and `done_head` (T-11), so the review slice says "review `git diff <base>..<done>`" (alongside `<claim>..<done>` on re-review). Recorded verification runs (T-25) are in the code review slice too.
6. **Findings schema:** T-17, starting from the operator's `/review` format.
7. **Routing and remediation:** blocking findings reopen the item and lead its next slice. Remediation happens on the same item and branch: automated when the runner re-dispatches it, manual when the operator fixes it or launches an interactive session. The remediating session answers each blocking finding as `fixed`, `disputed` or `won't-fix`, and its `done` starts the re-review. Minor findings become notes, and backlog tasks with one command. Both `disputed` and `won't-fix` on blocking findings require re-reviewer agreement or operator escalation (attention queue), alongside reaching the round cap. **No agent approves an item or self-clears a blocking finding.** A reviewer that exits without submitting surfaces as "review produced no findings submission".
8. Rounds are capped (default 2). Model roles (cheap implementer, strong reviewer) are set per launcher, and the reviewer shouldn't be the model that implemented the item (`SHOGEN_IDEAS.md` I-2).

### 5.8 Decision records

**Later:** T-18, in the plan's backlog. Until then, `assumption` notes and `plan report` carry what agents decided on their own.
- **Record:** title, context, decision, alternatives, consequences, **status** (proposed, accepted, superseded, rejected), **scope** (project, track, plan or item), optional **pinned**.
- **Agents only propose;** the operator accepts, edits or rejects from the attention queue.
- **Capture at the moment:** resolving a decision request offers "record as decision", prefilled.
- **Retrieval by scope:** slices include accepted decisions along the scope chain. Each gets title and one line; directly linked ones get full text; pinned ones always appear. Superseded decisions appear only as a pointer from their replacement.
- `shogen export decisions --to <path>` when you want an ADR committed.

### 5.9 Decision requests, roles, orchestrators

**Stage 2:** session records (the runner's launch records, 5.13). **Later:** decision requests (T-18), the operator guard, deny rules and parent labels (T-19), all in the backlog.
- **Decision request:** a question, options, the agent's recommendation and the assumption it is proceeding on. Non-blocking by default: it appears in the attention queue and is answered while work continues. Only the operator can make one blocking.
- Later, with decision requests: `shogen wait <request-id> --timeout 10m` polls the store (no network) so an orchestrator can wait on the operator.
- **Session labels:** `SHOGEN_SESSION` or `--as` set the actor (since T-3). Parent labels (`orch-1/worker-3`) come with T-19.
- **Operator items** can be claimed, released and completed only by the `operator` actor, and only the operator can create one (`add --kind operator`), because an operator task stops the items that depend on it (T-5, T-22). Checkpoints and the auto toggle are operator-only for the same reason.
- **Roles are a convention.** Operator verbs (approve, waive, close, cancel, triage, import and re-import) will require `--operator` or an interactive confirmation once T-19 lands, and launched sessions get deny rules for them. This guards against well-meaning overreach, not adversaries. Until then, `approve <plan>`, `waive` and operator-item mutations are enforced `operator_only` (T-22, T-5, T-9, T-10).
- **External orchestrators** drive the same deterministic runner step (`run --once`), or claim and prompt items themselves (UC13).

### 5.10 Store, projects and repos

**Built:** T-1 (home and store), T-2 (projects and resolution), T-15 (`init` outside a repo, `backup`). Project maintenance and `doctor` are in the backlog (T-26).

**Costs to keep in mind:**
- Sandboxes may block writes outside the working directory: allow the command or `~/.shogen`.
- One file holds every project: back it up regularly (`backup`, T-15).
- Project scoping is a convention; `--all` is explicit.
- Local disk only, never a synced folder.

**Not yet planned:** the repo label as a field on items, for multi-repo projects.

### 5.11 Plans: revision, impact, planning context

**Built:** create-only import (T-6), re-import with store-assigned versions, `base` and `new-<n>` keys (T-8), `shogen plan format` (T-23).

- **The plan owns its items.** `edit` refuses items that came from a plan; changes go through the plan file and a re-import (T-22, T-8). A plan and its items can't drift apart, and re-import has no local-edit conflicts to resolve.

**Later (Stage 4):**
- **After acceptance, a revision is a new plan,** which `revises` the accepted work and whose packages `supersede` the old ones once accepted. With loose coupling, the simplest form is a new plan that runs `after` the first.
- **Impact:** `shogen impact <id|plan>` lists transitive dependents across tracks, including accepted work. Computed, never acted on automatically, and it follows declared edges only.
- **Planning context:** `shogen context <id|plan> --planning` gives a planning agent what it needs to draft a small sub-plan: specs, decisions, references, handoffs and notes of the revised work; the impacted items; the parent plan's constraints.

### 5.12 Inbox and triage

**Built:** the `triage` verb (T-5). `add` creates items in `backlog` (T-22), so nothing an agent captures is dispatched until the operator triages it as ready. Imported items default to `ready`, and the plan's draft status gates them until activation. Only `ready` items enter the ready computation; `shaping` items show in the attention queue with their age.

**Later (T-12):** capture with provenance (`add --from`), an untriaged state and an Inbox column, `default_project`.

### 5.13 Automation: the runner, worktrees and launchers

**Planned:** Stage 2 (PLAN-2). Shogen launches harnesses itself, in worktrees it created: headless as child processes for runs, or interactive in the operator's terminal. That keeps launchers uniform across harnesses, keeps worktrees out of the repo, and gives the runner an exit code (and, headless, a log) for every session.

- **The runner is one deterministic step** (ideas I-5): read a store snapshot, the runner config and the current time; decide; record each decision with its reasons; then act. `shogen run --once [--plan <p>]` does one pass and exits. `run --watch` repeats it on a poll. `run --dry` prints what it would decide, recording and acting on nothing. The operator, an agent, a cron job or the TUI can drive the same step. `shogen why <id>` explains an item from its recorded decisions.
  - **Concurrency and dispatch-to-claim atomicity:** wrap `Read + Decide + Record` in a single `BEGIN IMMEDIATE` transaction (`Decide` is pure in-memory Rust over a small snapshot, microseconds) so concurrent passes (TUI, CLI, cron, external orchestrator) never double-dispatch the same item or overshoot `max_parallel`, and each caller acts only on decisions it recorded. Have `Record` atomically claim the item for the new `SHOGEN_SESSION`, and make `shogen claim` idempotent for the same actor (`owner == actor` returns OK) so a spawned session's initial `claim` succeeds without leaving a race window between dispatch and claim.
  - **Event log hygiene:** deferral events are edge-triggered—record a deferral event only when an item's deferral reason *changes*, never on every `--watch` poll. Snapshot loading skips heavy payloads (claim slices, verify tails).
- **Two stored controls, and a pause** (they replace revision 5's undefined manual and auto modes, and holds):
  - **Auto, per plan:** the operator's selection, on or off, switchable at any time. On, the runner keeps dispatching the plan's ready items; off, it dispatches nothing new, and sessions already running finish. A newly activated plan starts with the operator's last selection in the project (off the first time), and a plan keeps its own selection across runs and restarts. With auto off, `step` dispatches one ready item.
  - **Checkpoints:** a row in the store, on an item ("after this is accepted") or on the gap between two waves of a plan ("once this wave is accepted"). The operator sets or clears them at any time, before or during a run, and they carry across runs. A checkpoint fires when its item, or the last item of its wave, becomes accepted, and then clears itself. **Wave checkpoint rules:** a checkpoint at `wave:N` acts as a dispatch barrier for all items in `wave > N` until it fires and is resumed (otherwise independent branches in wave `N+1` would outrun a slow item in wave `N`), and wave completion ignores `backlog`, `shaping` and `cancelled` items so dormant items never block a checkpoint from firing.
  - **Paused:** a checkpoint firing pauses the plan's auto mode without changing the operator's selection. Nothing new is dispatched until the operator resumes (or switches auto off and on again).

  A fully autonomous run is auto on with no checkpoints. Every change to these controls is an event, and all of them are inputs to every decision, so `why` can say "not dispatched: PLAN-2 paused (checkpoint after T-9 reached 14:02)". CLI: `shogen checkpoint <id> | <plan> wave:<n> [--clear]`, `shogen auto <plan> on|off`, `shogen resume <plan>`, `shogen step <plan>`.
- **Behavior:** an item becoming accepted dispatches its newly ready dependents while the plan's auto is on and not paused, within the concurrency cap. A failed check reopens the item with a rejection note, up to the round cap, then goes to the attention queue. The runner never dispatches an operator item. Other plans aren't affected by one plan's auto. No daemon.
- **Reaching a checkpoint** pauses the whole plan, not just the work downstream of the checkpoint: stop means stop, and the operator resumes into one known state. "Needs you" shows the stage report (`plan report --since <previous checkpoint> --through <this one>`) and a test worktree under `~/.shogen/worktrees/`, pinned to the hub commit at the moment the checkpoint fired. Sessions that finish while you test merge into the hub without shifting your test, and the operator's own checkout is never touched. Resuming is one action.
- **Scopes:** the runner never runs two items at once whose scopes overlap (5.1). The later one waits with a readiness line naming the other (`waiting: scope overlaps T-12 (engine/**)`). It's a scheduling constraint, not a dependency: no edge and no order.
- **Plan keys for the runner:** `scope`, item `touches`, `after: [PLAN-n]` (the plan's items aren't ready until that plan is complete) and `max_parallel`. Everything needed to run a plan lives in the plan.
- **Kickoff from the TUI:** the plan overview (waves, gates, scopes, high-risk items, overlaps with other active plans) is where checkpoints are clicked and auto is switched on. Opening the TUI to inspect a project where a plan still has `auto: on` from an earlier session must not silently start spawning paid runs: start the TUI's runner loop paused (or require `--watch` / an unmistakable active toggle) before dispatching; closing it leaves the stored settings for the next `run`.
- **Interactive launches:** `shogen launch <id>` claims a ready item, creates its worktree, and runs the launcher's interactive form in the foreground of the terminal that started it, with `SHOGEN_PROJECT` and `SHOGEN_SESSION` set and the prompt injected. When the harness exits, Shogen records the exit and the session ends. From the TUI, the same action suspends the TUI and resumes it when the session exits. No tmux. An interactive session counts against `max_parallel` while it runs.
- **Worktrees:** `git worktree add -b shogen/<id> ~/.shogen/worktrees/<project>/<id> <base>`, with the base from 5.16.
- **Launches and exit codes:** once `shogen run --once` exits, a directly detached child is reparented to PID 1 on Unix and a later pass cannot retrieve its exit code. Instead, spawn a tiny detached internal supervisor (`shogen __supervise <session-id> -- <argv...>`) that stays as the direct parent of the harness, redirects stdout and stderr to `~/.shogen/runs/<session>.log`, calls blocking `waitpid`, writes the `session_exited` event (with exit code or signal) directly to SQLite, and exits. The session record stores the exact argv, the injected prompt (text, sha256, size), the pid and its start time (so a reused pid isn't mistaken for the session) and the log path.
- **Launchers** are config argv templates run in the worktree. Placeholders are substituted into argv entries only; ticket text is never interpolated into commands. Each harness has a headless form for implementers, one for reviewers, and an interactive form.

```toml
[[launcher]]
name = "claude"
interactive = ["claude", "--model", "{model}", "{prompt}"]
implement = ["claude", "-p", "{prompt}", "--model", "{model}"]
            # plus an --allowedTools list suited to the work; never a bypass flag
review    = ["claude", "-p", "{prompt}", "--model", "{model}",
             "--tools", "Read,Grep,Glob,Bash",
             "--allowedTools", "Read", "Grep", "Glob",
             "Bash(git diff *)", "Bash(git log *)", "Bash(git show *)",
             "Bash(shogen show *)", "Bash(shogen findings submit *)"]

[[launcher]]
name = "opencode"
interactive = ["opencode", "--model", "{model}", "--prompt", "{prompt}"]   # verify with `opencode --help`
implement = ["opencode", "run", "--model", "{model}", "{prompt}"]          # verify with `opencode run --help`
review    = ["opencode", "run", "--agent", "shogen-reviewer", "--model", "{model}", "{prompt}"]
# never `opencode serve` or `--attach`
```

- **Prompts:** the store is the only channel between sessions. Implementers get `shogen prompt <id>` pushed; reviewers get a fixed prompt and pull with `shogen show REV-n`. OP-3's notes settle whether each harness takes the prompt better from argv or stdin.
- **Permissions:** templates never include permission-bypass flags by default. A headless session that needs a permission it wasn't given stops or stalls, and that surfaces in the attention queue (5.14). Interactive sessions keep their prompts, because the operator is there to answer them.
- **Version drift:** templates live in config; the runner checks each launcher's binary before its first dispatch, and `doctor` (T-26) checks them too.
- **Later (Stage 3):** Assign from a board card, and a tmux window to attach to a running headless session.

### 5.14 Liveness

Stage 2.
- **Always:** owner, claim time, last event, latest note.
- **Interactive sessions:** the operator is in them; liveness is just whether the process is still running.
- **Headless sessions:** the process is alive (pid and start time match) and its log is growing. Headless harnesses often buffer stdout until exit unless streaming output flags are passed (e.g. `--output-format stream-json --verbose`), which OP-3 verifies on both harnesses so healthy long-running runs grow their log file. A session with no event and no log growth for N minutes goes to the attention queue. A dead process with the item still in progress is flagged with its exit code (recorded by the internal supervisor) and the tail of its log. Flag, never kill (ideas I-7).
- **Known gap:** a headless harness that waits on input without writing output looks like a stall rather than "waiting on you" (whereas disallowed tools in `-p` mode typically return a tool error to the model rather than hanging; OP-3 checks exact behavior on both harnesses).

### 5.15 Dependency graphs in a terminal

Stage 2 for the plan overview and monitor; T-27 compares a graph gutter, a plan strip and kanban columns first.
1. **Plan overview (Stage 2):** columns by wave; checkpoints drawn on their item or as a band between waves; gates and high-risk items at their wave; scopes and overlaps with other active plans; selecting a card highlights its connections instead of drawing every edge. The run controls sit here.
2. **Monitor (Stage 2):** plan strips (one glyph per item, grouped by wave), a roster sorted needs-you first, the attention queue.
3. **Focus view (Stage 3):** upstream and downstream trees for the selected item.
4. **Export (later):** `shogen graph --format dot|mermaid`.

### 5.16 Git: worktrees, commits, branches and PRs

**Built:** read-only checks and the `commit` and `merged` checks (T-11). **Stage 2** for every write.

**Rule:** Shogen writes to git only in worktrees and branches it created, only as configured, and only after showing what it will do. The operator's checkout and the default branch are never touched.
- **Branches (decided in plan revision 5):** hub-and-spoke by default. Each plan gets a hub branch; each item gets a spoke branch cut from the hub's tip once its dependencies have merged, and merges back into the hub when its other checks pass (`merge_target` is the hub). A single linear branch is the simple mode for serial plans. The hub reaches `main` through a PR the operator merges.
- **Merging:** only into hub branches Shogen created. A conflict records a `merge_failed` event so the `merged` check evaluates to `failed` (rather than staying `pending` and retrying on every pass) and becomes a fix item or an attention card; agents never resolve conflicts silently. Consider an optional plan-level `hub_verify` command executed on the hub after merging (or at checkpoints) to catch cross-scope breakage on shared manifests or read dependencies.
- **Commit on done,** policy per project: `agent` (default; `done` refuses a dirty tree unless `--allow-dirty --reason`), `shogen` (Shogen commits what's left, showing the file list), or `off`.
- **Push and PR:** an explicit verb that shows the exact `git push` and `gh pr create --draft` argv. The body comes from the node's export. Draft by default.
- **Cleanup:** `shogen worktree prune` removes worktrees whose branches are merged, after a confirm, and never deletes unmerged branches without `--force`.
- **Never:** force push, rebase, history rewrites, merges into the default branch or the operator's checkout.

### 5.17 References

**Later:** T-16, in the plan's backlog. Non-actionable material that items use: taxonomy lists, architecture write-ups, sweep findings, collected data. Today these end up in `docs/eval` and read as authoritative after they go stale.
- **A project-level node:** `id`, `title`, Markdown `body`, `created_at`, `updated_at`, optional `repo`, `track` and `source`, and `include: inline | pointer` (default `pointer`).
- **Verbs:** `ref add --title ... -` (body on stdin), `ref edit` (`$EDITOR`), `ref append` (to build one up over several sessions), `ref show`, `ref list`. Edits update `updated_at` and are recorded in `events`.
- **Linked** from items or plans with `refs: [R-3]`. In slices, `inline` references appear in full and `pointer` ones as title, a one-line summary and dates. A link can override the default (`R-3!inline`; settle the syntax before building). A slice warns when inline references push it past a size budget.
- **Staleness is manual for now:** dates are always shown. A reference can be marked superseded by another, or archived.
- `shogen export ref R-3 --to docs/eval/...` when one is worth committing.
- **Scope guard:** plain Markdown bodies, no folders or hierarchy. This is not a wiki.

### 5.18 Discoverability

**Built or planned:** the prompt preamble and protocol (T-7), the personal harness instruction (OP-1 step 8), the `shogen-plan` skill (T-23). Next-step hints are in the backlog (T-24). Most reliable first: the launch prompt or `shogen prompt` text; user-level harness instructions (run `shogen status` first, ignore Shogen when it reports no project); `shogen` with no arguments.

## 8. Open questions (later stages)

The plan's own open questions stay in the plan. Numbers are kept, because other docs cite them.

1. ~~Name.~~ Resolved: Shogen.
2. ~~Default acceptance and review.~~ Resolved: no checks and no code review by default; code review is a check (plan revisions 2, 5 and 7).
3. Reference-link syntax (`R-3!inline`), settled in T-16. The plan format itself is settled (T-6, T-23).
4. Default stall threshold N (5.14, I-7).
5. Repo identity: path only, or an optional local `git config` key.
6. ~~Default review dispatch.~~ Resolved: automated code review and remediation follow the plan's auto; no separate setting.
7. Model per role (implement, code review, plan) as launcher defaults, building on the plan's model classes.
8. ~~Whether `run --watch` stays a separate process or the board can dispatch while open.~~ Resolved: the runner is one step; while the TUI is open it runs `run --watch` (5.13).
9. Whether an external orchestrator's sign-off on its workers' items becomes a lifecycle step (I-2).
10. Whether the planning slice is its own command or a `show` mode (Stage 4).
11. Finding states, and who may close a disputed finding.
12. Which board write verbs go beyond the Stage 3 set.
13. ~~Branch strategy for chains.~~ Resolved in plan revision 5: hub-and-spoke by default, linear for serial plans (5.16).
14. PR granularity for work outside plans (a plan's hub gets one PR).
15. ~~Whether accepted items can be reopened directly.~~ Resolved: yes, with a reason; dependents in progress are flagged (T-10).
16. Size budget for inline references in slices (T-16).
17. Default operator view at scale (20+ concurrent agents) (`SHOGEN_IDEAS.md` I-10).
18. ~~Whether a plan-level kickoff verb wraps the runner, and its shape.~~ Resolved: no separate verb; kickoff is switching a plan's auto on, from the plan overview or `shogen auto`.
19. Concurrency caps: a per-plan `max_parallel` key is decided. Whether there is also a project-wide cap, and its default, is open (I-6).
20. ~~Whether checkpoint gates are declared in the plan or set at run time.~~ Resolved: checkpoints, set by the operator at any time and stored; plans declare no gates except the end-of-plan approval.
21. Whether the default view adapts automatically to project shape or is a per-project setting (I-10).
22. Whether pull-based dispatch for flat backlogs is in scope, alongside plan kickoff (I-10; later, with UC5).
23. Whether high-risk items get the `code-review` check by default: tracked as the plan's open question 5.
24. ~~Whether the Stage 2 TUI can also pause a run.~~ Resolved: the auto toggle switches a plan off at any time, and resume continues after a checkpoint.
25. Whether scope overlap counts reads, or only writes (I-4).
26. ~~Whether checkpoints can be added or cleared mid-run.~~ Resolved: yes; they are stored and carry across runs until reached or cleared.
27. ~~Whether a fired checkpoint should clear itself.~~ Resolved: yes.