# shogen
Local first AI coordinator

## Harness Plugin & Skills

`plugins/shogen/` ships a portable harness driver bundle built on the open Agent Skills format:

- **`shogen-draft`** (`sgn draft`) — draft or revise a Shogen plan using `shogen plan format` and dry-run `shogen plan import`.
- **`shogen-start`** (`sgn start`) — pick up and execute the next ready task (or a specific `T-<n>`) with preflight checks, branching, claiming, verification, and handoff.
- **`shogen-dispatch`** (`sgn dispatch`) — dispatch a parallel batch of independent ready tasks to isolated worker subagents and cold reviewers while keeping context tight on `shogen prompt <id>` slices.
- **`shogen-review`** (`sgn review`) + **`agents/shogen-reviewer.md`** — run a clean-context, read-only code review in a fresh subagent and record findings with `shogen note`.
- **`shogen-merge`** (`sgn merge`) — merge a reviewed task branch onto its merge target with `--no-ff`, delete the branch, and finalize Shogen state.
- **`shogen-refine`** (`sgn refine`) — tidy the backlog on demand with agent-level edits (`shogen edit`, `shogen note`) and end on one short pull-forward and cancel decision list.
- **`rules/AGENTS.md`** — global project rule ("Shogen (every project)") and operator-attention / assumption guidelines.

### Agent-assisted install (any harness)

From a clone of this repository (or by pointing your agent at `plugins/shogen/`), prompt your coding agent:

> Install the Shogen harness plugin from `plugins/shogen/` in this repository into my agent harness configuration (copy or symlink the plugin bundle if supported, or install the `skills/shogen-*` directories, `agents/shogen-reviewer.md`, and `rules/AGENTS.md` into the appropriate global paths for this harness).

### Manual install (copy or symlink)

Replace `ln -s "$(pwd)/plugins/shogen..."` with `cp -R` if you prefer a static copy over a live symlink to your checkout.

#### Antigravity

Antigravity loads the entire bundle (`plugin.json`, `skills/`, `agents/`, and `rules/AGENTS.md`) as a single plugin:

```sh
mkdir -p ~/.gemini/config/plugins
ln -s "$(pwd)/plugins/shogen" ~/.gemini/config/plugins/shogen
```

#### Claude Code, Codex, OpenCode, and other Agent Skills harnesses

Install the individual skill folders into your harness's global skills directory (for example `~/.claude/skills/`, `~/.codex/skills/`, or `~/.config/opencode/skills/`):

```sh
SKILLS_DIR=~/.claude/skills  # or ~/.codex/skills, ~/.config/opencode/skills
mkdir -p "$SKILLS_DIR"
for s in shogen-draft shogen-start shogen-dispatch shogen-review shogen-merge shogen-refine; do
  ln -s "$(pwd)/plugins/shogen/skills/$s" "$SKILLS_DIR/$s"
done
```

Optionally install the reviewer agent and global rule:
- **Reviewer subagent:** copy or symlink `plugins/shogen/agents/shogen-reviewer.md` into your harness's agents directory (e.g. `~/.claude/agents/shogen-reviewer.md`).
- **Global rule:** append `plugins/shogen/rules/AGENTS.md` to your global instructions file (e.g. `~/.claude/CLAUDE.md` or `~/.codex/AGENTS.md`).

