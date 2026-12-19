# `git.log` — commit history

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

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
