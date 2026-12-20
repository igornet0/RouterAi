# `rtools diagnostics` — ошибки, контекст, структурное здоровье проекта

| Tool | Permissions | Phase |
|---|---|---|
| `diagnostics.errors` | `Shell` | P8 |
| `diagnostics.explain` | `FsRead` | P8 |
| `diagnostics.health` | `FsRead` | P8 |

Все `diagnostics.*` — read-only по отношению к проектным файлам. `diagnostics.errors` использует shell (clippy / `cargo check` / ruff / eslint) и поэтому объявляет `Permissions::shell()`.

## `diagnostics.errors`

**Назначение:** нормализует ошибки / предупреждения от `cargo check`, `cargo clippy`, `ruff`, `eslint` в единый формат.

**Permissions:** `FsRead` + `Shell` (внутренне). **Category:** `Diagnostics`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | корень проекта |
| `sources` | `[string]` | `["build","test","lint"]` | какие источники запускать |
| `timeout_seconds` | u64 | `300` | бюджет на каждый источник |

**Output:**

```json
{
  "errors": [
    {"path": "src/main.rs", "line": 10, "column": 5, "severity": "error",
     "source": "cargo", "code": "E0308", "message": "..."}
  ],
  "summary": {"errors": 0, "warnings": 2, "infos": 0}
}
```

**Семантика:**

- `sources = ["lint"]` → только `code.lint`; `["build"]` → `cargo check --message-format=json`; `["test"]` → зарезервировано (пока обрабатывается как build, расширим в P9).
- `severity ∈ error | warning | info`.
- `source` — `cargo` / `clippy` / `ruff` / `eslint`.
- Не падает при отсутствии тулов / `Cargo.toml` — просто пропускает источник (warnings, не фатально).
- `summary` — счётчики по `severity`.

**Errors:** `NotFound`, `OutsideWorkspace`, `InvalidArgument`, `Io`, `Exec`, `Code`.

**CLI:**

```bash
rtools diagnostics errors
rtools diagnostics errors --source lint
rtools diagnostics errors --source build --source test --timeout-seconds 600
rtools diagnostics errors --format json --pretty
```

**Agent tool:** `diagnostics.errors`.

---

## `diagnostics.explain`

**Назначение:** контекст вокруг заданной строки + попытка определить объемлющий символ через `search.symbols` regex MVP.

**Permissions:** `FsRead`. **Category:** `Diagnostics`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | — (required) | файл |
| `line` | u64 | — (required) | 1-based |
| `context_lines` | u64 | `5` | строк до и после |

**Output:**

```json
{
  "path": "src/main.rs",
  "line": 10,
  "code": null,
  "context_before": ["..."],
  "context_after": ["..."],
  "containing_symbol": {"kind": "fn", "name": "main", "line": 3, "method": "regex"},
  "related_errors": []
}
```

**Семантика:**

- `line` вне диапазона `1..=total_lines` → `InvalidArgument`.
- `containing_symbol` — ближайший предшествующий символ с тем же `path` (из `search.symbols`); `null` — если не найден.
- `method: "regex"` — фиксируется в поле символа; AST-апгрейд — P9.
- `related_errors` — сейчас всегда пуст; в P9 — пересечение с `diagnostics.errors` по `path` и диапазону.

**Errors:** `InvalidArgument` (нет `path`, `line` out-of-range), `NotFound`, `OutsideWorkspace`, `Io`.

**CLI:**

```bash
rtools diagnostics explain src/main.rs 10
rtools diagnostics explain src/main.rs 10 --context-lines 3 --format json
```

**Agent tool:** `diagnostics.explain`.

---

## `diagnostics.health`

**Назначение:** факты о структуре / конфигурации проекта; без субъективной оценки «здоров».

**Permissions:** `FsRead`. **Category:** `Diagnostics`.

**Input:**

| Field | Type | Default |
|---|---|---|
| `path` | string | `"."` |

**Output:**

```json
{
  "config_files": {
    "Cargo.toml": true, "package.json": false, "pyproject.toml": false,
    "setup.py": false, "rustfmt.toml": false, "clippy.toml": false,
    "Makefile": false
  },
  "formats": {
    "tree": ["text","json","csv","ndjson"],
    "fs read": ["text","json"],
    "git changes": ["text","json"],
    "diagnostics health": ["text","json"]
  },
  "structure_ok": true,
  "git": {"is_repo": true, "clean": true, "dirty_files": 0},
  "has_tests": true,
  "has_ci": false,
  "dependencies": {"count": 15, "outdated": "unknown"},
  "last_checks": {"build": null, "test": null, "lint": null}
}
```

**Семантика:**

- `config_files` — присутствие `Cargo.toml`, `package.json`, `pyproject.toml`, `setup.py`, `rustfmt.toml`, `clippy.toml`, `Makefile`.
- `formats` — карта поддерживаемых `--format` на подкоманду (34 записи на момент P8; синхронизируется с `validate_format` вручную). Используется агентом, чтобы заранее понять, какие форматы примет подкоманда.
- `structure_ok` — эвристика: `Cargo.toml + src/`, или `package.json`, или `pyproject.toml`, или `setup.py`.
- `git` — реальное состояние репозитория через `git2` (без `Shell`):
  - `is_repo` — `true`, если `path` является Git-репозиторием (`.git/` в корне или `path` — подкаталог рабочего дерева, обнаруженный вверх по `Repository::discover`);
  - `clean` — `true`, только если репозиторий открыт и `git status` не показывает изменений (staged/unstaged/untracked/conflicted); для не-репозитория и при ошибке чтения — `false` (fail-closed);
  - `dirty_files` — число изменённых/неотслеживаемых путей по `git status` (untracked-файлы считаются, как в `git status --porcelain`); `0` для не-репозитория и при ошибке.
- `has_tests` — есть `tests/` или `test/`, или `*_test.rs` / `*_test.py` в корне.
- `has_ci` — `.github/workflows/`, `.gitlab-ci.yml`, `.circleci/`.
- `dependencies.count` — для Cargo-проекта: сумма записей `[dependencies]` / `[dev-dependencies]` / `[build-dependencies]` / `[workspace.dependencies]` по всем `Cargo.toml` рабочего пространства (обход ограничен: глубина ≤ 3, ≤ 256 каталогов, пропускаются скрытые каталоги и `target`/`node_modules`); если корневого `Cargo.toml` нет — эвристика по не-Cargo манифестам (`package.json`, `pyproject.toml`, `requirements.txt` и т. п.).
- `dependencies.outdated` — всегда `"unknown"` (P9).
- `last_checks` — всегда `null` (задел под артефакты `exec.check`, P9).

**Errors:** `NotFound`, `OutsideWorkspace`, `Io`.

**CLI:**

```bash
rtools diagnostics health
rtools diagnostics health --format json --pretty
```

**Agent tool:** `diagnostics.health`.

---

## См. также

- [`README.md`](./README.md) — индекс всех инструментов.
- [`Code.md`](./Code.md) — `code.lint` (внутри `diagnostics.errors`).
- [`Search.md`](./Search.md) — `search.symbols` (внутри `diagnostics.explain`).
