# `rtools project` — исследование проекта

| Tool | Permissions | Library | `AgentTool` | CLI |
|---|---|---|---|---|
| `project.scan` | `FsRead` | ✅ | ✅ | ✅ |
| `project.stats` | `FsRead` | ✅ | ✅ | ✅ |
| `project.anomalies` | `FsRead` | ✅ | ✅ | ✅ |
| `project.detect` | `FsRead` | ✅ | ✅ | ✅ |
| `project.structure` | `FsRead` | ✅ | ✅ | ✅ |
| `project.dependencies` | `FsRead` | ✅ | ✅ | ✅ |
| `project symbols` (CLI, FEATURE-01) | `FsRead` | ✅ (через `search.symbols`) | — | ✅ |

Все `project.*` — read-only (`Permissions::read()`), используют `WorkspaceSecurity::resolve_existing`; путь вне workspace → `OutsideWorkspace`. `anyhow` в публичный API не протекает — только `ProjectError`.

## `project.scan`

Лёгкий скан: `TreeReport` с top-level `children` (без вложенных `children`) и агрегатами. Оборачивает `filesystem.tree::scan` с `summary=true` и `max_depth=1` по умолчанию (`max_depth` / `--max-depth` переопределяет); число опущенных потомков — в `omitted_nodes`.

**Input:** `path`, `exclude`, `include`, `max_depth`, `include_hidden`, `respect_gitignore`, `max_file_size`, `tokenizer`.

**Output:** `TreeReport` (схема — в [`Tree.md`](./Tree.md); `root_node.children` содержит только элементы верхнего уровня — у каждого `children == []`, а `omitted_nodes` равно числу опущенных потомков; `options.summary == true`).

## `project.stats`

Распределение по языкам + аномалии размера.

**Input:** `path`, `max_depth`, `include_hidden`, `respect_gitignore`, `large_file_threshold=1_048_576`, `high_loc_threshold=1000`.

**Output:**

```json
{
  "languages": [{"name": "rust", "files": 120, "loc": 40000, "tokens": 200000, "bytes": 1500000}],
  "empty_dirs": ["..."],
  "large_files": [{"path": "...", "size": 5242880}],
  "high_loc_files": [{"path": "...", "lines": 2500}]
}
```

## `project.anomalies`

Пустые файлы, дубликаты контента, длинные строки, TODO/FIXME/HACK, отсутствие финального `\n`.

**Input:** `path`, `max_depth`, `include_hidden`.

**Output:**

```json
{
  "empty_files": ["..."],
  "duplicate_content": [{"hash": "...", "paths": ["a", "b"]}],
  "long_lines": [{"path": "...", "line": 42, "length": 1200}],
  "todo_comments": [{"path": "...", "line": 10, "kind": "TODO", "content": "..."}],
  "no_final_newline": ["..."]
}
```

- `long_lines` — строки > 500 символов.
- `duplicate_content` — SHA-256 от файлов **одинакового размера** (быстрый pre-filter); paths отсортированы.
- `todo_comments` — `TODO|FIXME|HACK|XXX` (regex) в тексте.
- `no_final_newline` — файл не заканчивается на `\n` (пустые файлы исключены).

## `project.detect`

**Input:** `path`, `max_depth=2`.

**Output:**

```json
{
  "kinds": [{"kind": "rust", "manifest": "Cargo.toml", "root": ".", "confidence": "high"}],
  "frameworks": [{"name": "axum", "from": "Cargo.toml", "confidence": "medium"}],
  "build_systems": ["cargo"],
  "entry_points": ["src/main.rs"],
  "test_infra": ["cargo test"],
  "lint_tools": ["clippy"],
  "format_tools": ["rustfmt"]
}
```

- Маркеры: `Cargo.toml` → rust; `package.json` → node; `pyproject.toml` / `setup.py` / `requirements.txt` → python; `go.mod` → go; `pom.xml` / `build.gradle` / `build.gradle.kts` → java; `composer.json` → php.
- `auto` определяет `build_systems` / `test_infra` / `lint_tools` / `format_tools` по типу.
- Framework-детект — regex по манифесту (`axum`, `actix-web`, `rocket`, `warp`, `tokio`, `async-std`, `hyper`, `leptos`, `yew`, `dioxus`, `diesel`, `sqlx`; `react`, `vue`, `svelte`, `next`, `nuxt`, `express`, `fastify`, `koa`, `@nestjs/core`, `vite`, `webpack`).
- Не уважает `.gitignore` (манифесты часто игнорируются).

## `project.dependencies`

**Input:** `path`, `kind: auto|rust|node|python`, `with_graph=false`, `with_cycles=false`.

**Output:**

```json
{
  "kind": "rust",
  "manifest": "Cargo.toml",
  "dependencies": [{"name": "serde", "version": "1", "kind": "normal"}],
  "graph": {"nodes": [...], "edges": [{"from": "a", "to": "b"}]},
  "cycles": [["a", "b", "a"]]
}
```

- Rust: `Cargo.toml` (`[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`, `[workspace.dependencies]`).
- `with_graph=true` — `petgraph::DiGraph` по `[workspace].members`.
- `with_cycles=true` — `tarjan_scc` (цикл = SCC размера > 1).
- Node: `package.json` (`dependencies`, `devDependencies`, `peerDependencies`, `optionalDependencies`).
- Python: `pyproject.toml` (`[project.dependencies]`) или `requirements.txt`.
- Внешние deps graph не разворачиваются (P9+).
- Регистр версий: `version: Option<String>`; отсутствует — нет указания.

## `project.structure`

**Input:** `path`, `max_depth=3`, `rust_modules=false`.

**Output:**

```json
{
  "root": ".",
  "buckets": {"source": ["src"], "tests": ["tests"], "docs": ["docs"], "config": ["Cargo.toml"], "ci": [".github"]},
  "counts": {"source": 1, "tests": 1, "docs": 1, "config": 1, "ci": 1},
  "rust_modules": [{"path": "src/lib.rs", "mods": [{"name": "tree", "path": "src/tree/mod.rs", "pub": true}]}]
}
```

- Buckets — эвристика по именам каталогов и файлов:
  - `source` — `src`, `lib`;
  - `tests` — `tests`, `test`;
  - `docs` — `docs`, `doc`, `README.md`, `LICENSE`;
  - `config` — `Cargo.toml`, `Cargo.lock`, `package.json`, `pyproject.toml`, `go.mod`, `Makefile`, `Dockerfile`, `.gitignore`, …;
  - `ci` — `.github`.
- `rust_modules=true` — regex-разбор `mod` / `pub mod` для Rust (MVP, без AST); `path` у `RustModDecl` — `src/<name>.rs` или `<name>/mod.rs`, если файл существует.

## `rtools project symbols` (CLI, FEATURE-01)

`rtools project symbols [OPTIONS] [SYMBOL] [PATH]` — тонкая обёртка над
`rtools search symbols` (тот же движок `search_symbols` и те же флаги: `--include`,
`-I/--exclude`, `--kind`, `--name-pattern`, `--max-symbols`, `--workspace`, `--format`,
`--pretty`, `--quiet`). Отличия от `search symbols`:

- позиционный `SYMBOL` необязателен (без него выводятся все найденные символы);
  `SYMBOL` — точное имя, `--name-pattern <REGEX>` — regex-фильтр и **побеждает** над
  `SYMBOL`, если заданы оба (в stderr печатается предупреждение, подавляется `--quiet`);
- поддерживаются только `--format text|json`; `csv`/`ndjson` → exit 2.

## Семантика

### Матрица форматов вывода (FEATURE-04)

| Команда | text | json | csv | ndjson |
|---|---|---|---|---|
| `tree`, `project scan` | ✅ | ✅ | ✅ | ✅ |
| `project stats/anomalies/detect/structure/dependencies`, `project symbols` | ✅ | ✅ | exit 2 | exit 2 |
| `search text/files/symbols/references`, `fs search` | ✅ | ✅ | exit 2 | exit 2 |
| `fs read/list/write/patch/delete`, `diagnostics errors/explain/health`, `git status/diff/log/blame` | ✅ | ✅ | exit 2 | exit 2 |
| `code analyze/lint/format`, `git branch`, `git merge`, `git ci` | ✅ | ✅ | exit 2 | exit 2 |
| `code diff`, `git issue/pr/actions/milestone/label/tag/release/repo/github`, `git commit`, `git changes` | ✅ | ✅ (`--json`/`--format json`) | exit 2 | exit 2 |

Неподдерживаемый формат отклоняется валидатором аргументов (`validate_format` /
`reject_unsupported_format`; для `code diff` — явная ветка `csv`/`ndjson`) с exit 2
ещё до выполнения команды; для `tree`/`project scan` csv/ndjson являются полноценными
форматами (`TreeReport`). FEATURE-04 (csv/ndjson для остальных команд)
не реализована в 0.1.8: формат потока для плоских отчётов с вложенными объектами
(диффы, деревья диагностик, списки с полями) требует отдельного дизайна колонок;
статус — `OPEN`, матрица зафиксирована выше.


- Каждый инструмент возвращает `XxxReport`; CLI и `AgentTool` используют один и тот же код.
- `text | json | csv | ndjson` — где применимо (`project.scan` поддерживает все четыре через `TreeReport`; остальные — `text | json`).
- `counts` в `project.structure` — это `buckets[*].len()`, не число файлов внутри.

## Ограничения

- AST-разбор (syn для Rust, tree-sitter для JS/TS/Python) — P9.
- Внешние зависимости (`Cargo.lock` / `package-lock.json` walking) — P9+.
- `project.dependencies` — regex-парсинг манифестов; поддерживаются простые формы (TOML table `[dependencies]` + inline-таблицы `{ version = "..." }`).

## См. также

- [`README.md`](./README.md) — индекс всех инструментов.
- [`Tree.md`](./Tree.md) — `filesystem.tree` (базовая структура, на которой строится `project.scan`/`stats`).
