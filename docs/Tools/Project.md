# `rtools project` — исследование проекта

**Статус:** library готова в P3; agent-tool (`project.*`) и CLI (`rtools project <sub>`) подключаются сейчас (см. §«Следующий шаг P3»).

| Tool | Permissions | Library | `AgentTool` | CLI |
|---|---|---|---|---|
| `project.scan` | `FsRead` | ✅ | ⏳ | ⏳ |
| `project.stats` | `FsRead` | ✅ | ⏳ | ⏳ |
| `project.anomalies` | `FsRead` | ✅ | ⏳ | ⏳ |
| `project.detect` | `FsRead` | ✅ | ⏳ | ⏳ |
| `project.structure` | `FsRead` | ✅ | ⏳ | ⏳ |
| `project.dependencies` | `FsRead` | ✅ | ⏳ | ⏳ |

Все `project.*` — read-only (`Permissions::read()`), используют `WorkspaceSecurity::resolve_existing`; путь вне workspace → `OutsideWorkspace`. `anyhow` в публичный API не протекает — только `ProjectError`.

## `project.scan`

Лёгкий скан: `TreeReport` без `children` (top-level dirs + агрегаты). Оборачивает `filesystem.tree::scan` с `summary=true` и `max_depth=Some(1)`.

**Input:** `path`, `exclude`, `include`, `max_depth`, `include_hidden`, `respect_gitignore`, `max_file_size`, `tokenizer`.

**Output:** `TreeReport` (схема — в [`Tree.md`](./Tree.md), `root_node.children == []`).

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

## Семантика

- Каждый инструмент возвращает `XxxReport`; CLI и `AgentTool` используют один и тот же код (когда agent/CLI будут подключены).
- `text | json | csv | ndjson` — где применимо; `--summary` — для агрегирующих инструментов.
- `counts` в `project.structure` — это `buckets[*].len()`, не число файлов внутри.

## Ограничения

- AST-разбор (syn для Rust, tree-sitter для JS/TS/Python) — P9.
- Внешние зависимости (`Cargo.lock` / `package-lock.json` walking) — P9+.
- `project.dependencies` — regex-парсинг манифестов; поддерживаются простые формы (TOML table `[dependencies]` + inline-таблицы `{ version = "..." }`).

## Следующий шаг P3 (agent + CLI)

1. `crates/rtools/src/project/agent.rs` — 6 × `impl AgentTool for *Tool` (`ScanTool`, `StatsTool`, `AnomaliesTool`, `DetectTool`, `StructureTool`, `DependenciesTool`), `category = Project`, `required_permissions = read()`.
2. `crates/rtools/src/lib.rs::register_default_tools` — 6 новых `registry.register(...)`.
3. `crates/rtools/src/cli/project.rs` — реальные `Args` для 6 подкоманд (заменить `StubArgs`); `run`-ветки вместо `not_implemented`.
4. `tests/registry_full.rs` → 15 инструментов; `tests/cli_dispatcher.rs` → `rtools project <sub> --help` для 6 подкоманд.

## См. также

- [`README.md`](./README.md) — индекс всех инструментов.
- [`Tree.md`](./Tree.md) — `filesystem.tree` (базовая структура, на которой строится `project.scan`/`stats`).
