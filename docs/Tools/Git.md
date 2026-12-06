# `rtools git` — инструменты работы с git

| Tool | Permissions | Phase |
|---|---|---|
| `git.status` | `FsRead` | P5 |
| `git.diff` | `FsRead` | P5 |
| `git.log` | `FsRead` | P5 |
| `git.blame` | `FsRead` | P5 |
| `git.branch` | `FsRead` | P5 |
| `git.commit` | `GitWrite` | P6 (mutating) |

Все `git.*` работают через `git2` без внешних сабпроцессов. Read-only инструменты объявляют `Permissions::read()`; `git.commit` — единственный mutating-tool, требует `Permissions::git_write()` (`FsRead` + `FsWrite` + `GitWrite`). Все инструменты используют `WorkspaceSecurity::resolve_existing` и `ensure_repo_in_workspace` — `.git` должен находиться внутри workspace, иначе `OutsideWorkspace`.

## `git.status`

**Permissions:** `FsRead`. **Category:** `Git`.

**Input:** `path="."`.

**Output:**

```json
{
  "branch": "main",
  "ahead": 2,
  "behind": 0,
  "clean": false,
  "staged": [{"path": "src/main.rs", "status": "modified"}],
  "unstaged": [{"path": "Cargo.toml", "status": "modified"}],
  "untracked": [{"path": "NEW.md", "status": "added"}]
}
```

**Семантика:**

- `branch`, `ahead`, `behind` — `null`, если HEAD detached или upstream не настроен.
- `clean == staged.is_empty() && unstaged.is_empty() && untracked.is_empty()`.
- Статусы: `added | modified | deleted | renamed`.
- `.gitignore`ed файлы не попадают в `untracked`.

**Errors:** `NotARepository`, `OutsideWorkspace`, `NotADirectory`, `Io`, `Git`.

**CLI:**

```bash
rtools git status
rtools git status --format json
```

**Agent tool:** `git.status`.

---

## `git.diff`

**Permissions:** `FsRead`. **Category:** `Git`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | |
| `staged` | bool | `false` | `true` — diff против индекса |
| `base` | `string?` | `null` | ref; сравнение с `head` или workdir |
| `head` | `string?` | `null` | ref (только при `base`) |
| `file` | `string?` | `null` | pathspec |
| `max_bytes` | u64 | `2 MiB` | `0` = без лимита |

**Output:** `{patch, truncated, files: [{path, additions, deletions, status}]}`, `status ∈ A|M|D|R|C|?`.

**Семантика:**

- Без `base`: `staged=false` → `HEAD↔workdir+index`; `staged=true` → `HEAD↔index`.
- С `base`: `base↔workdir+index` или `base↔head` (если задан `head`).
- `patch` обрезается по `max_bytes` (граница UTF-8 проверяется); `truncated=true`.
- `file` — единственный pathspec-фильтр (glob не поддерживается).

**Errors:** `NotARepository`, `OutsideWorkspace`, `InvalidArgument` (bad ref), `Git`.

**CLI:**

```bash
rtools git diff
rtools git diff --staged
rtools git diff --base main --head feature
rtools git diff --file src/main.rs --format json
```

**Agent tool:** `git.diff`.

---

## `git.log`

**Permissions:** `FsRead`. **Category:** `Git`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | |
| `limit` | u64 | `50` | `0` = без лимита |
| `since` | `i64?` | `null` | epoch seconds |
| `until` | `i64?` | `null` | epoch seconds |
| `author` | `string?` | `null` | case-insensitive substring по name/email |
| `message_pattern` | `string?` | `null` | regex по сообщению |

**Output:** `{commits: [{hash, author, email, timestamp, message, parents}], count}`.

**Семантика:**

- Порядок — `TOPOLOGICAL | TIME` (сначала новые).
- Пустая repo без коммитов → `commits=[], count=0`.
- `message_pattern` — Rust `regex`; невалидный regex → `InvalidArgument`.

**Errors:** `NotARepository`, `OutsideWorkspace`, `InvalidArgument`, `Git`.

**CLI:**

```bash
rtools git log --limit 10
rtools git log --since 1700000000 --until 1800000000
rtools git log --author alice --message-pattern 'fix.*bug'
```

**Agent tool:** `git.log`.

---

## `git.blame`

**Permissions:** `FsRead`. **Category:** `Git`.

**Input:** `path` (файл, обязательно), `start_line: u64?`, `end_line: u64?` (1-based, inclusive).

**Output:** `{lines: [{line, content, hash, author, email, timestamp}]}`.

**Семантика:**

- Без `start_line`/`end_line` — весь файл.
- `start > end` или обе за границей файла → пустой `lines` (не ошибка).
- `content` — содержимое строки из текущего файла (не blame-снимок).
- Файл должен быть внутри repo; path вне repo → `InvalidArgument`.

**Errors:** `NotARepository`, `NotAFile`, `OutsideWorkspace`, `InvalidArgument`, `Io`, `Git`.

**CLI:**

```bash
rtools git blame src/main.rs
rtools git blame src/main.rs --start-line 10 --end-line 20 --format json
```

**Agent tool:** `git.blame`.

---

## `git.branch`

**Permissions:** `FsRead`. **Category:** `Git`.

**Input:** `path="."`, `name: string?` (фильтр по имени).

**Output:** `{current, branches: [{name, current, ahead, behind, is_remote}]}`.

**Семантика:**

- Local + remote branches.
- `ahead`/`behind` — против upstream (для local); `null`, если upstream не настроен.
- `name` фильтрует обе группы.
- Только read-only; создание/удаление/переключение — вне scope.

**Errors:** `NotARepository`, `OutsideWorkspace`, `Git`.

**CLI:**

```bash
rtools git branch
rtools git branch --name main --format json
```

**Agent tool:** `git.branch`.

---

## `git.changes`

**Permissions:** `FsRead`. **Category:** `Git`.

**Назначение:** агрегированный отчёт об изменениях (staged + unstaged) для генерации commit-сообщения.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | корень repo |
| `max_bytes` | u64 | `2 MiB` | бюджет на patch (staged и unstaged считаются независимо) |
| `summary_only` | bool | `false` | пропустить тела патчей, оставить только список файлов |

**Семантика:**

- Собирает staged и unstaged изменения в одном отчёте.
- `max_bytes` применяется к каждому патчу отдельно — общий размер ответа может быть до `2 × max_bytes`.
- `summary_only=true` — только список файлов, без тел патчей.

**CLI:**

```bash
rtools git changes
rtools git changes --summary-only
rtools git changes --max-bytes 500000 --format json
```

**Agent tool:** `git.changes`.

---

## `git.commit` — **mutating, требует `GitWrite`**

**Permissions:** `FsRead` + `FsWrite` + `GitWrite` (см. §7.4 TZ). **Category:** `Git`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | корень repo |
| `message` | string | — (required) | не пустой после `trim()` |
| `files` | `[string]` | `[]` | должны быть staged; `[]` = весь index |
| `dry_run` | bool | `false` | превью без коммита |

**Output:** `{hash?: string, message, files_committed: [string], timestamp, dry_run}`.

**Семантика:**

- `files` должны быть в индексе; иначе `InvalidArgument("file not staged")`.
- `files=[]` — коммитим весь индекс; `files_committed` = список изменённых путей из `diff_tree_to_index`.
- `dry_run=true` — возвращает `hash=null` и `files_committed` без мутации repo.
- `user.name`/`user.email` должны быть в git config; иначе `InvalidArgument`.
- Единственный mutating `git.*`. Требует `Permissions::git_write()`; в `ToolRegistry::execute` проверяется `is_superset_of`.

**Errors:** `NotARepository`, `OutsideWorkspace`, `InvalidArgument` (пустое `message`, unstaged file, no user config), `Git`.

**CLI:**

```bash
rtools git commit --message 'chore: cleanup'
rtools git commit --message 'feat: x' --files src/lib.rs src/main.rs
rtools git commit --message 'wip' --dry-run --format json
```

**Agent tool:** `git.commit`.

---

## См. также

- [`README.md`](./README.md) — индекс всех инструментов.
- [`Code.md`](./Code.md) — `code.diff` (file-based unified diff, без git).
