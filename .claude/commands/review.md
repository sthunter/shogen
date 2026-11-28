---
description: Launch a headless read-only code review of a work package in a tmux session
argument-hint: "[WP-id] (default: the WP on the current branch, else the one in HANDOFF.md)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Write, Bash(git branch:*), Bash(git log:*), Bash(git diff:*), Bash(git rev-parse:*), Bash(tmux new-session:*), Bash(tmux has-session:*), Bash(mkdir:*), Bash(until:*), Bash(jq:*)
---

Arguments: `$ARGUMENTS`. Launch a review; don't do it yourself, and don't switch branches. The only file you may write is the prompt file in step 3, under `$TMPDIR/shogen-reviews/`; never edit anything in the repo.

1. **Find the task.** Use the ID in `$ARGUMENTS` if given; otherwise the `task/<ID>-<slug>` (or legacy `wp/<ID>-<slug>`) branch from `git branch --show-current`; otherwise the ID on the first line of `HANDOFF.md`. Find its branch (`git branch --list 'task/<ID>-*' 'wp/<ID>-*'`). If it's already merged, use the range `<merge>^1..<merge>` from `git log main --merges --grep "Merge <ID>:"`. Otherwise use `main...<branch>`. Stop and say so if nothing matches.
2. **Read the spec.** Pull the package's spec and acceptance criteria from `docs/IMPLEMENTATION_PLAN.md` and `HANDOFF.md`, and put them into the review prompt.
3. **Launch.** If `review-<ID>` already exists (`tmux has-session -t review-<ID>`), stop and tell the operator to run `tmux kill-session -t review-<ID>` first. Create `$TMPDIR/shogen-reviews/`, write the prompt (below) to `<ID>.prompt.txt` there, and start:

   ```
   tmux new-session -d -s review-<ID> -c <repo root> \
     "D=$TMPDIR/shogen-reviews; rm -f \$D/<ID>.json \$D/<ID>.failed \$D/<ID>.json.tmp \$D/<ID>.log; \
      claude -p --model claude-opus-5-5 \
        --allowedTools 'Read,Grep,Glob,Bash(git diff:*),Bash(git log:*),Bash(git show:*)' \
        < \$D/<ID>.prompt.txt > \$D/<ID>.json.tmp 2> \$D/<ID>.log \
      && jq -e . \$D/<ID>.json.tmp >/dev/null \
      && mv \$D/<ID>.json.tmp \$D/<ID>.json \
      || { touch \$D/<ID>.failed; read; }"
   ```

   The prompt goes in on stdin, never as an argument: `--allowedTools` takes multiple values and swallows a trailing positional prompt (the run then exits with "Input must be provided").

   - `<ID>.json` appears only when the review finished and its output is valid JSON, so its existence means done. The session then exits by itself.
   - `<ID>.failed` means the run or the JSON check failed. The session stays open (press Enter to close it); the raw output is in `<ID>.json.tmp` and stderr in `<ID>.log`.

   The prompt tells the reviewer to:
   - review only the given git range, read-only, and fix nothing;
   - check correctness and every acceptance criterion;
   - check CLAUDE.md's hard constraints: no `unwrap`/`expect` outside tests, no shell strings, git read-only, writes only under `SHOGEN_HOME`, derived state never stored, every mutation and its `events` row in one transaction, closed edge vocabulary;
   - reply with JSON only: an array of findings, most severe first, each with `severity` (`blocking` | `minor`), `file`, `line`, `summary`, `failure_scenario`.
4. **Report** the session name, the git range, the output path and how to attach (`tmux attach -t review-<ID>`).
5. **Get notified.** Start one background Bash command (`run_in_background`), so this session is re-invoked when the review ends. Don't poll and don't wait in the foreground:

   ```
   until [ -e $TMPDIR/shogen-reviews/<ID>.json ] || [ -e $TMPDIR/shogen-reviews/<ID>.failed ]; do sleep 5; done; ls $TMPDIR/shogen-reviews/<ID>.*
   ```

   When it exits: if `<ID>.json` exists, run `jq 'length' <ID>.json` and report the finding count and the path, and say the operator should triage before any fixes (mark each finding fix, dispute or ignore). Don't start fixing. If `<ID>.failed` exists, say so and point at `<ID>.log`, `<ID>.json.tmp` and the still-open tmux session.
