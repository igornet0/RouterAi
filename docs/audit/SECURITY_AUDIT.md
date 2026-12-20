# SECURITY_AUDIT — `rtools 0.1.7`

- **Дата:** 2026-12-20
- **Область:** `crates/rtools` (CLI + agent tools), `scripts/`
- **Метод:** чтение исходников + воспроизведение на фикстурах + mock GitHub (`127.0.0.1:18089`); реальные внешние запросы не выполнялись
- **Связанные документы:** `RTOOLS_FULL_AUDIT.md` (раздел 16), `ROADMAP.md`

## Модель угроз (кратко)

| Компонент | Активы | Векторы |
|---|---|---|
| `WorkspaceSecurity` (`security.rs`) | Файлы workspace | Symlink/path traversal, `..`, абсолютные пути |
| `ShellPolicy` (`execution/policy.rs`) | Хост, env | Allowlist/denylist, env leak, shell-обёртки |
| `git ci` (`git/ci/engine.rs`) | Хост, репо | Неизолированный `sh -c`, env, untrusted config |
| GitHub client (`github/*`) | Токен, API | Redirect, timeout, slug/URL, хранение токена |
| `secrets.rs` | Секреты Actions | RNG, zeroize, unwrap |
| `releases` | Файловая система | `output_dir`, имя ассета, размер |

---

## SEC-01 — `fs write --create-dirs` создаёт каталоги вне workspace через symlink

- **Категория:** SEC / BUG
- **Приоритет:** **P0/P1**
- **Статус:** CONFIRMED
- **Файл:** `crates/rtools/src/filesystem/write.rs:55-76`
- **Описание:** при `--create-dirs` выполняется `std::fs::create_dir_all(candidate.parent())` до вызова `WorkspaceSecurity::resolve_new(ctx, &options.path)`. Если в пути есть symlink-компонент, ведущий за пределы workspace, каталоги создаются вне workspace (сам файл затем не создаётся — `resolve_new` возвращает `Permission denied`).
- **Как обнаружено:** чтение `write.rs`; воспроизведение на фикстуре.
- **Как воспроизвести:**
  ```sh
  R=/Users/igor/Desktop/AProjects/RouterAi/target/debug/rtools
  rm -rf /tmp/rtools-audit/fsws9 /tmp/rtools-audit/outside9
  mkdir -p /tmp/rtools-audit/fsws9 /tmp/rtools-audit/outside9
  cd /tmp/rtools-audit/fsws9 && ln -s /tmp/rtools-audit/outside9 link
  "$R" fs write link/a/b/c.txt --content hi --create-dirs
  # error: tool error: Permission denied: destination outside workspace: link/a/b/c.txt (workspace: /private/tmp/rtools-audit/fsws9); rc=1
  find /tmp/rtools-audit/outside9   # -> outside9/a/b (созданы вне workspace)
  ```
  (на `link/x.txt` без вложенных каталогов `outside10` остаётся пустым; на `link/a/b.txt` при существующем `outside/a` — `io error: File exists (os error 17)`).
- **Ожидаемое:** ни один каталог не создаётся вне workspace; ошибка `Permission denied` до любых записей.
- **Фактическое:** каталоги `outside9/a`, `outside9/a/b` созданы; exit 1.
- **Последствия:** запись за пределами workspace (ограниченная созданием каталогов, но это обход границы безопасности и мусор на ФС хоста); при повторных запусках/смене прав возможны иные эффекты.
- **Рекомендация:** проверять каждый компонент пути через `resolve_new`/`canonicalize` до `create_dir_all`, либо `create_dir_all` только по `canonical_parent.join(filename)` после проверки `starts_with(workspace)`; добавить регрессионный тест в `tests/fs_write.rs`.
- **Ремедиация (Sprint 1):** **FIXED.**
  - Исправление: `security.rs::WorkspaceSecurity::resolve_new_creating(ctx, path, create_dirs)` — по-компонентная канонизация существующих компонентов с проверкой `starts_with(workspace)`, создание недостающих каталогов по одному с проверкой (`create_verified_dir`) и откатом; `filesystem/write.rs` использует его вместо `create_dir_all`.
  - Тесты: `tests/fs_write.rs` — `test_write_rejects_symlink_escape`, `test_write_rejects_nested_symlink_escape`, `test_write_symlink_inside_workspace_is_allowed`, `test_write_rejects_dotdot_with_create_dirs`, `test_write_rejects_absolute_path_outside_workspace`, `test_write_create_dirs_missing_parent_without_flag_fails`, `test_write_rejects_symlink_swap_during_create_dirs` (14/14 pass). CLI: `/tmp/rtools-audit/fsws9` — каталоги вне workspace не создаются.
  - Остаточный риск: `git/branch/{synchronization,auto,safety}.rs` (низкий, пути формируются из валидированных имён веток); `github/releases/assets.rs` и др. закрыты в SEC-11.


---

## SEC-02 — `parse_slug` не валидирует `..` и спецсимволы

- **Категория:** SEC
- **Приоритет:** P2
- **Статус:** CONFIRMED (POTENTIAL impact)
- **Файл:** `crates/rtools/src/github/repo.rs:41-59`
- **Описание:** `parse_slug` принимает `owner/repo` без проверки на `..`, `/` внутри частей, пробелы и т.п. `--repo "../evil"` проходит. При этом `urlencode_path_segment` (`github/issue.rs:953`) кодирует `/` как `%2F`, поэтому реального path traversal в HTTP-пути не возникает — но валидация отсутствует, и неожиданные значения уходят в API/логи.
- **Как обнаружено:** чтение `repo.rs`, `issue.rs`; прогон через mock.
- **Как воспроизвести:** `rtools git repo info --repo "../evil" --api-url http://127.0.0.1:18089` (с `RTOOLS_GITHUB_CONFIG`) — запрос уходит с экранированным сегментом; локально ошибки валидации нет.
- **Ожидаемое:** отказ `invalid argument: invalid repo slug` для не-`owner/repo` и для `..`.
- **Фактическое:** slug принимается, экранируется при построении URL.
- **Последствия:** низкий (экранирование спасает), но отсутствие валидации — риск при изменении кодирования/эндпоинтов.
- **Рекомендация:** валидировать `^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$`, запретить `..`, `.`; unit-тест.
- **Ремедиация (Sprint 4):** **FIXED.**
  - Исправление: `github/repo.rs::parse_slug` валидирует обе части через `is_valid_slug_part` — непустые, не `.`/`..`, только `[A-Za-z0-9_.-]`; ошибка `invalid repository slug ...; expected owner/repo`.
  - Тесты: `github::repo::tests::test_parse_slug_rejects_traversal_and_invalid_chars` (lib 11/11 pass).
  - CLI-проверка: `git repo info --repo "../evil"` → `repository is not hosted on GitHub: invalid repository slug "../evil"; expected owner/repo` (без HTTP-запроса).
  - Остаточный риск: `slug.trim()` снимает обрамляющие пробелы/переводы строки — `"owner/repo\n"` принимается (нормализовано, не является частью slug).


---

## SEC-03 — Streaming HTTP-клиент без общего timeout и redirect-политики

- **Категория:** SEC
- **Приоритет:** P2
- **Статус:** LIKELY
- **Файл:** `crates/rtools/src/github/client.rs:71-78,188-203`
- **Описание:** `build_streaming_client` не задаёт общий `timeout` и использует дефолтную redirect-политику reqwest (до 10). `is_trusted_url` проверяет `upload_url` и Link-пагинацию, но не HTTP-редиректы. Проверено: 302 на чужой хост → `GitHub network error`, токен не утёк (reqwest снимает `Authorization` при смене хоста), но защита зависит от поведения библиотеки и не покрыта тестами.
- **Как обнаружено:** чтение `client.rs`; mock `/redir`.
- **Как воспроизвести:** `gh_server.py` `/redir` → 302 на другой хост; `rtools git repo info --repo o/r --api-url http://127.0.0.1:18089` → ошибка сети, токен не в логе.
- **Ожидаемое:** явная redirect-политика (запрет или проверка `is_trusted_url`), общий timeout.
- **Фактическое:** дефолтная политика, нет общего timeout.
- **Последствия:** потенциальная утечка/подмена при нестандартных редиректах, зависание стриминга.
- **Рекомендация:** `redirect::Policy::custom` с проверкой `is_trusted_url`; `timeout` на клиент; тест.
- **Ремедиация (Sprint 4):** **FIXED.**
  - Исправление: `github/client.rs` — `url_is_trusted` дополнительно требует совпадения порта (`port_or_known_default`); `trusted_redirect_policy(api_base)` на `redirect::Policy::custom` (не более 10 переходов; недоверенный хост → `refusing to follow redirect to untrusted host <target>`), применяется к обычному и streaming-клиенту; streaming-клиент получил общий `timeout` (30 мин); `map_transport` добавляет цепочку `source` ошибки, чтобы причина отказа сохранялась в `GitHub network error: ...`.
  - Тесты: `tests/github_issues.rs` — `client_refuses_redirect_to_untrusted_host`, `client_follows_redirect_within_trusted_host`, `client_streaming_redirect_to_untrusted_host_is_refused` (109/109 pass); `github::client` lib 12/12 (в т.ч. проверка порта).
  - CLI-проверка (mock `/redir`): `git repo info --repo o/r` с `api_base = http://127.0.0.1:18089/redir` → `GitHub network error: ... refusing to follow redirect to untrusted host http://127.0.0.1:9/evil`.
  - Остаточный риск: доверенным считается `api_base` (включая его порт) и `uploads.<host>`; редирект между двумя доверенными хостами разрешён.


---

## SEC-04 — Слабый RNG fallback (non-unix) и отсутствие zeroize в `secrets.rs`

- **Категория:** SEC / COMPAT
- **Приоритет:** P2
- **Статус:** LIKELY
- **Файл:** `crates/rtools/src/github/actions/secrets.rs:848-870` (и комментарий `:17`)
- **Описание:** `random_bytes_32` использует `/dev/urandom` только на unix; на других ОС — fallback из времени и PID (не криптостойко). Открытые данные и эфемерный ключ не зануляются (нет `zeroize`, только комментарий «zeroize-like clearing»).
- **Как обнаружено:** чтение `secrets.rs`.
- **Как воспроизвести:** статически; на macOS используется `/dev/urandom` (fallback не активен). Проверить `#[cfg(unix)]` ветку.
- **Ожидаемое:** `getrandom`/`OsRng` на всех ОС; `zeroize` для plaintext и ключей.
- **Фактическое:** time+pid fallback на non-unix; нет зануления.
- **Последствия:** предсказуемые ключи/секреты на Windows и других non-unix; остатки секретов в памяти.
- **Рекомендация:** добавить `getrandom`/`rand_core::OsRng` и `zeroize` в `rtools`; обернуть ключи в `Zeroizing`.
- **Ремедиация (Sprint 4):** **FIXED.**
  - Исправление: `github/actions/secrets.rs` — `random_bytes_32() -> Result<[u8; 32], GitHubError>` через `getrandom::fill` (без fallback на время/PID), ошибка `operating system random number generator failed: ...`; `zeroize` (`Zeroizing`) для эфемерного ключа в `set_secret`, plaintext-копии, shared secret в `seal_secret`/`seal_open`, зануление `nonce_input`. Зависимости: `getrandom = "0.3"`, `zeroize = { workspace = true }`.
  - Тесты: `github::actions::secrets::tests::test_random_bytes_32_uses_os_entropy`, `test_seal_secret_roundtrip_after_getrandom` (10/10 lib pass); `github_actions` 26, `github_actions_cli` 19 pass.
  - Остаточный риск: значение секрета, переданное вызывающим (`&str`), зануляется только в копии внутри `secrets.rs`; исходная строка принадлежит вызывающему.


---

## SEC-05 — `exec` allowlist по basename обходится shell-обёрткой

- **Категория:** SEC
- **Приоритет:** P2
- **Статус:** CONFIRMED
- **Файл:** `crates/rtools/src/execution/policy.rs:8-25`
- **Описание:** allowlist сравнивает basename (`sh`, `bash`, ...); `--allow-cmd sh -- /bin/sh -c 'rm -rf /'` разрешён. Denylist — подстроки (`sudo`, `rm -rf` и т.п.), что даёт ложные срабатывания (`echo sudo`) и не защищает от shell-обёрток.
- **Как обнаружено:** чтение `policy.rs`; прогон.
- **Как воспроизвести:** `rtools exec command --allow-cmd sh -- /bin/sh -c 'echo hi'` → выполняется.
- **Ожидаемое:** для не-shell allowlist запрет shell-метасимволов/обёрток; либо явная маркировка shell как «полный доступ».
- **Фактическое:** shell разрешён целиком.
- **Последствия:** обход политики исполнения в агентных сценариях.
- **Рекомендация:** resolve realpath и сверять с allowlist; запретить `sh -c`/`bash -c`/`env`/`xargs` в аргументах при не-shell allowlist; документировать.
- **Ремедиация (Sprint 3):** **FIXED.**
  - Исправление: `execution/policy.rs` — `SHELL_BINARIES` и `WRAPPER_BINARIES`; `resolve_binary` канонизирует путь; symlink на shell/wrapper отклоняется, если shell сам не в allowlist (исключение — легитимные шимы `cargo`/`rustc` → `rustup` в том же каталоге установки); `env`/`command` без программного операнда разрешены (env-introspection), с операндом — отклоняются; `xargs`/`nohup`/`timeout`/`nice`/`ionice` отклоняются всегда; shell разрешён, только если сам явно в allowlist.
  - Тесты: `tests/exec_command.rs::policy_security::test_exec_rejects_shell_wrapper_for_non_shell_allowlist`, `test_exec_rejects_symlink_impersonation` (13/13 pass).
  - Остаточный риск: allowlist опирается на имена/пути; пользователь, явно разрешивший shell, получает полный доступ к командам shell.


---

## SEC-06 — Env sanitize не удаляет `*_PASSWORD` / `*_PASS` / `*_CREDENTIAL*`

- **Категория:** SEC
- **Приоритет:** P2
- **Статус:** CONFIRMED
- **Файл:** `crates/rtools/src/execution/policy.rs:92-109`
- **Описание:** sanitize удаляет `AWS_/AZURE_/GOOGLE_/SSH_*`, `*_TOKEN`, `*_KEY`, `*_SECRET`, `GITHUB_TOKEN`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, но не `*_PASSWORD`, `*_PASS`, `*_CREDENTIAL*`.
- **Как обнаружено:** чтение `policy.rs`; прогон.
- **Как воспроизвести:** `MY_PASSWORD=supersecret rtools exec command --allow-cmd sh -- sh -c 'echo $MY_PASSWORD'` → `supersecret`.
- **Ожидаемое:** удаление всех credential-подобных переменных.
- **Фактическое:** `MY_PASSWORD` доходит до дочернего процесса.
- **Последствия:** утечка паролей/учётных данных в дочерние процессы и их логи.
- **Рекомендация:** расширить список (`*_PASSWORD`, `*_PASS`, `*_PASSWD`, `*_CREDENTIAL*`, `*_AUTH`, `*_COOKIE`), добавить тест.
- **Ремедиация (Sprint 3):** **FIXED.**
  - Исправление: `execution/policy.rs::should_sanitize_env` — расширены суффиксы/подстроки (`*_SECRET*`, `*_TOKEN*`, `*_PASSWORD*`, `*_PASSWD*`, `*_API_KEY*`, `*_CREDENTIAL*`, `*_PRIVATE_KEY*` и др.) и список известных переменных.
  - Тесты: `tests/exec_command.rs::policy_security::test_exec_env_sanitize_extra_secrets` (pass).
  - Остаточный риск: переменные с нестандартными именами (не содержащими известных маркеров) не очищаются.


---

## SEC-07 — CLI `git commit` автоматически включает `GitWrite`

- **Категория:** SEC
- **Приоритет:** P3
- **Статус:** LIKELY
- **Файл:** `crates/rtools/src/cli/git.rs` (trusted `ToolContext`), `crates/rtools/src/git/agent.rs:296-297`
- **Описание:** агентный `CommitTool` требует `Permissions::git_write()`; CLI-путь использует trusted-контекст, который пропускает проверку прав (`registry.rs:193-199`). Это ожидаемо для CLI, но означает, что любой процесс, запускающий `rtools git commit`, коммитит без дополнительного подтверждения (кроме `--dry-run`).
- **Как обнаружено:** чтение `git/agent.rs`, `registry.rs`.
- **Как воспроизвести:** `rtools git commit -m "x" --dry-run` (без мутации) — показывает, что проверка прав не применяется в CLI.
- **Ожидаемое:** документированная граница: CLI = trusted, агент = permissions.
- **Фактическое:** так и есть; в `docs/tools/git/commit.md` упомянуто.
- **Последствия:** низкие (CLI-оператор — доверенный субъект); риск — если `rtools` вызывается из недоверенного пайплайна.
- **Рекомендация:** задокументировать; при необходимости флаг `--require-confirmation`.
- **Ремедиация:** не входило в план спринтов; статус без изменений (документированная граница: CLI = trusted, агент = permissions; см. `docs/tools/git/commit.md`). **OPEN (by design, P3).**


---

## SEC-08 — Токен GitHub хранится как `String` в `GitHubClient`

- **Категория:** SEC
- **Приоритет:** P3
- **Статус:** CONFIRMED
- **Файл:** `crates/rtools/src/github/client.rs:85,139`
- **Описание:** `GitHubClient::with_base_and_token` делает `Some(token.to_string())`, теряя `SecretString` и zeroize-on-drop; `GitHubConfig` хранит токен как `SecretString` (`config.rs:49`).
- **Как обнаружено:** чтение `client.rs`, `config.rs`.
- **Как воспроизвести:** статически.
- **Ожидаемое:** `Option<SecretString>` в клиенте.
- **Фактическое:** `Option<String>`.
- **Последствия:** остаток токена в памяти/дампах.
- **Рекомендация:** хранить `SecretString` в `GitHubClient`, использовать `expose_secret()` только при формировании заголовка.
- **Ремедиация:** не входило в план спринтов; статус без изменений. **OPEN (P3).**


---

## SEC-09 — `git ci` запускает `sh -c` в toplevel с полным env, без изоляции

- **Категория:** SEC
- **Приоритет:** P2
- **Статус:** CONFIRMED
- **Файл:** `crates/rtools/src/git/ci/engine.rs:1106-1250` (в т.ч. `:1140` `Command::new("sh")`, `:1183` `wait_with_output()`)
- **Описание:** `execute_stage` запускает `sh -c <stage.command>` в каталоге toplevel с полным окружением + `RTOOLS_CI`, `RTOOLS_CI_STAGE`, `RTOOLS_CI_RUN_ID`; нет таймаута, нет sandbox/изоляции. Untrusted config требует `--yes`/`--trust` (это проверено), но после доверия команда выполняется с правами пользователя.
- **Как обнаружено:** чтение `engine.rs`; прогон `git ci run` на фикстуре.
- **Как воспроизвести:** `rtools git ci run --yes` на конфиге со stage-командой; команда исполняется без таймаута (см. `BUG-08`).
- **Ожидаемое:** таймаут на stage, минимальное env, документированная модель доверия.
- **Фактическое:** без таймаута/изоляции.
- **Последствия:** зависание CI, утечка env, исполнение произвольных команд при доверенном конфиге.
- **Рекомендация:** таймаут + env-whitelist + явная документация; рассмотреть sandbox.
- **Ремедиация (Sprint 3):** **PARTIALLY_FIXED (MITIGATED).**
  - Исправление: `git/ci/engine.rs` — `execute_stage` через `execution::command::run_command_unrestricted` (собственная process group, убийство дерева по таймауту, очищенное от секретов окружение + `RTOOLS_CI*`/`CARGO_TARGET_DIR`/`CARGO_NET_OFFLINE`, ограничение вывода); `git/ci/config.rs` — `stage_timeout_seconds` (default 600); `StageReport.timed_out`.
  - Тесты: `tests/git_ci.rs::test_ci_stage_timeout_kills_process_tree`, `test_ci_stage_env_scrubs_secrets` (31/31 pass).
  - Остаточный риск: нет ФС/сетевой песочницы — доверенный конфиг исполняет команды с правами пользователя; сама `sh -c` семантика сохранена (нужна для pipeline-команд).


---

## SEC-10 — 5 non-test `unwrap()` в `secrets.rs`

- **Категория:** SEC / DOC
- **Приоритет:** P3
- **Статус:** CONFIRMED
- **Файл:** `crates/rtools/src/github/actions/secrets.rs:158,188,512,838,890`
- **Описание:** формальное нарушение правила «No unwrap/panic in non-test» (`docs/tools/README.md`). Риск низкий: `chars.next().unwrap()` после проверки `is_empty`, остальные — `try_into().unwrap()` на фиксированных срезах.
- **Как обнаружено:** grep + чтение.
- **Как воспроизвести:** статически.
- **Ожидаемое:** `expect("invariant: ...")` или `?`.
- **Фактическое:** `unwrap()`.
- **Последствия:** низкие (panic только при нарушении инварианта).
- **Рекомендация:** заменить на `expect`/`?`; обновить правило или код.
- **Ремедиация (Sprint 4):** **FIXED.**
  - Исправление: `github/actions/secrets.rs` — 5 `unwrap()` заменены на `expect("invariant: ...")` (блоки blake2b, загрузка limb, `le_u32`, nonce `seal_secret`, первый символ имени).
  - Тесты: существующие `github::actions::secrets` (10/10 pass).


---

## SEC-11 — `releases` download: `output_dir` не ограничен workspace

- **Категория:** SEC
- **Приоритет:** P3
- **Статус:** POTENTIAL
- **Файл:** `crates/rtools/src/github/releases/assets.rs` (download)
- **Описание:** `output_dir` не проверяется на принадлежность workspace; имя ассета санитизируется через `file_name()`, размер ограничен `max_bytes`, проверяются sha256/size. При скачивании в произвольный каталог файл пишется вне workspace.
- **Как обнаружено:** чтение `assets.rs`.
- **Как воспроизвести:** не воспроизводилось (mock не поддерживает releases). Статически: `download` в `assets.rs` не вызывает `WorkspaceSecurity` для `output_dir`.
- **Ожидаемое:** `output_dir` в пределах workspace или явное предупреждение.
- **Фактическое:** ограничения нет.
- **Последствия:** запись файлов в произвольный каталог по запросу пользователя/агента.
- **Рекомендация:** проверять `output_dir` через `WorkspaceSecurity` или документировать.
- **Ремедиация (Sprint 4):** **FIXED (CLI; библиотечные API остаются без привязки к workspace).**
  - Исправление: `cli/github.rs` — `Session::{workspace_context, resolve_input, resolve_output_file, resolve_output_dir}`; `read_text_file(session, path)` и `read_comment_text(session, ...)` резолвят пути через `WorkspaceSecurity` (`resolve_existing` / `resolve_new_creating`); `cli/release.rs` — `download --output`, `notes generate --output`, `upload <FILE>`, `--notes-file`; `cli/actions.rs` — `job logs --output`, `secrets set --file`; `cli/pr.rs`/`cli/github.rs` — `--body-file`/`--file`. Относительные пути разрешаются от `--workspace` (по умолчанию `.`), абсолютные пути, `..` и symlink-выход за пределы workspace отклоняются; недостающие каталоги внутри workspace создаются по компонентам с проверкой.
  - Тесты (новые/расширенные): `tests/github_releases_cli.rs::release_paths_outside_workspace_are_rejected`; `tests/github_actions_cli.rs::cli_job_logs_slice_grep_output_and_expired` (отказ `--output` вне workspace), `cli_secrets_list_set_never_echo_value_and_delete` (отказ `--file` вне workspace); `tests/github_issues_cli.rs::cli_body_file_outside_workspace_is_rejected`; `tests/github_pr_cli.rs::cli_body_file_outside_workspace_is_rejected`. Существующие тесты переведены на `--workspace <tempdir>` + относительные пути (`run_actions_in`/`run_issue_in`/`run_pr_in`/`run_release_in`). `github_releases_cli` 40/40, `github_actions_cli` 19/19, `github_issues_cli` 69/69, `github_pr_cli` 37/37.
  - CLI-проверка: `git release download v1 --output /tmp/...` → `Permission denied: absolute paths are not allowed`; `git actions secrets set X --file /etc/hosts --yes` → `Permission denied: path outside workspace`.
  - **Изменение публичного поведения CLI:** пути `--output`/`--file`/`--body-file`/`--notes-file`/`upload <FILE>` для GitHub-команд теперь должны находиться внутри workspace (`--workspace`, по умолчанию текущий каталог); ранее абсолютные пути вне каталога запуска принимались. Документация: `docs/tools/git/{release,actions,issue,pr}.md`.
  - Остаточный риск: библиотечные методы `ReleaseService::download_assets`/`ActionsService::job_logs` (Rust API) по-прежнему не привязаны к workspace — ограничение реализовано на CLI-слое; встроенный агентный контекст (`ToolContext`) этих сервисов не использует.


---

## Прочее (проверено, риска не выявлено)

- `fs delete .`/`..`/`/tmp` — защищены.
- `fs read`/`fs list` symlink наружу — `path outside workspace` (проверено: `fs read link/a/pwn.txt` → `Permission denied`).
- `fs write` абсолютный путь / `..` при `create_dirs` — отклоняется.
- GitHub rate-limit 403 — обрабатывается (`retry after 1s`), `git github check` → exit 1.
- `git pr merge` — требует явного подтверждения (`--yes` в не-TTY), иначе exit 2.
- `git ci run` с traversal run id — `invalid argument: invalid run id`.
- `git branch publish` — никогда не force-push.
- `git branch` invalid names — отклоняются (`is_safe_branch_name`, `is_bad_git_ref_tail`).
- `releases` download: имя ассета санитизируется (`file_name()`), размер ограничен, sha256 проверяется.

## Сводка

> Статусы «до» — результат аудита; статусы «после» — после ремедиации (см. `REMEDIATION_REPORT.md`).

| ID | Приоритет | Статус до аудита | Статус после ремедиации | Примечание |
|---|---|---|---|---|
| SEC-01 | P0/P1 | CONFIRMED | **FIXED** | Sprint 1; тесты `tests/fs_write.rs` |
| SEC-02 | P2 | CONFIRMED (POTENTIAL impact) | **FIXED** | Sprint 4; unit-тест `github::repo` |
| SEC-03 | P2 | LIKELY | **FIXED** | Sprint 4; тесты `tests/github_issues.rs` |
| SEC-04 | P2 | LIKELY | **FIXED** | Sprint 4; unit-тесты `github::actions::secrets` |
| SEC-05 | P2 | CONFIRMED | **FIXED** | Sprint 3; тесты `tests/exec_command.rs` |
| SEC-06 | P2 | CONFIRMED | **FIXED** | Sprint 3; тест `policy_security` |
| SEC-07 | P3 | LIKELY | OPEN (by design) | Документированная граница CLI=trusted |
| SEC-08 | P3 | CONFIRMED | OPEN | Вне плана спринтов |
| SEC-09 | P2 | CONFIRMED | **PARTIALLY_FIXED / MITIGATED** | Таймаут + env + kill дерева; нет sandbox ФС/сети |
| SEC-10 | P3 | CONFIRMED | **FIXED** | Sprint 4; `expect("invariant: ...")` |
| SEC-11 | P3 | POTENTIAL | **FIXED (CLI)** | Sprint 4; библиотечный API без привязки к workspace |
