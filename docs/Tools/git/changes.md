# `git.changes` — агрегированный отчёт об изменениях

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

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
