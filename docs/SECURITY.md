# Security

This document covers the RouterAi threat model and the controls that exist
today. It is deliberately explicit about what is enforced and what is only
cooperative — the two are different, and pretending otherwise is a security
bug in its own right.

## Threat model

In scope:

- **Secrets at rest and in transit.** Provider API keys, server data directory,
  encrypted secret store.
- **Untrusted extensions.** Third-party or first-party plugin code that runs
  inside the host process; skills are data, not code.
- **Operator policy.** What a host administrator can allow or deny at load
  time and on every host call.
- **Control-plane actions.** Publish, pause, rollback, kill switch — must be
  auditable.
- **Server exposure.** The HTTP API, static console, webhook ingress.

Out of scope today (documented so nobody assumes otherwise):

- Multi-tenant authentication / authorization (no user login).
- OS-level process isolation for plugins (no WASM / out-of-process runner).
- Distributed rate limiting across processes.
- End-to-end encryption of the request / response JSON stored in SQLite.

## Secrets

- API keys are stored as `secrecy::SecretString`.
- `Debug` / `Display` for providers, builders, and `AddKeyRequest` **redact** secrets.
- `SecretStore` backends: `MemorySecretStore`, `EncryptedFileSecretStore` (AES-256-GCM, owner-only `0600` file, atomic writes; wrong key / tampering is an error; used by `routerai-server`), `KeychainSecretStore` (macOS-oriented; falls back to memory). `FileSecretStore` is deprecated: XOR obfuscation, not encryption — kept only so `EncryptedFileSecretStore::import_legacy_file` can migrate old files.
- Never log `expose_secret()` results. Tracing uses `key_id` / `provider` only.

## Errors & sanitization

- `AiError::sanitize_message` strips common key prefixes (`sk-`, `Bearer `, `AIza`, …).
- Provider error bodies are truncated; keys must not be interpolated into messages.

## Transport

- Shared `reqwest` client (rustls); certificate validation enabled.
- Configurable connect / request timeouts and max response size.
- HTTPS preferred for remote providers; HTTP allowed for local OpenAI-compatible servers (Ollama, etc.).

## Extension security model

### Permission vocabulary

`routerai_security::Permission` is a coarse, nine-value enum:

`Network`, `FsRead`, `FsWrite`, `Shell`, `EventEmit`, `Ai`, `Messaging`,
`PluginAdmin`, `SkillAdmin`.

`Permissions` is a set with `none()`, `all()`, `ai_safe()`, `network()`,
`allows()`, `missing_from()`, `is_subset_of()`, `intersection()`. The set is
enforced at the **host boundary** — extension code never sees a raw OS
capability.

### `SecurityPolicy` (operator)

Configured by the host operator. `SecurityPolicy::default()` denies `Shell`
and `FsWrite` globally; `SecurityPolicy::trusted()` removes the deny list and
is intended for first-party, compiled-in code and tests only.

- `deny` — hard deny list, always subtracted from requested permissions.
- `allow` — optional ceiling. `None` means "requested permissions are fine
  unless denied".
- `fs_roots` — allowed filesystem roots (when non-empty); checked lexically so
  non-existent target files (writes) are still validated. Symlink escapes are
  the caller's responsibility.
- `network_hosts` — allowed hosts; supports exact match and `*.example.com`.

`SecurityPolicy::evaluate(&Permissions)` returns `PolicyDecision { granted, notes }`
or `PolicyError::Denied`. `check_fs_path()` and `check_network_url()` add
defence in depth — the permission set remains the primary gate.

### Cooperative sandbox

`routerai_security::Sandbox` enforces, per extension call:

| Limit | Default |
|---|---|
| per-call timeout | 30 s |
| concurrent calls | 4 |
| lifetime calls | 10 000 |

`Sandbox::run` wraps a future in `tokio::time::timeout`, acquires a
`Semaphore` permit, and counts calls. `SandboxError::{Timeout,
CallBudgetExceeded, Busy, Operation}` classify the outcome.

This is **not** an OS sandbox. There is no memory, CPU or filesystem
isolation, no native boundary, no WASM runner. Untrusted third-party code
requires a separate process or WASM runner before it can be considered
sandboxed. This is a deliberate limitation, not a claim.

### Plugin host boundary

Plugins never receive the runtime, store or HTTP client. They see
`PluginHost` only:

- `emit_event(plugin_id, event_type, payload)` — requires `EventEmit`;
- `get_setting` / `set_setting` — plugin-private key/value;
- `log(record)`.

`ScopedHost` wraps a host for one plugin and checks the **granted**
permissions on every call. A tool's declared permissions must be a subset of
the plugin grant; otherwise the call fails with `PluginPermissionDenied`.

## Server security

`routerai-server` defaults to `--host 127.0.0.1`. There is **no
authentication layer** — the server is intended for local or trusted-network
deployment. Setting `--host 0.0.0.0` exposes agent / run / tool control and
the permissive CORS layer; do not do it on an untrusted network without a
front proxy that authenticates.

Environment variables the server reads:

- `ROUTERAI_DATA_DIR` / `--data-dir` — databases, key metadata, encrypted
  secrets.
- `ROUTERAI_PRICING_FILE` / `--pricing-file` — price sheet; a model without
  an entry is refused before any request (`PricingUnavailable`).
- `ROUTERAI_SKILLS_DIR` / `--skills-dir` — scanned for skill packages.
- `ROUTERAI_SECRETS_KEY` — 64 hex chars: AES-256-GCM key of
  `<data dir>/secrets.enc`. If unset, `ROUTERAI_SECRETS_KEY_FILE` (default
  `<data dir>/secrets.key`, `0600`, created with a warning) is used; keep it
  **outside** the data directory in production.
- `ROUTERAI_WEBHOOK_SECRET` — optional; enables `X-RouterAi-Webhook-Secret`
  check on webhook ingress.

## Control plane and audit

`ControlPlane` (`crates/routerai/src/control.rs`) is the only path that
mutates agent lifecycle:

- `validate_publish`, `publish` (with `override_tests`), `pause`, `resume`,
  `archive`, `mark_testing`, `mark_ready`, `rollback`, `set_kill_switch`.

Every call writes to the audit log with actor and payload. A hard validation
failure stops the action; a soft test failure blocks publish unless
`override_tests=true`, which is itself audited (`agent.publish.override_tests`).

The **kill switch** stops automated runs. It is persisted (so it survives a
restart) and audited (`runtime.kill_switch`).

## Telemetry

- Disabled by default.
- Opt-in `TelemetrySink` receives ids / usage / latency only — **never** prompt or completion text.

## Tests

See unit tests in `secrets`, `error`, and integration `secrets_do_not_appear_in_debug_of_providers`.

`crates/routerai-security/src/{policy,sandbox,permission}.rs` — unit tests for
deny-list, allow-ceiling, `fs_roots`, network hosts, timeout, call budget,
subset / intersection. `crates/routerai-plugin/src/host.rs` — `ScopedHost`
blocks `emit_event` without `EventEmit`; per-plugin settings are isolated.
`crates/routerai/tests/extensions.rs` — plugin tool permission denial
end-to-end.

## Known gaps

- No server authentication / authorization. The default `127.0.0.1` bind is
the local-only guard; `CorsLayer::permissive()` should be restricted for
non-local deployments.
- No real OS / WASM sandbox for plugins (cooperative only).
- No plugin signing, provenance or install / uninstall; plugins are compiled
into the host binary.
- Tool-id collisions across static and plugin registries are "first match
wins"; fail-on-conflict is tracked in
`docs/archive/EXTENSIONS_AUDIT_2026-11.md` §7 (P1).
- No rate limiting at the server (provider 429s are typed, but not throttled
locally).

## Reporting a vulnerability

Do **not** open a public issue. Email the maintainers (address in the
`LICENSE` header or the repository's security advisory page) with:

- a short description of the issue and its impact,
- a minimal reproduction (command, input, expected vs actual),
- the affected version / commit.

You will receive an acknowledgement within a few business days. Please do
not disclose publicly until a fix is released.
