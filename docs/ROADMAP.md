# RouterAi roadmap to production

RouterAi is **not** production-ready because the unit/integration gate is
green. It is ready once it has been proven embedded in real applications —
only then is the public API frozen and a release candidate cut.

```
FOUNDATION                          INTEGRATION
  P2.5 Accounting        ✅
  P2.2 CI + MSRV         ✅
  P2.3 Tiered pricing    🔄
  Provider policy
  Minimal trace + concurrency cap
  Provider matrix  ───────────────▶  Integration Lab (apps A–D)
  Rate limiting                      Real API runs
  Retry / circuit breaker            Fault injection, kill -9 / restart
  Period billing reconciliation      Load + soak
              └──────────┬──────────┘
                 Security + reliability audit
                         │
                 Pilot (shadow → 5 → 25 → 50 → 100 %)
                         │
                 API adjustments → API freeze → RC
                         │
                 Rollout: simple → medium → complex project
```

## Invariants

Every gate below is checked against these:

- **No free money** — no request is sent without a reservation that covers it.
- **No double charge**, **no double refund**.
- **No budget bypass** — including agent loops, retries, fallbacks, streaming.
- **No lost accounting** — across crashes, restarts, cancellations.
- **No secret leak** — logs, `Debug`/`Display`, panics, errors, metrics,
  traces, SQLite, HTTP responses.
- Prompt/content never reaches telemetry by default.

## Backlog (in order)

### 1. P2.2 — CI + MSRV ✅
Push through a PR, fix only real CI failures. Do not keep expanding CI.
**Done when** CI (fmt, clippy, tests on Linux/macOS, MSRV 1.88, web build) is green.

### 2. P2.3 — Tiered pricing
- Pricing modes, explicit per model: `WholeRequest` (the whole request is
  billed at the tier its size falls into) vs `Marginal` (first N tokens at
  tier A, the rest at tier B). No implicit assumptions.
- Per tier: input threshold, input, cached input, cache write, output prices,
  application mode.
- Reservation is worst case: if a request may cross into a more expensive
  tier, the reservation uses the expensive tier.
- A request without `max_tokens` has no output upper bound → explicit rule.
  Already in place before P2.3: a budget-controlled request without
  `max_tokens` gets the model's registered `max_output_tokens` pinned as
  `max_tokens`, or is refused (`OutputLimitUnknown`).
- History: price sheets are immutable versions in their own table; each cost
  record stores `pricing_version` (id/hash), not a copy of the sheet, so
  SQLite growth stays bounded and price changes never rewrite history.
- SQLite migration: old records readable, new records written, restart safe.
- Tests: below / exact / above threshold, both modes, input / output / cached
  input, reserve / settle / refund, restart, reconciliation.
- Also: the estimate, reservation and settlement of an attempt use one sheet,
  even if the registry changes mid-flight; reconciliation reprices with the
  attempt's own sheet. Design: `crates/universal-ai/docs/PRICING.md`.

### 3. Provider policy
Extend the existing `Router` (alongside `KeySelectionStrategy`, `MaxCost`) —
no second router. Policy answers "may this request be sent, and where?":
provider / model / key allowed, budget available, estimated cost acceptable,
provider healthy, rate limit available, fallback allowed.
Policy **decides**; execution stays separate.

### 4. Minimal observability + concurrency cap (before the Lab)
- Per attempt: `request_id`, `logical_request_id`, `attempt_id`, provider,
  key (id only), model, policy decision, estimated / reserved / actual cost,
  latency, tokens, retry count, error. Enough to answer "why did this request
  go here and what did it really cost?".
- Local concurrency cap so the long-running Lab app cannot cause a 429 storm.
- Minimal secret-leak check before any real key is used in the Lab.

### 5. Provider verification matrix
Existing adapters (Anthropic, Gemini, OpenAI, OpenAI-compatible, DeepSeek,
OpenRouter) — verify, do not rewrite.

| Scenario | Real API | Fault server |
|---|---|---|
| completion, streaming, tool calling | ✓ | ✓ |
| usage, cost, token accounting | ✓ | ✓ |
| 401/403 | ✓ | ✓ |
| missing / wrong usage, malformed response | | ✓ |
| 4xx, 429, 5xx | | ✓ |
| timeout, disconnect, cancellation, retry | | ✓ |

The fault server (controllable proxy) is built once and reused for fault
injection (step 10).

Real-API runs are **not** required PR checks: separate scheduled/manual
workflow with secrets, its spend capped by RouterAi's own budget.

### 6. Integration Lab ⭐
Test RouterAi as a library, from the consumer side.

```
integration/
├── openai/ anthropic/ gemini/ openrouter/
├── streaming/ tools/ accounting/ failures/ budgets/
└── applications/
```

- **App A — minimal CLI:** app → RouterAi → OpenAI. Init, config, keys,
  request, response, errors, logging, shutdown, restart. Then add Anthropic
  and check fallback.
- **App B — streaming + tools:** partial chunks, disconnect, cancel, tool
  call → tool result → next model call. Every request of an agent loop must
  land in accounting.
- **App C — long-running service:** hours/days of real traffic. Memory, CPU,
  latency, SQLite growth, `recent_attempts`, `stats()`, locks, concurrency,
  rate limits, provider failures. `kill -9` during reserve / request /
  streaming / settlement / reconciliation → correct state after restart.
- **App D — long-running agent:** many keys and models, strict budget.

Every API pain point found here (builder, provider config, error types,
streaming, tools, policy, budget, observability) is logged for step 14.

### 7. Rate limiter
Design driven by Lab findings: local concurrency, RPM, TPM; per provider,
key, model. Single process first — no distributed limiter yet, but the
design must allow one later.

### 8. Retry + circuit breaker
Finish `retry.rs` / `health.rs`. Retry only 429, 500, 502, 503, timeout,
connection reset — never 400, 401, 403, invalid request, budget or policy
rejection. Retries strictly bounded.
Breaker: healthy → failures → open → cooldown → half-open → healthy.
Verified inside a Lab app.

### 9. Period billing reconciliation
RouterAi attempts → aggregate per period → compare with the provider's
usage/cost report. A delta belongs to the period, never to one attempt.
`BillingReconciliation`: provider, account/project, period, routerai_total,
provider_total, delta, currency, source, timestamp, status.

### 10. Fault injection
Provider unavailable, DNS failure, timeout, 429, 500, connection reset,
process kill, disk full, `SQLITE_BUSY`, corrupted response, missing / wrong
usage — each checked against the invariants.

### 11. Load + soak
1 / 10 / 100 / 500 / 1000 concurrent requests (where realistic): throughput,
p50/p95/p99, memory, CPU, SQLite latency, lock contention. Soak for hours/days:
leaks, unbounded structures, deadlocks, SQLite growth, accounting drift.

### 12. Security audit
Secrets in every output channel (see invariants), encrypted secret store,
server authentication / authorization, pricing and admin endpoints,
configuration.

### 13. Pilot
One real, non-business-critical project: shadow → 5 % → 25 % → 50 % → 100 %.
At each stage compare error rate, latency, cost, provider distribution, retry
rate, budget usage, accounting delta, application-level success.

### 14. API adjustments
Fix what the Lab and the pilot found — before 1.0.

### 15. API freeze

### 16. Release candidate
Gate: CI, MSRV, Linux, macOS, providers, pricing, accounting, reconciliation,
rate limits, retry, circuit breaker, security, restart, crash recovery, load,
soak, fault injection, real applications.

### 17. Rollout
Not everywhere at once:
- **Project A (simple):** single process, single provider, plain completion.
- **Project B (medium):** several providers, streaming, tools, budgets, fallback.
- **Project C (complex):** long-running agent, high concurrency, many keys and
  models, strict budget.

RouterAi is ready for the remaining projects once it has passed all three.

## `rtools` Tooling backlog — Local Branch Management (v1.2)

Delivery order of the `rtools` work, after GitHub Integration v1–v5 and
Hardening v1.1 and before the AI Assistant v6:

| Order | Milestone | Status | Scope |
|---|---|---|---|
| 1 | GitHub integration v1–v5 | ✅ | локальный git + GitHub CLI (`issue`, `pr`, `actions`, `milestone`, `label`, `tag`, `release`, `github check`, `repo`) |
| 2 | Hardening v1.1 | ✅ | remediation 12 P1-находок аудита GitHub-интеграции ([отчёт](audits/GITHUB_HARDENING_V1_1.md)); 0 P1 |
| 3 | **Local Branch Management v1.2** | ✅ | `rtools git branch list/view/config/validate/diff/sync/restore/backups` — полностью локально (без GitHub API), Branch Manifest/Policy в `.rtools/branch.toml`, сравнение и безопасная синхронизация состава веток с бэкапом/восстановлением; спека — [`Tools/git/README.md`](Tools/git/README.md) (обзор — [`Tools/Git.md`](Tools/Git.md)) |
| 4 | AI Assistant v6 | — | следующая очередь после v1.2 |

### v1.2 — Local Branch Management (Phase 1 → 3)

- **Phase 1 — Manifest (Branch Policy):** `.rtools/branch.toml` (`[branch]
  name/policy`, `[paths] include/exclude`), `rtools git branch config` / `validate`,
  `BranchConfig` / `BranchManifest` / `BranchValidator`.
- **Phase 2 — Comparison:** `list`, `view`, `diff`; `BranchComparator` строит
  `SyncPlan` и `BranchDiffReport` только по Git-деревьям и политике `target`; конфликты
  политик (`detect_policy_conflicts`) останавливают синхронизацию.
- **Phase 3 — Synchronization:** `sync` (dry-run по умолчанию, `--apply`,
  подтверждение, `--force` с дополнительным подтверждением), `restore`, `backups`;
  `BranchSynchronizer` + `BranchSafety` (защита незакоммиченных/untracked,
  effective target с index для идемпотентности, бэкапы в
  `<git-common-dir>/rtools-branch-backups/`, path traversal protection, `.rtools/branch.toml`
  цели никогда не удаляется/не перезаписывается).
- **Ограничения:** без `git commit` / `git push` / новых веток; вне `crates/rtools/src/github`;
  обратная совместимость `git.branch` / `GitBranchOptions` / `git_branch` и
  `rtools git branch [PATH] --name` сохранена.
- **Статус:** реализовано и покрыто интеграционными тестами
  (`crates/rtools/tests/git_branch_policy.rs`) и help-снапшотами; документация —
  [`Tools/git/README.md`](Tools/git/README.md) и [`Tools/Git.md`](Tools/Git.md).

## Extension platform backlog (plugins / skills)

The audit and current implementation are in
[docs/archive/EXTENSIONS_AUDIT_2026-11.md](archive/EXTENSIONS_AUDIT_2026-11.md). This is not a second roadmap;
it is the extension-specific slice of the same gates.

### P0 — done
- Finish the `UnifiedError` migration; workspace builds and tests.
- Extract shared `routerai-security`; add `routerai-plugin` and `routerai-skill`.
- Implement plugin lifecycle/permissions/sandboxed tools and skill
  discovery/selection/activation.
- Wire both into `RouterRuntime`, `ToolExecutor`, agent runs and read-only API.
- Cover with integration tests.

### P1 — before relying on extensions in production
- Fail on tool-id collisions between static and plugin registries.
- Reduce plugin lock scope so `max_concurrent` is real and lifecycle is not
  blocked by slow calls.
- Unify the `ToolExecutor` deny list with `SecurityPolicy`.
- Add server auth (or a hard local-only guard) for control endpoints.
- Decide multi-skill composition semantics; document the single-skill limit.

### P2 — architecture cleanup
- Integrate `rtools` as a tool pack or drop it from the default build; remove
  duplicated permission/tool contracts.
- Box `UnifiedError` payload (`result_large_err`).
- One mechanical `cargo fmt` + clippy cleanup commit; enforce in CI.
- Persist plugin settings if plugins must survive a restart.
- Add audited mutation endpoints for skill enable/disable and plugin start/stop.

### P3 — platform maturity
- WASM/out-of-process plugin runtime with real isolation.
- Signing, install/uninstall, remote registry/provenance.
- Plugin HTTP routes, handlers and schedules.
- Semantic skill search, authoring UI, usage analytics.
- Server authn/authz, rate limiting, operator audit trail.
