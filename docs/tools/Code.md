# `rtools code` — анализ и сравнение кода

| Tool | Permissions | Phase |
|---|---|---|
| `code.diff` | `FsRead` | P2 |
| `code.analyze` | `FsRead` | P8 |
| `code.lint` | `Shell` | P8 |
| `code.format` | `Shell` | P8 |

## `code.diff`

**Назначение:** unified diff между двумя текстовыми файлами внутри workspace.

**Permissions:** `FsRead`. **Category:** `CodeAnalysis`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | — | одна сторона diff'а |
| `base` | `string?` | `null` | другая сторона; можно задать вместо `head` |
| `head` | `string?` | `null` | |
| `unified_context` | `u64` | `3` | строк контекста |
| `max_bytes` | `u64` | `2 MiB` | `0` = без лимита |

**Правила режима:**

- Заданы `base` и `head` → сравниваются эти два файла (`path` игнорируется).
- Задан только один из `base` / `head` → сравнивается с `path`.
- Ни одного → `InvalidArgument`.

**Output:** `{patch: "...", truncated, files: [{path, additions, deletions, status}]}`.

**Семантика:**

- `status ∈ added | modified | deleted`.
- Файлы одинаковы → `patch == ""`, `files == []`.
- `patch` обрезается до `max_bytes`; `truncated == true` в этом случае. `files[].additions/deletions` — точные (усечение только к `patch`).
- `base == ""` (пустой файл) → `status = added`.
- `head == ""` → `status = deleted`.
- Внутри используется `similar::TextDiff::from_lines(..).unified_diff().context_radius(n)`.

**Ограничения P2:**

- Только **file-based** (не git-based). Git-based diff — `git.diff` (P5).
- Не сравнивает директории — сравнивайте пары файлов.
- Бинарные файлы → `InvalidArgument` (через `read_to_string`).

**Errors:** `NotFound`, `OutsideWorkspace`, `InvalidArgument`, `Io`, `Json`.

**CLI:**

```bash
rtools code diff a.txt --base a.txt --head b.txt
rtools code diff a.txt --base a.txt --head b.txt --format json
rtools code diff a.txt --base a.txt --head b.txt --unified-context 5
rtools code diff a.txt --base a.txt --head b.txt --max-bytes 100 --format json
```

**Agent tool:** `code.diff`.

---

## `code.analyze`

**Назначение:** структурный анализ rust / python / js / ts. Для `.rs` — `syn` AST; для остальных — regex MVP.

**Permissions:** `FsRead`. **Category:** `CodeAnalysis`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | корень сканирования |
| `include` | `[glob]` | `["*.rs","*.py","*.js","*.ts","*.tsx"]` | фильтр по файлам |
| `max_files` | u64 | `1000` | `0` = без лимита |
| `with_complexity` | bool | `true` | считать `complexity` |

**Output:**

```json
{
  "files": [{
    "path": "src/main.rs",
    "language": "rust",
    "functions": [{"name": "main", "line": 3, "loc": 10, "complexity": 1}],
    "structs": [{"name": "Foo", "line": 20, "public": false}],
    "imports": [{"path": "std::io", "line": 1}],
    "public_exports": [{"kind": "fn", "name": "run"}]
  }],
  "method": "regex"
}
```

**Семантика:**

- `loc` функции — до следующей функции или до конца файла (эвристика).
- `complexity` — 1 + количество `if`/`for`/`while`/`match`/`switch` внутри интервала; `null` при `with_complexity=false`.
- `public` для structs — `pub struct` (Rust), отсутствие `_` в имени (Python), `export class` (JS/TS).
- `method` — `"ast"` когда хотя бы один `.rs` файл был успешно распарсен (P9a), иначе `"regex"` (не-Rust файлы или parse errors).
- Языки определяются по расширению: `.rs` → rust, `.py` → python, `.js` → javascript, `.ts`/`.tsx` → typescript; прочие игнорируются.

**Errors:** `InvalidArgument` (не каталог), `OutsideWorkspace`, `Io`.

**CLI:**

```bash
rtools code analyze
rtools code analyze src --include '*.rs' --format json --pretty
rtools code analyze --max-files 100 --no-complexity
```

**Agent tool:** `code.analyze`.

---

## `code.lint`

**Назначение:** wrapper над линтерами, нормализует вывод в единый формат.

**Permissions:** `Shell`. **Category:** `CodeAnalysis`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | корень |
| `kind` | string | `"auto"` | `auto | clippy | ruff | eslint` |
| `timeout_seconds` | u64 | `120` | |

**Auto-detect:** `Cargo.toml` → `clippy`; `pyproject.toml`/`ruff.toml` → `ruff`; `package.json` → `eslint`.

**Wrappers:**

- `cargo clippy --message-format=json`
- `ruff check --output-format=json`
- `eslint -f json`

**Output:**

```json
{
  "diagnostics": [
    {"path": "src/main.rs", "line": 10, "column": 5, "severity": "error",
     "code": "clippy::needless_return", "message": "...", "source": "clippy"}
  ],
  "summary": {"errors": 1, "warnings": 2, "infos": 0}
}
```

**Семантика:**

- `severity ∈ error | warning | info`.
- `source` — `clippy` / `ruff` / `eslint` (совпадает с `kind`).
- Внутри — единый раннер `execution::run_command` с `ShellPolicy::with_allowed(["cargo"|"ruff"|"eslint"])` и workspace-confined `cwd`.
- `timeout_seconds == 0` → 120 s.

**Errors:** `InvalidArgument` (нет манифеста / неподдерживаемый `kind`), `PermissionDenied`, `Exec`, `Io`.

**CLI:**

```bash
rtools code lint
rtools code lint --kind clippy
rtools code lint --format json --pretty
rtools code lint --deny-warnings
```

**Exit code:** `1`, если `summary.errors > 0`; с флагом `--deny-warnings` (FEATURE-06, 0.1.8) —
также `1`, если `summary.warnings > 0`; иначе `0`.

**Agent tool:** `code.lint`.

---

## `code.format`

**Назначение:** проверка / применение форматирования.

**Permissions:** `Shell`. **Category:** `CodeAnalysis`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `paths` | `[string]` | `[]` | файлы/каталоги внутри workspace; `[]` = автообнаружение по манифесту |
| `kind` | string | `"auto"` | `auto | rustfmt | rust | ruff | python | prettier | node` |
| `check` | bool | `true` | `false` = записать изменения (`--write`) |
| `timeout_seconds` | u64 | `60` | `0` → 60 |

**Kind aliases:** `rust` = `rustfmt`, `python` = `ruff`, `node` = `prettier`; регистр не важен.

**Auto-detect:** поиск вверх от workspace (или от первого `paths`) до манифеста: `Cargo.toml` → `rustfmt`; `pyproject.toml`/`ruff.toml`/`.ruff.toml` → `ruff`; `package.json` → `prettier`. Если манифест не найден, используется расширение файла (`*.rs` → rustfmt, `*.py` → ruff, `*.js/ts/json/css/html/md` → prettier). Без манифеста и без распознаваемого расширения — `InvalidArgument`.

**Wrappers** (запускаются с `cwd` = корень проекта, найденный по манифесту; пути передаются относительно него):

- `rustfmt --edition 2021 [--check] <files>` — `paths=[]` или каталог → рекурсивный сбор `*.rs` (пропускаются `target/` и скрытые каталоги).
- `ruff format [--check] [<paths> | "."]`
- `prettier [--check] [<paths> | "."]`

**Output:**

```json
{
  "formatted": false,
  "files": [{"path": "src/main.rs", "changed": true}],
  "errors": []
}
```

**Семантика:**

- `formatted` — `true`, только если форматтер завершился с `exit_code == 0`, `!timed_out`, `errors` пуст и в режиме `check` нет файлов, требующих переформатирования; в режиме записи (`check=false`) — если форматтер отработал без ошибок.
- `files[].path` — путь относительно workspace (абсолютные пути rustfmt релятивизируются); `files[].changed = true` означает «файл переформатирован бы / переформатирован».
- `files` заполняется по строкам `Diff in <path>:<line>:` / `Diff in <path> at line <n>:` (rustfmt), `Would reformat: ...` (ruff), `[warn] ...` (prettier).
- `errors` — non-empty при timeout или `exit_code != 0` без распознаваемых диагностик.
- Отсутствие бинаря форматтера в `PATH` → `InvalidArgument` с сообщением `formatter \`<name>\` not found in PATH; ...`.
- `timeout_seconds == 0` → 60 s.

**Errors:** `InvalidArgument` (нет манифеста/распознаваемого типа, неизвестный `kind`, нет `.rs` файлов, форматтер не установлен), `NotFound`/`OutsideWorkspace`/`PermissionDenied` (путь), `Exec`.

**CLI:**

```bash
rtools code format --workspace .                       # auto: проверить весь проект
rtools code format src/lib.rs --kind rust              # проверить один файл
rtools code format src/main.rs --kind rust --write     # отформатировать
rtools code format --kind python --format json         # ruff (весь проект)
```

**Exit code:** `1`, если `!formatted` или ошибка; иначе `0`.

**Agent tool:** `code.format`.

---

## P9 — AST upgrade

- **P9a** (реализовано): `syn` для `code.analyze` и `search.symbols`. `.rs` → AST, остальные расширения остаются на regex. Поле `method` = `"ast"` при наличии успешно распарсенных `.rs` файлов, иначе `"regex"`.
- **P9b** (реализовано): `syn` для `search.references` (Rust-identifier symbols). Полный name resolution не реализован; классификация по синтаксическому контексту (`call`/`use`/`impl`/`other`).
- **Future:** `tree-sitter` для Python / JS / TS — отдельный TZ. Контракт не меняется.

## См. также

- [`README.md`](./README.md) — индекс всех инструментов.
- [`Tree.md`](./Tree.md) — `filesystem.tree` (для контекста, что считается «кодом» в проекте).
