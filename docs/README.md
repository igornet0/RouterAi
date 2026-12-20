# RouterAi documentation

Index of project documentation. Start here, then follow the link for the
topic you need.

For contributing and local setup see [CONTRIBUTING.md](../CONTRIBUTING.md);
for the test map see [TESTING.md](../TESTING.md). The top-level
[README.md](../README.md) is the project showcase.

## Architecture and lifecycle

| Document | Covers |
|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | Project-level architecture: layers, workspace, dependency direction, extension platform. Model-layer architecture is at `crates/universal-ai/docs/ARCHITECTURE.md` |
| [LIFECYCLE.md](LIFECYCLE.md) | agent lifecycle: Draft → Testing → Ready → Published → Paused → Archived, publish validation, control plane |
| [WEB_CONSOLE.md](WEB_CONSOLE.md) | web console: pages, REST + SSE, how the loop is proved end-to-end |
| [WEBHOOK.md](WEBHOOK.md) | webhook ingress / sink, `X-Reply-To`, event normalization |

## Runtime and extensions

| Document | Covers |
|---|---|
| [PLUGIN_SYSTEM.md](PLUGIN_SYSTEM.md) | plugin manifest, lifecycle, host boundary, permissions, sandbox limits, known gaps |
| [SKILL_SYSTEM.md](SKILL_SYSTEM.md) | skill manifest, discovery, selection, activation, permission intersection |
| [ROADMAP.md](ROADMAP.md) | production-readiness roadmap; the extension backlog links into `docs/archive/` |

## Model layer (universal-ai)

| Document | Covers |
|---|---|
| [PROVIDERS.md](PROVIDERS.md) | provider summary; crate-level detail in `crates/universal-ai/docs/PROVIDERS.md` |
| [ADDING_PROVIDER.md](ADDING_PROVIDER.md) | how to add a provider (imperative, small) |
| [ACCOUNT_MANAGEMENT.md](ACCOUNT_MANAGEMENT.md) | accounts, keys, per-key binding, isolation |
| [COST_MANAGEMENT.md](COST_MANAGEMENT.md) | cost / pricing / budget overview; crate-level reference in `crates/universal-ai/docs/` |

## Security and terminology

| Document | Covers |
|---|---|
| [SECURITY.md](SECURITY.md) | threat model, secrets, permissions, cooperative sandbox, server security, reporting |
| [GLOSSARY.md](GLOSSARY.md) | canonical terms (agent, handler, run, tool, plugin, skill, …) |

## `rtools` CLI

One file per domain. Full index and exit codes in `tools/README.md`.

| Document | Covers |
|---|---|
| [tools/README.md](tools/README.md) | all `rtools` tools, exit codes, snapshot harness |
| [tools/Tree.md](tools/Tree.md) | `filesystem.tree` / `fs.tree` |
| [tools/Fs.md](tools/Fs.md) | `fs.read / list / write / patch / delete` |
| [tools/Search.md](tools/Search.md) | `search.text / files / symbols / references` |
| [tools/Code.md](tools/Code.md) | `code.diff / analyze / lint / format` |
| [tools/Project.md](tools/Project.md) | `project.*` |
| [tools/git/README.md](tools/git/README.md) | документация по инструментам `rtools git` — один файл на инструмент (`status`, `diff`, `log`, `blame`, `branch`, `changes`, `commit`, `github`, `repo`, `issue`, `pr`, `milestone`, `label`, `actions`, `tag`, `release`, `branch-policy`); полный список подключаемых файлов: `tools/git/status.md`, `tools/git/diff.md`, `tools/git/log.md`, `tools/git/blame.md`, `tools/git/branch.md`, `tools/git/branch-policy.md`, `tools/git/changes.md`, `tools/git/commit.md`, `tools/git/github.md`, `tools/git/repo.md`, `tools/git/issue.md`, `tools/git/pr.md`, `tools/git/milestone.md`, `tools/git/label.md`, `tools/git/actions.md`, `tools/git/tag.md`, `tools/git/release.md`, `tools/git/ci.md` |
| [tools/git-branch-management.md](tools/git-branch-management.md) | Git Branch Management: `rtools git branch create / checkout / rename / delete / track / publish` — реальные Git-операции с ветками (ref-ы, checkout, upstream, push), отдельно от Branch Policy Management |
| [tools/Git.md](tools/Git.md) | `git.status / diff / log / blame / branch / commit` (and `git changes`); `rtools git github check`, `rtools git repo info/url`, `rtools git issue ...`, `rtools git pr ...`, `rtools git actions ...`, `rtools git milestone ...`, `rtools git label ...`, `rtools git tag ...`, `rtools git release ...` GitHub CLI; `rtools git branch list|view|config|validate|diff|sync|restore|backups` + `config discover|generate|import-legacy|check|show` — Local Branch Management v1.2 + v1.3 (локально, `.github/branch.toml` и legacy `.rtools/branch.toml`); `rtools git branch create|checkout|rename|delete|track|publish` — Git Branch Management (локальные Git-операции); `rtools git merge <source> <target>` — merge с политикой target (локально, без auto-commit/push); `rtools git ci` — локальный CI-движок (`.github/ci.toml`, этапы, план, история, отчёты, интеграция с merge `--ci`) |
| [tools/Exec.md](tools/Exec.md) | `exec.command / build / test / check` + `ShellPolicy` |
| [tools/Diagnostics.md](tools/Diagnostics.md) | `diagnostics.errors / explain / health` |

## Crate-level docs

- [`universal-ai/README.md`](universal-ai/README.md) -- index of the universal-ai model-layer docs (13 files) and crate README. Start here for model-layer detail.
- `crates/universal-ai/docs/` — model layer: `ARCHITECTURE`, `BUDGETS`,
  `CONFIGURATION`, `ERRORS`, `MIGRATIONS`, `OBSERVABILITY`, `PRICING`,
  `PROVIDERS`, `RETRY_AND_FALLBACK`, `SECURITY`, `STORAGE`, `STREAMING`,
  `TESTING`.
- `crates/rtools/tests/snapshots/README.md` — help-snapshot harness.

### Index of `docs/tools/**` (as found on disk by `scripts/docs-lint.sh`)

`docs/tools/README.md`, `docs/tools/Tree.md`, `docs/tools/Fs.md`, `docs/tools/Search.md`,
`docs/tools/Code.md`, `docs/tools/Project.md`, `docs/tools/Git.md`, `docs/tools/git/README.md`,
`docs/tools/git/status.md`, `docs/tools/git/diff.md`, `docs/tools/git/log.md`,
`docs/tools/git/blame.md`, `docs/tools/git/branch.md`, `docs/tools/git/branch-policy.md`,
`docs/tools/git/changes.md`, `docs/tools/git/commit.md`, `docs/tools/git/github.md`,
`docs/tools/git/repo.md`, `docs/tools/git/issue.md`, `docs/tools/git/pr.md`,
`docs/tools/git/milestone.md`, `docs/tools/git/label.md`, `docs/tools/git/actions.md`,
`docs/tools/git/tag.md`, `docs/tools/git/release.md`, `docs/tools/git/ci.md`, `docs/tools/Exec.md`,
`docs/tools/Diagnostics.md`, `docs/tools/git-branch-management.md`.

## Audits

| Document | Covers |
|---|---|
| [audits/GITHUB_ARCHITECTURE_AUDIT.md](audits/GITHUB_ARCHITECTURE_AUDIT.md) | read-only архитектурный аудит интеграции `rtools` GitHub (v1–v5), 2026-12-19; вердикт **READY WITH BLOCKERS** (P0: 0, P1: 12, P2: 31, P3: 29) |
| [audits/GITHUB_HARDENING_V1_1.md](audits/GITHUB_HARDENING_V1_1.md) | отчёт о remediation 12 P1-находок аудита GitHub-интеграции (Hardening v1.1), 2026-12-19; 12/12 P1 исправлено, повторная оценка — 0 P1 |
| [audits/BRANCH_POLICY_DISCOVERY.md](audits/BRANCH_POLICY_DISCOVERY.md) | аудит реализации Branch Policy Auto Discovery & Generator (`rtools git branch config discover/generate/import-legacy/check/show`, `.github/branch.toml`, `rtools git merge <source> <target>`), 2026-12-19; тесты, безопасность, вердикт |
| [audits/CI_ENGINE.md](audits/CI_ENGINE.md) | аудит реализации локального CI-движка `rtools git ci` (`.github/ci.toml`, `list/run/plan/history/report/init`, доверие к конфигу, история в `.rtools/ci/runs/`, интеграция с `rtools git merge --ci`), 2026-12-19; тесты, безопасность, вердикт |

### `rtools` audit (2026-12-20)

| Document | Covers |
|---|---|
| [audit/RTOOLS_FULL_AUDIT.md](audit/RTOOLS_FULL_AUDIT.md) | полный аудит `rtools 0.1.7`: реестр находок, приоритеты и статусы ремедиации |
| [audit/SECURITY_AUDIT.md](audit/SECURITY_AUDIT.md) | аудит безопасности и ремедиация SEC-01..SEC-11 |
| [audit/TEST_COVERAGE_AUDIT.md](audit/TEST_COVERAGE_AUDIT.md) | покрытие тестами, пробелы и добавленные regression-тесты |
| [audit/ROADMAP.md](audit/ROADMAP.md) | план ремедиации по спринтам и статус выполнения |
| [audit/AUDIT_PROGRESS.md](audit/AUDIT_PROGRESS.md) | журнал выполнения ремедиации и финальные gate-проверки |
| [audit/REMEDIATION_REPORT.md](audit/REMEDIATION_REPORT.md) | итоговый отчёт по ремедиации: первопричина → исправление → тест по каждому ID |
| [audit/COMMAND_MATRIX.md](audit/COMMAND_MATRIX.md) | матрица CLI-команд и флагов `rtools` |
| [audit/VERIFICATION_0_1_8.md](audit/VERIFICATION_0_1_8.md) | Extended Verification & Completion `rtools 0.1.8`: Stage A GitHub mock/реальный read-only GET, Stage B Branch Management, Stage C кроссплатформенность, Stage D бенчмарки, статусы находок 0.1.8 (§2 — 72 ID из реестра 0.1.7) |

## Archive

Historical / one-off documents live in [`archive/`](archive/README.md).
Nothing there is current; use it for traceability only.

## Conventions

- Phase markers (`P11_`, `P12_`, …) do not appear in active filenames.
- Date-stamped filenames (`*_YYYY-MM.md`) are point-in-time snapshots.
- Cross-links between docs must resolve; broken links become a CI failure
  once `scripts/docs-lint.sh` lands (PR-A7).
- Every active `.md` in this folder is listed above; adding a file here
  means adding a row.
