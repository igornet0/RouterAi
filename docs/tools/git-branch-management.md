# Git Branch Management (`rtools git branch create|checkout|rename|delete|track|publish`)

> Назад: [`Git.md`](./Git.md) · [`git/README.md`](./git/README.md) · политика веток: [`git/branch-policy.md`](./git/branch-policy.md) · legacy read-only список: [`git/branch.md`](./git/branch.md)

> **Важно:** это отдельная от Branch Policy Management подсистема. Команды
> `create`, `checkout`, `rename`, `delete`, `track`, `publish` выполняют **реальные
> Git-операции** над ветками/ref-ами/upstream и **никогда не читают и не изменяют**
> файлы политики `.github/branch.toml` и `.rtools/branch.toml`. Команды политики
> (`list`, `view`, `config`, `validate`, `diff`, `sync`, `restore`, `backups`) не
> изменены и работают как раньше.

## Обзор

| Команда | Что делает | Сеть |
|---|---|---|
| `rtools git branch create <NAME> [--base <BRANCH>] [--checkout]` | Создаёт локальную ветку от `HEAD` или от `--base` (локальная ветка или remote-tracking ref вида `origin/dev`). По умолчанию **не** переключается. | нет |
| `rtools git branch checkout <NAME>` | Переключает рабочий каталог на локальную ветку или на явный `<remote>/<branch>` (создаёт локальную tracking-ветку из уже существующего локального remote-tracking ref). | нет |
| `rtools git branch rename <OLD> <NEW>` | Переименовывает локальную ветку (включая текущую; `HEAD` следует за ней), переносит `branch.<old>.*` (upstream сохраняется). Удалённые ветки не переименовываются. | нет |
| `rtools git branch delete <NAME> [--remote <REMOTE>] [--force] [--yes]` | Удаляет локальную ветку (по умолчанию только полностью влитую в `HEAD`), или при `--remote` — ветку на remote (`git push <remote> --delete refs/heads/<name>`). | только с `--remote` |
| `rtools git branch track <REMOTE>/<NAME> [--local <BRANCH>] [--force]` | Настраивает upstream (`branch.<local>.remote`/`branch.<local>.merge`) локальной ветки. Ничего не merge/rebase/fetch. Идемпотентна. | нет |
| `rtools git branch publish <NAME> [--remote <REMOTE>] [--no-set-upstream]` | Публикует локальную ветку на remote (`origin` по умолчанию), по умолчанию с `-u`. Никогда не делает force-push. | да (remote) |

Реализация: `crates/rtools/src/git/branch/management/{mod,create,checkout,rename,delete,track,publish}.rs`;
тонкие обёртки в `git/branch_ops.rs`, CLI — в `cli/git.rs` (`BranchCmd`). Используются
существующие `git2`/`Backend` (SHA-1 через libgit2, SHA-256 через системный `git`),
`RepoHandle`, `GitError`, `ToolContext`. Для сетевых операций (`delete --remote`,
`publish`, `ls-remote`) вызывается системный `git` без shell с
`GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS=true`, `SSH_ASKPASS=true`,
`GIT_SSH_COMMAND="ssh -o BatchMode=yes"` и `stdin = null` — интерактивный ввод
пароля невозможен, аутентификация только через заранее настроенные credential
helper / SSH-ключ / agent.

## Общие правила

- **Workspace confinement.** Позиционный `[PATH]` у `rtools git branch` (по умолчанию
  `.`, т. е. корень workspace) резолвится через `WorkspaceSecurity::resolve_existing`
  относительно `--workspace`. Симлинк внутри workspace, указывающий на репозиторий
  вне workspace, отклоняется: `kind: "outside_workspace"`, exit `2`. Путь, не
  являющийся git-репозиторием, — `kind: "not_a_repository"`, exit `2`.
- **Никаких потерь данных.** Ни одна команда не делает auto-stash, не сбрасывает и не
  перезаписывает незакоммиченные изменения, не делает force-checkout, force-push и не
  перезаписывает существующие ref-ы.
- **Проверка имён.** Имена веток валидируются (`git check-ref-format`-совместимые
  правила: запрещены `..`, пробелы, `~ ^ : ? * [ \`, управляющие символы, `@{`,
  ведущие/завершающие `/`, `.lock`, имена, начинающиеся с `-`) — иначе
  `kind: "invalid_branch_name"` (exit `2`). Позиционные аргументы принимают значения
  с ведущим дефлексом (`-leading` и т. п.), чтобы такие имена доходили до валидации, а не
  разбирались clap как флаги. Имена remote не должны быть пустыми, начинаться с `-`
  или `.` и т. п.
- **Вывод.** `--format text|json`, `--pretty` (только с `--format json`),
  `--quiet` (подавляет `stderr`). JSON-успех: `{"success":true,"operation":"<op>", ...поля операции}`.
  JSON-ошибка: `{"success":false,"operation":"<op>","error":{"kind":"<kind>","message":"..."}}`
  печатается в `stdout`, а `error: <message>` — в `stderr` (если не `--quiet`).
- **Exit codes.** `0` — успех или интерактивная отмена; `2` — `InvalidArgument`,
  `NotFound`, `NotARepository`, `NotADirectory`, `OutsideWorkspace`,
  `PermissionDenied`, `UnsupportedObjectFormat`, неподдерживаемый `--format`,
  отказ подтверждения; `1` — runtime/remote ошибки (сеть, аутентификация, push
  rejected, git/io ошибки).
- **Операция в процессе.** Если в репозитории есть незавершённый merge/rebase/cherry-pick
  /revert (`MERGE_HEAD`, `rebase-merge`, `rebase-apply`, `CHERRY_PICK_HEAD`,
  `REVERT_HEAD`, …), операции, меняющие рабочий каталог или ref-ы, отклоняются:
  `kind: "operation_in_progress"`.

## `create`

```
rtools git branch create [OPTIONS] <NAME>
  --base <BASE>   База: локальная ветка или remote-tracking ref (origin/dev); по умолчанию HEAD
  --checkout      Переключиться на новую ветку после создания
```

- Источник: `HEAD` (в т. ч. detached HEAD — ветка создаётся на detached-коммите,
  `HEAD` остаётся detached) или `--base <BRANCH>`. Неразрешённая база —
  `branch_not_found`.
- Unborn `HEAD` (нет коммитов) при базе по умолчанию — `unborn_head`.
- Существующая ветка или конфликт пространства имён (`a` vs `a/x`) —
  `branch_exists`; существующие ref-ы никогда не перезаписываются.
- `--checkout` проверяет чистоту рабочего дерева и отсутствие операции в процессе
  **до** создания ref-а; при сбое переключения ветка откатывается.
- JSON:

```json
{"success":true,"operation":"create","branch":"feature/x","base":"main",
 "commit":"<sha>","checked_out":false,"current_branch":"main","detached_head":false}
```

## `checkout`

```
rtools git branch checkout <NAME | remote/branch>
```

- Локальная ветка переключается напрямую.
- Явный `<remote>/<branch>` (первый компонент — настроенный remote или существует
  `<remote>/<branch>` как remote-tracking ref): если локальной ветки нет, она
  создаётся из **локального** remote-tracking ref и проверяется/переключается;
  сеть не используется (`git fetch` не выполняется).
- Требуется чистое рабочее дерево (`dirty_worktree`) и отсутствие операции в
  процессе (`operation_in_progress`). Никакого auto-stash и force-checkout.
- Ветка, уже выписанная в другом worktree, отклоняется (`git` / runtime).
- JSON:

```json
{"success":true,"operation":"checkout","branch":"dev","remote":null,"upstream":null,
 "commit":"<sha>","previous_branch":"main","previous_detached_head":false,
 "created_local_branch":false}
```

## `rename`

```
rtools git branch rename <OLD_NAME> <NEW_NAME>
```

- `OLD_NAME` должен существовать (`branch_not_found`), `NEW_NAME` — нет
  (`branch_exists`, включая конфликты `a` / `a/x`).
- Если переименовывается текущая ветка, `HEAD` следует за ней (`was_current: true`);
  при detached `HEAD` он остаётся detached.
- Конфигурация `branch.<old>.*` (upstream tracking и т. п.) переносится на
  `branch.<new>.*`; удалённые ветки не переименовываются.
- Ветка, выписанная в другом worktree, не переименовывается.
- JSON:

```json
{"success":true,"operation":"rename","old_name":"old","new_name":"new","commit":"<sha>",
 "was_current":false,"detached_head":false,"upstream":"origin/old"}
```

## `delete`

```
rtools git branch delete [OPTIONS] <NAME>
  --remote <REMOTE>   Удалить ветку на remote вместо локальной
  --force             Удалить даже не полностью влитую в HEAD локальную ветку
  --yes               Подтвердить без интерактива (обязательно без TTY)
```

- **Локально (по умолчанию):**
  - Текущая ветка не удаляется: `kind: "current_branch"`.
  - По умолчанию удаляется только ветка, полностью влитая в `HEAD`
    (`is_ancestor(branch, HEAD)`). Не влитая — `kind: "branch_not_merged"`.
  - `--force` разрешает удаление не влитой ветки и требует **отдельного** второго
    подтверждения (после предупреждения о потере коммитов; в не-TTY достаточно
    `--yes`, как и для основного подтверждения).
  - Ветка, выписанная в другом worktree, отклоняется.
- **На remote (`--remote <REMOTE>`):** выполняется
  `git push <remote> <delete-flag> refs/heads/<name>` (флаг `--delete`); локальная ветка и её tracking
  настройки не изменяются, устаревший локальный remote-tracking ref удаляется после
  успешного удаления на remote. Несуществующая ветка на remote —
  `branch_not_found`.
- **Подтверждение.** Проверки (имя, merge-статус, текущая ветка, remote) выполняются
  до запроса подтверждения. В интерактивном TTY перед вопросом печатается
  человекочитаемая сводка (`management_text`), затем `confirm_action` спрашивает
  `yes`/`no`; для не влитой ветки с `--force` задаётся **второй, отдельный** вопрос
  с предупреждением о возможной потере коммитов. В не-TTY без `--yes` —
  `kind: "confirmation_required"`, exit `2`, ничего не изменено (с `--yes`
  подтверждение не запрашивается и команда выполняется). Интерактивная отмена —
  exit `0`, ничего не удалено.
- JSON:

```json
{"success":true,"operation":"delete","branch":"feature/old","scope":"local",
 "commit":"<sha>","merged":true,"force":false}
```

Для remote: `"scope":"remote"`, `"remote":"origin"`, поле `merged` отсутствует.

## `track`

```
rtools git branch track <UPSTREAM> [--local <LOCAL>] [--force]
  <UPSTREAM>        <remote>/<branch> (первый компонент — remote, остальное — имя ветки)
  --local <LOCAL>   Локальная ветка (по умолчанию текущая)
  --force           Заменить существующий другой upstream
```

- Невалидный формат `<remote>/<branch>` — `invalid_arguments`; неизвестный remote —
  `remote_not_found`; отсутствующий локальный remote-tracking ref —
  `branch_not_found` (сначала выполните `git fetch <remote>`).
- Без `--local` используется текущая ветка; при detached `HEAD` — `detached_head`
  (нужно указать `--local <branch>`), при unborn `HEAD` — `unborn_head`.
- Если отдельный upstream уже настроен и отличается: без `--force` — отказ
  `kind: "upstream_exists"` (`branch already tracks ...`), с `--force` — замена.
  Совпадающий upstream — идемпотентный успех с `"changed": false`.
- Ничего не merge/rebase/fetch и не меняет рабочее дерево/историю; после записи
  upstream проверяется обратным чтением.
- JSON:

```json
{"success":true,"operation":"track","branch":"dev","remote":"origin","remote_branch":"dev",
 "upstream":"origin/dev","previous_upstream":null,"changed":true}
```

## `publish`

```
rtools git branch publish [OPTIONS] <NAME>
  --remote <REMOTE>     Remote (по умолчанию origin)
  --no-set-upstream     Не передавать -u (не менять upstream)
```

- Проверяет: локальная ветка существует (`branch_not_found`), remote настроен
  (`remote_not_found`), ветка на remote через `git ls-remote --heads <remote> <name>`.
- Если ветка на remote уже есть:
  - `remote_oid == local_oid` — push (обновляет существующую);
  - `remote_oid` является предком `local_oid` — fast-forward push (обновляет
    существующую);
  - иначе (локальная позади, diverged, или коммит remote не загружен локально —
    «unfetched remote commit») — отказ `kind: "remote_diverged"` (exit `2`),
    ничего не отправлено. `--force` не поддерживается.
- Выполняется `git -c push.followTags=false push [-u] <remote> refs/heads/<name>:refs/heads/<name>`
  (теги не пушатся). После push удалённый oid перечитывается и сверяется с
  ожидаемым; при расхождении — `push_rejected`.
- Oшибки аутентификации/недоступности remote — exit `1` (`authentication` /
  `git` / `remote_not_found` — см. таблицу kinds ниже).
- JSON:

```json
{"success":true,"operation":"publish","branch":"feature/x","remote":"origin",
 "upstream":"origin/feature/x","commit":"<sha>","previous_remote_commit":null,
 "remote_branch_existed":false,"pushed":true,"updated_existing":false}
```

С `--no-set-upstream` поле `upstream` содержит фактически настроенный upstream
ветки (если есть), а не обязательно `<remote>/<branch>`.

## Таблица `error.kind`

| `kind` | Когда |
|---|---|
| `invalid_branch_name` | невалидное имя ветки |
| `invalid_arguments` | невалидные аргументы (формат `<remote>/<branch>`, одинаковые old/new, неподдерживаемый `--format` и т. п.) |
| `branch_exists` | ветка (или конфликтующий namespace `a` / `a/x`) уже существует |
| `branch_not_found` | нет локальной ветки / remote-tracking ref / ветки на remote |
| `upstream_exists` | у ветки уже настроен другой upstream (без `--force`) |
| `current_branch` | попытка удалить текущую ветку |
| `detached_head` | нужна текущая ветка, а `HEAD` detached (без `--local`) |
| `unborn_head` | нет коммитов |
| `dirty_worktree` | незакоммиченные изменения (checkout / create --checkout) |
| `operation_in_progress` | незавершённый merge/rebase/cherry-pick/revert |
| `remote_not_found` | remote не настроен / недоступен |
| `remote_diverged` | ветка на remote содержит коммиты не из локальной (behind/diverged/unfetched) |
| `branch_not_merged` | удаление не влитой ветки без `--force` |
| `confirmation_required` | `delete` в не-TTY без `--yes` |
| `authentication` | ошибка аутентификации при сетевой операции |
| `push_rejected` | push отклонён / non-fast-forward / не удалось отправить ref-ы |
| `not_found` | путь не найден |
| `not_a_repository` | путь не является git-репозиторием (или это не каталог) |
| `outside_workspace` | путь/симлинк выходит за пределы workspace |
| `io` | ошибка ввода-вывода |
| `git` | прочие ошибки git/libgit2/CLI |
| `runtime` | прочая runtime-ошибка |
| `protected_branch` | (зарезервировано) |

## Примеры

```bash
# Создать ветку от main и сразу переключиться
rtools git branch create feature/x --base main --checkout

# Создать ветку от remote-tracking ref без сети и переключиться
rtools git branch checkout origin/dev

# Переименовать текущую ветку (upstream сохраняется)
rtools git branch rename feature/x feature/y

# Удалить влитую ветку (в скрипте нужен --yes)
rtools git branch delete feature/old --yes

# Принудительно удалить не влитую ветку (второе подтверждение, в скрипте --yes)
rtools git branch delete wip --force --yes

# Удалить ветку на remote (локальная ветка остаётся)
rtools git branch delete feature/old --remote origin --yes

# Настроить upstream на существующий remote-tracking ref
rtools git branch track origin/main --local dev

# Опубликовать ветку (upstream ставится по умолчанию)
rtools git branch publish feature/x --remote origin
rtools git branch publish feature/x --no-set-upstream
```

## Тесты

- Интеграционные (временные репозитории + локальный bare remote, без сети и моков):
  `crates/rtools/tests/git_branch_management.rs`.
- Unit-тесты валидации/парсинга/классификации/JSON/text:
  `crates/rtools/src/git/branch/management/mod.rs` (`mod tests`).
- Help-снимки: `crates/rtools/tests/snapshots/help_git_branch*.txt`.
