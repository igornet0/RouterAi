# Skill System

A skill is a **reusable package of instructions, resources and constraints** for
a class of tasks (code review, invoice reconciliation, incident triage…). It is
not executable code — that is a [plugin](PLUGIN_SYSTEM.md). Skills shape what
the agent is told, which tools it may use, and which permissions it needs.

The implementation lives in `crates/routerai-skill`; runtime selection is in
`crates/routerai/src/runtime.rs` (`plan_skill`) and agent metadata in
`src/agent.rs`.

## What is implemented today

- `skill.toml` parsing, validation, semver and API-version checks.
- Conservative filesystem discovery with bounds and duplicate detection.
- In-memory registry with dependency ordering.
- Deterministic keyword scoring over tags, `when_to_use` and description.
- Activation: permission check, tool intersection, bounded instruction/resource
  loading, ready-to-inject prompt rendering.
- Agent-level explicit selection and auto-selection.
- Runtime trace notes and end-to-end integration tests.
- Read-only server endpoints: list and search.

**Not implemented:** a skill marketplace/installer, per-skill sandboxed script
execution, automatic learning of new skills, or UI editing. Skills are declarative
data; discovery is local and explicit.

## Directory layout

```
skills/
  code-review/
    skill.toml
    instructions.md
    resources/
      checklist.md
```

Discovery scans each configured root for `skill.toml`. It skips hidden
directories and symlinks, bounds depth (default 4) and total skills (default
1 000), and rejects duplicate ids instead of silently merging them. Resources
must resolve inside the skill directory (no `..` escape).

## Manifest

```toml
# skill.toml
id = "code-review"
name = "Code review"
version = "1.0.0"
api_version = 1
description = "Review code changes for correctness and safety"
when_to_use = ["review a pull request", "check a diff"]
tags = ["review", "rust", "security"]
instructions_file = "instructions.md"   # default
allowed_tools = ["fs.read", "json.echo"]
model_hint = "anthropic/claude-sonnet"

[permissions]
allow = ["ai", "fs_read"]

[[resources]]
path = "resources/checklist.md"
description = "Review checklist"
inline = true

[[dependencies]]
id = "rust-basics"
version = "^1.0"
optional = false
```

`instructions` can be embedded instead of `instructions_file`. An empty
`allowed_tools` means “inherit the agent's tools”; a non-empty list intersects
with them. Resource paths are relative to the skill directory.

## Selection

`Agent` carries two additive fields (defaults preserve old behavior):

```rust
pub struct Agent {
    // …
    pub skills: Vec<String>,        // explicit allow-list / preferred id
    pub auto_select_skill: bool,    // opt-in
}
```

`RouterRuntime::plan_skill` resolves the skill for a run:

1. No skills and no auto-select → no activation.
2. **Explicit mode** (`auto_select_skill == false`): the first id in
   `agent.skills` is activated. Failure is a run error (`SkillNotFound`,
   `SkillPermissionDenied`, `SkillLoadFailed`, …).
3. **Auto mode** (`auto_select_skill == true`): `SkillRegistry::search` scores
   enabled skills against the run input. If `agent.skills` is non-empty it is a
   hard allow-list. Incompatible candidates (permissions/tools/load) are skipped
   with a trace note; the next candidate is tried.

Scoring is additive and deterministic:

- whole-word `when_to_use` phrase hits;
- tag token hits;
- description token hits;
- tool compatibility (all/partial/none of `allowed_tools` present).

Only candidates with a positive score are returned (unless the query text is
empty). The default limit is 8 inside the runtime; the registry default is 5.

## Activation semantics

`SkillRegistry::activate` walks the dependency chain dependency-first:

- every skill in the chain must exist and be enabled;
- the agent must hold every permission the chain requires, otherwise
  `SkillPermissionDenied`;
- tools are intersected at each step, so a dependency can narrow the run further;
- inline instructions are concatenated; the primary skill is rendered last;
- inline resources are loaded within limits; non-inline resources are listed as
  available but not inlined;
- a ready-to-inject `prompt` section is returned.

```rust
pub struct SkillActivation {
    pub skill_id: String,
    pub chain: Vec<String>,
    pub instructions: String,
    pub resources: Vec<LoadedResource>,
    pub tools: Vec<String>,
    pub permissions: Permissions,
    pub prompt: String,
}
```

Default load limits (`SkillLoadLimits`):

| Limit | Default |
|---|---|
| instructions per skill | 64 KiB |
| resource per file | 128 KiB |
| total inline resources | 512 KiB |
| inline resources | 32 |

Files are read with a bounded read; oversized content fails activation rather
than silently truncating instructions. `truncated` on a resource records the
bounded read behavior for files.

## Runtime integration

When a skill activates, the run uses the activation's tool intersection and the
rendered prompt section is added to the model context. The run trace records
`skill `<id>` activated` and any selection notes, so operators can see why a
skill was or was not used.

The activation also feeds the existing permission model: skills cannot grant
themselves more than the agent already has. This keeps skills declarative and
prevents a manifest from escalating privileges.

## Registry API

```rust
let registry = SkillRegistry::new();
registry.register(manifest, Some(dir)).await?;
registry.register_discovered(discovered).await?;
registry.list().await;
registry.get("code-review").await;
registry.search(&SkillQuery::new("review this diff")).await;
registry.activate("code-review", ctx, &SkillLoadLimits::default()).await?;
```

`SkillQuery { text, available_tools, limit, include_disabled }` is serializable,
so the same selection logic is used by the runtime and the HTTP API.

## Server API

| Method | Path | Meaning |
|---|---|---|
| `GET` | `/api/v1/skills` | Registered skills (manifest, directory, enabled) |
| `GET` | `/api/v1/skills/search?q=…&limit=…&include_disabled=…&available_tools=a,b` | Scored candidates with reasons |

Startup discovery is enabled with `--skills-dir` or `ROUTERAI_SKILLS_DIR`.
Registration failures fail startup rather than serving a partially loaded set.

## Testing

- `crates/routerai-skill/src/registry.rs` — scoring, dependencies, enable/disable.
- `crates/routerai-skill/src/activation.rs` — permissions, tool intersection,
  bounded resources, prompt rendering.
- `crates/routerai-skill/src/discovery.rs` — nested discovery, duplicate ids.
- `crates/routerai/tests/extensions.rs` — discovery → selection → activation →
  runtime trace, plus an explicit skill permission failure.

## Known gaps / next work

- Only one explicit skill id is used per run (`agent.skills[0]`); composing
  multiple explicit skills needs a defined merge policy (P1).
- Search is lexical, not semantic/embedding based; no multilingual stemming.
- No version solver across skill dependencies beyond semver requirement checks.
- No skill signing, provenance or remote installation.
- No server mutation API (enable/disable/register) yet; registry supports
  `set_enabled` but it is not exposed (P1).
- Skills cannot contribute tools or execute scripts by design; such needs belong
  in a plugin.
