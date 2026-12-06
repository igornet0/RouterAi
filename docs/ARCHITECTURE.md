# RouterAi Architecture

> Project-level architecture: layers, workspace, dependency direction, extension
> platform. The `universal-ai` model layer has its own crate-level architecture
> document at [`crates/universal-ai/docs/ARCHITECTURE.md`](../crates/universal-ai/docs/ARCHITECTURE.md).
> The former `docs/ARCHITECTURE.md` (universal-ai Phase-1 overview) is archived at
> [`docs/archive/ARCHITECTURE_universal-ai_2026.md`](archive/ARCHITECTURE_universal-ai_2026.md).

## Separation of concerns

| Layer | Responsibility |
|-------|----------------|
| **universal-ai** | Model runtime: providers, accounts, keys, pricing, budget, routing, health, usage |
| **RouterAi** | Agent runtime: events, handlers, agents, runs, tools, scheduler, eval, API |

**AI models are not the agent runtime.** Agents call models through `universal_ai::AiClient`.

## Lifecycle

```
CREATE → CONFIGURE → VALIDATE → TEST → PUBLISH → RUN → OBSERVE → EVALUATE → VERSION → ROLLBACK
```

## Core flow (not n8n)

```
Event → Event Router → Handler → Agent / Workflow / Tool → Result → Event
```

## Layers

```
UI (Agents / Events / Tools / Runs / Costs)
        │ REST / WebSocket
API (Agent / Event / Run / Tool / Plugin / Skill)
        │
Agent Runtime (Trigger → Context → Loop → Actions → Memory/Tools/State)
        │
Event Runtime (Bus / Scheduler / Handlers / Queues / Retry / DLQ)
        │
Extension platform
  Plugins (tools, host boundary)   Skills (instructions/resources/policy)
        │
universal-ai (Providers / Pricing / Budget / Router / Health)
```

Plugins and skills are separate extension points:

- **Plugin** — executable capability contributed by compiled-in code, with a
  manifest, permissions, lifecycle and sandboxed tool calls.
- **Skill** — declarative instructions/resources for a task class, selected per
  agent/run, with tool and permission constraints.

See [PLUGIN_SYSTEM](PLUGIN_SYSTEM.md) and [SKILL_SYSTEM](SKILL_SYSTEM.md).

## Workspace (v2)

| Crate | Role |
|-------|------|
| `universal-ai` | Model runtime: providers, accounts, keys, pricing, budget, routing |
| `universal-ai-cli` | `ai` CLI for the model layer |
| `routerai` | Core + runtime: events, handlers, agents, runs, tools, eval, storage |
| `routerai-adapters` | Channel adapters (webhook; Telegram later) |
| `routerai-server` | REST + SSE API, optional embedded Web Console |
| `routerai-cli` | `routerai` CLI |
| `routerai-errors` | Unified error taxonomy, reporting and transport envelopes |
| `routerai-security` | Permissions, operator policy, cooperative sandbox |
| `routerai-plugin` | Plugin manifests, host boundary, lifecycle registry, tool contributions |
| `routerai-skill` | Skill manifests, discovery, selection, activation, prompt rendering |
| `rtools` | Standalone coding toolbox (not wired into the runtime; see audit) |
| `web/` | RouterAi Web Console (Vite/React) |

Dependency direction: `extensions → security → errors`; `routerai → extensions`;
`adapters/server → routerai`; `universal-ai` never depends on `routerai`.

## MVP phases

- **A** — Event, Handler, Agent, Run, Tool, Scheduler, SQLite
- **B** — Agent execution via universal-ai (usage/cost)
- **C** — Test Lab (cases, assertions, traces)
- **D** — REST/WebSocket API
- **E** — CLI, permissions skeleton, doctor, tests

See `docs/archive/ROUTERAI_TZ_2026.md` for the coding-agent implementation contract.
