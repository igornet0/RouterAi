# ROADMAP — план устранения находок аудита `rtools 0.1.7`

- **Дата:** 2026-12-20
- **Связанные документы:** `RTOOLS_FULL_AUDIT.md`, `SECURITY_AUDIT.md`, `TEST_COVERAGE_AUDIT.md`

Приоритеты: **P0** — блокер (нарушение границы безопасности), **P1** — критичный функциональный дефект (неверный результат/зависание/нерабочая команда), **P2** — существенное (безопасность/корректность/документация), **P3** — улучшение.

---

## Sprint 0 — блокеры (P0/P1)

| # | ID | Задача | Файл | Оценка | Критерий готовности |
|---:|---|---|---|---|---|
| 1 | SEC-01 / BUG-01 | Убрать `create_dir_all` до проверки workspace; канонизировать/проверять каждый компонент пути | `filesystem/write.rs:55-76` | S | symlink-тест: каталоги вне workspace не создаются |
| 2 | BUG-02 | Граничная проверка `idx` в `patch_insert` (пустой файл, after) | `filesystem/patch.rs:243` | XS | нет panic; тест `insert_after_empty_file` |
| 3 | BUG-03 / FEATURE-07 | Починить `code format`: `cwd` = каталог манифеста; парсинг `Diff in ...:line:`; `--kind rust`; `--write` | `code/format.rs:118-193` | M | успешный путь + `--write` покрыты тестами |
| 4 | BUG-07 | Не добавлять `origin()` к `diff --git`/`@@` | `git/diff.rs:133` | XS | `git apply --check` на выводе; тест |
| 5 | BUG-06 / COMPAT-04 / FEATURE-09 | Process-group kill на таймауте (unix `setsid`/`killpg`, Windows Job Objects); не блокироваться на pipe | `execution/command.rs:107-121` | M | `sh -c 'sleep 4 & wait'` завершается за ~1 с; тест |
| 6 | BUG-04 | Пробрасывать `exit_code`/таймаут в `ExitCode` CLI | `cli/exec.rs:140-149` | XS | child exit 3 → CLI exit ≠ 0; тест |
| 7 | DOC-04, DOC-05 | Синхронизировать `Code.md`/`help_code_format.txt`, `Exec.md` с фактическим поведением (или после фиксов) | `docs/tools/Code.md`, `Exec.md`, snapshots | S | docs-lint + ревью |
| 8 | TEST-02, TEST-03 | Регрессионные тесты на пункты 1–6 | `tests/fs_*.rs`, `tests/code_format.rs`, `tests/git_status_diff.rs`, `tests/exec_command.rs` | S | зелёный CI |

**Критерий выхода Sprint 0:** все P0/P1 закрыты, тесты проходят, `cargo clippy`/`fmt` чистые.

---

## Sprint 1 — безопасность и корректность (P2)

| # | ID | Задача | Файл | Оценка |
|---:|---|---|---|---|
| 1 | SEC-05 | Allowlist: resolve realpath; запрет shell-обёрток (`sh -c`, `env`, `xargs`) при не-shell allowlist; убрать подстрочный denylist | `execution/policy.rs:8-25` | M |
| 2 | SEC-06 | Расширить env sanitize (`*_PASSWORD`, `*_PASS`, `*_PASSWD`, `*_CREDENTIAL*`, `*_AUTH`, `*_COOKIE`) | `execution/policy.rs:92-109` | XS |
| 3 | SEC-03, SEC-08 | Единый HTTP-клиент: timeout + `redirect::Policy::custom` с `is_trusted_url`; токен как `SecretString` | `github/client.rs:71-78,85,139,188-203` | M |
| 4 | SEC-04, COMPAT-03 | `getrandom`/`OsRng` на всех ОС; `zeroize` для plaintext/ключей | `github/actions/secrets.rs:848-870` | S |
| 5 | SEC-09, BUG-08, FEATURE-10 | `git ci`: таймаут на stage, env-whitelist, документировать модель доверия | `git/ci/engine.rs:1106-1250` | M |
| 6 | SEC-02 | Валидация `owner/repo` (запрет `..`, спецсимволов) | `github/repo.rs:41-59` | XS |
| 7 | BUG-05, FEATURE-12 | Сохранять CRLF в `fs patch` (line-range/delete/insert) | `filesystem/patch.rs:173-285` | S |
| 8 | BUG-10 | `project scan --summary`: сохранять top-level children | `project/scan.rs` | S |
| 9 | BUG-11, BUG-12, FEATURE-11 | `diagnostics health`: реальное состояние git (`dirty_files`), рекурсивная структура/deps | `diagnostics/health.rs:90-136` | S |
| 10 | FUNC-01, FEATURE-08 | `tree`: использовать `ignore` crate (`.ignore`, `.git/info/exclude`, родительские/глобальные gitignore) | `filesystem/tree/scanner.rs:712-734` | M |
| 11 | FUNC-08, FEATURE-05 | `exec check`: неизвестные проверки → `passed: false`/ошибка; реализовать `lint`/`format` | `execution/check.rs:182-199` | S |
| 12 | DOC-01..03, 06..08 | Исправить ссылки/утверждения в `Tree.md`, `docs/tools/README.md`, `filesystem/agent.rs`, `git/ci.md`, `Diagnostics.md`, `README` | docs | S |
| 13 | TEST-04, TEST-05 | Тесты health в git-репо, валидность diff, таймаут ci, exit code | tests | S |

---

## Sprint 2 — производительность, кроссплатформенность, качество (P2/P3)

| # | ID | Задача | Файл | Оценка |
|---:|---|---|---|---|
| 1 | PERF-01 | Токенизация: ленивая/батчевая или кэш; `approx` по умолчанию для больших деревьев; профилировать `cl100k_base` | `filesystem/tree/scanner.rs`, `project/stats.rs` | M |
| 2 | PERF-02..04 | Профилировать `project stats`, `diagnostics errors`, `exec check build` | — | S |
| 3 | COMPAT-01 | Проверять наличие `ruff`/`eslint`/`prettier` до запуска, понятная ошибка | `code/lint.rs`, `code/format.rs` | XS |
| 4 | COMPAT-02 | Windows-ветка для `git ci` (или явная ошибка) | `git/ci/engine.rs:1140` | S |
| 5 | COMPAT-05 | Документировать зависимость от `git` в PATH | docs | XS |
| 6 | ARCH-01, ARCH-02 | Вынести общие парсеры/форматтеры; централизовать `WorkspaceSecurity` | `cli/*.rs`, `security.rs` | M |
| 7 | ARCH-03, ARCH-04 | `rtools_inspect.sh`: версия бинаря, раздельные потоки; `rtools_audit.sh`: валидация JSON | `scripts/` | S |
| 8 | DOC-09 | Починить `docs-lint.sh`: не считать якоря `](#...)` флагами | `scripts/docs-lint.sh` | XS |
| 9 | TEST-01 | `rtools_audit.sh`: smoke-прогоны (не только `--help`) | `scripts/rtools_audit.sh` | S |

---

## Sprint 3 — функциональные пробелы (P3)

| # | ID | Задача | Оценка |
|---:|---|---|---|
| 1 | FEATURE-01 | Реализовать `project symbols` (или удалить из help) | M |
| 2 | FEATURE-02 | `fs search` делегировать в `search text` (или удалить) | XS |
| 3 | FEATURE-03 | `git actions list` | S |
| 4 | FEATURE-04 | Единый `--format csv\|ndjson` для остальных команд | M |
| 5 | FEATURE-06 | `code lint --deny-warnings` + exit code по severity | S |
| 6 | FUNC-04, FUNC-06, FUNC-07, FUNC-10, FUNC-11, FUNC-12, FUNC-13, FUNC-14 | Мелкие поведенческие правки/stubs | S |
| 7 | SEC-07, SEC-10, SEC-11 | Документация trust-границы, `expect` вместо `unwrap`, ограничение `output_dir` | XS |

---

## Оценка трудозатрат

| Sprint | Оценка | Комментарий |
|---|---|---|
| Sprint 0 | 2–4 дня | P0/P1 + тесты |
| Sprint 1 | 4–7 дней | безопасность/корректность |
| Sprint 2 | 3–5 дней | perf/compat/quality |
| Sprint 3 | 3–5 дней | функциональные пробелы |
| **Итого** | **12–21 день** | без учёта ревью/релиза |

## Риски

- Исправление `code format` требует наличия `rustfmt`/`ruff`/`prettier` в окружении CI — тесты должны пропускаться, если форматтер не установлен.
- Process-group kill различается на unix/Windows — нужна платформенная абстракция (`std::os::unix::process::CommandExt::process_group`, Windows Job Objects).
- `tree` через `ignore` crate может изменить поведение по умолчанию (уважение `.ignore`/global gitignore) — нужен флаг совместимости или мажорная версия.

---

## Статус выполнения (после ремедиации, 2026-12-20)

> План выше сохранён без изменений. Фактическая реализация прошла в 4 спринтах (см. `AUDIT_PROGRESS.md` §6 и `REMEDIATION_REPORT.md`); нумерация спринтов ремедиации не совпадает с нумерацией плана: план Sprint 0 + часть Sprint 1 + часть Sprint 2 закрыты.

| Спринт ремедиации | Закрыто | Статус |
|---|---|---|
| Sprint 1 | SEC-01 / BUG-01 (P0), аудит остальных FS-операций | **FIXED** (7 новых тестов `tests/fs_write.rs`) |
| Sprint 2 | BUG-02, BUG-03/FEATURE-07, BUG-04, BUG-05/FEATURE-12, BUG-06/COMPAT-04/FEATURE-09, BUG-07, COMPAT-01, DOC-04, DOC-05, TEST-02, TEST-03 | **FIXED** |
| Sprint 3 | SEC-05/ARCH-02, SEC-06, BUG-08/SEC-09/FEATURE-10/DOC-06, BUG-11/DOC-08, FUNC-08/FUNC-09/FEATURE-05, TEST-04, TEST-05, FEATURE-11 (git-часть) | **FIXED**, кроме BUG-08/SEC-09/FEATURE-10/DOC-06 и FEATURE-11 — **PARTIALLY_FIXED/MITIGATED** (нет ФС/сетевой песочницы; рекурсия health — BUG-12 OPEN) |
| Sprint 4 | BUG-10, FUNC-01/FEATURE-08, SEC-03, SEC-04/COMPAT-03, SEC-02, SEC-10, SEC-11 | **FIXED** (SEC-11 — на уровне CLI; библиотечные API без workspace) |

Итог по 79 записям: **36 FIXED**, **5 PARTIALLY_FIXED/MITIGATED** (SEC-09, BUG-08, FEATURE-10, DOC-06, FEATURE-11), **38 OPEN**; см. `REMEDIATION_REPORT.md` §12.2.

### Детализация по таблицам плана

**Sprint 0 (блокеры P0/P1) — закрыт полностью:**

| # | ID | Статус | Примечание |
|---:|---|---|---|
| 1 | SEC-01 / BUG-01 | FIXED | `security.rs::resolve_new_creating`, `filesystem/write.rs` |
| 2 | BUG-02 | FIXED | `filesystem/patch.rs::patch_insert` (клампинг `idx`, `InvalidArgument` для line 0 / > total+1) |
| 3 | BUG-03 / FEATURE-07 | FIXED | `code/format.rs` переписан (`Formatter`, автоопределение проекта, `cwd`, парсинг diff, `--kind rust`, `--write`) |
| 4 | BUG-07 | FIXED | `git/diff.rs` — заголовки без префиксов; проверка `git apply --check` в тесте |
| 5 | BUG-06 / COMPAT-04 / FEATURE-09 | FIXED | process group + kill дерева (unix `killpg(SIGKILL)`, Windows `taskkill /T /F`), неблокирующий сбор вывода |
| 6 | BUG-04 | FIXED | `cli/exec.rs::command_exit_code` (exit-код дочернего процесса / 124 при таймауте) |
| 7 | DOC-04, DOC-05 | FIXED | `docs/tools/Code.md`, `docs/tools/Exec.md`, help-text `exec command`, snapshot |
| 8 | TEST-02, TEST-03 | FIXED | `tests/fs_write.rs`, `tests/fs_patch_delete.rs`, `tests/code_format.rs` |

**Sprint 1 (безопасность/корректность P2) — закрыт почти полностью:**

| # | ID | Статус | Примечание |
|---:|---|---|---|
| 1 | SEC-05 | FIXED | `execution/policy.rs`: канонизация allowlist, запрет shell/wrapper-обёрток, shim-исключение для `cargo`/`rustc` → `rustup` |
| 2 | SEC-06 | FIXED | расширенный `should_sanitize_env` |
| 3 | SEC-03, SEC-08 | SEC-03 FIXED; SEC-08 **OPEN** | redirect-политика + timeout streaming-клиента; токен как `SecretString` не делался (вне спринтов) |
| 4 | SEC-04, COMPAT-03 | FIXED | `getrandom::fill` без fallback, `Zeroizing` |
| 5 | SEC-09, BUG-08, FEATURE-10 | PARTIALLY_FIXED / MITIGATED | таймаут stage (`stage_timeout_seconds`), kill дерева, очистка env, `timed_out`; песочницы ФС/сети нет |
| 6 | SEC-02 | FIXED | `is_valid_slug_part` в `parse_slug` |
| 7 | BUG-05, FEATURE-12 | FIXED | CRLF в `fs patch` |
| 8 | BUG-10 | FIXED | top-level `children` + `omitted_nodes` в `project.scan` |
| 9 | BUG-11, BUG-12, FEATURE-11 | BUG-11 FIXED; BUG-12 **OPEN**; FEATURE-11 **PARTIALLY_FIXED** | `git.clean`/`dirty_files` по реальному статусу; рекурсивная структура/deps не делалась |
| 10 | FUNC-01, FEATURE-08 | FIXED | собственные `IgnoreLayer` (не `ignore` crate): `.ignore`, `.git/info/exclude`, родительские/глобальный gitignore, `core.excludesFile` |
| 11 | FUNC-08, FEATURE-05 | FIXED | `lint`/`format`/`deps`, неизвестная проверка → `passed:false`, `timed_out` = OR |
| 12 | DOC-01..03, 06..08 | DOC-06 (partial), DOC-08 FIXED; DOC-01..03, 07 **OPEN** | `docs/tools/Tree.md`, `docs/tools/git/ci.md`, `docs/tools/Diagnostics.md` |
| 13 | TEST-04, TEST-05 | FIXED | `tests/diagnostics_health.rs`, `tests/git_status_diff.rs`, `tests/git_ci.rs`, `tests/exec_command.rs` |

**Sprint 2 (производительность/кроссплатформенность/качество) — закрыт только пункт 3:**

| # | ID | Статус | Примечание |
|---:|---|---|---|
| 1 | PERF-01 | OPEN | токенизация не менялась |
| 2 | PERF-02..04 | OPEN | профилирование не проводилось |
| 3 | COMPAT-01 | FIXED | понятная ошибка при отсутствии `ruff`/`eslint`/`prettier` (`format.rs`, `lint.rs`) |
| 4 | COMPAT-02 | OPEN | Windows-ветка `git ci` не делалась (у kill дерева есть Windows fallback `taskkill`) |
| 5 | COMPAT-05 | OPEN | docs не обновлялись |
| 6 | ARCH-01, ARCH-02 | ARCH-02 FIXED; ARCH-01 **OPEN** | `WorkspaceSecurity` централизован для `fs write` и GitHub CLI; общие парсеры/форматтеры не выносились |
| 7 | ARCH-03, ARCH-04 | OPEN | скрипты не менялись |
| 8 | DOC-09 | OPEN | `docs-lint.sh` не менялся; WARN `--i--exclude` и новый WARN `--porcelain` остаются |
| 9 | TEST-01 | OPEN | `rtools_audit.sh` не менялся |

**Sprint 3 (функциональные пробелы P3) — пункт 7 закрыт частично:**

| # | ID | Статус | Примечание |
|---:|---|---|---|
| 1 | FEATURE-01 | OPEN | `project symbols` остаётся stub |
| 2 | FEATURE-02 | OPEN | `fs search` остаётся stub |
| 3 | FEATURE-03 | OPEN | `git actions list` не добавлялся |
| 4 | FEATURE-04 | OPEN | форматы не добавлялись |
| 5 | FEATURE-06 | OPEN | `code lint --deny-warnings` не добавлялся |
| 6 | FUNC-04, 06, 07, 10–14 | OPEN | не входили в план ремедиации |
| 7 | SEC-07, SEC-10, SEC-11 | SEC-10, SEC-11 FIXED; SEC-07 **OPEN (by design)** | `expect("invariant: ...")`; workspace-ограничение путей GitHub-команд (CLI); trust-граница CLI уже документирована в `docs/tools/git/commit.md` |

### Замечание о версии в рабочем дереве

На момент финальной сверки `Cargo.toml` (workspace) содержит `version = "0.1.8"` (в `HEAD` `fcafacd` — `0.1.7`; `Cargo.lock` синхронно обновлён на `0.1.8`). Подъём версии не входил в правки ремедиации (аудит выполнен для `rtools 0.1.7`, документация и отчёты называют объектом `0.1.7`). Изменение оставлено как есть; вопрос версии — на усмотрение владельца репозитория.

### Осталось открытым

- **P2:** SEC-08 (токен как `SecretString`), BUG-12 (рекурсивная структура/deps в `diagnostics health`; FEATURE-11 — частично), DOC-01..03, DOC-07, DOC-09, PERF-01..04, COMPAT-02, COMPAT-05, ARCH-01, ARCH-03, ARCH-04, TEST-01.
- **P3:** SEC-07 (by design), BUG-09 (TTL/подпись trust-хранилища `git ci`), FUNC-04, 06, 07, 10–14, FEATURE-01..04, 06.
- **Частично:** SEC-09/BUG-08/FEATURE-10/DOC-06 (нет песочницы ФС/сети), SEC-11 (библиотечные API `ReleaseService::download_assets` / `ActionsService::job_logs` не привязаны к workspace).

Пересчёт итогов и результаты финальных проверок — в `REMEDIATION_REPORT.md`.
