# `rtools git actions` — GitHub Actions

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

CLI-набор для управления GitHub Actions через GitHub REST API
(`/repos/{o}/{r}/actions/...`): workflow, запуски (runs), jobs/steps, логи, ручной
запуск `workflow_dispatch`, секреты и переменные, детерминированная диагностика
упавших запусков. Реализован отдельным слоем `rtools::github::actions`
(`ActionsService` + модули `types`, `workflows`, `runs`, `jobs`, `logs`, `dispatch`,
`secrets`, `variables`, `diagnostics`); CLI-обработчики
(`crates/rtools/src/cli/actions.rs`) только разбирают аргументы и маршрутизируют
вызовы. `GitHubClient` общий с остальными GitHub-командами (отдельного HTTP-клиента
нет), поэтому пагинация (`Link: rel="next"`), rate limit и маппинг ошибок
(401/403/404/409/422) — те же, что у [`rtools git issue`](./issue.md).
Порядок определения репозитория (`--repo` подкоманды > глобальный `--repo` > git
remote > `github.repository`) и аутентификация — общие для всех GitHub-семейств.

### Команды

| Команда | Назначение |
|---|---|
| `rtools git actions workflows` | Список workflow репозитория: ID, имя, путь YAML, state (`active`/`disabled`), триггеры (`on:`), последняя активность (`last run #ID` и время) |
| `rtools git actions workflow list` | Синоним `workflows` (те же флаги и вывод) |
| `rtools git actions list` | Синоним `workflows` / `workflow list` (FEATURE-03, 0.1.8; те же флаги и вывод) |
| `rtools git actions workflow view <WORKFLOW>` | Детали workflow: ID, имя, путь, state, триггеры, даты создания/обновления, последний запуск, URL |
| `rtools git actions workflow enable <WORKFLOW>` | Включить отключённый workflow (`PUT /actions/workflows/{id}/enable`, затем перечитывание состояния); требуется подтверждение |
| `rtools git actions workflow disable <WORKFLOW>` | Отключить workflow (`PUT /actions/workflows/{id}/disable`, затем перечитывание состояния); требуется подтверждение |
| `rtools git actions runs` | Список запусков с фильтрами: `--workflow`, `--branch`, `--event`, `--actor`, `--status`, `--created`, `--sort`, `--direction`, `--limit` (по умолчанию 20, `0` — все), `--page` |
| `rtools git actions run view <RUN_ID>` | Запуск + его jobs и steps (runner, state, conclusion, длительность, ссылки) |
| `rtools git actions run rerun <RUN_ID>` | Перезапустить все jobs запуска (`POST /actions/runs/{id}/rerun`); подтверждение; для запуска `in_progress`/`queued` отклоняется локально (exit 2) без запроса |
| `rtools git actions run rerun-failed <RUN_ID>` | Перезапустить только упавшие jobs (`POST /actions/runs/{id}/rerun-failed-jobs`); подтверждение |
| `rtools git actions run cancel <RUN_ID>` | Отменить запуск (`POST /actions/runs/{id}/cancel`); подтверждение |
| `rtools git actions run delete <RUN_ID>` | Удалить запуск и его логи (`DELETE /actions/runs/{id}`); подтверждение |
| `rtools git actions run trigger <WORKFLOW>` | Ручной запуск `workflow_dispatch`: `--ref <branch\|tag>` (обязателен), `--input key=value` (повторяемый), `--yes`; валидация входов по YAML workflow |
| `rtools git actions jobs <RUN_ID>` | Jobs запуска: имя, runner, state, conclusion, длительность, список steps с длительностями, ссылки на логи |
| `rtools git actions job view <JOB_ID>` | Один job с его steps |
| `rtools git actions job logs <JOB_ID>` | Лог job: `--max-bytes` (по умолчанию 2 MiB, `0` — без лимита), `--line`, `--lines`, `--grep`, `-o/--output`, `--line-numbers`; истёкший архив (404/410) — `available: false` без ошибки |
| `rtools git actions secrets list` | Список секретов репозитория: только имена и даты, значения GitHub не возвращает |
| `rtools git actions secrets set <NAME> --file <FILE>` | Создать/обновить секрет из файла: шифрование публичным ключом GitHub (libsodium `crypto_box_seal`), затем `PUT /actions/secrets/{name}`; подтверждение; значение никогда не печатается |
| `rtools git actions secrets delete <NAME>` | Удалить секрет (`DELETE /actions/secrets/{name}`); подтверждение |
| `rtools git actions variables list` | Список переменных репозитория (имя, значение, даты) |
| `rtools git actions variables set <NAME> <VALUE>` | Создать/обновить переменную (`POST`/`PATCH /actions/variables...`); подтверждение; если значение не изменилось — `action: "unchanged"` без запроса |
| `rtools git actions variables delete <NAME>` | Удалить переменную (`DELETE /actions/variables/{name}`); подтверждение |
| `rtools git actions diagnose <RUN_ID>` | Детерминированная диагностика упавшего запуска: jobs, упавшие steps, доступные логи, сгруппированные проблемы, подозрительные файлы, итоговый диагноз |

Все подкоманды принимают общие флаги `--json`, `--pretty`, `--no-color`, `--format text|json`,
`--quiet`, `--workspace`, `--api-url` (`GITHUB_API_URL`), `--repo`. `--format csv|ndjson` не
поддерживается (exit 2). Флаги `--yes` есть только у мутирующих команд
(`workflow enable|disable`, `run rerun|rerun-failed|cancel|delete|trigger`,
`secrets set|delete`, `variables set|delete`); команды только чтения его не принимают.

### `workflows` / `workflow list|view|enable|disable`

`<WORKFLOW>` — имя файла (`ci.yml`), путь (`.github/workflows/ci.yml`), числовой ID или
имя workflow; резолвится по списку `GET /actions/workflows`. Триггеры извлекаются из
`on:` в YAML workflow (`GET /contents/.github/workflows/<file>`, base64); если YAML
недоступен, список триггеров пуст, остальные поля выводятся. Состояние нормализуется
до `active` / `disabled` (`disabled_manually`, `disabled_inactivity` и др. → `disabled`).
Для последней активности берётся самый свежий запуск workflow (`GET /actions/runs`,
пагинация по `Link`). `enable`/`disable` требуют подтверждения: в TTY — ввод `yes`
(пустой ввод/`n` — отмена с exit 0), в не-TTY без `--yes` — exit 2
(`requires explicit confirmation ... --yes ... (nothing was changed)`); запрос `PUT`
не отправляется. После `204` состояние workflow перечитывается и попадает в JSON.

### `runs` и `run view`

`runs` передаёт `--workflow` (резолвится в `workflow_id`, запрос идёт на
`/actions/workflows/{id}/runs`), `--branch`, `--event`, `--actor`, `--direction` на сервер.
`--status` принимает все состояния GitHub Actions: `success`, `failure`, `cancelled`,
`skipped`, `timed_out`, `action_required`, `neutral`, `stale`, `in_progress`, `queued`,
`waiting`, `requested`, `pending`, `completed`, `startup_failure`, `all` (по умолчанию);
`failure` дополнительно матчит `timed_out`, `startup_failure` и `action_required`.
Запуски содержат нормализованное поле `state` (`success`, `failure`, `cancelled`,
`skipped`, `timed_out`, `in_progress`, `queued`, `waiting`, `action_required`,
`startup_failure`, ...). Клиентские фильтры (`--status` с conclusion, `--created`,
`--sort`, `--limit 0`) загружают все страницы и затем обрезают до `--limit`.
`--created` принимает `YYYY-MM-DD`, ISO-8601 и относительные интервалы (`30m`, `24h`,
`7d`, `2w`). `--page N` запрашивает одну страницу (`per_page=--limit`, при `--limit 0` —
100) и не обрезает её; если сервер
сообщает следующую страницу в `Link`, в JSON у элементов появляется `next_page`, а в
тексте — подсказка `More runs available: re-run with --page N`.
`run view` возвращает запуск и все его jobs (`GET /actions/runs/{id}/jobs`, пагинация)
со steps.

### `jobs`, `job view`, `job logs`

`jobs <RUN_ID>` и `job view <JOB_ID>` показывают имя job, runner (`runner`,
`runner_group`, `labels`), `status`/`conclusion`/нормализованный `state`, длительность
(`duration_seconds`, форматируется как `1m00s`), steps с номером, состоянием и
длительностью каждого шага, а также ссылки: `url` (страница job в GitHub) и
`logs_url` (детальная ссылка на логи). `job logs <JOB_ID>` скачивает лог
(`GET /actions/jobs/{id}/logs`):

- `--max-bytes N` — ограничение размера возвращаемого текста (обрезка по границе
  строки/UTF-8, флаг `truncated`), `0` — без лимита;
- `--line L` / `--lines M` — постраничный срез по строкам (1-based), в JSON —
  `line_start`, `line_end`, `total_lines`, `byte_start`;
- `--grep TEXT` — только строки, содержащие текст (регистр не важен), `matches` —
  число совпадений в полном логе;
- `-o/--output FILE` — сохранить возвращённый срез в файл (`saved_to` в JSON); путь относительно `--workspace`, вне workspace (абсолютный путь, `..`, симлинк наружу) отклоняется;
- `--line-numbers` — префикс номера строки в текстовом выводе.

Если GitHub вернул `404`/`410` (архив логов истёк или недоступен), команда завершается
успешно с `available: false`, `expired: true` и текстом `log not available`; прочие
ошибки (401/403, сеть) — как обычно (exit 1).

### `run rerun|rerun-failed|cancel|delete|trigger` — безопасность

Все мутации требуют явного подтверждения: в TTY — ввод `yes` (иначе отмена, exit 0),
в не-TTY без `--yes` — exit 2 (`requires explicit confirmation ... --yes ... (nothing
was changed)`), HTTP-запрос при этом не отправляется. `--yes` отключает только prompt.
Успех фиксируется **только** при 2xx-ответе GitHub: отклонённый запрос (например, `409
This workflow run cannot be rerun` для in-progress запуска, `409` при cancel
завершённого запуска) маппится в `Conflict` → exit 2, в stdout ничего не печатается.
Дополнительно `run rerun`/`rerun-failed` до запроса читают запуск и локально отклоняют
запуск в состоянии `in_progress`/`queued`/`waiting`/`requested`/`pending` (exit 2,
`still in_progress`) — без POST. `cancel` и `delete` также сначала читают запуск, чтобы
показать подтверждаемую сводку (ID, workflow, ветка, состояние).

`run trigger <WORKFLOW> --ref <branch|tag> [--input key=value]... [--yes]` запускает
`workflow_dispatch`:

1. резолвит workflow по имени/пути/ID;
2. читает YAML workflow (`GET /contents/...`) и требует `on: workflow_dispatch`
   (иначе exit 2 с подсказкой);
3. парсит `inputs:` (описание, `required`, `type` — `string`/`choice`/`boolean`/
   `number`/`environment`, `options`, `default`) и валидирует переданные `--input`:
   неизвестный вход — ошибка со списком доступных входов, отсутствие обязательного,
   недопустимый `choice` (со списком `allowed: ...`), невалидные `boolean`/`number`;
4. проверяет, что `--ref` существует как ветка или тег (`GET /git/ref/heads/{ref}`,
   затем `GET /git/ref/tags/{ref}`); отсутствующий `--ref` — exit 2 до запроса;
5. после подтверждения отправляет `POST /actions/workflows/{id}/dispatches` с
   `{ "ref": ..., "inputs": {...} }` (типизированные значения: boolean → JSON
   `true`/`false`, number → число, остальные — строки). Отсутствующий `--ref` —
   exit 2 (`missing --ref <branch|tag>`).

Команда **не делает push** и **не редактирует** файлы workflow в репозитории; ветка/тег
должны уже существовать на remote. Доступные входы (`--input key=value`) и их типы
(`string`/`choice`/`boolean`/`number`/`environment`, `required`, `options`, `default`)
показываются в подсказках об ошибках (неизвестный или невалидный вход) и в
подтверждающей сводке.

### `secrets` и `variables` — отдельная зона безопасности

Секреты и переменные — разные сущности GitHub API (`/actions/secrets` и
`/actions/variables`) и разные подкоманды.

- `secrets list` возвращает только имена, `created_at`, `updated_at`; GitHub никогда не
  отдаёт значения секретов, и rtools их не хранит.
- `secrets set <NAME> --file <FILE>` читает значение из файла (путь относительно `--workspace`, вне workspace отклоняется; перевод строки в конце
  файла отбрасывается), получает публичный ключ `GET /actions/secrets/public-key`
  (`key_id` + base64 `key`), шифрует значение `crypto_box_seal` (X25519 + XChaCha20-
  Poly1305, совместимо с libsodium, реализовано без новых зависимостей) и отправляет
  `PUT /actions/secrets/{NAME}` с `{ "encrypted_value": ..., "key_id": ... }`.
  **Значение секрета никогда не выводится** — ни в тексте, ни в JSON, ни в ошибках, ни в
  debug-логах; в JSON-ответе есть только `name`, `action`, `ok`, `updated`. Значение не
  сохраняется в конфиге rtools и в `~/.config/rtools/github.toml` вообще не пишется (конфиг
  читается, но не создаётся: команды сохранения токена/секретов в нём нет).
- `secrets delete <NAME>` — `DELETE /actions/secrets/{NAME}`.
- `variables list` — `GET /actions/variables` (имя, значение, даты).
- `variables set <NAME> <VALUE>` — читает текущее значение (`GET /actions/variables/{name}`);
  при совпадении — `action: "unchanged"` без записи; иначе `PATCH` (существует) или
  `POST /actions/variables` (новая). Имя валидируется: буквы, цифры, `_`, не начинается
  с цифры или `GITHUB_`.
- `variables delete <NAME>` — `DELETE /actions/variables/{NAME}`.

`set`/`delete` секретов и переменных требуют подтверждения (`--yes` в не-TTY); в
подтверждающей сводке для секрета показывается только имя и источник (`--file`), не
значение.

### `diagnose <RUN_ID>` — детерминированная диагностика

Команда без LLM и без сети вне GitHub API:

1. читает запуск и jobs (`GET /actions/runs/{id}`, `GET /actions/runs/{id}/jobs`);
2. находит упавшие jobs (`conclusion` — `failure`, `timed_out`, `cancelled` и др.);
3. скачивает логи упавших jobs (а если job в запуске ровно один — его лог, даже при
   успехе, чтобы проверить предупреждения/проблемы) через `GET /actions/jobs/{job_id}/logs`;
   истёкший архив → `log_available: false`;
4. извлекает ошибки компиляции (`error[E0425]: ...`, `error: ... --> file:line`),
   тестовые падения (`test ... FAILED`, `assertion ... failed`), runtime panic
   (старый и новый формат `thread '...' panicked at file:line:col:`), ошибки
   зависимостей/линтеров/прав доступа; группирует одинаковые проблемы с подсчётом
   `count` и привязкой к job/step;
5. собирает `suggested_files` (файлы из ошибок, в порядке появления) и итоговый
   `diagnosis`/`summary`.

Текстовый отчёт содержит секции: шапка (`CI diagnosis for run N in o/r <state>`),
`workflow:`, `run:`, `event:`, `branch:`, `conclusion:`, `── Jobs (N) ──` (статус,
упавшие шаги, доступность логов), `── Detected problems (N) ──` (строки
`[ERROR] <Категория>: <сообщение> (<file:line>) in job \`<job>\`: ...`),
`── Suggested investigation files ──`, `── Diagnosis ──` (сводка, вероятная причина,
с чего начать). Для зелёного запуска — `No problems detected`. Вывод полностью
детерминирован: одинаковые входные данные дают идентичный текст и JSON.

### JSON-вывод

- `workflows` / `workflow list`: `{ "repository", "count", "items": [WorkflowJson...] }`;
  `WorkflowJson`: `id`, `name`, `path`, `file`, `state` (`active`|`disabled`),
  `enabled`, `events`, `created_at`, `updated_at`, `last_run_at`, `last_run_id`, `url`
- `workflow view`: `{ "repository", "workflow": WorkflowJson }`
- `workflow enable|disable`: `{ "repository", "action": "enable"|"disable", "workflow":
  WorkflowJson, "message"? }`
- `runs`: `{ "repository", "count", "items": [RunJson...] }`; `RunJson`: `id`,
  `run_number?`, `run_attempt?`, `workflow_id?`, `workflow_name?`, `workflow_path?`,
  `title`, `event`, `status`, `conclusion?`, `state`, `head_branch?`, `head_sha?`,
  `actor?`, `triggering_actor?`, `pr_number?`, `started_at?`, `created_at?`,
  `updated_at?`, `duration_seconds?`, `url`, `next_page?` (только при `--page` и
  наличии следующей страницы)
- `run view`: `{ "repository", "run": RunJson, "jobs": [JobJson...] }`
- `run rerun|rerun-failed|cancel|delete`: `{ "repository", "run_id", "action",
  "ok": true, "status"?, "run_attempt"?, "message"? }`
- `run trigger`: `{ "repository", "workflow_id", "workflow_name", "workflow_path",
  "ref_name", "ref_exists": true, "dispatched": true, "inputs": {...}, "message"? }`
- `jobs <RUN_ID>` / `job view <JOB_ID>`: `{ "repository", "run_id", "count",
  "items": [JobJson...] }`; `JobJson`: `id`, `run_id?`, `run_attempt?`, `name`,
  `status`, `conclusion?`, `state`, `started_at?`, `completed_at?`,
  `duration_seconds?`, `runner?`, `runner_group?`, `labels`, `steps` (`number?`,
  `name`, `status`, `conclusion?`, `state`, `started_at?`, `completed_at?`,
  `duration_seconds?`), `url`, `logs_url?`
- `job logs`: `{ "repository", "job_id", "job_name", "job_state", "available",
  "expired", "saved_to?", "total_lines", "line_start", "line_end", "byte_start",
  "truncated", "max_bytes", "grep?", "matches", "content" }`
- `secrets list`: `{ "repository", "count", "items": [{ "name", "created_at?",
  "updated_at?" }] }`
- `secrets set|delete`: `{ "repository", "action", "name", "ok", "updated", "message"? }`
  (значения секрета в JSON нет)
- `variables list`: `{ "repository", "count", "items": [{ "name", "value",
  "created_at?", "updated_at?" }] }`
- `variables set|delete`: `{ "repository", "action": "created"|"updated"|"unchanged"|
  "deleted", "name", "value?", "ok", "message"? }`
- `diagnose`: `{ "repository", "run": RunJson, "jobs": [{ "id", "name", "conclusion?",
  "state", "log_available", "failed_steps" }], "logs_available", "problems": [{
  "category", "severity", "title", "message", "count", "job", "step?", "file?",
  "line?" }], "suggested_files", "diagnosis", "summary" }`

### Ошибки и exit codes

Дополнительно к общей таблице `git issue`: невалидный `--status`/`--sort`/
`--direction`, `--created`, нулевой ID запуска/job, неизвестный workflow (404),
`workflow enable|disable` без подтверждения в не-TTY, мутации `run`/`secrets`/`variables`
без подтверждения, `run rerun` для in-progress запуска, `run trigger` без `--ref`,
с несуществующим `--ref`, для workflow без `workflow_dispatch` или с невалидными
входами, невалидное имя секрета/переменной, нечитаемый `--file` — exit 2 без отправки
мутации; `401`/`403` — exit 1 (Unauthorized); `404`/`409`/`422` — exit 2; rate limit,
сеть и прочие HTTP — exit 1.

### Примеры

```bash
export GITHUB_TOKEN=ghp_...

# Workflows
rtools git actions workflows --json
rtools git actions workflow view ci.yml
rtools git actions workflow disable ci.yml --yes
rtools git actions workflow enable ci.yml --yes

# Запуски, jobs и логи
rtools git actions runs --status failure --branch dev --workflow ci.yml --limit 10
rtools git actions runs --event workflow_dispatch --created 7d --sort created --direction desc --json
rtools git actions run view 12345
rtools git actions jobs 12345
rtools git actions job view 67890
rtools git actions job logs 67890 --grep error --max-bytes 65536
rtools git actions job logs 67890 --line 100 --lines 50 --line-numbers
rtools git actions job logs 67890 --output job.log

# Управление запусками (интерактивно — ввод `yes`, в скриптах — --yes)
rtools git actions run rerun 12345
rtools git actions run rerun-failed 12345 --yes
rtools git actions run cancel 12345 --yes
rtools git actions run delete 12345 --yes

# Ручной запуск workflow_dispatch
rtools git actions run trigger ci.yml --ref dev --input environment=staging --input dry_run=true --yes

# Секреты и переменные
rtools git actions secrets list
rtools git actions secrets set API_TOKEN --file secret.txt --yes
rtools git actions secrets delete API_TOKEN --yes
rtools git actions variables list
rtools git actions variables set ENVIRONMENT staging --yes
rtools git actions variables delete ENVIRONMENT --yes

# Диагностика упавшего запуска
rtools git actions diagnose 12345
rtools git actions diagnose 12345 --json --pretty
```

### Ограничения

- Для мутаций (enable/disable, rerun/cancel/delete, trigger, secrets/variables set/delete)
  нужен токен с правом записи в Actions (PAT с scope `repo` или GitHub App с
  соответствующими permissions); чтение публичных репозиториев работает без токена.
- `secrets set` читает значение только из файла (`--file`); значение не принимается
  аргументом командной строки и никогда не печатается. Шифрование совместимо с
  libsodium `crypto_box_seal`; ключ загружается из GitHub при каждой записи.
- `run trigger` не делает push и не изменяет файлы workflow; `--ref` должен быть уже
  существующей веткой или тегом на remote. Входы `workflow_dispatch` валидируются по
  YAML workflow; если YAML недоступен (например, нет прав на contents), проверка
  `workflow_dispatch` завершится ошибкой.
- `job logs` получает лог по `/actions/jobs/{id}/logs` (без отдельного хранилища
  архивов); истёкшие или недоступные архивы (404/410) возвращаются как
  `available: false`, `expired: true` без ошибки.
- `diagnose` работает только по доступным логам и шаблонам ошибок (compile/test/
  runtime/lint/dependency/permissions/cancelled); LLM не используется.
- Не поддерживаются `--format csv|ndjson`.
---
