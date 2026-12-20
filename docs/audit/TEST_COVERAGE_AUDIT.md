# TEST_COVERAGE_AUDIT — `rtools 0.1.7`

- **Дата:** 2026-12-20
- **Прогон:** `cargo test -p rtools --tests` → **1260 passed, 0 failed, 0 ignored** (49 тестовых бинарей; 199 unit в `src` + 1061 integration)
- **Help-снапшоты:** 159 (`crates/rtools/tests/snapshots/help_*.txt`)
- **Связанные документы:** `RTOOLS_FULL_AUDIT.md` (раздел 18), `ROADMAP.md`

## 1. Распределение тестов по файлам

| Файл | Тестов | Область | Замечания |
|---|---:|---|---|
| `cli_dispatcher.rs` | 70 | CLI-диспетчер, help, коды выхода | Хорошее покрытие help/exit codes |
| `github_issues.rs` | 106 | GitHub issues (mock) | |
| `github_issues_cli.rs` | 68 | GitHub issues CLI (mock) | |
| `github_releases.rs` | 63 | GitHub releases (mock) | |
| `github_pr.rs` | 42 | GitHub PR (mock) | |
| `github_releases_cli.rs` | 39 | GitHub releases CLI (mock) | |
| `github_pr_cli.rs` | 36 | GitHub PR CLI (mock) | |
| `search_symbols.rs` | 37 | search symbols | |
| `search_references.rs` | 29 | search references | |
| `git_ci.rs` | 29 | git ci | нет теста таймаута/изоляции (`BUG-08`) |
| `search_text.rs` | 28 | search text | |
| `github_actions.rs` | 26 | GitHub actions (mock) | |
| `git_branch_management.rs` | 25 | branch create/checkout/rename/delete/track/publish | |
| `github_tags.rs` | 24 | GitHub tags | |
| `git_merge_policy.rs` | 23 | merge policy | |
| `git_branch_discovery.rs` | 21 | branch discovery | |
| `git_branch_policy.rs` | 20 | branch policy/sync | |
| `github_actions_cli.rs` | 19 | GitHub actions CLI | |
| `search_files.rs` | 16 | search files | |
| `tree_cli.rs` | 16 | tree CLI | нет теста `.ignore`/global gitignore (`FUNC-01`) |
| `fs_list.rs` | 13 | fs list | |
| `fs_patch_delete.rs` | 11 | fs patch/delete | нет insert-after на пустом (`BUG-02`), CRLF (`BUG-05`) |
| `security_policy.rs` | 11 | permissions + registry | |
| `git_log_blame.rs` | 10 | git log/blame | |
| `registry_full.rs` | 10 | регистрация 34 инструментов | |
| `git_status_diff.rs` | 9 | git status/diff | нет проверки валидности patch (`BUG-07`) |
| `exec_command.rs` | 8 | exec command | нет таймаута с потомками (`BUG-06`), exit code CLI (`BUG-04`) |
| `fs_read.rs` | 7 | fs read | |
| `fs_write.rs` | 7 | fs write | нет symlink-escape (`BUG-01`) |
| `git_changes.rs` | 7 | git changes | |
| `git_sha256_full.rs` | 7 | SHA-256 repo | |
| `git_commit.rs` | 6 | git commit | |
| `tree_agent.rs` | 5 | tree agent | |
| `code_diff.rs` | 5 | code diff | |
| `git_branch.rs` | 5 | git branch | |
| `code_analyze.rs` | 4 | code analyze | |
| `diagnostics_health.rs` | 4 | diagnostics health | нет git-репо (`BUG-11`) |
| `exec_check.rs` | 4 | exec check | нет неизвестных проверок (`FUNC-08`) |
| `tree_formats.rs` | 4 | tree форматы | |
| `tree_fs.rs` | 4 | tree fs | |
| `code_format.rs` | 3 | code format | **только error-тесты** (`TEST-03`) |
| `diagnostics_explain.rs` | 3 | diagnostics explain | |
| `exec_build.rs` | 3 | exec build | |
| `exec_test.rs` | 3 | exec test | |
| `git_sha_objects.rs` | 3 | SHA objects | |
| `code_lint.rs` | 2 | code lint | нет ruff/eslint (окружение) |
| `diagnostics_errors.rs` | 2 | diagnostics errors | |

## 2. Покрытие по доменам

| Домен | Покрытие | Пробелы |
|---|---|---|
| `tree` | Хорошее (CLI, форматы, agent, fs) | `.ignore`/global gitignore/exclude (`FUNC-01`), `--follow-links` symlink-циклы не в тестах |
| `fs` | Среднее (list/read/write/patch/delete) | symlink-escape (`BUG-01`), insert-after empty (`BUG-02`), CRLF (`BUG-05`) |
| `search` | Хорошее (text/files/symbols/references) | контекст в text-формате (`FUNC-06`), `--name-pattern`+SYMBOL (`FUNC-07`) |
| `code` | Слабое: `format` — только ошибки; `lint` — 2 теста; `analyze` — 4; `diff` — 5 | успешный `format` (`BUG-03`), `--kind rust`/`--write`, ruff/eslint |
| `exec` | Среднее (command/build/test/check) | таймаут с потомками (`BUG-06`), exit code CLI (`BUG-04`), unknown checks (`FUNC-08`), sanitize `*_PASSWORD` (`SEC-06`) |
| `git` | Хорошее (branch mgmt, ci, merge policy, status/diff/log/blame/changes/commit, SHA-256) | валидность `git diff` patch (`BUG-07`), ci timeout/isolation (`BUG-08`) |
| `project` | Слабое (в `cli_dispatcher`/частично) | `project scan --summary` children (`BUG-10`) |
| `diagnostics` | Среднее (errors/explain/health) | health в git-репо (`BUG-11`), `structure_ok` на workspace (`BUG-12`), `--source bogus` (`FUNC-14`) |
| GitHub | Хорошее для issues/pr/releases/actions/tags (mock) | `milestone`/`label`/`repo`/`github check` — частично; реальный API не тестируется |

## 3. Находки

| ID | Название | Приоритет | Статус | Где |
|---|---|---|---|---|
| TEST-01 | `rtools_audit.sh` проверяет только `--help`, не поведение | P3 | CONFIRMED | `scripts/rtools_audit.sh` |
| TEST-02 | `fs_write`/`fs_patch` не покрывают symlink-escape и panic | P1 | CONFIRMED | `tests/fs_write.rs`, `tests/fs_patch_delete.rs` |
| TEST-03 | `code_format` — только 3 error-теста, успешный путь не покрыт | P1 | CONFIRMED | `tests/code_format.rs` |
| TEST-04 | `diagnostics_health` не покрывает git-репозиторий | P2 | CONFIRMED | `tests/diagnostics_health.rs` |
| TEST-05 | `git_diff`/`git_ci`/`exec_command` не проверяют валидность diff, таймаут, exit code | P2 | CONFIRMED | `tests/git_status_diff.rs`, `tests/git_ci.rs`, `tests/exec_command.rs` |

## 4. Предлагаемые регрессионные тесты

1. `fs_write::create_dirs_rejects_symlink_escape` — symlink + `--create-dirs` → каталоги вне workspace не создаются (`BUG-01`).
2. `fs_patch::insert_after_empty_file` — пустой файл, `--mode insert --line 1 --position after` → без panic, ожидаемый результат/ошибка (`BUG-02`).
3. `fs_patch::preserves_crlf` — line-range/delete/insert на CRLF (`BUG-05`).
4. `code_format::rustfmt_reports_diff_and_write` — реальный `rustfmt` (если установлен) или фикстура вывода `Diff in ...:line:` (`BUG-03`).
5. `git_diff::patch_is_valid_unified_diff` — проверить отсутствие префиксов `F`/`H` и применимость `git apply --check` (`BUG-07`).
6. `exec_command::timeout_kills_process_group` — `sh -c 'sleep 4 & wait'`, timeout 1 → завершение ~1 с (`BUG-06`).
7. `exec_command::nonzero_exit_propagates` — child exit 3 → CLI exit ≠ 0 (`BUG-04`).
8. `exec_command::sanitize_password_env` — `MY_PASSWORD` не доходит (`SEC-06`).
9. `exec_check::unknown_check_fails` — `--check bogus` → `passed: false` или ошибка (`FUNC-08`).
10. `diagnostics_health::git_repo_clean_state` — чистый git-репо → `git.clean: true` (`BUG-11`).
11. `project_scan::summary_keeps_top_level_children` — `--summary --max-depth 2` → children не пуст (`BUG-10`).
12. `tree::respects_dot_ignore_and_parent_gitignore` — `.ignore`, `.git/info/exclude`, родительский `.gitignore` (`FUNC-01`).
13. `git_ci::stage_timeout` — stage с `sleep` и таймаутом (`BUG-08`).

## 5. Качество тестов

- Тесты интеграционные, в основном через `Command::new(env!("CARGO_BIN_EXE_rtools"))` и временные каталоги `tempfile` — изолированы.
- GitHub-тесты используют `wiremock` — без сети (плюс).
- 159 help-снапшотов обеспечивают стабильность CLI-контракта.
- Негативные/граничные сценарии в ряде модулей отсутствуют (см. раздел 2); `cargo clippy`/`fmt` чистые.

---

## 6. Регрессионные тесты после ремедиации (2026-12-20)

> Разделы 1–5 сохранены как результат аудита (до ремедиации). Ниже — что изменилось после Sprint 1–4.

**Итог прогона `cargo test -p rtools --tests`:** **1304 passed, 0 failed, 0 ignored** (49 бинарей: 206 unit в `src/lib.rs` + 1098 интеграционных; 47 файлов в `tests/`, 2 unit-цели). Было 1260 (199 unit + 1061 integration): **+45 тестов** (unit 199 → 206: +7; integration 1061 → 1098: +37), из них 34 новых test-функции и 11 новых test-кейсов в существующих функциях (циклы/доп. проверки внутри `cli_job_logs_…`/`cli_secrets_…`). Help-снапшотов 159 (изменён `snapshots/help_exec_command.txt`).

### 6.1 Новые тесты по находкам

| ID | Тест | Файл | Тип |
|---|---|---|---|
| SEC-01 / BUG-01 / TEST-02 | `test_write_rejects_symlink_escape`, `test_write_rejects_nested_symlink_escape`, `test_write_symlink_inside_workspace_is_allowed`, `test_write_rejects_dotdot_with_create_dirs`, `test_write_rejects_absolute_path_outside_workspace`, `test_write_create_dirs_missing_parent_without_flag_fails`, `test_write_rejects_symlink_swap_during_create_dirs` | `tests/fs_write.rs` (14) | новые функции |
| BUG-02 / TEST-02 | `test_patch_insert_after_empty_file`, `test_patch_insert_line_bounds` | `tests/fs_patch_delete.rs` (14) | новые функции |
| BUG-05 / FEATURE-12 | `test_patch_preserves_crlf` | `tests/fs_patch_delete.rs` | новая функция |
| BUG-03 / FEATURE-07 / COMPAT-01 / TEST-03 | `format_rustfmt_auto_discovers_files`, `format_rustfmt_check_detects_diff_and_write_applies`, `format_rustfmt_multiple_paths_from_subdir`, `format_missing_formatter_binary_has_clear_error`, `format_unsupported_kind_errors`, `format_no_manifest_errors` | `tests/code_format.rs` (6) | новые/переписанные функции |
| BUG-04 | `test_exec_propagates_exit_code` (text/JSON/таймаут), `tests/exec_command.rs::test_exec_propagates_exit_code` | `tests/cli_dispatcher.rs`, `tests/exec_command.rs` | новые функции |
| BUG-06 / COMPAT-04 / FEATURE-09 | `test_exec_timeout_kills_process_tree` (фоновый `sleep & wait`, вложенный subshell, потомок, держащий pipe) | `tests/exec_command.rs` (13) | новая функция |
| BUG-07 / TEST-05 | `test_git_diff_is_valid_unified_diff` (`git apply --check`), `test_git_diff_empty_file_changes_are_valid` | `tests/git_status_diff.rs` (11) | новые функции |
| SEC-05 / ARCH-02 | `policy_security::test_exec_rejects_shell_wrapper_for_non_shell_allowlist`, `test_exec_rejects_symlink_impersonation` | `tests/exec_command.rs` | новые функции |
| SEC-06 | `policy_security::test_exec_env_sanitize_extra_secrets` | `tests/exec_command.rs` | новая функция |
| SEC-02 | `github::repo::tests::test_parse_slug_rejects_traversal_and_invalid_chars` | `crates/rtools/src/github/repo.rs` | unit |
| SEC-03 | `client_refuses_redirect_to_untrusted_host`, `client_follows_redirect_within_trusted_host`, `client_streaming_redirect_to_untrusted_host_is_refused` | `tests/github_issues.rs` (109) | новые функции |
| SEC-04 / SEC-10 | `github::actions::secrets::tests::test_random_bytes_32_uses_os_entropy`, `test_seal_secret_roundtrip_after_getrandom` | `crates/rtools/src/github/actions/secrets.rs` | unit |
| SEC-11 | `release_paths_outside_workspace_are_rejected`; `cli_body_file_outside_workspace_is_rejected` (issues, pr); расширены `github_actions_cli::cli_job_logs_slice_grep_output_and_expired` (`--output ../escape.log`, абсолютный путь) и `cli_secrets_list_set_never_echo_value_and_delete` (`--file` вне workspace); `release_upload_missing_local_file_is_exit_2` проверяет и абсолютный путь | `tests/github_{releases,issues,pr,actions}_cli.rs` | новые функции + расширения |
| BUG-08 / SEC-09 / DOC-06 | `test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets` | `tests/git_ci.rs` (31) | новые функции |
| BUG-10 | `project::scan::tests::test_project_summary_includes_top_level_dirs`, `test_project_summary_default_max_depth_one_has_no_descendants` | `crates/rtools/src/project/scan.rs` | unit |
| BUG-11 / DOC-08 / TEST-04 | `test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo` | `tests/diagnostics_health.rs` (6) | новые функции |
| FUNC-01 / FEATURE-08 | `test_tree_respects_dot_ignore_and_git_exclude`, `test_tree_respects_parent_gitignore_inside_repo`, `test_tree_respects_global_gitignore`, `test_tree_no_ignore_disables_dot_ignore_and_parent_gitignore` | `tests/tree_fs.rs` (8) | новые функции |
| FUNC-08 / FUNC-09 / FEATURE-05 | `check_lint_fails_on_lint_error`, `check_timed_out_is_propagated`; обновлены `check_skips_lint_and_format_in_p7` (теперь проверяет реальное выполнение `lint`/`format` и `skipped: None`), `check_unknown_name_marks_skipped` (неизвестная проверка → `passed: false`, `skipped: None`), `check_full_pipeline_passes_on_clean_crate` | `tests/exec_check.rs` (6) | новые/обновлённые функции |
| TEST-05 | см. BUG-04, BUG-06, BUG-07, BUG-08 | — | — |

### 6.2 Обновлённые (адаптированные) тесты

- `tests/github_actions_cli.rs`, `tests/github_issues_cli.rs`, `tests/github_pr_cli.rs`, `tests/github_releases_cli.rs`: пути `--output`/`--file`/`--body-file`/`--notes-file`/`upload <FILE>` переведены на `--workspace <tempdir>` + относительные пути (SEC-11); добавлены хелперы `run_actions_in`/`run_issue_in`/`run_pr_in`/`run_release_in`. Количество тестов не уменьшилось (19/69/37/40).
- `tests/cli_dispatcher.rs`: snapshot `help_exec_command.txt` обновлён (коды выхода `exec command`).
- `tests/exec_check.rs`: тесты, ожидавшие `skipped: true` для `lint`/`format`/неизвестных проверок, переписаны под новое поведение (`passed: false` / реальный вызов), а не удалены.

### 6.3 Оставшиеся пробелы (не закрыты ремедиацией)

| Область | Пробел | Связанный ID |
|---|---|---|
| `code lint` | нет тестов с реальными `ruff`/`eslint` (не установлены в окружении) | — |
| `tree` | `--follow-links` symlink-циклы; поведение глобального gitignore на Windows | — |
| `code format` | тесты зависят от наличия `rustfmt` (`have_bin` → skip-on-missing) | — |
| `diagnostics health` | нет тестов на рекурсивные `structure_ok`/`has_tests`/`deps.count` | BUG-12 / FEATURE-11 |
| `git ci` | trust-хранилище (TTL/подпись) не покрыто | BUG-09 |
| `project symbols`, `fs search` | stub-тестов нет | FEATURE-01, FEATURE-02 |
| `search text` | контекст в text-формате, `--name-pattern` + SYMBOL | FUNC-06, FUNC-07 |
| `scripts` | `rtools_audit.sh` smoke-тесты | TEST-01 |
| Performance | нет бенчмарков/порогов для `cl100k_base` | PERF-01..04 |

### 6.4 Количество тестов по файлам после ремедиации (отличающиеся от раздела 1)

| Файл | Было | Стало |
|---|---:|---:|
| `cli_dispatcher.rs` | 70 | 229 * |
| `src/lib.rs` (unit) | 199 | 206 |
| `github_issues.rs` | 106 | 109 |
| `github_issues_cli.rs` | 68 | 69 |
| `github_releases_cli.rs` | 39 | 40 |
| `github_pr_cli.rs` | 36 | 37 |
| `git_ci.rs` | 29 | 31 |
| `fs_patch_delete.rs` | 11 | 14 |
| `fs_write.rs` | 7 | 14 |
| `exec_command.rs` | 8 | 13 |
| `git_status_diff.rs` | 9 | 11 |
| `tree_fs.rs` | 4 | 8 |
| `diagnostics_health.rs` | 4 | 6 |
| `exec_check.rs` | 4 | 6 |
| `code_format.rs` | 3 | 6 |
| Остальные файлы | без изменений | без изменений |

\* В разделе 1 указано «70» — вероятно, считались не все сгенерированные `snapshot_help!`-тесты; фактически исполняется 229 (`cli_dispatcher.rs` содержит 159 `snapshot_help!` + 70 явных тестов). Раздел 1 не редактировался.
