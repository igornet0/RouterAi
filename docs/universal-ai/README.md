# universal-ai — model layer documentation

Index of the `universal-ai` crate documentation. Crate-level docs live in
[`crates/universal-ai/docs/`](../../crates/universal-ai/docs/) and stay
crate-scoped (they describe the model layer, not the agent runtime). The
crate README — guarantees, what the tests prove, crate map — is at
[`crates/universal-ai/README.md`](../../crates/universal-ai/README.md).

For project-level docs, start at [docs/README.md](../README.md).

## Crate README

| File | Covers |
|---|---|
| [`crates/universal-ai/README.md`](../../crates/universal-ai/README.md) | crate showcase, the list of guarantees the tests prove, crate-level doc index |

## Architecture and configuration

| File | Covers |
|---|---|
| [`ARCHITECTURE.md`](../../crates/universal-ai/docs/ARCHITECTURE.md) | request lifecycle, modules, paths that can reach a provider, known limits |
| [`CONFIGURATION.md`](../../crates/universal-ai/docs/CONFIGURATION.md) | `AiConfig`, `HttpConfig`, builder, per-request (`ChatBuilder`) options |

## Providers and routing

| File | Covers |
|---|---|
| [`PROVIDERS.md`](../../crates/universal-ai/docs/PROVIDERS.md) | adapters, capability matrix, output-limit mapping, how to add a provider |
| [`RETRY_AND_FALLBACK.md`](../../crates/universal-ai/docs/RETRY_AND_FALLBACK.md) | retry / fallback policy table, per-attempt accounting |

## Money: pricing, budgets, streaming

| File | Covers |
|---|---|
| [`PRICING.md`](../../crates/universal-ai/docs/PRICING.md) | token classes, rate policy, worst-case estimate, tiered prices, price versions |
| [`BUDGETS.md`](../../crates/universal-ai/docs/BUDGETS.md) | reservation, settlement, unknown cost, restart, pending, reconciliation, one budget per DB |
| [`STREAMING.md`](../../crates/universal-ai/docs/STREAMING.md) | metered stream state machine, cancellation, provider support |

## Errors, observability, persistence

| File | Covers |
|---|---|
| [`ERRORS.md`](../../crates/universal-ai/docs/ERRORS.md) | `ErrorKind` taxonomy and classification helpers |
| [`OBSERVABILITY.md`](../../crates/universal-ai/docs/OBSERVABILITY.md) | tracing spans / events, telemetry sink, statistics |
| [`STORAGE.md`](../../crates/universal-ai/docs/STORAGE.md) | SQLite / memory backends, durability, schema v4, performance numbers |
| [`MIGRATIONS.md`](../../crates/universal-ai/docs/MIGRATIONS.md) | schema versions, upgrade / downgrade rules |

## Security and testing

| File | Covers |
|---|---|
| [`SECURITY.md`](../../crates/universal-ai/docs/SECURITY.md) | secrets handling, redaction, content storage, secret stores |
| [`TESTING.md`](../../crates/universal-ai/docs/TESTING.md) | test suites, invariants, benchmarks |

## Related (project-level)

These are the `docs/` pages that describe the model layer at a higher level:

| File | Covers |
|---|---|
| [`docs/ARCHITECTURE.md`](../ARCHITECTURE.md) | full project architecture; model-layer section points here |
| [`docs/PROVIDERS.md`](../PROVIDERS.md) | provider summary for the whole project |
| [`docs/ADDING_PROVIDER.md`](../ADDING_PROVIDER.md) | imperative how-to (small) |
| [`docs/ACCOUNT_MANAGEMENT.md`](../ACCOUNT_MANAGEMENT.md) | accounts, keys, per-key binding, isolation |
| [`docs/COST_MANAGEMENT.md`](../COST_MANAGEMENT.md) | cost / pricing / budget overview |
| [`docs/GLOSSARY.md`](../GLOSSARY.md) | canonical terms (`Provider`, `Account`, `Reservation`, `Settlement`, …) |

## Conventions

- Crate-level docs describe **one crate**. Project-level behaviour (agent
  runtime, extensions, server) belongs in `docs/`.
- When a project-level page needs crate-level detail, it links here instead of
  duplicating it.
- Any new `.md` in `crates/universal-ai/docs/` must be added to this index in
  the same PR.
