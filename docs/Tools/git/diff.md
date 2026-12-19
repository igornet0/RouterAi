# `git.diff` — unified diff

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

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
