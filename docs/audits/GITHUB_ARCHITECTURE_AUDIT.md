# GitHub Integration Architecture Audit (v1–v5)

> Аудит выполнен в **режиме только чтения**: исходники, тесты и документация не изменялись,
> коммитов/веток нет, реальные мутации GitHub не выполнялись, реальные токены не
> использовались. Отчёт — точечный снимок состояния рабочего дерева на момент аудита.
> Дата: 2026-12-19. HEAD: `3e3fa96`. Ветка: `main` (изменения v1–v5 не закоммичены).

**Область:** интеграция GitHub в `rtools` — `crates/rtools/src/github/**`,
`crates/rtools/src/cli/{github,pr,actions,release,tag}.rs`, интеграционные тесты
`crates/rtools/tests/github_*.rs`, снимки help, документация `docs/Tools/Git.md`,
`docs/Tools/README.md`, `docs/README.md`, `README.md`.

**Шкала приоритетов:**
- **P0** — критическая безопасность или потеря данных.
- **P1** — серьёзная ошибка API/архитектуры/корректности.
- **P2** — надёжность, производительность, сопровождаемость.
- **P3** — косметика и технический долг.

---

## 1. Executive Summary

Интеграция v1–v5 (issues, PR, actions, releases, tags) — рабочая и хорошо покрытая
тестами: **1256 passed / 0 failed / 3 ignored** (87 наборов), `clippy -D warnings` чист,
`docs-lint --strict` зелёный. Единый `GitHubClient`, подтверждения мутаций, guard по SHA
при merge, потоковая загрузка/скачивание с проверкой digest — сильные стороны.

Однако найдены реальные дефекты корректности и безопасности, которые нельзя игнорировать
перед v6:

| Приоритет | Кол-во | Ключевые находки |
|---|---|---|
| P0 | 0 | Критических (утечка секретов/потеря данных) не выявлено |
| P1 | 12 | 403-forbidden с rate-limit заголовками классифицируется как RateLimited (`HTTP-001`/`ERR-001`); `send_json_opt`/`send_json_or_empty` молча проглатывают decode-ошибки (`HTTP-002`); нет retry/backoff (`HTTP-003`); ANSI/control-инъекция в терминал из данных GitHub (`SEC-001`/`OUT-001`); загрузка release-ассета идёт на `api.github.com` вместо uploads host (`API-001`); неограниченная загрузка release-ассета (`ARCH-001`); `--page` + `--limit 0` возвращает пустой результат (`PAG-001`); молчаливые `unwrap_or_default()` (`ERR-002`) и `pr edit --reviewers` fallback при ошибке GET (`ERR-003`); `for_streaming()` создаёт новый пул на каждый upload (`PERF-001`); `docs/Tools/Git.md` устарел (`DOC-001`) |
| P2 | 30 | См. §§3–12; ключевые: `API-005` (`checks_for_ref` без пагинации и с проглатыванием ошибок), `HTTP-004` (`for_streaming()`), `PAG-005` (`tag list` N+1), `ARCH-002` (zeroize-док vs код + fallback RNG), `ARCH-003`/`ARCH-004` (неатомарные follow-up PR/merge), `ARCH-005` (`set_labels` мёртвый неатомарный код), `ARCH-006` (N запросов unlabel/assign/unassign), `ARCH-007` (`resolve_milestone_ref`), `API-003` (variables `per_page` max 30), `DOC-002` (`RTOOLS_GITHUB_TIMEOUT` недокументирован), `TEST-001` (пробелы тестов) |
| P3 | 27 | См. §§3–12; ключевые: `ARCH-008`/`ARCH-009` (дублирование), `ARCH-010`/`DOC-003` (устаревшие module docs / doc `config.rs`), `HTTP-008` (версия API), `HTTP-009` (лимиты `get_bytes`/`get_stream`), `SEC-002`–`SEC-007`, `ERR-004`/`ERR-005`, `OUT-003` (`resolve_format` «git issue»), `OUT-004` (`next_page` только в runs), `API-008` (`list_workflows` 1 страница), `API-009` (`repo info` Conflict), `API-010` (`ping()` 5xx), `PERF-002` (двойной compare), `PERF-003` (cap 500 PR), `PERF-004`/`PERF-005` (ранние лимиты diff/logs), `TEST-002`/`TEST-003` |

**Вердикт готовности к v6: `READY WITH BLOCKERS`.**

Блокеры для v6 — P1-находки, которые затрагивают безопасность/корректность данных и
ошибки классификации (в первую очередь `HTTP-001`/`ERR-001`, `HTTP-002`, `HTTP-003`,
`SEC-001`/`OUT-001`, `API-001`, `ARCH-001`, `PAG-001`, `ERR-002`, `ERR-003`, `PERF-001`,
`DOC-001`). После их устранения (или явного решения о переносе) v6 можно начинать;
P2/P3 — рекомендации, не блокирующие старт.

### Методология

- Прочитаны полностью: `github/{client,error,config,repo,operations,format,issue,label,milestone,comment}.rs`,
  `github/pr/{mod,checks,merge,reviews}.rs`, `github/actions/{mod,jobs,runs,workflows,logs,secrets,dispatch,variables,diagnostics}.rs`,
  `github/releases/{operations,assets,validation,notes}.rs`, `github/tags/{operations,types}.rs`,
  `cli/{mod,github,pr,actions,release,tag}.rs`, тесты `tests/github_*.rs` и фикстуры.
- Сверка с актуальной документацией GitHub REST/GraphQL API (docs.github.com, включая
  `apiVersion=2022-11-28`) по ключевым эндпоинтам: repo, review requests, workflow runs
  (rerun/rerun-failed/cancel/delete/dispatch), secrets, variables, release assets
  (upload/download/delete), GraphQL-мутации PR.
- Локальные проверки (без изменения исходников, последовательно):
  - `cargo fmt --all -- --check` → exit 0.
  - `cargo check --workspace` → OK (3 предупреждения манифеста — уже существовали).
  - `cargo clippy --workspace --all-targets -- -D warnings` → exit 0 (15 предупреждений
    манифеста: неиспользуемые `async-trait`, `routerai-errors`, `schemars`, `thiserror`,
    `tracing-subscriber`, `tracing` и поле workspace `repository`).
  - `cargo test --workspace` → **1256 passed, 0 failed, 3 ignored**, 87 test suites
    (из них интеграционных github: actions 26, actions_cli 18, issues 90, issues_cli 67,
    pr 37, pr_cli 35, releases 57, releases_cli 39, tags 24 = 393).
  - `bash scripts/docs-lint.sh --strict` → exit 0 (errors=0, warnings=0); `--self-test` ok.

**Ограничения:** реальные запросы к GitHub не выполнялись (wiremock-фикстуры); бенчмарки
не запускались — оценки запросов в §10 выведены статически из кода. GitHub-документация
сейчас показывает примеры с `X-GitHub-Api-Version: 2026-03-10`; клиент шлёт `2022-11-28`
(версия по-прежнему поддерживается — это наблюдение, не дефект).

---

## 2. Architecture Overview

### Слои

```
CLI (clap)  cli/{mod,github,pr,actions,release,tag}.rs
   │  Session: resolve repo/config → GitHubClient → formatter (text/json)
   ▼
Сервисы    github/{issue,label,milestone,comment,operations}.rs
           github/pr/{mod,checks,merge,reviews}.rs
           github/actions/{mod,runs,jobs,workflows,logs,secrets,variables,dispatch,diagnostics}.rs
           github/releases/{operations,assets,validation,notes}.rs
           github/tags/operations.rs
   ▼
GitHubClient  github/client.rs — HTTP, auth, JSON, пагинация (Link), rate-limit headers,
              streaming, GraphQL
   ▼
config.rs (token: GITHUB_TOKEN > token_env > файл; github.toml), repo.rs (owner/repo из
remote/slug/--repo), error.rs (GitHubError → ToolError / exit code)
```

### Поток вызова

1. `open_session` (`cli/github.rs`) резолвит формат (`resolve_format`), загружает конфиг
   (`GITHUB_TOKEN`, `token_env`, `~/.config/rtools/github.toml`), резолвит репозиторий
   (`--repo` → git remote `origin` → config `repository`), строит `GitHubClient` с
   таймаутом из `RTOOLS_GITHUB_TIMEOUT` (по умолчанию 30 с).
2. Сервис формирует путь через свой `repo_path` (`{api_base}/repos/{owner}/{name}{suffix}`)
   и вызывает `GitHubClient`.
3. `GitHubClient::send` добавляет `Authorization: Bearer`, `Accept:
   application/vnd.github+json`, `X-GitHub-Api-Version: 2022-11-28`; не-2xx → `map_error_response`
   → `rate_limit_from_headers` → `GitHubError::from_status`.
4. CLI печатает `formatter.render_*` / `to_json`; ошибки → `Session::fail`
   (`Validation/NotFound/Conflict → exit 2`, остальное → `exit 1`, `--quiet` подавляет).

### Ключевые архитектурные свойства

- Один `GitHubClient` на сессию; `for_streaming()` создаёт отдельный клиент без общего
  таймаута (см. `PERF-001`).
- Все мутации в TTY требуют ввод `yes`, в не-TTY — `--yes`, иначе exit 2 до запроса
  (`confirm_action` в `cli/actions.rs`, `merge_cmd` в `cli/pr.rs`).
- Merge защищён `sha` (head SHA PR по умолчанию), `delete_branch` — только remote-ветка
  после успешного merge.
- Пагинация — через `Link: rel="next"` с извлечением `page=` и пересборкой query
  (`get_paginated_with`, `get_paginated_objects_page`), лимит `MAX_PAGES = 1000`.
- Секреты GitHub Actions шифруются вручную (`crypto_box_seal`: X25519 + XChaCha20-Poly1305 +
  BLAKE2b-192), без новых зависимостей.

---

## 3. Architecture Findings

### ARCH-001 — P1: Неограниченная загрузка release-ассета (нет лимита размера при скачивании)
- **Файл:** `crates/rtools/src/github/releases/assets.rs:642-677` (`stream_response_to_file`), вызов из `download_assets` (`assets.rs:505-515`).
- **Описание:** `_expected: u64` не используется; цикл `resp.chunk()` пишет в файл без
  проверки `written` против `asset.size` или какого-либо верхнего предела. Ограничение
  `--max-bytes` есть только для upload (`upload_asset`), для download — нет.
- **Воспроизведение:** сервер/редирект отдаёт поток больше заявленного `size` (или
  бесконечный chunked-поток) → файл `.rtools-part` растёт до исчерпания диска; проверка
  `written != asset.size` выполняется уже после записи.
- **Последствия:** DoS по диску, исчерпание места; при ошибке `.part` удаляется, но
  частично записанные данные успевают занять диск.
- **Рекомендация:** остановить запись при `written > expected` (и при превышении
  настраиваемого `--max-bytes`/дефолтного предела), возвращать `Validation` и удалять
  `.part`.

### ARCH-002 — P2: `secrets.rs` заявляет zeroize, которого нет; ephemeral-ключ имеет fallback на предсказуемое время
- **Файл:** `crates/rtools/src/github/actions/secrets.rs:17` (doc), `:846-866` (random bytes), весь модуль.
- **Описание:** doc утверждает «value … wrapped in `zeroize`-like clearing afterwards», но
  `zeroize` не используется, открытый текст/эфемерный ключ/общий секрет не затираются.
  Генератор случайности открывает `/dev/urandom`; при ошибке fallback на
  `SystemTime`+pid (не криптостойкий).
- **Воспроизведение:** чтение кода; `grep zeroize crates/rtools/src/github/actions/secrets.rs` → нет совпадений.
- **Последствия:** несоответствие документации; значение секрета остаётся в куче после
  вызова; теоретически слабый эфемерный ключ при недоступном `/dev/urandom`.
- **Рекомендация:** либо убрать заявление из doc, либо добавить затирание (перезапись
  буферов) и жёстко падать при недоступности CSPRNG (или использовать `getrandom`).

### ARCH-003 — P2: `pr create` выполняет follow-up запросы (labels/assignees/reviewers) неатомарно и возвращает ошибку после частичного создания
- **Файл:** `crates/rtools/src/github/pr/mod.rs:463-576` (`create`), особенно `:540-573`.
- **Описание:** после `POST /pulls` последовательно выполняются `PATCH /issues/{n}`,
  `POST /requested_reviewers`; при ошибке любого из них возвращается `Err`, хотя PR уже
  создан. Повторный запуск создаст второй PR или упадёт на «already exists».
- **Воспроизведение:** mock `POST /pulls` → 201, `POST /requested_reviewers` → 422 →
  функция возвращает ошибку, PR существует.
- **Последствия:** «полу-созданный» PR, путаница при повторных попытках.
- **Рекомендация:** документировать/возвращать частичный результат с предупреждениями
  либо выполнять follow-up с обработкой ошибок как warnings (и/или включать labels в
  `POST /pulls` body, assignees — в `PATCH` сразу после создания, фиксируя в JSON).

### ARCH-004 — P2: `pr merge --delete-branch` неатомарен; ошибка удаления ветки после успешного merge
- **Файл:** `crates/rtools/src/github/pr/merge.rs:182-196`.
- **Описание:** после `PUT /pulls/{n}/merge` выполняется `DELETE /git/refs/heads/{branch}`;
  при ошибке возвращается `Err`, хотя merge уже выполнен. Повторный вызов получит
  «already merged» и не удалит ветку.
- **Воспроизведение:** mock: merge 200, DELETE → 422/500 → `Err`.
- **Последствия:** merge прошёл, ветка осталась, пользователь видит ошибку; повтор не
  идемпотентен.
- **Рекомендация:** возвращать успешный merge с `branch_deleted: false` и warning
  (сохраняя ошибку в поле) или делать удаление best-effort с явным предупреждением.

### ARCH-005 — P2: `issue set_labels` неатомарен (DELETE всех меток → POST новых) — сейчас мёртвый код
- **Файл:** `crates/rtools/src/github/issue.rs:741-763`; `issue edit` использует `PATCH /issues/{n}` с `labels` (`issue.rs:541-564`), поэтому `set_labels` не вызывается из CLI (`grep set_labels` — только определение).
- **Описание:** при вызове `set_labels` сначала `DELETE /issues/{n}/labels`, затем
  `POST`; падение POST теряет все метки.
- **Воспроизведение:** unit-вызов `set_labels` с mock: DELETE 200, POST 500 → метки удалены.
- **Последствия:** потенциальная потеря меток, если функция будет подключена/использована
  извне.
- **Рекомендация:** удалить мёртвый код или переписать на один `PATCH /issues/{n}`
  (как в `edit`), либо `PUT /issues/{n}/labels` (замена атомарна на стороне GitHub).

### ARCH-006 — P2: `issue unlabel`/`assign`/`unassign` — N запросов (по одному на элемент) и частичное применение
- **Файл:** `crates/rtools/src/github/issue.rs:766-790` (`unlabel`), `:805-823` (`assign`), `:826-850` (`unassign`).
- **Описание:** цикл по элементам, каждый — отдельный HTTP-запрос; при ошибке в середине
  часть уже применена.
- **Воспроизведение:** `unlabel` с 3 метками → 3 `DELETE`-запроса; ошибка на второй →
  первая уже снята.
- **Последствия:** лишние запросы/rate-limit, неатомарность.
- **Рекомендация:** использовать batch-эндпоинты: `DELETE /issues/{n}/labels/{name}` всё
  равно по одному, но `PUT /issues/{n}/labels` заменяет все; `POST /issues/{n}/assignees`
  принимает массив `assignees` (один запрос), `DELETE /issues/{n}/assignees` — массив.

### ARCH-007 — P2: `resolve_milestone_ref` молча возвращает числовой номер при сбое получения списка milestone
- **Файл:** `crates/rtools/src/github/issue.rs:873-890`.
- **Описание:** если `list_all_milestones` вернул ошибку (сеть/403/rate limit), для
  числовой ссылки функция возвращает `Ok(number)` без проверки существования; при этом
  `resolve_milestone` (по имени) пробрасывает ошибку.
- **Воспроизведение:** `--milestone 3` + mock `GET /milestones` → 500 → запрос на
  `PATCH /issues` с `milestone: 3` (GitHub может принять/отклонить).
- **Последствия:** неконсистентная обработка ошибок, лишние мутации при недоступном API.
- **Рекомендация:** пробрасывать ошибку `list_all_milestones` (кроме NotFound/пустого
  списка) либо явно документировать fallback.

### ARCH-008 — P3: Дублирование `repo_path` в 7 сервисах + `comment.rs`
- **Файл:** `github/issue.rs:282`, `label.rs:46`, `milestone.rs:48`, `pr/mod.rs:141`,
  `actions/mod.rs:58`, `releases/operations.rs:27`, `tags/operations.rs:38`;
  `comment.rs:47` (инлайн `format!`).
- **Описание:** одинаковая реализация `format!("{}/repos/{}/{}{}", api_base, owner, name, suffix)`.
- **Последствия:** сопровождение (изменение формата/экранирования нужно править в 8 местах).
- **Рекомендация:** один метод на `GitHubClient` (например, `repo_path(&self, repo, suffix)`),
  сервисы делегируют.

### ARCH-009 — P3: `session_with_json` и `parse_confirm_strict` дублируются
- **Файл:** `cli/pr.rs:97`, `cli/actions.rs`, `cli/release.rs`, `cli/tag.rs` (`session_with_json`);
  `cli/pr.rs:1031`, `cli/actions.rs:582` (`parse_confirm_strict`).
- **Описание:** копии хелперов в каждом модуле CLI.
- **Последствия:** расхождение поведения при правках.
- **Рекомендация:** вынести в `cli/github.rs` (или общий `cli/common.rs`).

### ARCH-010 — P3: Устаревшие module docs / комментарии
- **Файл:** `github/mod.rs:1-4` (список CLI-групп без `releases`/`tags`, упоминание `cli::github`),
  `github/client.rs:20` (`USER_AGENT_VALUE = "rtools-github-issues/0.1"`),
  `github/config.rs:3-7` (порядок `token_env`/файла не совпадает с кодом: код —
  `GITHUB_TOKEN` → `token_env` → `token`), `github/actions/dispatch.rs:425` (комментарий
  про `send_no_content` при фактическом `send_with_body`).
- **Последствия:** вводят в заблуждение.
- **Рекомендация:** актуализировать.

---

## 4. HTTP Client Findings

### HTTP-001 — P1: Любой `403` с заголовком `X-RateLimit-Reset` классифицируется как `RateLimited`
- **Файл:** `crates/rtools/src/github/client.rs:666-703` (`rate_limit_from_headers`), `:68-80` (`GitHubError::from_status`).
- **Описание:** для `403` условие `retry_after.is_some() || reset_retry.is_some() || remaining == Some(0)`
  — GitHub присылает `X-RateLimit-Reset` и `X-RateLimit-Remaining` на **каждый** ответ,
  включая `403 Forbidden` (нет прав), поэтому почти любой 403 превращается в `RateLimited`
  с `retry_after_seconds = reset_epoch - now`.
- **Воспроизведение:** mock 403 с заголовками `x-ratelimit-remaining: 4999`,
  `x-ratelimit-reset: <now+3000>` → `GitHubError::RateLimited { retry_after_seconds: ~3000 }`
  вместо `Unauthorized`; тест `delete_maps_403_forbidden` использует 403 **без** заголовков,
  поэтому не ловит.
- **Последствия:** неверные сообщения («rate limit exceeded, retry after Ns») и exit code
  1 для обычных ошибок прав; в `docs/Tools/Git.md` §«Ошибки» описано условное правило
  («если лимит исчерпан»), но код его не реализует.
- **Рекомендация:** для `403` считать rate-limit только при `x-ratelimit-remaining == 0`
  (или наличии `retry-after`, или сообщении `API rate limit exceeded`); остальные 403 —
  `Unauthorized`/`Forbidden`.

### HTTP-002 — P1: `send_json_opt`/`send_json_or_empty` молча проглатывают ошибки декодирования JSON
- **Файл:** `crates/rtools/src/github/client.rs:322-355`.
- **Описание:** `send_json_or_empty` возвращает `Value::Null` при `serde_json::from_slice(...).unwrap_or(Value::Null)`;
  `send_json_opt` возвращает `Ok(None)` при ошибке `from_value(...).ok()`.
- **Воспроизведение:** 200 с телом `not json` в `send_json_opt` → `Ok(None)`; вызывающие
  (например, `run_action` в `actions/runs.rs`, `send_json_or_empty`) трактуют это как
  успешный пустой ответ.
- **Последствия:** скрытые ошибки API/прокси/HTML-страниц; мутация может «успешно»
  завершиться без данных.
- **Рекомендация:** различать «пустое тело (204)» и «невалидный JSON» → `GitHubError::Decode`
  (кроме явно допустимого не-JSON).

### HTTP-003 — P1: Нет ретраев и обработки `Retry-After`/rate-limit backoff
- **Файл:** `crates/rtools/src/github/client.rs` (весь `send`/`graphql`/`post_stream`), `error.rs:11-18`.
- **Описание:** ни один путь не повторяет запрос при 429/502/503/504 или network timeout;
  `Retry-After` только парсится в `RateLimit`, но не используется для ожидания.
- **Воспроизведение:** mock 503 один раз → клиент сразу возвращает `Api { status: 503 }`.
- **Последствия:** нестабильность при временных сбоях GitHub; пользователь получает
  ошибку вместо успеха; для GET-операций это особенно заметно (список/просмотр).
- **Рекомендация:** ограниченный retry с экспоненциальным backoff и jitter для
  идемпотентных GET (и, с оговорками, для идемпотентных PUT/DELETE), уважая
  `Retry-After`/`X-RateLimit-Reset`; вынести политику в `GitHubClient`.

### HTTP-004 — P2: `for_streaming()` создаёт новый `reqwest::Client` (и пул соединений) на каждый вызов
- **Файл:** `crates/rtools/src/github/client.rs:86-118`, вызовы в `releases/assets.rs:342`, `:476`.
- **Описание:** `for_streaming` → `build_streaming` → новый `Client::builder().build()`.
  Для `release download` с N ассетами создаётся новый пул (один раз на вызов
  `download_assets` — там клиент создаётся до цикла, но для каждого `upload_asset` — свой
  `for_streaming`).
- **Воспроизведение:** статически: `upload_asset` вызывает `self.client.for_streaming()?` на
  каждый файл; TLS-соединение и пул не переиспользуются.
- **Последствия:** лишнее TLS-рукопожатие на каждый upload; отсутствие общего таймаута
  запроса (только `connect_timeout`) может привести к вечному зависанию потока.
- **Рекомендация:** хранить streaming-клиент в `GitHubClient` (lazy/поле) и добавить
  idle/read timeout на уровне чтения чанков.

### HTTP-005 — P2: `From<reqwest::Error>` теряет длительность таймаута (`seconds: 0`); `map_transport` использует настроенный таймаут даже для connect timeout
- **Файл:** `crates/rtools/src/github/error.rs:86-97`, `client.rs:190-196`.
- **Описание:** `From<reqwest::Error>` возвращает `Timeout { seconds: 0 }`; `map_transport`
  всегда подставляет `self.timeout.as_secs()` (для streaming это connect timeout).
- **Последствия:** сообщения «timed out after 0s» в путях, использующих `?` напрямую
  (например, `build` ошибки) и неточные значения.
- **Рекомендация:** передавать длительность явно или не отображать 0.

### HTTP-006 — P2: `url()` пропускает абсолютные URL и `send()` вешает bearer-токен на любой URL
- **Файл:** `crates/rtools/src/github/client.rs:144-152` (`url`), `:157-163` (`apply_auth`), `:54-76`.
- **Описание:** если `path` начинается с `http://`/`https://`, используется как есть; auth
  применяется к любому запросу, включая абсолютный URL. Сейчас внутренние вызовы передают
  только относительные пути, но публичный API клиента не защищает от передачи абсолютного
  URL (например, из будущего кода/конфигурации).
- **Последствия:** теоретическая утечка токена на сторонний хост.
- **Рекомендация:** запретить абсолютные URL (или проверять префикс `api_base`) в
  `send`/`get_stream`/`post_stream`/`graphql`.

### HTTP-007 — P2: Политика редиректов по умолчанию (до 10) без явного ограничения/валидации хоста
- **Файл:** `crates/rtools/src/github/client.rs:66-71`, `:98-104`.
- **Описание:** `reqwest::Client::builder()` использует default redirect policy (10
  редиректов); reqwest снимает `Authorization` при смене хоста, но редиректы на `http://`
  (downgrade) или неожиданные хосты не запрещены явно.
- **Последствия:** зависимость от поведения reqwest; для release download редирект на CDN
  ожидаем, но цепочка может вести на произвольный хост (см. также `ARCH-001`).
- **Рекомендация:** явная `redirect::Policy::custom` — ограничить число, запретить
  `https → http`, при необходимости allowlist хостов GitHub/CDN.

### HTTP-008 — P3: `X-GitHub-Api-Version: 2022-11-28` при актуальной документации `2026-03-10`
- **Файл:** `crates/rtools/src/github/client.rs:62-66`, `:94-98`.
- **Описание:** заголовок захардкожен на `2022-11-28`; GitHub-документация сейчас приводит
  `2026-03-10` в примерах.
- **Последствия:** версия всё ещё поддерживается, но новые поля/поведение недоступны;
  со временем возможна деприкация.
- **Рекомендация:** вынести версию в константу/конфиг и обновлять осознанно.

### HTTP-009 — P3: `get_bytes`/`post_stream`/`get_stream` не ограничивают размер ответа
- **Файл:** `crates/rtools/src/github/client.rs:356-392`, `:394-421`.
- **Описание:** `get_bytes` читает всё тело в память без лимита (используется для
  `job logs`), `get_stream` отдаёт поток без ограничений (используется в `download_assets`).
- **Последствия:** OOM/диск (см. `PERF-005`, `ARCH-001`).
- **Рекомендация:** лимиты по размеру на уровне клиента.

---

## 5. Security Findings

### SEC-001 — P1: ANSI/control-инъекция в терминал из данных GitHub (заголовки, тела, логи, имена)
- **Файл:** `crates/rtools/src/github/format.rs` (рендереры: `actions_job_logs` `:1506-1565`,
  `error()` `:593-602`, issue/pr/release/tag рендереры), отсутствие санитизации по всему `github/format.rs`
  (`grep sanitize|strip_ansi|control` → пусто).
- **Описание:** текст из API (заголовки/тела issue, PR, комментарии, имена workflow/job,
  строки логов `job logs`, сообщения ошибок API `message`) печатается как есть; в
  `actions_job_logs` строки лога выводятся `content.lines()` без удаления escape-последовательностей.
  `Color::auto` отключает только собственные цвета (`NO_COLOR`), но не чужой ANSI.
- **Воспроизведение:** mock: issue с `title: "\u{1b}[2J\u{1b}[31mFAKE"` → `rtools git issue view`
  выводит escape-последовательности в терминал; аналогично `job logs` с ANSI в логе.
- **Последствия:** подмена экрана/буфера обмена (OSC 52), скрытие вывода, фишинг при
  просмотре issue/PR/логов из недоверенных репозиториев.
- **Рекомендация:** санитизировать вывод (заменять/вырезать C0/C1 control-символы, кроме
  `\n`/`\t`, либо опционально `--color-log`), особенно в `actions_job_logs`, `error()`,
  заголовках/именах.

### SEC-002 — P2: Токен в plain `String` и `GitHubClient` (клонируется, не зачищается)
- **Файл:** `crates/rtools/src/github/client.rs:39` (`token: Option<String>`), `:116-118`
  (`for_streaming` клонирует), `config.rs:230-232` (`token_value` → `String`).
- **Описание:** `secrecy::SecretString` используется в конфиге, но при сборке клиента
  токен копируется в обычный `String` и хранится в `GitHubClient`; `Clone`/`for_streaming`
  дублируют его.
- **Последствия:** токен может остаться в памяти дольше необходимого, в core dump/логах
  (теоретически; `Debug` не реализован).
- **Рекомендация:** хранить `SecretString`/`Secret<Vec<u8>>` в клиенте, не выводить через
  `Debug`, минимизировать копии.

### SEC-003 — P2: `token_env` может указывать на любую переменную окружения, включая не-токены; ошибка парсинга конфига выводит детали
- **Файл:** `crates/rtools/src/github/config.rs:132-165`, `:199-209`.
- **Описание:** `token_env` берёт значение из произвольной переменной (например, `HOME`),
  отправляя его как bearer-токен в GitHub; при ошибке TOML печатается `e` (текст ошибки
  `toml` может включать фрагмент строки/значение рядом с ошибкой, хотя сам комментарий
  утверждает обратное).
- **Воспроизведение:** `github.toml` с `token_env = "HOME"` → заголовок `Authorization:
  Bearer <$HOME>` уходит в запрос; `github.toml` с синтаксической ошибкой в строке токена →
  warning с фрагментом значения.
- **Последствия:** утечка значения произвольной env-переменной на GitHub (сеть — GitHub,
  но всё же); возможная утечка токена в stderr/логах.
- **Рекомендация:** ограничить `token_env` (например, только имена, содержащие `TOKEN`),
  не печатать `e` целиком (или только номер строки/колонки), проверять формат токена.

### SEC-004 — P2: `warn_if_world_readable` только предупреждает; права на конфиг не проверяются
- **Файл:** `crates/rtools/src/github/config.rs:211-224`.
- **Описание:** файл `github.toml` с правами 0644 (токен читаем группой/другими) лишь
  вызывает warning в stderr; при `--quiet` (?) warning всё равно печатается (eprintln
  без проверки quiet), а чтение продолжается.
- **Последствия:** токен доступен другим пользователям системы.
- **Рекомендация:** сохранить warning (или усилить до ошибки при `deny`-режиме);
  проверить, что предупреждение не подавляется и печатается один раз.

### SEC-005 — P3: `parse_remote_url` принимает `http://` и `git://` (небезопасные схемы) и `ssh.github.com`
- **Файл:** `crates/rtools/src/github/repo.rs:66-120`.
- **Описание:** `http://github.com/o/r.git` и `git://...` принимаются наравне с `https`/`ssh`;
  `ssh.github.com` (порт 443) принимается как GitHub-хост.
- **Последствия:** не влияет на токен (токен в API-запросы), но нормализация remote не
  предупреждает о небезопасной схеме; `git://` не поддерживается GitHub.
- **Рекомендация:** предупреждать/отклонять `http://`/`git://` (или явно документировать).

### SEC-006 — P3: `owner`/`name` не валидируются на допустимые символы (path traversal/пробелы)
- **Файл:** `crates/rtools/src/github/repo.rs:41-59` (`parse_slug`), `:102-112` (`parse_remote_url`);
  использование в `repo_path` (`issue.rs:282` и др.) без URL-кодирования.
- **Описание:** `--repo "../x"` или `"a b/c"` принимается; `owner`/`name` подставляются в
  путь `/repos/{owner}/{name}` как есть.
- **Воспроизведение:** `parse_slug("a b/c d")` → `Ok`; запрос уходит на
  `/repos/a b/c d/...` (reqwest закодирует пробелы, но `..`/`?`/`#` — нет).
- **Последствия:** некорректные запросы, потенциальная инъекция query/fragment через `#`/`?`.
- **Рекомендация:** валидировать `owner` (`[A-Za-z0-9-]`, не начинается/не заканчивается `-`)
  и `name` (`[A-Za-z0-9._-]`, не `.`/`..`), кодировать сегменты.

### SEC-007 — P3: `validate_tag` в releases принимает любые строки (не использует `validate_tag_name`)
- **Файл:** `crates/rtools/src/github/releases/operations.rs:41-50`; `tags/types.rs:200`
  (`validate_tag_name`) используется в `validation.rs:50`, но не в `create`/`edit`/`publish`/`delete`.
- **Последствия:** некорректные имена тегов уходят в URL/тело; `encode_ref_name` в
  `tags` кодирует сегменты, а `releases` использует `tag` в query (`/releases/tags/{tag}`).
- **Рекомендация:** применять `validate_tag_name` в `releases` единообразно.

### SEC-008 — P3: `parse_confirm_strict` / подтверждения: проверка на `yes` только в нижнем регистре? (проверено — ок) и `--yes` для `--auto`
- **Файл:** `cli/pr.rs` (`merge_cmd`), `cli/actions.rs:582-630`.
- **Наблюдение:** подтверждения реализованы корректно (в TTY — точное `yes`, не-TTY без
  `--yes` → exit 2 до запроса; `--auto` merge не требует подтверждения — это осознанное
  решение, но стоит отметить в docs). Дефектов не найдено; фиксируется как проверенное.

---

## 6. GitHub API Compatibility

Проверено по актуальной документации GitHub (REST `apiVersion=2022-11-28`):

| Эндпоинт в коде | Документация GitHub | Статус |
|---|---|---|
| `GET /repos/{o}/{r}` (`operations.rs:226`) | 200/301/403/404; `owner`, `repo` | Совпадает |
| `DELETE /pulls/{n}/requested_reviewers` с body `{"reviewers": [...]}` (`pr/mod.rs`) | Body `reviewers`, `team_reviewers` | Совпадает |
| `POST /actions/runs/{id}/rerun` / `rerun-failed-jobs` | 201, body `enable_debug_logging` | Совпадает |
| `POST /actions/runs/{id}/cancel` | 202/409 | Совпадает (409 → Conflict) |
| `DELETE /actions/runs/{id}` | 204 | Совпадает |
| `POST /actions/workflows/{id}/dispatches` (`{ref, inputs}`) | 204 | Совпадает (см. `API-004` о 204/пустом теле) |
| `PUT /actions/secrets/{name}` `{encrypted_value, key_id}` | 201/204 | Совпадает |
| `GET/DELETE /actions/secrets/{name}`, `GET /actions/secrets/public-key` | 200/204 | Совпадает |
| `GET/POST/PATCH/DELETE /actions/variables` | 200/201/204/204 | Совпадает (см. `API-003` про `per_page`) |
| `POST /releases/{id}/assets?name=` | 201/422; upload host `uploads.github.com` | **Отклонение см. API-001** |
| `GET /releases/assets/{id}` c `Accept: application/octet-stream` | 200 или 302 | Совпадает |
| `DELETE /releases/assets/{id}` | 204/404 | Совпадает |
| `GET /releases/tags/{tag}`, `PATCH /releases/{id}` (`draft:false`, `make_latest`) | Совпадает | Совпадает |
| `POST /git/tags`, `POST /git/refs`, `DELETE /git/refs/tags/{ref}` | Совпадает | Совпадает (см. `API-002` неатомарность) |
| GraphQL `enablePullRequestAutoMerge` / `disablePullRequestAutoMerge` / `markPullRequestReadyForReview` / `convertPullRequestToDraft` | Мутации существуют | Совпадает (проверено по имени; поля `owner/name/pullRequestNumber` — стандартные) |
| `GET /commits/{sha}/check-runs` `{total_count, check_runs}` и `/commits/{sha}/status` `{state, statuses}` | Совпадает | Совпадает, но см. `API-005`/`API-006` |
| `GET /search/issues` | `per_page` max 100 | Совпадает |
| `GET /repos/{o}/{r}/actions/runs` | до 1000 результатов при фильтрах | Учтено в `API-007` |

### API-001 — P1: Загрузка release-ассета идёт на `api.github.com`, а не на `uploads.github.com`
- **Файл:** `crates/rtools/src/github/releases/assets.rs:342-352`.
- **Описание:** код собирает `{api_base}/repos/{o}/{r}/releases/{id}/assets?name=...`, т.е.
  `https://api.github.com/...`. Документация GitHub: «endpoint you call to upload release
  assets is specific to your release; use the `upload_url` returned in the response of
  Create a release» (в примере — `https://uploads.github.com/repos/OWNER/REPO/releases/RELEASE_ID/assets?name=...`).
  Поле `upload_url` уже есть в типах (`releases/types.rs:67`, `:201`, `:226`), но не
  используется.
- **Воспроизведение:** реальный вызов `rtools git release upload` на `api.github.com` —
  по документации должен вернуть 404/не принять upload; wiremock-тесты проверяют только
  `api_base`-путь.
- **Последствия:** загрузка ассетов в реальном GitHub может не работать.
- **Рекомендация:** использовать `upload_url` из ответа release (подставляя `name`),
  fallback — `https://uploads.github.com` (или производный хост от `api_base` для
  GitHub Enterprise), не слать `Authorization` на чужой хост без проверки.

### API-002 — P2: Аннотированный тег создаётся двумя запросами без компенсации (orphan tag object)
- **Файл:** `crates/rtools/src/github/tags/operations.rs` (`create`).
- **Описание:** `POST /git/tags` → `POST /git/refs`; при ошибке второго первый объект
  остаётся «висячим» в репозитории (не отображается в `/tags`, но занимает объект).
- **Рекомендация:** документировать или best-effort `DELETE` (GitHub не удаляет объекты
  git, так что только документировать; можно сначала создать lightweight ref и т.п. —
  невозможно). Приемлемо как задокументированное ограничение.

### API-003 — P3: `list_variables`/`list_secrets` запрашивают `per_page=100`, а документация variables указывает max 30
- **Файл:** `crates/rtools/src/github/actions/variables.rs:84`, `secrets.rs:929`.
- **Описание:** документация GitHub для `GET /repos/{o}/{r}/actions/variables` (и
  organization-variables) указывает `per_page` max 30 (default 10). GitHub обычно
  клампит до максимума (вернёт 30), и цикл корректен (проверка `received < 100` —
  `variables.rs:90` — тогда ошибочно остановится после первой страницы из 30!).
- **Воспроизведение:** 50 переменных: первая страница вернёт 30 (`received < 100` → break),
  остальные 20 не будут прочитаны.
- **Последствия:** неполный список переменных (и, если сервер клампит secrets, тоже).
- **Рекомендация:** для variables использовать `per_page=30` и условие `received < 30`
  (или ориентироваться на `total_count`/`Link`), для secrets проверить фактический лимит.

### API-004 — P3: `trigger_workflow` ожидает JSON-тело у `204 No Content` (комментарий противоречит коду)
- **Файл:** `crates/rtools/src/github/actions/dispatch.rs:420-430`, `client.rs:306-320`.
- **Описание:** `send_with_body` читает `resp.bytes()` и игнорирует; для 204 это ок, но
  комментарий говорит о `send_no_content`.
- **Последствия:** нет функциональных; косметика.

### API-005 — P2: `checks_for_ref` читает только первые 100 check-runs (без пагинации) и молча проглатывает ошибки
- **Файл:** `crates/rtools/src/github/pr/checks.rs:168-200` (`:183-193`).
- **Описание:** `GET /commits/{sha}/check-runs?per_page=100` без `get_paginated`; оба вызова
  `.unwrap_or_default()` → при 403/500/сети возвращается пустой набор, `overall_state: "none"`.
  Это влияет и на `release validate --require-ci` (`releases/validation.rs` использует
  `checks_for_ref`).
- **Воспроизведение:** mock `check-runs` → 500 → `pr checks` рапортует `total: 0, state: "none"`,
  `release validate --require-ci` получает warning/error в зависимости от флага, но не
  различает «нет checks» и «не удалось получить».
- **Последствия:** ложный «нет CI»; на коммитах с >100 check-runs часть теряется.
- **Рекомендация:** использовать `get_paginated_objects` по envelope `check_runs`; пробрасывать
  ошибки (или возвращать явный `error`-статус), не маскировать под «none».

### API-006 — P2: `diagnose` и `release notes` молча проглатывают ошибки списков
- **Файл:** `crates/rtools/src/github/actions/diagnostics.rs:740` (`job_payloads(...).unwrap_or_default()`),
  `crates/rtools/src/github/releases/notes.rs:660-667` (`get_paginated(...).unwrap_or_default()`).
- **Описание:** при ошибке получения jobs/PRs результат пустой, диагноз/notes строятся
  как будто данных нет.
- **Воспроизведение:** mock `/actions/runs/{id}/jobs` → 500 → `diagnose` возвращает пустой
  анализ без ошибки; mock `/pulls` → 500 → `release notes generate` без PR-секции.
- **Последствия:** неполный/неверный результат без сигнала об ошибке.
- **Рекомендация:** пробрасывать ошибку (или добавлять `warnings` в JSON).

### API-007 — P2: `actions runs list` с клиентскими фильтрами не учитывает лимит 1000 результатов GitHub на поисковые параметры
- **Файл:** `crates/rtools/src/github/actions/runs.rs:122-230`.
- **Описание:** при `status`/`created`/`branch`/`actor` GitHub возвращает максимум 1000
  результатов; клиентская пагинация завершится раньше и не сообщит об усечении.
- **Последствия:** неполные списки для больших репозиториев.
- **Рекомендация:** документировать ограничение или добавлять warning при достижении 1000.

### API-008 — P3: `list_workflows` читает только первую страницу (per_page=100) и `resolve_workflow` не видит workflow за её пределами
- **Файл:** `crates/rtools/src/github/actions/workflows.rs:388`, `resolve_workflow`.
- **Описание:** `GET /actions/workflows?per_page=100` без пагинации; при >100 workflow
  (включая динамические) часть не резолвится по имени.
- **Последствия:** `workflow view/enable/disable`, `run trigger` не найдут workflow.
- **Рекомендация:** использовать `get_paginated_objects`.

### API-009 — P3: `repo info` не маппит `Conflict` в exit 2 (в отличие от `Session::fail`)
- **Файл:** `crates/rtools/src/cli/github.rs` (`repo_info_cmd`).
- **Описание:** маппит только Validation/NotFound → 2, остальное → 1; Conflict (маловероятен
  для GET) → 1, что расходится с общей таблицей exit codes.
- **Последствия:** косметика/консистентность.

### API-010 — P3: `ping()` считает 5xx/Decode/RateLimited успехом
- **Файл:** `crates/rtools/src/github/operations.rs:114-122`.
- **Описание:** doc: «only transport errors or 5xx fail», но код возвращает `Ok` для
  `Api { status: 5xx }`, `Decode`, `RateLimited` (только `Network`/`Timeout` — ошибка).
- **Воспроизведение:** mock `GET /` → 503 → `ping()` → `Ok(())`; `github check` сообщает
  «API reachable».
- **Последствия:** ложноположительная проверка доступности.
- **Рекомендация:** `Err` для 5xx и `Decode`, `Ok` для 4xx (401/403/404 доказывают связность).

### API-011 — P3: `release create` отклоняет `--generate-notes` вместе с `--notes`/`--notes-file` — корректно; `make_latest`/`draft` проверены — ок
- **Файл:** `crates/rtools/src/github/releases/operations.rs`.
- **Наблюдение:** поведение соответствует GitHub API (взаимоисключающие параметры). Дефектов нет.

---

## 7. Pagination Analysis

### PAG-001 — P1: В page-режиме (`--page N`) `items.truncate(limit)` при `limit == 0` возвращает пустой список
- **Файл:** `github/issue.rs:361-368` (list), `:666-674` (search), `github/label.rs:74-80`,
  `github/milestone.rs:80-87`, `github/comment.rs:92-99`.
- **Описание:** `Vec::truncate(0)` очищает страницу. При этом CLI позволяет `--page 2
  --limit 0` (и `label list`/`milestone list` имеют default `limit = 0`), а docs
  `docs/Tools/Git.md:473` обещает «`--limit 0` загружает все страницы» (в том числе с `--page`).
- **Воспроизведение:** `rtools git issue list --page 1 --limit 0` → пустой вывод (запрос
  выполняется, но результат обрезается до 0); `rtools git label list --page 1` (limit=0 по
  умолчанию) → пустой список.
- **Последствия:** молчаливые пустые результаты; противоречие документации.
- **Рекомендация:** не обрезать при `limit == 0` (и трактовать `--limit 0` как «вся
  страница» или запретить сочетание `--page` + `--limit 0` с exit 2). Привести
  `label`/`milestone`/`comment`/`issue search` к единой семантике (`pr list` page-режим не
  обрезает, `runs list` — тоже).

### PAG-002 — P2: Пагинация пересобирает query по `page=` из `Link`, а не использует `next` URL целиком
- **Файл:** `crates/rtools/src/github/client.rs:464-619` (`get_paginated_with`,
  `get_paginated_objects_page`), `:707-740` (`parse_next_link`, `extract_page_param`).
- **Описание:** из `Link: <...?page=2&per_page=100>; rel="next"` берётся только `page=`;
  если сервер меняет другие параметры (курсор, `since`, `before`) или выдаёт `Link` без
  `page=`, клиент инкрементирует `page + 1` сам. `parse_next_link` требует точного
  `rel="next"` в кавычках и делит по запятой.
- **Последствия:** для эндпоинтов с cursor-пагинацией (если GitHub их введёт/использует)
  пагинация сломается; для текущих REST-эндпоинтов GitHub (page-based) работает.
- **Рекомендация:** следовать `next` URL как есть (с проверкой, что он на том же хосте и
  в пределах `api_base`), с fallback на `page+1`.

### PAG-003 — P2: `MAX_PAGES = 1000` молча обрезает длинные списки без предупреждения
- **Файл:** `crates/rtools/src/github/client.rs:516`, `:580`.
- **Описание:** при 1000 страницах цикл завершается без ошибки/сигнала.
- **Последствия:** неполные данные без уведомления (100k+ элементов).
- **Рекомендация:** возвращать признак усечения или логировать warning.

### PAG-004 — P2: `issue search` реализует свою пагинацию в обход `Link` (фиксированный `page += 1`, условие `count < 100`)
- **Файл:** `crates/rtools/src/github/issue.rs:676-700`.
- **Описание:** собственный цикл с `per_page = limit.clamp(1,100)`; если `limit < 100`
  (например, `--limit 30`), `count < 100` может быть истинно уже на первой странице
  (GitHub вернёт до 30) — но `all.len() >= max` сработает раньше; при `limit == 0` —
  `per_page=100`. Не использует `Link`, не обрабатывает `incomplete_results`.
- **Последствия:** расхождение с общей пагинацией; игнорируется флаг `incomplete_results`
  Search API (частичный результат при таймауте поиска).
- **Рекомендация:** использовать общий хелпер и учитывать `incomplete_results`.

### PAG-005 — P2: `tag list` — N+1 запросов (для каждого тега `resolve_tag` = 1–3 запроса)
- **Файл:** `crates/rtools/src/github/tags/operations.rs:170-225`.
- **Описание:** после `GET /tags` для каждого тега вызывается `resolve_tag` →
  `GET /git/ref/tags/{name}` + `GET /git/tags/{sha}` (для annotated) + `GET /git/commits/{sha}`.
  Для 100 тегов — до 300 запросов.
- **Последствия:** медленно, расход rate-limit (5000/час для PAT — 100 тегов ≈ 300
  запросов), ошибки enrichment маскируются как lightweight (осознанно, но незаметно).
- **Рекомендация:** ограничить обогащение (`--no-enrich`/лимит), кэшировать, использовать
  поля из `/tags` (commit sha/subject) без дополнительных запросов для lightweight.

### PAG-006 — P3: `list_workflows` делает полную пагинацию всех runs и YAML на каждый workflow
- **Файл:** `crates/rtools/src/github/actions/workflows.rs:353-395`, `:456-492`.
- **Описание:** `latest_runs_by_workflow` пагинирует все runs репозитория (может быть
  тысячи) и затем для каждого workflow запрашивает YAML (best-effort).
- **Последствия:** тяжело для больших репозиториев.
- **Рекомендация:** запрашивать последний run по `GET /actions/workflows/{id}/runs?per_page=1`.

### PAG-007 — P3: `pr files`/`pr commits`/`release assets`/`release notes` — лимиты и пагинация
- **Файл:** `github/pr/mod.rs` (`files`/`commits` через `get_paginated`), `releases/assets.rs`
  (`delete_asset` — `get_paginated` без лимита), `releases/notes.rs:660-667` (cap 500 PR).
- **Наблюдение:** `closed_prs_in_range` ограничен 500 PR и молча усекается для больших
  релизов; `pr diff` загружает все файлы PR.
- **Рекомендация:** предупреждать при усечении 500; для `diff` учесть `--max-bytes` на этапе
  загрузки (см. `PERF-004`).

---

## 8. Error Handling Analysis

### ERR-001 — P1: `403` с rate-limit заголовками → `RateLimited` (дубль `HTTP-001`, см. §4)
- **Файл:** `client.rs:666-703`, `error.rs:68-80`. См. `HTTP-001`.

### ERR-002 — P1: Молчаливые `unwrap_or_default()`/`.ok()` превращают ошибки API в пустые данные
- **Файл:** `pr/checks.rs:183-193`, `actions/diagnostics.rs:740`, `releases/notes.rs:666`,
  `pr/mod.rs:661-669` (`view_payload(...).unwrap_or_default()`), `tags/operations.rs:135`
  (`get_commit(...).ok().flatten()`), `releases/notes.rs:389` (peel annotated best-effort),
  `actions/workflows.rs:478` (`set_enabled` re-read `.unwrap_or_else`), `releases/assets.rs:358`
  (`find_asset_by_id(...).ok().flatten()`).
- **Описание:** ошибка (сеть/403/500/Decode) приравнивается к «данных нет» или «пустой
  список»; в `pr edit --reviewers` (см. `ERR-003`) это приводит к неверной мутации.
- **Воспроизведение:** см. `API-005`, `API-006`; `tags` `get_commit` 500 → тег без
  `commit_subject`; `workflows set_enabled` — `view` после PATCH возвращает fallback.
- **Последствия:** тихая деградация, неверные решения (validate/checks/reviewers), ложные
  «успехи».
- **Рекомендация:** различать «не найдено/пусто» и «ошибка»; для best-effort — явные
  `warnings` в JSON и/или stderr; для критичных путей (checks, validate, edit) — `Err`.

### ERR-003 — P1: `pr edit --reviewers` при ошибке получения текущих ревьюеров перезаписывает список всех ревьюеров
- **Файл:** `crates/rtools/src/github/pr/mod.rs:655-675`.
- **Описание:** `current = self.view_payload(...).map(...).unwrap_or_default()`; при ошибке
  `current` пуст → `to_remove` пуст, `to_add` = все запрошенные; при этом существующие
  ревьюеры не удаляются, но если пользователь хотел заменить список (например, `--reviewers
  alice`), старые остаются, а новых добавляются поверх; хуже — при ошибке GET после
  успешного DELETE/POST состояние непредсказуемо (см. ниже).
- **Воспроизведение:** mock `GET /pulls/1` → 500 (на этапе чтения текущих ревьюеров) →
  `POST /requested_reviewers` с `alice` (даже если alice уже запрошен).
- **Последствия:** неверное состояние ревьюеров; лишние уведомления.
- **Рекомендация:** пробрасывать ошибку `view_payload` (не маскировать), выполнять
  add/remove только после успешного чтения.

### ERR-004 — P2: Классификация статусов: `410`, `405`, `429` без заголовков, `5xx` → `Api` (exit 1), хотя часть — конфликты/валидация
- **Файл:** `crates/rtools/src/github/error.rs:68-80`, `:100-110` (`From<GitHubError> for ToolError`).
- **Описание:** 410 (удалённый ресурс, например expired logs обрабатывается отдельно),
  405, 429 без `Retry-After`/rate-заголовков (GitHub всегда шлёт для secondary limit?
  может не шлёт) → `Api`. 422/409/404 корректно.
- **Последствия:** неверный exit code для 429 без заголовков (1 вместо rate-limit сообщения),
  но не критично.
- **Рекомендация:** `429` всегда `RateLimited`; 410 → `NotFound` (кроме специальных случаев).

### ERR-005 — P2: `map_error_response` теряет не-JSON тело ошибки (fallback — canonical reason)
- **Файл:** `crates/rtools/src/github/client.rs:198-214`, `parse_error_message` `:641-660`.
- **Описание:** если тело не JSON (`{"message": ...}`), возвращается `"Not Found"`/`"error"`,
  полезная информация (HTML/текст) теряется; при этом текст тела не логируется.
- **Последствия:** менее информативные ошибки (например, прокси/502 HTML).
- **Рекомендация:** обрезанный (N символов) текст тела как fallback, с санитизацией.

### ERR-006 — P3: `Session::fail` печатает ошибку через `formatter.error` (с цветом для 403/409), `--quiet` подавляет; `open_session` — exit 1 для конфига/репо
- **Файл:** `cli/github.rs` (`Session::fail`, `open_session`), `cli/mod.rs` (`EXIT_CODE_HELP`).
- **Наблюдение:** соответствует документированной таблице exit codes (`docs/Tools/Git.md:631-647`).
  Проверено, дефектов нет, кроме `HTTP-001` (403 → RateLimited → exit 1 вместо 2).

---

## 9. Output Consistency

### OUT-001 — P1: Текстовый вывод не санитизирует управляющие символы/ANSI из данных GitHub (дубль `SEC-001`, см. §5)
- **Файл:** `github/format.rs` (все текстовые рендереры; `actions_job_logs:1506-1565`, `error:593-602`).

### OUT-002 — P2: Разная семантика `--limit` в page-режиме и `--page` в разных командах
- **Файл:** `issue.rs:366`, `:674`, `label.rs:79`, `milestone.rs:85`, `comment.rs:97`
  (truncate(limit), `limit=0` → пусто) vs `pr/mod.rs:220-234` (page-режим без truncate,
  `limit` = per_page) vs `actions/runs.rs:122-146` (`limit=0` → per_page=100) vs
  `releases/operations.rs:82-106` (`limit=0` → per_page=100, non-page truncate только если limit>0).
- **Последствия:** пользователь получает разные результаты при одинаковых флагах; см. `PAG-001`.
- **Рекомендация:** единая семантика: `--limit N` — максимум элементов; `--page N` — одна
  страница; `--limit 0` — без лимита (в page-режиме — вся страница).

### OUT-003 — P2: `resolve_format` хардкодит сообщение «git issue» для pr/actions/release/tag
- **Файл:** `crates/rtools/src/cli/github.rs:783-793`.
- **Описание:** `--format csv|ndjson` для `rtools git pr list` выводит
  `--format csv|ndjson is not supported for 'git issue'`.
- **Последствия:** неверное сообщение об ошибке (косметика, но вводит в заблуждение).
- **Рекомендация:** передавать имя подкоманды.

### OUT-004 — P3: JSON-контракты различаются по именованию/наличию `next_page`
- **Файл:** `actions/runs.rs:218-224` (`next_page` на каждом элементе), `pr` page-режим
  (`get_page` → `next_page` не отдаётся в JSON), `issue`/`label`/`milestone`/`comment`
  (page-режим не отдаёт `next_page`), `release list` (page-режим без `next_page`).
- **Описание:** только `runs list` сообщает `next_page`; остальные page-режимы его теряют
  (хотя `get_page` его возвращает).
- **Последствия:** несогласованность CLI/JSON между командами.
- **Рекомендация:** добавить `next_page` (или единый конверт) для всех page-режимов.

### OUT-005 — P3: Цвет/`--pretty`/`--json`
- **Наблюдение:** `Session::emit` (`--json` перекрывает `--format`; `--pretty` работает с
  обоими), `Color::auto` (TTY && !NO_COLOR) — согласовано с docs. Проверено, дефектов нет.

### OUT-006 — P3: `date_short` берёт `s.get(..10)` (байтовый срез)
- **Файл:** `github/format.rs` (`date_short`).
- **Описание:** если API вернёт не-ASCII/короткую строку, `get(..10)` вернёт `None` (безопасно,
  fallback), но при строке <10 байт показывается исходная. Безопасно (не паника).
- **Последствия:** нет. Наблюдение.

---

## 10. Performance Results

Бенчмарки не запускались (режим аудита); ниже — статический анализ запросов по коду.

| Операция | Запросов | Наблюдение | ID |
|---|---|---|---|
| `git tag list` (N тегов) | 1 + N×2..3 | N+1, до 300 запросов на 100 тегов | `PAG-005` |
| `git issue label --remove-label a --remove-label b` / `assign` | по 1 на элемент + view | N запросов | `ARCH-006` |
| `git actions workflow list` | 1 + все страницы runs + W×YAML | тяжёлая пагинация | `PAG-006` |
| `git actions workflow enable/disable` | view + PATCH + view + все runs + YAML | перегрузка | `PAG-006` |
| `git actions run diagnose` | run + jobs + по логу на failing job (буферизация целиком) | память ∝ размеру лога | `PERF-005` |
| `git actions job logs` | GET bytes целиком → slice | лимит `max_bytes` применяется после загрузки | `PERF-005` |
| `git release notes generate` | compare ×2 + до 5 страниц PR + compare | дублирующий запрос compare | `PERF-003` |
| `git release upload` (K файлов) | K × (release lookup + assets list + [DELETE] + upload + asset list) + K×`for_streaming` (новый пул) | нет переиспользования соединений | `HTTP-004` |
| `git release download` (K файлов) | 1 assets list + K stream (общий streaming-клиент) | нет лимита размера | `ARCH-001` |
| `git pr diff` | PR + все файлы (страницы) | без раннего `--max-bytes` | `PERF-004` |
| `git pr checks` | PR + check-runs (1 стр.) + status | >100 check-runs теряются | `API-005` |
| `git pr create` | POST PR + PATCH issues + POST reviewers + GET PR | 4 запроса + возможные повторы | `ARCH-003` |

### PERF-001 — P1: `for_streaming()` создаёт новый `reqwest::Client` (новый пул соединений) на каждый upload
- **Файл:** `client.rs:86-118`, `releases/assets.rs:342`.
- **Описание:** см. `HTTP-004`. Для каждого файла при `release upload` создаётся клиент,
  TLS-сессия, пул — нет keep-alive между загрузками.
- **Последствия:** задержка на файл, лишние TLS handshake, отсутствие общего таймаута.
- **Рекомендация:** переиспользовать один streaming-клиент (поле в `GitHubClient`).

### PERF-002 — P2: `release notes generate` выполняет compare дважды
- **Файл:** `releases/notes.rs:456-485`.
- **Описание:** первый `get_json::<GhCompare>` (`:461`), затем повторный
  `get_json::<serde_json::Value>` (`:478-482`) для `pulls`; результат второго — best-effort.
- **Последствия:** лишний тяжёлый запрос compare.
- **Рекомендация:** один запрос + десериализация в структуру, содержащую и commits, и pulls
  (или используйте `serde_json::Value` один раз).

### PERF-003 — P2: `closed_prs_in_range` ограничен 500 PR без предупреждения
- **Файл:** `releases/notes.rs:660-667`.
- **Описание:** `Some(500)` в `get_paginated`.
- **Последствия:** неполный changelog для крупных релизов.
- **Рекомендация:** предупреждать/делать настраиваемым.

### PERF-004 — P2: `pr diff` загружает все файлы PR целиком до применения `--max-bytes`
- **Файл:** `github/pr/mod.rs` (`diff`), `cli/pr.rs` (`--max-bytes`).
- **Описание:** патчи собираются из всех файлов (`get_paginated`), затем `format` режет по
  `max_bytes`.
- **Последствия:** память/время для огромных PR.
- **Рекомендация:** остановить сборку после превышения `max_bytes` (с маркером).

### PERF-005 — P2: `job logs`/`diagnose` загружают полный лог в память до применения `max_bytes`
- **Файл:** `actions/logs.rs:150-200` (`fetch_job_log_text` → `get_bytes`), `actions/diagnostics.rs`.
- **Описание:** `get_bytes` читает всё тело; `slice_log` применяет лимит после; `diagnose`
  может качать логи нескольких job'ов.
- **Последствия:** OOM на логах в десятки/сотни МБ.
- **Рекомендация:** потоковое чтение с ранней остановкой после `max_bytes` (для `--grep`
  нужно читать дальше, но с общим лимитом; либо явный флаг).

### PERF-006 — P3: `list_workflows` / `latest_runs_by_workflow` — см. `PAG-006`.
### PERF-007 — P3: `tag list` — см. `PAG-005`.

---

## 11. Testing Results

### Запуск (без изменений исходников, последовательно)

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | exit 0 |
| `cargo check --workspace` | OK (3 предупреждения манифеста) |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 (15 предупреждений манифеста) |
| `cargo test --workspace` | **1256 passed, 0 failed, 3 ignored**, 87 наборов |
| `bash scripts/docs-lint.sh --strict` | exit 0 (errors=0, warnings=0) |
| `bash scripts/docs-lint.sh --self-test` | ok |

Детализация GitHub-тестов:

| Файл | Тестов |
|---|---|
| `tests/github_actions.rs` | 26 |
| `tests/github_actions_cli.rs` | 18 |
| `tests/github_issues.rs` | 90 |
| `tests/github_issues_cli.rs` | 67 |
| `tests/github_pr.rs` | 37 |
| `tests/github_pr_cli.rs` | 35 |
| `tests/github_releases.rs` | 57 |
| `tests/github_releases_cli.rs` | 39 |
| `tests/github_tags.rs` | 24 |
| unit-тесты в `src/github/**` | 94 |
| unit-тесты в `src/cli/*.rs` (включая `cli/github.rs`: 26, `cli/pr.rs`: 7) | — |
| help-снимков `help_git_*.txt` | 132 (все группы покрыты) |

### TEST-001 — P2: Нет тестов на P1-дефекты (регрессионные пробелы)
- **Файл:** `tests/github_*.rs`.
- **Описание:**
  - нет теста на 403 **с** `X-RateLimit-Reset`/`X-RateLimit-Remaining` (есть только 403 без
    заголовков: `github_tags.rs::delete_maps_403_forbidden`);
  - нет теста на `--page` + `--limit 0`;
  - нет теста на ошибку `view_payload` в `pr edit --reviewers`;
  - нет теста на `checks_for_ref` при ошибке check-runs/status;
  - нет теста на невалидный JSON в `send_json_opt`/`send_json_or_empty`;
  - нет теста на `ping()` при 5xx;
  - нет теста на ANSI в заголовках/логах;
  - нет теста на `upload_asset` против хоста `uploads.github.com` (все — на `api_base`).
- **Последствия:** дефекты не ловятся CI.
- **Рекомендация:** добавить wiremock-тесты на каждый P1 до/вместе с исправлением.

### TEST-002 — P3: CLI-тесты зависят от `RTOOLS_GITHUB_CONFIG=/nonexistent-config` и `NO_COLOR=1`
- **Файл:** `tests/github_*_cli.rs`.
- **Наблюдение:** изоляция от пользовательского конфига корректна; `NO_COLOR=1`
  подавляет цвета, поэтому тесты не проверяют цветовой вывод (в т.ч. инъекцию). Норма для
  юнит-тестов, но ограничивает покрытие `format.rs`.

### TEST-003 — P3: `wiremock`-фикстуры не моделируют rate-limit заголовки на 403 и пагинацию `check-runs`
- **Файл:** `tests/common/github_fixtures.rs`.
- **Наблюдение:** фикстуры достаточны для позитивных путей; для негативных — см. `TEST-001`.

---

## 12. Documentation Consistency

### DOC-001 — P1: `docs/Tools/Git.md` устарел в ключевых местах (таблица, «Actions и releases не входят», «github.toml содержит только токен», `--limit 0` для `--page`)
- **Файл:** `docs/Tools/Git.md`:
  - `:3-16` — таблица инструментов не содержит `git.actions`, `git.tag`, `git.release`;
  - `:25-30` — вводный список также без actions/tag/release;
  - `:740` — «Actions и releases не входят в GitHub-интеграцию — запланированы на
    следующие версии» (при наличии разделов `:1003`, `:1309`, `:1420`);
  - `:999`, `:1305` — «Releases и AI-анализ запланированы на следующие версии (v5–v6)»
    (releases уже реализованы в v5);
  - `:1155` — «`~/.config/rtools/github.toml` содержит только токен» — команды сохранения
    токена нет, а конфиг поддерживает `token_env`/`api_base`/`repository`;
  - `:473` — «Список/поиск/комментарии с `--limit 0` загружают все страницы» — для
    `--page N --limit 0` код возвращает пустой список (`PAG-001`);
  - `:780` — «`--limit 0` (или `--page`) загружает все страницы» для PR — `--page`
    загружает одну страницу;
  - `docs/Tools/README.md:19-31` — перечислены actions/tag/release (корректно), но
    строка `git` не упоминает `git.actions.*`/`git.release.*`/`git.tag.*` как AgentTool (они
    CLI-only) — проверить формулировку.
- **Последствия:** пользователь/агент получает неверные ожидания; docs-lint не ловит
  семантику (только ссылки/флаги).
- **Рекомендация:** актуализировать разделы; синхронизировать с `PAG-001`/`OUT-002`.

### DOC-002 — P2: Недокументированная переменная `RTOOLS_GITHUB_TIMEOUT`
- **Файл:** `cli/github.rs:931-935`; `docs/Tools/Git.md` (нет упоминания).
- **Описание:** таймаут клиента (сек, по умолчанию 30) настраивается env-переменной,
  не описанной в документации.
- **Последствия:** пользователь не знает, как увеличить таймаут для медленных сетей.
- **Рекомендация:** документировать (или добавить флаг `--timeout`).

### DOC-003 — P3: `config.rs` doc противоречит коду по порядку `token_env`/файла
- **Файл:** `github/config.rs:3-7` vs `:144-162`.
- **Описание:** doc: `GITHUB_TOKEN` → `token` → `token_env`; код: `GITHUB_TOKEN` →
  `token_env` → `token`.
- **Последствия:** неверное понимание приоритета.
- **Рекомендация:** исправить doc (или код, если задумано иначе).

### DOC-004 — P3: `secrets.rs` doc про zeroize не соответствует коду (дубль `ARCH-002`).
### DOC-005 — P3: `docs/Tools/Git.md` таблица exit codes/ошибок описывает 403→RateLimited условно, а код — безусловно (см. `HTTP-001`).
### DOC-006 — P3: Аудит-отчёт зарегистрирован в `docs/README.md`.
- **Наблюдение:** отчёт добавлен в `docs/README.md` (раздел «Audits»), чтобы
  `scripts/docs-lint.sh` оставался зелёным (правило покрытия: каждый `docs/**.md` вне
  `docs/archive/` должен быть указан в `docs/README.md`). Это единственная docs-правка
  вне самого отчёта.

---

## 13. Technical Debt

| ID | Долг | Файл |
|---|---|---|
| TD-01 | Дублирование `repo_path` (7 сервисов + `comment.rs`) | см. `ARCH-008` |
| TD-02 | Дублирование `session_with_json` (4 CLI-модуля) и `parse_confirm_strict` (2) | `ARCH-009` |
| TD-03 | Хардкод `USER_AGENT_VALUE = "rtools-github-issues/0.1"` | `client.rs:20` |
| TD-04 | Хардкод версии API `2022-11-28` | `client.rs:62,94` |
| TD-05 | `RTOOLS_GITHUB_TIMEOUT` — недокументированная env | `cli/github.rs:931` |
| TD-06 | `resolve_format` хардкодит «git issue» | `cli/github.rs:791` |
| TD-07 | `repo_info_cmd` не маппит `Conflict` | `cli/github.rs` |
| TD-08 | `ping()` контракт vs код | `operations.rs:114-122` |
| TD-09 | Комментарий `send_no_content` в `dispatch.rs:425` | `actions/dispatch.rs` |
| TD-10 | Устаревшие module docs (`github/mod.rs`, `config.rs`) | см. `ARCH-010` |
| TD-11 | Ручная криптография sealed box (нет zeroize, fallback RNG) | `actions/secrets.rs` |
| TD-12 | `set_labels` мёртвый код с неатомарной логикой | `issue.rs:741-763` |
| TD-13 | `validate_tag` в releases не использует `validate_tag_name` | `releases/operations.rs:41-50` |
| TD-14 | Нет валидации `owner`/`name` | `repo.rs:41-59,102-112` |
| TD-15 | `per_page=100` для variables при документированном max 30 | `actions/variables.rs:84` |
| TD-16 | `actions/runs list` не учитывает лимит 1000 результатов GitHub | `actions/runs.rs` |
| TD-17 | `closed_prs_in_range` cap 500 без предупреждения | `releases/notes.rs:660-667` |
| TD-18 | Двойной compare-запрос | `releases/notes.rs:461,478` |
| TD-19 | `tag list` N+1 | `tags/operations.rs:170-225` |
| TD-20 | `list_workflows` 1 страница + полная пагинация runs | `actions/workflows.rs:353-395,388` |
| TD-21 | `get_bytes`/`get_stream` без лимита | `client.rs:356-392` |
| TD-22 | `for_streaming()` новый пул | `client.rs:86-118` |
| TD-23 | Нет retry/backoff | `client.rs` |
| TD-24 | Нет тестов на P1-регрессии | `tests/github_*.rs` |
| TD-25 | Устаревшие разделы `docs/Tools/Git.md` | см. `DOC-001` |

---

## 14. Recommended Improvements

### Немедленно (до v6) — блокеры
1. **HTTP-001 / ERR-001:** исправить `rate_limit_from_headers` для 403 (только
   `remaining == 0` или `retry-after` или текст `API rate limit exceeded`); добавить тест.
2. **HTTP-002 / ERR-002 / ERR-003 / API-005:** убрать молчаливые `.unwrap_or_default()` в
   `checks_for_ref`, `diagnose`, `notes`, `pr edit --reviewers`, `tags resolve_tag`,
   `workflows set_enabled`, `upload_asset` verify; пробрасывать ошибки или явные warnings.
3. **SEC-001 / OUT-001:** санитизация управляющих символов/ANSI в текстовом выводе
   (особенно `actions_job_logs`, `error()`, заголовки/имена).
4. **ARCH-001:** лимит размера при скачивании release-ассета (ранняя остановка при
   превышении `expected`/`--max-bytes`).
5. **API-001:** загрузка release-ассета через `upload_url` (или `uploads.github.com`).
6. **PAG-001:** не обрезать `limit == 0` в page-режиме; выровнять семантику `--limit`/`--page`.
7. **ARCH-005:** удалить или переписать `set_labels` (один `PATCH`/`PUT`); `API-005`
   (`checks_for_ref` — пагинация и проброс ошибок).
8. **PERF-001:** переиспользовать streaming-клиент.

### Рекомендуется (v6.x)
9. Retry с backoff для идемпотентных запросов и `Retry-After` (`HTTP-003`).
10. Следовать `next` URL из `Link` с валидацией хоста (`PAG-002`), предупреждать при
    `MAX_PAGES` (`PAG-003`).
11. `tag list` N+1 (`PAG-005`), `list_workflows` пагинация (`API-008`), `variables` per_page
    (`API-003`), `checks` пагинация (`API-005`).
12. `unlabel`/`assign`/`unassign` одним запросом (`ARCH-006`); `pr create`/`merge` —
    частичные результаты с warnings (`ARCH-003`, `ARCH-004`).
13. `pr diff`/`job logs` — ранние лимиты (`PERF-004`, `PERF-005`); один compare-запрос
    (`PERF-002`).
14. `secrets.rs`: zeroize или исправление doc; отказ от time+pid fallback (`ARCH-002`).
15. Валидация `owner/name` (`SEC-006`), `validate_tag_name` в releases (`SEC-007`),
    `token_env` allowlist/логирование (`SEC-003`), хранение токена в `SecretString` (`SEC-002`).
16. Актуализация `docs/Tools/Git.md` (`DOC-001`, `DOC-002`).

### Косметика / долг (P3)
17. `ARCH-008`/`ARCH-009` (дублирование), `ARCH-010` (module docs), `HTTP-008` (версия API),
    `OUT-003` (`resolve_format`), `OUT-004` (`next_page`), `ERR-004`/`ERR-005` (статусы/тело
    ошибок), `TEST-001`..`TEST-003` (тесты).

---

## 15. Readiness Assessment for v6

**Вердикт: `READY WITH BLOCKERS`.**

Обоснование:
- Функционально v1–v5 завершены и покрыты тестами (1256 passed, 0 failed); tooling
  (fmt/check/clippy/docs-lint) зелёное.
- **Блокеры для v6** (P1): `HTTP-001` (403→RateLimited), `HTTP-002` (молчаливое
  проглатывание JSON-ошибок), `HTTP-003` (нет retry/backoff), `SEC-001`/`OUT-001`
  (ANSI-инъекция), `ERR-002`/`ERR-003` (молчаливые ошибки + `pr edit --reviewers`),
  `API-001` (upload host), `ARCH-001` (неограниченная загрузка), `PAG-001` (`--page` +
  `--limit 0`), `PERF-001` (новый пул на upload), `DOC-001` (устаревший
  `docs/Tools/Git.md`). `API-005` (checks без пагинации и с проглатыванием ошибок) —
  P2, но настоятельно рекомендуется закрыть вместе с P1.
- **Не блокируют старт, но должны быть в плане v6/v6.x:** P2/P3 из §13/§14, в первую
  очередь `API-003` (потеря переменных при >30), `PAG-005` (N+1 tag list), `ARCH-002`
  (zeroize/RNG), `DOC-001` (устаревшая документация).

**Условие снятия `READY WITH BLOCKERS`:** закрыть P1-находки (или зафиксировать осознанный
перенос с отдельным решением) и добавить регрессионные тесты из `TEST-001`.

---

*Аудит завершён. Исправления не вносились. Любые изменения — только после отдельного
разрешения.*
