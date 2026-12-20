# `rtools git issue` — GitHub Issues

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

CLI-набор для работы с GitHub Issues через REST API (по умолчанию `https://api.github.com`).
Реализован отдельным слоем `rtools::github` (`GitHubClient`, `RepositoryResolver`,
`IssueService`, `CommentService`, `OutputFormatter`); CLI-обработчики только разбирают
аргументы и маршрутизируют вызовы. Для GitHub Issues не требуется локальный git-репозиторий —
достаточно `--repo owner/repo` или remote GitHub в текущем workspace.

### Команды

| Команда | Назначение |
|---|---|
| `rtools git issue list` | Список issues (фильтры `--state`, `--author`, `--assignee`, `--label`, `--milestone` (название, номер, `*` или `none`), `--creator`, `--mentioned`, `--sort created\|updated\|comments`, `--direction asc\|desc`, `--limit`, `--page`) |
| `rtools git issue view <N>` | Детали issue + комментарии + ссылка (флаг `--limit` — макс. комментариев) |
| `rtools git issue create` | Создать issue (`--title`, `--body`, `--body-file`, `--labels`, `--assignees`, `--milestone` (название или номер)); без `--title` — интерактивный wizard в TTY (см. ниже); `--interactive` добавляет запросы недостающих полей |
| `rtools git issue edit <N>` | Изменить `--title`, `--body`, `--body-file`, `--state open\|closed`, `--state-reason completed\|not_planned`, `--labels` (полная замена), `--add-label` / `--remove-label` (аддитивно; взаимно исключают `--labels`), `--assignees`, `--milestone` (название, номер или `none` — очистить), `--interactive` (выбор labels/assignees/milestone в TTY) |
| `rtools git issue close <N>` | Закрыть issue (`--reason completed\|not_planned`) |
| `rtools git issue reopen <N>` | Переоткрыть issue |
| `rtools git issue search <QUERY...>` | Поиск через `/search/issues` в рамках repo (`--type issue\|pr`, `--state`, `--reason completed\|not_planned`) |
| `rtools git issue comment <N>` | Добавить комментарий (`--message`, `--file` (путь относительно `--workspace`) или stdin; Markdown сохраняется) |
| `rtools git issue comments <N>` | Список комментариев (`--limit`, `--page`) |
| `rtools git issue label <N> --label L...` | Добавить labels (повторяемый флаг или через запятую) |
| `rtools git issue unlabel <N> --label L...` | Удалить labels |
| `rtools git issue assign <N> --assignee LOGIN...` | Назначить исполнителей |
| `rtools git issue unassign <N> --assignee LOGIN...` | Снять исполнителей |
| `rtools git issue labels` | Список labels репозитория (с описанием/цветом) |

### Общие флаги (`git issue`)

| Флаг | Описание |
|---|---|
| `--repo OWNER/REPO` | Явный репозиторий; приоритет выше git remote и `github.repository` из конфига. Можно указать до имени подкоманды (`rtools git --repo owner/repo issue list`) или после него (`rtools git issue list --repo owner/repo`); при обоих флагах побеждает флаг подкоманды. `--repo` не действует на локальные `git status/diff/log/...` |
| `--api-url URL` (env `GITHUB_API_URL`) | Переопределить базовый URL REST API (например, GitHub Enterprise) |
| `--json` | Вывод в JSON (синоним `--format json`); поддерживается `--pretty` |
| `--format text\|json` | Формат вывода; `csv`/`ndjson` не поддерживаются (exit 2) |
| `--no-color` | Отключить ANSI-цвета в текстовом выводе |
| `--quiet` | Подавить диагностику в stderr |
| `--workspace PATH` | Workspace для поиска git remote (по умолчанию `.`) |

Цвета включаются только при TTY и отключаются при `NO_COLOR=1` или `--no-color`.

Пагинация (`list`, `search`, `comments`, а также `label list` и `milestone list`):

- без `--page`: `--limit N` (N > 0) возвращает не более N элементов; `--limit 0` загружает
  все страницы через `Link: rel="next"` (`per_page=100`);
- с `--page N`: запрашивается ровно одна страница (`page=N`, `per_page` = `--limit`, но не
  больше 100; при `--limit 0` — `per_page=100`). `--limit N` (N > 0) обрезает результат до
  N элементов; `--page N --limit 0` возвращает **всю запрошенную страницу** (не пустой
  список). Невалидный `Link`-заголовок или `Link` на посторонний хост (не `api_base` и не
  `uploads.github.com`) игнорируется — пагинация просто останавливается.

### Интерактивное создание и редактирование issue

- **Неинтерактивно** (`--title` задан у `create`, либо хотя бы один флаг редактирования у
  `edit`): `--title`, `--body`, `--body-file` (путь относительно `--workspace`, вне workspace отклоняется), `--labels`, `--assignees`, `--milestone`
  передаются флагами. `create --interactive` или `create` без `--title` в TTY запускают
  wizard: Title → Description → Labels → Assignees → Milestone → подтверждение. Уже заданные
  флагами поля не запрашиваются.
- **Wizard создания** (`create` без `--title` в TTY): последовательные шаги
  `Title:` (обязателен, пустой ввод — повтор), `Description` (многострочный ввод: завершается
  строкой `.`; пустая первая строка пропускает описание), затем меню:
  - `Labels:` — multi-select по списку labels репозитория (`GET /repos/{o}/{r}/labels`,
    строки вида `[x] bug  (description)`); пустой ввод — пропустить;
  - `Assignees (logins):` — multi-select по assignable-пользователям репозитория
    (`GET /repos/{o}/{r}/assignees`); пустой ввод — пропустить;
  - `Milestone:` — single-select по milestones репозитория (включая закрытые); пустой ввод —
    не менять/пропустить, `none` — без milestone.
  В конце `Confirm creation? [Y/n]`: пустой ответ/`y`/`yes` — создание, `n`/`no`/EOF — отмена
  (`Issue creation cancelled.`, exit 0 без изменений на сервере), прочий ввод — повторный
  вопрос. Если список options не удалось загрузить (сеть/права), меню пустое — шаг можно
  пропустить, а значения всё ещё можно передать флагами.
- **Меню multi-select (Labels / Assignees)**:
  - нумерация `1`, `2`, ... по видимым сейчас пунктам; `N` или `1,3` переключает выбранные
    пункты, `-N` снимает выбор, `!N`/`+N` добавляет; `all` выбирает все видимые, `none`
    очищает выбор; пустой ввод завершает шаг и возвращает текущий выбор;
  - поиск/фильтр в длинных списках: ввод текста (не число) фильтрует список по подстроке
    (без учёта регистра) в имени или описании; `?text` форсирует фильтр, пустой ввод при
    пустом результате сбрасывает фильтр; если текст совпал ровно с одним пунктом, он
    переключается; фильтр сохраняется после переключений;
  - в `edit` меню открывается с уже проставленными labels/assignees; снятие отметки (`-N`
    или повторный ввод номера) удаляет label с issue.
- **Wizard редактирования** (`edit <N>` без флагов редактирования или с `--interactive` в TTY):
  для каждого из Labels/Assignees/Milestone, не заданного флагами явно, открывается
  соответствующее меню с текущими значениями issue (labels/assignees предвыбраны, текущий
  milestone отмечен `[x]`; пустой ввод оставляет как есть, `none` очищает milestone).
  Изменённый набор labels превращается в аддитивный diff (`--add-label`/`--remove-label`)
  и отправляется одним `PATCH`. Отмена (EOF) — `Issue edit cancelled.`, exit 0.
  Подтверждение для `edit` не запрашивается. В не-TTY `edit <N>` без флагов завершается
  ошибкой «nothing to edit» (exit 2).
- **Нет TTY stdin** без `--title` у `create` — ошибка использования (exit 2):
  `missing --title for non-interactive input; pass --title (and --body/--body-file)`;
  `create --interactive` без TTY — exit 2, `edit --interactive` без TTY ведёт себя как
  обычный (неинтерактивный) `edit`.

### Аддитивные и замещающие labels (`issue edit`)

- `--labels a,b` — **полная замена** набора labels issue.
- `--add-label a --remove-label b` — **аддитивно**: rtools читает текущие labels issue,
  вычисляет итоговый набор (без учёта регистра, с дедупликацией) и отправляет один `PATCH`
  с итоговым `labels`; не перечисленные явно labels сохраняются.
- Смешивать `--labels` с `--add-label`/`--remove-label` нельзя — ошибка использования
  (exit 2), запросы к API не выполняются:
  `--labels cannot be combined with --add-label/--remove-label; use either the replace form (--labels) or the additive form`.

### `issue search`: `--type` и `--reason`

Поиск всегда идёт через GitHub Search API (`GET /search/issues`). В запрос `q`
автоматически добавляются `repo:{owner}/{repo}` и `is:issue` (или `is:pr` при
`--type pr`), а также `state:{state}` и `reason:{reason}` (если `--reason` задан; имеет
смысл для закрытых issues/PR). При `--type pr` результаты — pull requests, пришедшие из
Search API, в JSON с `is_pull_request: true`.

### Формат вывода комментариев

`rtools git issue comments <N>` (и блок комментариев в `issue view`) печатает заголовок и
нумерованные блоки; тело комментария (Markdown) выводится как есть, без отступов и
обрезки:

```text
Issue #15 — Comments
[1] @igornet0
2026-12-19T10:30:00Z
Fixed network discovery.
https://github.com/owner/repo/issues/15#issuecomment-1
--------------------------------
[2] @developer
2026-12-19T11:45:00Z
Line one
Line two
--------------------------------
```

Если комментариев нет — только заголовок и `(no comments)`. В `--json`
возвращается `{ "repository", "issue", "count", "items": [CommentJson...] }`, где
`CommentJson` содержит `id`, `author`, `created_at`, `updated_at`, `body`, `url`.

### Аутентификация и конфигурация

Токен (Personal Access Token) ищется в порядке приоритета:

1. `GITHUB_TOKEN` — переменная окружения (наивысший приоритет; удобно для CI и разовых запусков);
2. переменная, имя которой задано в `token_env` конфигурационного файла;
3. поле `token` в конфигурационном файле `github.toml`.

Файл конфигурации ищется по путям (первый существующий):

1. `$RTOOLS_GITHUB_CONFIG` — явный путь;
2. `$XDG_CONFIG_HOME/rtools/github.toml`;
3. `~/.config/rtools/github.toml`.

Пример `github.toml` (храните **вне** репозитория, права `0600`):

```toml
# Предпочтительно: имя переменной окружения с токеном
token_env = "GITHUB_TOKEN"
# Или напрямую (менее безопасно):
# token = "ghp_..."
# Альтернативный API endpoint (GitHub Enterprise):
# api_base = "https://github.example.com/api/v3"
# Репозиторий по умолчанию, если git remote недоступен:
repository = "owner/repo"
```

Токен хранится в `secrecy::SecretString`, никогда не печатается и не пишется в вывод
ошибок. Таймаут HTTP-запроса задаётся переменной окружения `RTOOLS_GITHUB_TIMEOUT`
(целое число секунд, по умолчанию `30`; нечисловое значение игнорируется и используется
30 с). Для потоковых передач (`release upload`/`download`) общий таймаут запроса не
применяется — остаётся только connect-таймаут.

В `--repo` можно передать `owner/repo`; без него используется GitHub remote
текущего workspace (`origin`, либо первый GitHub remote; поддерживаются HTTPS и SSH,
включая `ssh.github.com`), затем `repository` из конфига.

### Репозиторий

Порядок определения `owner/repo`:

1. `--repo owner/repo` (флаг подкоманды или глобальный `rtools git --repo owner/repo ...`);
2. git remote текущего workspace (HTTPS `https://github.com/owner/repo.git`,
   SSH `git@github.com:owner/repo.git`, `ssh://git@github.com/owner/repo.git`,
   `ssh://git@ssh.github.com:443/owner/repo.git`);
3. `repository` из `github.toml`.

Если ни один источник не даёт GitHub-репозиторий — ошибка с понятным сообщением (exit 1).

### JSON-вывод

Структуры стабильны и подходят для скриптов (форматы `github check` и `repo info/url` —
в соответствующих разделах выше):

- `list` / `search`: `{ "repository": "o/r", "count": N, "items": [IssueJson...] }`
- `view`: `{ "repository": "o/r", "issue": IssueJson, "comments": [CommentJson...] }`;
  `IssueJson`: `number`, `title`, `state`, `state_reason?`, `author`, `assignees` (логины),
  `labels` (имена), `milestone?`, `created_at`, `updated_at`, `closed_at`, `body`, `url`,
  `is_pull_request`
- `create` / `edit` / `label` / `unlabel` / `assign` / `unassign`: `{ "repository": "o/r", "issue": IssueJson }`
- `close` / `reopen`: `{ "repository": "o/r", "changed": true, "issue": IssueJson }`
- `comment`: `{ "repository": "o/r", "issue": N, "comment": CommentJson }`
- `comments`: `{ "repository": "o/r", "issue": N, "count": N, "items": [CommentJson...] }`
- `labels`: `{ "repository": "o/r", "count": N, "items": [{ "name", "color?", "description?" }...] }`

Форматы `milestone` / `label` (`MilestoneJson`, `MilestoneListJson`, `MilestoneResultJson`,
`LabelJson`, `LabelListJson`, `LabelResultJson`, `DeletedJson`) описаны в разделах
[`rtools git milestone`](./milestone.md) и
[`rtools git label`](./label.md).

### Ошибки и exit codes

| Код | Причина |
|---|---|
| `0` | Успех (для `github check` — также `status: "unauthenticated"`) |
| `1` | Ошибка конфигурации/сети/HTTP (кроме 401/403/404/409/422 и rate limit), нет токена при записи, не удалось определить repo, `github check` со `status: "error"` |
| `2` | Ошибка использования/валидации: невалидный флаг или `--format`, 401 Unauthorized, 404 NotFound, 409 Conflict, 422 Validation, пустой комментарий/запрос, `--state-reason` без `--state closed`, `--labels` вместе с `--add-label`/`--remove-label`, пустое редактирование (`nothing to edit`), невалидные `--sort`/`--direction`/`--type`/`--reason`, `milestone`/`label` validation (пустое имя, невалидный цвет, невалидный state/due-on), `create` без `--title` при неинтерактивном stdin |

Чтение issues публичных репозиториев (`list`, `view`, `search`, `comments`, `github check`,
`repo info`) работает и без токена; изменяющие операции и доступ к приватным репозиториям
требуют валидный PAT.

HTTP-ошибки GitHub отображаются как `error: <message>` (текст ошибки проходит ту же
санитизацию терминального вывода, см. ниже):

| HTTP | `GitHubError` | Exit code | Сообщение |
|---|---|---|---|
| `401` | `Unauthorized` | `1` | `GitHub authentication failed (401): ...` |
| `403` | `Unauthorized` (Forbidden) или `RateLimited` | `1` | `GitHub authentication failed (403): ...` / `GitHub rate limit exceeded (403); retry after Ns` |
| `404` | `NotFound` | `2` | `GitHub resource not found (404): ...` |
| `409` | `Conflict` | `2` | `GitHub conflict (409): ...` |
| `422` | `Validation` | `2` | `GitHub validation failed (422): ...` |
| `429` | `RateLimited` | `1` | `GitHub rate limit exceeded (429); retry after Ns` |
| `502`/`503`/`504` | `Api` | `1` | `GitHub API error (<status>): ...` |
| прочие | `Api` | `1` | `GitHub API error (<status>): ...` |
| невалидный JSON в ответе | `Decode` | `1` | `invalid GitHub API response: invalid JSON from GitHub API: ...` |
| таймаут | `Timeout` | `1` | `GitHub request timed out after Ns` |
| сеть | `Network` | `1` | `GitHub network error: ...` |

**Классификация `403`.** `403` считается rate limit только если это подтверждают заголовки
или тело ответа GitHub:

- `X-RateLimit-Remaining: 0` (primary rate limit);
- наличие заголовка `Retry-After` (secondary rate limit / abuse detection);
- сообщение API содержит `api rate limit exceeded`, `secondary rate limit` или
  `abuse detection`.

Один только `X-RateLimit-Reset` (без `Remaining: 0` и без признаков выше) rate limit не
означает: это обычный `Forbidden` (`Unauthorized`). `429` — всегда `RateLimited`.
`retry_after_seconds` берётся из `Retry-After`, иначе из `X-RateLimit-Reset` (относительно
текущего времени), иначе `60`.

**Retry/backoff.** Повторяются **только идемпотентные `GET`-запросы** (до 3 попыток):
`429`, `502`/`503`/`504`, `403`-rate-limit, а также транспортные ошибки `connect`/`timeout`.
Пауза — экспоненциальная с jitter (0.5 с, 1 с, ... до 250 мс jitter); если сервер просит
`Retry-After`/reset больше 10 с, запрос не повторяется и сразу возвращается ошибка.
`POST`/`PATCH`/`PUT`/`DELETE`, `graphql` и потоковые `post_stream`/`get_stream` не
ретраятся никогда (мутация могла уже примениться).

**Пустой ответ и невалидный JSON.** `204`/пустое тело для «пустых» ответов (`send_json_opt`,
`send_json_or_empty`) даёт `None`/`null`; невалидный непустой JSON — всегда ошибка
`Decode`, а не молчаливый `None`.

**Санитизация терминального вывода.** Текстовый вывод и сообщения ошибок очищаются от
недоверенного терминального текста из данных GitHub: ANSI CSI/OSC (и DCS/PM/APC/SOS),
двухбайтовые ESC-последовательности, одиночный ESC, C0-управляющие символы (кроме `\n` и
`\t`), DEL и C1 (`0x80–0x9F`) заменяются на `?`. Санитизация применяется во всех текстовых
форматтерах и при обрезке строк; `--json`-вывод данные не меняет (JSON-экранирование
достаточно для машинной обработки, но при печати JSON в терминал управляющие символы
остаются как `\u00XX`).

Цвета в stderr: `Unauthorized`/`Conflict` — красный, `RateLimited` — жёлтый (отключаются при
`--no-color`, `NO_COLOR=1` или не-TTY).

### Примеры

```bash
export GITHUB_TOKEN=ghp_...

# Диагностика: API, токен, доступ к репозиторию
rtools git github check

# Информация о репозитории и его веб-URL (без сети)
rtools git repo info
rtools git repo url

# Список открытых issues текущего репозитория (из git remote)
rtools git issue list

# Фильтры + пагинация + JSON
rtools git issue list --state all --author alice --label bug --limit 50 --page 1 --json --pretty

# v2-фильтры: milestone/creator/mentioned и сортировка
rtools git issue list --milestone "v2.0" --creator alice --mentioned bob --sort updated --direction asc --json

# Просмотр issue с комментариями
rtools git issue view 42

# Создание issue из Markdown-файла (неинтерактивно)
rtools git issue create --title "Crash on start" --body-file body.md --labels bug --assignees bob --milestone v1.0
rtools git issue create --title "Crash on start" --milestone 3

# Создание issue в интерактивном wizard (в TTY, без --title)
rtools git issue create

# Редактирование: смена заголовка и очистка milestone
rtools git issue edit 42 --title "Crash on startup" --milestone none

# Редактирование: milestone по номеру; аддитивные labels (без затрагивания остальных)
rtools git issue edit 42 --milestone 3
rtools git issue edit 15 --add-label bug --remove-label documentation
rtools git issue edit 15 --labels bug,critical   # полная замена набора labels
rtools git issue edit 15 --interactive            # выбор labels/assignees/milestone в TTY

# Закрытие с причиной
rtools git issue close 42 --reason not_planned
rtools git issue reopen 42

# Поиск в рамках репозитория (по умолчанию только issues; --type pr — pull requests)
rtools git issue search "timeout" --state open --limit 20
rtools git issue search "leak" --type pr --reason completed --json

# Комментарий аргументом, из файла или stdin (Markdown сохраняется)
rtools git issue comment 15 "Fixed in latest commit"
rtools git issue comment 42 --file reply.md
git log -1 --format=%B | rtools git issue comment 42

# Комментарии issue
rtools git issue comments 42 --limit 0

# Milestones и labels репозитория
rtools git milestone list --state all --json
rtools git milestone create --title "v2.0" --due-on 2026-06-30T00:00:00Z
rtools git milestone edit 3 --title "v2.1" --due-on ""
rtools git milestone delete 3
rtools git label create --name bug --color FF0000 --description "Something is broken"
rtools git label edit bug --name-new critical --color CC0000
rtools git label delete critical

# Явный репозиторий: до или после имени подкоманды
rtools git --repo owner/repo issue list --json
rtools git issue list --repo owner/repo --json

# Альтернативный API endpoint
rtools git issue list --repo owner/repo --api-url https://ghe.example.com/api/v3 --json
```

### Ограничения

- Это CLI-команды, а не `AgentTool`: для работы с GitHub из агента нужно
  вызывать `rtools git issue|milestone|label ...` как подпроцесс (или использовать
  `rtools::github::GitHubClient` и сервисы напрямую). Аналогично `git github` и `git repo` —
  CLI-команды, не `AgentTool`.
- Не поддерживаются `--format csv|ndjson`. Удаление issues и комментариев не
  поддерживается: issues можно создавать, редактировать, закрывать/переоткрывать; комментарии —
  создавать, читать и удалять, но не редактировать.
- `issue view` по умолчанию показывает до 100 комментариев (`--limit 0` — все).
- `issue search` всегда идёт через Search API GitHub и ограничен одним репозиторием (`repo:`);
  `--type pr` возвращает pull requests в форме `IssueJson` (`is_pull_request: true`).
- `label list` и `milestone list` поддерживают `--limit`/`--page` (`--limit 0` — все
  страницы, `--page N --limit 0` — вся страница N) и `--json`/`--pretty`/`--no-color`.


---
