---
description: Launch a headless read-only code review of a Shogen task in a tmux session, and record its findings in Shogen
argument-hint: "[task-id] [target=<branch>] [since=<commit>] (default: the task on the current branch, else the one in progress)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Write, Bash(git branch:*), Bash(git log:*), Bash(git diff:*), Bash(git rev-parse:*), Bash(tmux new-session:*), Bash(tmux has-session:*), Bash(mkdir:*), Bash(date:*), Bash(until:*), Bash(jq:*), Bash(shogen show:*), Bash(shogen plan show:*), Bash(shogen status:*), Bash(shogen note:*), Bash(shogen findings:*)
---

Arguments: `$ARGUMENTS`. Launch a review; don't do it yourself, and don't switch branches. The only file you may write is the prompt file in step 3, under `$TMPDIR/shogen-reviews/`; never edit anything in the repo. If `shogen` isn't found, stop and say so.

1. **Find the task.** Use the ID in `$ARGUMENTS` if given; otherwise the `task/<ID>-<slug>` branch from `git branch --show-current`; otherwise the single item `shogen status` shows in progress. Find its merge target, the same way `/land` does: `target=<branch>` if given; otherwise, if the item has a plan (`shogen show <ID> --json | jq '.sections[] | select(.key == "plan")'`), `shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'`; otherwise stop and ask the operator for `target=<branch>`. Find its branch (`git branch --list 'task/<ID>-*' 'wp/<ID>-*'`). If it's already merged, use the range `<merge>^1..<merge>` from `git log <target> --merges --grep "Merge <ID>:"`. Otherwise use `<target>...<branch>`. Stop and say so if nothing matches.
2. **Get the context.** Run `shogen show <ID>` and put its whole output into the review prompt, unedited: it carries the spec, the plan's constraints, the upstream handoffs and the notes. Don't copy spec text from anywhere else.
3. **Launch.** If `review-<ID>` already exists (`tmux has-session -t review-<ID>`), a review of this task is still running: stop and say so. Don't launch a second one. (A failed run closes its own session, so a session that's left is a live one.)

   Each run gets its own file names, so files left by an earlier run can never look like this run's result. Take a run stamp, `date -u +%Y%m%dT%H%M%SZ`, and let `<R>` be `<ID>-<stamp>` (e.g. `T-11-20261205T043000Z`). Create `$TMPDIR/shogen-reviews/`, write the prompt (below) to `<R>.prompt.txt` there, and start:

   ```
   tmux new-session -d -s review-<ID> -c <repo root> \
     "D=$TMPDIR/shogen-reviews; \
      claude -p --model claude-opus-5-5 \
        --allowedTools 'Read,Grep,Glob,Bash(git diff:*),Bash(git log:*),Bash(git show:*)' \
        < \$D/<R>.prompt.txt > \$D/<R>.out 2> \$D/<R>.log \
      && awk '/^[[:space:]]*\140\140\140/ {next} {print}' \$D/<R>.out > \$D/<R>.json.tmp \
      && jq -e . \$D/<R>.json.tmp >/dev/null \
      && mv \$D/<R>.json.tmp \$D/<R>.json \
      || touch \$D/<R>.failed"
   ```

   The prompt goes in on stdin, never as an argument: `--allowedTools` takes multiple values and swallows a trailing positional prompt (the run then exits with "Input must be provided"). The `awk` step drops code-fence lines (`\140` is a backtick), so a complete review wrapped in a fence still parses. Leave the `\140`s as they are: a literal backtick inside the double-quoted command would start a command substitution.

   - `<R>.json` appears only when the review finished and its output is valid JSON, so its existence means done.
   - `<R>.failed` means the run or the JSON check failed. The raw reply is in `<R>.out` and stderr in `<R>.log`.

   Either way the tmux session then exits by itself.

   The prompt tells the reviewer to:
   - review only the given git range, following steps 1 to 3 of "Reviewing a task" in `AGENTS.md` (read it first; the `shogen show` output in the prompt stands in for running `shogen`);
   - not record anything itself: this session records the findings in step 6;
   - reply with the JSON and nothing else: an array of findings, most severe first, each with `severity` (`blocking` | `minor`), `file`, `line`, `summary`, `failure_scenario`. The reply's first character is `[` and its last is `]`: no code fence, no prose before or after. A clean review is `[]`.

   **Re-reviews.** With `since=<commit>` (the branch head the previous review saw; `/dispatch` passes it after a fix round), the prompt also lists the commits made since, from `git log --format='%h %s' <commit>..<branch>`, and tells the reviewer: these are fixes for earlier findings. Review the whole range as usual, and for every function, loader or type these commits changed, check each of its callers, not only the path the fix was aimed at: a fix to shared code is where new bugs come from.
4. **Report** the session name, the git range, the output path (`<R>.json`) and how to attach (`tmux attach -t review-<ID>`).
5. **Get notified.** Start one background Bash command (`run_in_background`), so this session is re-invoked when the review ends. Don't poll and don't wait in the foreground:

   ```
   until [ -e $TMPDIR/shogen-reviews/<R>.json ] || [ -e $TMPDIR/shogen-reviews/<R>.failed ]; do sleep 5; done; ls $TMPDIR/shogen-reviews/<R>.*
   ```

6. **Record the findings.** When it exits:
   - If `<R>.failed` exists, say so and point at `<R>.out` and `<R>.log`. Record nothing, and skip to the end: there's nothing to report. Running `/review` again starts a fresh run with a new stamp.
   - If `<R>.json` exists, record its findings exactly as step 4 of "Reviewing a task" in `AGENTS.md` says (the note format, the clean-review note, and `shogen findings submit` after T-17), with `--as review-claude-code-claude-opus-5-5`. Each JSON finding maps onto the note text field for field.
   - Then report as its step 5 says, plus the JSON path. Don't start fixing.
