# `rtools git ci` — локальный CI-движок

Локальный CI-движок `rtools git ci`: этапы и команды в `.github/ci.toml` (или встроенные
дефолты), планирование, запуск (очищенное окружение без секретов, лимит времени этапа,
собственная process group и убийство дерева процессов по таймауту) и параллельность,
история прогонов и отчёты, безопасная работа с недоверенной конфигурацией и
опциональная интеграция с `rtools git merge`.

Всё выполняется **локально**: без GitHub API, без auto-commit и без push. История
прогонов — `.rtools/ci/runs/<run_id>/` (`run.json` + логи этапов). Персистентные
гранты доверия — `.rtools/ci/trust/<sha256>.json`.

Аудит реализации: [`docs/audits/CI_ENGINE.md`](../../audits/CI_ENGINE.md).

## Быстрый старт

```bash
rtools git ci init                 # записать .github/ci.toml с дефолтами
rtools git ci list                 # этапы + состояние доверия (read-only)
rtools git ci plan                 # план запуска: порядок, уровни, зависимости
rtools git ci                      # запустить все enabled-этапы (= `ci run`)
rtools git ci run test             # один этап (+ транзитивные зависимости)
rtools git ci run format,check,clippy --jobs 2
rtools git ci run --offline --verbose
rtools git ci run --dry-run        # показать план, ничего не выполнять
rtools git ci history --limit 10   # история прогонов (новые сверху)
rtools git ci report <RUN_ID>      # отчёт по прогону
```

## Этапы

Встроенные этапы (действуют, пока этап не переопределён в `[stages.<name>]`):

| Этап | Заголовок | Команда | Зависит от | По умолчанию |
|---|---|---|---|---|
| `format` | Format | `cargo fmt --all -- --check` | — | enabled |
| `check` | Check | `cargo check --workspace --all-targets` | — | enabled |
| `clippy` | Clippy | `cargo clippy --workspace --all-targets -- -D warnings` | `check` | enabled |
| `test` | Tests | `cargo test --workspace --no-fail-fast` | — | enabled |
| `docs` | Docs | `cargo doc --workspace --no-deps` | — | enabled |
| `security` | Security | `cargo audit` | — | disabled; `skipped` с причиной `cargo-audit is not installed`, если `cargo-audit` не найден в `PATH` |
| `custom` | — | пользовательская команда | — | только при наличии `[stages.custom]` |

Свой этап добавляется секцией `[stages.<name>]` с обязательным `command` (имя этапа:
`[A-Za-z0-9_-]+`; другие символы — ошибка конфигурации). `depends_on = [...]` — необязательное
дополнительное поле: зависимость запускается раньше, при её падении зависимый этап получает
`blocked` (`dependency <name> did not pass`). Циклы и неизвестные зависимости — ошибка
конфигурации (exit 2).

## `.github/ci.toml`

```toml
[ci]
version = 1
fail_fast = false

[ci.environment]
offline = false

[stages.format]
enabled = true
command = "cargo fmt --all -- --check"

[stages.clippy]
enabled = true
command = "cargo clippy --workspace --all-targets -- -D warnings"
depends_on = ["check"]

[stages.security]
enabled = true
command = "cargo audit"

[stages.custom]
enabled = true
command = "echo custom"
```

- `[ci]` — обязательная секция; `version = 1` обязателен (другая версия — ошибка).
  `fail_fast` (bool, по умолчанию `false`) — не запускать новые этапы после первого падения.
- `[ci]` также принимает `stage_timeout_seconds` (целое > 0, по умолчанию `600` —
  10 минут): максимальное время выполнения одного этапа. Этап, превысивший таймаут,
  завершается статусом `failed` с ошибкой `command timed out after Ns (process tree
  killed)`, `timed_out = true` в JSON и `exit_code = 124`; вся группа процессов этапа
  (shell и потомки) убивается. `0` или нецелое значение — ошибка конфигурации (exit 2).
- `[ci.environment]` — `offline = true` включает offline-режим Cargo для всех прогонов
  (аналог `--offline`).
- `[stages.<name>]` — переопределение встроенного этапа или пользовательский этап:
  `enabled` (bool, по умолчанию `true`), `command` (обязателен для пользовательских этапов;
  пустая строка запрещена; максимум 4096 байт), `depends_on` (список имён).
- Неизвестные поля игнорируются с предупреждением `unknown field ...` (не ошибка), как в
  `.github/branch.toml`.
- Ошибки парсинга/валидации (невалидный TOML, отсутствие `[ci]`, неверная версия,
  невалидное имя этапа, отсутствующий/пустой `command`, цикл/неизвестная зависимость,
  отсутствующий файл конфига при явном обращении) → `InvalidArgument`, CLI exit 2.

Без `.github/ci.toml` используются встроенные дефолты (этапы `format`, `check`, `clippy`,
`test`, `docs`; `security` disabled).

## CLI

```
rtools git ci [OPTIONS] [PATH] [COMMAND]
```

Без подкоманды `rtools git ci` эквивалентен `rtools git ci run` (флаги `--offline`,
`--verbose`, `--format json`/`--json`, `--workspace` пробрасываются).

| Подкоманда | Назначение |
|---|---|
| `ci list [--json]` | этапы конфигурации + состояние доверия (read-only, ничего не выполняет) |
| `ci run [STAGES]... [--stage S] [--stages S,...] [--jobs N] [--fail-fast] [--offline] [--verbose] [--dry-run] [--yes] [--trust] [--label TEXT] [--json]` | запуск выбранных этапов (с транзитивными зависимостями) или всех enabled |
| `ci plan [STAGES]... [--jobs N] [--fail-fast] [--offline] [--json]` | план: порядок, уровни параллельности, зависимости (read-only) |
| `ci history [--limit N] [--json]` | история прогонов, новые сверху (`--limit 0` — все) |
| `ci report <RUN_ID> [--verbose] [--json]` | отчёт по одному прогону (при FAIL — exit 1) |
| `ci init [--force] [--json]` | записать дефолтный `.github/ci.toml`; существующий файл не перезаписывается без `--force` |

Общие флаги: `--workspace <WORKSPACE>`, `--format text|json`, `--json`, `--pretty`,
`--quiet`. Поддерживаются только `text` и `json` (другие форматы — exit 2).

### Выбор этапов

- Пустой список → все enabled-этапы конфигурации.
- Явный список (`format,check,clippy` или повторяемые `--stage`/`--stages`) → указанные
  этапы **плюс их транзитивные зависимости**.
- Неизвестный этап → exit 2.
- Этап, зависящий от disabled-этапа, получает статус `blocked` с причиной
  `dependency <name> is disabled` (в `plan` — `blocked-by-disabled-dependency`).

### Планирование и выполнение

- DAG этапов раскладывается на уровни; независимые этапы выполняются параллельно, не более
  `--jobs` одновременно. По умолчанию `--jobs` = число CPU, ограниченное 1..8.
- Этап запускается только когда все его зависимости завершились успешно. Упавшая или
  заблокированная зависимость переводит зависимые этапы в `blocked`.
- `--fail-fast` (или `fail_fast = true` в конфиге): после первого падения новые этапы не
  запускаются, оставшиеся получают `skipped` с причиной
  `fail-fast: a previous stage failed` (уже запущенные параллельно этапы дорабатывают).
- Команда этапа выполняется через `sh -c` (Unix) / `cmd.exe /D /S /C` (Windows) в корне
  репозитория (top-level, не в подкаталоге), в собственной группе процессов; по истечении
  `stage_timeout_seconds` (по умолчанию 600 s) вся группа процессов убивается
  (`SIGKILL` на Unix, `taskkill /T /F` на Windows). Команды этапов пишутся с учётом
  платформенного shell: POSIX-синтаксис (`&&`, `|`, кавычки) на Windows требует установленного
  `sh` (Git Bash) или `cmd.exe`-совместимой строки в `.github/ci.toml`.
- Переменные окружения этапа: унаследованное окружение, **очищенное от секретов** тем же
  фильтром, что и `ShellPolicy` (SEC-06: `*_TOKEN`, `*_KEY`, `*_SECRET`, `*_PASSWORD`,
  `*_PASS`, `*_PASSWD`, `*_PWD`, `*_AUTH`, `*_COOKIE`, `*_CREDENTIAL(S)`, `*_PRIVATE_KEY`,
  `AWS_*`, `AZURE_*`, `GOOGLE_*`, `SSH_*`, `GITHUB_TOKEN`, `DATABASE_URL`, `PGPASSWORD` и др.),
  плюс `RTOOLS_CI=1`, `RTOOLS_CI_STAGE=<name>`, `RTOOLS_CI_RUN_ID=<run_id>`; при offline —
  `CARGO_NET_OFFLINE=true`.
- Изоляции файловой системы/сети нет: после согласия на доверенный конфиг команда
  выполняется с правами пользователя в рабочем дереве репозитория. Это модель доверия
  «доверенный конфиг = доверенные команды»; для недоверенных конфигов требуется
  `--yes`/`--trust`/интерактивное подтверждение.
- Cargo cache/target: если в репозитории уже есть `target/`, используется он
  (`CARGO_TARGET_DIR=<repo>/target`), иначе — `.rtools/ci/target` (чтобы не мусорить в
  рабочем дереве). Если `CARGO_TARGET_DIR` задан в окружении, он сохраняется.
- Лог каждого этапа — `.rtools/ci/runs/<run_id>/<stage>.log`; сводный `run.json` пишется
  атомарно (tmp + rename). В `run.json` хранятся хвосты stdout/stderr (до 64 KiB на поток,
  `stdout_bytes`/`stderr_bytes`/`stdout_truncated`/`stderr_truncated`), время начала/окончания,
  `duration_ms`, exit code, ошибки, причины skip/block, `run_dir` (в `dry-run` — `null`).
- `--dry-run`: ничего не выполняет, история не пишется, этапы в статусе `pending`,
  `status = passed`, согласие на недоверенный конфиг не требуется.
- `--verbose`: строки прогресса `[ci] <stage> running/passed/failed` в stderr, полные
  хвосты stdout/stderr в отчёте и `log: <path>` у упавших этапов.
- `--label <TEXT>` сохраняется в истории (используется merge-интеграцией: `merge src->tgt`).
- `run_id`: `YYYYMMDD-HHMMSS-<6 hex>`; `ci report` принимает только безопасный id
  (`is_safe_run_id`, без `/`, `..`, `-` в начале).

Статусы этапа: `passed`, `failed`, `skipped`, `blocked`, `error`, `pending`. Статус прогона:
`passed` | `failed` | `error`; `exit_code` прогона — 0 или 1.

## Доверие к `.github/ci.toml` (безопасность)

Команды этапов — это shell-команды, поэтому конфигурация из недоверенного источника
**не выполняется без явного согласия**.

- **`no-config`** — `.github/ci.toml` отсутствует, действуют встроенные дефолты; доверено.
- **`trusted`** — содержимое рабочего файла байт-в-байт совпадает с blob-ом
  `.github/ci.toml` в `HEAD` (коммит текущей ветки); доверено.
- **`granted`** — файл отличается от `HEAD`, но для точного содержимого (sha256
  fingerprint) есть персистентный грант в `.rtools/ci/trust/<sha256>.json`; доверено.
- **`untrusted`** — файл изменён в рабочем дереве, не отслеживается Git, принесён merge-ем
  из другой ветки или используется на detached HEAD. Команды не выполняются, пока
  пользователь не согласится.

Варианты согласия:

- `--yes` — согласие только на этот запуск; грант не записывается.
- `--trust` — согласие на запуск и запись персистентного гранта, привязанного к точному
  содержимому (fingerprint). Следующие запуски с тем же содержимым проходят без флагов
  (состояние `granted`). Любое изменение файла меняет fingerprint → грант не действует,
  снова `untrusted`.
- Интерактивный TTY — показываются команды конфигурации и запрос `yes`.
- Non-TTY без `--yes`/`--trust` — отказ: `error: .github/ci.toml is not trusted: ...`,
  подсказка про `--yes`/`--trust`, exit 2, ничего не выполняется и не записывается.

`ci list` и `ci plan` ничего не выполняют и работают без согласия, показывая состояние
доверия (`trust: <state> (...)` в text, `trust`-объект в JSON). `ci run --dry-run` также не
требует согласия.

Гранты и история лежат в `.rtools/` (служебный каталог); файлы грантов —
`{"fingerprint", "granted_at", "branch", "config_path"}`.

## История и отчёты

- `.rtools/ci/runs/<run_id>/run.json` — полный отчёт прогона (`CiRunReport`):
  `run_id`, `status`, `exit_code`, `started_at`, `finished_at`, `duration_ms`, `repository`,
  `branch`, `commit`, `config_path`, `config_present`, `fail_fast`, `offline`, `jobs`,
  `verbose`, `label`, `selected`, `stages`, `warnings`, `run_dir`, `summary`.
- `stages[]` (`StageReport`): `name`, `title`, `command`, `status`, `exit_code`,
  `duration_ms`, `started_at`, `finished_at`, `stdout`, `stderr`, `stdout_bytes`,
  `stderr_bytes`, `stdout_truncated`, `stderr_truncated`, `log_path`, `errors`,
  `skipped_reason`, `depends_on`, `timed_out` (присутствует в JSON только при `true`).
- `summary`: `total`, `passed`, `failed`, `skipped`, `blocked`, `error`, `pending`.
- `ci history` читает `run.json` всех прогонов (новые сверху), не падает на битых/чужих
  каталогах; `ci report <RUN_ID>` загружает один прогон, неизвестный/небезопасный id —
  exit 2.
- В text-выводе строки с именами этапов, командами и причинами санитизируются от
  терминальных escape-последовательностей.

## Интеграция с `rtools git merge`

`rtools git merge` принимает `--ci` — локальный CI запускается на **согласованном, но ещё
не закоммиченном** результате merge (после проверки политики и reconciliation, до
создания merge-коммита):

```
validate policy → local merge → reconciliation → local CI → PASS/FAIL
```

- `--ci` — включить CI для merge (по умолчанию выключено; без `--ci` поведение прежнее,
  поля `ci_*` в отчёте пусты).
- `--ci-on-fail keep|abort` (по умолчанию `keep`) — политика при FAIL:
  - `keep` — merge **не коммитится и не откатывается молча**: согласованный результат
    остаётся в рабочем дереве и индексе (`MERGE_HEAD` присутствует, `ci_action =
    "kept-uncommitted"`, `applied = true`, `merge_performed = true`, `committed = false`),
    пользователь исправляет и коммитит вручную или отменяет merge;
  - `abort` — merge отменяется, ветка возвращается к состоянию до merge
    (`ci_action = "aborted"`, `applied = false`, `merge_performed = false`,
    `committed = false`, `merge_state_cleaned = true`).
- При FAIL merge никогда не коммитится, даже с `--commit`: выход exit 2, диагностика
  `error: local CI failed (run ...)` в stderr.
- CI-прогон merge пишется в историю с `label = "merge <source>-><target>"`; для согласия
  используется уже подтверждённый `--apply` merge (конфиг, принесённый merge-ем, не
  требует отдельного `--yes`).
- Поля `MergeReport`: `ci_requested`, `ci_status`, `ci_run_id`, `ci_exit_code`,
  `ci_on_fail`, `ci_action`, `ci_report` (вложенный `CiRunReport`).
- `rtools git merge --abort` — отменить незакоммиченный merge (оставленный `--apply` без
  `--commit`, `--ci-on-fail=keep` или `--commit` после `--apply`); `SOURCE`/`TARGET` при
  `--abort` не нужны. Ветка возвращается к `HEAD` (index + рабочее дерево), `MERGE_HEAD`
  удаляется, untracked-файлы не трогаются. Если merge не идёт — exit 2.
- После merge с чужим `.github/ci.toml` (из другой ветки) конфиг в рабочем дереве
  отличается от `HEAD` → `untrusted`: следующий `rtools git ci run` требует согласия.

## Требования к окружению

- `git` должен быть в `PATH`: часть операций (проверка чистоты дерева, merge-интеграция,
  `git diff`/`git status` в отчётах) вызывает системный `git` напрямую (COMPAT-05).
  Проверить: `git --version`. Если `git` не найден, команда вернёт runtime error (exit 1).
- Для этапов `format`/`check`/`clippy`/`test`/`docs` в `PATH` нужны соответствующие
  инструменты (`cargo`, `rustfmt`, `cargo clippy`, ...); отсутствие инструмента — падение
  этапа с понятной ошибкой.

## Exit codes

| Код | Значение |
|---|---|
| `0` | Успех / все выбранные этапы прошли (`RUN_PASSED`) |
| `1` | Этап упал (`CI FAIL`, `status = failed`), в т.ч. `run --json` / `report <RUN_ID>` для упавшего прогона (JSON при этом печатается) |
| `2` | Невалидные аргументы, невалидная конфигурация `.github/ci.toml`, недоверенный конфиг без согласия, неизвестный/небезопасный `RUN_ID`, `--jobs 0`, неподдерживаемый формат; merge с FAIL CI |

## JSON

`--format json` (или `--json`) для всех подкоманд выводит JSON-объект в stdout;
`--pretty` — pretty-print. Для `run`/`report` при FAIL JSON всё равно печатается, exit
код 1. Пример полей `run`:

```json
{
  "run_id": "20261219-110437-94409f",
  "status": "passed",
  "exit_code": 0,
  "fail_fast": false,
  "offline": false,
  "jobs": 8,
  "label": null,
  "selected": ["test"],
  "stages": [
    {"name": "test", "status": "passed", "exit_code": 0, "duration_ms": 1234, "log_path": ".rtools/ci/runs/20261219-110437-94409f/test.log"}
  ],
  "warnings": [],
  "run_dir": "<repo>/.rtools/ci/runs/20261219-110437-94409f",
  "summary": {"total": 6, "passed": 1, "failed": 0, "skipped": 5, "blocked": 0, "error": 0, "pending": 0}
}
```

`ci list --json` содержит этапы (`name`, `title`, `command`, `enabled`, `depends_on`,
`source`/`builtin`), настройки (`fail_fast`, `offline`), предупреждения и `trust`.
`ci plan --json` — `dry_run = true`, `order`, `levels`, этапы с состоянием `run` /
`not-selected` / `disabled` / `blocked-by-disabled-dependency` и `trust`.
`ci history --json` — `{ "runs_dir": "...", "runs": [...] }`.

## См. также

- [`branch-policy.md`](./branch-policy.md) — `rtools git branch` и `rtools git merge`
  (политика ветки, reconciliation, `--commit`).
- [`../Git.md`](../Git.md) — обзор `rtools git`.
- [`docs/audits/CI_ENGINE.md`](../../audits/CI_ENGINE.md) — аудит реализации.
