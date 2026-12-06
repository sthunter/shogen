# Review a Shogen task

Review one Shogen task in this session, read-only, and record the findings in Shogen.

Any harness can follow this file. The arguments come in the message that pointed you here, all optional: a task ID, `target=<branch>` and `since=<commit>` (e.g. "follow harness/review.md for T-41 target=main"). Claude Code's `/review` doesn't run this file: it launches a headless reviewer, and uses step 1 here to find what to review.

Stay read-only throughout: don't edit files, commit or switch branches. If `shogen` isn't found, stop and say so.

## 1. Find the task, its target and the range

- **Task.** Use the ID from the message if given; otherwise the `task/<ID>-<slug>` branch from `git branch --show-current`; otherwise the single item `shogen status` shows in progress.
- **Target.** `target=<branch>` if given; otherwise, if the item has a plan (`shogen show <ID> --json | jq '.sections[] | select(.key == "plan")'`), `shogen plan show <plan> --json | jq -r '.plan.merge_target // "main"'`; otherwise stop and ask the operator for `target=<branch>`.
- **Branch.** `git branch --list 'task/<ID>-*' 'wp/<ID>-*'`.
- **Range.** If it's already merged, use `<merge>^1..<merge>` from `git log <target> --merges --grep "Merge <ID>:"`. Otherwise use `<target>...<branch>`. Stop and say so if nothing matches.
- **Since.** With `since=<commit>` (the branch head the previous review saw), list the commits made since: `git log --format='%h %s' <commit>..<branch>`.

## 2. Review and record

**Re-reviews.** If step 1 listed commits since an earlier review, they're fixes for earlier findings. Review the whole range as usual, and for every function, loader or type these commits changed, check each of its callers, not only the path the fix was aimed at: a fix to shared code is where new bugs come from.

Follow steps 2 to 5 of "Reviewing a task" in `AGENTS.md`, with the range from step 1: load the context with `shogen show <ID>`, review, record each finding as its own note with `--as review-<harness>-<model ID>` in the exact format given there, and report the count by severity. Then stop: the operator triages the findings, and fixes wait until then.
