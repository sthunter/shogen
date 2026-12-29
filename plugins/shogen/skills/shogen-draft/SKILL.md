---
name: shogen-draft
description: Draft or revise a Shogen plan file that shogen plan import accepts. Triggered by "shogen draft", "sgn draft", or asking to draft or revise a Shogen plan.
---

# Draft a Shogen Plan (`shogen-draft` / `sgn draft`)

Shogen is the tracker. A plan is one Markdown file validated with `shogen plan import <file>` (dry run) before the operator imports it (`shogen plan import --apply <file>` imports and activates in one step).

## 0. Check for repo-local harness instructions

If `harness/plan.md` exists in the current workspace, read it and follow it in full.

## 1. Get the format from Shogen

1. Run `shogen status` first. If it reports no Shogen project for this directory, say so and stop.
2. Run `shogen plan format` and follow it exactly: document structure, allowed plan/item keys, defaults, and checks. Never use a key or check name it doesn't list.

## 2. Plan, don't implement

- Never offer to implement while planning; the plan is the deliverable.
- Pick your recommended default for routine choices, state your assumptions concisely for acceptance, and ask only when a choice is hard to undo or changes scope.
- Never write plan, notes, or todo Markdown files inside the repo; write draft plans outside the repo (e.g., in the conversation scratch directory or where the operator asked).

## 3. Items, checks, and dependencies

- **Titles are outcomes** ("Plans activate on import"), not activities ("Work on plans").
- **Every item gets a concise `summary`** (at most 120 characters) and checkable acceptance criteria.
- **Constraints reach every item:** they go in full into every item's prompt; an item's spec reaches only that item.
- **Size each item for its `model` class** so it fits one session; split anything larger.
- **Build for real operation:** avoid speculative flags, options, or guards for cases nobody has hit; capture speculative ideas with `shogen backlog add`.
- **Risk and checks:** Set `risk: high` with a one-line `risk_reason` where mistakes are costly (migrations, stored data, breaking contracts). Use `merged` when downstream items need upstream code on the target branch, and declare `verify` commands where `shogen plan format` lists them. Prefer behavioral test or smoke commands in `verify:` (or add a Wave 0 test-harness task if none exist yet) rather than syntax-only checks.
- **Dependencies:** Use `depends` only where an item needs an upstream accepted first (or to serialize items editing the same files until scope keys exist).

## 4. Revising an existing plan

Start from `shogen plan export <plan-id>`, keep existing IDs, use `new-<n>` for added items, and set `base` to the stored version.

## 5. Validate and stop

Run `shogen plan import <file>` **without `--apply`** and fix every error until it reports none. Review the preflight output (waves, high-risk items, checks), then present the plan and stop. Never run `shogen plan import --apply` unless the operator explicitly asks.
