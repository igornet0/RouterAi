# GitHub Integration — Hardening v1.1 (P1 Findings Remediation)

> Отчёт о remediation 12 P1-находок аудита
> [`GITHUB_ARCHITECTURE_AUDIT.md`](GITHUB_ARCHITECTURE_AUDIT.md). Все изменения локальные
> и **не закоммичены**: `git commit`/`git push`/ветки не выполнялись, реальные мутации
> GitHub не запускались, реальные токены не использовались (все HTTP-взаимодействия — через
> in-process `wiremock`).
> Дата: 2026-12-19. HEAD: `3e3fa96`. Ветка: `main` (изменения v1–v5 + hardening v1.1 не
> закоммичены).

**Область:** `crates/rtools/src/github/**`, `crates/rtools/src/cli/{github,pr,actions,release,tag}.rs`,
интеграционные тесты `crates/rtools/tests/github_*.rs`, `docs/Tools/Git.md`, `docs/README.md`,
`docs/Tools/README.md`, `README.md`.

**Шкала приоритетов** (та же, что в исходном аудите):
- **P0** — критическая безопасность или потеря данных.
- **P1** — серьёзная ошибка API/архитектуры/корректности.
- **P2** — надёжность, производительность, сопровождаемость.
- **P3** — косметика и технический долг.

---

## 1. Executive Summary

Все **12 P1-находок** исходного аудита (`HTTP-001`/`ERR-001`, `HTTP-002`, `HTTP-003`,
`SEC-001`/`OUT-001`, `API-001`, `ARCH-001`, `PAG-001`, `ERR-002`, `ERR-003`, `PERF-001`,
`DOC-001`) **исправлены** в коде и документации, к каждой добавлены regression-тесты
(wiremock / unit / CLI). Работа сгруппирована в пять пакетов: **H1** (санитизация вывода),
**H2** (HTTP-классификация, JSON, retry/backoff), **H3** (upload host, лимит загрузки,
проброс ошибок, `pr edit --reviewers`), **H4** (пагинация `--page` + `--limit 0`),
**H5** (документация).

| Приоритет (до → после) | Кол-во | Комментарий |
|---|---|---|
| P0 | 0 → 0 | Не выявлялись |
| P1 | **12 → 0** | Все закрыты в этом пакете; см. §3 |
| P2 | 31 → 25 | Попутно закрыты `HTTP-004`/`PERF-001` (общий streaming-клиент), `API-005` (пагинация check-runs + проброс ошибок в `checks_for_ref`), `TEST-001` (regression-тесты на все 12 P1), `DOC-002` (`RTOOLS_GITHUB_TIMEOUT`), `OUT-002` (семантика page-режима зафиксирована и задокументирована); `HTTP-006` закрыт частично (allowlist хостов для `post_stream` и `Link`), `API-006` закрыт частично (критичные списки в `diagnose`/`notes` пробрасывают ошибки) |
| P3 | 29 → 29 | Вне scope этого пакета; `OUT-003`/`OUT-004` не трогались |

**Проверки (финальный последовательный прогон):**

| Команда | Exit | Результат |
|---|---|---|
| `cargo fmt --all -- --check` | 0 | Чисто |
| `cargo check --workspace` | 0 | OK; 15 строк `warning:` — только pre-existing предупреждения манифеста (неиспользуемые зависимости `async-trait`, `routerai-errors`, `schemars`, `thiserror`, `tracing-subscriber`, `tracing`, `routerai-plugin`, `routerai-skill`; поле workspace `repository`) |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 | OK; те же 15 pre-existing предупреждений манифеста (0 предупреждений по коду) |
| `cargo test --workspace` | 0 | **1302 passed, 0 failed, 3 ignored**, 87 наборов (до hardening: 1256 passed; +46 тестов). GitHub-интеграционные наборы: actions 26, actions_cli 19, issues 106, issues_cli 68, pr 42, pr_cli 36, releases 63, releases_cli 39, tags 24 = 423; unit-тесты `github::*` в `rtools` lib = 110 (lib всего 151) |
| `bash scripts/docs-lint.sh --strict` | 0 | `errors=0, warnings=0` (coverage/names/links/flags — ok) |
| `bash scripts/docs-lint.sh --self-test` | 0 | `self-test: ok` |

**Вердикт:** блокеры для v6 сняты — **0 P1**. P2/P3 из §13/§14 исходного аудита остаются
рекомендациями (см. §5).

---

## 2. Изменения по группам

### H1 — Санитизация недоверенного терминального текста (`SEC-001`/`OUT-001`)

- `crates/rtools/src/github/format.rs`: публичная функция `sanitize_terminal_text(&str) -> String`
  и приватный `clean(&str)`, через который проходит весь человекочитаемый текстовый вывод:
  - CSI (`ESC [` … final 0x40–0x7E) — вырезается целиком;
  - OSC / DCS / PM / APC / SOS (`ESC ]`, `ESC P`, `ESC ^`, `ESC _`, `ESC X`) — до `BEL`
    или `ST` (`ESC \`) либо до конца ввода;
  - двухбайтовые ESC-последовательности с промежуточными байтами 0x20–0x2F (например
    `ESC ( B`) и одиночные `ESC x`;
  - C0-контролы (кроме `\n` и `\t`), `DEL` и C1 (0x80–0x9F) заменяются на `?`; `\n` и
    `\t` сохраняются.
- `Color::wrap` санитизирует строку всегда (даже при включённом цвете — свои цвета
  добавляются после санитизации); `truncate` режет по ширине уже санитизированной строки;
  `actions_job_logs` санитизирует каждую строку лога; `error()` санитизирует
  `err.to_string()`.
- JSON (`to_json`) **не изменяется** намеренно: данные в JSON остаются сырыми
  (машинный формат, не терминал).

### H2 — HTTP-клиент: классификация 403, JSON, retry/backoff, общий streaming-клиент

- `crates/rtools/src/github/client.rs`:
  - **403 vs rate limit:** `is_rate_limited_response(status, headers, message)` — `429`
    всегда rate limit; `403` — только при `x-ratelimit-remaining == 0`, наличии
    `retry-after`, либо сообщении API `api rate limit exceeded` / `secondary rate limit`
    / `abuse detection`. `X-RateLimit-Reset` сам по себе **не** делает 403 rate limit.
    `rate_limit_from_response` учитывает тело ответа; `rate_limit_from_headers` делегирует
    с пустым сообщением (обратная совместимость сигнатуры). Обычный 403 без этих признаков
    → `GitHubError::Unauthorized { status: 403 }`.
  - **JSON:** `send_json_or_empty` — пустое/пробельное тело → `Value::Null`, невалидный
    JSON → `GitHubError::Decode("invalid JSON from GitHub API: …")`; `send_json_opt` —
    `Null` → `None`, ошибка `serde_json::from_value` → `Decode`; `decode_json` не менялся
    (невалидный JSON → `Decode`).
  - **Retry/backoff:** централизованно в `send()` — ретраятся **только `GET`**
    (`RETRY_MAX_ATTEMPTS = 3`, экспоненциальный `retry_backoff` от `RETRY_BASE_DELAY_MS = 500`
    с jitter до 250 мс, `RETRY_MAX_WAIT = 10 s`). Повторяемые: `429`, `502/503/504`,
    rate-limit `403`, транспортные connect/timeout. `Retry-After`/`retry_after_seconds`
    используются как подсказка ожидания (`retry_wait_hint`); если подсказка больше
    `RETRY_MAX_WAIT` — ошибка возвращается сразу без сна. `send_once` возвращает
    `Ok(Ok(resp)) | Ok(Err((err, hint))) | Err(err)`; `map_error_response_with_hint` →
    `(GitHubError, Option<Duration>)`. Не-GET (`POST`/`PATCH`/`PUT`/`DELETE`) и
    `graphql`/`post_stream`/`get_stream` **не ретраятся**.
  - **Общий streaming-клиент (`PERF-001`/`HTTP-004`):** поле `streaming: Arc<Client>`
    строится один раз в `build`/`build_streaming` (`build_streaming_client`, без общего
    request-timeout); `for_streaming()` клонирует `Arc` (`self.streaming.as_ref().clone()`
    + `Arc::clone`), т.е. все upload/download используют один пул соединений.
  - **`Link` и хосты:** `parse_next_link` отбрасывает не-абсолютные, не-`http(s)`, пустые
    URL и не `rel="next"`; `get_page` считает `has_next = next_page.is_some()`. Во всех
    трёх местах пагинации (`get_page`, `get_paginated_objects_page`, `get_paginated_with`)
    `next`-URL дополнительно фильтруется через `self.is_trusted_url(url)` — `Link` на
    чужой хост не выполняется.

### H3 — Upload host, лимит загрузки, проброс ошибок, `pr edit --reviewers`

- **API-001 (`assets.rs`, `client.rs`):** `GitHubClient::is_trusted_url(url)` — доверены
  хост+схема `api_base` и `https://uploads.github.com` (без порта). `post_stream` при
  абсолютном URL вне allowlist возвращает `GitHubError::Validation` **до** прикрепления
  `Authorization`. `upload_asset` берёт `release.upload_url`, режет шаблон `{...}` и
  выставляет `name=` (`build_upload_url`: сохраняет прочие query-пары, заменяет/добавляет
  `name` с URL-кодированием), проверяет `is_trusted_url`; при недоверенном/отсутствующем
  `upload_url` — fallback на `{api_base}/repos/{o}/{r}/releases/{id}/assets?name=…`.
  `find_asset_by_id` теперь возвращает `Result` (см. ERR-002).
- **ARCH-001 (`assets.rs`, `releases/types.rs`, `cli/release.rs`):**
  `ReleaseDownloadOptions.max_bytes: Option<u64>` (по умолчанию
  `DEFAULT_MAX_ASSET_BYTES = 2 GiB`; `Some(0)` — ограничение только заявленным размером;
  CLI `release download` ставит `max_bytes: None`, отдельного CLI-флага нет).
  `stream_response_to_file`: `download_limit(expected, max_bytes) = expected.min(max_bytes)`
  (или `expected` при 0); `Content-Length > limit` → `Validation` **до** создания файла;
  в потоке `written = saturating_add(...)`, при `written > limit` → `Validation`
  («download of … exceeds …; received at least … bytes; partial file removed»),
  вызывающий удаляет `.rtools-part`, итоговое имя не создаётся.
- **ERR-002:** убраны молчаливые `unwrap_or_default()`/`.ok()` в критичных путях:
  - `pr/checks.rs` `checks_for_ref`: check-runs — через `get_paginated_objects::<GhCheckRunsResponse, GhCheckRun>` +
    `?` (все страницы `Link`, ошибки пробрасываются — закрывает и `API-005`); commit status
    через `get_json(...)`: `404` от `/commits/{sha}/status` → пустой список statuses
    (`GhCombinedStatus::default()`), остальные ошибки (403/5xx/сеть/Decode) пробрасываются;
  - `actions/diagnostics.rs`: `job_payloads(...).await?`;
  - `releases/notes.rs`: `closed_prs_in_range` → `get_paginated(...).await?`;
  - `tags/operations.rs`: `get_commit(...).await?`;
  - `actions/workflows.rs`: `set_enabled` перечитывает `workflow_by_id(...).await?`;
  - `pr/mod.rs`: `edit` читает `view_payload(repo, number).await?.requested_reviewers`;
  - `releases/assets.rs`: `upload_asset` проверяет `find_asset_by_id(...).await?` (ошибка
    перечитывания после upload не проглатывается).
- **ERR-003 (`pr/mod.rs` `edit`):** при `--reviewers` сначала выполняется `GET` текущих
  requested reviewers; ошибка GET завершает команду **до** любых `POST`/`DELETE`
  `requested_reviewers` — GitHub не мутируется.

### H4 — Пагинация `--page N --limit 0` (`PAG-001`)

- `issue.rs` (list и search), `comment.rs`, `label.rs`, `milestone.rs`: в page-режиме
  `items.truncate(limit)` выполняется только `if limit > 0`; `--page N --limit 0` возвращает
  всю страницу. В обычном (не-page) режиме `limit 0` по-прежнему означает «без лимита».
- `pr list`, `releases list`, `actions runs`: в page-режиме не обрезают
  (`actions runs`: `page_mode = options.page.is_some()`, `truncate` только
  `if !page_mode && options.limit > 0`; `next_page` в JSON — только в page-режиме при
  наличии `Link`; `releases list`: `truncate` только `if options.page.is_none() && options.limit > 0`).
- `pr commits` / `pr files` (`paginate_or_page`) обрезают по `--limit` и в page-режиме
  (зафиксировано и задокументировано).
- `Link`: некорректный заголовок игнорируется, `next` на чужой хост не выполняется.

### H5 — Документация (`DOC-001`)

- `docs/Tools/Git.md` актуализирован под фактическое поведение: таблица инструментов
  (+`git.actions.*`, `git.tag.*`, `git.release.*`), вводный список и общие слои,
  пагинация `git issue`/`label`/`milestone`/`pr`/`release list`/`actions runs`, удалены
  устаревшие «Actions и releases не входят»/«запланированы v5–v6»/«содержит только
  токен», описан `pr edit` (GET до мутаций), `pr checks` (проброс ошибок, пагинация
  check-runs, 404 на status = пустой список), `RTOOLS_GITHUB_TIMEOUT` (30 с по умолчанию,
  нечисловое значение игнорируется, streaming-клиент без общего таймаута), таблица
  HTTP-ошибок и exit codes, блоки «Классификация 403», «Retry/backoff», «Пустой ответ и
  невалидный JSON», «Санитизация терминального вывода», `release upload` (`upload_url`,
  allowlist, fallback, отказ на посторонний хост), `release download` (лимит
  `min(size, max_bytes)`, `DEFAULT_MAX_ASSET_BYTES`, отсутствие CLI-флага, `Content-Length`
  → `Validation` до создания файла, превышение в потоке → удаление `.rtools-part`),
  ограничения `release`.
- `docs/Tools/README.md`, `README.md`: проверены, устаревших формулировок нет — правок не
  потребовалось.
- `docs/README.md`: добавлена ссылка на этот отчёт в секцию «Audits».

---

## 3. Повторная оценка 12 P1-находок

| Audit ID | Исходная severity | Исправлено | Изменённые файлы | Добавленные тесты | Результат проверки | Оставшиеся ограничения |
|---|---|---|---|---|---|---|
| `HTTP-001` / `ERR-001` — любой 403 с `X-RateLimit-Reset` → `RateLimited` | P1 | Да | `github/client.rs` (`is_rate_limited_response`, `rate_limit_from_response`, `rate_limit_from_headers`, `map_error_response_with_hint`, `send_once`) | unit: `plain_403_is_not_rate_limit`, `forbidden_403_with_reset_header_is_not_rate_limit`, `forbidden_403_rate_limit_requires_retry_after_or_message`, `rate_limit_detected_from_403_headers`, `rate_limit_detected_from_429`; wiremock: `http_403_forbidden_with_reset_header_is_unauthorized_not_rate_limited`, `http_rate_limit_403_with_reset`, `http_rate_limit_429_retry_after` | passed | 403 с `Retry-After` без `remaining == 0` и без текста сообщения классифицируется как rate limit (это secondary-limit признак GitHub) |
| `HTTP-002` — `send_json_opt`/`send_json_or_empty` глотают decode-ошибки | P1 | Да | `github/client.rs` (`send_json_opt`, `send_json_or_empty`) | wiremock: `http_send_json_opt_and_or_empty_reject_invalid_json`, `http_send_json_opt_accepts_empty_and_valid_bodies`, `http_malformed_json_is_decode_error` | passed | Пустое/пробельное тело намеренно считается «нет данных» (`None`/`Null`); невалидный JSON — всегда `Decode` |
| `HTTP-003` — нет retry/backoff | P1 | Да | `github/client.rs` (`send`, `send_once`, `retry_backoff`, `retry_wait_hint`, `RETRY_*`) | wiremock: `http_get_retries_transient_503_then_succeeds`, `http_get_retry_is_bounded_on_persistent_503`, `http_post_is_never_retried`, `http_get_does_not_sleep_when_retry_after_exceeds_cap`, `http_get_retries_429_with_zero_retry_after`, `http_timeout_is_reported`; unit: `retry_backoff_is_bounded`, `retry_wait_hint_respects_retry_after_and_rate_limit` | passed | Ретраятся только `GET` (неидемпотентные запросы не ретраятся); `graphql`/`post_stream`/`get_stream` не ретраятся; максимум 3 попытки, ожидание > 10 с → ошибка сразу |
| `SEC-001` / `OUT-001` — ANSI/control-инъекция в терминал | P1 | Да | `github/format.rs` (`sanitize_terminal_text`, `clean`, `Color::wrap`, `truncate`, `error`, `actions_job_logs`) | unit: `sanitize_strips_csi_and_preserves_text`, `sanitize_strips_osc_terminated_by_bel_and_st`, `sanitize_strips_two_byte_esc_and_replaces_controls`, `sanitize_preserves_newline_and_tab`, `issue_detail_strips_escapes_with_and_without_color`, `issue_table_sanitizes_titles_and_truncates_on_sanitized_width`, `error_message_sanitizes_api_text`, `json_output_keeps_raw_data_untouched` | passed | JSON (`to_json`) не санитизируется намеренно; санитизируются все человекочитаемые рендереры `OutputFormatter` |
| `API-001` — upload release-ассета идёт на `api.github.com` | P1 | Да | `github/client.rs` (`is_trusted_url`, `post_stream`), `github/releases/assets.rs` (`build_upload_url`, `upload_asset`) | wiremock: `upload_asset_ignores_untrusted_upload_url_host`, `post_stream_rejects_untrusted_absolute_url`, `post_stream_accepts_configured_api_host`; unit: `is_trusted_url_allows_api_host_and_uploads_host_only`, `build_upload_url_strips_template_and_sets_name` | passed | Своей политики редиректов нет — действует политика `reqwest` по умолчанию (до 10 редиректов, `Authorization` снимается при смене хоста); `get_stream` не проверяет абсолютный URL (использует `api_base`-относительный путь); GitHub Enterprise uploads host должен совпадать с `api_base` или `upload_url` должен быть `uploads.github.com` |
| `ARCH-001` — неограниченное скачивание release-ассета | P1 | Да | `github/releases/assets.rs` (`ReleaseDownloadOptions.max_bytes`, `stream_response_to_file`, `download_limit`, `limit_exceeded_error`), `github/releases/types.rs`, `cli/release.rs` | wiremock: `download_assets_rejects_body_larger_than_reported_size`, `download_assets_respects_max_bytes_and_cleans_up`, `download_assets_detects_size_mismatch`, `download_assets_detects_digest_mismatch_and_cleans_up`; unit: `download_limit_never_exceeds_reported_size_or_cap` | passed | CLI-флага `--max-bytes` у `release download` нет (лимит только через API `max_bytes`, дефолт 2 GiB); при chunked-ответе без `Content-Length` защита срабатывает по фактически полученным байтам (`.rtools-part` удаляется) |
| `PAG-001` — `--page N --limit 0` возвращает пустой список | P1 | Да | `github/issue.rs` (list/search), `github/comment.rs`, `github/label.rs`, `github/milestone.rs`, `github/actions/runs.rs`, `github/releases/operations.rs`, `github/client.rs` (`parse_next_link`, фильтр `is_trusted_url`) | wiremock: `pag_001_issue_list_page_with_limit_zero_returns_whole_page`, `pag_001_issue_search_page_with_limit_zero_returns_whole_page`, `pag_001_comment_list_page_with_limit_zero_returns_whole_page`, `pag_001_label_list_page_with_limit_zero_returns_whole_page`, `pag_001_milestone_list_page_with_limit_zero_returns_whole_page`, `pag_001_malformed_link_header_is_ignored`, `pag_001_foreign_link_host_is_not_followed`, `pag_001_cli_page_with_limit_zero_prints_whole_page`; CLI: `cli_list_page_with_limit_zero_returns_whole_page` (issues_cli, pr_cli), `cli_runs_page_with_limit_zero_returns_whole_page_without_hint`; unit: `malformed_link_header_has_no_next` | passed | Семантика page-режима различается по командам и зафиксирована документацией/тестами: `issue`/`comment`/`label`/`milestone`/`pr commits`/`pr files` обрезают по `--limit` при `limit > 0` (при 0 — вся страница), `pr list`/`release list`/`actions runs` в page-режиме не обрезают; регрессионные тесты покрывают обычную пагинацию, заданную страницу, `limit 0`, пустую страницу, отсутствие `next`, некорректный `Link` |
| `ERR-002` — молчаливые `unwrap_or_default()`/`.ok()` | P1 | Да | `github/pr/checks.rs`, `github/actions/diagnostics.rs`, `github/releases/notes.rs`, `github/tags/operations.rs`, `github/actions/workflows.rs`, `github/pr/mod.rs`, `github/releases/assets.rs` | wiremock: `checks_propagates_api_errors_instead_of_reporting_empty`, `checks_treats_status_404_as_no_statuses`, `checks_follows_check_runs_pagination`, `upload_asset_propagates_verification_read_error` | passed | Явно best-effort места оставлены (см. §4) |
| `ERR-003` — `pr edit --reviewers` мутирует после ошибки GET | P1 | Да | `github/pr/mod.rs` (`edit`) | wiremock: `edit_reviewers_propagates_view_error_without_mutating`, `edit_reviewers_propagates_failure_after_initial_read` | passed | После успешного чтения `POST`/`DELETE` reviewers выполняются без транзакции (как и раньше); `ARCH-003`/`ARCH-004` остаются P2 |
| `PERF-001` — `for_streaming()` создаёт новый пул на upload | P1 | Да | `github/client.rs` (`streaming: Arc<Client>`, `build_streaming_client`, `for_streaming`) | Покрыто косвенно тестами upload/download через streaming-путь (`upload_asset_streams_file_and_verifies_size_and_digest`, `download_assets_*`); отдельного теста «один пул» нет | passed | Переиспользование проверяется через `Client::clone`/`Arc` (тип-уровень), без счётчика соединений; отдельный таймаут streaming-клиента — только connect |
| `DOC-001` — устаревший `docs/Tools/Git.md` | P1 | Да | `docs/Tools/Git.md`, `docs/README.md` | n/a (docs-lint coverage/flags/links) | `docs-lint --strict`: errors=0, warnings=0 | `docs/Tools/README.md` и `README.md` проверены — правок не потребовалось |

---

## 4. Явные best-effort места и оставшиеся ограничения

Оставлены намеренно (не влияют на критичные решения; ошибка не маскируется как «данных
нет» в `checks`, `validate`, `edit`):

- `releases/notes.rs` — peel annotated tag (`if let Ok`): при ошибке используется исходный SHA;
- `tags/operations.rs` `list` — `resolve_tag` при `Err(_)` падает на lightweight-тег из
  списка (N+1 и fallback — `PAG-005`/`ERR-002` частично);
- `actions/workflows.rs` — `fetch_workflow_yaml` и `latest_runs_by_workflow` (доп. данные
  для отображения; `set_enabled` re-read теперь `?`);
- `actions/diagnostics.rs` — `fetch_job_log_text` (`Ok(None)` — лог недоступен, диагностика
  продолжается);
- `pr/mod.rs` `create` — follow-up перечитывание `if let Ok(fresh)` (PR уже создан);
- `releases/notes.rs` — второй проход compare `if let Ok(value)` для `pulls` (первый
  `get_json::<GhCompare>` обязателен, `closed_prs_in_range` теперь `?`);
- `pr/reviews.rs` — подгрузка inline-комментариев созданного отзыва `if let Ok(all)`
  (отзыв уже создан);
- `releases/validation.rs` — `Err(_)` от `checks_for_ref` превращается в check `ci_checks`
  `warning`/`error` (с `--require-ci`), а не в падение команды; `validate` не молчит.

Вне scope этого пакета (P2/P3 исходного аудита, не трогались): `HTTP-005` (`From<reqwest::Error>`
теряет длительность таймаута), `HTTP-007` (своя политика редиректов), `HTTP-008` (версия
API), `HTTP-009` (лимиты `get_bytes`/`get_stream`), `API-002`–`API-004`, `API-006`–`API-011`,
`PAG-002`–`PAG-007`, `ERR-004`–`ERR-006`, `OUT-003`–`OUT-006`, `PERF-002`–`PERF-005`,
`ARCH-002`–`ARCH-010`, `SEC-002`–`SEC-008`, `DOC-003`–`DOC-005`, `TEST-002`/`TEST-003`.
CLI-флаг `--max-bytes` для `release download` не добавлялся (публичный CLI не менялся).

---

## 5. Readiness Assessment

**Вердикт: `READY` для старта v6 по P1-критериям (0 P1).**

- 12/12 P1 закрыты кодом + regression-тестами; `cargo test --workspace` — 1302 passed,
  0 failed, 3 ignored; `clippy -D warnings` и `docs-lint --strict`/`--self-test` зелёные.
- Рекомендации на v6/v6.x (не блокируют старт): `HTTP-007` (явная политика редиректов),
  `HTTP-005`, `API-003` (variables `per_page` max 30), `PAG-005` (N+1 `tag list`),
  `ARCH-002` (zeroize/RNG), `SEC-002` (токен в plain `String`), `OUT-003`/`OUT-004`
  (`resolve_format` и `next_page`), `TEST-002`/`TEST-003`.
- Изменения не закоммичены и не отправлены — коммит/ветка/PR остаются на усмотрение
  владельца репозитория.

---

*Отчёт подготовлен по итогам локального hardening v1.1; реальные мутации GitHub не
выполнялись.*
