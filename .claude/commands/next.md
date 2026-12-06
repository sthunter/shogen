---
description: Start the next Shogen task: pick it with `shogen next`, run preflight checks against its merge target, then work from `shogen prompt`
argument-hint: "[task-id] (default: what `shogen next` picks)"
disable-model-invocation: true
allowed-tools: Read, Grep, Glob, Bash(shogen status:*), Bash(shogen next:*), Bash(shogen show:*), Bash(shogen prompt:*), Bash(shogen plan show:*), Bash(git status:*), Bash(git branch:*), Bash(git switch:*), Bash(git log:*), Bash(git rev-parse:*), Bash(git diff:*), Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(cargo --version), Bash(rustc --version), Bash(jq:*)
---

Follow `harness/next.md`. Requested task: `$ARGUMENTS` (empty means let Shogen pick).
