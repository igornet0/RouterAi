# Glossary

Canonical terms used across RouterAi documentation. When a term here conflicts
with a narrative document, this glossary wins — fix the narrative.

## Runtime

**Agent** — a named, versioned configuration (instructions, model policy,
tools, permissions, limits, budget, skills) that the runtime executes when
triggered. Not a model, not a prompt; an agent *calls* a model through
`universal_ai::AiClient`.

**Handler** — binds an event type to an action (usually "run this agent").
Handlers have a trigger, conditions, retry policy and an error policy.

**Event** — a typed message on the event bus (`telegram.message.received`,
`webhook.message.received`, `agent.completed`, …). Events carry a payload,
correlation id and causation id. Agents never subscribe to events directly;
handlers do.

**Run (AgentRun)** — one execution of an agent for one input. Has a status,
started / finished timestamps, input, output, error, usage, cost and a
structured `trace`. The unit of accounting and audit.

**Step** — one entry in a run's `trace`: `event`, `llm`, `tool`, `observe`,
`result` or `error`. Carries optional `detail` and `cost`.

**Lineage / Version** — an agent is immutable per version; editing creates a
new draft in the same lineage. `publish` promotes a version; `rollback`
re-publishes a prior one.

**Lifecycle** — the status graph `DRAFT → TESTING → READY → PUBLISHED → PAUSED → ARCHIVED`.
Automated runs (handlers, schedules) require `PUBLISHED`; interactive runs
(playground, test lab) accept the earlier states.

**Test Lab** — cases + assertions (`must_contain`, `max_cost`,
`max_latency_ms`, …) run against an agent; results feed publish validation.

## Extensions

**Tool** — a capability an agent can call, with an id, description, JSON
input / output schemas and a declared permission set. Registered in the tool
registry; executed through `ToolExecutor` with policy checks.

**ToolDefinition / ToolHandler** — the two sides of a tool: the metadata
visible to the model and the function that runs. `ToolDefinition` declares
permissions; `ToolHandler` runs under them.

**Plugin** — *executable* capability contributed by compiled-in code: a
manifest (id, version, API version, dependencies, permissions) plus tools and
lifecycle hooks. Plugins see only a narrow `PluginHost`, never the
runtime / store / HTTP client.

**Skill** — *declarative* instructions and resources for a task class
(`skill.toml` + `instructions.md` + resources). Selected per agent / run,
activated with a tool intersection and permission check. Skills cannot grant
permissions the agent lacks. Skills are data, not code.

**Extension** — umbrella term for plugins and skills; two independent points,
not one system.

## universal-ai (model layer)

**Provider** — an adapter to a model API (OpenAI, Anthropic, Gemini, DeepSeek,
OpenRouter, `OpenAICompatible`). Implements `Provider` (id, capabilities,
`chat`, optionally `stream_chat`, `health`, `with_credential`).

**Account / API key** — an account groups keys; a key carries the secret and
optionally a `base_url`. Secrets live in the `SecretStore`; metadata
(`ApiKeyInfo`) never contains the secret.

**Logical request / Physical attempt** — one `send()` / `stream()` (logical)
may produce several HTTP requests (physical): each retry and fallback is its
own attempt with its own reservation, row and settlement.

**Reservation / Settlement** — before dispatch, the worst case is checked
against every limit and charged (the reservation). After the response, the
reservation is replaced with the actual cost (settlement). Only the difference
moves. Unknown cost is **never** $0.

**Worst case** — the upper bound of an attempt's cost: UTF-8 bytes of the
prompt × input rate + `max_tokens` × output rate. Refused before HTTP if
unbounded (`PricingUnavailable`, `OutputLimitUnknown`).

**Pricing / TokenClass / ModelPricing** — cost per 1M tokens, one rate per
token class (`Input`, `CachedInput`, `CacheCreation`, `Output`, `Reasoning`).
Tiered prices add explicit modes (`WholeRequest`, `Marginal`).

**Budget / BudgetPolicy** — `max_request_cost` + `max_daily_cost` +
`max_monthly_cost` + `missing_usage` policy. Budgets are fail-closed.

**Reconciliation** — correcting a settled attempt to what the provider
actually billed (refund or surcharge); the ledger moves by the difference.

## Security

**Permission** — the nine-value vocabulary (`Network`, `FsRead`, `FsWrite`,
`Shell`, `EventEmit`, `Ai`, `Messaging`, `PluginAdmin`, `SkillAdmin`).
Enforced at the host boundary, not inside extension code.

**SecurityPolicy** — operator config: `deny` (default: `Shell`, `FsWrite`),
optional `allow` ceiling, `fs_roots`, `network_hosts`. Evaluated at load time
and on every host call; filesystem / network checks are defence in depth, the
permission set is the primary gate.

**Sandbox** — *cooperative* resource control: per-call timeout, concurrency
limit, lifetime call budget. **Not** an OS sandbox: no memory / CPU / FS
isolation, no native or WASM boundary.

**Kill switch** — a runtime flag that stops automated agent runs. Toggled via
the control plane; the change is audited.

**Audit log** — append-only record of control-plane actions (publish, pause,
resume, archive, rollback, kill switch, override) with actor and payload.

## Workspaces and tools

**Workspace** — the filesystem root a tool may resolve paths inside. Relative
paths are resolved against it; anything outside is rejected
(`OutsideWorkspace`).

**ToolContext** — the caller-supplied context a tool receives (`workspace()`,
`permissions()`); the only handle a tool has on the outside world.

**Exit code (rtools)** — `0` success (even with warnings / skipped), `1`
runtime error, `2` usage error (bad flag, bad regex / glob, unknown format).

**ShellPolicy** — the sandbox around `exec.*` and `code.lint` / `code.format`:
argv not shell-string, allowlist binaries, denylist substrings,
workspace-confined `cwd`, sanitized env, output caps, timeout, no TTY.

## Misc

**SSE** — Server-Sent Events; the console uses it for live Runs / Events.

**MCP** — *not used* in this project. If a future PR adds MCP, this entry
becomes the canonical definition.

**REST** — the HTTP API under `/api/v1/`; the console is the reference client.
