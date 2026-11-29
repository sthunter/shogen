# Slice fixture

```yaml
id: PLAN-1
track: core
```

## Goal

Exercise the context slice: one fresh item, one with history, one high-risk item.

## Constraints

- No network.

## Success criteria

- An agent starts from `shogen prompt` alone.

### T-1: Fresh item

```yaml
id: T-1
summary: "An item nothing has happened to yet"
model: lightweight
```

Write the thing.

#### Acceptance criteria

- The thing exists.

### T-2: Upstream

```yaml
id: T-2
summary: "The item the others build on"
model: standard
```

Lay the groundwork.

### T-3: With history

```yaml
id: T-3
summary: "Released once, with a finding on record"
model: advanced
depends: [T-2]
```

Build on the groundwork.

#### Acceptance criteria

- It builds on T-2.

### T-4: Risky

```yaml
id: T-4
summary: "A change that touches stored data"
model: advanced
depends: [T-2]
risk: high
risk_reason: "migrates real data"
```

Migrate the rows.

#### Acceptance criteria

- No row is lost.

### OP-1: Sign off

```yaml
id: OP-1
summary: "The operator signs off"
depends: [T-3, T-4]
```

Look it over.
