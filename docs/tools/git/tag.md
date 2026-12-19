# `rtools git tag` — теги (lightweight и annotated)

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

Управление тегами репозитория через GitHub Git Data API
(`/repos/{o}/{r}/git/refs`, `/git/tags`, `/git/commits`). Реализован слоем
`rtools::github::tags` (`TagService` + модули `types`, `operations`); CLI
(`crates/rtools/src/cli/tag.rs`) только разбирает аргументы. Используется тот же
`GitHubClient`, что и остальные GitHub-команды, поэтому пагинация, rate limit,
маппинг ошибок (401/403/404/409/422) и порядок определения репозитория
(`--repo` подкоманды > глобальный `--repo` > git remote > `github.repository`) —
общие (см. [Репозиторий](./issue.md#репозиторий)).

### Команды

| Команда | Назначение |
|---|---|
| `rtools git tag list` | Список тегов (`--limit`, по умолчанию 30, `0` — все страницы). Для каждого тега: имя, вид (`annotated`/`lightweight`), commit SHA (peeled для annotated), дата, тема целевого коммита |
| `rtools git tag view <NAME>` | Один тег (`GET /git/ref/tags/{name}` + при необходимости `GET /git/tags/{sha}` и `GET /git/commits/{sha}`): вид, commit SHA, SHA tag-объекта, сообщение, tagger (имя/email), дата, тема и автор коммита, URL |
| `rtools git tag create <NAME>` | Создать тег в ветке/теге/SHA (`--ref`, по умолчанию `main`; `--message` — annotated). Сначала проверяет существование тега, затем резолвит цель (ветка `heads` → тег `tags` → commit SHA; `refs/heads/...`, `refs/tags/...` тоже принимаются) |
| `rtools git tag delete <NAME>` | Удалить тег (`DELETE /git/refs/tags/{name}`); требует явного подтверждения (`--yes` в не-TTY) |

Все подкоманды принимают общие флаги `--json`, `--pretty`, `--no-color`,
`--format text|json`, `--quiet`, `--workspace`, `--api-url` (`GITHUB_API_URL`),
`--repo`. `--format csv|ndjson` не поддерживается (exit 2).

### Lightweight vs annotated

- **lightweight** (`tag create v2.5.0 --ref main` без `--message`) — только
  `POST /git/refs` с `{ "ref": "refs/tags/v2.5.0", "sha": "<commit>" }`; tag-объект
  не создаётся.
- **annotated** (`tag create v2.5.0 --ref main --message "Release v2.5.0"`) —
  `POST /git/tags` с `{ "tag", "message", "object": "<commit>", "type": "commit" }`,
  затем `POST /git/refs`, указывающий на SHA созданного tag-объекта. При чтении
  annotated-тег «чистится» (peel) до целевого коммита через `GET /git/tags/{sha}`.

Существующий тег отклоняется до любых записей: `409 Conflict` → exit 2
(`tag "v2.5.0" already exists ... (nothing was created)`). Отсутствующая цель
(`--ref no-such-branch`) → `NotFound` → exit 2. После создания тег перечитывается,
поэтому ответ (текст и JSON) отражает фактическое состояние на GitHub.

### Текстовый вывод

```text
$ rtools git tag list
Tags in acme/widgets (2 tag(s))
  v2.5.0  ANNOTATED    bbbbbbbbbbbb  2026-05-01  Release v2.5.0
  v2.4.0  LIGHTWEIGHT  aaaaaaaaaaaa  2026-04-01  Release v2.4.0

$ rtools git tag view v2.5.0
Tag v2.5.0 in acme/widgets  ANNOTATED  refs/tags/v2.5.0
  commit:        <full commit sha>
  tag object:    <tag object sha>
  message:       Release v2.5.0
  tagger:        Alice <alice@example.com>
  created:       2026-05-01T10:00:00Z
  commit subject: Release v2.5.0
  commit author: Bob
  url:           https://github.com/acme/widgets/releases/tag/v2.5.0

$ rtools git tag create v2.5.0 --ref main --message "Release v2.5.0"
✓ created annotated tag v2.5.0 in acme/widgets
  created annotated tag v2.5.0 at refs/heads/main

$ rtools git tag delete v2.5.0 --yes
✓ deleted lightweight tag v2.5.0 in acme/widgets
  deleted tag v2.5.0
```

Пустой список — `No tags found in acme/widgets.`. В `tag list` строки содержат
бейдж `ANNOTATED` (цветной) или `LIGHTWEIGHT` (тусклый).

### JSON-вывод

- `tag list`: `{ "repository", "count", "items": [TagJson...] }` (`TagListJson`);
- `tag view`: `{ "repository", "tag": TagJson }` (`TagViewJson`);
- `tag create` / `tag delete`: `{ "repository", "action": "create"|"delete", "ok": true, "tag": TagJson, "message"? }` (`TagActionJson`);
- `TagJson`: `name`, `ref`, `kind` (`lightweight`|`annotated`), `commit_sha`, `tag_sha?`,
  `message?`, `tagger_name?`, `tagger_email?`, `created_at?`, `commit_subject?`,
  `commit_author?`, `url?`.

```json
{
  "repository": "acme/widgets",
  "tag": {
    "name": "v2.5.0",
    "ref": "refs/tags/v2.5.0",
    "kind": "annotated",
    "commit_sha": "2222222222222222222222222222222222222222",
    "tag_sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "message": "Release v2.5.0",
    "tagger_name": "Alice",
    "tagger_email": "alice@example.com",
    "created_at": "2026-05-01T10:00:00Z",
    "commit_subject": "Release v2.5.0",
    "commit_author": "Bob",
    "url": "https://github.com/acme/widgets/releases/tag/v2.5.0"
  }
}
```

### Безопасность и ошибки

- `tag delete` требует подтверждения: в TTY — ввод `yes`, в не-TTY без `--yes` —
  exit 2 (`requires explicit confirmation ... --yes ... (nothing was changed)`), DELETE
  не отправляется. Отсутствующий тег → `NotFound` (exit 2) до вопроса и без DELETE.
- Валидация имени тега (exit 2, без сети): пустое имя, пробелы/управляющие символы,
  запрещённые git символы (`~ ^ : ? * [ \`), `..`, `@{`, `//`, ведущая/завершающая
  `/` или `.`, `/.`, суффикс `.lock`, одиночный `@`.
- Удаление annotated-тега удаляет ref; сам tag-объект остаётся до сборки мусора GitHub.

---
