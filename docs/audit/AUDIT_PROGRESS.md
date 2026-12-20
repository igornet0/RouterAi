# RTOOLS AUDIT — Progress & Methodology

- **Дата:** 2026-12-20
- **Объект:** `crates/rtools` (`rtools 0.1.7`, commit `fcafacd`), `/Users/igor/Desktop/AProjects/RouterAi`
- **Режим:** исследовательский аудит без изменения исходников, тестов, конфигов и git-истории
- **Рабочее дерево на момент аудита:** чистое (`git status --short` пусто), HEAD `fcafacd`
- **Артефакты проверок:** `/tmp/rtools-audit/` (фикстуры, логи, `full_regression/`)

---

## 1. Методология

1. **Инвентаризация**: workspace, версии, зависимости, структура `crates/rtools`, скрипты `scripts/`.
2. **Прогон штатных скриптов**: `scripts/rtools_audit.sh` (полный обход 169 команд), `scripts/docs-lint.sh`, `scripts/rtools_inspect.sh` (статически).
3. **Карта CLI**: извлечение дерева команд из `rtools --help`/`rtools <domain> --help` и `crates/rtools/tests/snapshots/help_*.txt`; сверка с `inventory.json`.
4. **Функциональный аудит 8 доменов**: `tree`, `fs`, `search`, `code`, `exec`, `git`, `project`, `diagnostics` — запуск на фикстурах и на самом репозитории, проверка текстовых/JSON/CSV/NDJSON форматов, кодов выхода, граничных случаев.
5. **GitHub-команды** проверялись через локальный mock-сервер (`/tmp/rtools-audit/gh_server.py`, `127.0.0.1:18089`) и конфиги `RTOOLS_GITHUB_CONFIG=/tmp/rtools-audit/ghcfg/*.toml` (chmod 600); реальные запросы к GitHub не выполнялись.
6. **Чтение исходников** ключевых модулей (см. раздел 2) для подтверждения/опровержения наблюдений, определения строк и причин.
7. **Бенчмарки** — `/usr/bin/time -p` на репозитории и фикстурах (однократные замеры, не статистика).
8. **Сборка/тесты**: `cargo test -p rtools --tests`, `cargo clippy`, `cargo fmt --check` — только чтение/запуск, без правок.

### Статусы достоверности

| Статус | Значение |
|---|---|
| **CONFIRMED** | Воспроизведено в текущей сборке (команда + фактический вывод) и/или однозначно видно в коде (`файл:строка`). |
| **LIKELY** | Подтверждается чтением кода, но воспроизведение зависит от окружения/редких условий. |
| **POTENTIAL** | Теоретический риск, воспроизведение не выполнялось. |
| **UNVERIFIED** | Не проверялось (нет окружения/внешнего доступа). |
| **NOT_APPLICABLE** | Неприменимо к данному компоненту. |

### Окружение

- macOS (darwin), zsh; bash 5.3.3 и `/bin/bash` 3.2.57 (проверка совместимости скриптов).
- `target/debug/rtools` — 0.1.7 (использовался для всех прогонов). `~/.cargo/bin/rtools` — 0.1.6 (устаревший, не использовался).
- Установлены: `cargo-clippy`, `rustfmt`, `git`, `python3`. Не установлены: `ruff`, `eslint`, `prettier`, `cargo-audit`.
- Фикстуры: `/tmp/rtools-audit/{gitrepo,gitbare.git,gitclone,diffrepo,fsws*,igws*,lintws,rustfmt_exp,fmtws,pws,pyws,execws,emptydir}`.
- Mock GitHub: `/tmp/rtools-audit/gh_server.py` (эндпоинты `/user`, `/repos/o/r`, `/repos/o/r/issues`, `/rate`, `/redir`).

---

## 2. Прочитанные исходники (полностью или в ключевых частях)

| Область | Файлы |
|---|---|
| Точка входа / регистрация | `main.rs`, `lib.rs`, `context.rs`, `security.rs`, `registry.rs` |
| CLI | `cli/*.rs` (dispatcher + все домены) |
| FS | `filesystem/{read,write,patch,list,delete}.rs`, `filesystem/tree/*` |
| Search | `search/*` |
| Code | `code/{analyze,analyze_ast,lint,format,diff,error}.rs` |
| Exec | `execution/{command,policy,build,test,check,error}.rs` |
| Git | `git/{backend,cli_backend,error,diff,commit,agent}.rs`, `git/ci/{mod,engine,config,trust}.rs`, `git/branch/{synchronization,manifest}.rs`, `git/branch/management/{mod,create,rename}.rs` |
| GitHub | `github/{client,config,repo,format,issue}.rs`, `github/actions/secrets.rs`, `github/releases/assets.rs` |
| Project | `project/{scan,stats,anomalies,structure,dependencies,detect,agent}.rs` |
| Diagnostics | `diagnostics/{errors,health,explain}.rs` |
| Документация | `docs/README.md`, `docs/tools/*.md`, `docs/tools/git/{README,diff,ci,pr}.md`, `crates/rtools/tests/snapshots/README.md` |
| Тесты | `tests/{code_format,diagnostics_health,security_policy,cli_dispatcher}.rs` (частично), `tests/fs_write.rs` |
| Скрипты | `scripts/{rtools_audit.sh,rtools_inspect.sh,docs-lint.sh}` |

---

## 3. Что проверено

- [x] Инвентаризация workspace (11 crates), версии, зависимости, размеры кода/тестов/снапшотов.
- [x] `cargo test -p rtools --tests`: 1260 passed, 0 failed, 0 ignored (49 тестовых бинарей: 199 unit в `src` + 1061 integration).
- [x] `cargo clippy`: 0 предупреждений по коду; `cargo fmt --check`: exit 0.
- [x] `scripts/rtools_audit.sh` v3.0.0: 169/169 success, валидный JSON; совместимость bash 5.3.3 и `/bin/bash` 3.2.57.
- [x] `scripts/docs-lint.sh`: errors=0, warnings=1 (ложный `--i--exclude`), `--strict` → exit 1, `--self-test` ok.
- [x] `scripts/rtools_inspect.sh`: статический разбор (относительный `rtools_inspections/`, голый `rtools`, склейка stdout/stderr).
- [x] Карта CLI: 169 команд (root 1, tree 1, fs 7, search 5, code 5, exec 5, git 132, project 9, diagnostics 4).
- [x] Agent tools: 34 в `register_default_tools`, permissions (`git_write` для `CommitTool`), trusted vs `new_with_permissions`.
- [x] `tree`: флаги, форматы, summary, truncation, symlink-циклы, `--no-ignore`, `--max-nodes`, `--max-file-size`, tokenizers.
- [x] `fs`: read/list/write/patch/delete + deprecated `search`; symlink-escape, panic, CRLF, граничные строки.
- [x] `search`: text/files/symbols/references; regex, context, форматы, AST только `.rs`.
- [x] `code`: analyze (rs/py/js), diff, lint (clippy; ruff/eslint отсутствуют), format (неработоспособен).
- [x] `exec`: command/build/test/check; allowlist/denylist, sanitize, timeout, exit codes, checks.
- [x] `git`: status/diff/log/blame/branch/changes/commit; branch management (create/checkout/rename/delete/track/publish); ci (list/plan/init/run/history/report/trust); merge policy; SHA-256 backend.
- [x] `project`: scan/stats/anomalies/detect/structure/dependencies (+ `project tree` alias, `symbols` stub).
- [x] `diagnostics`: errors/explain/health.
- [x] GitHub (mock): `check`, `repo info`, `issue list`, rate-limit 403, redirect 302, `parse_slug`, token handling, streaming client, crypto/RNG в `secrets.rs`, asset download.
- [x] Производительность ключевых команд (`/usr/bin/time -p`).
- [x] Cross-platform: `cfg(unix)`/`cfg(windows)`, `sh -c`, kill без process group, RNG fallback.
- [x] Документация: сверка `docs/tools/*`, help-снапшотов, README-утверждений с фактическим поведением.

## 4. Что не проверено / частично проверено

- [ ] GitHub `pr`, `releases`, `actions` (workflows/runs/jobs/artifacts/secrets/variables), `milestone`, `label`, `tag`, `comment` — через mock не прогонялись (только чтение кода `releases/assets.rs`, `actions/secrets.rs`, `client.rs`, `repo.rs`, `issue.rs`).
- [ ] `git branch sync`/`merge`/`diff`/`validate`/`config discover|generate|import-legacy` на фикстурах — покрыты тестами, вручную прогнаны частично (create/checkout/rename/delete/track/publish, invalid/existing/dirty/diverged/track-missing).
- [ ] `git actions` (все 28 команд), `git release` (15), `git pr` (17), `git issue` (15), `git milestone` (6), `git label` (6), `git tag` (5) — только help-траверс + чтение кода.
- [ ] Полностью не прочитаны: `docs/tools/Git.md`, `docs/tools/git/{status,log,blame,branch,changes,commit,github,repo,issue,actions,milestone,label,tag,release,branch-policy}.md`, `docs/tools/git-branch-management.md`, `docs/tools/Project.md`, `docs/tools/Diagnostics.md` (частично), `README.md`, `TESTING.md`, `CONTRIBUTING.md`, `CHANGELOG*`, `.github/workflows/ci.yml`.
- [ ] Не прочитаны исходники `git/{status,log,blame,changes,branch_ops}.rs`, `github/{pr/*,actions/{workflows,runs,jobs,dispatch,logs,variables,diagnostics},releases/*,tag,label,milestone,comment}.rs`.
- [ ] Windows-сборка/запуск не выполнялись (только статический анализ `cfg`).
- [ ] Реальные запросы к GitHub API (rate-limit, pagination, auth scopes) не выполнялись.
- [ ] Бенчмарки — единичные замеры, без статистической обработки.

---

## 5. Сводка по находкам

| Категория | Кол-во | Из них CONFIRMED |
|---|---:|---:|
| FUNC (функциональные/поведенческие) | 14 | 14 |
| BUG (дефекты) | 15 | 14 |
| SEC (безопасность) | 11 | 4 |
| PERF (производительность) | 4 | 3 |
| ARCH (архитектура) | 4 | 3 |
| TEST (тестирование) | 5 | 4 |
| DOC (документация) | 9 | 9 |
| COMPAT (кроссплатформенность) | 5 | 3 |
| FEATURE (недостающие возможности) | 12 | — |
| **Итого** | **79** | **54** |

Из 79 записей: 11 — уязвимости/риски безопасности (`SEC-01..SEC-11`), 15 — дефекты (`BUG-01..BUG-12`), 14 — функциональные/поведенческие (`FUNC-*`), 4 — производительность, 4 — архитектура, 5 — тестирование, 9 — документация, 5 — кроссплатформенность, 12 — недостающие возможности. Несколько ID описывают один и тот же дефект с разных сторон (`SEC-01`/`BUG-01`, `SEC-05`/`SEC-06`/`FUNC-08`, `BUG-06`/`COMPAT-04`/`FEATURE-09`, `BUG-08`/`SEC-09`/`FEATURE-10`), поэтому уникальных корневых причин меньше (около 60).

Точные ID и формулировки — в `RTOOLS_FULL_AUDIT.md` (сводный реестр в конце) и профильных отчётах.


---

## 6. Ход исправлений (Remediation Log)

> Этот раздел дополняется по мере исправления находок. Статусы после фиксов: `FIXED` (есть код + регрессионный тест + прогон), `PARTIALLY_FIXED`, `MITIGATED`, `OPEN`, `NEEDS_VERIFICATION`.

### Sprint 1 — SEC-01 / BUG-01 (P0): symlink-escape в `fs write --create-dirs`

- **Статус:** FIXED.
- **Изменения:** `security.rs` — `WorkspaceSecurity::resolve_new_creating(ctx, path, create_dirs)` (по-компонентная канонизация существующих компонентов, проверка `starts_with(workspace)`, пошаговое создание недостающих каталогов с проверкой и откатом при гонке); `filesystem/write.rs` — удалён `create_dir_all`, используется `resolve_new_creating`.
- **Тесты:** `tests/fs_write.rs` — 7 новых тестов (`test_write_rejects_symlink_escape`, `test_write_rejects_nested_symlink_escape`, `test_write_symlink_inside_workspace_is_allowed`, `test_write_rejects_dotdot_with_create_dirs`, `test_write_rejects_absolute_path_outside_workspace`, `test_write_create_dirs_missing_parent_without_flag_fails`, `test_write_rejects_symlink_swap_during_create_dirs`), 14/14 pass.
- **Аудит остальных FS-операций:** `delete.rs` (`resolve_new` + `symlink_metadata`), `patch.rs`/`read.rs`/`list.rs` (`resolve_existing`) — корректны. Остаточные точки — `github/releases/assets.rs` (`output_dir`), `github/actions/logs.rs` (`output`), `cli/release.rs` (`--output`), `read_text_file` (SEC-11, Sprint 4); `git/branch/{synchronization,auto,safety}.rs` (низкий риск, отмечено в отчёте).

### Sprint 2 — BUG-02, BUG-03, BUG-04, BUG-05, BUG-06, BUG-07 (+ DOC-04/DOC-05)

- **BUG-03 / FEATURE-07 / COMPAT-01 — FIXED.** `code/format.rs` переписан: `Formatter` (`rustfmt`/`ruff`/`prettier`) с алиасами `rust`/`python`/`node`; автоопределение проекта по манифесту с поиском вверх и fallback по расширению; `cwd` = корень проекта; рекурсивный сбор `*.rs` (без `target/` и скрытых каталогов); парсинг `Diff in <path>:<line>:` и `Diff in <path> at line N:`; релятивизация путей к workspace; понятная ошибка при отсутствии бинаря форматтера (в `format.rs` и `lint.rs`); корректный `formatted` в check/write режимах. Тесты: `tests/code_format.rs` (6 тестов: auto-discover, check+write, multiple paths, unsupported kind, missing binary, no manifest) + 2 unit-теста в модуле — pass. CLI-прогон на `/tmp/rtools-audit/fmtws2` подтверждён.
- **BUG-06 / COMPAT-04 / FEATURE-09 — FIXED.** `execution/command.rs`: дочерний процесс запускается в собственной process group (`CommandExt::process_group(0)`), по таймауту — `kill(-pgid, SIGKILL)` + `child.kill()`/`wait()` (Windows — `taskkill /PID <pid> /T /F`); сбор stdout/stderr через канал с таймаутом 500 мс, чтобы потомок, удерживающий pipe, не блокировал возврат. Добавлена зависимость `libc = "0.2"`. Тест `tests/exec_command.rs::test_exec_timeout_kills_process_tree` (фоновый `sleep & wait`, вложенный subshell, pipe-holding потомок) — pass; `pgrep` не находит осиротевших `sleep`.
- **BUG-04 — FIXED.** `cli/exec.rs`: `command_exit_code(exit_code, timed_out)` — CLI возвращает код дочерней команды (1–255) или 124 при таймауте для `exec command`, `exec build`, `exec test`; отчёт печатается до выхода; help и snapshot `help_exec_command.txt` обновлены. Тест `tests/cli_dispatcher.rs::test_exec_propagates_exit_code` (text/JSON/таймаут) + `tests/exec_command.rs::test_exec_propagates_exit_code` — pass.
- **BUG-07 — FIXED.** `git/diff.rs`: префикс `+`/`-`/` ` добавляется только к content-строкам, заголовки `diff --git`/`@@` печатаются как есть; усечение по `max_bytes` на границе UTF-8. Тесты `tests/git_status_diff.rs::test_git_diff_is_valid_unified_diff` (modified/deleted/unicode, проверка `git apply --check` в клоне) и `test_git_diff_empty_file_changes_are_valid` — pass.
- **BUG-02 — FIXED.** `filesystem/patch.rs::patch_insert`: `idx` клампится к `0..=total` (insert after последней строки, включая пустой файл, — валидная вставка в конец); `line 0`/`line > total+1` — `InvalidArgument`. Тесты `tests/fs_patch_delete.rs::test_patch_insert_after_empty_file`, `test_patch_insert_line_bounds` — pass.
- **BUG-05 — FIXED.** `filesystem/patch.rs`: `detect_eol`, `split_lines`, `join_lines`, `split_new_content`; `line_range`/`insert`/`delete` сохраняют CRLF и наличие/отсутствие завершающего перевода строки; вставляемый контент нормализуется к EOL файла. Тест `tests/fs_patch_delete.rs::test_patch_preserves_crlf` (delete/line-range/insert/no-trailing-newline/LF) — pass.
- **DOC-04 / DOC-05 — FIXED.** `docs/tools/Code.md` (`code.format`: алиасы, автообнаружение, cwd, ошибки, `--write`, семантика `formatted`), `docs/tools/Exec.md` (process-group kill, коды выхода CLI), help-текст `exec command` и snapshot.
- **Проверки после Sprint 2:** `cargo fmt --all -- --check` — ok; `cargo clippy -p rtools --all-targets -- -D warnings` — 0 ошибок; `cargo test -p rtools` — все бинари pass (0 failed). `scripts/docs-lint.sh`: 6 ошибок — новые файлы `docs/audit/*` не упомянуты в `docs/README.md` (будет обновлено в финале); 1 известный WARN `--i--exclude`.

### Sprint 3 — SEC-05, SEC-06, BUG-08/SEC-09/DOC-06, BUG-11/DOC-08, FUNC-08/FUNC-09

- **SEC-05 — FIXED.** `execution/policy.rs`: списки `SHELL_BINARIES` (`sh`, `bash`, `zsh`, `dash`, `ksh`, `fish`, `csh`, `tcsh`, `ash`, `busybox`) и `WRAPPER_BINARIES` (`env`, `command`, `xargs`, `nohup`, `timeout`, `nice`, `ionice`, `stdbuf`, `setsid`); `resolve_binary` канонизирует путь; symlink, указывающий на shell/wrapper, отклоняется, если shell сам не в allowlist; обёртки `env`/`command` без программного операнда разрешены (env-introspection), с операндом — отклоняются; symlink-шим версионных менеджеров (`cargo`/`rustc` → `rustup` в том же каталоге установки) разрешён. Тесты: `tests/exec_command.rs::policy_security::test_exec_rejects_shell_wrapper_for_non_shell_allowlist`, `test_exec_rejects_symlink_impersonation` — pass; `tests/exec_command.rs` 13/13.
- **SEC-06 — FIXED.** `execution/policy.rs::should_sanitize_env`: расширены суффиксы/подстроки (`*_SECRET*`, `*_TOKEN*`, `*_PASSWORD*`, `*_PASSWD*`, `*_API_KEY*`, `*_CREDENTIAL*`, `*_PRIVATE_KEY*` и др.) и список известных переменных. Тест `policy_security::test_exec_env_sanitize_extra_secrets` — pass.
- **BUG-08 / SEC-09 / DOC-06 — FIXED (DOC-06 частично: без песочницы ФС/сети).** `git/ci/config.rs`: `CiSettings.stage_timeout_seconds` (default 600, serde default, валидация >0, предупреждение о неизвестных полях); `git/ci/engine.rs`: `StageEnvironment.stage_timeout`, `execute_stage` через `execution::command::run_command_unrestricted` (собственная process group, убийство дерева по таймауту, очищенное от секретов окружение + `RTOOLS_CI*`/`CARGO_TARGET_DIR`/`CARGO_NET_OFFLINE`), `StageReport.timed_out` (serde default/skip-if-false), по таймауту — статус `failed`, `exit_code=124`, ошибка `command timed out after Ns (process tree killed): ...`; `execution/command.rs`: `run_command_unrestricted` (переиспользование логики вместо дублирования). Тесты `tests/git_ci.rs::test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets` — pass; `tests/git_ci.rs` 31/31. Документация: `docs/tools/git/ci.md` (таймаут этапа, очистка env, модель доверия, `timed_out`; вводная без завышенного «с изоляцией»).
- **BUG-11 / DOC-08 — FIXED.** `diagnostics/health.rs`: `git_health`/`git_health_repo` — `is_repo` через `.git/` или `Repository::discover` (подкаталог репозитория считается репозиторием), `clean=true` только при нулевом числе статусов (включая untracked); не-репозиторий → `is_repo=false, clean=false, dirty_files=0`; ошибка открытия/статуса → fail-closed `clean=false`. Тесты `tests/diagnostics_health.rs::test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo` — pass (6/6). Документация: `docs/tools/Diagnostics.md`.
- **FUNC-08 / FUNC-09 — FIXED.** `execution/check.rs`: `lint`/`format` реально вызывают `code.lint`/`code.format` (check=true); `lint` проходит только при 0 ошибок и 0 предупреждений; `format` — только при `formatted=true`; неизвестный check → `passed=false, skipped=None, reason="unknown check name \"X\"; expected one of: build, test, deps, lint, format"`; итоговый `passed = checks.all(passed && skipped != Some(true))`; `timed_out` = OR таймаутов `build`/`test`; `timeout_seconds` — общий бюджет, остаток передаётся в каждую проверку. Тесты `tests/exec_check.rs`: обновлены `check_skips_lint_and_format_in_p7`, `check_unknown_name_marks_skipped`, `check_full_pipeline_passes_on_clean_crate`; добавлены `check_lint_fails_on_lint_error`, `check_timed_out_is_propagated` — 6/6 pass. Документация: `docs/tools/Exec.md` (`exec.check`).
- **Проверки после Sprint 3:** `cargo fmt --all -- --check` — ok; `cargo clippy -p rtools --all-targets -- -D warnings` — 0 ошибок; `cargo test -p rtools` — все бинари pass (0 failed).

### Sprint 4 — BUG-10, FUNC-01, SEC-03, SEC-04, SEC-02, SEC-10, SEC-11

- **BUG-10 — FIXED.** `project/scan.rs`: `project.scan` вызывает `filesystem.tree::scan` с `summary=false`, сохраняет `root_node.children` только верхнего уровня (вложенные `children` очищены), удалённые потомки добавляются в `omitted_nodes`, затем `report.options.summary = true`. Unit-тесты `project::scan::tests::test_project_summary_includes_top_level_dirs`, `test_project_summary_default_max_depth_one_has_no_descendants` — pass; CLI на `/tmp/rtools-audit/pscan`: `['alpha','beta'] omitted=3 files=2 summary=True`. Документация: `docs/tools/Project.md`.
- **FUNC-01 — FIXED.** `filesystem/tree/scanner.rs`: собственный `IgnoreLayer` на `regex::Regex` (gitignore-семантика: `!` whitelist, `\!`/`\#` escape, ведущий `/` — anchor, хвостовой `/` — только каталоги, `**` в трёх позициях, `[abc]`, BOM, хвостовые пробелы); слои: ignore-файлы родительских каталогов (только внутри git-репозитория) → глобальный gitignore (`core.excludesFile` из `$GIT_CONFIG_GLOBAL`/`~/.gitconfig`, иначе `$XDG_CONFIG_HOME/git/ignore`, иначе `~/.config/git/ignore`) → `.git/info/exclude` → `.gitignore` → `.ignore` корня; при обходе добавляются ignore-файлы каждого каталога; кандидаты — путь и каждый предок (предки — каталоги); последнее совпавшее правило побеждает. Тесты `tests/tree_fs.rs`: `test_tree_respects_dot_ignore_and_git_exclude`, `test_tree_respects_parent_gitignore_inside_repo`, `test_tree_respects_global_gitignore`, `test_tree_no_ignore_disables_dot_ignore_and_parent_gitignore` — pass (8/8); `filesystem::tree` lib 18/18; `tree_cli` 16/16, `tree_formats` 5/5, `tree_agent` 4/4. Документация: `docs/tools/Tree.md` (источники ignore и ограничения).

- **SEC-03 — FIXED.** `github/client.rs`: `url_is_trusted` сравнивает и порт (`port_or_known_default`); `trusted_redirect_policy(api_base)` — `redirect::Policy::custom` (≤10 переходов; недоверенный хост → `refusing to follow redirect to untrusted host <target>`), применён к обычному и streaming-клиенту; у streaming-клиента появился общий `timeout` (30 мин); `map_transport` добавляет цепочку `source` ошибки. Тесты: `tests/github_issues.rs::client_refuses_redirect_to_untrusted_host`, `client_follows_redirect_within_trusted_host`, `client_streaming_redirect_to_untrusted_host_is_refused` (109/109); `github::client` lib 12/12. CLI на mock `/redir` подтверждён: `refusing to follow redirect to untrusted host http://127.0.0.1:9/evil`.
- **SEC-04 / SEC-10 — FIXED.** `github/actions/secrets.rs`: `random_bytes_32() -> Result<[u8; 32], GitHubError>` через `getrandom::fill` (fallback на время/PID удалён); `zeroize`/`Zeroizing` для эфемерного ключа, plaintext-копии, shared secret и `nonce_input`; 5 `unwrap()` заменены на `expect("invariant: ...")`. Зависимости: `getrandom = "0.3"`, `zeroize = { workspace = true }`. Тесты: `test_random_bytes_32_uses_os_entropy`, `test_seal_secret_roundtrip_after_getrandom` (10/10 lib); `github_actions` 26, `github_actions_cli` 19.
- **SEC-02 — FIXED.** `github/repo.rs`: `is_valid_slug_part` (`[A-Za-z0-9_.-]+`, не `.`/`..`) для owner и name в `parse_slug`. Тест `test_parse_slug_rejects_traversal_and_invalid_chars` (lib 11/11). CLI: `git repo info --repo "../evil"` → `invalid repository slug ...; expected owner/repo` без HTTP.
- **SEC-11 — FIXED (CLI; библиотечные API без привязки к workspace).** `cli/github.rs`: `Session::{workspace_context, resolve_input, resolve_output_file, resolve_output_dir}`; `read_text_file(session, path)` и `read_comment_text(session, ...)` резолвят пути через `WorkspaceSecurity`; `cli/release.rs` (`download --output`, `notes generate --output`, `upload <FILE>`, `--notes-file`), `cli/actions.rs` (`job logs --output`, `secrets set --file`), `cli/pr.rs`/`cli/github.rs` (`--body-file`, `--file`). Существующие CLI-тесты переведены на `--workspace <tempdir>` + относительные пути; новые негативные тесты: `github_releases_cli::release_paths_outside_workspace_are_rejected`, `github_issues_cli::cli_body_file_outside_workspace_is_rejected`, `github_pr_cli::cli_body_file_outside_workspace_is_rejected`, отказы в `github_actions_cli` (`job logs --output`, `secrets set --file`). Документация: `docs/tools/git/{release,actions,issue,pr}.md`. **Изменение поведения CLI:** пути GitHub-команд ограничены `--workspace` (по умолчанию `.`).
- **Проверки после Sprint 4:** `cargo fmt --all -- --check` — ok; `cargo clippy -p rtools --all-targets -- -D warnings` — 0 ошибок (только manifest-предупреждения `unused workspace dependency`/`unused dependency`/`unused field`); `cargo test -p rtools` — все бинари pass, 0 failed (lib 206, интеграционные — 229 + остальные наборы).

### Финальный gate (workspace-wide, 2026-12-20)

- `cargo fmt --all -- --check` — **exit 0**.
- `cargo check --workspace` — **exit 0** (только manifest-предупреждения: `unused workspace dependency`/`unused dependency`/`unused field` в `routerai-*` и `rtools`).
- `cargo clippy --workspace --all-targets --all-features -- -D warnings` — **exit 0**, 0 ошибок (те же manifest-предупреждения, не связаны с изменениями).
- `cargo test --workspace` — **exit 0**: 1590 passed, 0 failed, 3 ignored (92 test-цели; ignored — 3 pre-existing теста в `universal-ai`).
- `cargo test -p rtools --tests` — **exit 0**: 1304 passed, 0 failed, 0 ignored (49 бинарей: 206 unit + 1098 integration; было 1260 = 199 + 1061; +45 тестов).
- `scripts/docs-lint.sh` — до фикса: 7 ERROR (новые `docs/audit/*.md` не упомянуты в `docs/README.md`) + 2 WARN (`--i--exclude` известный, `--porcelain` появился из-за нового упоминания в `docs/tools/Diagnostics.md`). После добавления раздела «`rtools` audit (2026-12-20)» в `docs/README.md` → `summary: errors=0, warnings=2` (exit 0), `--self-test` → ok.
- `git diff --check` — без вывода (whitespace-ошибок нет).
- `git status`: HEAD `fcafacd` (`main`), коммитов нет; рабочее дерево содержит изменения 53 отслеживаемых файлов (+4 066 / −525 строк) и неотслеживаемый `docs/audit/` (7 файлов). В `Cargo.toml` рабочего дерева зафиксирована версия `0.1.8` (в `HEAD` — `0.1.7`), подъём версии не входил в ремедиацию — см. `REMEDIATION_REPORT.md` §15.
- Побочных регрессий не выявлено; новых P0/P1-находок в процессе ремедиации не обнаружено.

### Сводка статусов после ремедиации

| Статус | Кол-во ID | ID |
|---|---:|---|
| FIXED | 36 | SEC-01..06, SEC-10, SEC-11 (CLI), BUG-01..07, BUG-10, BUG-11, DOC-04, DOC-05, DOC-08, FUNC-01, FUNC-08, FUNC-09, COMPAT-01, COMPAT-03, COMPAT-04, TEST-02..05, ARCH-02, FEATURE-05, FEATURE-07, FEATURE-08, FEATURE-09, FEATURE-12 |
| PARTIALLY_FIXED / MITIGATED | 5 | SEC-09, BUG-08, DOC-06, FEATURE-10, FEATURE-11 |
| OPEN | 38 | SEC-07 (by design), SEC-08, BUG-09, BUG-12, FUNC-04, FUNC-06, FUNC-07, FUNC-10..14, PERF-01..04, ARCH-01, ARCH-03, ARCH-04, TEST-01, DOC-01, DOC-02, DOC-03, DOC-07, DOC-09, COMPAT-02, COMPAT-05, FEATURE-01..04, FEATURE-06 |
| NEEDS_VERIFICATION | 0 | — |

Контроль счёта: 36 + 5 + 38 = 79.

Точный подсчёт по 79 записям — в `REMEDIATION_REPORT.md` (§12).
