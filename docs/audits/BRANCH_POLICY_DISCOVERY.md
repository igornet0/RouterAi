# Branch Policy Auto Discovery & Generator — Implementation Audit

> Аудит реализации фичи **Branch Policy Auto Discovery & Generator** для `rtools git branch`
> (`.github/branch.toml`, `config discover|generate|import-legacy|check|show`,
> `rtools git merge <source> <target>`). Все изменения локальные и **не закоммичены**:
> `git commit`/`git push`/новые ветки не выполнялись, GitHub API не использовался, реальные
> токены не использовались.
> Дата: 2026-12-19. HEAD: `3e3fa96`. Ветка: `main` (изменения не закоммичены).

**Область:** `crates/rtools/src/git/branch/**` (`multi_config.rs`, `auto.rs`, `merge.rs`,
`config.rs`, `safety.rs`, `manifest.rs`, `discovery.rs`), `crates/rtools/src/git/branch_ops.rs`,
`crates/rtools/src/cli/git.rs`, интеграционные тесты `crates/rtools/tests/git_branch_discovery.rs`,
`git_branch_policy.rs`, `git_merge_policy.rs`, help-снапшоты `crates/rtools/tests/snapshots/`,
`docs/Tools/git/branch-policy.md`, `docs/Tools/Git.md`, `docs/Tools/README.md`,
`docs/Tools/git/README.md`, `docs/README.md`, `README.md`, `scripts/docs-lint.sh`.

**Шкала приоритетов:**
- **P0** — критическая безопасность или потеря данных.
- **P1** — серьёзная ошибка API/архитектуры/корректности.
- **P2** — надёжность, производительность, сопровождаемость.
- **P3** — косметика и технический долг.

---

## 1. Executive Summary

Реализованы все части задачи: мульти-ветвевая конфигурация `.github/branch.toml` с
приоритетом над legacy `.rtools/branch.toml`, read-only discovery по Git-деревьям и истории,
генератор с dry-run/apply и интерактивным мастером, импорт legacy, проверка/показ политик,
а также локальный `rtools git merge <source> <target>` с политикой `target` из Git-дерева,
reconciliation запрещённых Git-tracked файлов и `--commit` только после проверки политики.
Обратная совместимость v1.2 (`git.branch`, `GitBranchOptions`, `rtools git branch [PATH] --name`,
`config --init/--include/--exclude/--add-include/--add-exclude/--dry-run`, legacy-файлы) сохранена.

| Категория | Кол-во | Комментарий |
|---|---|---|
| P0 (найдено → осталось) | 0 → 0 | Не выявлено: нет auto-commit/push, нет checkout в discovery, untracked не удаляются |
| P1 (найдено → осталось) | 0 → 0 | Не выявлено; найденные при финальном gate дефекты (см. §3) исправлены до отчёта |
| P2 (найдено → осталось) | 4 → 4 | Ограничения вне объёма/осознанные компромиссы, см. §5 |
| P3 (найдено → осталось) | 2 → 2 | Косметика/технический долг, см. §5 |

**Проверки (финальный последовательный прогон):**

| Команда | Exit | Результат |
|---|---|---|
| `cargo fmt --all -- --check` | 0 | Чисто |
| `cargo check --workspace` | 0 | OK; только pre-existing предупреждения манифеста (неиспользуемые зависимости, поле workspace `repository`) |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 | OK; 0 предупреждений по коду (те же pre-existing предупреждения манифеста) |
| `cargo test --workspace` | 0 | **1402 passed, 0 failed, 3 ignored**, 90 наборов (до фичи: 1256 passed; +146 тестов с учётом GitHub-hardening и branch-фичи). Branch-наборы: `git_branch_discovery` 21, `git_branch_policy` 20, `git_merge_policy` 23; unit-тесты `git::branch::config` 9 и `git::branch::multi_config` 12; `cli_dispatcher` 212 |
| `bash scripts/docs-lint.sh --strict` | 0 | `errors=0, warnings=0` (coverage/names/links/flags — ok) |
| `bash scripts/docs-lint.sh --self-test` | 0 | `self-test: ok` |

**Вердикт:** фича готова — **0 P0, 0 P1**. P2/P3 из §5 — рекомендации, не блокирующие приёмку.

---

## 2. Изменения по группам

### 2.1 `.github/branch.toml` — мульти-ветвевая политика (`multi_config.rs`)

- `MultiBranchConfig` / `BranchEntry` / `Settings` (`version = 1` обязателен,
  `default_policy = "managed"|"unmanaged"`); парсинг TOML через `toml`, неизвестные поля
  игнорируются с предупреждением `unknown field ...` (не ошибка).
- `validate_output_path`: путь относительно корня репозитория; отклоняются абсолютные пути,
  `..`, `-` (option injection) и симлинки, ведущие за пределы репозитория; выход — `GitError`
  (exit 2 в CLI).
- `parse_branch_list`: валидация имён веток (`is_safe_branch_name`, отказ на `-`/traversal).
- `compose_from_legacy`, `diff_legacy_against_entry`, `effective_policy_for`: приоритет
  `[branches.<name>]` → legacy `.rtools/branch.toml` → политики нет. Явный
  `policy = "unmanaged"` в `.github/branch.toml` подавляет legacy. Ветки, отсутствующие в
  `.github/branch.toml`, не получают `managed` автоматически (`default_policy` используется
  только генератором).
- Семантика паттернов переиспользует `BranchConfig`/`BranchMatcher` v1.2 (`normalize_pattern`:
  `\` → `/`, ведущий `./` снимается, абсолютные пути и `..` запрещены, trailing `/` = `/**`,
  `exclude` побеждает `include`).
- Невалидный `.github/branch.toml` (рабочее дерево или дерево ветки) → ошибка с диагностикой
  (exit 2), без тихого отката к legacy.

### 2.2 Branch Policy Auto Discovery (`auto.rs`)

- `discover` — read-only: локальные ветки (или `--branches`), Git-деревья через существующие
  `BranchManifest`/`load_manifest` (libgit2 для SHA-1, `git` CLI для SHA-256 через
  `Backend::{Libgit2, Cli}` и `run_git`), история `git diff-tree --stdin --root --no-renames
  -r -z`, `merge-base` и ahead/behind. Никакого checkout, index и working tree не трогает
  (подтверждено тестом `discovery_does_not_touch_git_tree_index_or_worktree`).
- Классификация: `common_files`, `branch_specific_files`, `modified_files` (одинаковый путь
  с разными blob/mode), `common_dirs`, `branch_specific_dirs`, `deleted_paths` (с атрибуцией
  ветки), `uncertain`, `relationships`, `untracked` (только подсчёт + warning, в политику не
  попадают).
- **Критическое правило:** отсутствие файла ≠ запрет. Для отсутствующего пути определяется
  причина: `deliberately-excluded` (файл есть в других ветках/истории и исключён),
  `missing-from-history`, `not-yet-ported`, `unknown`. При неуверенности auto-exclude не
  создаётся — путь остаётся в `uncertain` с причиной; генератор предпочитает безопасные общие
  `include`-паттерны.
- Существующие явные записи `[branches.<name>]` сохраняются (`origin = "existing"`,
  `preserved = true`), в т.ч. при генерации подмножества `--branches`
  (`merge_with_existing_unanalysed`).
- Пустая ветка/ветка без общего предка/большое число файлов/rename/delete/вложенные каталоги
  обрабатываются детерминированно (`skipped_branches` для пустых веток).
- Текстовый отчёт до записи: `Branch Policy Discovery`, `Repository: ...`,
  `Detected branches:`, `Analysis:` (counts), `Suggested policies:` (include/exclude counts),
  `Warnings:` с `[WARN] ...`, завершающая строка
  `No files modified. Use --apply to write configuration.`. Недоверенный текст проходит
  `sanitize_terminal_text`.

### 2.3 `config generate` — генерация, запись, интерактивный режим (`auto.rs`, `cli/git.rs`)

- По умолчанию dry-run; `--dry-run` вместе с `--apply` — всё равно dry-run. `--output`
  (по умолчанию `.github/branch.toml`) валидируется `validate_output_path`.
- `--apply` — подтверждение (`confirm_action`: в TTY ввод `yes`, в non-TTY без `--yes` —
  ошибка и exit 2, файл не пишется). Запись атомарная: временный файл в том же каталоге +
  `rename`; существующий файл бэкапится в `<git-common-dir>/rtools-branch-backups/<id>.json`
  + `<id>.raw` (вне working tree). Повторная генерация идемпотентна: при неизменном TOML —
  `unchanged = true`, `written = false`.
- Интерактивный мастер `generate_wizard` (только TTY и без `--json`): выбор веток,
  подтверждение/редактирование `include`, исключение каталогов, добавление паттернов,
  смена `policy` (`managed`/`unmanaged`), просмотр TOML, подтверждение записи. В non-TTY
  мастер не запускается — работают только явные параметры.

### 2.4 `config import-legacy`, `config check`, `config show` (`auto.rs`, `cli/git.rs`)

- `import-legacy`: читает `.rtools/branch.toml` из деревьев всех локальных веток, собирает
  `.github/branch.toml`; при конфликте с существующей записью (`policy`/`include`/`exclude`)
  — `conflicts`, импорт останавливается до записи (exit 2). Legacy-файлы не удаляются.
  `--apply` — та же схема подтверждения/атомарной записи/бэкапа.
- `check`: `CheckReport` (`config_path`, `config_present`, `legacy_present`, `valid`,
  `errors`, `warnings`, `branches[]` с `has_github_entry`, `has_legacy`, `source`, `policy`,
  `valid`, `errors`, `warnings`, `conflicts`, `unknown_branches`); невалидный файл →
  `valid = false`, exit 2; расхождение legacy и `.github/branch.toml` — предупреждение.
- `show`: `ShowReport` (`config_path`, `config_present`, `github_toml`, `warnings`,
  `valid`, `branches[]` с `source`/`policy`/`include`/`exclude`); `valid = false` при
  невалидном `.github/branch.toml` в рабочем дереве или дереве ветки либо ошибке legacy →
  exit 2.
- Все 5 подкоманд имеют собственный `--json` (синоним `--format json`) и `CommonArgs`;
  `config_effective_common` мержит parent/sub (`workspace`, `format`, `pretty`, `quiet`) и
  валидирует формат; `branch_emit` не менялся.

### 2.5 `rtools git merge <source> <target>` (`merge.rs`, `branch_ops.rs`, `cli/git.rs`)

- **План (read-only, всегда первым):** политика `target` из **Git-дерева** `target`
  (`.github/branch.toml` → legacy → нет политики), валидация политики против дерева
  `target`; `merge_base`; ожидаемый итоговый состав дерева (`expected_additions`,
  `expected_modifications`, `expected_removals` с `origin = source|target|both`);
  `target_forbidden` (только для `managed`); состояние дерева (staged/unstaged/untracked);
  предупреждения. `analysis`: `up-to-date | fast-forward | normal | unrelated-histories |
  missing-source`. Политика `unmanaged`/отсутствие — merge без reconciliation (warning).
- **Отказы до apply (exit 2):** невалидная политика; `missing-source`; грязное рабочее дерево
  (staged/unstaged) — изменения пользователя не трогаются; `target` не checkout; untracked,
  который merge перезапишет; `target` уже содержит файлы вне своей политики
  («already tracks N file(s) outside its own policy … reconcile the target branch first
  (`rtools git branch sync`)»). Перед подтверждением план пересчитывается.
- **Подтверждение:** `--apply` без `--yes` в non-TTY → ошибка и exit 2; `--commit` —
  отдельное подтверждение.
- **Merge без auto-commit:** `--no-commit --no-ff` (fast-forward тоже merge-коммитом, чтобы
  политика проверялась на реальном результате). Конфликты не обходятся: `cleanup_merge_state`
  + reset к HEAD, ветка неизменна, `conflicted = true`, exit 2.
- **Reconciliation:** запрещённые Git-tracked файлы результата удаляются из index и рабочего
  дерева (`removed`) после бэкапа `<git-common-dir>/rtools-branch-backups/<id>.json`;
  пропускаются файлы политики (`.github/branch.toml`, `.rtools/branch.toml`), разрешённые
  пути, staged/unstaged/untracked (пользовательские данные не трогаются; изменённый локально
  запрещённый файл → `skipped`, `reconciliation_complete = false`, безопасное состояние).
- **Pending merge:** без `--commit` merge остаётся незакоммиченным (`MERGE_HEAD` + маркер
  `<git-dir>/rtools-merge-state` с source/target); `pending_merge_for` распознаёт его;
  повторный `--commit` финализирует (`finalize_pending_merge`), не повторяя merge, и
  отказывает, если запрещённый файл изменён в рабочем дереве. Без `--commit` при pending
  merge — отказ (exit 2).
- **Commit:** только после успешной проверки политики; маркер чистится в `commit_merge` и
  `cleanup_merge_state`. Ничего не пушится; hooks не устанавливаются/не обходятся.
- **CLI:** `GitCmd::Merge` (`--dry-run`, `--apply`, `--commit`, `--yes`, `--json`,
  `--format`, `--pretty`, `--quiet`, `--workspace`); `GitError::InvalidArgument` из
  `apply_merge` → `error: invalid argument: ...`, exit 2; конфликт/reconciliation incomplete →
  exit 2.

### 2.6 Безопасность

- Path traversal/абсолютные пути/`-` — отклоняются (`validate_output_path`,
  `is_safe_branch_name`, `parse_branch_list`); симлинки за пределы репозитория запрещены
  (`is_escaping_symlink`, `resolve_in_repo`).
- Атомарная запись TOML (tmp + rename) с бэкапом вне рабочего дерева; проверка существующего
  файла и сохранение пользовательских изменений (`unchanged`, `preserved`).
- Untracked-файлы не удаляются и не попадают в политику; discovery не выполняет checkout и не
  меняет Git tree/index/working tree; merge не делает auto-commit/push.

### 2.7 Документация и `docs-lint`

- `docs/Tools/git/branch-policy.md` — v1.3: `.github/branch.toml`, приоритет/legacy,
  **Branch Policy Auto Discovery**, `config generate`, интерактивный режим, `import-legacy`,
  `check`/`show`, `rtools git merge`, `MergeReport`, exit codes.
- `docs/Tools/Git.md`, `docs/Tools/README.md`, `docs/Tools/git/README.md`, `docs/README.md`,
  корневой `README.md` — таблицы/описания v1.3, `config discover|generate|import-legacy|
  check|show` и `rtools git merge`; ссылка на этот аудит.
- `scripts/docs-lint.sh`: в `ALLOWLIST_FLAGS` добавлены флаги внешнего `git` CLI, упомянутые
  в документации (`--stdin`, `--root`, `--no-renames`, `--no-ff`, `--no-commit`, `--abort`) —
  это не флаги `rtools`, а аргументы внутренних вызовов `git diff-tree`/`git merge`.

---

## 3. Дефекты, найденные и исправленные в ходе финального gate

| Находка | Причина | Исправление | Проверка |
|---|---|---|---|
| `cargo fmt --check` — расхождения форматирования | Новый код `merge.rs`/`auto.rs`/`cli/git.rs` | `cargo fmt --all` | `cargo fmt --all -- --check` → 0 |
| clippy: `common.workspace == PathBuf::from(".")`; `== false` | Идиомы clippy | `Path::new(".")`, `!common.pretty`, `!common.quiet` в `config_effective_common` | clippy → 0 |
| clippy: `if let Some(dir) = ....ok()` | Идиома clippy в `merge.rs` | `if let Ok(dir) = ...` | clippy → 0 |
| clippy: неиспользуемая `out`, лишняя `&` в тесте merge | Правки тестов | Убраны | clippy → 0 |
| unit-тест `validate_with_custom_config_path` падал (allowed_files 1 ≠ 2) | Тест ожидал, что `.github/branch.toml` разрешён `include = ["src/**"]`; но `config_path` в валидаторе только проверяется на наличие, а не автоматически разрешается (для `.github/branch.toml`-записей политика должна явно включать `.github/branch.toml`) | В тест добавлен `.github/branch.toml` в `include`; поведение валидатора корректно | `cargo test -p rtools --lib` 172 passed |
| docs-lint: 6 warnings на флаги `git` CLI (`--stdin`, `--root`, `--no-renames`, `--no-ff`, `--no-commit`, `--abort`) | Флаги внешнего `git`, а не `rtools` | Добавлены в `ALLOWLIST_FLAGS` с комментарием | `docs-lint --strict` → 0 |

---

## 4. Покрытие требований тестами

| Требование | Тест |
|---|---|
| Несколько веток, классификация, отчёт | `discover_report_and_classification`, `discover_three_branches_with_large_file_set_and_nested_dirs` |
| Нет конфигурации / пустой репозиторий | `generate_without_configuration_or_in_empty_repository`, `discover_detached_head_and_empty_branch` |
| Legacy-конфигурация и приоритет | `legacy_only_configuration_still_works_and_takes_partial_precedence`, `import_legacy_builds_github_config_and_keeps_legacy_files` |
| Конфликт legacy + new | `import_legacy_reports_conflicts_and_keeps_existing_entries`, `check_warns_about_unknown_fields_and_uncommitted_worktree_config` |
| Пустая ветка | `discover_detached_head_and_empty_branch` |
| Без общего предка | `discover_branches_without_common_ancestor_and_same_path_different_blob`, `unrelated_histories_are_merged_and_reconciled` |
| Много файлов, вложенные каталоги | `discover_three_branches_with_large_file_set_and_nested_dirs` |
| Одинаковые пути с разными blob | `discover_branches_without_common_ancestor_and_same_path_different_blob` |
| Rename/delete | `discover_handles_renames_and_deleted_paths`, `merge_handles_modifications_and_deletions_from_source` |
| Некорректные паттерны / невалидный TOML | `discover_reports_invalid_existing_config_without_writing`, `check_reports_invalid_and_exit_code`, `plan_rejects_invalid_target_policy_and_apply_exits_2` (unit: `multi_config` 12 тестов, `config` 9 тестов) |
| Несуществующие ветки, option injection, traversal | `generate_rejects_option_like_branch_names_and_unknown_branches`, `generate_rejects_output_outside_repository`, `branch_traversal_and_option_injection_rejected` |
| Detached HEAD, dirty working tree | `discover_detached_head_and_empty_branch`, `refuses_dirty_working_tree_and_keeps_changes`, `refuses_untracked_file_that_merge_would_overwrite` |
| Повторная генерация / идемпотентность | `generate_apply_writes_atomically_and_is_idempotent`, `generate_apply_backs_up_existing_file_and_preserves_other_branches` |
| Discovery не меняет Git tree, index и working tree | `discovery_does_not_touch_git_tree_index_or_worktree` |
| Merge: политика из Git-дерева, план read-only | `plan_uses_target_git_tree_policy_not_working_tree`, `plan_is_read_only_and_reports_expected_tree`, `plan_reports_up_to_date_and_missing_source` |
| Merge: подтверждение, reconciliation, untracked, бэкап | `apply_requires_explicit_confirmation`, `apply_reconciles_forbidden_files_and_keeps_untracked_data`, `apply_json_reports_reconciliation_outcome` |
| Merge: конфликты не обходятся | `conflict_is_never_resolved_and_branch_stays_unchanged` |
| Merge: target не checkout / вне политики | `refuses_when_target_is_not_checked_out`, `refuses_when_target_tracks_files_outside_its_own_policy` |
| Merge: legacy/unmanaged/без политики | `merge_works_with_legacy_target_policy`, `merge_from_unmanaged_target_does_not_reconcile`, `plan_warns_when_target_has_no_policy` |
| Merge: pending merge и `--commit` | `pending_merge_can_be_committed_later_and_is_not_redone`, `commit_creates_merge_commit_after_reconciliation` |
| CLI: `--json`/`--pretty`/`--quiet`, help | `json_flags_alias_and_quiet`, `help_lists_branch_subcommands`, `merge_help_lists_flags`, `cli_dispatcher` (212) |

---

## 5. Ограничения и рекомендации (P2/P3)

**P2:**

1. `rtools git branch view/sync` по-прежнему используют только legacy-политику
   (`.rtools/branch.toml`) и не читают `.github/branch.toml`; для `merge` политика `target`
   уже берётся с приоритетом `.github/branch.toml` → legacy. Вне объёма изменений; рекомендуется
   перевести `view`/`sync`/`validate` на `effective_policy_for` в следующей итерации.
2. `rtools git merge` работает только с checkout-веткой `target` (не делает checkout сам);
   `--commit` не создаёт подпись/автора отдельно от настроек Git пользователя.
3. Merge-бэкап хранит только `<id>.json` с описанием (blob-объекты остаются в Git), без
   `.raw`-копий, в отличие от бэкапа `config generate` (`.json` + `.raw`); восстановление
   опирается на Git-объекты.
4. `config generate --apply` в non-TTY без `--yes` завершается exit 2 (подтверждение
   обязательно); для скриптов нужно передавать `--yes`.

**P3:**

1. `cli/git.rs` вырос до ~2000 строк; `config_*_cmd` и `merge_cmd` можно вынести в отдельный
   модуль `cli/git_branch.rs`.
2. Текстовые рендеры `discovery_text`/`generate_text`/`import_legacy_text` и `merge_text`
   дублируют часть логики JSON-структур; при добавлении полей нужно обновлять оба места.

---

## 6. Readiness Assessment

**Вердикт: `READY` — 0 P0, 0 P1.**

- Все требования задачи реализованы и покрыты тестами: `cargo test --workspace` — 1402 passed,
  0 failed, 3 ignored; `clippy --workspace --all-targets -- -D warnings`,
  `cargo fmt --all -- --check`, `docs-lint --strict`/`--self-test` зелёные.
- Smoke-проверка help: `rtools git branch --help`, `rtools git branch config --help`,
  `rtools git branch config discover --help`, `rtools git branch config generate --help`,
  `rtools git merge --help` — exit 0, команды/флаги соответствуют документации и снапшотам.
- Изменения не закоммичены и не отправлены — коммит/ветка/PR остаются на усмотрение
  владельца репозитория.
- P2/P3 из §5 — рекомендации на следующую итерацию, не блокируют приёмку.

---

*Отчёт подготовлен по итогам локальной реализации; GitHub API, push и auto-commit не
выполнялись.*
