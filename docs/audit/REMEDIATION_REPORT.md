# REMEDIATION_REPORT — `rtools 0.1.7`

> **Обновление 0.1.8 (2026-12-21):** разделы ниже описывают ремедиацию 0.1.7 и
> сохранены как исторический снимок. Продолжение работ — Extended Verification
> & Completion (Stage A GitHub mock/реальный read-only GET, Stage B Branch
> Management, Stage C кроссплатформенные прогоны, Stage D бенчмарки, P2/P3,
> FEATURE-01/02/03/06, SEC-08, BUG-12/FEATURE-11, DOC-01/02/03/07/09, COMPAT-02/05,
> PERF-01) и актуальные статусы всех находок — в
> [`VERIFICATION_0_1_8.md`](VERIFICATION_0_1_8.md) (§2 — сводная таблица
> статусов 0.1.8: **50 FIXED, 4 PARTIALLY_FIXED/MITIGATED, 18 OPEN** по 72 ID,
> перечисленным в таблице `REMEDIATION_REPORT.md` §12.1; расхождение
> «79 записей vs 72 ID» разобрано в §2.1 `VERIFICATION_0_1_8.md`).

- **Дата:** 2026-12-20
- **Объект:** `crates/rtools` (`rtools 0.1.7`, аудит на commit `fcafacd`), `/Users/igor/Desktop/AProjects/RouterAi`
- **Основание:** `RTOOLS_FULL_AUDIT.md` (§22, 79 записей), `SECURITY_AUDIT.md` (SEC-01..SEC-11), `TEST_COVERAGE_AUDIT.md`, `ROADMAP.md`, `AUDIT_PROGRESS.md` (§6 — журнал по спринтам)
- **Область ремедиации:** 4 спринта (Sprint 1 — SEC-01/BUG-01 + аудит остальных FS-операций; Sprint 2 — BUG-02..BUG-07, DOC-04/DOC-05, COMPAT-01, COMPAT-04, FEATURE-07, FEATURE-09; Sprint 3 — SEC-05, SEC-06, BUG-08/SEC-09, BUG-11, FUNC-08/FUNC-09, DOC-06/DOC-08, FEATURE-10, FEATURE-11; Sprint 4 — BUG-10, FUNC-01, SEC-03, SEC-04/SEC-10, SEC-02, SEC-11). Остальные 38 записей (P2/P3, включая SEC-07 by design и SEC-08) в план спринтов не входили и остались `OPEN`.

---

## 1. Executive Summary

- **P0 (SEC-01/BUG-01)** закрыт: `fs write --create-dirs` больше не создаёт каталоги вне workspace через symlink (по-компонентная канонизация и пошаговое создание с откатом).
- **Все P1 (BUG-02, BUG-03, BUG-04, BUG-06, BUG-07, DOC-04, DOC-05, TEST-02, TEST-03, COMPAT-04, FEATURE-07, FEATURE-09)** закрыты, каждый — с регрессионным тестом, проходящим в общем прогоне.
- **Безопасность:** закрыты SEC-01…SEC-06, SEC-10, SEC-11 (CLI); SEC-09 (изоляция `git ci`) — **PARTIALLY_FIXED/MITIGATED** (таймаут, kill дерева, очистка env; ФС/сетевой песочницы нет); SEC-07 (by design) и SEC-08 (токен как `SecretString`) остались `OPEN`.
- **Функциональность/корректность:** закрыты BUG-01..BUG-08, BUG-10, BUG-11, FUNC-01, FUNC-08, FUNC-09, COMPAT-01, ARCH-02, FEATURE-05, FEATURE-08, FEATURE-10 (частично), FEATURE-12; документация синхронизирована для `Code.md`, `Exec.md`, `Tree.md`, `Project.md`, `Diagnostics.md`, `docs/tools/git/{ci,release,actions,issue,pr}.md`.
- **Тесты:** `cargo test -p rtools --tests` — **1304 passed, 0 failed, 0 ignored** (было 1260; **+45** тестов: 34 новые test-функции и 11 новых test-кейсов внутри существующих тестов).
- **Проверки workspace:** `cargo fmt --all -- --check` — exit 0; `cargo check --workspace` — exit 0; `cargo clippy --workspace --all-targets --all-features -- -D warnings` — exit 0 (0 ошибок); `cargo test --workspace` — exit 0 (1590 passed, 0 failed, 3 ignored — ignored-тесты pre-existing в `universal-ai`); `scripts/docs-lint.sh` — 0 ошибок, 2 WARN (pre-existing `--i--exclude` и новый `--porcelain`).
- **Новых P0/P1-находок** в ходе ремедиации не обнаружено.
- **Публичное поведение изменено** (документировано): CLI-коды выхода `exec`; семантика `exec check`; пути GitHub-команд ограничены `--workspace`; `tree` уважает `.ignore`/родительские/глобальный gitignore/`.git/info/exclude`; `diagnostics health` `git.clean`; `project scan --summary` показывает top-level `children`; `code format`/`code lint` требуют установленный форматтер/линтер; `fs patch` сохраняет CRLF; `git diff` — валидный unified diff.
- **Git-состояние:** коммитов нет; HEAD `fcafacd` (`main`); 53 отслеживаемых файла изменено (+4 066 / −525 строк c учётом `docs/README.md`) + неотслеживаемый `docs/audit/` (7 файлов). В рабочем дереве `Cargo.toml` содержит `version = "0.1.8"` (в `HEAD` — `0.1.7`); подъём версии не входил в ремедиацию и оставлен как есть (см. §15).

---

## 2. Исходное состояние (до ремедиации)

- 79 записей аудита; из них SEC-01/BUG-01 — P0 (symlink-escape в `fs write --create-dirs`), 12 P1 (panic в `fs patch`, неработоспособный `code format`, exit 0 в `exec`, зависающий таймаут `exec`, невалидный `git diff`, отсутствие тестов на P0/P1, несоответствующая документация).
- `cargo test -p rtools --tests`: 1260 passed (199 unit + 1061 integration), 49 тестовых бинарей, 159 help-снапшотов.
- `cargo clippy`/`fmt` — чистые; `scripts/docs-lint.sh` на момент аудита (до создания `docs/audit/*`): 0 ERROR, 1 WARN (`--i--exclude`); после создания 7 файлов `docs/audit/*` без ссылок в `docs/README.md` — 7 ERROR + 1 WARN; устранено добавлением раздела в `docs/README.md` (см. §14), итоговые WARN — 2 (`--i--exclude`, `--porcelain`).
- Рабочее дерево на момент аудита: чистое.

---

## 3. Область изменений

| Слой | Изменённые файлы |
|---|---|
| Безопасность | `crates/rtools/src/security.rs`, `filesystem/write.rs`, `execution/policy.rs`, `github/client.rs`, `github/repo.rs`, `github/actions/secrets.rs`, `cli/{github,pr,release,actions}.rs` |
| Функциональность/корректность | `code/{format,lint}.rs`, `execution/{command,check}.rs`, `filesystem/patch.rs`, `filesystem/tree/scanner.rs`, `git/{diff.rs,ci/{config,engine,mod}.rs}`, `diagnostics/health.rs`, `project/scan.rs`, `cli/exec.rs` |
| Зависимости | `crates/rtools/Cargo.toml` (`getrandom = "0.3"`, `libc = "0.2"`, `zeroize = { workspace = true }`), `Cargo.lock` |
| Тесты | `tests/{fs_write,fs_patch_delete,code_format,exec_command,exec_check,git_status_diff,git_ci,diagnostics_health,tree_fs,github_issues,github_releases_cli,github_issues_cli,github_pr_cli,github_actions_cli,cli_dispatcher}.rs`, `tests/snapshots/help_exec_command.txt` |
| Документация | `docs/tools/{Code,Exec,Tree,Project,Diagnostics}.md`, `docs/tools/git/{ci,release,actions,issue,pr}.md`, `docs/README.md`, `docs/audit/*` |

Итог по коду: `crates/rtools/src` — 23 файла, +2172 / −363; `crates/rtools/tests` — 16 файлов, +1793 / −108; `Cargo.toml` + `Cargo.lock` + `crates/rtools/Cargo.toml` — 3 файла, +18 / −12.

---

## 4. Приоритеты и принципы ремедиации

- Исправления минимальны, в рамках существующей архитектуры; без переписывания рабочих компонентов и без дублирующих механизмов (логика повторно используется: `run_command_unrestricted` для `git ci`, `WorkspaceSecurity` для GitHub CLI).
- Без `unwrap_or_default()` для сокрытия ошибок, без подавления panic без исправления логики, без удаления проблемных тестов, без ослабления безопасности, без `#[allow]` ради clippy, без отключения фич.
- Публичные изменения поведения документируются в `docs/tools/**` и перечислены в §11.
- Статус `FIXED` присваивается только при наличии: минимального исправления первопричины, регрессионного теста, зелёного прогона модуля и общих проверок (не только по факту правки).

---

## 5. Изменения по спринтам

### Sprint 1 — SEC-01 / BUG-01 (P0)

- `security.rs::WorkspaceSecurity::resolve_new_creating(ctx, path, create_dirs)` — по-компонентная канонизация существующих компонентов, проверка `starts_with(workspace)`, пошаговое создание недостающих каталогов с проверкой и откатом при гонке; `filesystem/write.rs` использует его вместо `create_dir_all`.
- Аудит остальных FS-операций: `delete.rs` (`resolve_new` + `symlink_metadata`), `patch.rs`/`read.rs`/`list.rs` (`resolve_existing`) — корректны; оставшиеся точки (`github/releases/assets.rs`, `github/actions/logs.rs`, `cli/release.rs`, `read_text_file`) закрыты в SEC-11; `git/branch/{synchronization,auto,safety}.rs` — низкий риск (пути из валидированных имён веток), отмечено как остаточный риск.
- Тесты: 7 новых в `tests/fs_write.rs` (14/14 pass).

### Sprint 2 — BUG-02..BUG-07, DOC-04, DOC-05, COMPAT-01, FEATURE-07, FEATURE-09, COMPAT-04

- BUG-03/FEATURE-07/COMPAT-01: `code/format.rs` переписан (`Formatter` rustfmt/ruff/prettier с алиасами, автоопределение проекта по манифесту с поиском вверх, `cwd` = корень проекта, парсинг `Diff in <path>:<line>:` и `Diff in <path> at line N:`, `--kind rust`, `--write`, понятная ошибка при отсутствии бинаря форматтера/линтера).
- BUG-06/COMPAT-04/FEATURE-09: `execution/command.rs` — собственная process group (`process_group(0)`), `kill(-pgid, SIGKILL)` + `child.kill()`/`wait()` (Windows `taskkill /PID <pid> /T /F`), сбор stdout/stderr через канал с таймаутом 500 мс; зависимость `libc`.
- BUG-04: `cli/exec.rs::command_exit_code` — код дочерней команды (1–255) или 124 при таймауте для `exec command/build/test`; help и `snapshots/help_exec_command.txt` обновлены.
- BUG-07: `git/diff.rs` — заголовки `diff --git`/`@@` без префиксов; усечение по `max_bytes` на границе UTF-8.
- BUG-02: `filesystem/patch.rs::patch_insert` — клампинг `idx` к `0..=total`; `line 0`/`line > total+1` — `InvalidArgument`.
- BUG-05/FEATURE-12: `detect_eol`/`split_lines`/`join_lines`/`split_new_content` — сохранение CRLF и наличия завершающего перевода строки.
- DOC-04/DOC-05: `docs/tools/Code.md`, `docs/tools/Exec.md`, help-текст `exec command`.

### Sprint 3 — SEC-05, SEC-06, BUG-08/SEC-09, BUG-11, FUNC-08/FUNC-09, DOC-06/DOC-08, FEATURE-10, FEATURE-11

- SEC-05/ARCH-02: `execution/policy.rs` — `SHELL_BINARIES`, `WRAPPER_BINARIES`; канонизация пути; symlink на shell/wrapper отклоняется, если shell не в allowlist (исключение — шимы `cargo`/`rustc` → `rustup` в том же каталоге); `env`/`command` без операнда разрешены, с операндом — отклоняются; `xargs`/`nohup`/`timeout`/`nice`/`ionice`/`stdbuf`/`setsid` отклоняются всегда.
- SEC-06: `should_sanitize_env` — расширены суффиксы/подстроки (`*_SECRET*`, `*_TOKEN*`, `*_PASSWORD*`, `*_PASSWD*`, `*_API_KEY*`, `*_CREDENTIAL*`, `*_PRIVATE_KEY*` и др.).
- BUG-08/SEC-09/DOC-06: `git/ci/config.rs::stage_timeout_seconds` (default 600); `git/ci/engine.rs` — `execute_stage` через `execution::command::run_command_unrestricted` (process group, kill дерева, очистка env + `RTOOLS_CI*`/`CARGO_TARGET_DIR`/`CARGO_NET_OFFLINE`), `StageReport.timed_out`; по таймауту — статус `failed`, `exit_code=124`; `docs/tools/git/ci.md` синхронизирована (таймаут, env, модель доверия; вводная без завышенного «с изоляцией»).
- BUG-11/DOC-08: `diagnostics/health.rs` — `is_repo` через `.git/` или `Repository::discover`; `clean=true` только при нуле статусов (включая untracked); не-репозиторий → `is_repo=false, clean=false, dirty_files=0`; ошибка → fail-closed `clean=false`; `docs/tools/Diagnostics.md`.
- FUNC-08/FUNC-09/FEATURE-05: `execution/check.rs` — `lint`/`format` реально вызывают `code.lint`/`code.format`; `lint` проходит только при 0 ошибок и 0 предупреждений; `format` — при `formatted=true`; неизвестный check → `passed=false, skipped=None`, reason `unknown check name "X"; expected one of: build, test, deps, lint, format`; итоговый `passed = checks.all(passed && skipped != Some(true))`; `timed_out` = OR таймаутов `build`/`test`; `docs/tools/Exec.md`.

### Sprint 4 — BUG-10, FUNC-01, SEC-03, SEC-04/SEC-10, SEC-02, SEC-11

- BUG-10: `project/scan.rs` — `project.scan` вызывает `tree_scan` с `summary=false`, сохраняет top-level `root_node.children` (вложенные очищены), удалённые потомки → `omitted_nodes`, затем `report.options.summary = true`; `docs/tools/Project.md`.
- FUNC-01/FEATURE-08: `filesystem/tree/scanner.rs` — собственный `IgnoreLayer` на `regex::Regex` (gitignore-семантика: `!` whitelist, `\!`/`\#`, ведущий/хвостовой `/`, `**`, `[abc]`, BOM, хвостовые пробелы); слои: ignore-файлы родительских каталогов (только в git-репозитории) → глобальный gitignore (`core.excludesFile` из `$GIT_CONFIG_GLOBAL`/`~/.gitconfig`, иначе `$XDG_CONFIG_HOME/git/ignore`, иначе `~/.config/git/ignore`) → `.git/info/exclude` → `.gitignore` → `.ignore`; слои добавляются при обходе; последнее совпавшее правило побеждает; `docs/tools/Tree.md`.
- SEC-03: `github/client.rs` — `url_is_trusted` сравнивает порт (`port_or_known_default`); `trusted_redirect_policy(api_base)` на `redirect::Policy::custom` (≤10 переходов; недоверенный хост → `refusing to follow redirect to untrusted host <target>`), применён к обычному и streaming-клиенту; у streaming-клиента общий `timeout` (30 мин); `map_transport` добавляет цепочку `source`.
- SEC-04/SEC-10: `github/actions/secrets.rs` — `random_bytes_32() -> Result<[u8; 32], GitHubError>` через `getrandom::fill` (без fallback на время/PID); `Zeroizing` для эфемерного ключа, plaintext-копии, shared secret, `nonce_input.zeroize()`; 5 `unwrap()` → `expect("invariant: ...")`. Зависимости: `getrandom = "0.3"`, `zeroize = { workspace = true }`.
- SEC-02: `github/repo.rs` — `is_valid_slug_part` (непустой, не `.`/`..`, `[A-Za-z0-9_.-]`) для owner и name в `parse_slug`; ошибка `invalid repository slug ...; expected owner/repo`; `trim()` по-прежнему снимает обрамляющие пробелы/перевод строки.
- SEC-11: `cli/github.rs::Session::{workspace_context, resolve_input, resolve_output_file, resolve_output_dir}`; `read_text_file(session, path)` и `read_comment_text(session, ...)` резолвят пути через `WorkspaceSecurity` (`resolve_existing` / `resolve_new_creating`); `cli/release.rs` (`download --output`, `notes generate --output`, `upload <FILE>`, `--notes-file`), `cli/actions.rs` (`job logs --output`, `secrets set --file`), `cli/pr.rs`/`cli/github.rs` (`--body-file`, `--file`). Относительные пути — от `--workspace` (по умолчанию `.`); абсолютные, `..` и symlink-выход наружу отклоняются; отсутствующие каталоги внутри workspace создаются по компонентам с проверкой и откатом. Документация: `docs/tools/git/{release,actions,issue,pr}.md`.

---

## 6. Исправления по находкам (block per issue)

> Формат блока: ID, Исходный приоритет, Статус, Первопричина, Исправление, Изменённые файлы, Добавленные тесты, Результат тестирования, Остаточный риск.

### SEC-01 / BUG-01 — symlink-escape в `fs write --create-dirs`

- **ID:** SEC-01 / BUG-01
- **Исходный приоритет:** P0
- **Статус:** **FIXED**
- **Первопричина:** `filesystem/write.rs` вызывал `create_dir_all(parent)` до проверки пути, а последующая проверка канонизировала уже созданный путь; symlink в компоненте пути уводил создание каталогов за пределы workspace.
- **Исправление:** `security.rs::WorkspaceSecurity::resolve_new_creating(ctx, path, create_dirs)` — по-компонентная канонизация существующих компонентов с проверкой `starts_with(workspace)`; создание недостающих каталогов по одному с проверкой и откатом при гонке; `filesystem/write.rs` использует его.
- **Изменённые файлы:** `crates/rtools/src/security.rs`, `crates/rtools/src/filesystem/write.rs`.
- **Добавленные тесты:** `tests/fs_write.rs::test_write_rejects_symlink_escape`, `test_write_rejects_nested_symlink_escape`, `test_write_symlink_inside_workspace_is_allowed`, `test_write_rejects_dotdot_with_create_dirs`, `test_write_rejects_absolute_path_outside_workspace`, `test_write_create_dirs_missing_parent_without_flag_fails`, `test_write_rejects_symlink_swap_during_create_dirs`.
- **Результат тестирования:** `tests/fs_write.rs` 14/14 pass; CLI на `/tmp/rtools-audit/fsws9` — каталоги вне workspace не создаются; workspace gates — pass.
- **Остаточный риск:** низкий; `git/branch/{synchronization,auto,safety}.rs` не переводились на `resolve_new_creating` (пути формируются из валидированных имён веток — задокументировано).

### SEC-02 — `parse_slug` без валидации

- **ID:** SEC-02
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** `github/repo.rs::parse_slug` принимал любые непустые части `owner`/`repo`, включая `..` и спецсимволы, которые затем попадали в URL API.
- **Исправление:** `is_valid_slug_part` (непустая, не `.`/`..`, только `[A-Za-z0-9_.-]`) для owner и name; ошибка `invalid repository slug {slug:?}; expected owner/repo`.
- **Изменённые файлы:** `crates/rtools/src/github/repo.rs`.
- **Добавленные тесты:** `github::repo::tests::test_parse_slug_rejects_traversal_and_invalid_chars`.
- **Результат тестирования:** unit `github::repo` pass (lib 206/206); CLI `git repo info --repo "../evil"` → `repository is not hosted on GitHub: invalid repository slug "../evil"; expected owner/repo` без HTTP-запроса.
- **Остаточный риск:** `slug.trim()` снимает обрамляющие пробелы/переводы строки (`"owner/repo\n"` принимается — нормализация, не часть slug).

### SEC-03 — Streaming client без timeout/redirect policy

- **ID:** SEC-03
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** обычный и streaming HTTP-клиенты следовали редиректам на любой хост (утечка `Authorization`/токена), streaming-клиент не имел общего таймаута; `url_is_trusted` не учитывал порт.
- **Исправление:** `url_is_trusted` сравнивает `port_or_known_default`; `trusted_redirect_policy(api_base)` — `redirect::Policy::custom` (≤10 переходов; недоверенный хост → `refusing to follow redirect to untrusted host <target>`), применён к обоим клиентам; streaming-клиент получил `.timeout(Duration::from_secs(30 * 60))`; `map_transport` добавляет цепочку `source` ошибки.
- **Изменённые файлы:** `crates/rtools/src/github/client.rs`.
- **Добавленные тесты:** `tests/github_issues.rs::client_refuses_redirect_to_untrusted_host`, `client_follows_redirect_within_trusted_host`, `client_streaming_redirect_to_untrusted_host_is_refused`; unit-проверка порта в `github::client`.
- **Результат тестирования:** `tests/github_issues.rs` 109/109 pass; CLI на mock `/redir` (`api_base = http://127.0.0.1:18089/redir`) → `GitHub network error: error following redirect for url (...): refusing to follow redirect to untrusted host http://127.0.0.1:9/evil`.
- **Остаточный риск:** доверенным считается `api_base` (включая порт) и `uploads.<host>`; редирект между двумя доверенными хостами (например, смена пути или `api_base` → `uploads`) разрешён.

### SEC-04 — Слабый RNG fallback и отсутствие zeroize в `secrets.rs`

- **ID:** SEC-04
- **Исходный приоритет:** P2
- **Статус:** **FIXED** (COMPAT-03 закрыт этим же исправлением)
- **Первопричина:** `random_bytes_32()` на не-unix платформах собирал «энтропию» из времени/PID; ключевой материал и plaintext не занулялись после использования.
- **Исправление:** `random_bytes_32() -> Result<[u8; 32], GitHubError>` через `getrandom::fill` без fallback (ошибка `operating system random number generator failed: ...`); `Zeroizing` для эфемерного ключа в `set_secret`, plaintext-копии, shared secret в `seal_secret`/`seal_open`; `nonce_input.zeroize()`.
- **Изменённые файлы:** `crates/rtools/src/github/actions/secrets.rs`, `crates/rtools/Cargo.toml` (`getrandom = "0.3"`, `zeroize = { workspace = true }`), `Cargo.lock`.
- **Добавленные тесты:** `github::actions::secrets::tests::test_random_bytes_32_uses_os_entropy`, `test_seal_secret_roundtrip_after_getrandom`.
- **Результат тестирования:** unit `github::actions::secrets` 10/10 pass; `tests/github_actions.rs` 26/26; `tests/github_actions_cli.rs` 19/19.
- **Остаточный риск:** значение секрета, переданное вызывающим (`&str`), зануляется только в копии внутри `secrets.rs`; исходная строка принадлежит вызывающему.

### SEC-05 — Allowlist `exec` обходится shell-обёрткой

- **ID:** SEC-05
- **Исходный приоритет:** P2
- **Статус:** **FIXED** (ARCH-02 закрыт этим же исправлением для allowlist)
- **Первопричина:** allowlist сравнивал basename (`sh`, `env`, `xargs`, symlink-имена), поэтому `env sh -c '…'` или symlink `foo -> sh` проходили при не-shell allowlist.
- **Исправление:** `SHELL_BINARIES` и `WRAPPER_BINARIES`; `resolve_binary` канонизирует путь; symlink на shell/wrapper отклоняется, если shell не в allowlist (исключение — легитимные шимы `cargo`/`rustc` → `rustup` в том же каталоге установки); `env`/`command` без программного операнда разрешены (env-introspection), с операндом — отклоняются; `xargs`/`nohup`/`timeout`/`nice`/`ionice`/`stdbuf`/`setsid` отклоняются всегда; shell разрешён только если сам явно в allowlist.
- **Изменённые файлы:** `crates/rtools/src/execution/policy.rs`.
- **Добавленные тесты:** `tests/exec_command.rs::policy_security::test_exec_rejects_shell_wrapper_for_non_shell_allowlist`, `test_exec_rejects_symlink_impersonation`.
- **Результат тестирования:** `tests/exec_command.rs` 13/13 pass; workspace gates — pass.
- **Остаточный риск:** пользователь, явно разрешивший shell, получает полный доступ к командам shell; allowlist опирается на имена/пути.

### SEC-06 — Env sanitize не удаляет `*_PASSWORD`

- **ID:** SEC-06
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** `should_sanitize_env` проверял узкий набор префиксов/суффиксов, `MY_PASSWORD` доходил до дочернего процесса.
- **Исправление:** расширены суффиксы/подстроки (`*_SECRET*`, `*_TOKEN*`, `*_PASSWORD*`, `*_PASSWD*`, `*_API_KEY*`, `*_CREDENTIAL*`, `*_PRIVATE_KEY*` и др.) и список известных переменных.
- **Изменённые файлы:** `crates/rtools/src/execution/policy.rs`.
- **Добавленные тесты:** `tests/exec_command.rs::policy_security::test_exec_env_sanitize_extra_secrets`.
- **Результат тестирования:** `tests/exec_command.rs` 13/13 pass.
- **Остаточный риск:** переменные с нестандартными именами, не содержащими известных маркеров, не очищаются.

### SEC-07 — CLI `git commit` автоматически включает `GitWrite`

- **ID:** SEC-07
- **Исходный приоритет:** P3
- **Статус:** **OPEN (by design)**
- **Первопричина:** CLI использует trusted `ToolContext`, который пропускает проверку `Permissions::git_write()` (в отличие от агентного `CommitTool`).
- **Исправление:** не требовалось; граница «CLI = trusted, агент = permissions» уже документирована (`docs/tools/git/commit.md`).
- **Изменённые файлы:** —.
- **Добавленные тесты:** —.
- **Результат тестирования:** не применимо.
- **Остаточный риск:** любой процесс, запускающий `rtools git commit`, коммитит без подтверждения (кроме `--dry-run`) — ожидаемое поведение CLI.

### SEC-08 — Токен GitHub хранится как `String` в `GitHubClient`

- **ID:** SEC-08
- **Исходный приоритет:** P3
- **Статус:** **OPEN**
- **Первопричина:** токен хранится в обычной строке и не зануляется при освобождении.
- **Исправление:** не входило в план спринтов.
- **Изменённые файлы:** —.
- **Добавленные тесты:** —.
- **Результат тестирования:** не применимо.
- **Остаточный риск:** токен может остаться в памяти/дампе после освобождения клиента; логирование не выводит его (покрыто `error_message_never_contains_embedded_token`).

### SEC-09 / BUG-08 — `git ci` без таймаута/изоляции/env-scrubbing

- **ID:** SEC-09 / BUG-08 (также FEATURE-10, DOC-06)
- **Исходный приоритет:** P2
- **Статус:** **PARTIALLY_FIXED / MITIGATED**
- **Первопричина:** `execute_stage` вызывал `Command::new("sh")` в toplevel с `child.wait_with_output()` без таймаута и с полным окружением; UI/документация обещали таймаут и изоляцию.
- **Исправление:** `CiSettings.stage_timeout_seconds` (default 600, serde default, валидация >0); `execute_stage` через `execution::command::run_command_unrestricted` (собственная process group, убийство дерева по таймауту, очищенное окружение + `RTOOLS_CI*`/`CARGO_TARGET_DIR`/`CARGO_NET_OFFLINE`, ограничение вывода); `StageReport.timed_out`; по таймауту — `failed`, `exit_code=124`, ошибка `command timed out after Ns (process tree killed): ...`; `docs/tools/git/ci.md` синхронизирована (модель доверия, таймаут, env).
- **Изменённые файлы:** `crates/rtools/src/git/ci/config.rs`, `engine.rs`, `mod.rs`, `crates/rtools/src/execution/command.rs` (`run_command_unrestricted`), `docs/tools/git/ci.md`.
- **Добавленные тесты:** `tests/git_ci.rs::test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets`.
- **Результат тестирования:** `tests/git_ci.rs` 31/31 pass; workspace gates — pass.
- **Остаточный риск:** ФС/сетевой песочницы нет — доверенный `.github/ci.toml` исполняет команды с правами пользователя; семантика `sh -c` сохранена (нужна для pipeline-команд). Out-of-process команды наследуют очищенное, но не пустое env.

### SEC-10 — 5 non-test `unwrap()` в `secrets.rs`

- **ID:** SEC-10
- **Исходный приоритет:** P3
- **Статус:** **FIXED**
- **Первопричина:** `unwrap()` на инвариантах криптографического кода (блоки blake2b, загрузка limb, `le_u32`, nonce `seal_secret`, первый символ имени).
- **Исправление:** заменены на `expect("invariant: ...")` с явным описанием инварианта (panic остаётся только при нарушении внутреннего контракта, но с диагностикой).
- **Изменённые файлы:** `crates/rtools/src/github/actions/secrets.rs`.
- **Добавленные тесты:** существующие `github::actions::secrets` (10 тестов, включая векторы blake2b/poly1305/x25519/xchacha20poly1305).
- **Результат тестирования:** 10/10 pass.
- **Остаточный риск:** отсутствует (инварианты проверены векторами).

### SEC-11 — Пути GitHub-команд не ограничены workspace

- **ID:** SEC-11
- **Исходный приоритет:** P3
- **Статус:** **FIXED (CLI)**; библиотечные API (`ReleaseService::download_assets`, `ActionsService::job_logs`) остаются без привязки к workspace.
- **Первопричина:** `cli/release.rs`, `cli/actions.rs`, `cli/pr.rs`, `cli/github.rs` передавали `--output`/`--file`/`--body-file`/`--notes-file`/`upload <FILE>` напрямую в файловые операции без `WorkspaceSecurity`, допуская запись/чтение за пределами workspace (в том числе через `..` и symlink).
- **Исправление:** `cli/github.rs::Session::{workspace_context, resolve_input, resolve_output_file, resolve_output_dir}`; `read_text_file(session, path)` и `read_comment_text(session, ...)` резолвят пути через `WorkspaceSecurity` (`resolve_existing` / `resolve_new_creating`); `resolve_output_dir` — по-компонентная проверка/создание каталогов внутри workspace с откатом при гонке. Применено к `release download --output`, `release notes generate --output`, `release upload <FILE>`, `release --notes-file`, `actions job logs --output`, `actions secrets set --file`, `pr create/edit/review --body-file`, `issue create/edit --body-file`, `issue comment --file`. Относительные пути — от `--workspace` (по умолчанию `.`); абсолютные, `..` и symlink-выход наружу отклоняются; отсутствующие каталоги внутри workspace создаются.
- **Изменённые файлы:** `crates/rtools/src/cli/github.rs`, `cli/release.rs`, `cli/actions.rs`, `cli/pr.rs`; `docs/tools/git/{release,actions,issue,pr}.md`.
- **Добавленные тесты:** `tests/github_releases_cli.rs::release_paths_outside_workspace_are_rejected`; `tests/github_issues_cli.rs::cli_body_file_outside_workspace_is_rejected`; `tests/github_pr_cli.rs::cli_body_file_outside_workspace_is_rejected`; расширены `tests/github_actions_cli.rs::cli_job_logs_slice_grep_output_and_expired` (`--output ../escape.log`, абсолютный путь) и `cli_secrets_list_set_never_echo_value_and_delete` (`--file` вне workspace, exit 2, без утечки значения); `release_upload_missing_local_file_is_exit_2` (пропущенный файл внутри workspace + абсолютный путь наружу без HTTP). Существующие тесты переведены на `--workspace <tempdir>` + относительные пути (`run_actions_in`/`run_issue_in`/`run_pr_in`/`run_release_in`).
- **Результат тестирования:** `github_releases_cli` 40/40, `github_actions_cli` 19/19, `github_issues_cli` 69/69, `github_pr_cli` 37/37; CLI-проверка: `git release --repo acme/widgets download v1 --output /tmp/rtools-audit/outside11` → `Permission denied: absolute paths are not allowed` (каталог не создан); `git actions --repo acme/widgets secrets set X --file /etc/hosts --yes` → `Permission denied: path outside workspace`.
- **Остаточный риск:** библиотечный Rust API `ReleaseService::download_assets` / `ActionsService::job_logs` не привязан к workspace (ограничение на CLI-слое, встроенный агентный `ToolContext` эти сервисы не использует); `resolve_output_dir` дублирует часть логики `create_verified_dir` (кандидат на рефакторинг).

### BUG-02 — `fs patch` panic (exit 101) insert-after на пустом файле

- **ID:** BUG-02 (TEST-02)
- **Исходный приоритет:** P1
- **Статус:** **FIXED**
- **Первопричина:** `filesystem/patch.rs::patch_insert` индексировал `lines[idx - 1]` при `total == 0`/неверном `idx` без проверки границ.
- **Исправление:** `idx` клампится к `0..=total` (insert after последней строки, включая пустой файл, — валидная вставка в конец); `line 0` / `line > total+1` — `InvalidArgument`.
- **Изменённые файлы:** `crates/rtools/src/filesystem/patch.rs`.
- **Добавленные тесты:** `tests/fs_patch_delete.rs::test_patch_insert_after_empty_file`, `test_patch_insert_line_bounds`.
- **Результат тестирования:** `tests/fs_patch_delete.rs` 14/14 pass.
- **Остаточный риск:** отсутствует.

### BUG-03 / FEATURE-07 / COMPAT-01 — `code format` неработоспособен

- **ID:** BUG-03 / FEATURE-07 / COMPAT-01
- **Исходный приоритет:** P1 / P1 / P2
- **Статус:** **FIXED**
- **Первопричина:** парсер вывода rustfmt не распознавал формат `Diff in <path>:<line>:`, `cwd` запускался не в каталоге манифеста (rustfmt не находил проект), `--kind rust` не поддерживался, `--write` не применял изменения; ruff/eslint/prettier не проверялись на наличие (непонятное `io error`).
- **Исправление:** `code/format.rs` переписан: `Formatter` (`rustfmt`/`ruff`/`prettier`) с алиасами `rust`/`python`/`node`; автоопределение проекта по манифесту с поиском вверх и fallback по расширению; `cwd` = корень проекта; рекурсивный сбор `*.rs` (без `target/` и скрытых каталогов); парсинг `Diff in <path>:<line>:` и `Diff in <path> at line N:`; релятивизация путей к workspace; `--write` применяет изменения, `formatted` корректен в check/write; понятная ошибка при отсутствии бинаря форматтера/линтера (в `format.rs` и `lint.rs`).
- **Изменённые файлы:** `crates/rtools/src/code/format.rs`, `crates/rtools/src/code/lint.rs`.
- **Добавленные тесты:** `tests/code_format.rs::format_rustfmt_auto_discovers_files`, `format_rustfmt_check_detects_diff_and_write_applies`, `format_rustfmt_multiple_paths_from_subdir`, `format_missing_formatter_binary_has_clear_error`, `format_unsupported_kind_errors`, `format_no_manifest_errors`.
- **Результат тестирования:** `tests/code_format.rs` 6/6 pass (тесты с реальным `rustfmt` пропускаются только если бинарь отсутствует — `have_bin`); CLI-прогон на `/tmp/rtools-audit/fmtws2`.
- **Остаточный риск:** функциональность зависит от наличия `rustfmt`/`ruff`/`prettier` в окружении; для `ruff`/`prettier` успешный путь тестами не покрыт (не установлены).

### BUG-04 — `exec command/build/test/check` всегда exit 0

- **ID:** BUG-04
- **Исходный приоритет:** P1
- **Статус:** **FIXED**
- **Первопричина:** `cli/exec.rs` возвращал `ExitCode::SUCCESS` независимо от `exit_code`/`timed_out` отчёта.
- **Исправление:** `command_exit_code(exit_code, timed_out)` — код дочерней команды (1–255) или 124 при таймауте для `exec command`/`exec build`/`exec test`; отчёт печатается до выхода; help и snapshot `help_exec_command.txt` обновлены.
- **Изменённые файлы:** `crates/rtools/src/cli/exec.rs`, `crates/rtools/tests/snapshots/help_exec_command.txt`.
- **Добавленные тесты:** `tests/cli_dispatcher.rs::test_exec_propagates_exit_code` (text/JSON/таймаут), `tests/exec_command.rs::test_exec_propagates_exit_code`.
- **Результат тестирования:** pass; `cli_dispatcher` 229/229, `exec_command` 13/13.
- **Остаточный риск:** отсутствует (код возврата > 255 на unix обрезается до 8 бит, как в POSIX).

### BUG-05 / FEATURE-12 — `fs patch` теряет CRLF

- **ID:** BUG-05 / FEATURE-12
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** patch-операции работали с `\n`-сплитом и склеивали результат через `\n`, теряя `\r\n` и признак завершающего перевода строки.
- **Исправление:** `detect_eol`, `split_lines`, `join_lines`, `split_new_content`; `line_range`/`insert`/`delete` сохраняют CRLF и наличие/отсутствие завершающего перевода строки; вставляемый контент нормализуется к EOL файла.
- **Изменённые файлы:** `crates/rtools/src/filesystem/patch.rs`.
- **Добавленные тесты:** `tests/fs_patch_delete.rs::test_patch_preserves_crlf` (delete/line-range/insert/no-trailing-newline/LF).
- **Результат тестирования:** `tests/fs_patch_delete.rs` 14/14 pass.
- **Остаточный риск:** смешанные EOL в одном файле нормализуются к EOL первой строки (ожидаемо, задокументировано в тесте).

### BUG-06 / COMPAT-04 / FEATURE-09 — таймаут `exec` не убивает потомков

- **ID:** BUG-06 / COMPAT-04 / FEATURE-09
- **Исходный приоритет:** P1 / P1 / P1
- **Статус:** **FIXED**
- **Первопричина:** `execution/command.rs` убивал только прямой child (`child.kill()`), потомки продолжали жить и удерживать stdout/stderr pipe, блокируя возврат.
- **Исправление:** дочерний процесс запускается в собственной process group (`CommandExt::process_group(0)`), по таймауту `kill(-pgid, SIGKILL)` + `child.kill()`/`wait()` (Windows — `taskkill /PID <pid> /T /F`); сбор stdout/stderr через канал с таймаутом 500 мс, чтобы потомок с pipe не блокировал возврат. Зависимость `libc = "0.2"`.
- **Изменённые файлы:** `crates/rtools/src/execution/command.rs`, `crates/rtools/Cargo.toml`, `Cargo.lock`.
- **Добавленные тесты:** `tests/exec_command.rs::test_exec_timeout_kills_process_tree` (фоновый `sleep & wait`, вложенный subshell, pipe-holding потомок).
- **Результат тестирования:** pass; `pgrep` не находит осиротевших `sleep`.
- **Остаточный риск:** Windows-ветка (`taskkill`) тестами не покрыта (тесты выполнялись на macOS); при `SIGKILL` процессу-лидеру его потомки в новой process group убиваются `killpg`.

### BUG-07 — `git diff` невалидный unified diff (`F`/`H` префиксы)

- **ID:** BUG-07 (TEST-05)
- **Исходный приоритет:** P1
- **Статус:** **FIXED**
- **Первопричина:** `git/diff.rs` добавлял `origin()`/`+`/`-`/` ` префиксы ко всем строкам, включая заголовки `diff --git`/`@@`, из-за чего патч не применялся `git apply`.
- **Исправление:** префикс только к content-строкам; заголовки `diff --git`/`@@` печатаются как есть; усечение по `max_bytes` на границе UTF-8.
- **Изменённые файлы:** `crates/rtools/src/git/diff.rs`.
- **Добавленные тесты:** `tests/git_status_diff.rs::test_git_diff_is_valid_unified_diff` (modified/deleted/unicode, `git apply --check` в клоне), `test_git_diff_empty_file_changes_are_valid`.
- **Результат тестирования:** `tests/git_status_diff.rs` 11/11 pass.
- **Остаточный риск:** отсутствует.

### BUG-08 / SEC-09 / FEATURE-10 / DOC-06

- См. блок **SEC-09 / BUG-08** выше — **PARTIALLY_FIXED / MITIGATED** (таймаут, kill дерева, очистка env, `timed_out`; песочницы нет).

### BUG-09 — `git ci` trust-хранилище без TTL/подписи

- **ID:** BUG-09
- **Исходный приоритет:** P3
- **Статус:** **OPEN**
- **Первопричина:** trust-запись конфига `.github/ci.toml` не имеет срока действия и подписи — изменение конфига третьими лицами не обнаруживается.
- **Исправление:** не входило в план спринтов; модель доверия описана в `docs/tools/git/ci.md`.
- **Изменённые файлы:** —.
- **Добавленные тесты:** —.
- **Результат тестирования:** не применимо.
- **Остаточный риск:** сохраняется; доверенный конфиг исполняется в контексте пользователя.

### BUG-10 — `project scan --summary` не показывает top-level каталоги

- **ID:** BUG-10
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** `project/scan.rs` запрашивал `scan` с `summary=true`, и tree-сканер очищал `children`, поэтому top-level каталоги терялись.
- **Исправление:** вызов `tree_scan` с `summary=false`, сохранение `root_node.children` только верхнего уровня (вложенные `children` очищены), удалённые потомки → `omitted_nodes`, затем `report.options.summary = true`.
- **Изменённые файлы:** `crates/rtools/src/project/scan.rs`, `docs/tools/Project.md`.
- **Добавленные тесты:** `project::scan::tests::test_project_summary_includes_top_level_dirs`, `test_project_summary_default_max_depth_one_has_no_descendants`.
- **Результат тестирования:** unit pass; CLI на `/tmp/rtools-audit/pscan`: `['alpha','beta'] omitted=3 files=2 summary=True`.
- **Остаточный риск:** отсутствует.

### BUG-11 / DOC-08 — `diagnostics health` `git.clean = !is_repo`

- **ID:** BUG-11 / DOC-08 (TEST-04)
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** `diagnostics/health.rs` ставил `clean: !is_repo` и `dirty_files: 0` — в git-репозитории всегда `clean=false`, реальное состояние не запрашивалось.
- **Исправление:** `git_health`/`git_health_repo` — `is_repo` через `.git/` или `Repository::discover` (подкаталог репозитория считается репозиторием); `clean=true` только при нуле статусов (включая untracked); не-репозиторий → `is_repo=false, clean=false, dirty_files=0`; ошибка открытия/статуса → fail-closed `clean=false`. `docs/tools/Diagnostics.md` обновлена.
- **Изменённые файлы:** `crates/rtools/src/diagnostics/health.rs`, `docs/tools/Diagnostics.md`.
- **Добавленные тесты:** `tests/diagnostics_health.rs::test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo`.
- **Результат тестирования:** `tests/diagnostics_health.rs` 6/6 pass.
- **Остаточный риск:** `structure_ok`/`has_tests`/`deps.count` по-прежнему смотрят только корень (BUG-12/FEATURE-11 — `OPEN`).

### BUG-12 — `diagnostics health` `structure_ok`/`has_tests`/`deps.count` смотрят только корень

- **ID:** BUG-12 (FEATURE-11)
- **Исходный приоритет:** P2
- **Статус:** **OPEN**
- **Первопричина:** health-детекторы проверяют только файлы в корне workspace.
- **Исправление:** не входило в план спринтов (BUG-11 исправлен отдельно).
- **Изменённые файлы:** —.
- **Добавленные тесты:** —.
- **Результат тестирования:** не применимо.
- **Остаточный риск:** ложные `structure_ok=false`/`has_tests=false`/`deps.count=0` для cargo-workspace/вложенных проектов.

### FUNC-01 / FEATURE-08 — `tree` учитывает только локальный `.gitignore`

- **ID:** FUNC-01 / FEATURE-08
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** `filesystem/tree/scanner.rs` учитывал только локальные `.gitignore` по стеку, игнорируя `.ignore`, `.git/info/exclude`, родительские и глобальный gitignore.
- **Исправление:** собственный `IgnoreLayer` на `regex::Regex` (gitignore-семантика: `!` whitelist, `\!`/`\#`, ведущий `/` — anchor, хвостовой `/` — только каталоги, `**` в трёх позициях, `[abc]`, BOM, хвостовые пробелы); слои: ignore-файлы родительских каталогов (только в git-репозитории) → глобальный gitignore (`core.excludesFile` из `$GIT_CONFIG_GLOBAL`/`~/.gitconfig`, иначе `$XDG_CONFIG_HOME/git/ignore`, иначе `~/.config/git/ignore`) → `.git/info/exclude` → `.gitignore` → `.ignore` корня; слои добавляются при обходе; последнее совпавшее правило побеждает. `docs/tools/Tree.md` описывает источники ignore и ограничения.
- **Изменённые файлы:** `crates/rtools/src/filesystem/tree/scanner.rs`, `docs/tools/Tree.md`.
- **Добавленные тесты:** `tests/tree_fs.rs::test_tree_respects_dot_ignore_and_git_exclude`, `test_tree_respects_parent_gitignore_inside_repo`, `test_tree_respects_global_gitignore`, `test_tree_no_ignore_disables_dot_ignore_and_parent_gitignore`.
- **Результат тестирования:** `tests/tree_fs.rs` 8/8 pass; lib `filesystem::tree` 18/18; `tree_cli` 16/16, `tree_formats` 4/4, `tree_agent` 5/5.
- **Остаточный риск:** собственная реализация игнора, а не `ignore` crate (выбор сделан для совместимости с существующей моделью обхода и явного `respect_gitignore`); экзотические gitignore-конструкции могут отличаться от git — покрыты основные (`!`, `/`, `**`, `[]`); `--follow-links` symlink-циклы тестами не покрыты (pre-existing).

### FUNC-04, FUNC-06, FUNC-07, FUNC-10, FUNC-11, FUNC-12, FUNC-13, FUNC-14 — мелкие поведенческие дефекты

- **ID:** FUNC-04 (P3), FUNC-06 (P3), FUNC-07 (P3), FUNC-10 (P3), FUNC-11 (P3), FUNC-12 (P3), FUNC-13 (P3), FUNC-14 (P3)
- **Исходный приоритет:** P3
- **Статус:** **OPEN**
- **Первопричина:** перечисленные расхождения/стабы (`fs read` границы; `search text` контекст только в JSON; `--name-pattern` + SYMBOL; `git log --limit` vs `-n`; `fs search` deprecated stub; `project symbols` stub; `code lint` exit 0 при warning; `diagnostics errors --source bogus`).
- **Исправление:** не входило в план ремедиации Sprint 1–4.
- **Изменённые файлы:** —. **Добавленные тесты:** —. **Результат тестирования:** не применимо.
- **Остаточный риск:** сохраняется как задокументировано в аудите (P3).

### FUNC-08 / FUNC-09 / FEATURE-05 — `exec check` bogus/lint/format → skipped+passed

- **ID:** FUNC-08 / FUNC-09 / FEATURE-05
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** `execution/check.rs` помечал `lint`/`format` как `skipped: true, passed: true` («deferred to P8»), неизвестные проверки — так же; `passed` считался как «все passed или skipped»; `deps` всегда passed, `timed_out` всегда false.
- **Исправление:** `lint`/`format` реально вызывают `code.lint`/`code.format` (check=true); `lint` проходит только при 0 ошибок и 0 предупреждений; `format` — при `formatted=true`; неизвестный check → `passed=false, skipped=None`, reason `unknown check name "X"; expected one of: build, test, deps, lint, format`; итоговый `passed = checks.all(passed && skipped != Some(true))`; `timed_out` = OR таймаутов `build`/`test`; `timeout_seconds` — общий бюджет с остатком для каждой проверки.
- **Изменённые файлы:** `crates/rtools/src/execution/check.rs`, `docs/tools/Exec.md`.
- **Добавленные тесты:** `tests/exec_check.rs::check_lint_fails_on_lint_error`, `check_timed_out_is_propagated`; обновлены `check_skips_lint_and_format_in_p7` (теперь проверяет реальное выполнение и `skipped: None`), `check_unknown_name_marks_skipped` (теперь `passed: false`, `skipped: None`), `check_full_pipeline_passes_on_clean_crate` (`passed && skipped != Some(true)`).
- **Результат тестирования:** `tests/exec_check.rs` 6/6 pass.
- **Остаточный риск:** `lint` через `exec check` требует установленного `cargo`/clippy/ruff/eslint; `format` зависит от `rustfmt`; для проверки `deps` семантика не менялась (`check_deps_passes_for_valid_manifest`).

### DOC-04, DOC-05 — несоответствующая документация `Code.md`/`Exec.md`

- **ID:** DOC-04, DOC-05
- **Исходный приоритет:** P1
- **Статус:** **FIXED**
- **Первопричина:** документация обещала функциональность, которой не было (`code format`, SIGKILL/таймаут `exec`).
- **Исправление:** после исправления кода синхронизированы `docs/tools/Code.md` (`code.format`: алиасы, автообнаружение, cwd, ошибки, `--write`, семантика `formatted`), `docs/tools/Exec.md` (process-group kill, коды выхода CLI, `exec.check`) и help-текст `exec command` (+ snapshot).
- **Изменённые файлы:** `docs/tools/Code.md`, `docs/tools/Exec.md`, `crates/rtools/src/cli/exec.rs` (help), `crates/rtools/tests/snapshots/help_exec_command.txt`.
- **Добавленные тесты:** help-снапшот `help_exec_command.txt` (snapshot-тест в `cli_dispatcher`).
- **Результат тестирования:** `cli_dispatcher` 229/229 pass; `scripts/docs-lint.sh` — 0 ERROR.
- **Остаточный риск:** остальные расхождения (DOC-01..03, DOC-07, DOC-09) — `OPEN`.

### DOC-06 — `git/ci.md`/help обещают изоляцию и таймаут

- **ID:** DOC-06
- **Исходный приоритет:** P2
- **Статус:** **PARTIALLY_FIXED** (вместе с BUG-08/SEC-09/FEATURE-10)
- **Первопричина:** документация завышала гарантии (`с изоляцией`, таймаут), которых не было в реализации.
- **Исправление:** `docs/tools/git/ci.md` синхронизирована: таймаут этапа (`stage_timeout_seconds`), очистка env, модель доверия, `timed_out`; вводная без завышенного «с изоляцией». Код: таймаут + kill дерева + env-scrubbing есть; ФС/сетевой песочницы нет и она не обещается.
- **Изменённые файлы:** `docs/tools/git/ci.md`.
- **Добавленные тесты:** см. BUG-08/SEC-09 (`tests/git_ci.rs`).
- **Результат тестирования:** `tests/git_ci.rs` 31/31 pass.
- **Остаточный риск:** пользователь ожидающий «изоляцию» получает только таймаут/очистку env — явно указано в документе.

### DOC-08 — `diagnostics health` docs называют `git.clean/dirty_files` заглушками

- **ID:** DOC-08
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** документация описывала поля как заглушки, что перестало быть правдой после BUG-11.
- **Исправление:** `docs/tools/Diagnostics.md` обновлена (семантика `git.is_repo/clean/dirty_files`, включая untracked и fail-closed при ошибке).
- **Изменённые файлы:** `docs/tools/Diagnostics.md`.
- **Добавленные тесты:** `tests/diagnostics_health.rs::test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo`.
- **Результат тестирования:** `tests/diagnostics_health.rs` 6/6 pass.
- **Остаточный риск:** BUG-12 остаётся открытым.

### DOC-01, DOC-02, DOC-03, DOC-07, DOC-09 — прочие расхождения документации

- **ID:** DOC-01, DOC-02, DOC-03, DOC-07, DOC-09
- **Исходный приоритет:** P2/P3
- **Статус:** **OPEN**
- **Первопричина:** ссылки/утверждения в `docs/tools/README.md`, `filesystem/agent.rs` (help-текст), `README`; ложный WARN `docs-lint.sh` (`--i--exclude`).
- **Исправление:** не входило в план спринтов.
- **Изменённые файлы:** —. **Добавленные тесты:** —. **Результат тестирования:** не применимо.
- **Остаточный риск:** незначительные расхождения; `scripts/docs-lint.sh` даёт 2 WARN (не ошибки).

### TEST-02 — Нет тестов на symlink-escape и panic

- **ID:** TEST-02
- **Исходный приоритет:** P1
- **Статус:** **FIXED**
- **Первопричина:** `tests/fs_write.rs` (7 тестов) и `tests/fs_patch_delete.rs` (11) не покрывали symlink-escape, panic-сценарий и границы патча.
- **Исправление:** добавлены тесты SEC-01/BUG-01 (7) и BUG-02 (2) / BUG-05 (1).
- **Изменённые файлы:** `crates/rtools/tests/fs_write.rs`, `crates/rtools/tests/fs_patch_delete.rs`.
- **Добавленные тесты:** см. блоки SEC-01, BUG-02, BUG-05.
- **Результат тестирования:** `fs_write` 14/14, `fs_patch_delete` 14/14 pass.
- **Остаточный риск:** отсутствует.

### TEST-03 — `code_format` только error-тесты

- **ID:** TEST-03
- **Исходный приоритет:** P1
- **Статус:** **FIXED**
- **Первопричина:** `tests/code_format.rs` содержал только 3 error-теста, успешный путь `rustfmt` не проверялся.
- **Исправление:** переписан `tests/code_format.rs` (6 тестов: auto-discover, check+write, multiple paths, unsupported kind, missing binary, no manifest).
- **Изменённые файлы:** `crates/rtools/tests/code_format.rs`.
- **Добавленные тесты:** см. BUG-03.
- **Результат тестирования:** 6/6 pass.
- **Остаточный риск:** тесты зависят от наличия `rustfmt` (`have_bin` → skip-on-missing).

### TEST-04 — `diagnostics_health` без git-репо

- **ID:** TEST-04
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** тесты не создавали git-репозиторий.
- **Исправление:** добавлены `test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo`; `tests/diagnostics_health.rs` 6 тестов.
- **Изменённые файлы:** `crates/rtools/tests/diagnostics_health.rs`.
- **Добавленные тесты:** см. BUG-11.
- **Результат тестирования:** 6/6 pass.
- **Остаточный риск:** нет тестов на BUG-12 (рекурсивная структура).

### TEST-05 — Нет тестов на diff/таймаут/exit code/ci

- **ID:** TEST-05
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** `git_diff`, `git_ci`, `exec_command` не проверяли валидность patch, таймаут и exit code.
- **Исправление:** добавлены `test_git_diff_is_valid_unified_diff`, `test_git_diff_empty_file_changes_are_valid` (`git_status_diff`), `test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets` (`git_ci`), `test_exec_timeout_kills_process_tree`, `test_exec_propagates_exit_code` (`exec_command`), `tests/cli_dispatcher.rs::test_exec_propagates_exit_code`.
- **Изменённые файлы:** `crates/rtools/tests/git_status_diff.rs`, `tests/git_ci.rs`, `tests/exec_command.rs`, `tests/cli_dispatcher.rs`.
- **Добавленные тесты:** см. BUG-04, BUG-06, BUG-07, BUG-08.
- **Результат тестирования:** `git_status_diff` 11/11, `git_ci` 31/31, `exec_command` 13/13, `cli_dispatcher` 229/229 pass.
- **Остаточный риск:** отсутствует.

### COMPAT-01 — ruff/eslint не проверяются на наличие

- **ID:** COMPAT-01
- **Исходный приоритет:** P2
- **Статус:** **FIXED** (в составе BUG-03)
- **Первопричина:** `code/lint.rs`/`code/format.rs` запускали отсутствующий бинарь и возвращали `io error: No such file or directory`.
- **Исправление:** проверка наличия бинаря и понятная ошибка (`... not found; install ... or ...`) в обоих модулях.
- **Изменённые файлы:** `crates/rtools/src/code/format.rs`, `crates/rtools/src/code/lint.rs`.
- **Добавленные тесты:** `tests/code_format.rs::format_missing_formatter_binary_has_clear_error`.
- **Результат тестирования:** pass.
- **Остаточный риск:** `ruff`/`eslint` не установлены — успешный путь не проверен; ошибка отсутствия покрыта.

### COMPAT-02, COMPAT-05 — Windows-ветка `git ci` и зависимость от `git` в PATH

- **ID:** COMPAT-02 (P2), COMPAT-05 (P3)
- **Исходный приоритет:** P2 / P3
- **Статус:** **OPEN**
- **Первопричина:** `git ci` использует `sh -c` (нет Windows-ветки), прямой спавн `git` не задокументирован.
- **Исправление:** не входило в план спринтов; для kill дерева добавлен Windows fallback `taskkill /T /F` (BUG-06).
- **Изменённые файлы:** —. **Добавленные тесты:** —. **Результат тестирования:** не применимо (только macOS).
- **Остаточный риск:** на Windows `git ci` неработоспособен; требует `git` в PATH.

### COMPAT-03 — Слабый RNG non-unix

- **ID:** COMPAT-03
- **Исходный приоритет:** P2
- **Статус:** **FIXED** (в составе SEC-04)
- **Первопричина:** fallback-генератор на время/PID вне unix.
- **Исправление:** `getrandom::fill` на всех платформах, без fallback.
- **Изменённые файлы:** `crates/rtools/src/github/actions/secrets.rs`.
- **Добавленные тесты:** `test_random_bytes_32_uses_os_entropy`.
- **Результат тестирования:** pass.
- **Остаточный риск:** не-unix платформы отдельно не проверялись.

### COMPAT-04 — Таймаут без process group

- См. блок **BUG-06 / COMPAT-04 / FEATURE-09** — **FIXED**.

### ARCH-01 — Дублирование CLI-парсеров/форматтеров

- **ID:** ARCH-01
- **Исходный приоритет:** P2
- **Статус:** **OPEN**
- **Первопричина:** общие парсеры/форматтеры разбросаны по `cli/*.rs`.
- **Исправление:** не входило в план спринтов.
- **Изменённые файлы:** —. **Добавленные тесты:** —. **Результат тестирования:** не применимо.
- **Остаточный риск:** поддерживаемость; в SEC-11 частично введены общие `Session::resolve_*`-методы.

### ARCH-02 — Политика workspace/shell обходится

- **ID:** ARCH-02
- **Исходный приоритет:** P2
- **Статус:** **FIXED**
- **Первопричина:** проверки workspace/allowlist были размазаны и обходились в `write.rs` (symlink-escape, SEC-01) и `git/ci/engine.rs` (shell в toplevel, SEC-05/SEC-09).
- **Исправление:** `WorkspaceSecurity::resolve_new_creating` централизован для `fs write` и GitHub CLI (`Session::resolve_*`); allowlist-shell нормализован в `execution/policy.rs`; `git ci` переведён на общую `run_command_unrestricted`.
- **Изменённые файлы:** `crates/rtools/src/security.rs`, `filesystem/write.rs`, `cli/github.rs`, `execution/policy.rs`, `execution/command.rs`, `git/ci/engine.rs`.
- **Добавленные тесты:** см. SEC-01, SEC-05, SEC-09, SEC-11.
- **Результат тестирования:** pass.
- **Остаточный риск:** `git/ci` по-прежнему исполняет `sh -c` (модель доверия задокументирована); `resolve_output_dir` частично дублирует `create_verified_dir`.

### ARCH-03, ARCH-04 — скрипты `rtools_inspect.sh`/`rtools_audit.sh`

- **ID:** ARCH-03 (P3), ARCH-04 (P3)
- **Исходный приоритет:** P3
- **Статус:** **OPEN**
- **Первопричина:** зависеть от PATH-версии, смешивание потоков; `python3` и отсутствие валидации JSON.
- **Исправление:** не входило в план спринтов.
- **Изменённые файлы:** —. **Добавленные тесты:** —. **Результат тестирования:** не применимо. **Остаточный риск:** сохраняется.

### PERF-01 — `cl100k_base` — узкое место

- **ID:** PERF-01
- **Исходный приоритет:** P2
- **Статус:** **OPEN**
- **Первопричина:** токенизация в горячем пути (tree/stats) — основная стоимость.
- **Исправление:** не входило в план спринтов.
- **Изменённые файлы:** —. **Добавленные тесты:** —. **Результат тестирования:** не применимо.
- **Остаточный риск:** производительность на больших деревьях без изменений.

### PERF-02, PERF-03, PERF-04 — медленные команды

- **ID:** PERF-02 (`project stats` 3.52 s), PERF-03 (`diagnostics errors` 15.3 s), PERF-04 (`exec check --check build` 24.8 s)
- **Исходный приоритет:** P3
- **Статус:** **OPEN**
- **Первопричина:** не профилировались (в ремедиации не ставились цели по производительности).
- **Исправление:** не входило в план спринтов; `exec check` получил общий таймаут-бюджет (`timeout_seconds`) и остаток бюджета для каждой проверки (FUNC-08/FUNC-09) — это не оптимизация скорости, но защита от зависания.
- **Изменённые файлы:** `crates/rtools/src/execution/check.rs` (в составе FUNC-08/09).
- **Добавленные тесты:** `check_timed_out_is_propagated`.
- **Результат тестирования:** не применимо (бенчмарки не проводились).
- **Остаточный риск:** сохраняется.

### FEATURE-01..04, 06 — недостающие возможности

- **ID:** FEATURE-01 (`project symbols`), FEATURE-02 (`fs search`), FEATURE-03 (`git actions list`), FEATURE-04 (форматы csv/ndjson), FEATURE-06 (`code lint --deny-warnings`)
- **Исходный приоритет:** P2/P3
- **Статус:** **OPEN**
- **Первопричина:** не реализованы/стабы.
- **Исправление:** не входило в план спринтов.
- **Изменённые файлы:** —. **Добавленные тесты:** —. **Результат тестирования:** не применимо. **Остаточный риск:** сохраняется.

### FEATURE-05 — `exec check` не реализует `lint`/`format`

- **ID:** FEATURE-05
- **Исходный приоритет:** P2
- **Статус:** **FIXED** (см. FUNC-08/FUNC-09/FEATURE-05)

### FEATURE-07 — `code format` не поддерживает `--kind rust`/`--write`

- **ID:** FEATURE-07
- **Исходный приоритет:** P1
- **Статус:** **FIXED** (см. BUG-03)

### FEATURE-08 — `tree` не использует `ignore` crate

- **ID:** FEATURE-08
- **Исходный приоритет:** P2
- **Статус:** **FIXED** (см. FUNC-01; реализовано собственным `IgnoreLayer` с gitignore-семантикой вместо `ignore` crate — осознанный выбор, задокументировано в тестах)

### FEATURE-09 — `exec` не поддерживает process-group kill

- **ID:** FEATURE-09
- **Исходный приоритет:** P1
- **Статус:** **FIXED** (см. BUG-06/COMPAT-04)

### FEATURE-10 — `git ci` не имеет таймаута/изоляции/env-scrubbing

- **ID:** FEATURE-10
- **Исходный приоритет:** P2
- **Статус:** **PARTIALLY_FIXED** (см. SEC-09/BUG-08: таймаут, kill дерева, очистка env — есть; песочницы ФС/сети нет)

### FEATURE-11 — `diagnostics health` не вычисляет реальное состояние git и не рекурсирует структуру

- **ID:** FEATURE-11
- **Исходный приоритет:** P2
- **Статус:** **PARTIALLY_FIXED** (состояние git реализовано — BUG-11 FIXED; рекурсивная структура/deps — OPEN как BUG-12)
- **Первопричина:** health-детекторы смотрели только корень.
- **Исправление:** git-часть исправлена (BUG-11); рекурсия — нет.
- **Изменённые файлы:** `crates/rtools/src/diagnostics/health.rs`.
- **Добавленные тесты:** `tests/diagnostics_health.rs::test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo`.
- **Результат тестирования:** 6/6 pass.
- **Остаточный риск:** ложные отрицательные `structure_ok`/`has_tests`/`deps.count` для вложенных проектов.

### FEATURE-12 — `fs patch` не сохраняет CRLF

- **ID:** FEATURE-12
- **Исходный приоритет:** P2
- **Статус:** **FIXED** (см. BUG-05)

---

## 7. Изменённые файлы

### 7.1 Исходный код (`crates/rtools/src`)

| Файл | Находки | Суть |
|---|---|---|
| `security.rs` | SEC-01, BUG-01, ARCH-02 | `WorkspaceSecurity::resolve_new_creating` (+142) |
| `filesystem/write.rs` | SEC-01, BUG-01 | использует `resolve_new_creating` |
| `filesystem/patch.rs` | BUG-02, BUG-05, FEATURE-12 | границы insert, CRLF |
| `code/format.rs` | BUG-03, FEATURE-07, COMPAT-01 | переписан |
| `code/lint.rs` | COMPAT-01 | проверка наличия бинаря |
| `cli/exec.rs` | BUG-04, DOC-04/05 | `command_exit_code`, help |
| `execution/command.rs` | BUG-06, COMPAT-04, FEATURE-09, BUG-08 | process group, kill дерева, `run_command_unrestricted` |
| `execution/policy.rs` | SEC-05, SEC-06, ARCH-02 | shell/wrapper запрет, env sanitize |
| `execution/check.rs` | FUNC-08, FUNC-09, FEATURE-05 | lint/format/deps, unknown, timed_out |
| `git/diff.rs` | BUG-07 | заголовки без префиксов |
| `git/ci/config.rs`, `engine.rs`, `mod.rs` | BUG-08, SEC-09, FEATURE-10, DOC-06 | таймаут stage, env, `timed_out` |
| `diagnostics/health.rs` | BUG-11, DOC-08 | реальное состояние git |
| `project/scan.rs` | BUG-10 | top-level children |
| `filesystem/tree/scanner.rs` | FUNC-01, FEATURE-08 | `IgnoreLayer` |
| `github/client.rs` | SEC-03 | redirect policy + timeout |
| `github/actions/secrets.rs` | SEC-04, SEC-10, COMPAT-03 | `getrandom`, `Zeroizing`, `expect` |
| `github/repo.rs` | SEC-02 | `is_valid_slug_part` |
| `cli/github.rs`, `cli/release.rs`, `cli/actions.rs`, `cli/pr.rs` | SEC-11 | workspace-ограничение путей |
| `crates/rtools/Cargo.toml`, `Cargo.lock` | SEC-04, BUG-06 | `getrandom`, `libc`, `zeroize`; `Cargo.lock` также содержит `0.1.7 → 0.1.8` (не входило в ремедиацию) |

### 7.2 Тесты (`crates/rtools/tests`)

`cli_dispatcher.rs` (229; +1 тест, обновлён snapshot), `code_format.rs` (6), `diagnostics_health.rs` (6), `exec_check.rs` (6), `exec_command.rs` (13), `fs_patch_delete.rs` (14), `fs_write.rs` (14), `git_ci.rs` (31), `git_status_diff.rs` (11), `github_actions_cli.rs` (19), `github_issues.rs` (109), `github_issues_cli.rs` (69), `github_pr_cli.rs` (37), `github_releases_cli.rs` (40), `tree_fs.rs` (8), `snapshots/help_exec_command.txt`. Unit-тесты добавлены в `github/actions/secrets.rs`, `github/repo.rs`, `project/scan.rs`.

### 7.3 Документация

`docs/tools/Code.md`, `docs/tools/Exec.md`, `docs/tools/Tree.md`, `docs/tools/Project.md`, `docs/tools/Diagnostics.md`, `docs/tools/git/ci.md`, `docs/tools/git/release.md`, `docs/tools/git/actions.md`, `docs/tools/git/issue.md`, `docs/tools/git/pr.md`, `docs/README.md` (раздел «`rtools` audit»), `docs/audit/{SECURITY_AUDIT,RTOOLS_FULL_AUDIT,ROADMAP,TEST_COVERAGE_AUDIT,AUDIT_PROGRESS,REMEDIATION_REPORT}.md`.

---

## 8. Добавленные и изменённые тесты

- **Новые test-функции (34):** 7 `fs_write`, 3 `fs_patch_delete`, 4 `code_format`, 4 `exec_command` (+3 внутри `policy_security`), 2 `exec_check`, 2 `git_status_diff`, 2 `git_ci`, 2 `diagnostics_health`, 4 `tree_fs`, 3 `github_issues`, 3 CLI-GitHub negative (`release_paths_outside_workspace_are_rejected`, `cli_body_file_outside_workspace_is_rejected` ×2), 1 `cli_dispatcher` (`test_exec_propagates_exit_code`), 2 unit `github::actions::secrets`, 1 unit `github::repo`, 2 unit `project::scan`.
- **Новые test-кейсы внутри существующих тестов (11):** расширения `github_actions_cli::cli_job_logs_slice_grep_output_and_expired` (отказы `--output`: `../escape.log` и абсолютный путь), `cli_secrets_list_set_never_echo_value_and_delete` (`--file` вне workspace), `github_releases_cli::release_upload_missing_local_file_is_exit_2` (нет файла внутри workspace + абсолютный путь наружу), `github_releases_cli::release_paths_outside_workspace_are_rejected` (output-dir, notes-file, notes generate и др.), `github_releases_cli::release_uploads`/`--max-bytes` (переведены на `run_release_in`), обновлённые проверки в `exec_check`.
- **Адаптированные тесты:** CLI-GitHub пути переведены на `--workspace <tempdir>` + относительные; `exec_check` — под новую семантику (`skipped: None`, `passed: false` для bogus, `passed && skipped != Some(true)`). Тесты не удалялись.
- **Итог:** `cargo test -p rtools --tests -- --list` → **1304** теста (было 1260): unit 199 → 206, integration 1061 → 1098; 47 файлов в `tests/` + `common/github_fixtures.rs`, 49 тестовых бинарей. Все проходят (`1304 passed; 0 failed; 0 ignored`).

---

## 9. Результаты тестирования

### 9.1 Финальные проверки (2026-12-20, полное рабочее дерево, после всех правок)

| Команда | Результат | Детали |
|---|---|---|
| `cargo fmt --all -- --check` | **exit 0** | без замечаний |
| `cargo check --workspace` | **exit 0** | только manifest-предупреждения (`unused workspace dependency`/`unused dependency`/`unused field`) |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **exit 0** | 0 ошибок; те же manifest-предупреждения (`workspace`: 3, `rtools`: 3, `routerai-errors`: 1, `routerai-security`: 2, `routerai-skill`: 1) |
| `cargo test --workspace` | **exit 0** | 1590 passed, 0 failed, 3 ignored (92 test-цели; ignored — `universal-ai` `crash_recovery` 1, `agent_budget` 1, `agent_tool_loop` 1, pre-existing) |
| `cargo test -p rtools --tests` | **exit 0** | 1304 passed, 0 failed, 0 ignored (49 бинарей, 160 файлов snapshots/159 help-snapshots) |
| `scripts/docs-lint.sh` | **0 ERROR, 2 WARN** (exit 0) | WARN: `--i--exclude` (известный DOC-09) и `--porcelain` (появился после упоминания в `docs/tools/Diagnostics.md`); `--self-test` → ok |
| `git diff --check` | **exit 0** | нет whitespace-ошибок |

### 9.2 По наборам тестов (`cargo test -p rtools`, после ремедиации)

| Бинарь / файл | Тестов | Результат |
|---|---:|---|
| `src/lib.rs` (unit) | 206 | pass |
| `cli_dispatcher` | 229 | pass (159 snapshot + 70 явных) |
| `github_issues` | 109 | pass |
| `github_issues_cli` | 69 | pass |
| `github_releases` | 63 | pass |
| `github_pr` | 42 | pass |
| `github_releases_cli` | 40 | pass |
| `github_pr_cli` | 37 | pass |
| `search_symbols` | 37 | pass |
| `git_ci` | 31 | pass |
| `search_references` | 29 | pass |
| `search_text` | 28 | pass |
| `github_actions` | 26 | pass |
| `git_branch_management` | 25 | pass |
| `github_tags` | 24 | pass |
| `git_merge_policy` | 23 | pass |
| `git_branch_discovery` | 21 | pass |
| `git_branch_policy` | 20 | pass |
| `github_actions_cli` | 19 | pass |
| `tree_cli` | 16 | pass |
| `search_files` | 16 | pass |
| `git_sha256_full` | 14 | pass |
| `fs_write` | 14 | pass |
| `fs_patch_delete` | 14 | pass |
| `fs_list` | 13 | pass |
| `exec_command` | 13 | pass |
| `git_status_diff` | 11 | pass |
| `security_policy` | 11 | pass |
| `registry_full` | 10 | pass |
| `git_log_blame` | 10 | pass |
| `tree_fs` | 8 | pass |
| `fs_read` | 7 | pass |
| `git_changes` | 7 | pass |
| `code_format` | 6 | pass |
| `diagnostics_health` | 6 | pass |
| `exec_check` | 6 | pass |
| `git_commit` | 6 | pass |
| `tree_agent` | 5 | pass |
| `git_branch` | 5 | pass |
| `code_diff` | 5 | pass |
| `tree_formats` | 4 | pass |
| `code_analyze` | 4 | pass |
| `exec_build` | 3 | pass |
| `diagnostics_explain` | 3 | pass |
| `git_sha_objects` | 3 | pass |
| `exec_test` | 2 | pass |
| `diagnostics_errors` | 2 | pass |
| `code_lint` | 2 | pass |
| **Итого** | **1304** | **0 failed** |

### 9.3 CLI-верификация (вручную, на моке/временных каталогах)

- SEC-01: `fsws9`/`outside9` — каталоги вне workspace не создаются.
- BUG-02/BUG-05: `patchws` — вставка в пустой файл без panic, CRLF сохранён.
- BUG-03: `fmtws2` — `code format` обнаруживает проект, check/write работают.
- BUG-10: `pscan` — `['alpha','beta'] omitted=3 files=2 summary=True`.
- FUNC-01: `igws`/`igws2` — `.ignore`, `.git/info/exclude`, родительский и глобальный gitignore учтены (`fakehome`).
- SEC-02: `git repo info --repo "../evil"` → `invalid repository slug "../evil"; expected owner/repo` (без HTTP).
- SEC-03: mock `/redir` → `refusing to follow redirect to untrusted host http://127.0.0.1:9/evil`.
- SEC-11: `git release --repo acme/widgets download v1 --output /tmp/rtools-audit/outside11` → `Permission denied: absolute paths are not allowed` (каталог не создан); `git actions --repo acme/widgets secrets set X --file /etc/hosts --yes` → `Permission denied: path outside workspace`.

---

## 10. Проверка отсутствия регрессий

- Все ранее существовавшие тесты (1260) выполняются и проходят; изменённые тесты адаптированы, а не удалены; количество тестов выросло на 45.
- `cargo test --workspace` (включая `universal-ai` и другие крейты) — 1590 passed, 0 failed; 3 ignored pre-existing.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings` — 0 ошибок; предупреждения только manifest-уровня (`unused dependency`), не связанные с изменениями (в `HEAD` те же).
- `cargo fmt --all -- --check` — чисто.
- `scripts/docs-lint.sh --self-test` — ok; основные проверки (ссылки, флаги, имена) — без ошибок после обновления `docs/README.md`.
- Help-снапшоты: изменён один (`help_exec_command.txt`) в соответствии с новым поведением; остальные 158 без изменений.
- Новых P0/P1-находок в ходе ремедиации не обнаружено.

---

## 11. Публичные изменения поведения

| Команда / API | Было | Стало | Документация |
|---|---|---|---|
| `rtools exec command/build/test` | exit 0 всегда | exit = код дочерней команды (1–255) / 124 при таймауте | `docs/tools/Exec.md`, `cli/exec.rs` help |
| `rtools exec check` | `lint`/`format`/неизвестные → `skipped: true, passed: true`; `deps` всегда pass; `timed_out` всегда false | реальный запуск `lint`/`format`; неизвестная → `passed: false, skipped: None`; `passed` = все `passed && skipped != Some(true)`; `timed_out` = OR build/test | `docs/tools/Exec.md` |
| `execution::command` | таймаут убивал только direct child | process-group kill (`killpg`/`taskkill /T`), неблокирующий сбор вывода | `docs/tools/Exec.md` |
| `execution::policy::ShellPolicy` | allowlist по basename | канонизация пути, запрет shell/wrapper-обёрток; `env`/`command` без операнда разрешены | `docs/tools/Exec.md` |
| `rtools code format` | rustfmt-вывод не парсился, `--kind rust`/`--write` не работали | корректный парсинг diff, `cwd` = корень проекта, автоопределение, `--kind rust`, `--write`, понятная ошибка при отсутствии форматтера | `docs/tools/Code.md` |
| `rtools code lint` | `io error` при отсутствии бинаря | понятная ошибка `not found` | `docs/tools/Code.md` |
| `rtools fs patch` | panic на insert-after в пустой файл; терял CRLF | без panic (`InvalidArgument` для неверного line), CRLF сохраняется | `docs/tools/Fs.md` (поведение в тестах; отдельная правка не требовалась) |
| `rtools fs write --create-dirs` | создавал каталоги вне workspace через symlink | отклоняет symlink-выход за workspace | `docs/tools/Fs.md` (существующее обещание) |
| `git diff` (инструмент) | заголовки с префиксами, патч не применялся | валидный unified diff | `docs/tools/Git.md` (существующее обещание) |
| `rtools git ci` | без таймаута/очистки env | `stage_timeout_seconds` (default 600), kill дерева, env-scrubbing, `timed_out` | `docs/tools/git/ci.md` |
| `rtools tree` | только локальные `.gitignore` | + `.ignore`, `.git/info/exclude`, родительские и глобальный gitignore, `core.excludesFile` | `docs/tools/Tree.md` |
| `rtools project scan` | `--summary` терял top-level каталоги | `root_node.children` заполнен | `docs/tools/Project.md` |
| `rtools diagnostics health` | `git.clean = !is_repo` | реальный статус (`clean=true` только при 0 изменений/untracked; не-репо → `clean=false`; ошибка → fail-closed) | `docs/tools/Diagnostics.md` |
| GitHub CLI (`release`, `actions`, `issue`, `pr`) | `--output`/`--file`/`--body-file`/`--notes-file`/`upload <FILE>` без ограничения | только внутри `--workspace` (по умолчанию `.`); абсолютные, `..`, symlink-выход наружу отклоняются | `docs/tools/git/{release,actions,issue,pr}.md` |
| `github::repo::parse_slug` (lib) | принимал `..`/спецсимволы | `invalid repository slug ...; expected owner/repo` | `SECURITY_AUDIT.md` |
| `github` HTTP-клиент (lib) | следовал редиректам на любой хост; streaming без timeout | доверенный хост+порт, ≤10 редиректов, timeout 30 мин у streaming | `SECURITY_AUDIT.md` |
| `github::actions::secrets::seal_*` (lib) | RNG fallback | только OS entropy | `SECURITY_AUDIT.md` |

> Примечание: `docs/tools/Fs.md` и `docs/tools/Git.md` не редактировались — новое поведение соответствует уже обещанному в них; фактические изменения отражены в тестах.

---

## 12. Сводная таблица статусов

### 12.1 Таблица `ID | Приоритет | Статус до | Статус после | Тест | Результат`

| ID | Приоритет | Статус до | Статус после | Тест | Результат |
|---|---|---|---|---|---|
| SEC-01 / BUG-01 | P0 | CONFIRMED | FIXED | `tests/fs_write.rs` (7 новых) | pass (14/14) |
| BUG-02 | P1 | CONFIRMED | FIXED | `fs_patch_delete::test_patch_insert_after_empty_file`, `test_patch_insert_line_bounds` | pass |
| BUG-03 | P1 | CONFIRMED | FIXED | `tests/code_format.rs` (6) | pass (6/6) |
| BUG-04 | P1 | CONFIRMED | FIXED | `cli_dispatcher::test_exec_propagates_exit_code`, `exec_command::test_exec_propagates_exit_code` | pass |
| BUG-06 | P1 | CONFIRMED | FIXED | `exec_command::test_exec_timeout_kills_process_tree` | pass |
| BUG-07 | P1 | CONFIRMED | FIXED | `git_status_diff::test_git_diff_is_valid_unified_diff`, `test_git_diff_empty_file_changes_are_valid` | pass |
| DOC-04 | P1 | CONFIRMED | FIXED | snapshot `help_exec_command.txt`; `docs/tools/Code.md` | pass / docs-lint 0 ERROR |
| DOC-05 | P1 | CONFIRMED | FIXED | snapshot `help_exec_command.txt`; `docs/tools/Exec.md` | pass / docs-lint 0 ERROR |
| TEST-02 | P1 | CONFIRMED | FIXED | `tests/fs_write.rs`, `tests/fs_patch_delete.rs` | pass |
| TEST-03 | P1 | CONFIRMED | FIXED | `tests/code_format.rs` | pass (6/6) |
| COMPAT-04 | P1 | CONFIRMED | FIXED | `exec_command::test_exec_timeout_kills_process_tree` | pass |
| FEATURE-07 | P1 | CONFIRMED | FIXED | `tests/code_format.rs` (`--kind rust`, `--write`) | pass |
| FEATURE-09 | P1 | CONFIRMED | FIXED | `exec_command::test_exec_timeout_kills_process_tree` | pass |
| SEC-02 | P2 | CONFIRMED (POTENTIAL impact) | FIXED | `github::repo::tests::test_parse_slug_rejects_traversal_and_invalid_chars` | pass |
| SEC-03 | P2 | LIKELY | FIXED | `github_issues::client_refuses_redirect_to_untrusted_host`, `client_follows_redirect_within_trusted_host`, `client_streaming_redirect_to_untrusted_host_is_refused` | pass (109/109) |
| SEC-04 | P2 | LIKELY | FIXED | `actions::secrets::tests::test_random_bytes_32_uses_os_entropy`, `test_seal_secret_roundtrip_after_getrandom` | pass |
| SEC-05 | P2 | CONFIRMED | FIXED | `exec_command::policy_security::test_exec_rejects_shell_wrapper_for_non_shell_allowlist`, `test_exec_rejects_symlink_impersonation` | pass |
| SEC-06 | P2 | CONFIRMED | FIXED | `exec_command::policy_security::test_exec_env_sanitize_extra_secrets` | pass |
| SEC-09 | P2 | CONFIRMED | PARTIALLY_FIXED / MITIGATED | `git_ci::test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets` | pass |
| BUG-05 | P2 | CONFIRMED | FIXED | `fs_patch_delete::test_patch_preserves_crlf` | pass |
| BUG-08 | P2 | CONFIRMED | PARTIALLY_FIXED / MITIGATED | `git_ci::test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets` | pass |
| BUG-10 | P2 | CONFIRMED | FIXED | `project::scan::tests::test_project_summary_includes_top_level_dirs`, `test_project_summary_default_max_depth_one_has_no_descendants` | pass |
| BUG-11 | P2 | CONFIRMED | FIXED | `diagnostics_health::test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo` | pass (6/6) |
| BUG-12 | P2 | CONFIRMED | OPEN | — | — |
| FUNC-01 | P2 | CONFIRMED | FIXED | `tree_fs::test_tree_respects_dot_ignore_and_git_exclude`, `test_tree_respects_parent_gitignore_inside_repo`, `test_tree_respects_global_gitignore`, `test_tree_no_ignore_disables_dot_ignore_and_parent_gitignore` | pass (8/8) |
| FUNC-08 | P2 | CONFIRMED | FIXED | `exec_check::check_unknown_name_marks_skipped`, `check_lint_fails_on_lint_error`, `check_skips_lint_and_format_in_p7` | pass (6/6) |
| FUNC-09 | P2 | CONFIRMED | FIXED | `exec_check::check_timed_out_is_propagated`, `check_full_pipeline_passes_on_clean_crate` | pass |
| PERF-01 | P2 | CONFIRMED | OPEN | — | — |
| ARCH-02 | P2 | CONFIRMED | FIXED | `fs_write` symlink-тесты, `policy_security`, `github_*_cli` workspace-тесты | pass |
| TEST-04 | P2 | CONFIRMED | FIXED | `diagnostics_health::test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo` | pass |
| TEST-05 | P2 | CONFIRMED | FIXED | `git_status_diff`, `git_ci`, `exec_command`, `cli_dispatcher` | pass |
| DOC-06 | P2 | CONFIRMED | PARTIALLY_FIXED | `git_ci::test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets`; `docs/tools/git/ci.md` | pass |
| DOC-08 | P2 | CONFIRMED | FIXED | `diagnostics_health` git-тесты; `docs/tools/Diagnostics.md` | pass |
| COMPAT-01 | P2 | CONFIRMED | FIXED | `code_format::format_missing_formatter_binary_has_clear_error` | pass |
| COMPAT-02 | P2 | LIKELY | OPEN | — | — |
| COMPAT-03 | P2 | LIKELY | FIXED | `actions::secrets::tests::test_random_bytes_32_uses_os_entropy` | pass |
| FEATURE-05 | P2 | CONFIRMED | FIXED | `exec_check::check_skips_lint_and_format_in_p7`, `check_lint_fails_on_lint_error` | pass |
| FEATURE-08 | P2 | CONFIRMED | FIXED | `tests/tree_fs.rs` (4 новых) | pass |
| FEATURE-10 | P2 | CONFIRMED | PARTIALLY_FIXED | `git_ci::test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets` | pass |
| FEATURE-11 | P2 | CONFIRMED | PARTIALLY_FIXED | `diagnostics_health` git-тесты (git-часть) | pass |
| FEATURE-12 | P2 | CONFIRMED | FIXED | `fs_patch_delete::test_patch_preserves_crlf` | pass |
| SEC-07 | P3 | LIKELY | OPEN (by design) | — | — |
| SEC-08 | P3 | CONFIRMED | OPEN | `github::repo::tests::error_message_never_contains_embedded_token` (не про хранение) | — |
| SEC-10 | P3 | CONFIRMED | FIXED | `actions::secrets::tests` (10) | pass |
| SEC-11 | P3 | POTENTIAL | FIXED (CLI) | `github_releases_cli::release_paths_outside_workspace_are_rejected`, `github_issues_cli`/`github_pr_cli::cli_body_file_outside_workspace_is_rejected`, `github_actions_cli` (2 расширения) | pass |
| FUNC-04 | P3 | CONFIRMED | OPEN | — | — |
| FUNC-06 | P3 | CONFIRMED | OPEN | — | — |
| FUNC-07 | P3 | CONFIRMED | OPEN | — | — |
| FUNC-10 | P3 | CONFIRMED | OPEN | — | — |
| FUNC-11 | P3 | CONFIRMED | OPEN | — | — |
| FUNC-12 | P3 | CONFIRMED | OPEN | — | — |
| FUNC-13 | P3 | CONFIRMED | OPEN | — | — |
| FUNC-14 | P3 | CONFIRMED | OPEN | — | — |
| BUG-09 | P3 | CONFIRMED | OPEN | — | — |
| PERF-02 | P3 | CONFIRMED | OPEN | — | — |
| PERF-03 | P3 | CONFIRMED | OPEN | — | — |
| PERF-04 | P3 | CONFIRMED | OPEN | — | — |
| ARCH-01 | P3 | CONFIRMED | OPEN | — | — |
| ARCH-03 | P3 | LIKELY | OPEN | — | — |
| ARCH-04 | P3 | CONFIRMED | OPEN | — | — |
| TEST-01 | P3 | CONFIRMED | OPEN | — | — |
| DOC-09 | P3 | CONFIRMED | OPEN | — | — (docs-lint: WARN только) |
| COMPAT-05 | P3 | LIKELY | OPEN | — | — |
| FEATURE-01 | P2 | CONFIRMED | OPEN | — | — |
| FEATURE-02 | P3 | CONFIRMED | OPEN | — | — |
| FEATURE-03 | P3 | CONFIRMED | OPEN | — | — |
| FEATURE-04 | P3 | CONFIRMED | OPEN | — | — |
| FEATURE-06 | P3 | CONFIRMED | OPEN | — | — |
| DOC-01, DOC-02, DOC-03, DOC-07 | P2/P3 | CONFIRMED | OPEN | — | — |

### 12.2 Подсчёт

| Метрика | Значение |
|---|---|
| Всего записей аудита | 79 |
| FIXED | **36** — SEC-01, SEC-02, SEC-03, SEC-04, SEC-05, SEC-06, SEC-10, SEC-11, BUG-01, BUG-02, BUG-03, BUG-04, BUG-05, BUG-06, BUG-07, BUG-10, BUG-11, DOC-04, DOC-05, DOC-08, FUNC-01, FUNC-08, FUNC-09, COMPAT-01, COMPAT-03, COMPAT-04, TEST-02, TEST-03, TEST-04, TEST-05, ARCH-02, FEATURE-05, FEATURE-07, FEATURE-08, FEATURE-09, FEATURE-12 |
| PARTIALLY_FIXED / MITIGATED | **5** — SEC-09, BUG-08, DOC-06, FEATURE-10, FEATURE-11 |
| OPEN | **38** — SEC-07, SEC-08, BUG-09, BUG-12, FUNC-04, FUNC-06, FUNC-07, FUNC-10, FUNC-11, FUNC-12, FUNC-13, FUNC-14, PERF-01, PERF-02, PERF-03, PERF-04, ARCH-01, ARCH-03, ARCH-04, TEST-01, DOC-01, DOC-02, DOC-03, DOC-07, DOC-09, COMPAT-02, COMPAT-05, FEATURE-01, FEATURE-02, FEATURE-03, FEATURE-04, FEATURE-06 |
| NEEDS_VERIFICATION | 0 |
| Контроль счёта | 36 + 5 + 38 = 79 |
| Новых P0/P1 в ходе ремедиации | 0 |
| Добавлено тестов (нетто) | +45 (1260 → 1304): 34 новые функции + 11 новых кейсов; unit 199 → 206, integration 1061 → 1098 |
| Изменено файлов кода | 23 в `crates/rtools/src` (+2172/−363) |
| Изменено файлов тестов | 16 (+1793/−108) |
| Изменено зависимостей/манифестов | `crates/rtools/Cargo.toml` (+3), `Cargo.lock` (+14/−11), `Cargo.toml` (версия `0.1.7 → 0.1.8`, не входило в ремедиацию) |
| Изменено docs (вне `docs/audit/`) | 11 (`docs/README.md` +12, 10 файлов `docs/tools/**` +71/−42) |
| Финальные проверки | fmt exit 0; check exit 0; clippy exit 0 (0 ошибок); test --workspace exit 0 (1590 passed, 0 failed, 3 ignored); test -p rtools 1304 passed, 0 failed; docs-lint 0 ERROR / 2 WARN; diff --check exit 0 |
| Git-состояние | HEAD `fcafacd`, ветка `main`, коммитов нет; 53 отслеживаемых файла изменено (+4 066/−525); untracked `docs/audit/` (7 файлов) |

## 13. Побочные наблюдения

- В рабочем дереве `Cargo.toml` (workspace) содержит `version = "0.1.8"`; в `HEAD` (`fcafacd`) — `0.1.7`. `Cargo.lock` обновлён соответственно. Подъём версии не входил в правки ремедиации; источник изменения — не действия ремедиации (сверено с `git diff`). Оставлено без изменений; решение о версии — за владельцем репозитория.
- `cargo` выдаёт manifest-предупреждения (`unused workspace dependency`/`unused dependency` в `routerai-plugin`, `routerai-skill`, `routerai-errors`, `schemars`, `tracing-subscriber`; `unused field`/`repository`) — pre-existing, к ремедиации не относятся.
- `scripts/docs-lint.sh` теперь даёт 2 WARN вместо 1: к известному `--i--exclude` (DOC-09) добавился `--porcelain` — потому что в `docs/tools/Diagnostics.md` появилось упоминание `git status --porcelain` (не флаг rtools). Ошибок нет.
- `resolve_output_dir` в `cli/github.rs` частично дублирует логику `create_verified_dir` из `security.rs` — кандидат на рефакторинг (не требовался).
- `crates/rtools/src/execution/policy.rs` и `github/repo.rs` содержат дополнительные unit-тесты — повторная проверка `cargo test -p rtools --lib` проходит.

---

## 14. Документация

- Обновлены: `docs/tools/Code.md`, `docs/tools/Exec.md`, `docs/tools/Tree.md`, `docs/tools/Project.md`, `docs/tools/Diagnostics.md`, `docs/tools/git/ci.md`, `docs/tools/git/release.md`, `docs/tools/git/actions.md`, `docs/tools/git/issue.md`, `docs/tools/git/pr.md`.
- `docs/README.md`: добавлен раздел «`rtools` audit (2026-12-20)» со ссылками на 7 файлов `docs/audit/*` — прежние 7 ERROR `scripts/docs-lint.sh` (по одному на каждый файл `docs/audit/*.md`) устранены; в рабочем дереве `scripts/docs-lint.sh` → `summary: errors=0, warnings=2`, `--self-test` → ok.
- Аудит-документы: `SECURITY_AUDIT.md` (блоки ремедиации по SEC-01..11 + сводная таблица «до/после»), `RTOOLS_FULL_AUDIT.md` (§22 — оригинальные таблицы сохранены, добавлена таблица «Статусы после ремедиации»), `ROADMAP.md` (оригинальный план сохранён, добавлен раздел «Статус выполнения»), `TEST_COVERAGE_AUDIT.md` (разделы 1–5 сохранены, добавлен §6 с новыми тестами и оставшимися пробелами), `AUDIT_PROGRESS.md` (§6 — финальный gate и сводка), этот отчёт.
- Оригинальные результаты аудита не удалялись и не переписывались — статусы «до» сохранены рядом со статусами «после».

---

## 15. Итог и git-состояние

- **Итог:** P0 и все P1 закрыты; закрыто 36 из 79 записей (включая все ключевые P0/P1 и большую часть P2 безопасности/корректности); 5 — частично (SEC-09/BUG-08/FEATURE-10/DOC-06 — изоляция `git ci`; FEATURE-11 — рекурсия health); 38 — открыты (P3, производительность, архитектура, скрипты, недостающие возможности, SEC-07 by design, SEC-08).
- **Git-состояние (на момент отчёта):**
  - ветка `main`, `HEAD = fcafacd`; **коммитов нет** (коммит не создавался без отдельного разрешения), `git push` не выполнялся;
  - удалено/переписано чужих файлов нет; запрещённые команды (`reset --hard`, `clean -fd`, `checkout -- .`, `restore .`) не выполнялись;
  - изменённые отслеживаемые файлы: 53 (`Cargo.toml`, `Cargo.lock`, `crates/rtools/Cargo.toml`, 23 файла `crates/rtools/src`, 16 файлов `crates/rtools/tests` + `tests/snapshots/help_exec_command.txt`, 10 файлов `docs/tools/**`, `docs/README.md`), суммарно **+4 066 / −525** строк;
  - неотслеживаемые: `docs/audit/` (7 файлов: `AUDIT_PROGRESS.md`, `COMMAND_MATRIX.md`, `REMEDIATION_REPORT.md`, `ROADMAP.md`, `RTOOLS_FULL_AUDIT.md`, `SECURITY_AUDIT.md`, `TEST_COVERAGE_AUDIT.md`);
  - тестовые данные — только во временных каталогах (`/tmp/rtools-audit/…`, `tempfile::TempDir`), в репозитории не оставлены;
  - `git diff --check` — чисто.
- **Что дальше (рекомендация):** закрыть оставшиеся P2 (SEC-08, BUG-12/FEATURE-11, DOC-01..03/07/09, PERF-01, COMPAT-02/05, ARCH-01/03/04, TEST-01) и решить вопрос версии (`0.1.8` в рабочем дереве vs `0.1.7` в `HEAD`), затем — коммит/релиз после отдельного согласования.
