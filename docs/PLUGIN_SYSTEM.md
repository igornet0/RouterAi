# Plugin System

Plugins extend RouterAi with **new capabilities**: tools, and (through the host
boundary) settings and events. A plugin is code plus a declarative manifest. It
is not a prompt or an instruction set — that is a [skill](SKILL_SYSTEM.md).

The implementation lives in `crates/routerai-plugin`; the runtime integration is
in `crates/routerai/src/plugin_host.rs`, `src/tool.rs` and `src/runtime.rs`.

## What is implemented today

- Manifest parsing and validation (`plugin.toml`, semver, API version).
- Dependency-aware registry: register → load → start → stop → unload.
- Permission-scoped host (`ScopedHost`) with operator `SecurityPolicy`.
- Contributed tools discovered dynamically by `ToolExecutor`.
- Cooperative sandbox per plugin: timeout, concurrency limit, call budget.
- Integration tests in `crates/routerai/tests/extensions.rs`.

**Not implemented:** loading a native dynamic library (`.so`/`.dylib`/`.dll`) at
runtime. Plugins are compiled into the host binary and registered through
`PluginFactory`. Dynamic loading needs a stable ABI, `unsafe`, and an
out-of-process/WASM boundary; the current host `#![forbid(unsafe_code)]` keeps
the execution model safe and auditable. This is a deliberate limitation, not a
claim of dynamic third-party loading.

## Manifest

```toml
# plugin.toml
id = "com.example.tools"
name = "Example tools"
version = "1.2.0"
api_version = 1
description = "Adds an example tool"
author = "Example Ltd"
capabilities = ["tools"]

[permissions]
allow = ["event_emit"]

[[dependencies]]
id = "com.example.base"
version = "^1.0"
optional = false
```

Rules enforced by `PluginManifest::validate`:

- `id` is 1–128 chars of `a-z`, `0-9`, `-`, `_`, `.` with clean edges.
- `version` is semver; dependencies use semver requirements.
- `api_version` must equal `PLUGIN_API_VERSION` (currently `1`).
- A plugin cannot depend on itself; dependency ids are unique.

## Lifecycle

```
register ──▶ Registered ──load──▶ Loaded ──start──▶ Started
                                                    │
                              ┌──── stop ───────────┘
                              ▼
                           Stopped ──start──▶ Started
                              │
                              └── unload ──▶ (instance dropped)
```

- `register` validates the manifest, evaluates the requested permissions against
  the operator policy, and stores a factory. No instance is created.
- `load` creates the instance, then calls `Plugin::on_load`.
- `start` calls `Plugin::on_start`; only `Started` plugins contribute tools.
- `stop` calls `Plugin::on_stop`; refuses while a started plugin depends on it.
- `unload` stops if needed, calls `Plugin::on_unload`, drops the instance;
  refuses while any registered plugin depends on it.
- A failed hook moves the plugin to `Failed`; it does not remain silently active.

Dependencies are loaded dependency-first. Optional dependencies are skipped when
absent. Cycles, missing required dependencies and version mismatches surface as
`PluginDependencyFailed`.

## Contract

```rust
#[async_trait]
pub trait Plugin: Send + Sync {
    fn manifest(&self) -> &PluginManifest;
    async fn on_load(&mut self, ctx: &PluginContext) -> Result<()> { Ok(()) }
    async fn on_start(&mut self, ctx: &PluginContext) -> Result<()> { Ok(()) }
    async fn on_stop(&mut self, ctx: &PluginContext) -> Result<()> { Ok(()) }
    async fn on_unload(&mut self, ctx: &PluginContext) -> Result<()> { Ok(()) }
    fn tools(&self) -> Vec<PluginToolContribution> { Vec::new() }
}

#[async_trait]
pub trait PluginFactory: Send + Sync {
    async fn create(&self, manifest: Arc<PluginManifest>) -> Result<Box<dyn Plugin>>;
}
```

A tool contribution declares metadata plus a handler:

```rust
PluginToolContribution {
    id: "example.echo".into(),
    name: "Echo".into(),
    description: "Echo the input".into(),
    input_schema: json!({"type": "object"}),
    output_schema: None,
    permissions: Permissions::none(),
    handler: Arc::new(EchoHandler),
}
```

Tool ids are global. `PluginRegistry::find_tool` searches started plugins in id
order; duplicate ids are a host-level conflict even though registration of two
different plugin ids succeeds.

## Host boundary and security

Plugins never receive the runtime, store or HTTP client. `PluginContext` and
`PluginCallContext` expose only:

- the validated manifest and the **granted** permission set;
- `PluginHost`: `emit_event`, `get_setting`, `set_setting`, `log`;
- sandbox limits and an optional per-plugin data directory.

`ScopedHost` checks `EventEmit` on every event. A tool's declared permissions
must be a subset of the plugin grant; otherwise the call fails with
`PluginPermissionDenied`.

`SecurityPolicy` defaults deny `Shell` and `FsWrite`. `SecurityPolicy::trusted()`
removes the deny list and is intended for first-party, compiled-in code and
tests. Optional `fs_roots` and `network_hosts` add defence in depth, but the
permission set remains the primary gate.

The sandbox is **cooperative**, not an OS sandbox:

| Limit | Default |
|---|---|
| per-call timeout | 30 s |
| concurrent calls | 4 |
| lifetime calls | 10 000 |

There is no memory, CPU or filesystem isolation. Untrusted third-party code
requires a separate process or WASM runner before it can be considered sandboxed.

## Runtime integration

```rust
let runtime = RouterRuntime::builder()
    .security_policy(SecurityPolicy::trusted())
    .plugin(manifest, factory)
    .autostart_plugins(true)
    .build()
    .await?;

runtime.tools().execute_for_agent("example.echo", json!({"x": 1}), &agent).await?;
runtime.plugins().stop("com.example.tools").await?;
```

`ToolExecutor` asks the plugin registry for unknown tool ids and routes the call
through `invoke_tool`, so the model-facing tool list and execution path stay
consistent. Stopped or unloaded plugins disappear from the list and calls fail
with `NotFound`.

The server exposes the current registry read-only at `GET /api/v1/plugins`.

## Testing

- `crates/routerai-plugin/src/registry.rs` — unit tests for validation,
  dependencies, lifecycle, permissions, sandbox and path handling.
- `crates/routerai/tests/extensions.rs` — a plugin tool is discovered, invoked,
  hidden after `stop`, and restored after `start`, without core changes.

## Adding a compiled-in plugin

1. Create a crate that depends on `routerai-plugin` (and `routerai-security`).
2. Implement `Plugin` and `PluginFactory`; return `PluginToolContribution`s.
3. Register the factory with `RuntimeBuilder::plugin`.
4. Add an operator policy that grants only the permissions the plugin needs.
5. Test tool discovery, invocation, permission denial, and stop/start behavior.

## Known gaps / next work

- No native or WASM loading, signing, or package installation.
- No plugin store or migration API; settings are string key/value only.
- Per-plugin mutex serializes tool calls, so `max_concurrent` is not yet a
  throughput control; reduce lock scope or add per-call clones (P1).
- No plugin-provided HTTP routes, handlers or schedulers yet; only tools.
- Server lifecycle endpoints (start/stop/unload) are not exposed (P1).
