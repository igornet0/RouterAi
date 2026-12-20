# Полный технический аудит `rtools`

- **Версия:** `rtools 0.1.7` (commit `fcafacd`)
- **Дата:** 2026-12-20
- **Объект:** crate `crates/rtools` в workspace `/Users/igor/Desktop/AProjects/RouterAi`
- **Режим:** исследовательский аудит; исходники, тесты, конфиги и git-история не изменялись
- **Сопутствующие документы:** `COMMAND_MATRIX.md`, `SECURITY_AUDIT.md`, `TEST_COVERAGE_AUDIT.md`, `ROADMAP.md`, `AUDIT_PROGRESS.md`

> Все утверждения имеют статус достоверности: **CONFIRMED** (воспроизведено в текущей сборке и/или однозначно видно в коде), **LIKELY** (следует из кода, но зависит от условий), **POTENTIAL** (теоретический риск), **UNVERIFIED** (не проверялось), **NOT_APPLICABLE**.
> Формат записи: `ID | Название | Категория | Приоритет | Статус | Файл:строка | Описание | Как обнаружено | Как воспроизвести | Ожидаемое | Фактическое | Последствия | Рекомендация`.

---

## 1. Резюме (Executive Summary)

`rtools` — крупный CLI-инструмент (169 команд, 8 доменов, 155 файлов / 61 338 строк в `src`, 47 тестовых файлов / 31 715 строк, 159 help-снапшотов), собирающийся без предупреждений (`cargo clippy`, `cargo fmt --check`), с 1260 проходящими тестами. Ядро CLI (`tree`, `search`, `git` чтение, `project`, `diagnostics`) работает предсказуемо; большинство граничных случаев обрабатывается корректно.

Однако аудит выявил **несколько критичных дефектов**:

1. **P0/P1 — побег за пределы workspace через symlink** в `fs write --create-dirs` (`write.rs:55-76`): `create_dir_all` вызывается до проверки `resolve_new`, и каталоги создаются вне workspace (воспроизведено: `/tmp/rtools-audit/outside9/a/b`).
2. **P1 — panic (exit 101)** в `fs patch --mode insert --line 1 --position after` на пустом файле (`patch.rs:243:24`).
3. **P1 — `code format` полностью неработоспособен**: ошибка парсинга вывода rustfmt, неверный `cwd`, `--kind rust` не поддерживается, `--write` не работает; при этом help и `Code.md` обещают рабочий функционал.
4. **P1 — `git diff` выдаёт невалидный unified diff**: префиксы `F`/`H` у строк `diff --git` и `@@` (`git/diff.rs:133`).
5. **P1 — `exec` не завершает процесс по таймауту**: убивается только прямой child, потомки выживают и удерживают pipe; команда висит 4–40 с вместо 1 с (`command.rs:107-121`).
6. **P1 — `exec command/build/test/check` всегда возвращают exit 0**, даже при `exit_code=3` или таймауте (`cli/exec.rs:140-149`).
7. **P1 — `git ci run` не имеет таймаута и изоляции**, вопреки документации; `sh -c` запускается с полным env и `RTOOLS_CI*`.

Дополнительно: утечка `*_PASSWORD` в дочерние процессы `exec`, `diagnostics health` всегда показывает `git.clean: false` в git-репозитории, `tree` учитывает только локальный `.gitignore` (не `.ignore`/global/exclude), расхождения документации и help с фактическим поведением (в т.ч. ложный WARN `docs-lint.sh`).

**Общая оценка:** архитектурно зрелый, хорошо покрытый тестами инструмент с несколькими серьёзными дефектами в `fs.write`, `fs.patch`, `code.format`, `git.diff`, `exec` и `git.ci`, которые необходимо устранить до использования в автоматизированных/агентных сценариях.

---

## 2. Область и методология

- **Область:** crate `crates/rtools` (библиотека + бинарь), скрипты `scripts/{rtools_audit.sh,rtools_inspect.sh,docs-lint.sh}`, документация `docs/tools/**`, help-снапшоты.
- **Методы:** инвентаризация; запуск штатных скриптов; полный help-траверс (169 команд); функциональные прогоны на фикстурах и на самом репозитории; чтение исходников; mock-сервер GitHub; замеры времени; статический анализ `cfg`/зависимостей.
- **Окружение:** macOS (darwin), zsh; bash 5.3.3 и `/bin/bash` 3.2.57; `target/debug/rtools` 0.1.7; rustc 1.100.1; установлены `cargo-clippy`, `rustfmt`, `git`, `python3`; отсутствуют `ruff`, `eslint`, `prettier`, `cargo-audit`.
- **Фикстуры:** `/tmp/rtools-audit/` (см. `AUDIT_PROGRESS.md`).
- **Ограничения:** реальные запросы к GitHub API не выполнялись (использован mock `127.0.0.1:18089`); Windows не запускался; бенчмарки — единичные замеры.

---

## 3. Инвентаризация

| Показатель | Значение |
|---|---|
| Workspace crates | 11 (`universal-ai`, `universal-ai-cli`, `routerai`, `routerai-adapters`, `routerai-server`, `routerai-errors`, `routerai-security`, `routerai-plugin`, `routerai-skill`, `routerai-cli`, `rtools`) |
| `rtools` версия | 0.1.7 (workspace `Cargo.toml`) |
| Rust edition / MSRV | 2021 / `rust-version` из workspace (проверено на rustc 1.100.1) |
| `src/**/*.rs` | 155 файлов, 61 338 строк |
| `tests/*.rs` | 47 файлов, 31 715 строк |
| Help-снапшоты | 159 (`tests/snapshots/help_*.txt`) |
| Тесты | `cargo test -p rtools --tests`: 1260 passed, 0 failed, 0 ignored (49 тестовых бинарей; 199 unit-тестов в `src` + 1061 integration) |
| `cargo clippy` | 0 предупреждений по коду |
| `cargo fmt --check` | exit 0 |
| Зависимости (ключевые) | `git2 0.21`, `ignore 0.4`, `globset`, `tiktoken-rs 0.12`, `syn 2`, `reqwest` (rustls-tls), `secrecy`, `sha2`, `similar`, `petgraph`, `tokio`, `wiremock` (dev), `tempfile` (dev) |
| `zeroize` | есть в workspace-зависимостях, **не** в `rtools` |

### Распределение исходников (155 файлов)

| Область | Файлов |
|---|---:|
| `cli/` (14: `github.rs` 3156, `git.rs` 2989, `pr.rs` 1765, `actions.rs` 1327, `release.rs` 874, `fs.rs` 550, `search.rs` 470, `project.rs` 470, `exec.rs` 441, `code.rs` 365, `tree.rs` 286, `tag.rs` 261, `diagnostics.rs` 243, `mod.rs` 105) | 14 |
| `git/` + `git/branch/` + `git/branch/management/` + `git/ci/` | 36 |
| `github/` (12 + actions 10 + releases 6 + pr 5 + tags 3) | 36 |
| `filesystem/` + `filesystem/tree/` | 20 |
| `search/` | 10 |
| `project/` | 9 |
| `code/` | 8 |
| `execution/` | 8 |
| `diagnostics/` | 6 |
| `common/` | 3 |
| корень (`main.rs`, `lib.rs`, `context.rs`, `registry.rs`, `security.rs`) | 5 |

### Архитектура в двух словах

`main.rs` (clap `Cli`) → `cli::*` (аргументы + вывод) → доменные функции (`filesystem::*`, `search::*`, `code::*`, `execution::*`, `git::*`, `github::*`, `project::*`, `diagnostics::*`) → `ToolContext` + `WorkspaceSecurity` + `ShellPolicy`. Агентные инструменты (34) регистрируются в `register_default_tools` (`lib.rs:36-86`), каждый реализует `AgentTool` с `required_permissions()`; `ToolRegistry::execute` проверяет права только для `new_with_permissions` (`registry.rs:193-199`), `ToolContext::new` — trusted (пропускает политику).

---

## 4. Аудит скриптов

### 4.1 `scripts/rtools_audit.sh` (v3.0.0)

| Параметр | Результат |
|---|---|
| Прогон на 0.1.7 | 169/169 `success`, `failed=0`, `skipped=0`, JSON валиден (`inventory.json`) |
| Совместимость bash | 5.3.3 и `/bin/bash` 3.2.57 — оба отработали |
| Что делает | help-траверс: `rtools <cmd> --help`, извлекает `Commands:` (awk: 2 пробела + имя), рекурсия до `MAX_DEPTH=12`, `set -- $command_line` |
| `json_escape` | требует `python3` (внешняя зависимость) |
| `append_json` | без валидации JSON (ошибки копятся молча до финальной проверки) |
| Покрытие | только `--help`; функциональные команды не выполняются; `help` не включается в карту (ожидаемо) |

Находки: `TEST-01` (скрипт проверяет только наличие `--help`, а не поведение; 169/169 success не означает корректность команд), `ARCH-04` (жёсткая зависимость от `python3` для JSON-экранирования).

### 4.2 `scripts/rtools_inspect.sh`

- Использует относительный путь `rtools_inspections/` (создаёт каталог в cwd), голый `rtools` (берёт первую из `PATH` — у пользователя это 0.1.6, а не 0.1.7!), склеивает stdout+stderr без разделителя (`cat`).
- Находка `ARCH-03` (LIKELY): результаты инспекции зависят от того, какая версия `rtools` в `PATH`, и смешивают потоки.

### 4.3 `scripts/docs-lint.sh`

- Прогон: `errors=0, warnings=1`; `--strict` → exit 1; `--self-test` → ok.
- Ложное предупреждение `WARN: flags: '--i--exclude' used in docs/tools/**/*.md but not in any help snapshot and not in ALLOWLIST_FLAGS` — regex вырезает фрагмент из ссылки-якоря `](#семантика--i--exclude)` (`Fs.md:72,86`; `Search.md:110,137,165`) и принимает его за флаг. Находка `DOC-09` (CONFIRMED, P3).

---

## 5. Карта CLI (169 команд)

Полная матрица — в `COMMAND_MATRIX.md`. Сводка по доменам:

| Домен | Команд | Ключевые подкоманды |
|---|---:|---|
| root | 1 | (help/version) |
| `tree` | 1 | `tree` (позиционный `[PATH]`, не `--workspace`) |
| `fs` | 7 | `read`, `list`, `write`, `patch`, `delete`, `search` (deprecated stub) |
| `search` | 5 | `text`, `files`, `symbols`, `references` |
| `code` | 5 | `analyze`, `diff`, `lint`, `format` |
| `exec` | 5 | `command`, `build`, `test`, `check` |
| `git` | 132 | `branch` 20, `ci` 7, `github` 2, `repo` 3, `issue` 15, `milestone` 6, `label` 6, `pr` 17, `actions` 28, `tag` 5, `release` 15, `status`/`diff`/`log`/`blame`/`changes`/`commit`/`merge` 7 |
| `project` | 9 | `scan`, `stats`, `anomalies`, `detect`, `structure`, `dependencies`, `tree` (alias), `symbols` (stub) |
| `diagnostics` | 4 | `errors`, `explain`, `health` |

**Статус-кво:**
- `fs search` — deprecated stub: печатает warning, exit 0, ничего не делает (`FUNC-11`).
- `project tree` — alias для `tree`; `project symbols` — stub (`not yet implemented`, exit 2) (`FUNC-12`).
- `git actions` не имеет `list` (есть `workflows/runs/jobs/run/job/secrets/variables/diagnose`).
- Пути вне cwd требуют `--workspace` для `code *`, `project *` (кроме `project tree`), `diagnostics errors`; `tree` принимает позиционный `[PATH]` без `--workspace`.
- `--format csv|ndjson` поддерживается только `tree` и `project scan`; для остальных — exit 2 (`reject_unsupported_format`, `cli/mod.rs:29-42`).

---

## 6. Функциональный аудит домена `tree`

**Проверено:** `-I/--include/--depth/--summary/--no-ignore/--hidden/--follow-links/--no-default-excludes/--max-nodes/--format text|json|csv|ndjson/--pretty/--tokenizer/--max-file-size`.

| Сценарий | Результат |
|---|---|
| `tree` (text/json/csv/ndjson) | Работает; CSV заголовок `path,depth,type,size_bytes,lines,non_empty_lines,code_lines,comment_lines,blank_lines,tokens,skipped_reason`; NDJSON — meta + node строки, `skipped: null` |
| `--summary` | Только статистика; `truncated: true`, `omitted_nodes`, `children` пуст |
| `--max-nodes 3` | `omitted_nodes: 7` |
| `--depth 1` | Каталоги помечаются `[truncated]`, LOC/TOK 0 |
| `-I '['` | exit 2, понятная ошибка regex |
| Несуществующий путь / файл | exit 1 (`path does not exist` / `not a directory`) |
| `--format bogus` | exit 2 |
| `--follow-links` + symlink на родителя | `[symlink_cycle]` / `[symlink_outside_root]` |
| `--no-ignore` | Показывает игнорируемые файлы |

**Дефекты:**
- `FUNC-01` (CONFIRMED, P2): `respect_gitignore` учитывает только локальные `.gitignore` по стеку (`scanner.rs:712-734`), но не `.ignore`, не `.git/info/exclude`, не родительские/глобальные gitignore. Воспроизведено на `/tmp/rtools-audit/igws` (`.ignore` и `.git/info/exclude` игнорируются) и `/tmp/rtools-audit/igws2/sub` (родительский `.gitignore` не применяется). Противоречит `help_tree.txt` («Do not respect .gitignore / .ignore / global gitignore»), `cli/tree.rs:56`, `report.rs:53`, `Tree.md:24`; `Tree.md:181` (Limitations) это признаёт. При этом зависимость `ignore 0.4` в `Cargo.toml` подключена, но не используется для этого.
- `DOC-01` (CONFIRMED, P2): `Tree.md:3,140` ссылается на агентный инструмент `fs.tree`, тогда как зарегистрирован `filesystem.tree` (`tree/agent.rs:19`).
- `PERF-01` (CONFIRMED, P2): `cl100k_base` — узкое место (2–3.5 с vs 0.05–0.08 с у `approx`, ~40×).

---

## 7. Функциональный аудит домена `fs`

**Проверено:** `read`, `list`, `write`, `patch`, `delete`, `search`.

| Сценарий | Результат |
|---|---|
| `fs read` текст | Работает; `--start-line/--end-line`, `--offset/--limit` побайтово |
| `fs read` бинарный | exit 1, `utf-8 error` |
| `fs read` UTF-16LE BOM | exit 1, `invalid argument` |
| `fs read --start-line 3 --end-line 1` / `--start-line 99` | Пустой `content`, `start_line/end_line` 0, exit 0 (`FUNC-04`) |
| `fs list` | Работает; `-I '['` → exit 1 (совпадает с `Fs.md:86`); `--format csv` → exit 2 |
| `fs list --no-default-excludes --max-entries` | Работает |
| `fs write create` существующего | `file exists`, exit 1 |
| `fs write --create-dirs` через symlink наружу | **Каталоги создаются вне workspace** (`BUG-01`) |
| `fs write` абсолютный путь / `..` при `create_dirs` | Отклоняется |
| `fs patch --mode insert --line 1 --position after` на пустом файле | **panic, exit 101** (`BUG-02`) |
| `fs patch --position before` на пустом | OK (0 → 1 байт) |
| `fs patch` line 0 / 99 | `invalid argument`, exit 1 |
| `fs patch` CRLF-файл | line-range/delete/insert нормализуют CRLF→LF (`BUG-05`); old-string replace сохраняет CRLF |
| `fs delete .`/`..`/`/tmp` | Защищены |
| `fs search` | Deprecated stub (`FUNC-11`) |

**Дефекты:**
- `BUG-01` (CONFIRMED, **P0/P1**): `fs write --create-dirs` — `create_dirs` вызывает `create_dir_all(parent)` до `resolve_new` (`write.rs:55-76`), поэтому symlink-компонент в пути создаёт каталоги за пределами workspace. Воспроизведение: `mkdir -p /tmp/rtools-audit/fsws9 /tmp/rtools-audit/outside9; cd /tmp/rtools-audit/fsws9; ln -s /tmp/rtools-audit/outside9 link; rtools fs write link/a/b/c.txt --content hi --create-dirs` → `Permission denied: destination outside workspace`, exit 1, но `outside9/a/b` созданы. На `link/x.txt` (без промежуточных каталогов) `resolve_new` успевает отклонить (`outside10` пуст) — обход срабатывает при наличии вложенных каталогов. Если целевой каталог симлинка не существует, `create_dir_all` падает с `io error: File exists (os error 17)`.
- `BUG-02` (CONFIRMED, **P1**): `patch.rs:243:24` — `lines[idx..]` при `idx = lines.len()+1` (insert after на пустом файле): `range end index 1 out of range for slice of length 0`, exit 101; файл не изменён. Тест отсутствует.
- `BUG-05` (CONFIRMED, P2): `patch.rs:173-190,202-253,270-285` — line-range/delete/insert теряют `\r` (CRLF→LF); old-string replace сохраняет. Воспроизведено: `crlf.txt` `x\r\ny\r\n` → delete line 1 → `y\n`.
- `FUNC-04` (CONFIRMED, P3): `fs read` при `start_line > end_line` или за пределами файла возвращает пустой результат с `start_line/end_line = 0` вместо ошибки/эхо-параметров.
- `FUNC-11` (CONFIRMED, P3): `fs search` — deprecated stub, exit 0, ничего не делает.

---

## 8. Функциональный аудит домена `search`

**Проверено:** `text`, `files`, `symbols`, `references`.

| Сценарий | Результат |
|---|---|
| `search text` regex | Построчно (`search/text.rs:105-107`); `'['` → exit 1 (`regex error`) |
| `--context-before/--context-after` | В text-формате контекст не выводится; в JSON — `context_before/context_after` (`FUNC-06`) |
| `--format csv/ndjson` | exit 2 |
| `search files` | Позиционный аргумент — путь; паттерн только `--name`/`--extension`; работает |
| `search symbols` | AST только `.rs` (py/js/ts через regex); `main crates/rtools/src` → `main.rs:46:4:fn main` |
| `search references` | Работает (`ToolContext crates/rtools/src/context.rs`) |
| `--name-pattern` + позиционный SYMBOL | Позиционный SYMBOL игнорируется с warning (`FUNC-07`) |

**Дефекты:**
- `FUNC-06` (CONFIRMED, P3): контекстные строки выводятся только в JSON; text-формат не показывает `-C`.
- `FUNC-07` (CONFIRMED, P3): `--name-pattern` молча игнорирует позиционный `SYMBOL` (только warning в stderr).

---

## 9. Функциональный аудит домена `code`

**Проверено:** `analyze`, `diff`, `lint`, `format`.

| Сценарий | Результат |
|---|---|
| `code analyze` | `.rs` → AST (`syn`), `.py/.js/.ts` → regex; `analyze <file>` → exit 1 `not a directory`; `pyws` → `fn foo`, `fn bar` |
| `code diff` | Один позиционный `<PATH>` + `--base`/`--head` (не два позиционных); идентичные → пусто; без base/head → exit 1; text `@@ -1,2 +1,2 @@`; csv exit 2 |
| `code lint` (clippy) | `crates/rtools` → 0 diagnostics, 0.85 s; на `lintws` → 3 warnings, exit 0; `--kind bogus` → exit 1; `--kind python` в rust-каталоге → exit 1; нет манифеста → exit 1 |
| `code lint` (ruff/eslint) | Не установлены → `io error: No such file or directory` (`COMPAT-01`) |
| `code format` | **Неработоспособен** (`BUG-03`) |

**Дефекты:**
- `BUG-03` (CONFIRMED, **P1**): `code format` — несколько независимых дефектов, из-за которых успешный путь не работает:
  - (a) `code format src/main.rs --kind rustfmt` в `/tmp/rtools-audit/rustfmt_exp` → `error: exec error: io error: Not a directory (os error 20)`, exit 1 — `cwd` для `run_command` ставится равным `root`, когда root — файл (`format.rs:118-126`).
  - (b) `code format .` → `error: formatter exited with code 1 and produced no parseable diagnostics`, `formatted: false`, exit 1: при `auto` для Cargo-проекта `detect_format_kind` возвращает `rustfmt` (`format.rs:164-177`), `argv` = `rustfmt --edition 2021 --check .`, но `rustfmt --check <dir>` печатает `Error: ... is a directory` и exit 1 (проверено напрямую: `rustfmt --edition 2021 --check .` → `Error: /private/tmp/rtools-audit/fmtws is a directory`). `parse_rustfmt` (`format.rs:179-193`) к тому же ищет `" at line "`, а rustfmt печатает `Diff in /path:1:` (проверено: `rustfmt --edition 2021 --check src/main.rs` → `Diff in /private/tmp/rtools-audit/fmtws/src/main.rs:1:`), поэтому даже на корректном файле диагностика не парсится; ошибка формируется в `format.rs:140-155`.
  - (c) `--write` не работает по той же причине (b) → `formatted: false`.
  - (d) `--kind rust` → `invalid argument: unsupported format type: rust`, хотя help обещает `--kind auto|rust|python|node` (`detect_format_kind`, `format.rs:164-177`).
  - (e) `code format src/main.rs` (абсолютный путь к файлу) → `no Cargo.toml ... found`: `detect_format_kind` смотрит в каталог файла (`src`), а не в корень манифеста.
  - Тесты `tests/code_format.rs` — только 3 error-теста; успешный путь не покрыт (`TEST-03`).
- `COMPAT-01` (CONFIRMED, P2): ruff/eslint/prettier не проверяются на наличие до запуска — вместо понятного `not found` возвращается `io error: No such file or directory`.
- `FUNC-13` (CONFIRMED, P3): `code lint` возвращает exit 0 при наличии warning-диагностик (соответствует `summary.errors=0`), но не имеет флага `--deny-warnings`/строгого режима; `code analyze` принимает только каталог.

---

## 10. Функциональный аудит домена `exec`

**Проверено:** `command`, `build`, `test`, `check`.

| Сценарий | Результат |
|---|---|
| `exec command --allow-cmd sh -- /bin/sh -c ...` | Allowlist по basename — обходится (`SEC-05`) |
| `cwd` вне workspace | `path outside workspace` |
| Child exit 3 | JSON `exit_code: 3`, **exit code CLI = 0** (`BUG-04`) |
| Таймаут 1 с на `sleep 3` | `exit_code: 124`, `timed_out: true`, ~1.0 с |
| Таймаут 1 с на `sleep 4 & wait` | `duration_ms: 4015`, реально 4.02 с — потомок выживает (`BUG-06`) |
| `(sleep 4; echo x) &` | 4.01 с, `exit_code: 0`, stdout `x` — orphan держит pipe (`BUG-06`) |
| Env sanitize | Удаляются `AWS_/AZURE_/GOOGLE_/SSH_*`, `*_TOKEN`, `*_KEY`, `*_SECRET`, `GITHUB_TOKEN`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`; `MY_PASSWORD=supersecret` **доходит** (`SEC-06`) |
| `exec check --check lint --check format --check bogus` | Все `skipped: true`, `passed: true` (`FUNC-08`) |
| `exec check --check deps` | Всегда `passed` при `Ok(dependencies())` |
| `exec build --kind bogus` | exit 1 `unsupported build type` |

**Дефекты:**
- `BUG-04` (CONFIRMED, **P1**): `cli/exec.rs:140-149` (`print_command` → `ExitCode::SUCCESS`) — ненулевой `exit_code`/таймаут не влияют на код выхода CLI; CI/скрипты не увидят провал.
- `BUG-06` (CONFIRMED, **P1**): `execution/command.rs:107-113,120-121` — по таймауту убивается только прямой child (`child.kill()`), потомки остаются (PPID 1) и держат pipe; `out_handle.join()` ждёт закрытия pipe → команда висит до завершения потомков (зафиксировано 4018/6012 мс при `timeout=1`). Нужна process group (`setsid`/`killpg` на unix, Job Objects на Windows).
- `FUNC-08` (CONFIRMED, P2): `execution/check.rs:182-199` — `lint`/`format` всегда `skipped: true, passed: true` («deferred to P8»), неизвестные проверки — `skipped: true, passed: true`; итоговый `passed` = true, если все `passed` или `skipped`.
- `FUNC-09` (CONFIRMED, P3): `deps`-проверка в `exec check` всегда `passed`, если `dependencies()` вернул `Ok`; `timed_out` в отчёте всегда `false`.
- `SEC-05` (CONFIRMED, P2): `execution/policy.rs:8-25` — allowlist по basename: `--allow-cmd sh` разрешает `/bin/sh -c '...'` с произвольной командой; denylist — подстроки (`sudo` в `echo` → ложное срабатывание, но `/bin/sh -c 'rm -rf /'` при разрешённом `sh` не блокируется).
- `SEC-06` (CONFIRMED, P2): `execution/policy.rs:92-109` — sanitize не удаляет `*_PASSWORD`, `*_PASS`, `*_CREDENTIAL*`; `MY_PASSWORD=supersecret rtools exec command --allow-cmd sh -- sh -c 'echo $MY_PASSWORD'` → `supersecret`.

---

## 11. Функциональный аудит домена `git`

**Проверено:** `status`, `diff`, `log`, `blame`, `branch`, `changes`, `commit`, `merge` (policy), `ci`, `github` (mock), `repo`, `issue`, `branch management`, SHA-256 backend.

| Сценарий | Результат |
|---|---|
| `git status --format json` | `{branch,ahead,behind,clean,staged,unstaged,untracked}` |
| `git diff` text | **Невалидный unified diff**: `Fdiff --git ...`, `H@@ -1,2 +1,2 @@` (`BUG-07`) |
| `git diff --format json` | `{patch,truncated,files}`; `files` корректны |
| `git log` | `--limit` (не `-n`); JSON `{commits:[{hash,author,email,timestamp,message,parents}],count}` |
| `git blame` | Без `-L`; JSON `{lines:[{line,content,hash,author,email,timestamp}]}` |
| `git changes` | `{branch,ahead,behind,clean,files,staged_paths,unstaged_paths,untracked_paths,staged_patch,unstaged_patch,truncated}` |
| `git commit` | `--dry-run` (`hash:null`), пустое сообщение → exit 1, только staged, не-repo → exit 1; требует `GitWrite` в агентном контексте |
| `git branch` management | invalid/existing/dirty/current-delete/unmerged-delete/diverged/publish/bad-base/track-missing → exit 2 (совпадает с help); `publish` никогда не force-push; `delete --yes`/`--force --yes` |
| `git ci list/plan/init/run/history/report` | untrusted config → exit 2 без `--yes`; `--trust` пишет `.rtools/ci/trust/<sha256>.json`; traversal run id → `invalid argument` |
| `git ci run` | **Нет таймаута и изоляции** (`BUG-08`) |
| `security` stage | Без `cargo-audit` → `skipped`, `skipped_reason: "cargo-audit is not installed"` |
| SHA-256 repo | Fallback на CLI `git` (`git/backend.rs:69,94`) |
| `git pr merge` (mock) | Подтверждение обязательно; без `--yes` в не-TTY → exit 2 |

**Дефекты:**
- `BUG-07` (CONFIRMED, **P1**): `git/diff.rs:133` — `patch.push(line.origin())` добавляет символы `F`/`H`/` ` (из `git2::DiffLine::origin()`) в начало строк `diff --git` и `@@`; результат не парсится `git apply`/`patch`. Воспроизведено на `/tmp/rtools-audit/diffrepo`: `Fdiff --git a/f.txt b/f.txt\n...\nH@@ -1,2 +1,2 @@\n a\n-b\n+c\n`.
- `BUG-08` (CONFIRMED, **P2**): `git/ci/engine.rs:1105,1140,1183` — doc «enforce a timeout» и `docs/tools/git/ci.md` обещают таймаут/изоляцию/параллельность; фактически `child.wait_with_output()` без таймаута, `Command::new("sh")` в toplevel с полным env + `RTOOLS_CI*`, параллельность — реальная (threads).
- `BUG-09` (CONFIRMED, P3): `git ci` traversal run id корректно отклоняется; `git ci run --trust` пишет в `.rtools/ci/trust/` — приемлемо, но trust-хранилище без TTL/подписи.
- `FUNC-10` (CONFIRMED, P3): `git log` использует `--limit`, а не `-n` (несоответствие привычному git CLI, отражено в help).
- `SEC-07` (LIKELY, P3): `git commit` в CLI автоматически включает `GitWrite` (trusted context); агентный путь защищён (`git/agent.rs:296-297`, `Permissions::git_write()`).

---

## 12. Функциональный аудит домена `project`

**Проверено:** `scan`, `stats`, `anomalies`, `detect`, `structure`, `dependencies`, `tree` (alias), `symbols` (stub).

| Сценарий | Результат |
|---|---|
| `project scan` | `summary=true`, `max_depth=1`, `root_node.children` пуст даже с `--max-depth 2` (`BUG-10`) |
| `project scan --format csv/ndjson` | Работают |
| `project stats .` | Репо: 337 rust файлов, 129 214 LOC, 71 md; 3.52 s (`PERF-02`) |
| `project anomalies` | empty, duplicates по sha256, long lines, TODO/FIXME, missing final newline |
| `project detect/structure/dependencies` | Работают; требуют `--workspace` вне cwd |
| `project tree` | Alias `tree` |
| `project symbols` | `not yet implemented`, exit 2 (`FUNC-12`) |

**Дефекты:**
- `BUG-10` (CONFIRMED, P2): `project scan` при `--summary` (default `true`) не показывает top-level каталоги: `root_node.children` пуст даже при `--max-depth 2`; `scan` на repo: `children` = 0, `summary=true`.
- `FUNC-12` (CONFIRMED, P3): `project symbols` — stub, exit 2.
- `PERF-02` (CONFIRMED, P3): `project stats` 3.52 s на репозитории из-за `cl100k_base`.

---

## 13. Функциональный аудит домена `diagnostics`

**Проверено:** `errors`, `explain`, `health`.

| Сценарий | Результат |
|---|---|
| `diagnostics errors` | cargo check + clippy; `crates/rtools` 15.3 s → 0 errors; `--source bogus` → 0 errors, exit 0 (`FUNC-14`); путь вне workspace → `Permission denied` |
| `diagnostics explain` | `crates/rtools/src/filesystem/patch.rs 243` → `fn patch_insert (line 194, method regex)` + контекст; line 999999 → `line 999999 out of range 1..=298` |
| `diagnostics health` (text) | `structure_ok: false`, `has_tests: false`, `has_ci: true`, `git.is_repo: true`, **`git.clean: false`**, `deps.count: 0`, `formats.domains: 34` (`BUG-11`) |
| `diagnostics health --format json` | Ключи `config_files`, `dependencies`, `formats`, `git`, `has_ci`, `has_tests`, `last_checks`, `structure_ok` |

**Дефекты:**
- `BUG-11` (CONFIRMED, P2): `diagnostics/health.rs:111-112` — `clean: !is_repo`, `dirty_files: 0`: в git-репозитории всегда `git.clean: false` при `dirty_files: 0`. Документация называет `git.clean/dirty_files` заглушками; тесты `diagnostics_health.rs` не покрывают git-репо (`TEST-04`).
- `BUG-12` (CONFIRMED, P3): `health.rs:118-136` — `structure_ok`/`has_tests`/`deps.count` смотрят только корень; на workspace-корне с `crates/` → `structure_ok: false`, `has_tests: false`, `deps.count: 0`.
- `FUNC-14` (CONFIRMED, P3): `diagnostics errors --source bogus` → 0 errors, exit 0 (неизвестный source молча игнорируется).

---

## 14. Функциональный аудит GitHub-подсистемы

**Проверено через mock (`/tmp/rtools-audit/gh_server.py`) и чтение кода:** `git github check`, `repo info`, `issue list`, rate-limit, redirect, `parse_slug`, token handling, streaming client, `secrets.rs`, `releases/assets.rs`.

| Сценарий | Результат |
|---|---|
| `git github check` (без токена) | `Status: unauthenticated`, exit 0 |
| `git github check` rate-limit (403) | `✗ Token: invalid or rejected`, `Status: error`, exit 1 |
| `git repo info --repo o/r` | OK |
| `git issue list` text/json | OK |
| 403 rate limit | `error: GitHub rate limit exceeded (403); retry after 1s` |
| Redirect 302 на чужой хост | `GitHub network error`; токен не утёк |
| `--repo "../evil"` | Проходит `parse_slug` (`SEC-02`) |
| `urlencode_path_segment` | `/` → `%2F`, реального traversal в URL нет |
| `releases/assets.rs` download | `asset.name` санитизируется через `file_name()`, bounded по `max_bytes`, проверяет sha256/size; `output_dir` не ограничен workspace (`SEC-11`) |
| `secrets.rs` | Hand-rolled XChaCha20-Poly1305/X25519/BLAKE2b; RNG `/dev/urandom` только unix, fallback time+pid на non-unix (`SEC-04`); нет zeroize plaintext/ephemeral key; 5 non-test `unwrap()` (`SEC-10`) |

**Дефекты:**
- `SEC-02` (CONFIRMED, POTENTIAL, P2): `github/repo.rs:41-59` `parse_slug` не валидирует `..`/спецсимволы — `--repo "../evil"` проходит; `urlencode_path_segment` (`issue.rs:953`) экранирует `/`, поэтому реального path traversal в запросах не возникает, но валидация slug отсутствует.
- `SEC-03` (LIKELY, P2): `github/client.rs:71-78,188-203` — `build_streaming_client` без общего timeout и с дефолтной redirect policy reqwest (до 10); `is_trusted_url` применяется к `upload_url` и Link-пагинации, но не к HTTP-редиректам. Токен при 302 на чужой хост не утёк (проверено), но защита зависит от поведения reqwest (заголовок `Authorization` снимается при смене хоста).
- `SEC-08` (CONFIRMED, P3): `github/client.rs:85,139` — токен копируется в `GitHubClient` как `Option<String>` (`Some(token.to_string())`), теряя `SecretString`-обёртку и zeroize-on-drop.
- `SEC-04` (LIKELY, P2): `github/actions/secrets.rs:848-870` — `random_bytes_32` на non-unix использует время+pid (слабый RNG); нет zeroize открытых данных/эфемерного ключа (только комментарий `secrets.rs:17`).
- `SEC-10` (CONFIRMED, P3): 5 non-test `unwrap()` в `secrets.rs` (строки 158, 188, 512, 838, 890) — формальное нарушение правила «No unwrap/panic in non-test» (`docs/tools/README.md`); риск низкий (после проверок `is_empty`/фиксированных срезов).

---

## 15. Архитектура и качество кода

**Наблюдения:**
- Чёткое разделение: CLI-слой (`cli/*`) → доменные функции → `ToolContext`/`WorkspaceSecurity`/`ShellPolicy`; 34 агентных инструмента через `AgentTool`.
- **Дублирование логики**: `cli/github.rs` (3156 строк), `cli/git.rs` (2989), `cli/pr.rs` (1765), `cli/actions.rs` (1327) содержат повторяющиеся парсеры/форматтеры; `fs`/`tree`/`search` повторяют exclude/include-обработку.
- **Политика безопасности размазана**: `WorkspaceSecurity::resolve_new` не используется в `write.rs` до `create_dir_all` (`BUG-01`); `exec` allowlist/denylist в `policy.rs` не покрывает shell-обёртки; `git ci` обходит `ShellPolicy` (`Command::new("sh")`).
- **Обработка ошибок непоследовательна**: `code format` теряет диагностики rustfmt (`BUG-03`), `exec` не пробрасывает exit code (`BUG-04`), `diagnostics health` возвращает заглушки (`BUG-11`).
- **Зависимости**: `ignore 0.4` подключён, но `tree` реализует собственный обход `.gitignore`; `zeroize` отсутствует в `rtools`; `secrecy` используется только для конфига, но не для клиента.

| ID | Название | Категория | Приоритет | Статус | Файл:строка |
|---|---|---|---|---|---|
| ARCH-01 | Дублирование CLI-парсеров и форматтеров в крупных `cli/*.rs` | ARCH | P3 | CONFIRMED | `cli/github.rs`, `cli/git.rs`, `cli/pr.rs`, `cli/actions.rs` |
| ARCH-02 | Политика workspace/shell реализована в нескольких местах и обходится (`write.rs`, `ci/engine.rs`) | ARCH | P2 | CONFIRMED | `filesystem/write.rs:55-76`, `git/ci/engine.rs:1140` |
| ARCH-03 | `rtools_inspect.sh` зависит от `PATH`-версии `rtools` и смешивает stdout/stderr | ARCH | P3 | LIKELY | `scripts/rtools_inspect.sh` |
| ARCH-04 | `rtools_audit.sh` требует `python3` и не валидирует JSON при `append_json` | ARCH | P3 | CONFIRMED | `scripts/rtools_audit.sh` |

---

## 16. Безопасность

Подробно — в `SECURITY_AUDIT.md`. Сводка:

| ID | Название | Приоритет | Статус |
|---|---|---|---|
| SEC-01 | `fs write --create-dirs` создаёт каталоги вне workspace через symlink | P0/P1 | CONFIRMED |
| SEC-02 | `parse_slug` не валидирует `..`/спецсимволы | P2 | CONFIRMED (POTENTIAL impact) |
| SEC-03 | Streaming HTTP-клиент без общего timeout/redirect-политики | P2 | LIKELY |
| SEC-04 | Слабый RNG fallback на non-unix + отсутствие zeroize в `secrets.rs` | P2 | LIKELY |
| SEC-05 | `exec` allowlist по basename обходится shell-обёрткой | P2 | CONFIRMED |
| SEC-06 | Env sanitize не удаляет `*_PASSWORD`/`*_PASS` | P2 | CONFIRMED |
| SEC-07 | CLI `git commit` автоматически включает `GitWrite` | P3 | LIKELY |
| SEC-08 | Токен GitHub хранится как `String` в `GitHubClient` | P3 | CONFIRMED |
| SEC-09 | `git ci` запускает `sh -c` в toplevel с полным env, без изоляции | P2 | CONFIRMED |
| SEC-10 | 5 non-test `unwrap()` в `secrets.rs` | P3 | CONFIRMED |
| SEC-11 | `releases` download `output_dir` не ограничен workspace | P3 | POTENTIAL |

---

## 17. Производительность

Замеры `/usr/bin/time -p` (единичные):

| Команда | Время | Примечание |
|---|---:|---|
| `tree crates/rtools --summary` (cl100k) | 2.01 s | vs `--tokenizer approx` 0.05 s |
| `tree . --summary` (cl100k) | 3.52 s | vs approx 0.08 s |
| `tree crates/rtools --format json` | 2.24 s | text 3.04 s |
| `project stats .` | 3.52 s | cl100k |
| `code analyze --workspace . crates/rtools` | 1.11 s | |
| `search symbols --workspace .` | 1.55 s | |
| `search text "fn main" .` | 0.07 s | |
| `code lint crates/rtools` | 0.85 s | clippy |
| `diagnostics errors crates/rtools` | 15.3 s | cargo check + clippy |
| `exec check --check build` | 24.8 s | cargo build |

| ID | Название | Категория | Приоритет | Статус | Файл:строка |
|---|---|---|---|---|---|
| PERF-01 | `cl100k_base` — узкое место `tree`/`project stats` (2–3.5 s, ~40× от approx) | PERF | P2 | CONFIRMED | `filesystem/tree/scanner.rs`, `project/stats.rs` |
| PERF-02 | `project stats` 3.52 s на репозитории | PERF | P3 | CONFIRMED | `project/stats.rs` |
| PERF-03 | `diagnostics errors` 15.3 s (двойной прогон cargo check+clippy) | PERF | P3 | CONFIRMED | `diagnostics/errors.rs` |
| PERF-04 | `exec check --check build` 24.8 s | PERF | P3 | CONFIRMED | `execution/check.rs` |

---

## 18. Тестирование

- `cargo test -p rtools --tests`: 1260 passed, 0 failed, 0 ignored (49 бинарей).
- 199 unit-тестов в `src` (30 файлов с `#[cfg(test)]`), 1061 integration.
- 159 help-снапшотов; `cli_dispatcher.rs` — 70 тестов.
- Пробелы: `code_format` — только 3 error-теста (нет успешного пути, `BUG-03` не пойман); `diagnostics_health` не покрывает git-репо (`BUG-11`); `fs_write` не покрывает symlink-escape (`BUG-01`); `fs_patch` не покрывает insert-after на пустом (`BUG-02`); `exec_command` не покрывает таймаут с потомками (`BUG-06`) и exit code CLI (`BUG-04`); `git_diff` не проверяет валидность unified diff (`BUG-07`); `git_ci` не проверяет таймаут/изоляцию (`BUG-08`); `project_scan` не проверяет `children` (`BUG-10`); `exec_check` не проверяет неизвестные проверки (`FUNC-08`).

Подробно — в `TEST_COVERAGE_AUDIT.md`.

| ID | Название | Категория | Приоритет | Статус | Файл:строка |
|---|---|---|---|---|---|
| TEST-01 | `rtools_audit.sh` проверяет только `--help`, не поведение | TEST | P3 | CONFIRMED | `scripts/rtools_audit.sh` |
| TEST-02 | `fs_write`/`fs_patch` не покрывают symlink-escape и panic | TEST | P1 | CONFIRMED | `tests/fs_write.rs`, `tests/fs_patch_delete.rs` |
| TEST-03 | `code_format` — только 3 error-теста, успешный путь не покрыт | TEST | P1 | CONFIRMED | `tests/code_format.rs` |
| TEST-04 | `diagnostics_health` не покрывает git-репозиторий | TEST | P2 | CONFIRMED | `tests/diagnostics_health.rs` |
| TEST-05 | `git_diff`/`git_ci`/`exec_command` не проверяют валидность diff, таймаут, exit code | TEST | P2 | CONFIRMED | `tests/git_status_diff.rs`, `tests/git_ci.rs`, `tests/exec_command.rs` |

---

## 19. Кроссплатформенность

- `cfg(unix)`/`cfg(windows)` — всего 6 вхождений в 4 файлах (`github/config.rs:211`, `actions/secrets.rs:851`, `branch/synchronization.rs:312,318,405`, `ci/engine.rs:27`).
- `git ci` использует `Command::new("sh")` (`ci/engine.rs:1140`) без `cfg(windows)` — на Windows без sh не заработает (`COMPAT-02`).
- `secrets.rs` RNG fallback на non-unix (time+pid) — слабая криптостойкость (`COMPAT-03`/`SEC-04`).
- `execution/command.rs` убивает только прямой child (`child.kill()`), без process group / Job Objects (`COMPAT-04`/`BUG-06`).
- `git/cli_backend.rs`, `branch/management/*.rs` спавнят `git` напрямую (нужен git в PATH) — приемлемо, но не документировано (`COMPAT-05`).
- Windows-сборка не проверялась (UNVERIFIED).

| ID | Название | Категория | Приоритет | Статус | Файл:строка |
|---|---|---|---|---|---|
| COMPAT-01 | ruff/eslint/prettier не проверяются на наличие — `io error` вместо `not found` | COMPAT | P2 | CONFIRMED | `code/lint.rs`, `code/format.rs` |
| COMPAT-02 | `git ci` запускает `sh -c` без Windows-ветки | COMPAT | P2 | LIKELY | `git/ci/engine.rs:1140` |
| COMPAT-03 | Слабый RNG fallback на non-unix | COMPAT | P2 | LIKELY | `github/actions/secrets.rs:848-870` |
| COMPAT-04 | Таймаут без process group/Job Objects | COMPAT | P1 | CONFIRMED | `execution/command.rs:107-121` |
| COMPAT-05 | Прямой спавн `git` без проверки/документации | COMPAT | P3 | LIKELY | `git/cli_backend.rs` |

---

## 20. Документация

| ID | Название | Категория | Приоритет | Статус | Файл:строка |
|---|---|---|---|---|---|
| DOC-01 | `Tree.md` ссылается на `fs.tree` вместо `filesystem.tree` | DOC | P2 | CONFIRMED | `docs/tools/Tree.md:3,140` |
| DOC-02 | `Tree.md:24`/help обещают `.ignore`/global gitignore, `Tree.md:181` признаёт ограничение | DOC | P2 | CONFIRMED | `docs/tools/Tree.md:24,181`, `help_tree.txt`, `cli/tree.rs:56`, `report.rs:53` |
| DOC-03 | `project.tree` не существует (упоминается в `fs.list` description и `docs/tools/README.md`) | DOC | P2 | CONFIRMED | `filesystem/agent.rs:74-76`, `docs/tools/README.md:3` |
| DOC-04 | `Code.md`/`help_code_format.txt` обещают рабочий `code format`/`--write`/`--kind rust\|python\|node`/exit 0/1/2 | DOC | P1 | CONFIRMED | `docs/tools/Code.md:184,189,219-224`, `help_code_format.txt` |
| DOC-05 | `Exec.md:26` обещает SIGKILL/`timed_out=true`/`exit_code=124`; фактически потомки выживают | DOC | P1 | CONFIRMED | `docs/tools/Exec.md:26`, `execution/command.rs:107-121` |
| DOC-06 | `git/ci.md`/help обещают изоляцию и таймаут; фактически их нет | DOC | P2 | CONFIRMED | `docs/tools/git/ci.md`, `git/ci/engine.rs:1105,1140,1183` |
| DOC-07 | `docs/tools/README.md` «No unwrap/panic in non-test» — нарушено (`patch.rs:243`, 5 `unwrap` в `secrets.rs`) | DOC | P2 | CONFIRMED | `docs/tools/README.md`, `filesystem/patch.rs:243`, `github/actions/secrets.rs:158,188,512,838,890` |
| DOC-08 | `diagnostics.health` docs называют `git.clean/dirty_files` заглушками; фактически `clean=!is_repo` | DOC | P2 | CONFIRMED | `docs/tools/Diagnostics.md`, `diagnostics/health.rs:111-112` |
| DOC-09 | `docs-lint.sh` ложный WARN `--i--exclude` из ссылок-якорей; `--strict` → exit 1 | DOC | P3 | CONFIRMED | `scripts/docs-lint.sh`, `docs/tools/Fs.md:72,86`, `Search.md:110,137,165` |

Прочее: `docs/tools/README.md:31` («Итого — 34 инструмента») соответствует `register_default_tools`; ссылки `docs/tools/git/*.md` нижнего регистра существуют; `docs/README.md` раздел Audits ссылается на `docs/audits/*` (старые отчёты, не затрагивались).

---

## 21. Недостающие возможности

| ID | Название | Категория | Приоритет | Статус | Файл:строка |
|---|---|---|---|---|---|
| FEATURE-01 | `project symbols` не реализован (stub, exit 2) | FEATURE | P2 | CONFIRMED | `cli/project.rs`, `help_project_symbols.txt` |
| FEATURE-02 | `fs search` — deprecated stub, не делегирует в `search text` | FEATURE | P3 | CONFIRMED | `cli/fs.rs` |
| FEATURE-03 | `git actions` не имеет `list` (только `workflows/runs/jobs/...`) | FEATURE | P3 | CONFIRMED | `cli/actions.rs` |
| FEATURE-04 | Нет `--format csv/ndjson` для `fs list`, `search`, `code`, `exec`, `project` (кроме `scan`) | FEATURE | P3 | CONFIRMED | `cli/mod.rs:29-42` |
| FEATURE-05 | `exec check` не реализует `lint`/`format` (deferred to P8) | FEATURE | P2 | CONFIRMED | `execution/check.rs:182-189` |
| FEATURE-06 | `code lint` не имеет строгого режима (`--deny-warnings`) и не различает warning/error в exit code | FEATURE | P3 | CONFIRMED | `code/lint.rs` |
| FEATURE-07 | `code format` не поддерживает `--kind rust` и `--write` (см. `BUG-03`) | FEATURE | P1 | CONFIRMED | `code/format.rs:164-193` |
| FEATURE-08 | `tree` не использует `ignore` crate: нет `.ignore`, global gitignore, `.git/info/exclude` | FEATURE | P2 | CONFIRMED | `filesystem/tree/scanner.rs:712-734` |
| FEATURE-09 | `exec` не поддерживает process-group kill/Job Objects | FEATURE | P1 | CONFIRMED | `execution/command.rs:107-121` |
| FEATURE-10 | `git ci` не имеет таймаута/изоляции/env-scrubbing | FEATURE | P2 | CONFIRMED | `git/ci/engine.rs:1140-1183` |
| FEATURE-11 | `diagnostics health` не вычисляет реальное состояние git (dirty files) и не рекурсирует структуру | FEATURE | P2 | CONFIRMED | `diagnostics/health.rs:90-136` |
| FEATURE-12 | `fs patch` не сохраняет CRLF при line-range/delete/insert | FEATURE | P2 | CONFIRMED | `filesystem/patch.rs:173-190,202-285` |

---

## 22. Сводный реестр находок

> **Статусы в таблицах ниже** — результат аудита (до ремедиации), сохранены без изменений.
> **Статусы после ремедиации** — в отдельной таблице «Статусы после ремедиации» в конце этого раздела и в `REMEDIATION_REPORT.md` (детали, тесты, остаточные риски).

### P0
| ID | Название | Статус | Файл:строка |
|---|---|---|---|
| SEC-01 / BUG-01 | `fs write --create-dirs` создаёт каталоги вне workspace через symlink | CONFIRMED | `filesystem/write.rs:55-76` |

### P1
| ID | Название | Статус | Файл:строка |
|---|---|---|---|
| BUG-02 | `fs patch` panic (exit 101) insert-after на пустом файле | CONFIRMED | `filesystem/patch.rs:243:24` |
| BUG-03 | `code format` неработоспособен (парсинг rustfmt, cwd, `--kind rust`, `--write`) | CONFIRMED | `code/format.rs:118-126,140-193` |
| BUG-04 | `exec command/build/test/check` всегда exit 0 | CONFIRMED | `cli/exec.rs:140-149` |
| BUG-06 | `exec` таймаут не убивает потомков, блокируется на pipe | CONFIRMED | `execution/command.rs:107-121` |
| BUG-07 | `git diff` невалидный unified diff (`F`/`H` префиксы) | CONFIRMED | `git/diff.rs:133` |
| DOC-04 | `Code.md`/help обещают рабочий `code format` | CONFIRMED | `docs/tools/Code.md:184-224` |
| DOC-05 | `Exec.md` обещает SIGKILL/таймаут | CONFIRMED | `docs/tools/Exec.md:26` |
| TEST-02 | Нет тестов на symlink-escape и panic | CONFIRMED | `tests/fs_write.rs`, `tests/fs_patch_delete.rs` |
| TEST-03 | `code_format` только error-тесты | CONFIRMED | `tests/code_format.rs` |
| COMPAT-04 | Таймаут без process group | CONFIRMED | `execution/command.rs:107-121` |
| FEATURE-07 | `code format` не поддерживает `--kind rust`/`--write` | CONFIRMED | `code/format.rs:164-193` |
| FEATURE-09 | Нет process-group kill | CONFIRMED | `execution/command.rs:107-121` |

### P2
| ID | Название | Статус |
|---|---|---|
| SEC-02 | `parse_slug` без валидации | CONFIRMED |
| SEC-03 | Streaming client без timeout/redirect policy | LIKELY |
| SEC-04 | Слабый RNG + нет zeroize в `secrets.rs` | LIKELY |
| SEC-05 | `exec` allowlist обходится shell-обёрткой | CONFIRMED |
| SEC-06 | Env sanitize не удаляет `*_PASSWORD` | CONFIRMED |
| SEC-09 | `git ci` без изоляции/env-scrubbing | CONFIRMED |
| BUG-05 | `fs patch` теряет CRLF | CONFIRMED |
| BUG-08 | `git ci` без таймаута/изоляции | CONFIRMED |
| BUG-10 | `project scan --summary` не показывает top-level каталоги | CONFIRMED |
| BUG-11 | `diagnostics health` `git.clean=!is_repo` | CONFIRMED |
| BUG-12 | `diagnostics health` `structure_ok`/`has_tests`/`deps.count` смотрят только корень | CONFIRMED |
| FUNC-01 | `tree` учитывает только локальный `.gitignore` | CONFIRMED |
| FUNC-08 | `exec check` bogus/lint/format → skipped+passed | CONFIRMED |
| FUNC-09 | `exec check` `deps` всегда passed, `timed_out` всегда false | CONFIRMED |
| PERF-01 | `cl100k_base` — узкое место | CONFIRMED |
| ARCH-02 | Политика workspace/shell обходится | CONFIRMED |
| TEST-04 | `diagnostics_health` без git-репо | CONFIRMED |
| TEST-05 | Нет тестов на diff/таймаут/exit code | CONFIRMED |
| DOC-01, DOC-02, DOC-03, DOC-06, DOC-07, DOC-08 | Расхождения документации | CONFIRMED |
| COMPAT-01 | ruff/eslint не проверяются на наличие | CONFIRMED |
| COMPAT-02 | `sh -c` без Windows-ветки | LIKELY |
| COMPAT-03 | Слабый RNG non-unix | LIKELY |
| FEATURE-01, FEATURE-05, FEATURE-08, FEATURE-10, FEATURE-11, FEATURE-12 | Недостающие возможности | CONFIRMED |

### P3
| ID | Название | Статус |
|---|---|---|
| SEC-07 | CLI `git commit` включает `GitWrite` | LIKELY |
| SEC-08 | Токен GitHub как `String` | CONFIRMED |
| SEC-10 | 5 non-test `unwrap()` в `secrets.rs` | CONFIRMED |
| SEC-11 | `releases` `output_dir` не ограничен workspace | POTENTIAL |
| FUNC-04 | `fs read` при `start_line > end_line`/за пределами файла → пустой результат, 0/0 | CONFIRMED |
| FUNC-06 | `search text` контекст только в JSON | CONFIRMED |
| FUNC-07 | `--name-pattern` игнорирует позиционный SYMBOL | CONFIRMED |
| FUNC-10 | `git log` использует `--limit`, не `-n` | CONFIRMED |
| FUNC-11 | `fs search` — deprecated stub | CONFIRMED |
| FUNC-12 | `project symbols` — stub, exit 2 | CONFIRMED |
| FUNC-13 | `code lint` exit 0 при warning-диагностиках, нет строгого режима | CONFIRMED |
| FUNC-14 | `diagnostics errors --source bogus` → 0 errors, exit 0 | CONFIRMED |
| BUG-09 | `git ci` trust-хранилище без TTL/подписи | CONFIRMED |
| PERF-02 | `project stats` 3.52 s | CONFIRMED |
| PERF-03 | `diagnostics errors` 15.3 s | CONFIRMED |
| PERF-04 | `exec check --check build` 24.8 s | CONFIRMED |
| ARCH-01 | Дублирование CLI-парсеров/форматтеров | CONFIRMED |
| ARCH-03 | `rtools_inspect.sh` зависит от PATH-версии, смешивает потоки | LIKELY |
| ARCH-04 | `rtools_audit.sh` требует `python3`, не валидирует JSON | CONFIRMED |
| TEST-01 | `rtools_audit.sh` только help | CONFIRMED |
| DOC-09 | Ложный WARN `docs-lint.sh` | CONFIRMED |
| COMPAT-05 | Прямой спавн `git` | LIKELY |
| FEATURE-02, FEATURE-03, FEATURE-04, FEATURE-06 | Мелкие пробелы | CONFIRMED |

### Статусы после ремедиации

> Сводка на 2026-12-20 (после Sprint 1–4). Полные блоки по каждой находке (первопричина, исправление, файлы, тесты, результат, остаточный риск) — в `REMEDIATION_REPORT.md`. Статусы «до» из таблиц выше не изменялись.

| ID | Приоритет | Статус после | Кратко |
|---|---|---|---|
| SEC-01 / BUG-01 | P0/P1 | **FIXED** | `resolve_new_creating` + пошаговое создание каталогов; `tests/fs_write.rs` (7 новых тестов) |
| BUG-02 | P1 | **FIXED** | клампинг `idx` в `patch_insert`; `tests/fs_patch_delete.rs::test_patch_insert_after_empty_file`, `test_patch_insert_line_bounds` |
| BUG-03 / FEATURE-07 / COMPAT-01 | P1/P1/P2 | **FIXED** | `code/format.rs` переписан; `tests/code_format.rs` (6 тестов) |
| BUG-04 | P1 | **FIXED** | `command_exit_code` в `cli/exec.rs`; `tests/cli_dispatcher.rs::test_exec_propagates_exit_code`, `tests/exec_command.rs::test_exec_propagates_exit_code` |
| BUG-05 / FEATURE-12 (CRLF) | P2 | **FIXED** | `detect_eol`/`split_lines`/`join_lines`; `tests/fs_patch_delete.rs::test_patch_preserves_crlf` |
| BUG-06 / COMPAT-04 / FEATURE-09 | P1/P1/P1 | **FIXED** | process group + kill дерева + неблокирующий сбор вывода; `tests/exec_command.rs::test_exec_timeout_kills_process_tree` |
| BUG-07 | P1 | **FIXED** | заголовки diff без префиксов; `tests/git_status_diff.rs::test_git_diff_is_valid_unified_diff`, `test_git_diff_empty_file_changes_are_valid` |
| BUG-08 / SEC-09 / DOC-06 | P2/P2/P2 | **PARTIALLY_FIXED / MITIGATED** | таймаут этапа, kill дерева, очистка env, `timed_out`; нет ФС/сетевой песочницы; `tests/git_ci.rs::test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets` |
| BUG-10 | P2 | **FIXED** | top-level `children` + `omitted_nodes`; unit-тесты `project::scan::tests` |
| BUG-11 / DOC-08 | P2 | **FIXED** | `git.clean` по реальному статусу; `tests/diagnostics_health.rs::test_diagnostics_health_git_clean`, `test_diagnostics_health_git_subdir_of_repo` |
| FUNC-01 / FEATURE-08 | P2 | **FIXED** | собственные `IgnoreLayer` (`.ignore`, `.git/info/exclude`, родительские и глобальный gitignore, `core.excludesFile`); `tests/tree_fs.rs` (4 новых теста) |
| FUNC-08 / FUNC-09 / FEATURE-05 | P2 | **FIXED** | `lint`/`format`/`deps`, неизвестная проверка → `passed:false`, `timed_out` = OR; `tests/exec_check.rs` (2 новых теста) |
| FEATURE-10 | P2 | **PARTIALLY_FIXED** | `git ci`: таймаут stage + kill дерева + очистка env + `timed_out`; нет ФС/сетевой песочницы |
| FEATURE-11 | P2 | **PARTIALLY_FIXED** | git-часть `diagnostics health` исправлена (BUG-11 FIXED); рекурсивная структура/deps — OPEN как BUG-12 |
| SEC-02 | P2 | **FIXED** | `is_valid_slug_part`; unit-тест `github::repo` |
| SEC-03 | P2 | **FIXED** | единая redirect-политика + timeout streaming-клиента; `tests/github_issues.rs` (3 новых теста) |
| SEC-04 / COMPAT-03 | P2 | **FIXED** | `getrandom::fill` без fallback + `Zeroizing`; unit-тесты `github::actions::secrets` |
| SEC-05 / ARCH-02 | P2 | **FIXED** | канонизация allowlist, запрет shell/wrapper-обёрток; `tests/exec_command.rs::policy_security` |
| SEC-06 | P2 | **FIXED** | расширенный env sanitize; `tests/exec_command.rs::policy_security::test_exec_env_sanitize_extra_secrets` |
| SEC-10 | P3 | **FIXED** | `unwrap()` → `expect("invariant: ...")` |
| SEC-11 | P3 | **FIXED (CLI)** | пути GitHub-команд ограничены workspace; негативные CLI-тесты в `github_{releases,actions,issues,pr}_cli` |
| DOC-04 / DOC-05 | P1 | **FIXED** | `docs/tools/Code.md`, `docs/tools/Exec.md`, help-снапшот |
| DOC-06 | P2 | **PARTIALLY_FIXED** | `docs/tools/git/ci.md` синхронизирована (таймаут/env/модель доверия); песочницы нет |
| DOC-08 | P2 | **FIXED** | `docs/tools/Diagnostics.md` |
| TEST-02 | P1 | **FIXED** | `tests/fs_write.rs`, `tests/fs_patch_delete.rs` |
| TEST-03 | P1 | **FIXED** | `tests/code_format.rs` |
| TEST-04 | P2 | **FIXED** | `tests/diagnostics_health.rs` |
| TEST-05 | P2 | **FIXED** | `tests/git_status_diff.rs`, `tests/git_ci.rs`, `tests/exec_command.rs` |
| SEC-07 | P3 | OPEN (by design) | документированная граница CLI=trusted |
| SEC-08 | P3 | OPEN | вне плана спринтов |
| Все остальные (BUG-09, BUG-12, FUNC-04/06/07/10–14, PERF-01–04, ARCH-01/03/04, TEST-01, DOC-01–03/07/09, COMPAT-02/05, FEATURE-01–04/06) | P2/P3 | **OPEN** | не входили в план ремедиации Sprint 1–4 |

## 23. Roadmap (кратко)

Полная версия — в `ROADMAP.md`.

**Sprint 0 (P0/P1, блокеры):**
1. `SEC-01/BUG-01` — перенести `create_dir_all` после проверки каждого компонента пути (или использовать `resolve_new` + `create_dir_all` только по канонизированному пути внутри workspace).
2. `BUG-02` — граничная проверка `idx` в `patch_insert` + тест.
3. `BUG-03` — починить `code format`: `cwd` = каталог манифеста, парсинг `Diff in ...:line:`, поддержка `--kind rust`, `--write`, тесты успешного пути.
4. `BUG-07` — `git/diff.rs:133`: не добавлять `origin()` в заголовочные строки; тест валидности patch.
5. `BUG-06/COMPAT-04` — process group kill + тест с фоновым потомком.
6. `BUG-04` — пробрасывать `exit_code`/таймаут в `ExitCode` CLI.
7. `DOC-04/DOC-05` — синхронизировать документацию с реальностью (или наоборот после фиксов).

**Sprint 1 (P2, безопасность/корректность):**
- `SEC-05/SEC-06` — нормализовать allowlist (resolve realpath + запрет shell-метасимволов при не-shell allowlist), расширить sanitize (`*_PASSWORD`, `*_PASS`, `*_CREDENTIAL*`).
- `SEC-03/SEC-08` — единый HTTP-клиент с timeout и redirect policy, хранить токен как `SecretString`.
- `SEC-04` — `getrandom`/`OsRng` на всех ОС, zeroize.
- `SEC-09/BUG-08` — таймаут и изоляция в `git ci` (или честно задокументировать).
- `BUG-05` — сохранять CRLF.
- `BUG-10/BUG-11/FUNC-01` — `project scan` children, `health` git, `tree` через `ignore`.
- `FUNC-08` — неизвестные/нереализованные проверки → `passed: false`/ошибка.

**Sprint 2 (P2/P3, производительность и тесты):**
- `PERF-01` — ленивая/батчевая токенизация или кэш; `approx` по умолчанию для больших деревьев.
- `TEST-02..05` — регрессионные тесты на все P0/P1 находки.
- `COMPAT-01/02` — проверка наличия инструментов, Windows-ветка.
- `DOC-01..03,06..09` — исправить ссылки и `docs-lint.sh`.
- `FEATURE-01..06, 11, 12` — `project symbols`, `fs search` delegation, `actions list`, `exec check lint/format`, `code lint --deny-warnings`, форматы.

---

## 24. Заключение

`rtools 0.1.7` — зрелый по объёму и покрытию тестами инструмент (169 команд, 1260 тестов, чистые clippy/fmt), но **не готов к использованию в агентных/автоматизированных сценариях без исправления P0/P1-дефектов**: побег `fs write --create-dirs` за пределы workspace, panic в `fs patch`, неработоспособный `code format`, невалидный `git diff`, зависающий таймаут `exec` и всегда-нулевой exit code `exec`. Документация в нескольких местах (Tree, Code, Exec, ci, Diagnostics, README) расходится с фактическим поведением.

**Рекомендация:** выполнить Sprint 0 из `ROADMAP.md` до релиза/включения в CI, затем Sprint 1 (безопасность) и Sprint 2 (производительность/тесты/документация).

---

## 25. Приложения

- `COMMAND_MATRIX.md` — 169 команд: домен, подкоманда, аргументы, `--workspace`/пути, форматы, коды выхода, агентный инструмент, статус проверки.
- `SECURITY_AUDIT.md` — детальный разбор SEC-01..SEC-11 + threat model.
- `TEST_COVERAGE_AUDIT.md` — покрытие по модулям, пробелы, предложенные тесты.
- `ROADMAP.md` — приоритизированный план с оценками.
- `AUDIT_PROGRESS.md` — методология, что проверено/не проверено, окружение.
