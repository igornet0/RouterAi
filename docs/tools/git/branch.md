# `git.branch` — список веток (legacy, read-only v1.2)

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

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
