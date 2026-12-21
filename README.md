# RouterAi

**Agent Runtime Platform** on top of **universal-ai** (model runtime).

```text
Events → Handlers → Agents → Tools → Results → Events
                         ↓
                   universal-ai
              (providers / pricing / budget)
```

AI models are **not** the agent runtime. Agents call models only through `universal_ai::AiClient`.

## Workspace

| Crate / app | Role |
|-------------|------|
| `universal-ai` | Providers, accounts, keys, pricing, budget, routing |
| `universal-ai-cli` | `ai` CLI for model layer |
| `routerai` | Event bus, handlers, agents, runs, tools, scheduler, test lab |
| `routerai-errors` | Unified error taxonomy, reporting, transport |
| `routerai-security` | Permissions, operator policy, cooperative sandbox |
| `routerai-plugin` | Plugin manifests, host boundary, lifecycle, tool contributions |
| `routerai-skill` | Skill manifests, discovery, selection, activation |
| `routerai-mcp` | Optional MCP (Streamable HTTP) adapter: connects external servers, registers `mcp.<server>.<tool>` tools into RouterAi's registry under the security policy |
| `routerai-adapters` | Webhook (P13); Telegram later (P14) |
| `routerai-server` | REST + SSE API (+ optional static Console) |
| `routerai-cli` | `routerai` CLI |
| `web/` | RouterAi Web Console (Vite/React) |

```bash
cargo test --workspace
cargo run -p routerai-cli -- doctor

# API + embedded Web Console (rebuild web/dist is pulled in at compile time)
cargo run -p routerai-server -- --port 8080
# → http://127.0.0.1:8080/

# Optional: --host 0.0.0.0 · --bind 127.0.0.1:9000 · --web-dir ./web/dist

cd web && npm install && npm run build   # refresh Console before cargo rebuild
cd web && npm run dev                    # hot reload at :5173 (proxies API)
```

### Supported toolchains

| Toolchain | Status | Checked by |
|---|---|---|
| Rust **1.88** (MSRV, `rust-version`) | supported | CI `msrv`: `cargo test --locked` on Linux |
| Rust **1.98.0** (pinned, known good) | supported | CI `lint` (fmt, clippy `-D warnings`) and `test` on Linux + macOS + Windows |
| latest stable | expected to work | not gated (new clippy lints may appear) |

The MSRV is set by the locked dependencies (`icu_*`, `home` require 1.88), not by
RouterAi's own code; older toolchains cannot even parse their manifests. It is
proven against the committed `Cargo.lock` — every CI cargo command runs with
`--locked`, so a dependency update that raises it fails the `msrv` job.
Building `routerai-server` needs `web/dist` (Node 22: `cd web && npm ci && npm run build`).

### Testing

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --offline --all-features --no-fail-fast -- --test-threads=1
```

The full suite is 1,681 passed / 0 failed / 4 ignored (Rust doc-test snippets) across 97 test
binaries. The Phase 5 load/soak test is `#[ignore]` by default:

```bash
cargo test --offline -p routerai-server --bin routerai-server -- --ignored soak --nocapture
# tune the load with ROUTERAI_SOAK_SESSIONS (4), ROUTERAI_SOAK_RUNS_PER_SESSION (3),
# ROUTERAI_SOAK_SSE_SUBSCRIBERS (4)
```

### Server configuration: prices and secrets

| Setting | Default | Meaning |
|---|---|---|
| `ROUTERAI_DATA_DIR` / `--data-dir` | `~/.routerai` | databases, key metadata, encrypted secrets |
| `ROUTERAI_PRICING_FILE` / `--pricing-file` | `<data dir>/pricing.toml` | price sheet (see below); a model without an entry is refused before any request (`PricingUnavailable`) |
| `ROUTERAI_SKILLS_DIR` / `--skills-dir` | — | directory scanned for skill packages (`skill.toml`); loaded at startup |
| `ROUTERAI_SECRETS_KEY` | — | 64 hex chars: AES-256-GCM key of `<data dir>/secrets.enc` |
| `ROUTERAI_SECRETS_KEY_FILE` | `<data dir>/secrets.key` (created, `0600`, with a warning) | key file used when `ROUTERAI_SECRETS_KEY` is unset; keep it **outside** the data directory in production |
| `ROUTERAI_WORKSPACE_ROOT` / `--workspace-root` | — | allow-list root: IDE projects must live inside this directory (canonical, symlink-aware); unset accepts any valid directory |
| `ROUTERAI_DEFAULT_MODEL` | — | default `provider/model` for new IDE sessions when the request omits `model` (the top-level `model` of `providers.json` is used when this is unset) |
| `ROUTERAI_PROVIDERS_CONFIG` / `--providers-config` | `<data dir>/providers.json` (when present) | operator-managed providers/models JSON (see below) |
| `ROUTERAI_IMPORT_HOME` | `HOME` / `USERPROFILE` | home directory scanned for local OpenCode / Cursor / Codex configs offered for import in the «Провайдеры» panel (`GET /api/v1/providers/import/sources`, `POST /api/v1/providers/import`) |
| `ROUTERAI_ALLOWED_ORIGINS` | — (no cross-origin) | comma-separated CORS allow-list for browser clients (e.g. `http://localhost:5173`) |
| `ROUTERAI_MAX_CONCURRENT_RUNS` | `4` | maximum number of IDE runs executing concurrently; excess accepted runs wait in `pending` (positive integer; invalid/zero logs a warning and keeps the default) |
| `ROUTERAI_EVENT_RETENTION_DAYS` | `30` | IDE event retention window in days; events older than this are pruned on every cleanup pass (clamped to 1–36500) |
| `ROUTERAI_EPHEMERAL_EVENT_GRACE_SECS` | `3600` | grace period in seconds before ephemeral events (`message.delta`, `tool_call.updated`, `plan.updated`) of terminal runs may be pruned ahead of the retention window; critical and unknown event types always stay for the full window |
| `ROUTERAI_EVENT_CLEANUP_INTERVAL_SECS` | `3600` | interval in seconds between IDE event cleanup passes; the first pass runs immediately at startup and the task stops with graceful shutdown |
| `ROUTERAI_APPROVAL_TIMEOUT_SECS` | `300` | how long a tool permission request (`permission.requested`) stays pending before it expires and the tool call is denied with `approval request expired` (positive integer; invalid/zero logs a warning and keeps the default) |
| `ROUTERAI_DRAIN_TIMEOUT_SECS` | `10` | graceful-shutdown drain timeout: active IDE runs are cancelled and awaited up to this many seconds (clamped 1–300) |
| `ROUTERAI_BACKUP_INTERVAL_SECS` | `21600` | interval in seconds between SQLite backups (`VACUUM INTO`); the first backup runs after one interval (minimum 300) |
| `ROUTERAI_BACKUP_RETENTION` | `7` | number of `routerai-*.db` backups kept in the backup directory (clamped 1–100) |
| `ROUTERAI_BACKUP_DIR` | `<data dir>/backups` | backup directory; empty/`none`/`0` disables backups and clears the path, `false`/`off` disables the backup task |
| `ROUTERAI_MAX_BODY_BYTES` | `2097152` (2 MiB) | request body size limit for every route (clamped 1024 B–64 MiB); larger bodies get `413` |
| `ROUTERAI_RUN_RATE_LIMIT_MAX` | `30` | max run creations/regenerations per client per window; `0` disables. Key = bearer-token hash, else peer IP. Bypassed when auth is disabled unless this variable is set explicitly |
| `ROUTERAI_RUN_RATE_LIMIT_WINDOW_SECS` | `60` | rate-limit window in seconds (positive integer) |
| `ROUTERAI_WEBHOOK_SECRET` | — | optional shared secret for webhook ingress (`POST /api/v1/webhooks…`); compared in constant time against the ingress secret header or `Authorization: Bearer` |
| `ROUTERAI_MCP_SERVERS` | — | optional JSON list of external MCP servers (`[{"id","url","enabled"?,"token"?,"headers"?,"timeout_secs"?}]` or `{"servers":[…]}`); connected at startup, discovered tools join the normal tool registry/permission pipeline as `mcp.<server>.<tool>`; invalid JSON is logged and ignored |
| `ROUTERAI_MCP_CONFIG` | `<data dir>/mcp.json` | runtime-editable MCP servers written by `PUT /api/v1/mcp/servers` (mode `0600`, holds tokens and header values server-side); loaded at startup after `ROUTERAI_MCP_SERVERS`; operator servers from `ROUTERAI_MCP_SERVERS` stay immutable through the API |
| `ROUTERAI_LSP_SERVERS` | — | optional JSON map of file extension → LSP server (`{"rs":{"name":"rust-analyzer","command":["rust-analyzer"],"language_id"?,"extensions"?,"pull"?,"timeout_seconds"?}}` or the shorthand `{"rs":["rust-analyzer"]}`) used by the optional `diagnostics.lsp` tool; invalid JSON is logged and ignored |

`ROUTERAI_MAX_CONCURRENT_RUNS`, `ROUTERAI_APPROVAL_TIMEOUT_SECS`, `ROUTERAI_DRAIN_TIMEOUT_SECS`, `ROUTERAI_BACKUP_INTERVAL_SECS`, `ROUTERAI_RUN_RATE_LIMIT_WINDOW_SECS` and the three event-retention variables must be positive integers; an invalid or zero value is logged as a warning and the default is kept (`ROUTERAI_BACKUP_RETENTION` must be a positive integer; `ROUTERAI_RUN_RATE_LIMIT_MAX` accepts `0`). The effective values are exposed by `GET /api/v1/settings`.

**Local client mode (no token login).** The client runs as a local application: no bearer token is
generated or required, `/api/v1/*` is served without authentication (`GET /api/v1/settings` reports
`auth_enabled: false`), and `POST /api/v1/auth/login` is a no-op (`{ "ok": true, "auth_enabled": false }`).
No `<data dir>/auth.token` file is created. The token middleware is kept for tests/embedders that
explicitly build `AuthState` with a token; see `docs/IDE_BACKEND_API.md` §2 and §11 for the operational
endpoints and limits.

**Providers and models (`providers.json`).** Arbitrary providers/models can be configured in an
OpenCode-style JSON file at `<data dir>/providers.json` (or the path from `ROUTERAI_PROVIDERS_CONFIG` /
`--providers-config`). Each provider is registered as an OpenAI-compatible endpoint under its id;
`settings.baseURL` is the OpenAI-compatible base URL and `settings.apiKey` is optional (omit it for
keyless local endpoints such as llama.cpp / LM Studio):

```json
{
  "model": "llamacpp-qwen3/qwen3-8b",
  "providers": {
    "llamacpp-qwen3": {
      "name": "llama.cpp",
      "package": "@opencode/ai/providers/openai-compatible",
      "settings": { "baseURL": "http://127.0.0.1:1234/v1" },
      "models": {
        "qwen3-8b": {
          "modelID": "qwen3-8b",
          "name": "Qwen3 8B",
          "capabilities": { "chat": true, "streaming": true, "tool_calling": true },
          "limit": { "context": 32768, "output": 8192 }
        }
      }
    },
    "aikeys": {
      "name": "AIKeys",
      "settings": { "baseURL": "https://api.aikeysforyou.com/v1", "apiKey": "sk-..." },
      "models": { "some-model": { "modelID": "some-model", "name": "Some Model" } }
    }
  }
}
```

Top-level `model` (`provider/model`) becomes the default model when `ROUTERAI_DEFAULT_MODEL` is unset.
Both accept an optional `#level` suffix (`provider/model#low|medium|high`) that sets the default
context-window preset (`default` 150К, `low` 100К, `medium` 200К, `high` 500К); without a suffix the
`default` level applies, which keeps the model's `limit.context` metadata. The level is stored per
session (`model.context_level`) and can be changed in the UI from the model picker.
Configured models are listed by `GET /api/v1/models` as `available: true`; their `limit.context` /
`limit.output` become `context_window` / `max_output_tokens` (output defaults to `4096`), and they get
zero-cost pricing (`ModelPricing::free`) unless a price sheet entry exists for the same provider/model.
API keys from the config are never logged or returned by the API.

**Import from local coding agents.** The «Провайдеры» panel can offer to import provider/model
settings found on the same machine. Detection reads, under `ROUTERAI_IMPORT_HOME` (defaults to
`HOME` / `USERPROFILE`):

- OpenCode — `~/.config/opencode/opencode.json` (native `provider.<id>.options.{baseURL,apiKey,headers}` + `models`, or Клик-style `providers.<id>.settings.*`), plus API keys from `~/.config/opencode/auth.json` (`oauth` entries are skipped);
- Cursor — `~/.cursor/cli-config.json` and the `ItemTable` rows of `state.vscdb` (`cursorAuth/openAIKey`, `openAIBaseUrl`, `anthropicKey/BaseUrl`, `googleApiKey/BaseUrl`, `openRouterApiKey/BaseUrl`, `azureApiKey/BaseUrl`; encrypted values are ignored);
- Codex — `~/.codex/config.toml` (`model`, `model_provider`, `[profiles.*]`, `[model_providers.<id>]` with `base_url`, `name`, `http_headers`, `env_key`) and `OPENAI_API_KEY` from `~/.codex/auth.json`.

`GET /api/v1/providers/import/sources` returns a secret-free preview (`id`, `name`, `baseURL`,
`modelIds`, `hasApiKey`, `defaultModel`, `error`, `newProviders` — providers not configured in Клик
yet). `POST /api/v1/providers/import` with `{"source": "opencode" | "cursor" | "codex", "providers": [...]?}`
re-reads the source locally, merges only providers that are not configured yet (existing ones are
returned in `skipped` and never overwritten), adopts the source `defaultModel` only when the current
config has none, and persists via the same `providers.json` pipeline (`0600`). API keys are written
to disk on the server and never appear in any response. In Docker, mount the host home read-only and
point `ROUTERAI_IMPORT_HOME` at it (see `deploy/docker/docker-compose.yml`: `${HOME}:/imports/home:ro`).

The server never loads built-in or demo prices. Every rate comes from the price
sheet with its source and verification date (`GET /api/v1/pricing` lists them):

```toml
[[price]]
provider = "openai"
model = "gpt-4o-mini"
input_per_million = "0.15"          # USD, strings (exact decimals)
output_per_million = "0.60"
cached_input_per_million = "0.075"  # optional; also cache_write_ / reasoning_per_million
source = "https://openai.com/api/pricing"
as_of = "2026-10-01"                # last verified; entries older than 90 days are logged
```

A model whose price depends on the prompt size lists tiers above the base
rates and says how they apply (`whole_request` or `marginal`, no default — see
[PRICING](crates/universal-ai/docs/PRICING.md#tiered-long-context-prices)):

```toml
[[price]]
provider = "gemini"
model = "gemini-2.5-pro"
input_per_million = "1.25"          # illustrative rates: check the provider's page
output_per_million = "10"
tier_mode = "whole_request"
source = "https://ai.google.dev/pricing"
as_of = "2026-10-01"

[[price.tier]]
above_input_tokens = 200000         # strictly more than 200 000 input tokens
input_per_million = "2.50"
output_per_million = "15"
```

Unknown keys, float or negative rates, missing `source` / `as_of`, future dates,
duplicate entries and ambiguous tiers (no `tier_mode`, thresholds not
increasing, a tier missing an optional rate its base sets) stop the server at
startup. A self-hosted model is free
only if its entry says `"0"`. Agent requests are always cost-bounded: without a
price — or without `max_tokens` / a known model output limit — they are refused
before sending, and an attempt whose cost cannot be determined is charged its
reservation, never `$0`.

Secrets are stored in `secrets.enc` (AES-256-GCM, owner-only). A legacy
`secrets.bin` (XOR-obfuscated, written by older versions) is imported and deleted
on startup — rotate those keys if the old file may have been copied.

## Web Console

Proves: **create → test → publish → webhook → run → sink → trace**.

- Agent Builder + lifecycle (validate / publish / pause / resume)
- Playground (chat + execution trace) and Debugger (step details)
- Test Lab + regression (factual metrics; feeds publish checks)
- Webhook EventSource/Sink (`curl` ingress + callback targets)
- Runs + live SSE, audit log, kill switch

See [docs/WEB_CONSOLE.md](docs/WEB_CONSOLE.md), [docs/LIFECYCLE.md](docs/LIFECYCLE.md), [docs/WEBHOOK.md](docs/WEBHOOK.md).

## Quick lifecycle (runtime)

```rust
use routerai::*;
use routerai::Result;
use serde_json::json;

#[tokio::main]
async fn main() -> Result<()> {
    let rt = RouterRuntime::builder().build().await?;

    let agent = published_agent("sales", "You are a sales agent.");
    let agent_id = agent.id.clone();
    rt.upsert_agent(agent).await?;

    rt.upsert_handler(Handler::agent_on_event(
        "Sales handler",
        "telegram.message.received",
        agent_id,
    )).await?;

    let runs = rt.emit(Event::new(
        "telegram.message.received",
        "telegram",
        json!({"chat_id": 123, "text": "Хочу купить продукт"}),
    )).await?;

    println!("{:?}", runs[0].status);
    Ok(())
}
```

## Agents with tools

The agent loop is: model turn → tool calls → policy check → tool execution →
tool results back to the model → next turn, until the model answers without
tool calls. Limits: `limits.max_steps` (model turns per run) and
`limits.max_runtime_seconds` (whole run, including each model request).

Tools are offered **only** from the agent allow-list (`agent.tools`; empty = no
tools), filtered by `agent.permissions` and the runtime deny list. Run input
(webhooks, events) can never invoke tools directly. Tool failures, unknown
tools and malformed arguments go back to the model as error tool results.

```rust,no_run
use std::sync::Arc;

use routerai::*;
use routerai::Result;
use serde_json::{json, Value};
use universal_ai::{AiClient, OpenAI};

struct PriceLookup;

#[async_trait::async_trait]
impl ToolHandler for PriceLookup {
    async fn call(&self, input: Value) -> Result<Value> {
        let sku = input["sku"].as_str().unwrap_or_default();
        Ok(json!({ "sku": sku, "price_usd": 42 }))
    }
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let ai = AiClient::builder()
        .provider(OpenAI::new(std::env::var("OPENAI_API_KEY")?)?)
        .build()?;
    let rt = RouterRuntime::builder().ai(Arc::new(ai)).build().await?;

    rt.tools()
        .registry()
        .register(
            ToolDefinition {
                id: "shop.price".into(),
                name: "Price lookup".into(),
                description: "Current price for a SKU".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "sku": { "type": "string" } },
                    "required": ["sku"]
                }),
                output_schema: None,
                permissions: Permissions::none(),
            },
            Arc::new(PriceLookup),
        )
        .await?;

    let mut agent = published_agent("sales", "Answer price questions using tools.");
    agent.model.provider = "openai".into();
    agent.model.model = "gpt-4o-mini".into();
    agent.tools = vec!["shop.price".into()];
    agent.limits.max_steps = 6;
    let agent_id = agent.id.clone();
    rt.upsert_agent(agent).await?;

    let run = rt
        .start_run(&agent_id, json!({ "message": "How much is SKU-7?" }), None)
        .await?;
    println!("{:?}: {}", run.status, run.output.unwrap_or_default()["text"]);
    Ok(())
}
```

Without the runtime, `universal-ai` exposes the same flow on `ChatBuilder`:

```rust,no_run
use serde_json::json;
use universal_ai::{AiClient, Message, OpenAI, Tool, ToolResult};

# async fn demo() -> Result<(), Box<dyn std::error::Error>> {
let ai = AiClient::builder().provider(OpenAI::new("sk-...")?).build()?;
let tools = vec![Tool::function(
    "get_weather",
    "Current weather for a city",
    json!({ "type": "object", "properties": { "city": { "type": "string" } } }),
)];

let question = Message::user("Weather in Paris?");
let first = ai
    .chat()
    .model("gpt-4o-mini")
    .add_message(question.clone())
    .tools(tools.clone())
    .send()
    .await?;

let mut history = vec![question, first.message.clone()];
for call in first.tool_calls() {
    let args = call.arguments_json()?; // {"city": "Paris"}
    let _ = args;
    history.push(ToolResult::success(call.id.clone(), r#"{"temp_c":21}"#).into());
}
let answer = ai
    .chat()
    .model("gpt-4o-mini")
    .messages(history)
    .tools(tools)
    .send()
    .await?;
println!("{}", answer.text());
# Ok(())
# }
```

Streaming (`.stream()`) does not assemble tool calls yet; agents use the
non-streaming loop.

## Extensions: plugins and skills

Two distinct extension points, both independent of core changes:

- **Plugin** — executable capability (tools) contributed by compiled-in code. A
  validated manifest declares id/version, API version, dependencies and requested
  permissions. The registry handles `register → load → start → stop → unload`,
  checks the operator `SecurityPolicy`, and enforces per-call timeout,
  concurrency and call budgets. Plugins see only a narrow `PluginHost`, never the
  runtime or store. Native dynamic loading is **not** implemented.
- **Skill** — declarative instructions/resources for a task class
  (`skill.toml` + `instructions.md`). Skills are discovered from
  `ROUTERAI_SKILLS_DIR`, selected by explicit agent id or keyword scoring, and
  activated with tool intersection, permission checks and bounded resource
  loading. Skills cannot grant permissions the agent lacks.

```rust,ignore
let rt = RouterRuntime::builder()
    .security_policy(SecurityPolicy::trusted())
    .plugin(manifest, factory)          // PluginFactory
    .discover_skills("./skills")
    .build()
    .await?;
```

Server API: `GET /api/v1/plugins` (includes `"enabled"`), `GET /api/v1/skills`,
`GET /api/v1/skills/search?q=review&available_tools=fs.read`, and (Phase 6) the persisted
toggles `POST /api/v1/plugins/{id}/enable|disable`, `POST /api/v1/skills/{id}/enable|disable`
(`404 PLUGIN_NOT_FOUND` / `SKILL_NOT_FOUND` for unknown ids). Enabled plugin tools are visible
through `/api/v1/tools` and offered to the IDE agent; disabling a plugin stops it.

### MCP servers and LSP diagnostics (Phase 6)

- **MCP:** `ROUTERAI_MCP_SERVERS` (or `RouterRuntime::builder().mcp_servers(…)`). The optional
  `routerai-mcp` crate performs the Streamable HTTP handshake (`initialize` → `tools/list`) under
  the runtime `SecurityPolicy` (`check_network_url` runs before any HTTP request), registers the
  discovered tools as `mcp.<server>.<tool>` in the same `ToolExecutor` (`Network` permission →
  approval gate in IDE runs) and reports per-server outcomes in `GET /api/v1/settings`
  (`mcp_servers` with tokens redacted, `mcp_statuses`). Connection failures never abort startup.
- **LSP:** the `diagnostics.lsp` tool in `rtools` runs the configured language server for a file
  extension (argv, no shell, `ShellPolicy::for_agent()` allow-list, timeout/cancel kill) and returns
  `{files, diagnostics, summary, servers, skipped}`. Without configuration it spawns nothing.
- **Persistence (schema v4):** `StateStore`/`AgentMemoryStore` write through to `routerai.db`
  (`agent_states`, `agent_memory` tables with four indexes) and hydrate on startup.

### Extensions catalog, skill install and runtime MCP servers (Phases 1–3)

- **Catalog:** `GET /api/v1/extensions/catalog?kind=&q=&cursor=&limit=` aggregates providers
  (`mcp` → official MCP registry, `skill` → skills.sh, `plugin`/`lsp` → built-in lists) into one
  page with per-provider reports; `GET /api/v1/extensions/catalog/{kind}/{*id}` returns the entry
  detail (Streamable HTTP / SSE remotes with required header names, packages, skill metadata).
  Catalog content is untrusted: no command from it is executed automatically, downloads are
  size-limited and redirects are checked against the SSRF policy.
- **Skills install/remove:** `POST /api/v1/skills/install` (`{ "source": "owner/repo/skill",
  "git_ref"?, "id"? }`) fetches `SKILL.md`, renders `skill.toml` + `instructions.md` into
  `ROUTERAI_SKILLS_DIR/<id>` (existing ids are never overwritten → `409 CONFLICT`) and reloads the
  live runtime; `DELETE /api/v1/skills/{id}` unregisters the skill and removes its directory
  (`404 SKILL_NOT_FOUND` for unknown ids).
- **Runtime MCP servers:** `GET/PUT /api/v1/mcp/servers` list/replace the stored servers in
  `<data dir>/mcp.json` (`0600`), `POST /api/v1/mcp/servers/{id}/test` reconnects one server and
  returns its fresh status. Secrets are write-only (`has_token` + header names only); `token` is
  tri-state (omitted = keep, `null`/`""` = clear, string = set); `source` marks catalog-installed
  servers (`catalog:<entry id>`) or `operator`. Operator servers from `ROUTERAI_MCP_SERVERS` are
  listed first and cannot be changed through the API (`409 CONFLICT`).

See `docs/IDE_BACKEND_API.md` §12 and §12a for request/response shapes and limits.

> Test hooks: `RuntimeBuilder::mcp_test_endpoint`, `RuntimeBuilder::mcp_servers_without_connecting_for_test`,
> `McpRegistry::{set_test_endpoint, connect_all_for_test, connect_server_for_test}`,
> `McpClient::with_test_endpoint` and `RunManager::attach_mcp` are `#[doc(hidden)]` public items used
> only by the MCP wire tests (loopback wiremock reachable while the configured URL still goes through
> `check_network_url`). They are not part of the supported API and should not be used by applications.

See [docs/PLUGIN_SYSTEM.md](docs/PLUGIN_SYSTEM.md),
[docs/SKILL_SYSTEM.md](docs/SKILL_SYSTEM.md) and the
[audit & backlog](docs/archive/EXTENSIONS_AUDIT_2026-11.md).

## `rtools git issue` (GitHub CLI)

Chapter `crates/rtools` includes a GitHub CLI via the GitHub REST API (by default
`https://api.github.com`):

- `rtools git github check` — API reachability, token validity and repository access;
- `rtools git repo info` / `rtools git repo url` — repository metadata / web URL
  (the URL form works offline from git remotes);
- `rtools git issue ...` — issues and comments
  (list with `--milestone`/`--creator`/`--mentioned`/`--sort`/`--direction`, view/create/edit with
  additive `--add-label`/`--remove-label` and interactive selection, close/reopen,
  search with `--type issue|pr` and `--reason`, comment/comments, labels, assignees, `--json`);
- `rtools git pr ...` — pull requests
  (list/view/diff/commits/files, create with an interactive wizard and no automatic push,
  edit/close/reopen/ready/draft, reviews with inline comments, checks/status,
  merge with explicit confirmation, `--method`, `--delete-branch` (remote only),
  `--auto`/`--disable-auto`, `--json`);
- `rtools git actions ...` — GitHub Actions
  (workflows, runs with all GitHub Actions states, jobs/steps and logs with
  paging/grep/save, rerun/rerun-failed/cancel/delete with explicit confirmation,
  `workflow_dispatch` trigger with input validation, secrets/variables CRUD with
  sealed secret writes and never echoing secret values, deterministic `diagnose`, `--json`);
- `rtools git milestone ...` — milestone CRUD (list/view/create/edit/delete, `--json`);
- `rtools git label ...` — label CRUD (list/view/create/edit/delete, `--json`);
- `rtools git tag ...` — git tags (list/view/create/delete; lightweight and annotated
  tags via Git Data API, explicit confirmation on delete, `--json`);
- `rtools git release ...` — GitHub Releases (list/latest/view/create/edit/delete,
  draft/prerelease/publish, auto-generated notes, streaming asset
  upload/download with size and digest verification, `--clobber`,
  deterministic changelog generation from merged PRs/commits, read-only
  release validation, `--json`).

Authentication uses a Personal Access Token from `GITHUB_TOKEN` or
`~/.config/rtools/github.toml`; no token is ever logged. Public reads work without a
token. See [docs/tools/Git.md](docs/tools/Git.md) for the full command/flag tables,
configuration and JSON shapes.

```bash
export GITHUB_TOKEN=ghp_...
rtools git --repo owner/repo github check
rtools git repo info
rtools git repo url
rtools git issue list --state open --json
rtools git issue view 42
rtools git issue create --title "Crash on start" --body-file body.md --labels bug
rtools git issue edit 15 --add-label bug --remove-label documentation
rtools git issue list --milestone "v2.0" --sort updated --direction desc --json
rtools git issue search "leak" --type pr --reason completed
rtools git issue comments 42
rtools git issue comment 42 --file reply.md
rtools git pr list --state open --json
rtools git pr view 42
rtools git pr create --title "Add monitor" --head feature/monitor --base dev --draft
rtools git pr review 42 --approve
rtools git pr checks 42
rtools git pr merge 42 --method squash --yes
rtools git actions workflows
rtools git actions runs --status failure --branch dev --workflow ci.yml
rtools git actions run view 12345
rtools git actions job logs 67890 --grep error
rtools git actions diagnose 12345
rtools git actions run trigger ci.yml --ref dev --input environment=staging --yes
rtools git actions secrets list
rtools git actions variables set ENVIRONMENT staging --yes
rtools git milestone list --state all
rtools git milestone create --title "v2.0"
rtools git label create --name bug --color FF0000
rtools git tag list --json
rtools git tag create v2.5.0 --ref main --message "Release v2.5.0"
rtools git release create --tag v2.5.0 --title "DataCode v2.5.0" --notes-file CHANGELOG.md
rtools git release upload v2.5.0 ./target/release/datacode --clobber
rtools git release download v2.5.0 --output ./downloads
rtools git release notes generate --from v2.4.0 --to v2.5.0
rtools git release validate v2.5.0 --expect-asset datacode --require-ci
```

Help snapshots live in `crates/rtools/tests/snapshots/` (regenerate with
`RTOOLS_UPDATE_SNAPSHOTS=1 cargo test -p rtools --test cli_dispatcher`);
see `crates/rtools/tests/snapshots/README.md`.

## `rtools git branch` and `rtools git merge` (local branch policy)

`rtools git branch` manages the file composition of Git branches locally (no GitHub API)
with a **Branch Policy**:

- `.github/branch.toml` (v1.3) — multi-branch policies: `[settings] version = 1`,
  `default_policy`, and `[branches.<name>]` with `policy = "managed" | "unmanaged"`,
  `include`, `exclude`. Legacy `.rtools/branch.toml` (v1.2, one branch) keeps working;
  a `[branches.<name>]` entry takes precedence over the legacy file for that branch.
- `rtools git branch config discover` — read-only discovery over local branch Git trees
  and history (no checkout, no index/working tree changes): common, branch-specific,
  modified files, shared/branch-specific directories, deleted paths and `uncertain`
  paths. A missing file is never treated as forbidden; untracked data never enters a
  policy.
- `rtools git branch config generate` — dry-run by default; `--apply` writes
  `.github/branch.toml` atomically after confirmation (interactive wizard in a TTY,
  explicit flags in non-TTY). `config import-legacy`, `config check`, `config show`.
- `rtools git merge <source> <target>` — merge where the `target` policy is read from
  the target Git tree, validated before and after the merge, and forbidden tracked files
  are reconciled with a backup. Dry-run plan by default; `--apply` leaves the merge
  uncommitted; `--commit` creates the merge commit only after the policy check; conflicts
  are never resolved automatically and nothing is pushed.

See [docs/tools/git/branch-policy.md](docs/tools/git/branch-policy.md) and the
[implementation audit](docs/audits/BRANCH_POLICY_DISCOVERY.md).

```bash
rtools git branch config discover --branches dev,main
rtools git branch config generate --apply --yes
rtools git merge dev main --json --pretty
rtools git merge dev main --apply --yes
```

## `rtools git ci` (local CI engine)

`rtools git ci` is a fully local CI engine (no GitHub API, no auto-commit, no push):

- `.github/ci.toml` — `[ci] version = 1`, `fail_fast`, `[ci.environment] offline`, and
  `[stages.<name>]` with `enabled`, `command` and optional `depends_on`. Built-in stages:
  `format`, `check`, `clippy` (after `check`), `test`, `docs`, `security` (disabled by
  default; skipped when `cargo-audit` is missing); user stages such as `custom` are added
  under `[stages.<name>]`.
- `rtools git ci [list|run|plan|history|report|init]` — `run` executes the selected stages
  (or every enabled stage) with `sh -c` in the repository root, in parallel up to `--jobs`,
  with `--offline`, `--verbose`, `--fail-fast`, `--dry-run`, `--format json`/`--json`;
  `plan`/`list` are read-only; history and per-stage logs live in `.rtools/ci/runs/`.
- Safety: a `.github/ci.toml` that differs from the blob committed on the checked-out
  branch (modified, untracked, brought in by a merge, or on a detached HEAD) is untrusted
  and its commands are not executed without explicit consent (`--yes` for one invocation,
  `--trust` to record a persistent grant bound to the exact config content, or an
  interactive TTY confirmation).
- `rtools git merge <source> <target> --ci [--ci-on-fail keep|abort]` runs the local CI on
  the reconciled, uncommitted merge result before any merge commit: on failure the merge is
  never committed (exit 2) — `keep` (default) leaves it uncommitted for fixing, `abort`
  restores the branch; `rtools git merge --abort` cancels an uncommitted merge.

See [docs/tools/git/ci.md](docs/tools/git/ci.md) and the
[implementation audit](docs/audits/CI_ENGINE.md).

```bash
rtools git ci init
rtools git ci list
rtools git ci plan
rtools git ci run test
rtools git ci run format,check,clippy --jobs 2 --offline
rtools git ci history --limit 10
rtools git ci report <RUN_ID>
rtools git merge dev main --apply --yes --ci --ci-on-fail abort
```

## Docs

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- [docs/tools/git/branch-policy.md](docs/tools/git/branch-policy.md)
- [docs/audits/BRANCH_POLICY_DISCOVERY.md](docs/audits/BRANCH_POLICY_DISCOVERY.md)
- [docs/archive/EXTENSIONS_AUDIT_2026-11.md](docs/archive/EXTENSIONS_AUDIT_2026-11.md)
- [docs/PLUGIN_SYSTEM.md](docs/PLUGIN_SYSTEM.md)
- [docs/SKILL_SYSTEM.md](docs/SKILL_SYSTEM.md)
- [docs/archive/ROUTERAI_TZ_2026.md](docs/archive/ROUTERAI_TZ_2026.md)
- [docs/WEB_CONSOLE.md](docs/WEB_CONSOLE.md)
- [docs/LIFECYCLE.md](docs/LIFECYCLE.md)
- [docs/WEBHOOK.md](docs/WEBHOOK.md)
- [crates/universal-ai/docs/ARCHITECTURE.md](crates/universal-ai/docs/ARCHITECTURE.md) — universal-ai (model layer)
- [docs/SECURITY.md](docs/SECURITY.md)

## Not an n8n clone

RouterAi is an **event → agent** runtime with tools, budgets, and evaluation — not a node canvas workflow engine.

## License

MIT
