---
description: Run several ready Shogen tasks at once, each headless in its own git worktree, then review each one as it finishes
argument-hint: "[n=3] [target=<branch>] [task-id ...] (default: up to n ready tasks Shogen offers, on the plan's merge target)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Write, Bash(shogen status:*), Bash(shogen ready:*), Bash(shogen next:*), Bash(shogen show:*), Bash(shogen prompt:*), Bash(shogen plan show:*), Bash(shogen claim:*), Bash(shogen note:*), Bash(shogen findings:*), Bash(git status:*), Bash(git branch:*), Bash(git log:*), Bash(git diff:*), Bash(git rev-parse:*), Bash(git check-ignore:*), Bash(git worktree add:*), Bash(git worktree list:*), Bash(git -C:*), Bash(tmux new-session:*), Bash(tmux has-session:*), Bash(mkdir:*), Bash(until:*), Bash(cat:*), Bash(jq:*), Bash(cargo --version), Bash(date:*), Bash(du:*), Bash(wc:*), Bash(grep:*)
---

Arguments: `$ARGUMENTS`. You're the orchestrator for a batch of Shogen tasks. Each task gets its own git worktree under `.claude/worktrees/<ID>` and a headless worker session. You don't implement anything yourself, you never merge (that's `/land-wt`), and you never run `shogen done`. Shogen is the source of truth: specs, handoffs and notes come from `shogen show` and `shogen prompt`, never from repo files.

This is `/next` for several tasks at once. Rules from `/next` (`harness/next.md`) and from `AGENTS.md` apply, except where this file replaces them. In particular, "nothing in flight" and "one task per checkout" become "one task per worktree".

If `shogen` isn't found, stop: `~/.cargo/bin` should be on PATH via `~/.zshenv`. **Stop at the first failure** and report it with the relevant output.

Paths: `<root>` is `git rev-parse --show-toplevel` of the main checkout. `$D` is `$TMPDIR/shogen-work`: worker prompts, logs and exit codes go there, never into the repo. Each worker run (first run and every fix round) has its own run name `<W>`, `<ID>-<stamp>` with the stamp from `date -u +%Y%m%dT%H%M%SZ`, and its files are `$D/<W>.*`. Files left by an earlier run can then never look like this run's result.

## 1. Pick the batch (read-only)

1. **Setup.** `git check-ignore -q .claude/worktrees/x` must succeed (it's in `.gitignore`). `cargo --version` works (else use `PATH=/opt/homebrew/opt/rustup/bin:$PATH`, as in `/next`).
2. **What's already running.** List worktrees with `git worktree list --porcelain`. Each `.claude/worktrees/<ID>` (except `_land`) is a task in flight. Match each one against `shogen status`: an in-progress item with no worktree, or a worktree whose item isn't in progress, is a stray. Report strays and stop. In-flight tasks count against `n` (default 3).
3. **Candidates.** The IDs in `$ARGUMENTS` if given, else `shogen ready --json | jq -r '.items[].id'` in order. For each, read `shogen show <ID> --json | jq '.sections[] | select(.key == "item" or .key == "plan" or .key == "readiness")'`. Drop:
   - `operator` items: they're the operator's;
   - items that aren't ready (list their failing preconditions);
   - items with a `merged` check: once that exists, workers run `done` themselves, and this file needs updating. Say so.
4. **Independence.** A candidate may join only if it's independent of every task already in flight and every candidate already picked. Check both ways:
   - **Shogen's view:** it's listed in `shogen show <other> --independent --json | jq -r '.items[].id'`.
   - **Files:** from each spec, name the modules it will most likely touch (`src/plan/`, `src/store/home.rs`, the plan key table, `src/cli/usage.rs`...). If two tasks would edit the same file, keep only the lower-numbered one and say why. Shogen has no scope keys yet, so this is your judgment: say which overlaps you suspect and how sure you are.

   Stop picking at `n` tasks in flight.
5. **Model.** Map each task's `model` class to a model ID: `frontier` `claude-fable-5-2`, `advanced` `claude-opus-5-5`, `standard` `claude-sonnet-5-5`, `lightweight` `claude-haiku-5-5`. Tasks with `risk: high` keep their class, but the report marks them: they get a review before `/land-wt` no matter what.
6. **Target.** If `target=<branch>` was given, it's the target for every task. Use it for a trial run on a hub branch, e.g. `hub/plan-1-trial`, which the operator creates and later merges. Otherwise find each task's target the way `/next` does: all tasks in one batch must share it, and if they don't, stop and ask. Either way, `git rev-parse --verify refs/heads/<target>` must succeed. With a hub target, "landed" and `shogen done` mean landed on the hub, not on the plan's merge target. Say so in the report.

Report the batch as a table (ID, title, model ID, risk, suspected files), the target, the tasks you dropped and why, and the suspected overlaps. **Then stop and wait for the operator's go-ahead.** Don't start step 2 in the same turn.

## 2. Start each worker (after the go-ahead)

For each task in the batch, in order:

1. **Worktree and branch.** `git worktree add -b task/<ID>-<short-slug> .claude/worktrees/<ID> <target>`. The branch exists only in that worktree. Don't check it out anywhere else.
2. **Claim for the worker.** `shogen claim <ID> --as claude-code-<model ID>`. Claiming here, before the launch, means two batches can never take the same task. If it fails, remove nothing: report it and skip to the next task.
3. **Prompt file.** If `tmux has-session -t work-<ID>` succeeds, a worker for this task is still running: stop and say so. Take the run name `<W>` (see Paths). `mkdir -p $D`, then write `$D/<W>.prompt.txt`: the preamble below, then the full output of `shogen prompt <ID>`, unedited.

   > You are a headless worker on Shogen task <ID>, in a git worktree at `<root>/.claude/worktrees/<ID>`. Follow `AGENTS.md` in this worktree, with these changes. (1) The task is already claimed for you as `claude-code-<model ID>`. Don't run `shogen claim`: you'd get `already_claimed`. Pass `--as claude-code-<model ID>` to every `shogen note`. (2) Your branch `task/<ID>-<slug>` is already checked out from `<target>`. Don't switch, create, merge, rebase or push branches, and stay inside this worktree. (3) First check the base is green: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. If any fails, run `shogen release <ID> --handoff -` with a handoff explaining it, and stop. (4) Don't run `shogen done`, even though the protocol below says to: commit, with the handoff in the body of your last commit, and leave the tree clean. (5) If you can't finish, run `shogen release <ID> --handoff -` and stop. (6) Nobody is watching this session. Don't ask questions: decide sensibly and record it under "Deviations from spec", or record a `gap` note and release. (7) Your tools are limited, and anything else is refused with nobody to approve it. Edit files only with Edit and Write: `sed`, `rm` and other shell edits are refused. Run one command per Bash call, with no `&&`, `;` or pipes: compound commands are refused. `INSTA_UPDATE=no` is already set, so `cargo test` never writes snapshot files. When a snapshot test fails, read the diff `cargo test` printed. If every change in it is one you intend, accept them with `cargo insta test --accept`, which updates the `.snap` files despite `INSTA_UPDATE=no`; otherwise fix the code. List every changed snapshot in your handoff. To move or rename a file, use `mv`.

4. **Launch.** Start the worker exactly like `/review` starts a reviewer: prompt on stdin, never as an argument. `--allowedTools` swallows a trailing positional prompt.

   ```
   tmux new-session -d -s work-<ID> -c <root>/.claude/worktrees/<ID> \
     "D=$TMPDIR/shogen-work; export INSTA_UPDATE=no; \
      claude -p --model <model ID> --output-format stream-json --verbose \
        --allowedTools 'Read,Edit,Write,Grep,Glob,Bash(cargo:*),Bash(git status:*),Bash(git diff:*),Bash(git log:*),Bash(git show:*),Bash(git add:*),Bash(git commit:*),Bash(shogen status:*),Bash(shogen show:*),Bash(shogen prompt:*),Bash(shogen note:*),Bash(shogen backlog:*),Bash(shogen backlog add:*),Bash(shogen release:*),Bash(ls:*),Bash(mv:*),Bash(jq:*)' \
        < \$D/<W>.prompt.txt > \$D/<W>.log 2>&1; \
      echo \$? > \$D/<W>.exit"
   ```

   `stream-json` makes the log grow while the worker is healthy. `<W>.exit` appears only when the worker has stopped, and holds its exit code. `INSTA_UPDATE=no` is set here, not on the worker's command line, because a command that starts with an environment assignment doesn't match `Bash(cargo:*)` and is refused.

5. **Start time.** Record it for the evidence note: `date -u +%Y-%m-%dT%H:%M:%SZ > $D/<W>.started`.

Report each worker's tmux session (`tmux attach -t work-<ID>` to watch), its worktree and its log path.

## 3. Wait, then check each worker

Start one background Bash command (`run_in_background`) per worker, so you're re-invoked as each finishes. Don't poll, and don't wait in the foreground:

```
until [ -e $TMPDIR/shogen-work/<W>.exit ]; do sleep 10; done; cat $TMPDIR/shogen-work/<W>.exit
```

When a worker stops, check, without changing anything:
- **Exit code** in `<W>.exit`. If it isn't 0, show the end of `<W>.log`.
- **State:** `shogen show <ID> --raw --json | jq -r '.item.state'`. `open` means the worker released it: show its release handoff and stop for this task. The worktree stays for the operator.
- **Clean tree:** `git -C .claude/worktrees/<ID> status --porcelain` is empty.
- **Handoff:** `git log --format=%h --grep='^## Summary$' <target>..task/<ID>-<slug>` finds at least one commit.

Record the worker evidence note (see "Evidence" below) whatever the outcome. Then, if every check passes, go straight to step 4 for that task. If any fails, report it and leave that task to the operator.

## 4. Review

Before launching, record the branch head the review will see: `git rev-parse <branch>`, written to `$D/<ID>.reviewed-head`. Run a review of the task by following steps 2 to 6 of `.claude/commands/review.md` with `<ID>` and `target=<target>`. After a fix round, also pass `since=<the previous reviewed head>`, read from that file before overwriting it, so the reviewer checks the callers of whatever the fixes changed. The reviewer reads the shared branch, so it doesn't need the worktree. Several reviews can run at once: each has its own `review-<ID>` session.

When a review's findings are recorded, report for that task: findings by severity, the `risk` flag, and whether the branch still contains `<target>` (`git merge-base --is-ancestor <target> <branch>`; if not, `/land-wt` will do a trial merge).

**Then stop for that task.** Per `AGENTS.md`, the operator triages every finding (fix, dispute or ignore). Other workers keep running meanwhile.

## 5. Fix rounds (on the operator's word)

When the operator triages a task's findings:
- **Disputed findings:** record each as the operator: `shogen note <ID> --kind finding --as operator -`, with `Review disputed: <file>:<line> — <the operator's reason>`.
- **Findings to fix:** take a new run name `<W>` and write `$D/<W>.prompt.txt`. Use the step 2 preamble, minus the base check in (3), and add: "This is fix round <r>. Address exactly these findings. Before changing a function, loader or type that other code uses, find every caller (grep for it) and make sure the fix is right for each of them, not only for the path in the finding; add a test for each caller path the change affects. Run the full `cargo test`, not only the tests near the fix. Then commit with a full handoff in the body (all headings). Under Summary, answer each finding as fixed, disputed or won't-fix." Then quote the findings to fix verbatim, then the output of `shogen prompt <ID>`. Relaunch with steps 2.4 and 2.5, wait with step 3, and review again with step 4.
- **Round cap: 2.** After two fix rounds with findings still open, stop and hand the task to the operator. The operator may allow more rounds; say how many have run when you ask.

When a task has a clean review, or the operator says it's done, record the review evidence note, then say it's ready to land with `/land-wt <ID> target=<target>`. When several are ready, list them in the order to land them: lowest ID first, unless one's handoff says another depends on it.

## Evidence

This run is a trial of the Stage 2 runner, so record what PLAN-2 needs to know. Put every evidence note on **OP-3**, never on the dispatched items: an item's slice includes notes on its direct upstreams, so notes there would show up in the next task's prompt.

Each note is `shogen note OP-3 --kind finding --as orchestrator-claude-code-<your model ID> -`, with text on stdin starting `Dispatch <ID> (<stage>):`, then short `key: value` lines. Record facts you measured, not impressions, and write `unknown` for anything you couldn't measure.

- **Worker** (step 3, once per worker run, fix rounds included):
  - `round`: 0 for the first run, then the fix round;
  - `model`;
  - `exit`: the exit code;
  - `state`: the item's state;
  - `wall`: from `<W>.started` to the `<W>.exit` file's time;
  - `log_bytes`: `wc -c < $D/<W>.log`;
  - `worktree_disk`: `du -sh .claude/worktrees/<ID>`;
  - `denied`: refused tool calls, `grep -c` on the log for `permission` (and quote one line if any);
  - `predicted_files`: what you suspected in step 1.4;
  - `actual_files`: `git diff --stat <target>...<branch>`, file names only;
  - `overlap_guess`: `right` or `wrong`, and how;
  - `friction`: anything the worker or you had to work around.
- **Review** (step 5, when the task is ready to land): `rounds` and `findings`, as blocking, minor and disputed counts, plus whether the branch still contains the target.
- **Land:** `/land-wt` records its own note.
- **Run summary:** when the operator ends the run, one note `Dispatch run (summary):` covering the tasks dispatched and landed, how often overlap guesses were wrong, total fix rounds, peak disk use, and the three changes you'd most want in the Stage 2 runner, each backed by a `Dispatch` note above.

## Never

- Merge, rebase, push, create the target branch, or change `<target>` or the main checkout's branch.
- Run `shogen done`, or any operator verb (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`).
- Delete a worktree or branch. `/land-wt` removes them once a task lands; anything else is the operator's call.
- Start a worker on a task whose worktree already exists.
