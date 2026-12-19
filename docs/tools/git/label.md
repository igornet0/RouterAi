# `rtools git label` — labels

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

CRUD labels репозитория через GitHub REST API (`/repos/{owner}/{repo}/labels`).
Имя label в пути URL-кодируется (например, `good first issue` → `good%20first%20issue`).
Порядок определения репозитория и общие флаги — как у `git issue`/`git milestone`.

### Команды

| Команда | Назначение |
|---|---|
| `rtools git label list` | Список labels (`--limit`, `--page`; по умолчанию `--limit 0` — все страницы) |
| `rtools git label view <NAME>` | Label по имени (`GET /repos/{o}/{r}/labels/{name}`) |
| `rtools git label create --name N --color C` | Создать label (`--color` — 6 hex-цифр, `#` опционален; `--description`) |
| `rtools git label edit <NAME>` | Изменить `--name-new` (переименовать), `--color`, `--description` |
| `rtools git label delete <NAME>` | Удалить label (`DELETE /repos/{o}/{r}/labels/{name}`) |

Валидация (exit 2, без сети): пустое `--name`; цвет не из 6 hex-цифр
(`invalid label color "..."; expected 6-digit hex like FF0000`); `edit` без
полей (`nothing to edit: pass at least one of --name, --color, --description`).

### Текстовый вывод

```text
$ rtools git label list
  bug    #d73a4a  Something is broken
  docs   #0075ca
2 label(s) in acme/widgets

$ rtools git label view bug
bug  #d73a4a
  repository: acme/widgets
  description: Something is broken

$ rtools git label create --name triage --color '#FF0000' --description "Needs triage"
✓ label created in acme/widgets: triage #FF0000

$ rtools git label edit triage --name-new triage-needed --color CC0000
✓ label updated in acme/widgets: triage-needed #CC0000

$ rtools git label delete triage-needed
✓ label deleted in acme/widgets: triage-needed
```

Пустой список — `No labels in acme/widgets.`. В API цвет уходит без ведущего `#`
(`FF0000`), имена в `list` выравниваются по ширине максимального.

### JSON-вывод

- `label list`: `{ "repository", "count", "items": [LabelJson...] }` (`LabelListJson`);
- `label view` / `create` / `edit`: `{ "repository", "label": LabelJson }` (`LabelResultJson`);
- `label delete`: `{ "repository", "deleted": "label:bug" }` (`DeletedJson`);
- `LabelJson`: `{ "name", "color?", "description?" }`.

```json
{
  "repository": "acme/widgets",
  "label": { "name": "bug", "color": "d73a4a", "description": "Something is broken" }
}
```

### Ошибки

Те же, что у `git milestone` и `git issue`: `401`/`403`, `404` (label не найден → exit 2),
`409 Conflict` → exit 2, `422 Validation`, rate limit → `RateLimited`, прочее → `Api`.

---
