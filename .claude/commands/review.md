---
description: Launch a headless read-only code review of a Shogen task in a tmux session, and record its findings in Shogen
argument-hint: "[task-id] [target=<branch>] (default: the task on the current branch, else the one in progress)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Write, Bash(git branch:*), Bash(git log:*), Bash(git diff:*), Bash(git rev-parse:*), Bash(tmux new-session:*), Bash(tmux has-session:*), Bash(mkdir:*), Bash(until:*), Bash(jq:*), Bash(shogen show:*), Bash(shogen plan show:*), Bash(shogen status:*), Bash(shogen note:*), Bash(shogen findings:*)
---

Arguments: `$ARGUMENTS`. Launch a review; don't do it yourself, and don't switch branches. The only file you may write is the prompt file in step 3, under `$TMPDIR/shogen-reviews/`; never edit anything in the repo. If `shogen` isn't found, stop and say so.

1. **Find the task.** Use the ID in `$ARGUMENTS` if given; otherwise the `task/<ID>-<slug>` branch from `git branch --show-current`; otherwise the single item `shogen status` shows in progress. Find its merge target, the same way `/land` does: `target=<branch>` if given; otherwise, if the item has a plan (`shogen show <ID> --json | jq '.sections[] | select(.key == "plan")'`), `shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'`; otherwise stop and ask the operator for `target=<branch>`. Find its branch (`git branch --list 'task/<ID>-*' 'wp/<ID>-*'`). If it's already merged, use the range `<merge>^1..<merge>` from `git log <target> --merges --grep "Merge <ID>:"`. Otherwise use `<target>...<branch>`. Stop and say so if nothing matches.
2. **Get the context.** Run `shogen show <ID>` and put its whole output into the review prompt, unedited: it carries the spec, the plan's constraints, the upstream handoffs and the notes. Don't copy spec text from anywhere else.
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
   - check correctness and the item's spec and acceptance criteria (from the `shogen show` output);
   - check CLAUDE.md's hard constraints: no `unwrap`/`expect` outside tests, no shell strings, git read-only, writes only under `SHOGEN_HOME`, derived state never stored, every mutation and its `events` row in one transaction, closed edge vocabulary;
   - reply with JSON only: an array of findings, most severe first, each with `severity` (`blocking` | `minor`), `file`, `line`, `summary`, `failure_scenario`.
4. **Report** the session name, the git range, the output path and how to attach (`tmux attach -t review-<ID>`).
5. **Get notified.** Start one background Bash command (`run_in_background`), so this session is re-invoked when the review ends. Don't poll and don't wait in the foreground:

   ```
   until [ -e $TMPDIR/shogen-reviews/<ID>.json ] || [ -e $TMPDIR/shogen-reviews/<ID>.failed ]; do sleep 5; done; ls $TMPDIR/shogen-reviews/<ID>.*
   ```

6. **Record the findings.** When it exits:
   - If `<ID>.failed` exists, say so and point at `<ID>.log`, `<ID>.json.tmp` and the still-open tmux session. Record nothing, and skip to the end: there's nothing to report.
   - If `<ID>.json` exists, record it in one of these ways:
     - **After T-17** (`shogen findings --help` succeeds): submit the findings with `shogen findings submit`, following its help.
     - **Before T-17:** write each finding as its own note, in order, with `shogen note <ID> --kind finding --as review-claude-code-claude-opus-5-5 -` and this text on stdin:

       ```
       Review (<severity>): <file>:<line> — <summary>
       Failure scenario: <failure_scenario>
       ```

       If the array is empty, write one note instead: `Review (clean): no findings`, so a clean review is distinguishable from no review. These prefixes are what `/land` counts for its `Review-findings` trailer; keep them exact.
   - Then, however they were recorded, report the finding count by severity and the JSON path. The operator triages each finding (fix, dispute or ignore) before any fixes. A disputed finding is recorded as a note starting `Review disputed:` (`shogen note <ID> --kind finding "Review disputed: <file>:<line> — <why>"`), so `/land` can count it. Don't start fixing.
