# `rtools git commit` — создание коммита (`git.commit`, `GitWrite`)

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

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
