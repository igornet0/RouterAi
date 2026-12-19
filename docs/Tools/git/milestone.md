# `rtools git milestone` — milestones

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

CRUD milestones репозитория через GitHub REST API (`/repos/{owner}/{repo}/milestones`).
Требует тот же `--repo`/git remote/`github.toml`, что и `git issue` (см.
[Репозиторий](./issue.md#репозиторий)); `--repo` можно указать до или после подкоманды.

### Команды

| Команда | Назначение |
|---|---|
| `rtools git milestone list` | Список milestones (`--state open\|closed\|all`, `--limit`, `--page`; по умолчанию `open`, `--limit 30`, `--limit 0` — все страницы) |
| `rtools git milestone view <N>` | Milestone по номеру (`GET /repos/{o}/{r}/milestones/{N}`) |
| `rtools git milestone create --title T` | Создать milestone (`--state open\|closed`, `--description`, `--due-on ISO8601`) |
| `rtools git milestone edit <N>` | Изменить `--title`, `--state open\|closed`, `--description`, `--due-on` (`--due-on ""` очищает дату) |
| `rtools git milestone delete <N>` | Удалить milestone (`DELETE /repos/{o}/{r}/milestones/{N}`) |

Все команды принимают общие флаги `--json`, `--pretty`, `--no-color`, `--format text\|json`,
`--quiet`, `--workspace`, `--api-url` (`GITHUB_API_URL`), `--repo`.

Валидация (без обращения к сети, exit 2): пустой `--title`; `--state` не из `open|closed`;
`edit` без единого поля (`nothing to edit: pass at least one of --title, --state, --description, --due-on`).

### Текстовый вывод

```text
$ rtools git milestone list --state all
#3  OPEN      v2.0  1/4 issues  due 2026-06-30
#4  CLOSED    v1.0  0/12 issues  no due date
2 milestone(s) in acme/widgets

$ rtools git milestone view 3
#3 OPEN  v2.0
  url:       https://github.com/acme/widgets/milestone/3
  progress:  1 open, 4 closed
  due:       2026-06-30T00:00:00Z
  created:   2026-01-01T00:00:00Z
  updated:   2026-01-02T00:00:00Z
  repository: acme/widgets

── Description ──
Release notes

$ rtools git milestone create --title v2.0
✓ milestone created in acme/widgets: #3 v2.0 (open)

$ rtools git milestone edit 3 --title v2.1
✓ milestone updated in acme/widgets: #3 v2.1 (open)

$ rtools git milestone delete 3
✓ milestone deleted in acme/widgets: #3
```

Пустой список — `No milestones found in acme/widgets.`. Без описания в `view` печатается
`(no description)`.

### JSON-вывод

```json
{
  "repository": "acme/widgets",
  "count": 1,
  "items": [
    {
      "number": 3,
      "title": "v2.0",
      "state": "open",
      "description": "Release notes",
      "due_on": "2026-06-30T00:00:00Z",
      "open_issues": 1,
      "closed_issues": 4,
      "created_at": "2026-01-01T00:00:00Z",
      "updated_at": "2026-01-02T00:00:00Z",
      "url": "https://github.com/acme/widgets/milestone/3"
    }
  ]
}
```

- `milestone list`: `{ "repository", "count", "items": [MilestoneJson...] }` (`MilestoneListJson`);
- `milestone view` / `create` / `edit`: `{ "repository", "milestone": MilestoneJson }` (`MilestoneResultJson`);
- `milestone delete`: `{ "repository", "deleted": "milestone#3" }` (`DeletedJson`);
- `MilestoneJson`: `number`, `title`, `state`, `description?`, `due_on?`, `open_issues`,
  `closed_issues`, `created_at?`, `updated_at?`, `closed_at?`, `url?` (nullable/отсутствующие
  поля API опускаются; `open_issues`/`closed_issues` по умолчанию `0`).

### Ошибки

`409 Conflict` (например, milestone с таким названием уже существует) → exit 2,
`error: GitHub conflict (409): ...`; `401`/`403` Unauthorized, `404` NotFound, `422` Validation,
rate limit (`429`/`403` с исчерпанным лимитом) → `RateLimited`, прочие → `Api` (см.
[Ошибки и exit codes](./issue.md#ошибки-и-exit-codes)).

---
