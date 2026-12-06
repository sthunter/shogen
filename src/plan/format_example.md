# Export: write a plan back to Markdown

```yaml
id: PLAN-1
track: core
merge_target: main
```

## Goal

The operator can print any plan as Markdown that re-imports without changes.

## Constraints

- Shogen writes nothing outside SHOGEN_HOME unless the operator passes `--to`.

## Non-goals

- Exporting items that are not part of a plan.

## Success criteria

- Exporting a plan and re-importing the result changes nothing.

### T-1: Plans export to Markdown

```yaml
id: T-1
summary: "`plan export` prints a plan as Markdown that re-imports cleanly"
model: standard
risk: high
risk_reason: "a lossy export silently drops plan text on the next re-import"
checks: [commit, merged]
```

Add `shogen plan export <id>`. It prints the plan's header, sections and
items in the format `plan import` reads, keeping each item's spec and
acceptance criteria as written.

#### Acceptance criteria

- Exporting the golden plan and importing the output reports no changes.
- Keys at their default value are left out of the output.

### T-2: Export to a file

```yaml
id: T-2
summary: "`plan export --to <path>` writes the export to a file"
model: lightweight
depends: [T-1]
```

Add `--to <path>`. It refuses to overwrite an existing file.

#### Acceptance criteria

- Exporting to an existing path fails and leaves the file unchanged.
