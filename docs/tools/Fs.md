# `rtools fs` — filesystem tools

Пять инструментов для работы с файловой системой проекта. Все — с workspace-confinement; все публикуют `ToolCategory::Filesystem`.

| Tool | Permissions | Phase |
|---|---|---|
| `fs.read` | `FsRead` | P1 |
| `fs.list` | `FsRead` | P1 |
| `fs.write` | `FsWrite` | P2 |
| `fs.patch` | `FsWrite` | P2 |
| `fs.delete` | `FsWrite` | P2 |

## `fs.read`

**Назначение:** читать файл внутри workspace (целиком / по byte range / по line range).

**Permissions:** `FsRead`. **Category:** `Filesystem`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | — | относительный путь |
| `start_line` | `u64?` | `null` | 1-based, включительно |
| `end_line` | `u64?` | `null` | 1-based, включительно |
| `offset` | `u64` | `0` | байты |
| `limit` | `u64` | `0` | байты; `0` = без лимита |
| `encoding` | `utf-8` \| `utf-16le` \| `utf-16be` | `utf-8` | UTF-16 BOM отклоняется (`InvalidArgument`) в текущей версии |
| `max_bytes` | `u64` | `2 MiB` | защита от больших файлов; больше — `TooLarge` |

**Output:** `{path, content, size, encoding, start_line, end_line, total_lines, bytes_read, truncated}`.

**Семантика:**

- Если задан `start_line` или `end_line` — byte-поля (`offset`/`limit`) игнорируются.
- `start_line > end_line` → `InvalidArgument`.
- `start_line > total_lines` → пустой `content`, `truncated=false`.
- UTF-8 BOM не обрезается от первой строки; UTF-16 BOM → `InvalidArgument`.
- Файл читается один раз; `size = metadata.len()`.
- `max_bytes` проверяется **до** чтения.

**Errors:** `NotFound`, `NotAFile`, `TooLarge`, `OutsideWorkspace`, `PermissionDenied`, `InvalidArgument`, `Io`, `Utf8`.

**CLI:**

```bash
rtools fs read src/main.rs
rtools fs read src/main.rs --start-line 10 --end-line 20
rtools fs read Cargo.toml --offset 0 --limit 100
rtools fs read src/main.rs --max-bytes 4M
rtools fs read src/main.rs --format json --pretty
```

**Agent tool:** `fs.read` — тот же контракт (`additionalProperties: false`).

---

## `fs.list`

**Назначение:** список файлов и директорий.

**Permissions:** `FsRead`. **Category:** `Filesystem`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | корень листинга |
| `recursive` | bool | `false` | |
| `max_depth` | `u64?` | `null` | только при `recursive=true` |
| `include` | `[glob]` | `[]` | применяется только к файлам |
| `exclude` | `[regex]` | `[]` (+ дефолтные) | `-I/--exclude`; см. [Семантика `-I/--exclude`](./Search.md#семантика--i--exclude) |
| `max_entries` | `u64` | `10000` | `0` = без лимита |
| `include_hidden` | bool | `false` | |
| `respect_gitignore` | bool | `true` | |
| `with_metadata` | bool | `false` | заполнить `size` / `mtime_ms` |

**Output:** `{entries: [{path, type: file|dir|symlink, size, mtime_ms?, is_symlink}], count, truncated, path}`.

**Семантика:**

- Использует `FileFilters` (общий с `filesystem.tree`).
- Сортировка по `(lowercase(name), name)` — детерминированная.
- `count == entries.len()`.
- `truncated == (max_entries > 0 && count >= max_entries)`.
- Дефолтные `exclude` — `^(?:\.git|target|node_modules)$`; сбрасываются `--no-default-excludes`. Пользовательские `-I/--exclude` добавляются к ним и работают по тому же контракту, что и в `search text`/`tree` (выражение как есть, `/` на всех ОС, кандидаты: полный путь, префиксы каталогов с `/`, компоненты; см. [Семантика `-I/--exclude`](./Search.md#семантика--i--exclude)). Регистрозависимо по умолчанию (`(?i)` включает); пустой regex ничего не исключает; невалидный regex — exit 1.
- `with_metadata=false` → `size = 0`, `mtime_ms = null`.

**Errors:** `NotFound`, `NotADirectory`, `OutsideWorkspace`, `InvalidArgument`, `Io`.

**CLI:**

```bash
rtools fs list
rtools fs list src --recursive --max-depth 2
rtools fs list . --include '*.rs' --format json
rtools fs list . -I 'target|node_modules' --hidden
rtools fs list . --recursive -I 'target/'
rtools fs list . --recursive -I 'target/|node_modules/'
# Windows PowerShell:
rtools fs list . --recursive -I 'target/|node_modules/'
rtools fs list . --with-metadata --format json
```

**Agent tool:** `fs.list`.

---

## `fs.write`

**Назначение:** создать / перезаписать / дописать файл внутри workspace.

**Permissions:** `FsWrite`. **Category:** `Filesystem`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | — | относительный |
| `content` | string | — | |
| `mode` | `create` \| `overwrite` \| `append` | `create` | `create` падает, если файл существует |
| `create_dirs` | bool | `false` | создать родительские каталоги |

**Output:** `{path, bytes_written, created, mode}`.

**Семантика:**

- **Атомарная запись:** `<path>.tmp.<pid>` + `rename` (для `create` / `overwrite`).
- `append` пишет напрямую (не атомарно).
- `create_dirs=true` создаёт только внутри workspace; `..` и абсолютные пути отклоняются **до** записи.
- `create` + существующий файл → `InvalidArgument("file exists")`.
- `created == !existed_before`.

**Errors:** `OutsideWorkspace`, `NotAFile`, `PermissionDenied`, `InvalidArgument`, `Io`.

**CLI:**

```bash
rtools fs write a.txt --content "hello"
rtools fs write a.txt --content "new" --mode overwrite
rtools fs write a.txt --content "line\n" --mode append
rtools fs write sub/deep/a.txt --content "x" --create-dirs
```

**Agent tool:** `fs.write`.

---

## `fs.patch`

**Назначение:** точечное редактирование существующего файла.

**Permissions:** `FsWrite`. **Category:** `Filesystem`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | — | |
| `mode` | `replace` \| `line_range` \| `insert` \| `delete` | `replace` | |
| `old_string` | `string?` | `null` | для `replace` |
| `new_string` | `string?` | `null` | для `replace` |
| `replace_all` | bool | `false` | для `replace` |
| `start_line` | `u64?` | `null` | для `line_range` / `delete`, 1-based |
| `end_line` | `u64?` | `null` | для `line_range` / `delete`, 1-based |
| `new_content` | `string?` | `null` | для `line_range` / `insert` |
| `anchor` | `string?` | `null` | для `insert` |
| `line` | `u64?` | `null` | для `insert`, 1-based |
| `position` | `before` \| `after` | `before` | для `insert` |
| `expected_content` | `string?` | `null` | sanity-check всего файла до изменения |

**Output:** `{path, mode, replacements?, bytes_before, bytes_after, changed_lines}`.

**Семантика:**

- `expected_content` (если задан) — файл читается первым; если не совпадает → `InvalidArgument` (файл не изменяется).
- `replace` без `replace_all`:
  - 0 совпадений → `InvalidArgument`;
  - >1 → `InvalidArgument` с подсчётом совпадений.
- `replace_all=true` заменяет все.
- `line_range` заменяет `start_line..=end_line` на `new_content`.
- `insert` — по `anchor` (одно совпадение) или по `line` + `position`.
- `delete` удаляет `start_line..=end_line`.
- Запись атомарная через temp+rename.
- `changed_lines` — число изменённых строк (приблизительно, для `replace` — разность).

**Errors:** `NotFound`, `NotAFile`, `OutsideWorkspace`, `PermissionDenied`, `InvalidArgument`, `Io`.

**CLI:**

```bash
rtools fs patch a.txt --old-string "foo" --new-string "bar"
rtools fs patch a.txt --old-string "x" --new-string "y" --replace-all
rtools fs patch a.txt --mode line-range --start-line 2 --end-line 3 --new-content "X"
rtools fs patch a.txt --mode insert --anchor "B" --position before --new-content "X"
rtools fs patch a.txt --mode insert --line 1 --position after --new-content "X"
rtools fs patch a.txt --mode delete --start-line 2 --end-line 2
rtools fs patch a.txt --old-string "hello" --new-string "bye" --expected-content "hello"
```

**Agent tool:** `fs.patch`.

---

## `fs.delete`

**Назначение:** удалить файл / пустой каталог / дерево (с preview).

**Permissions:** `FsWrite`. **Category:** `Filesystem`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | — | |
| `recursive` | bool | `false` | непустой каталог без `recursive` → `InvalidArgument` |
| `missing_ok` | bool | `false` | отсутствующий путь — не ошибка |
| `preview` | bool | `false` | вернуть список удаляемого, не удаляя |

**Output:** `{path, deleted, kind: file|dir|symlink, preview?: {files: [...], total_bytes, total_entries}}`.

**Семантика:**

- Симлинк удаляется, цель не трогается (`kind=symlink`).
- `path` в корне workspace (`"."`, `".."`, пустой) → `InvalidArgument`.
- `preview=true` — возвращает `preview` с `files` / `total_bytes` / `total_entries`, ничего не удаляя.
- `missing_ok=true` + отсутствующий путь → `{deleted: false, kind: file}` (без ошибки).

**Errors:** `NotFound`, `OutsideWorkspace`, `PermissionDenied`, `InvalidArgument`, `Io`.

**CLI:**

```bash
rtools fs delete a.txt
rtools fs delete sub --recursive
rtools fs delete a.txt --preview --format json
rtools fs delete missing.txt --missing-ok
```

**Agent tool:** `fs.delete`.

---

## `rtools fs search` (CLI, FEATURE-02, deprecated)

`rtools fs search <PATTERN>` — **устаревший алиас** `rtools search text <PATTERN>`
(`SearchCmd::Text`): принимает те же флаги (`--workspace`, `--include`, `-I/--exclude`,
`--max-results`, `--context-before`, `--context-after`, `--format text|json`, `--pretty`,
`--quiet`) и даёт тот же вывод. В stderr печатается
`warning: `rtools fs search` is deprecated; use `rtools search text`` (подавляется
`--quiet`). Agent tool для него нет. См. [`Search.md`](./Search.md).

## Exit codes

Те же, что для всех `rtools`-инструментов: `0` успех, `1` runtime, `2` usage. `fs.read` с UTF-16 BOM — `1` (runtime); `fs.read` без `path` — `2` (usage, clap).

## См. также

- [`README.md`](./README.md) — индекс всех инструментов.
- [`Tree.md`](./Tree.md) — `filesystem.tree` (тот же `FileFilters`, что и `fs.list`).
