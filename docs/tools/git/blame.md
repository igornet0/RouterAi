# `git.blame` — per-line authorship

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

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
