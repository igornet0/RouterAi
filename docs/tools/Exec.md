# `rtools exec` — запуск команд, сборки, тестов, проверок

| Tool | Permissions | Phase |
|---|---|---|
| `exec.command` | `Shell` | P7 |
| `exec.build` | `Shell` | P7 |
| `exec.test` | `Shell` | P7 |
| `exec.check` | `Shell` | P7 |

Все `exec.*` объявляют `Permissions::shell()` (`FsRead` + `Shell`). Внутри — единый раннер `execution::run_command`, проходящий через `ShellPolicy` (см. §7.3 TZ).

## ShellPolicy (контракт §7.3)

Применяется ко всем `exec.*`, а также к `code.lint` / `code.format` / `diagnostics.errors`.

1. **argv, не shell-string.** `command: Vec<String>`; `command[0]` — имя бинаря.
2. **Allowlist бинарей.** Дефолт пуст. Источники:
   - `RTOOLS_ALLOW_CMDS` — env, comma-separated (для агента).
   - `--allow-cmd <BIN>` — CLI (repeatable).
   Пример: `--allow-cmd cargo --allow-cmd rustfmt`.
3. **Denylist substring** на `argv.join(" ")`: `rm -rf /`, `rm -rf ~`, `mkfs`, `dd of=/dev/`, `sudo`, `su -`, `shutdown`, `reboot`, `curl -s`, `wget -q`, `> /etc/`.
4. **`cwd`** канонизируется и должен находиться внутри `ToolContext::workspace()`; иначе `OutsideWorkspace`.
5. **Env sanitize.** Из окружения удаляются `AWS_*`, `AZURE_*`, `GOOGLE_*`, `SSH_*`, `ROUTERAI_SECRETS_KEY`, `GITHUB_TOKEN`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `*_TOKEN`, `*_KEY`, `*_SECRET`. Дополнительные `env` из input добавляются поверх.
6. **Stdin:** `null` → `/dev/null`.
7. **Output caps:** stdout и stderr — по 256 KiB; хвост обрезается, `stdout_truncated`/`stderr_truncated` в результате.
8. **Timeout:** default 60 s; при срабатывании убивается вся группа процессов команды (на Unix — `kill(-pgid, SIGKILL)` для дочернего процесса, запущенного в собственной process group; на Windows — `taskkill /PID <pid> /T /F`), `timed_out=true`, `exit_code=124`. Сбор output не блокируется потомком, который остался жив и держит pipe открытым.
9. **No TTY.**
10. **Поиск бинаря в `PATH`:** на Unix — по `PATH` как есть; на Windows `execution::policy` учитывает `PATHEXT` (`.exe`, `.cmd`, `.bat`, ...) и проверяет кандидатов в порядке `PATH`. Прямые вызовы `git` (домен `git`) ищут системный `git` через `PATH` (COMPAT-05).

## `exec.command`

**Permissions:** `Shell`. **Category:** `Execution`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `command` | `[string]` | — (required) | argv |
| `cwd` | string | `"."` | внутри workspace |
| `timeout_seconds` | u64 | `60` | `0` → 60 |
| `env` | `object<string,string>` | `{}` | поверх sanitized env |
| `stdin` | `string?` | `null` | |

**Output:** `{command, cwd, exit_code, signal?, timed_out, stdout, stderr, stdout_truncated, stderr_truncated, duration_ms}`.

**Семантика:**

- `signal` — `null` в текущей реализации (заглушка).
- `exit_code=124` — timeout; при таймауте убиваются все потомки в process group.
- CLI `rtools exec command` / `exec build` / `exec test` возвращают код выхода дочерней команды (`N`, 1–255) или `124` при таймауте; отчёт при этом печатается. Ошибки до запуска (policy, неверные аргументы) — `1`/`2`.
- `--allow-cmd <bin>` в CLI; `RTOOLS_ALLOW_CMDS=bin1,bin2` для агента.

**Errors:** `InvalidArgument` (пустой `command`), `PermissionDenied` (нет в allowlist, denylist, неверный env-ключ), `OutsideWorkspace`, `Io`.

**CLI:**

```bash
rtools exec command --allow-cmd echo -- echo hello
rtools exec command --allow-cmd cargo -- cargo --version --format json
rtools exec command --allow-cmd cargo --env RUST_LOG=debug --timeout-seconds 30 -- cargo metadata
```

**Agent tool:** `exec.command`.

---

## `exec.build`

**Permissions:** `Shell`. **Category:** `Execution`.

**Input:** `path="."`, `kind: auto|cargo|npm|make`, `target: string?`, `release: bool`, `features: [string]`, `timeout_seconds=300`, `cwd: string`, `env: {}`.

**Auto-detect:** `Cargo.toml` → `cargo`; `package.json` → `npm`; `Makefile`/`makefile` → `make`.

**Wrappers:**

- `cargo build [--release] [--target T] [--features a,b]`
- `npm run <target|build>`
- `make [target]`

**Output:** `{detected_type, ...CommandResult}` (поля как у `exec.command`).

**Errors:** `InvalidArgument` (нет манифеста, неподдерживаемый `kind`), `PermissionDenied` (билдер не в allowlist), `OutsideWorkspace`, `Io`.

**CLI:**

```bash
rtools exec build --allow-cmd cargo --release
rtools exec build --allow-cmd cargo --kind cargo --feature serde --feature tokio --format json
rtools exec build --allow-cmd npm --target build:prod
```

**Agent tool:** `exec.build`.

---

## `exec.test`

**Permissions:** `Shell`. **Category:** `Execution`.

**Input:** `path="."`, `kind: auto|cargo|pytest|npm`, `filter: string?`, `timeout_seconds=300`, `cwd: string`, `env: {}`.

**Auto-detect:** `Cargo.toml` → `cargo`; `pyproject.toml`/`pytest.ini` → `pytest`; `package.json` → `npm`.

**Wrappers:**

- `cargo test [filter]`
- `pytest [-k filter]`
- `npm test`

**Output:** `{detected_type, exit_code, passed?, failed?, ignored?, output, timed_out, duration_ms}`.

**Семантика:**

- `passed/failed/ignored` — best-effort парсинг summary-строк (`test result: ok. N passed; ...`, `N passed, M failed`); при неудаче — `null`.
- `output` — объединённые stdout + stderr.

**Errors:** `InvalidArgument` (нет манифеста, неподдерживаемый `kind`), `PermissionDenied`, `OutsideWorkspace`, `Io`.

**CLI:**

```bash
rtools exec test --allow-cmd cargo
rtools exec test --allow-cmd cargo --filter integration --format json
rtools exec test --allow-cmd pytest --filter 'not slow'
```

**Agent tool:** `exec.test`.

---

## `exec.check`

**Permissions:** `Shell`. **Category:** `Execution`.

**Input:** `path="."`, `checks: [string]` (subset of `build|test|deps|lint|format`; по умолчанию все три: `build`, `test`, `deps`), `timeout_seconds=600`.

**Output:**

```json
{
  "checks": [
    {"name": "build", "passed": true, "duration_ms": 1200, "details": {"exit_code": 0, "timed_out": false}},
    {"name": "test",  "passed": true, "duration_ms": 3400, "details": {"exit_code": 0, "passed": 12, "failed": 0, "ignored": 0}},
    {"name": "deps",  "passed": true, "duration_ms": 5}
  ],
  "passed": true,
  "timed_out": false
}
```

**Семантика:**

- Внутри — общий timeout budget (`timeout_seconds`). Каждый check получает остаток бюджета; если budget исчерпан, оставшиеся checks помечаются `skipped=true, passed=false, reason="overall timeout budget exhausted"`.
- `build` — `exec.build`; `test` — `exec.test`; `deps` — разбор манифеста (`project.dependencies`).
- `lint` — реальный вызов `code.lint` (cargo clippy / ruff / eslint); check проходит только при 0 ошибок **и** 0 предупреждений (clippy запускается без `-D warnings`, поэтому любое замечание означает не lint-clean код).
- `format` — реальный вызов `code.format` в режиме check (`check=true`); проходит только при `formatted=true`, иначе `reason` содержит список неотформатированных файлов / ошибку форматтера.
- Неизвестный check name → `passed=false, skipped=null, reason="unknown check name \"X\"; expected one of: build, test, deps, lint, format"`.
- `passed` — `true`, только если **все** checks реально выполнились и прошли (`passed && skipped != true`). Skipped check не может сделать отчёт успешным.
- `timed_out` — `true`, если хотя бы одна из внутренних команд (`build`/`test`) завершилась по таймауту.

**Errors:** `InvalidArgument`, `PermissionDenied`, `OutsideWorkspace` — при структурных ошибках args. Внутренние check-ошибки попадают в `CheckEntry.reason`, а не фейлят tool.

**CLI:**

```bash
rtools exec check --allow-cmd cargo --allow-cmd git
rtools exec check --allow-cmd cargo --check build --check test
rtools exec check --allow-cmd cargo --check lint --check format
rtools exec check --allow-cmd cargo --format json
```

**Agent tool:** `exec.check`.

---

## CLI-флаги (домен `exec`)

| Флаг | Где | Смысл |
|---|---|---|
| `--allow-cmd <BIN>` | все exec sub | allowlist бинаря (repeatable) |
| `--env KEY=VAL` | все exec sub | поверх sanitized env (repeatable) |
| `--timeout-seconds N` | все exec sub | бюджет (default 60/300/600) |
| `--` | `exec command` | отделяет argv (trailing var-arg) |
| `--cwd` | `exec command` | cwd внутри workspace |
| `--kind` | `exec build`/`exec test` | форсировать тип (иначе auto) |
| `--release` / `--feature` / `--target` | `exec build` | прокидка в cargo |
| `--filter` | `exec test` | test name filter |
| `--check` | `exec check` | явный subset checks (repeatable) |

## См. также

- [`README.md`](./README.md) — индекс всех инструментов.
- [`Code.md`](./Code.md) — `code.lint` / `code.format` (тот же ShellPolicy).
