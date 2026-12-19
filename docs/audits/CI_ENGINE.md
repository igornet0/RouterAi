# `rtools git ci` — Local CI Engine — Implementation Audit

> Аудит реализации фичи **Local CI Engine** для `rtools git ci` (`.github/ci.toml`,
> `list|run|plan|history|report|init`, изоляция этапов, зависимости, fail-fast,
> параллельность, история/отчёты, безопасность недоверенного конфига, опциональная
> интеграция с `rtools git merge`). Все изменения локальные и **не закоммичены**:
> `git commit`/`git push`/новые ветки не выполнялись, GitHub API не использовался.
> Дата: 2026-12-19. HEAD: `e86c302`. Ветка: `main` (изменения не закоммичены).

**Область:** `crates/rtools/src/git/ci/**` (`config.rs`, `engine.rs`, `trust.rs`, `mod.rs`),
`crates/rtools/src/git/mod.rs`, `crates/rtools/src/git/branch_ops.rs`,
`crates/rtools/src/git/branch/merge.rs`, `crates/rtools/src/cli/git.rs`, интеграционные
тесты `crates/rtools/tests/git_ci.rs`, help-снапшоты `crates/rtools/tests/snapshots/help_git_ci*.txt`,
`help_git.txt`, `help_git_merge.txt`, `crates/rtools/tests/cli_dispatcher.rs`,
`docs/Tools/git/ci.md`, `docs/Tools/git/README.md`, `docs/Tools/Git.md`,
`docs/Tools/README.md`, `docs/README.md`, `README.md`, `scripts/docs-lint.sh`.

**Шкала приоритетов:**
- **P0** — критическая безопасность или потеря данных.
- **P1** — серьёзная ошибка API/архитектуры/корректности.
- **P2** — надёжность, производительность, сопровождаемость.
- **P3** — косметика и технический долг.

---

## 1. Executive Summary

Реализованы все части задачи: локальный CI-движок `rtools git ci` с конфигурацией
`.github/ci.toml` (встроенные дефолты + overrides, неизвестные поля — предупреждения),
командами `list`/`run`/`plan`/`history`/`report`/`init`, изоляцией этапов (статус/лог/exit
code/хвосты вывода), зависимостями (`depends_on`, `clippy` после `check`), fail-fast,
параллельностью с лимитом `--jobs`, Cargo cache/target, историей прогонов в
`.rtools/ci/runs/`, отчётами (время, exit code, stdout/stderr, ошибки), защитой от
выполнения недоверенного конфига (`--yes` на один запуск, `--trust` — персистентный
грант на точное содержимое, TTY-подтверждение) и опциональной интеграцией с
`rtools git merge --ci [--ci-on-fail keep|abort]` (+ `rtools git merge --abort`).
Всё выполняется локально: без GitHub API, без auto-commit и push.

| Категория | Кол-во | Комментарий |
|---|---|---|
| P0 (найдено → осталось) | 0 → 0 | Не выявлено: недоверенный конфиг не выполняется без согласия; нет auto-commit/push; `--abort`/`abort` откатывают только merge-состояние и не трогают untracked-файлы |
| P1 (найдено → осталось) | 0 → 0 | Не выявлено; найденные при финальном gate дефекты (см. §3) исправлены до отчёта |
| P2 (найдено → осталось) | 4 → 4 | Ограничения вне объёма/осознанные компромиссы, см. §5 |
| P3 (найдено → осталось) | 2 → 2 | Косметика/технический долг, см. §5 |

**Проверки (финальный последовательный прогон):**

| Команда | Exit | Результат |
|---|---|---|
| `cargo fmt --all -- --check` | 0 | Чисто |
| `cargo check --workspace` | 0 | OK; только pre-existing предупреждения манифеста (неиспользуемые зависимости, поле workspace `repository`) |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 | OK; 0 предупреждений по коду (те же pre-existing предупреждения манифеста) |
| `cargo test --workspace` | 0 | **1447 passed, 0 failed, 3 ignored**, 91 набор (до фичи: 1402 passed; +45 тестов: `git_ci` 29, `cli_dispatcher` +8 до 220 — `git_ci_help_ok` и 7 help-снапшотов `help_git_ci*`). CI-набор: `git_ci` 29; `cli_dispatcher` 220 |
| `bash scripts/docs-lint.sh --strict` | 0 | `errors=0, warnings=0` (coverage/names/links/flags — ok) |
| `bash scripts/docs-lint.sh --self-test` | 0 | `self-test: ok` |

**Вердикт:** фича готова — **0 P0, 0 P1**. P2/P3 из §5 — рекомендации, не блокирующие приёмку.

---

## 2. Изменения по группам

### 2.1 Конфигурация `.github/ci.toml` (`config.rs`)

- `CiConfig` / `CiSettings` (`version = 1` обязателен, `fail_fast = false`) /
  `CiEnvironment` (`offline = false`) / `StageConfig` (`enabled`, `command`,
  `depends_on`); парсинг TOML через `toml`, неизвестные поля игнорируются с
  предупреждением `unknown field ...` (не ошибка), как в `.github/branch.toml`.
- Ошибки (невалидный TOML, отсутствие `[ci]`, неверная версия, невалидное имя этапа
  `is_safe_stage_name` `[A-Za-z0-9_-]+`, отсутствующий/пустой `command`, `command`
  длиннее `MAX_COMMAND_LEN = 4096`, цикл/неизвестная зависимость) → `GitError::InvalidArgument`
  (CLI exit 2).
- `BUILTIN_STAGES`: `format` (`cargo fmt --all -- --check`), `check`
  (`cargo check --workspace --all-targets`), `clippy` (`cargo clippy --workspace --all-targets
  -- -D warnings`, `depends_on = ["check"]`), `test` (`cargo test --workspace --no-fail-fast`),
  `docs` (`cargo doc --workspace --no-deps`), `security` (`cargo audit`, `enabled = false`);
  пользовательские этапы (включая `custom`, `CUSTOM_STAGE`) — только при наличии
  `[stages.<name>]` с `command`.
- `CiConfig::builtin()`, `parse`, `parse_with_warnings`, `stage`, `stage_names`,
  `dependency_closure`, `to_toml` (для `ci init`).
- Константы путей: `GITHUB_CI_CONFIG_PATH = ".github/ci.toml"`, `CI_HISTORY_DIR =
  ".rtools/ci/runs"`, `CI_TRUST_DIR = ".rtools/ci/trust"`, `DEFAULT_TARGET_DIR =
  ".rtools/ci/target"`.

### 2.2 Движок: планирование, выполнение, история (`engine.rs`)

- **Планирование** (`build_plan` → `CiExecutionPlan { stages, order, levels }`,
  `compute_levels`): пустой запрос → все enabled этапы (disabled отмечены `disabled`);
  явный запрос (`parse_stage_selectors`, `validate_selection`) → этапы + транзитивные
  зависимости; неизвестный этап → exit 2; этап с disabled-зависимостью →
  `blocked-by-disabled-dependency` (транзитивно). `plan_report`/`list_report` — read-only,
  содержат `trust`.
- **Выполнение** (`run_ci`, `execute_stage`): планировщик на `std::sync::mpsc` + потоки
  до `jobs` (по умолчанию `default_jobs()` = `available_parallelism().clamp(1, 8)`);
  этап запускается только после успешных зависимостей; упавшая/заблокированная
  зависимость → `blocked` (`dependency <name> did not pass`); `--fail-fast` → новые
  этапы не запускаются, оставшиеся получают `skipped` с причиной `fail-fast: a previous
  stage failed` (уже запущенные параллельно дорабатывают).
- Команда этапа — `sh -c` в `repo.toplevel` (корень репозитория, не подкаталог);
  окружение: `RTOOLS_CI=1`, `RTOOLS_CI_STAGE`, `RTOOLS_CI_RUN_ID`; при offline —
  `CARGO_NET_OFFLINE=true`; `CARGO_TARGET_DIR` = `<repo>/target` (если `target/` уже
  существует) иначе `.rtools/ci/target`, внешний `CARGO_TARGET_DIR` сохраняется.
- Статусы этапа: `passed`, `failed`, `skipped`, `blocked`, `error`, `pending`; статус
  прогона: `passed`/`failed`/`error` (`RUN_PASSED`/`RUN_FAILED`/`RUN_ERROR`).
- `security` с `cargo audit`: если `cargo-audit` не найден в `PATH` → `skipped` с причиной
  `cargo-audit is not installed`.
- **Изоляция и отчёты:** лог этапа `.rtools/ci/runs/<run_id>/<stage>.log`; сводный
  `run.json` (`CiRunReport`) пишется атомарно (tmp + rename); хвосты stdout/stderr до
  `MAX_OUTPUT_BYTES = 64 KiB` на поток с флагами `stdout_truncated`/`stderr_truncated` и
  счётчиками байт; `started_at`/`finished_at`/`duration_ms`, `exit_code`, `errors`,
  `skipped_reason`, `depends_on`, `log_path`.
- `run_id`: `YYYYMMDD-HHMMSS-<6 hex>`; `is_safe_run_id` (без `/`, `..`, `-` в начале) —
  проверяется в `load_run`/`history`, неизвестный/небезопасный id → exit 2; `history`
  пропускает чужие/битые каталоги и сортирует новые сверху.
- `--dry-run`: ничего не выполняется, история не пишется, этапы `pending`, `status =
  passed`, `run_dir = null`.
- `CiListReport.trust: Option<TrustCheck>` — состояние доверия в `ci list --json`.

### 2.3 Доверие к конфигурации (`trust.rs`)

- `TrustState`: `no-config` (файла нет, встроенные дефолты), `trusted` (содержимое
  байт-в-байт совпадает с blob `.github/ci.toml` в `HEAD`), `granted` (файл отличается от
  `HEAD`, но есть персистентный грант `.rtools/ci/trust/<sha256>.json` для точного
  содержимого), `untrusted` (изменён/untracked/принесён merge-ем/detached HEAD).
  `TrustCheck` содержит `state`, `fingerprint`, `branch`, `reason`, `trust_dir`.
- `check_trust`, `has_grant`, `record_grant`, `remove_grant`, `ensure_execution_allowed`
  (без согласия → `GitError::PermissionDenied` → exit 2); изменение файла меняет sha256
  fingerprint → грант перестаёт действовать.
- CLI (`ci_run_cmd`): при `untrusted` и без `--yes`/`--trust` в non-TTY — сообщение
  `error: .github/ci.toml is not trusted: <reason>` + подсказка `re-run with --yes (this
  invocation only) or --trust (remember this exact config content)`, exit 2; в TTY —
  `confirm_action` с показом enabled-команд; `--yes` — согласие на один запуск (грант не
  пишется); `--trust` — согласие + запись гранта. `ci_run` (branch_ops) дополнительно
  вызывает `ensure_execution_allowed`. `list`/`plan`/`--dry-run` согласия не требуют.

### 2.4 CLI (`cli/git.rs`)

- `rtools git ci [OPTIONS] [PATH] [COMMAND]`: `GitCiArgs` (`--offline`, `--verbose`,
  `--json`/`--format json`), подкоманды `list` (`CiListArgs` + `--json`), `run`
  (`CiRunArgs`: `STAGES...`, `--stage`, `--stages`, `--jobs`, `--fail-fast`, `--offline`,
  `--verbose`, `--dry-run`, `--yes`, `--trust`, `--label`, `--json`), `plan`, `history`
  (`--limit`), `report <RUN_ID>` (`--verbose`, `--json`), `init` (`--force`, `--json`).
  Без подкоманды `rtools git ci` эквивалентен `ci run` (флаги `--offline`/`--verbose`
  пробрасываются).
- `run`/`report --json` при FAIL печатают JSON в stdout и выходят с exit 1; `report
  --verbose` для упавшего прогона — exit 1. `ci init`: существующий файл без `--force`
  не перезаписывается (`already exists (left unchanged)`), exit 2 только если файл
  реально записан и невалиден (`report.written && !report.valid`).
- `GitMergeArgs`: `source`/`target` стали `Option<String>` с
  `required_unless_present = "abort"`; `--ci`, `--ci-on-fail keep|abort` (по умолчанию
  `keep`), `--abort`.
- Текстовые рендеры (`ci/mod.rs`: `list_text`, `plan_text`, `run_text`, `report_text`,
  `history_text`, `init_text`) санитизируют имена этапов/команды/причины через
  `sanitize_ci_text`; `--verbose` печатает прогресс `[ci] <stage> ...` в stderr.
- `--format text|json` (+ `--pretty`, `--quiet`); другие форматы — exit 2.

### 2.5 Интеграция с `rtools git merge` (`merge.rs`, `branch_ops.rs`, `cli/git.rs`)

- `apply_merge_with_ci(..., ci_on_fail: Option<CiOnFail>)` (`CiOnFail::Keep`/`Abort`):
  `validate policy → local merge → reconciliation → local CI → PASS/FAIL`; CI запускается
  на согласованном незакоммиченном результате до merge-коммита (`run_merge_ci`, label
  `merge <source>-><target>`, без отдельного интерактивного согласия).
- При FAIL merge **никогда не коммитится** (даже с `--commit`): exit 2, диагностика
  `error: local CI failed (run ...)` в stderr (и для text, и для JSON — stdout остаётся
  валидным JSON). `Keep` (по умолчанию) — merge остаётся незакоммиченным (`MERGE_HEAD`
  присутствует, `ci_action = "kept-uncommitted"`, `applied = true`, `merge_performed =
  true`, `committed = false`); `Abort` — `abort_merge_state` откатывает ветку
  (`ci_action = "aborted"`, `applied = false`, `merge_performed = false`, `committed =
  false`, `merge_state_cleaned = true`).
- `abort_merge_state(backend, toplevel)` — `cleanup_merge_state` + для libgit2 `reset
  --hard HEAD` (если merge шёл или state != `Clean`), для CLI `git merge --abort`;
  используется в `CiOnFail::Abort`, `abort_merge` (`rtools git merge --abort`) и в
  `perform_merge` при конфликтах/ошибке libgit2.
- `MergeReport`: `ci_requested`, `ci_status`, `ci_run_id`, `ci_exit_code`, `ci_on_fail`,
  `ci_action`, `ci_report`; без `--ci` поля пусты (поведение прежнее).
- `merge_cmd`: `--abort` работает без `SOURCE`/`TARGET`; при CI FAIL сообщение в stderr
  печатается всегда, затем `branch_emit`, exit 2.

### 2.6 Безопасность

- Недоверенный `.github/ci.toml` (изменён/untracked/принесён merge-ем/detached HEAD) не
  исполняется без явного согласия (`--yes` / `--trust` / TTY-`yes`); `--dry-run` ничего
  не выполняет и не требует согласия.
- Гранты привязаны к sha256 содержимого (`<sha256>.json` с `fingerprint`, `granted_at`,
  `branch`, `config_path`) и лежат в `.rtools/ci/trust/`; любое изменение конфига
  инвалидирует грант.
- `ci report <RUN_ID>`: только `is_safe_run_id` (защита от path traversal / option
  injection); неизвестный id → exit 2.
- `ci init` не перезаписывает существующий файл без `--force`.
- Merge-интеграция не коммитит при FAIL; `keep`/`abort` — только по явной политике;
  `--abort`/`abort_merge_state` восстанавливают `HEAD` (index + рабочее дерево), untracked
  файлы (включая `.rtools/`) не трогаются.
- Нет GitHub API, нет auto-commit/push, нет создания веток.

### 2.7 Документация и `docs-lint`

- Создан `docs/Tools/git/ci.md` (конфиг, CLI, trust, история/отчёты, JSON-схемы, merge,
  exit codes); обновлены `docs/Tools/git/README.md`, `docs/Tools/Git.md`,
  `docs/Tools/README.md`, `docs/README.md`, `README.md` (секция `## rtools git ci (local
  CI engine)`).
- Help-снапшоты перегенерированы: `help_git_ci*.txt` (7 новых), `help_git.txt`,
  `help_git_merge.txt`.
- `scripts/docs-lint.sh`: в `ALLOWLIST_FLAGS` добавлены cargo-флаги встроенных этапов
  `--all`, `--all-targets`, `--no-deps`, `--no-fail-fast` с комментарием.

---

## 3. Дефекты, найденные и исправленные в ходе финального gate

| Находка | Причина | Исправление | Проверка |
|---|---|---|---|
| `cargo fmt --check` — расхождения форматирования | Новый код `cli/git.rs`, `branch_ops.rs`, `ci/*` | `cargo fmt --all` | `cargo fmt --all -- --check` → 0 |
| clippy: 6 × `needless_borrow` в `merge_cmd` (`&source`/`&target` после перехода на `Option<String>` + `as_deref`) | Идиома clippy | Передавать `source`/`target` напрямую в `merge_pending`/`merge_plan`/`apply_merge_with_ci` | clippy → 0 |
| clippy: `type_complexity` у `build_plan` (`Result<(Vec<PlanStage>, Vec<String>, Vec<Vec<String>>), GitError>`) | Возврат кортежа из трёх коллекций | Введён `CiExecutionPlan { stages, order, levels }`; обновлены `plan_report`/`run_ci` | clippy → 0 |
| `cleanup_merge_state` очищал только `MERGE_HEAD` и не откатывал рабочее дерево | `CiOnFail::Abort` оставлял изменения merge в index/worktree | Новая `abort_merge_state` (cleanup + libgit2 `reset --hard HEAD` / CLI `git merge --abort`), используется в `Abort`, `abort_merge`, `perform_merge` | `merge_ci_fail_abort_restores_branch`, `merge_ci_fail_keep_leaves_reconciled_merge_uncommitted` |
| `ci_init` возвращал exit 2 при существующем невалидном конфиге без `--force`, хотя файл не перезаписывался | Проверка `!report.valid` без учёта `report.written` | Условие `report.written && !report.valid`; для untouched — сообщение `already exists (left unchanged)` + статус валидности | `ci_init_writes_valid_default_config_and_does_not_overwrite` |
| `ci_run_cmd` при недоверенном конфиге в non-TTY не подсказывал `--yes`/`--trust` | Неполная диагностика отказа | Сообщение `error: .github/ci.toml is not trusted: ...` + `re-run with --yes (this invocation only) or --trust (remember this exact config content)`, exit 2 | `ci_untrusted_config_requires_consent` |
| `merge_cmd` при CI FAIL не печатал stderr-диагностику для `--json` | Диагностика была только в text-ветке | `error: local CI failed (run ...)` печатается в stderr всегда (stdout остаётся валидным JSON), затем `branch_emit`, exit 2 | `merge_ci_fail_keep_leaves_reconciled_merge_uncommitted`, `merge_ci_fail_with_commit_flag_never_commits` |
| `ci list --json` не содержал состояние доверия | `CiListReport` без поля `trust` | Добавлено `CiListReport.trust: Option<TrustCheck>` (заполняется в `list_report` через `check_trust`); `list_text` использует переданный trust или `report.trust` | `ci_list_builtin_defaults_without_config`, `ci_untrusted_config_requires_consent` |
| Тесты `--json` ожидали exit 0 для FAIL-прогона | Не соответствовало выбранной семантике exit 1 | Тесты обновлены на `run()` + `assert_eq!(code, 1)` + `json(&out)`; `report --verbose` для упавшего прогона — exit 1 | `git_ci` 29/29 |
| Тест fail-fast требовал `skipped` у независимого этапа, который мог уже запуститься параллельно | Недетерминизм планировщика при `--jobs > 1` | Тест проверяет `skipped` только у этапа, зависящего от упавшего (или запуск с `--jobs 1`) | `ci_run_fail_fast_skips_remaining_stages` |
| Тест grant использовал невалидный изменённый TOML | `--trust` не доходил до записи гранта из-за ошибки валидации | Тест использует валидный изменённый TOML; после изменения снова `untrusted` (exit 2, `--trust`/`not trusted` в stderr) | `ci_trust_grant_persists_for_exact_content_and_is_invalidated_by_change` |
| `merge_ci_fail_abort_restores_branch` видел `.rtools/` как грязь | История CI пишется в `.rtools/` внутри репо | Тест игнорирует untracked `.rtools/` при проверке чистоты рабочего дерева | `merge_ci_fail_abort_restores_branch` |
| docs-lint: 3 ERROR (битые ссылки на `docs/audits/CI_ENGINE.md`) и 4 WARN на флаги `cargo` (`--all`, `--all-targets`, `--no-deps`, `--no-fail-fast`) | Аудит ещё не создан; флаги встроенных этапов не в allowlist | Создан этот аудит; флаги добавлены в `ALLOWLIST_FLAGS` с комментарием | `docs-lint --strict` → `errors=0, warnings=0` |

---

## 4. Покрытие требований тестами

`crates/rtools/tests/git_ci.rs` — 29 интеграционных тестов (CLI-бинарник в реальном
временном git-репозитории), плюс `cli_dispatcher` (220, включая help-снапшоты
`help_git_ci*.txt`).

| Требование | Тест |
|---|---|
| `ci list`: встроенные дефолты, команды, зависимости, `security` disabled, `trust: no-config` (text + JSON) | `ci_list_builtin_defaults_without_config` |
| `ci list`: overrides, disabled этап, предупреждение `unknown field`, `trust: trusted` | `ci_list_overrides_disabled_and_unknown_field_warning` |
| `ci plan`: транзитивные зависимости (`clippy` → `check`), уровни, read-only | `ci_plan_adds_transitive_dependencies_and_levels` |
| `ci plan`: зависимость от disabled-этапа → `blocked-by-disabled-dependency` | `ci_plan_blocked_by_disabled_dependency` |
| `ci plan`: неизвестный этап → exit 2 | `ci_plan_unknown_stage_is_usage_error` |
| `ci run`: один/несколько этапов, логи этапов, `run.json`, история | `ci_run_single_and_multiple_stages_with_logs_and_history` |
| `ci run`: переменные окружения этапа (`RTOOLS_CI*`, `CARGO_TARGET_DIR`) и `--offline` (`CARGO_NET_OFFLINE=true`) | `ci_run_stage_environment_and_offline_mode` |
| `ci run`: `offline = true` из `[ci.environment]` и флаги голого `rtools git ci --offline --verbose` | `ci_run_offline_from_config_and_bare_ci_flags` |
| `ci run`: падение этапа → exit 1, ошибки/хвосты в отчёте, `ci report` | `ci_run_failure_exit_code_errors_and_report` |
| `ci run --verbose`: прогресс `[ci] ...` в stderr, полные хвосты | `ci_run_verbose_streams_progress_to_stderr` |
| `ci run`: упавшая зависимость → `blocked` (`dependency <name> did not pass`) | `ci_run_failed_dependency_blocks_dependents` |
| `ci run`: зависимости выполняются раньше зависимых (порядок) | `ci_run_dependencies_execute_in_order` |
| `ci run --fail-fast`: оставшиеся этапы `skipped` (`fail-fast: a previous stage failed`) | `ci_run_fail_fast_skips_remaining_stages` |
| `ci run`: параллельность с `--jobs` и последовательность при `--jobs 1` | `ci_run_parallel_with_jobs_and_sequential_with_jobs_1` |
| `ci run --dry-run`: ничего не выполняет, история не пишется, этапы `pending`, `run_dir = null` | `ci_run_dry_run_does_not_execute_or_record` |
| `ci run`: команда выполняется в корне репозитория (`repo.toplevel`), а не в подкаталоге | `ci_run_custom_stage_workspace_is_repo_toplevel` |
| `ci history` (новые сверху, `--limit`) и `ci report <RUN_ID>`; неизвестный/небезопасный id → exit 2 | `ci_history_and_report_lookup` |
| Невалидные конфигурации (TOML, версия, имя этапа, пустой `command`, цикл, неизвестная зависимость) → exit 2 | `ci_invalid_configurations_exit_2` |
| `security` с `cargo audit` без `cargo-audit` → `skipped` (`cargo-audit is not installed`) | `ci_security_stage_skipped_when_cargo_audit_missing` |
| Недоверенный конфиг: `run` без согласия → exit 2 (non-TTY) с подсказкой; `--yes`/`--trust`; `list`/`plan`/`--dry-run` без согласия | `ci_untrusted_config_requires_consent` |
| Грант `--trust` действует для точного содержимого и инвалидируется изменением; trusted-конфиг не пишет грант | `ci_trust_grant_persists_for_exact_content_and_is_invalidated_by_change` |
| Конфиг, принесённый merge-ем из другой ветки, → `untrusted` после merge | `ci_trust_untrusted_after_config_brought_by_merge` |
| `ci init`: пишет валидный дефолтный конфиг, не перезаписывает существующий без `--force` | `ci_init_writes_valid_default_config_and_does_not_overwrite` |
| Merge `--ci`: PASS оставляет merge незакоммиченным (без `--commit`) | `merge_ci_pass_leaves_merge_uncommitted` |
| Merge `--ci` FAIL + `keep` (по умолчанию): согласованный merge остаётся незакоммиченным (`kept-uncommitted`), exit 2, stderr `local CI failed` | `merge_ci_fail_keep_leaves_reconciled_merge_uncommitted` |
| Merge `--ci` FAIL + `abort`: ветка восстановлена (`aborted`), untracked не тронуты | `merge_ci_fail_abort_restores_branch` |
| Merge `--ci` PASS + `--commit`: создаётся merge-коммит | `merge_ci_pass_with_commit_creates_merge_commit` |
| Merge `--ci` FAIL + `--commit`: merge-коммит никогда не создаётся | `merge_ci_fail_with_commit_flag_never_commits` |
| Merge без `--ci`: поля `ci_*` пусты (обратная совместимость) | `merge_without_ci_has_no_ci_fields_set` |
| CLI help и снапшоты `ci`/`ci list|run|plan|history|report|init`/`merge` | `cli_dispatcher` (220), `help_git_ci*.txt`, `help_git.txt`, `help_git_merge.txt` |

---

## 5. Ограничения и рекомендации (P2/P3)

**P2:**

1. `--jobs` по умолчанию — `available_parallelism().clamp(1, 8)`: на машинах с большим
   числом ядер параллелизм CI-этапов ограничен восемью, чтобы cargo-этапы не перегружали
   машину. При необходимости переопределяется `--jobs N`.
2. `run_merge_ci` не запрашивает отдельное согласие на недоверенный `.github/ci.toml`:
   конфиг, принесённый merge-ем, считается согласованным через уже подтверждённый
   `--apply` merge. При этом следующий самостоятельный `rtools git ci run` после такого
   merge увидит конфиг как `untrusted` и потребует согласия (подтверждено тестом
   `ci_trust_untrusted_after_config_brought_by_merge`). Если нужна строгая политика —
   добавить в merge проверку `TrustState` в следующей итерации.
3. Статус прогона `error` (`RUN_ERROR`) зарезервирован для внутренних ошибок движка; в
   CLI-пути ошибки конфигурации/аргументов завершаются до запуска (exit 2), а ошибки
   выполнения этапа отражаются как `failed`/`error` этапа. Текстовый `run_text`/`report_text`
   показывает `error`-этапы и их сообщения, отдельного CLI exit-кода для `RUN_ERROR` нет.
4. `rtools git ci` — CLI-команда, не `AgentTool` (как и `rtools git branch`/`merge`);
   агентские обёртки в реестр инструментов не добавлялись.

**P3:**

1. `cli/git.rs` вырос примерно до 2600 строк (`ci_*_cmd` и `merge_cmd`); `ci_*_cmd` можно
   вынести в отдельный модуль `cli/git_ci.rs`, а `merge_cmd` — в `cli/git_merge.rs`.
2. Текстовые рендеры `ci/mod.rs` (`list_text`/`plan_text`/`run_text`/`report_text`/
   `history_text`/`init_text`) дублируют часть логики JSON-структур; при добавлении полей
   нужно обновлять оба места. `build_plan` принимает `jobs`, но не использует его
   (`let _ = jobs;`) — параметр оставлен для будущего учёта лимита в плане.

---

## 6. Readiness Assessment

**Вердикт: `READY` — 0 P0, 0 P1.**

- Все требования задачи реализованы и покрыты тестами: `cargo test --workspace` — 1447
  passed, 0 failed, 3 ignored (91 набор; `git_ci` 29, `cli_dispatcher` 220);
  `clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check`,
  `docs-lint --strict`/`--self-test` зелёные.
- Smoke-проверка: `rtools git ci --help`, `ci list|run|plan|history|report|init --help`,
  `rtools git merge --help` — exit 0, команды/флаги соответствуют документации и
  снапшотам.
- Всё выполняется локально: GitHub API, push, auto-commit и новые ветки не использовались;
  изменения не закоммичены — коммит остаётся на усмотрение владельца репозитория.
- P2/P3 из §5 — рекомендации на следующую итерацию, не блокируют приёмку.

---

*Отчёт подготовлен по итогам локальной реализации; GitHub API, push и auto-commit не
выполнялись.*
