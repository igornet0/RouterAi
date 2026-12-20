# `rtools git pr` — Pull Requests

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

CLI-набор для работы с Pull Requests через GitHub REST API (`/repos/{o}/{r}/pulls...`);
`ready`, `draft` и `merge --auto/--disable-auto` используют GitHub GraphQL API
(`/graphql`, для GitHub Enterprise — `/api/graphql`). Реализован отдельным слоем
`rtools::github::pr` (`PullRequestService` + модули `types`, `reviews`, `checks`, `merge`);
CLI-обработчики (`crates/rtools/src/cli/pr.rs`) только разбирают аргументы и маршрутизируют
вызовы. `GitHubClient` общий с остальными GitHub-командами (отдельного HTTP-клиента нет).
Общие флаги, аутентификация, конфигурация, порядок определения репозитория
(`--repo` подкоманды > глобальный `--repo` > git remote > `github.repository`) и таблица
HTTP-ошибок/exit codes — те же, что у [`rtools git issue`](./issue.md).

### Команды

| Команда | Назначение |
|---|---|
| `rtools git pr list` | Список PR (`--state open\|closed\|merged\|all`, `--author`, `--assignee`, `--reviewer`, `--base`, `--head`, `--label` (повторяемый, все метки должны присутствовать), `--draft`, `--sort created\|updated\|popularity`, `--direction asc\|desc`, `--limit` (по умолчанию 30, `0` — все), `--page`) |
| `rtools git pr view <N>` | Детали PR: номер, заголовок, state (`OPEN`/`DRAFT`/`CLOSED`/`MERGED`), автор, ветки head → base, reviewers, assignees, labels, milestone, комментарии/коммиты/изменённые строки, mergeable, URL, даты |
| `rtools git pr diff <N>` | Унифицированный diff всех файлов PR (`--max-bytes`, по умолчанию `1048576`, `0` — без ограничения; обрезка по границе строки/UTF-8, флаг `truncated` в JSON) |
| `rtools git pr commits <N>` | Коммиты PR (`--limit` по умолчанию `0` — все, `--page`) |
| `rtools git pr files <N>` | Изменённые файлы (`--limit` по умолчанию `0` — все, `--page`); в JSON — суммарные `total_additions`/`total_deletions` |
| `rtools git pr create` | Создать PR (`--title`, `--body`/`--body-file` (путь относительно `--workspace`, вне workspace отклоняется), `--head`, `--base` (по умолчанию default branch репозитория), `--draft`, `--reviewers`, `--assignees`, `--labels`, `--milestone` (номер или название)); без флагов — интерактивный wizard в TTY; **никогда не делает push** |
| `rtools git pr edit <N>` | Изменить `--title`, `--body`/`--body-file`, `--base` (смена base-ветки), `--labels`/`--assignees`/`--reviewers` (полная замена) или аддитивно `--add-label`/`--remove-label`, `--add-assignee`/`--remove-assignee`, `--add-reviewer`/`--remove-reviewer` (замещающие и аддитивные флаги одной категории взаимно исключаются) |
| `rtools git pr close <N>` | Закрыть PR (`PATCH /pulls/{n}` `{state: "closed"}`) |
| `rtools git pr reopen <N>` | Переоткрыть PR (`PATCH /pulls/{n}` `{state: "open"}`) |
| `rtools git pr ready <N>` | Снять draft (GraphQL `markPullRequestReadyForReview`); ошибка, если PR не draft |
| `rtools git pr draft <N>` | Перевести в draft (GraphQL `convertPullRequestToDraft`); ошибка, если PR уже draft |
| `rtools git pr reviews <N>` | Список отзывов (`GET /pulls/{n}/reviews`) и inline-комментариев (`GET /pulls/{n}/comments`) |
| `rtools git pr review <N>` | Отправить отзыв: `--approve`, `--request-changes --body ...` (или `--body-file`), `--comment --body ...`, либо inline-комментарий `--file PATH --line N [--side LEFT\|RIGHT] --body ...` |
| `rtools git pr checks <N>` | Check runs (`GET /commits/{sha}/check-runs`) + commit statuses (`GET /commits/{sha}/status`) для head-коммита PR: имя, состояние, conclusion, длительность, details URL, общий `overall_state` |
| `rtools git pr status <N>` | Синоним `checks`: общий CI-статус head-коммита PR |
| `rtools git pr merge <N>` | Слить PR (`--method merge\|squash\|rebase`, по умолчанию `merge`; `--delete-branch`; `--auto`/`--disable-auto`; `--yes`) с обязательным явным подтверждением (см. ниже) |

Все подкоманды принимают общие флаги `--json`, `--pretty`, `--no-color`, `--format text\|json`,
`--quiet`, `--workspace`, `--api-url` (`GITHUB_API_URL`), `--repo`. `--format csv|ndjson` не
поддерживается (exit 2). Пагинация: без `--page` запросы идут через `Link`-пагинацию
(`--limit 0` — все страницы, `--limit N` — не более N элементов). `--page N` запрашивает
одну страницу (`page=N`, `per_page` = `--limit`, при `--limit 0` — 100) и возвращает её
как есть: для `pr list` `--limit` в page-режиме только задаёт `per_page` и не обрезает
ответ (для `pr commits`/`pr files` обрезка по `--limit` выполняется и в page-режиме).
`list` дополнительно фильтрует `merged`/`closed` и клиентские фильтры (`--author`,
`--assignee`, `--reviewer`, `--draft`, множественные `--label`) по полям PR.
Rate limit и 401/403/404/409/422 обрабатываются как у `git issue` (см. таблицу ошибок выше).

### `pr list`

Текстовый вывод — компактная таблица: `#N  STATE  @author  дата  title`, ниже строка
деталей `head → base`, число комментариев, `+additions -deletions`, reviewers, assignees,
labels, mergeable, URL. Пустой результат: `No pull requests found in owner/repo.`.
`--state merged` и `--state closed` используют `state=closed` в API и различают PR по
полю `merged`. `--sort popularity` — по числу комментариев (GitHub API не поддерживает
сортировку по популярности для PR).

### `pr view` / `pr diff` / `pr commits` / `pr files`

`view` показывает номер, state и `DRAFT`-бейдж, заголовок, URL, автора, ветки
`head → base` (и short SHA head), reviewers (и teams), assignees, labels, milestone,
строку изменений (`commits`, `comments`, `changed_files`, `+additions -deletions`),
`mergeable` (`mergeable` / `mergeable (state)` / `conflicts` / `not mergeable (state)` /
`unknown`), даты создания/обновления. `diff` печатает патч по файлам (unified diff: заголовок
`diff` с путями `a/<path>` и `b/<path>`, `new file ...`/`deleted file ...`, для
бинарных/слишком больших — строка `binary or too large file: <path>`).

### `pr create` и интерактивный wizard

Неинтерактивный режим: обязательны `--title` и `--head`; `--base` по умолчанию берётся из
`GET /repos/{o}/{r}` (`default_branch`). После `POST /pulls` сервис при необходимости
добавляет labels (`POST /issues/{n}/labels`), assignees (`PATCH /issues/{n}`), запрашивает
reviewers (`POST /pulls/{n}/requested_reviewers`) и перечитывает PR, чтобы вернуть
актуальные поля. `--milestone` принимает номер или название (резолвится через milestone
API). **Push не выполняется**: `--head` должен быть уже существующей веткой на remote.

Без единого флага (`pr create`) в TTY запускается wizard: Title → Description (многострочно,
завершение строкой `.`) → head (выбор из существующих remote-веток) → base (выбор, пустой
ввод — default branch) → draft или обычный PR → Reviewers → Labels → подтверждение.
В не-TTY без флагов — exit 2 с подсказкой передать `--title`/`--head`/`--base`.

### `pr edit`, `close`, `reopen`, `ready`, `draft`

`edit` требует хотя бы один изменяемый флаг (`nothing to edit` — exit 2). Для аддитивных
флагов (`--add-label`/`--remove-label`, `--add-assignee`/`--remove-assignee`,
`--add-reviewer`/`--remove-reviewer`) текущее состояние читается из PR и вычисляется итоговый
набор; замена (`--labels`, `--assignees`, `--reviewers`) несовместима с аддитивными флагами
той же категории (exit 2). Изменение reviewers вычисляет diff с `requested_reviewers` и
отправляет только `POST`/`DELETE /pulls/{n}/requested_reviewers`. Текущий PR читается
(`GET /pulls/{n}`) до любых изменений: если этот GET завершился ошибкой, команда
завершается ошибкой **без** `POST`/`DELETE` reviewers (раньше ошибка молча заменялась
пустым списком и diff мог удалить всех reviewers). `close`/`reopen` делают
`PATCH /pulls/{n}` и возвращают обновлённый PR. `ready`/`draft` сначала проверяют текущее
состояние (`not a draft` / `already a draft` — exit 2), затем вызывают GraphQL-мутацию
(`markPullRequestReadyForReview` / `convertPullRequestToDraft`) и перечитывают PR.

### `pr reviews` и `pr review`

`reviews` возвращает `{ "repository", "pull_request", "count", "items": [ReviewJson...],
"comments": [ReviewCommentJson...] }`, где `state` — `APPROVED`, `CHANGES_REQUESTED`,
`COMMENTED`, `PENDING` или `DISMISSED`. `review` отправляет `POST /pulls/{n}/reviews`:

- `--approve` → `event: "APPROVE"` (без `--body` допустимо);
- `--request-changes --body "..."` (или `--body-file`) → `event: "REQUEST_CHANGES"`; без
  непустого тела — exit 2;
- `--comment --body "..."` → `event: "COMMENT"`;
- inline-комментарий: `--file PATH --line N [--side LEFT|RIGHT] --body "..."` добавляет
  `comments: [{ "path", "line", "side", "body" }]` и (если событие не задано) `event: "COMMENT"`.

Ограничения GitHub API по inline-комментариям: `line` — **1-based номер строки в diff**
(не номер в файле, если файл большой и не попал целиком в патч); `side` — `RIGHT`
(добавленные/контекстные строки, по умолчанию) или `LEFT` (удалённые); `--file` и `--line`
передаются только парой (иначе exit 2), и требуется непустой `--body`. При `422` от GitHub
(строка не входит в diff) ошибка маппится в `Validation` (exit 2) с подсказкой проверить
файл/строку в diff. Выбрать можно только одно из `--approve`, `--request-changes`,
`--comment` (иначе exit 2). После создания inline-комментариев сервис (best effort)
перечитывает `GET /pulls/{n}/comments` и возвращает комментарии созданного отзыва в `comments`.

### `pr checks` и `pr status`

Команды читают head SHA PR (`GET /pulls/{n}`), затем `GET /repos/{o}/{r}/commits/{sha}/check-runs`
(все страницы через `Link`) и `GET /repos/{o}/{r}/commits/{sha}/status`. Ошибка любого из
этих запросов (403, 5xx, сеть, невалидный JSON и т. п.) — ошибка команды с обычным маппингом
HTTP-ошибок; исключение — `404` от `/commits/{sha}/status`: он означает, что комбинированных
commit statuses у коммита нет, и трактуется как пустой список `statuses` (раньше так
проглатывалась любая status-ошибка, включая 403 и 5xx). Для каждого элемента: `name`, `kind` (`check_run`/`status`),
сырое `state` (`queued`, `in_progress`, `completed`, `success`, `pending`, `failure`, `error`),
`conclusion` (для check run: `success`, `failure`, `cancelled`, `skipped`, `timed_out`,
`action_required`, `neutral`, `stale`), нормализованный `normalized_state` (`queued`,
`in_progress`, `success`, `failure`, `cancelled`, `skipped`, `pending`, `neutral`,
`timed_out`, `action_required`, `stale`, `error`, `completed`), `duration_seconds` (из
`started_at`/`completed_at`, форматируется как `1m00s`, `1h02m03s`), `details_url`,
`description`. Общий `overall_state`: `success`, `failure`, `pending`, `mixed` или `none`
(нет проверок). `status` — полный алиас `checks` (тот же вывод и JSON).

### `pr merge` — строгая безопасность

Перед merge команда:

1. читает PR (`GET /pulls/{n}`) и отказывает (exit 2, ничего не отправляется), если PR уже
   `merged`/`closed`, является `draft` (`mark it ready first with pr ready N`) или
   `mergeable == false` (`has merge conflicts (mergeable_state: dirty)`);
2. печатает сводку цели и метода: репозиторий, номер и заголовок PR, `method`, ветки
   `head → base`, short head SHA, изменения/коммиты, `mergeable`, а при `--delete-branch` —
   предупреждение, что будет удалена только remote-ветка;
3. требует **явного подтверждения**: в TTY — ввод `yes` (регистр не важен; пустой ввод,
   `n`/`no` или закрытие stdin отменяют merge с exit 0 и сообщением `Merge cancelled.`;
   любой другой ввод переспрашивает); в не-TTY без `--yes` — exit 2
   (`merge requires explicit confirmation: re-run with --yes ... (nothing was merged)`).
   `--yes` отключает только prompt, но не проверки выше.

После подтверждения отправляется `PUT /repos/{o}/{r}/pulls/{n}/merge` с
`{ "merge_method": "merge"|"squash"|"rebase", "sha": <head_sha> }` — SHA-guard защищает
от merge изменённого head-коммита. Ответы маппятся так: `405 already been merged` →
`Validation` (exit 2); `405 Head branch was modified` / упоминание sha → `Conflict` (exit 2)
с советом перечитать PR; прочие `405` и `409` → `Conflict` «not mergeable» с подсказкой
устранить конфликты/дождаться checks и approvals; `409` без слова «not mergeable»
дополняется контекстом. `merged: false` в ответе — ошибка `Conflict`. `--delete-branch`
удаляет **только remote**-ветку (`DELETE /repos/{o}/{r}/git/refs/heads/{branch}` с
percent-encoding сегментов) и **только после успешного merge**; при ошибке merge DELETE не
отправляется; локальные ветки не затрагиваются никогда.

`--auto` включает auto-merge через GraphQL (`enablePullRequestAutoMerge`, метод
передаётся в `mergeMethod`), `--disable-auto` — `disablePullRequestAutoMerge`. Это не
немедленный merge, поэтому подтверждение не запрашивается; `--auto` и `--disable-auto`
взаимно исключаются, а `--delete-branch` с ними несовместим (exit 2 до любых запросов).
Ошибки GraphQL (`errors[]`) маппятся в `Conflict` (auto-merge не разрешён/запрещён,
PR не в подходящем состоянии) или `Validation`.

### JSON-вывод

- `list`: `{ "repository": "o/r", "count": N, "items": [PrJson...] }`
- `view` / `create` / `edit` / `close` / `reopen` / `ready` / `draft`:
  `{ "repository": "o/r", "pull_request": PrJson }`
- `PrJson`: `number`, `title`, `state` (`open`|`draft`|`closed`|`merged`), `raw_state`
  (`open`|`closed`), `draft`, `merged`, `author`, `head`, `base`, `head_sha`, `assignees`
  (логины), `reviewers` (логины), `reviewer_teams`, `labels` (имена), `milestone?`,
  `comments`, `additions`, `deletions`, `changed_files`, `commits?`, `mergeable`
  (`true`|`false`|`null`), `mergeable_state?`, `url`, `created_at`, `updated_at`,
  `closed_at`, `merged_at?`, `merge_commit_sha?`, `body`
- `diff`: `{ "repository", "pull_request", "files", "patch", "truncated", "max_bytes" }`
- `commits`: `{ "repository", "pull_request", "count", "items": [PrCommitJson...] }`;
  `PrCommitJson`: `sha`, `title`, `message`, `author_name`, `author_email`,
  `author_login?`, `date?`, `url?`
- `files`: `{ "repository", "pull_request", "count", "total_additions", "total_deletions",
  "items": [PrFileJson...] }`; `PrFileJson`: `filename`, `status`, `additions`, `deletions`,
  `changes`, `previous_filename?`
- `reviews`: `{ "repository", "pull_request", "count", "items": [PrReviewJson...],
  "comments": [PrReviewCommentJson...] }`; `PrReviewJson`: `id?`, `author`, `state`, `body`,
  `submitted_at?`, `url?`, `commit_id?`; `PrReviewCommentJson`: `id?`, `path`, `line?`,
  `side?`, `body`, `author`, `created_at?`, `url?`
- `review`: `{ "repository", "pull_request", "review": PrReviewJson, "comments":
  [PrReviewCommentJson...] }`
- `checks` / `status`: `{ "repository", "pull_request", "head_sha", "overall_state", "total",
  "check_runs": [PrCheckJson...], "statuses": [PrCheckJson...] }`; `PrCheckJson`: `kind`,
  `name`, `state`, `conclusion?`, `normalized_state`, `started_at?`, `completed_at?`,
  `duration_seconds?`, `details_url?`, `description?`
- `merge` (немедленный): `{ "repository", "pull_request", "merged", "method",
  "merge_commit_sha?", "message?", "branch_deleted", "deleted_branch?",
  "auto_merge_enabled", "auto_merge_disabled" }`
- `merge --auto` / `--disable-auto`: `{ "repository", "pull_request", "auto_merge_enabled",
  "auto_merge_disabled", "message?" }`

### Ошибки и exit codes

Дополнительно к общей таблице `git issue`: невалидные `--state`/`--sort`/`--direction`/
`--method`/`--side`, номер PR `0`, `create` без `--title`/`--head` в не-TTY, `edit` без
флагов или со смешением замещающих и аддитивных флагов, конфликт `--approve`/
`--request-changes`/`--comment`, `--file` без `--line` (и наоборот), `--request-changes`
без `--body`, `merge` без подтверждения в не-TTY, `--auto`+`--disable-auto`,
`--delete-branch` с auto-merge, merge draft/closed/merged/conflicting PR, `405 already
merged` → exit 2; `404`/`409`/`422` — exit 2; `401`/`403` (Unauthorized) — exit 1;
rate limit, сеть и прочие HTTP — exit 1.

### Примеры

```bash
export GITHUB_TOKEN=ghp_...

# Список и просмотр
rtools git pr list --state open --sort updated --direction desc --json
rtools git pr list --reviewer alice --label bug --label needs-tests
rtools git pr view 42
rtools git pr diff 42 --max-bytes 65536
rtools git pr commits 42 --limit 20
rtools git pr files 42 --json

# Создание (head уже должен существовать на remote; push не выполняется)
rtools git pr create --title "Add network monitor" --body-file body.md \
  --head feature/network-monitor --base dev --draft \
  --reviewers alice,bob --assignees bob --labels enhancement,needs-tests --milestone 3

# Редактирование и состояние
rtools git pr edit 42 --title "New title" --base main --add-label docs --remove-reviewer carol
rtools git pr close 42
rtools git pr reopen 42
rtools git pr ready 42
rtools git pr draft 42

# Отзывы и CI
rtools git pr reviews 42
rtools git pr review 42 --approve
rtools git pr review 42 --request-changes --body "Fix the null check in parse()"
rtools git pr review 42 --comment --body "Nice work"
rtools git pr review 42 --file src/main.rs --line 120 --side RIGHT --body "Rename this variable"
rtools git pr checks 42
rtools git pr status 42 --json

# Merge: интерактивное подтверждение (ввод `yes`) или явный --yes для скриптов
rtools git pr merge 42 --method squash
rtools git pr merge 42 --method squash --delete-branch --yes
rtools git pr merge 42 --auto --method rebase
rtools git pr merge 42 --disable-auto
```

### Ограничения

- `pr ready`, `pr draft`, `pr merge --auto/--disable-auto` требуют GraphQL API
  (токен с правом на запись в pull requests — например, PAT с scope `repo` или GitHub App
  с правом Pull requests: write; для GitHub Enterprise GraphQL доступен по `/api/graphql`).
- `pr create` никогда не делает push; ветка `--head` должна уже существовать на
  remote. Wizard работает только в TTY.
- `pr merge` не удаляет локальные ветки и не делает локальный `git pull`; `--delete-branch`
  удаляет только remote-ветку и только после успешного merge.
- `pr diff` ограничен `--max-bytes` (по умолчанию 1 MiB) и печатает маркер для
  бинарных/слишком больших файлов; `--limit 0` загружает все страницы.
- Inline-комментарии (`--file`/`--line`) привязаны к diff PR; GitHub отклоняет строки вне
  diff (`422`, exit 2). `--side` поддерживает только `LEFT`/`RIGHT`.
- Не поддерживаются `--format csv|ndjson`. Releases реализованы в разделе
  [`rtools git release`](./release.md).
---
