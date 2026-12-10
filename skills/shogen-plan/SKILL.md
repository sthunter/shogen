---
name: shogen-plan
description: Write or revise a Shogen plan file that `shogen plan import` accepts. Use when asked to plan work in a project that Shogen tracks, to draft a plan or a revision of one, or to turn a design into Shogen items.
---

# Writing a Shogen plan

Shogen is the tracker. A plan is one Markdown file that the operator imports with `shogen plan import`. This skill covers how to plan well. It doesn't describe the file format, because the importer prints it.

## 1. Get the format from Shogen

Run `shogen plan format` and follow it exactly. It prints the document structure, every plan and item key with its allowed values and default, the keys that are not accepted yet, and a complete example plan. Don't use a key or a check name it doesn't list, even one you've seen in older plans or design notes.

Run `shogen status` first. If it reports no Shogen project for this directory, say so and stop: there is nothing to import into.

## 2. Plan, don't implement

- Don't offer to implement while planning. The plan is the deliverable.
- Settle routine choices yourself and state your assumptions concisely for acceptance. End only on decisions reserved for the operator — choices that are hard to undo or visible outside the project, change scope or intent, or conflict with evidence or an earlier operator decision — each with your recommendation.
- Don't write the plan into the repo as a notes or todo file. Shogen replaces those. Write it where the operator asked, or give it to them to import.

## 3. Items

- **Titles are outcomes.** Write what is true once the item is done ("Plans export to Markdown"), not the activity ("Work on export").
- **Every item gets a `summary`.** One line saying what the item delivers. It shows in listings, so make it readable without the spec.
- **Size each item for its `model` class.** An item should fit one session of the model you recommend. Split anything that doesn't.
- **Build for real operation.** Don't specify flags, options, refusals, or guards for hypothetical cases nobody has hit; prefer one good default and capture speculative edge cases with `shogen backlog add`.
- **Acceptance criteria are checkable.** Write each one so a reviewer can say yes or no.

## 4. Risk and checks

- Set `risk: high` with a one-line `risk_reason` where a mistake is costly (stored data, re-import rules, anything hard to undo).
- Add the `merged` check to an item when the items that depend on it need its code on the target branch, if `shogen plan format` lists `merged` as an allowed check.
- Don't add item-level gates or operator sign-offs between items. Where to stop and check in is the operator's call (checkpoints). The plan's own `operator` check is the end-of-plan approval.
- Declare `verify` commands for every acceptance criterion a command can check, once `shogen plan format` lists the `verify` key. Until then, write the command into the criterion's text.

## 5. Dependencies

- Use `depends` only where one item truly needs another accepted first. Every dependency waits for acceptance, so extra edges serialize work for nothing.
- Until `shogen plan format` lists scope keys (such as `touches`), serialize items that would change the same files with a `depends` edge.

## 6. Revising a plan

- Start from the stored plan: `shogen plan export <plan-id>` prints it as a file that re-imports cleanly.
- Keep every existing ID. Use `new-<n>` keys for items you add, and set `base` to the version you revised from (`shogen plan show <plan-id>` shows it).

## 7. Before handing the plan back

Run `shogen plan import <file>` (a dry run: it writes nothing) and fix every error it reports. Repeat until it reports none. Read its preflight too: the waves, the operator items and the high-risk items should match what you meant.

Never run `shogen plan import --apply`. Importing (which activates the plan directly) is the operator's decision.
