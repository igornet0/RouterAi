# `rtools` — инструменты

`rtools` — developer-toolkit: один и тот же инструмент доступен из CLI (`rtools <domain> <sub> ...`) и как `AgentTool` (`filesystem.tree`, `fs.read`, ...) для AI-агентов через `rtools::ToolRegistry`.

## Статус инструментов

| Domain | Tools | CLI | `AgentTool` | Status |
|---|---|---|---|---|
| `tree` | `filesystem.tree` | `rtools tree` | ✅ | **стабильно** (P0) |
| `fs` | `fs.read`, `fs.list` | `rtools fs read/list` | ✅ | **стабильно** (P1) |
| `fs` | `fs.write`, `fs.patch`, `fs.delete` | `rtools fs write/patch/delete` | ✅ | **стабильно** (P2) |
| `search` | `search.text`, `search.files` | `rtools search text/files` | ✅ | **стабильно** (P1) |
| `search` | `search.symbols`, `search.references` | `rtools search symbols/references` | ✅ | **стабильно** (P4; P9a/P9b — AST для `.rs`) |
| `code` | `code.diff` | `rtools code diff` | ✅ | **стабильно** (P2) |
| `code` | `code.analyze`, `code.lint`, `code.format` | `rtools code analyze/lint/format` | ✅ | **стабильно** (P8) |
| `project` | `project.detect/scan/stats/anomalies/structure/dependencies` | `rtools project <sub>` | ✅ | **стабильно** (P3) |
| `git` | `git.status/diff/log/blame/branch/changes` | `rtools git <sub>` | ✅ | **стабильно** (P5, read-only) |
| `git` | `git.commit` | `rtools git commit` | ✅ | **стабильно** (P6, `GitWrite`) |
| `git` | `git.issue.*` (GitHub Issues: list/view/create/edit/close/reopen/search/comment/comments/labels/assignees) | `rtools git issue <sub>` | — (CLI) | **стабильно** (REST API, PAT) |
| `git` | `git.pr.*` (GitHub Pull Requests: list/view/diff/commits/files/create/edit/close/reopen/ready/draft/reviews/review/checks/status/merge) | `rtools git pr <sub>` | — (CLI) | **стабильно** (REST API + GraphQL для ready/draft/auto-merge, PAT) |
| `git` | `git.actions.*` (GitHub Actions: workflows/workflow, runs/run, jobs/job, job logs, run trigger, secrets, variables, diagnose) | `rtools git actions <sub>` | — (CLI) | **стабильно** (REST API, PAT; секреты шифруются публичным ключом GitHub) |
| `git` | `git.milestone.*` (GitHub Milestones: list/view/create/edit/delete) | `rtools git milestone <sub>` | — (CLI) | **стабильно** (REST API, PAT) |
| `git` | `git.label.*` (GitHub Labels: list/view/create/edit/delete) | `rtools git label <sub>` | — (CLI) | **стабильно** (REST API, PAT) |
| `git` | `git.tag.*` (GitHub Tags: list/view/create/delete, lightweight и annotated) | `rtools git tag <sub>` | — (CLI) | **стабильно** (REST API, PAT) |
| `git` | `git.release.*` (GitHub Releases: list/latest/view/create/edit/delete/assets/upload/download/asset delete/notes generate/validate) | `rtools git release <sub>` | — (CLI) | **стабильно** (REST API, PAT; потоковые upload/download) |
| `git` | `git github check` (API reachability, token validity, repository access) | `rtools git github check` | — (CLI) | **стабильно** (REST API, PAT опционален) |
| `git` | `git repo info/url` (repository metadata / web URL) | `rtools git repo <sub>` | — (CLI) | **стабильно** (`info` — REST API; `url` — без сети) |
| `git` | `branch` subcommands (Local Branch Management v1.2 + v1.3: list/view/config/validate/diff/sync/restore/backups, `config discover/generate/import-legacy/check/show`) | `rtools git branch <sub>` | — (CLI) | **стабильно** (полностью локально, `.github/branch.toml` + legacy `.rtools/branch.toml`, без GitHub API) |
| `git` | `branch` Git Branch Management (`create/checkout/rename/delete/track/publish` — реальные Git-операции с ветками, файлы политики не затрагиваются) | `rtools git branch <sub>` | — (CLI) | **стабильно** (локально; remote для `delete --remote`/`publish`) |
| `git` | `merge <source> <target>` (merge с политикой target из Git-дерева target: план, reconciliation, `--commit` только после подтверждения, опционально `--ci`/`--ci-on-fail`/`--abort`) | `rtools git merge <source> <target>` | — (CLI) | **стабильно** (полностью локально, без GitHub API, без auto-commit/push) |
| `git` | `ci` (локальный CI-движок: `.github/ci.toml`, `list/run/plan/history/report/init`, история в `.rtools/ci/runs/`, доверие к конфигу) | `rtools git ci [PATH] [COMMAND]` | — (CLI) | **стабильно** (полностью локально, без GitHub API, без auto-commit/push) |
| `exec` | `exec.command/build/test/check` | `rtools exec <sub>` | ✅ | **стабильно** (P7) |
| `diagnostics` | `diagnostics.errors/explain/health` | `rtools diagnostics <sub>` | ✅ | **стабильно** (P8) |

Итого — **34 инструмента** `AgentTool` + CLI-команды `rtools git issue` / `rtools git pr` / `rtools git actions` / `rtools git milestone` / `rtools git label` / `rtools git tag` / `rtools git release` / `rtools git github` / `rtools git repo` / `rtools git branch <sub>` / `rtools git merge` / `rtools git ci` (не `AgentTool`).

Подробная спека — в доменных документах ниже.

## Индекс документов

- [`Tree.md`](./Tree.md) — `filesystem.tree` (стабильный, P0).
- [`Fs.md`](./Fs.md) — `fs.read`, `fs.list`, `fs.write`, `fs.patch`, `fs.delete` (P1–P2).
- [`Search.md`](./Search.md) — `search.text`, `search.files` (P1); `search.symbols`, `search.references` (P4, regex MVP).
- [`Code.md`](./Code.md) — `code.diff` (P2); `code.analyze`, `code.lint`, `code.format` (P8).
- [`Project.md`](./Project.md) — `project.*` (P3).
- [`git/README.md`](./git/README.md) — документация по инструментам `rtools git` по одному файлу на инструмент (`status`, `diff`, `log`, `blame`, `branch`, `changes`, `commit`, `github`, `repo`, `issue`, `pr`, `milestone`, `label`, `actions`, `tag`, `release`, `branch-policy`, `ci`); Git Branch Management (`create/checkout/rename/delete/track/publish`) — [`git-branch-management.md`](./git-branch-management.md).
- [`Git.md`](./Git.md) — обзор `rtools git` и таблица со ссылками на `git/*.md`; `git.status`, `git.diff`, `git.log`, `git.blame`, `git.branch`, `git.changes` (P5); `git.commit` (P6, `GitWrite`); `rtools git github check`, `rtools git repo info|url`, `rtools git issue ...`, `rtools git pr ...`, `rtools git actions ...`, `rtools git milestone ...`, `rtools git label ...`, `rtools git tag ...`, `rtools git release ...` — GitHub CLI; `rtools git branch list|view|config|validate|diff|sync|restore|backups` + `config discover|generate|import-legacy|check|show` — Local Branch Management (v1.2 + v1.3, локально, `.github/branch.toml` и legacy `.rtools/branch.toml`); `rtools git branch create|checkout|rename|delete|track|publish` — Git Branch Management (локальные Git-операции, отдельно от политики); `rtools git merge <source> <target>` — merge с политикой target (локально, без auto-commit/push); `rtools git ci` — локальный CI-движок (`.github/ci.toml`, этапы, план, история, отчёты, опциональная интеграция с merge `--ci`).
- [`Exec.md`](./Exec.md) — `exec.command`, `exec.build`, `exec.test`, `exec.check` (P7) + `ShellPolicy`.
- [`Diagnostics.md`](./Diagnostics.md) — `diagnostics.errors`, `diagnostics.explain`, `diagnostics.health` (P8).

Все инструменты от P0 до P9b имеют пользовательскую документацию.

## Общие принципы

1. **Workspace confinement.** Все пути резолвятся относительно `ToolContext::workspace()` / `--workspace`; выход за workspace (`../`, канонизация за корень) запрещён.
2. **Permissions.** Каждый `AgentTool` объявляет `required_permissions()`; `ToolRegistry::execute` проверяет их, если `ToolContext` создан через `new_with_permissions`.
3. **Единый контракт.** `XxxOptions -> XxxReport`; CLI и `AgentTool` используют один и тот же код.
4. **Полнота или явное предупреждение.** Никаких «частичных» результатов без `truncated` / `skipped`.
5. **Детерминизм.** Один и тот же вход → одинаковый вывод при одинаковых опциях и ФС.
6. **Контролируемый `panic!`/`unwrap` в non-test.** Ошибки возвращаются как `XxxError`; `ToolError` — только на уровне `AgentTool`. В non-test коде не допускаются `unwrap`/`expect`/`panic!` на пользовательских данных; остаются только локальные инварианты с проверенным предусловием: `assert!` на длину вывода `blake2b` (1..=64 байта, внутренняя функция) и `expect("invariant: ...")` на фиксированных срезах (`try_into` из массива 128/32/24/4 байт) и на уже проверенном непустом имени секрета в `github/actions/secrets.rs` (`blake2b`, `x25519`, `chacha_rounds`, `seal_secret`/`open_secret`). Эти места не достижимы из CLI-ввода и задокументированы (DOC-07).

## Форматы вывода

`text` | `json` | `csv` | `ndjson` — где применимо. `--pretty` — только для `json`. `--summary` — для агрегирующих инструментов (`project.scan`, `project.stats` и т. п.).

Машиночитаемый payload пишется в `stdout`; диагностика и warnings — в `stderr` (`--quiet` подавляет).

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Успех (даже при warnings/skipped). |
| `1` | Runtime error (нет пути, нет прав, ошибка записи, ошибка чтения корня). |
| `2` | Usage error (невалидные флаги, невалидный regex/glob, неизвестный формат/токенизатор). |

`--help` и `--version` выходят с `0`.

## Использование из Rust

```rust
use rtools::{register_default_tools, ToolContext, ToolRegistry};
use serde_json::json;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let ctx = ToolContext::new(".")?;
    let out = reg
        .execute("fs.read", json!({ "path": "Cargo.toml" }), &ctx)
        .await?;
    println!("{out}");
    Ok(())
}
```

`register_default_tools` регистрирует все реализованные инструменты. Список возвращается `reg.list()` (отсортирован).
