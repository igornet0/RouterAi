# Architecture Audit & Extension Platform

Date: 2026-11-14 · Branch: `p2.3-tiered-pricing` · Working tree (uncommitted)

This document records the audit that preceded the plugin/skill work, the changes
made, what is actually implemented and tested, and the remaining backlog. It is
deliberately explicit about the difference between **implemented**, **tested**,
and **designed**.

## 1. Starting point

`HEAD` (`a9bf829 Update dependencies and refactor error handling`) did not
compile. The refactor had:

- deleted `crates/routerai/src/error.rs` and introduced `routerai-errors`;
- left call sites on the old `RouterError` variants;
- removed/replaced `ToolDefinition`, `Permission` and `Permissions` from
  `crates/routerai/src/tool.rs` without updating every consumer.

The workspace was therefore broken before any architectural work. The first
priority was to finish that refactor (not restore the old enum), then audit.

## 2. Audit scope

Reviewed: 11 workspace crates, the server binary, the React console, tests,
Cargo manifests/lockfile, docs and runtime configuration.

### Core runtime (`crates/routerai`)

`lib.rs`, `runtime.rs`, `agent.rs`, `agent_tools.rs`, `tool.rs`, `event.rs`,
`handler.rs`, `control.rs`, `lifecycle.rs`, `scheduler.rs`, `run.rs`, `eval.rs`,
`state.rs`, `memory.rs`, `audit.rs`, `store/{mod,sqlite}.rs`, `adapter.rs`,
`config.rs`, `ids.rs`, `usage_bridge.rs`, plus the new `plugin_host.rs`.

### Errors (`crates/routerai-errors`)

`lib.rs`, `error.rs`, `code.rs`, `category.rs`, `severity.rs`, `context.rs`,
`conversion.rs`, `source.rs`, `retry.rs`, `transport/*`, `reporting/*`,
`tests/*`.

### Security / extensions (new)

`routerai-security` (`permission.rs`, `policy.rs`, `sandbox.rs`),
`routerai-plugin` (`manifest.rs`, `plugin.rs`, `host.rs`, `registry.rs`,
`error.rs`), `routerai-skill` (`manifest.rs`, `discovery.rs`, `registry.rs`,
`activation.rs`, `error.rs`).

### Adapters / server / clients

`routerai-adapters` (`webhook/{mod,source,sink}.rs`, `http/mod.rs`),
`routerai-server` (`api.rs`, `main.rs`, `credentials.rs`, `pricing.rs`,
`static_files.rs`), `routerai-cli`, `universal-ai-cli`.

### Model layer (`crates/universal-ai`)

Reviewed public boundaries and dependency direction: `client.rs`, `provider.rs`,
`capability.rs`, `router.rs`, `pricing.rs`, `budget.rs`, `execution.rs`,
`providers/*`, `storage/*`, `types/*`, `secrets.rs`.

### Tools crate (`crates/rtools`)

`registry.rs`, `security.rs`, `context.rs`, `filesystem/*`, `execution/*`,
`git/*`, `project/*`. It is a separate toolbox with its own contracts; it is
**not** wired into the runtime tool registry.

### Web console (`web/src`)

Pages: Agents, Costs, Dashboard, Debugger, Events, Handlers, Playground, Runs,
Settings, TestLab, Tools. No plugin/skill UI yet.

### Tests

`crates/routerai/tests/{agent_budget,agent_tool_loop,e2e_runtime,extensions}.rs`,
per-crate unit tests, provider wire-format tests, universal-ai storage/pricing
tests, and README doctests.

## 3. Findings

### P0 — blocking

1. **Workspace did not compile** (partial error refactor). Fixed.
2. **No shared permission vocabulary.** The runtime and `rtools` each defined
   `Permission`/`Permissions`; plugin/skill work would have created a third copy.
   Fixed by extracting `routerai-security`.
3. **Missing tool contracts** after the refactor (`ToolDefinition`,
   `Permission`, `Permissions`). Restored and re-exported.
4. **README doctests failed** because example code was stale. Fixed.

### P1 — correctness / security

5. **`ToolRegistry::register` silently overwrites** a tool id; a plugin or
   built-in can shadow another tool. Plugin registry detects duplicate plugin
   ids, but tool-id collisions are only “first match wins” in
   `find_tool`. Needs explicit conflict detection.
6. **Plugin tool calls hold the per-plugin mutex across the await.** This
   serializes calls, makes `SandboxLimits::max_concurrent` ineffective, and lets
   one slow handler block lifecycle operations. Needs Arc-cloned handler / lock
   scope reduction.
7. **No HTTP authentication on the server.** It binds `127.0.0.1` by default,
   but `--host 0.0.0.0` plus `CorsLayer::permissive()` exposes agent/run/tool
   control. Needs an auth layer or an explicit “local-only” guard.
8. **Isolation is cooperative only.** Timeouts, call budgets and permission
   checks exist, but there is no memory/CPU/FS sandbox and no native/WASM
   boundary. Untrusted third-party plugins are out of scope today.
9. **Skill composition is single-skill.** `plan_skill` activates only
   `agent.skills[0]` when auto-select is off; multiple explicit skills need a
   defined merge policy.
10. **Static `ToolExecutor` deny list duplicates `SecurityPolicy`.** The runtime
    denies `Shell`/`FsWrite` in two places (executor and policy). They agree
    today, but drift is likely; unify on the policy.

### P2 — architecture / tech debt

11. **`rtools` duplicates runtime contracts** (`Permission`, `ToolDefinition`,
    `AgentTool`) and pulls `git2`, `tiktoken-rs`, etc. It is a default workspace
    member but unused by the runtime. Either integrate it as a plugin/tool pack
    or move it out of the default build.
12. **`UnifiedError` is very large**; clippy reports ~110
    `result_large_err` warnings. Box the payload or split cold metadata.
13. **Formatting/lint baseline is not clean.** `cargo fmt --check` reports 140
    files; CI documentation claims clippy `-D warnings`, but the current tree
    cannot satisfy that without a dedicated cleanup pass. The new code is
    formatted consistently with its neighbours; a whole-tree `cargo fmt` should
    be a separate mechanical commit.
14. **Event persistence and handler dispatch policy** is intentionally
    one-way (events are persisted/sunk, not re-dispatched to handlers). Plugin
    events follow the same rule to avoid loops; document this where plugin
    authors will see it (done in `PLUGIN_SYSTEM.md`).
15. **Docs drift**: `README.md` and `docs/ROUTERAI_ARCHITECTURE.md` described the
    pre-split workspace. Updated.
16. **Server has no extension UI/API mutations.** Read-only list/search added;
    lifecycle mutation is still operator/CLI-only.
17. **Lexical skill search only**; no embeddings or stemming.
18. **No version solver** across skill/plugin dependency graphs; semver
    requirements are checked but multiple versions of one id cannot coexist.

### P3 — polish / future

19. Plugin package signing, provenance, install/uninstall and remote registry.
20. WASM/out-of-process plugin runner with real resource isolation.
21. Per-plugin HTTP routes, handlers and schedules (currently tools only).
22. Skill authoring UI, semantic search, usage analytics.
23. Server authn/authz, rate limiting and audit of operator actions.

## 4. Target architecture

```
                    ┌─────────────────────────────┐
                    │ routerai-server / routerai-cli │
                    │ REST · SSE · Console · CLI     │
                    └──────────────┬──────────────┘
                                   │
                    ┌──────────────▼──────────────┐
                    │ routerai (core + runtime)   │
                    │ events · handlers · agents  │
                    │ runs · tools · scheduler    │
                    │ eval · store · control      │
                    └───┬──────────┬──────────┬───┘
                        │          │          │
          ┌─────────────▼──┐  ┌────▼─────┐  ┌─▼──────────────┐
          │ routerai-plugin│  │routerai- │  │ routerai-      │
          │ registry/host  │  │skill     │  │ adapters       │
          │ manifests      │  │registry  │  │ webhook/…      │
          └───────┬────────┘  └────┬─────┘  └────────────────┘
                  │                │
          ┌───────▼────────────────▼───────┐
          │ routerai-security              │
          │ permissions · policy · sandbox │
          └───────────────┬────────────────┘
                          │
          ┌───────────────▼────────────────┐
          │ routerai-errors                │
          │ error taxonomy / reporting     │
          └────────────────────────────────┘

          universal-ai  (model runtime; no dependency on routerai)
```

Rules preserved/enforced:

- Dependencies point **inward**: extensions → security → errors; core → extensions.
- `universal-ai` never depends on `routerai`.
- Plugins see only `PluginHost`, never the runtime/store/HTTP client.
- Skills are data, not code; they cannot escalate agent permissions.
- Existing public API is preserved where possible; new `Agent` fields are
  `#[serde(default)]`, so old JSON remains valid.

## 5. What changed

### Implemented and tested

- Finished the `UnifiedError` migration across core, adapters, server and tests.
- Added `ErrorCategory::{Plugin, Skill}`, plugin/skill error codes,
  `ErrorCode::NotFound`, `RuntimeCancelled`, `is_cancelled()`, `is_timeout()`.
- New `routerai-security`: permissions, `SecurityPolicy`, path/host checks,
  `Sandbox` with timeout/concurrency/budget. 10 tests.
- New `routerai-plugin`: manifest validation, host boundary, lifecycle registry,
  dependency ordering, permissions, sandboxed invocation, dynamic tool lookup.
  13 tests.
- New `routerai-skill`: manifest validation, bounded filesystem discovery,
  scoring/search, dependency order, activation (permission/tool intersection,
  bounded resources, prompt rendering). 13 tests.
- Core integration: `RuntimeBuilder::{plugin,security_policy,autostart_plugins,
  discover_skills,skill}`, `RouterRuntime::{plugins,skills,plan_skill}`,
  `RuntimePluginHost`, plugin-aware `ToolExecutor`.
- Agent integration: `skills: Vec<String>` and `auto_select_skill: bool`.
- Server: `GET /api/v1/plugins`, `GET /api/v1/skills`,
  `GET /api/v1/skills/search`; `ROUTERAI_SKILLS_DIR` / `--skills-dir` startup
  discovery; plugin/skill error-code HTTP mapping.
- Integration tests: `crates/routerai/tests/extensions.rs` (3 tests).
- Docs: `PLUGIN_SYSTEM.md`, `SKILL_SYSTEM.md`, this audit, README and
  architecture updates.

### Implemented but not separately exercised

- `PluginRegistry::with_limits`, `with_data_root`, `unload`, optional
  dependency skipping beyond the unit tests.
- `SkillRegistry::{set_enabled, remove, register_discovered}` are covered by
  unit tests; server mutation endpoints are not exposed.
- `RuntimePluginHost` settings are in-memory (no persistence), matching the
  current `PluginHost` contract.

### Designed only (not implemented)

- Native/WASM plugin loading, signing, install/uninstall, remote marketplace.
- Real OS-level sandboxing and per-plugin memory/CPU limits.
- Plugin-provided HTTP routes/handlers/schedulers.
- Multi-skill composition and semantic skill search.
- Server authn/authz for extension endpoints.
- Extension UI in the web console.

## 6. Verification

Commands run on 2026-11-14:

```bash
cargo check --workspace --all-targets          # clean
cargo test --workspace --no-fail-fast          # 289 passed, 0 failed
cargo test -p routerai --test extensions       # 3 passed
cargo test -p routerai-plugin                  # 13 passed
cargo test -p routerai-skill                   # 13 passed
cargo test -p routerai-security                # 10 passed
cargo test -p routerai --doc                   # 3 passed (README)
cargo clippy --workspace --all-targets          # warnings only (see P2)
cargo fmt --all -- --check                      # 140 pre-existing diffs
```

`rustfmt`/`clippy` were installed for this audit; the tree is not yet
warning-free. No new clippy warnings were introduced in the new crates beyond
the workspace-wide `result_large_err` and the fixed `derivable_impls`,
`collapsible_if`, `should_implement_trait` and formatting warnings.

## 7. Remaining backlog (ordered)

**P0** — none open. The workspace builds and the extension integration is green.

**P1**

1. Detect tool-id collisions across static and plugin registries; fail startup
   or require explicit override.
2. Reduce the plugin mutex scope so concurrent calls actually use
   `max_concurrent`.
3. Unify `ToolExecutor` deny list with `SecurityPolicy`.
4. Add server authentication or a hard local-only guard for control endpoints.
5. Define multi-skill composition semantics (or document single-skill as the
   stable contract).

**P2**

6. Resolve `rtools` duplication: integrate as a tool pack or remove from the
   default build.
7. Box `UnifiedError` payload / split metadata to remove `result_large_err`.
8. Mechanical `cargo fmt` + clippy cleanup commit, then enforce in CI.
9. Persist plugin settings (currently in-memory) if plugins need restarts.
10. Add mutation endpoints for skill enable/disable and plugin start/stop with
    audit logging.

**P3**

11. WASM/out-of-process plugin runtime with real isolation.
12. Plugin signing, package install/uninstall, remote registry.
13. Plugin HTTP routes/handlers/schedules.
14. Semantic skill search, authoring UI, usage analytics.
15. Server authn/authz, rate limiting, operator audit trail.

## 8. Compatibility notes

- Existing agent JSON without `skills`/`auto_select_skill` deserializes with
  empty/false defaults.
- Existing `routerai::Permission`/`Permissions` paths still work; they are now
  re-exports of `routerai-security`.
- `UnifiedError` constructors replaced the old enum variants; public error
  identity is now `UnifiedError::code`.
- Tool execution authorization is unchanged for static tools; plugin tools use
  the same `authorize_for_agent` path plus plugin grant checks.
