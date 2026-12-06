# `rtools` — инструменты

`rtools` — developer-toolkit: один и тот же инструмент доступен из CLI (`rtools <domain> <sub> ...`) и как `AgentTool` (`project.tree`, `fs.read`, ...) для AI-агентов через `rtools::ToolRegistry`.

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
| `exec` | `exec.command/build/test/check` | `rtools exec <sub>` | ✅ | **стабильно** (P7) |
| `diagnostics` | `diagnostics.errors/explain/health` | `rtools diagnostics <sub>` | ✅ | **стабильно** (P8) |

Итого — **34 инструмента**.

Подробная спека — в доменных документах ниже.

## Индекс документов

- [`Tree.md`](./Tree.md) — `filesystem.tree` (стабильный, P0).
- [`Fs.md`](./Fs.md) — `fs.read`, `fs.list`, `fs.write`, `fs.patch`, `fs.delete` (P1–P2).
- [`Search.md`](./Search.md) — `search.text`, `search.files` (P1); `search.symbols`, `search.references` (P4, regex MVP).
- [`Code.md`](./Code.md) — `code.diff` (P2); `code.analyze`, `code.lint`, `code.format` (P8).
- [`Project.md`](./Project.md) — `project.*` (P3).
- [`Git.md`](./Git.md) — `git.status`, `git.diff`, `git.log`, `git.blame`, `git.branch`, `git.changes` (P5); `git.commit` (P6, `GitWrite`).
- [`Exec.md`](./Exec.md) — `exec.command`, `exec.build`, `exec.test`, `exec.check` (P7) + `ShellPolicy`.
- [`Diagnostics.md`](./Diagnostics.md) — `diagnostics.errors`, `diagnostics.explain`, `diagnostics.health` (P8).

Все инструменты от P0 до P9b имеют пользовательскую документацию.

## Общие принципы

1. **Workspace confinement.** Все пути резолвятся относительно `ToolContext::workspace()` / `--workspace`; выход за workspace (`../`, канонизация за корень) запрещён.
2. **Permissions.** Каждый `AgentTool` объявляет `required_permissions()`; `ToolRegistry::execute` проверяет их, если `ToolContext` создан через `new_with_permissions`.
3. **Единый контракт.** `XxxOptions -> XxxReport`; CLI и `AgentTool` используют один и тот же код.
4. **Полнота или явное предупреждение.** Никаких «частичных» результатов без `truncated` / `skipped`.
5. **Детерминизм.** Один и тот же вход → одинаковый вывод при одинаковых опциях и ФС.
6. **No `unwrap`/`panic!` в non-test.** Ошибки возвращаются как `XxxError`; `ToolError` — только на уровне `AgentTool`.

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
