# `git.status` — working-tree status

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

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
