# Plan work in Shogen

Draft or revise a Shogen plan file, validate it with a dry-run `shogen plan import`, and hand it back to the operator to apply.

Any harness can follow this file. The goal or plan ID to revise comes in the message that pointed you here (e.g. "follow harness/plan.md to plan the runner"). In Claude Code, `/plan` points here.

If `shogen` isn't found, stop and tell the operator: `~/.cargo/bin` should be on PATH via `~/.zshenv`.

Never implement while planning, never write plan or notes Markdown files inside the repo, and **never run `shogen plan import --apply`**: applying a plan is operator-only.

## 1. Check project state and get the format

1. **Project check.** Run `shogen status`. If it reports no Shogen project for this directory, say so and stop: there is nothing to import into.
2. **Format.** Run `shogen plan format` and follow it exactly. It prints the document structure, every plan and item key with its allowed values and defaults, keys not yet accepted, and a complete example. Don't use any key or check name it doesn't list.
3. **Revising an existing plan.** If revising a stored plan, start from `shogen plan export <plan-id>` (and check its current version with `shogen plan show <plan-id>`). Keep every existing item ID, use `new-<n>` keys for added items, and set `base` to the version you revised from.

## 2. Draft the plan

Follow `skills/shogen-plan/SKILL.md` for planning practice:

- **Plan, don't implement.** The plan file is the deliverable; don't edit repo code or offer to implement.
- **Build for real operation.** Don't specify flags, options, refusals, or guards for hypothetical cases nobody has hit; prefer one good default and capture speculative ideas with `shogen backlog add`.
- **Decide routine choices.** Settle routine design choices yourself and state your assumptions concisely for acceptance. Reserve questions for the operator only when a choice is hard to undo or visible outside the project, changes scope or intent, or conflicts with evidence or an earlier operator decision — and give your recommendation for each.
- **Write outside the repo.** Write the draft plan file where the operator asked, or under `$TMPDIR/shogen-plans/<slug>.md`. Never create plan, notes, todo, or eval Markdown files inside the repo.

## 3. Validate with a dry run

Run `shogen plan import <file>` **without `--apply`**. It validates the file and prints the preflight (waves, operator items, high-risk items, and—for revisions—the diff) without writing to the store.

Fix every error it reports and re-run `shogen plan import <file>` until it exits with zero errors and the preflight matches what you meant.

## 4. Hand back and stop

Report:
- the draft file path;
- the dry-run `shogen plan import <file>` output;
- the assumptions you settled for routine choices;
- any operator-reserved decisions (each with your recommendation), if any.

**Then stop.** Do not run `shogen plan import --apply`; the operator reviews and applies the plan.
