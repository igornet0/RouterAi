# `rtools git` — инструменты работы с git

Документация по `rtools git` разбита по одному файлу на инструмент/семейство команд.
Каждый файл в этой папке (`docs/tools/git/`) описывает один инструмент или группу
GitHub CLI; индекс — в [`git/README.md`](./git/README.md).

| Tool / семейство | Permissions | Файл |
|---|---|---|
| `git.status` | `FsRead` | [`git/status.md`](./git/status.md) |
| `git.diff` | `FsRead` | [`git/diff.md`](./git/diff.md) |
| `git.log` | `FsRead` | [`git/log.md`](./git/log.md) |
| `git.blame` | `FsRead` | [`git/blame.md`](./git/blame.md) |
| `git.branch` (legacy `list`) | `FsRead` | [`git/branch.md`](./git/branch.md) |
| `rtools git branch` — Local Branch Management v1.2 + v1.3 (`list/view/config/validate/diff/sync/restore/backups`, `config discover/generate/import-legacy/check/show`) | локально | [`git/branch-policy.md`](./git/branch-policy.md) |
| `rtools git branch create\|checkout\|rename\|delete\|track\|publish` — Git Branch Management: локальные Git-операции с ветками (ref-ы, checkout, rename, delete, upstream, publish/push; файлы политики не затрагиваются) | локально + remote для `delete --remote`/`publish` | [`git-branch-management.md`](./git-branch-management.md) |
| `rtools git merge <source> <target>` — merge с политикой `target` из Git-дерева `target` (план, подтверждение, reconciliation, без auto-commit/push; опционально `--ci`/`--ci-on-fail`/`--abort`) | локально | [`git/branch-policy.md`](./git/branch-policy.md) |
| `rtools git ci` — локальный CI-движок (`.github/ci.toml`, этапы, `list/run/plan/history/report/init`, история в `.rtools/ci/runs/`, доверие к конфигу) | локально (shell-команды этапов) | [`git/ci.md`](./git/ci.md) |
| `git.changes` | `FsRead` | [`git/changes.md`](./git/changes.md) |
| `git.commit` | `GitWrite` (mutating) | [`git/commit.md`](./git/commit.md) |
| `rtools git github` | GitHub PAT (optional) | [`git/github.md`](./git/github.md) |
| `rtools git repo` | GitHub PAT (optional) | [`git/repo.md`](./git/repo.md) |
| `rtools git issue` | GitHub PAT | [`git/issue.md`](./git/issue.md) |
| `rtools git pr` | GitHub PAT | [`git/pr.md`](./git/pr.md) |
| `rtools git milestone` | GitHub PAT | [`git/milestone.md`](./git/milestone.md) |
| `rtools git label` | GitHub PAT | [`git/label.md`](./git/label.md) |
| `rtools git actions` | GitHub PAT | [`git/actions.md`](./git/actions.md) |
| `rtools git tag` | GitHub PAT | [`git/tag.md`](./git/tag.md) |
| `rtools git release` | GitHub PAT | [`git/release.md`](./git/release.md) |

### Общие сведения

Все локальные `git.*` инструменты (`status`, `diff`, `log`, `blame`, `branch`, `changes`,
`commit`) работают через `git2` без внешних сабпроцессов. Read-only инструменты
объявляют `Permissions::read()`; `git.commit` — единственный mutating-tool, требует
`Permissions::git_write()` (`FsRead` + `FsWrite` + `GitWrite`). Все инструменты
используют `WorkspaceSecurity::resolve_existing` и `ensure_repo_in_workspace` — `.git`
должен находиться внутри workspace, иначе `OutsideWorkspace`.

GitHub-интеграция CLI (`issue`, `pr`, `milestone`, `label`, `actions`, `tag`, `release`,
`github check`, `repo`) использует общие слои `rtools::github` (`GitHubClient`,
`RepositoryResolver`, `GitHubService`, `IssueService`, `CommentService`,
`MilestoneService`, `LabelService`, `PullRequestService`, `ActionsService`,
`TagService`, `ReleaseService`, `OutputFormatter`) и GitHub REST API (GraphQL — для
`pr ready/draft` и auto-merge).

Local Branch Management (`rtools git branch <sub>`) — полностью локальная (без GitHub API)
подсистема `crates/rtools/src/git/branch/**`: Branch Manifest / Policy, сравнение и
синхронизация состава веток.

### Local Branch Management v1.2 + v1.3

- **v1.2:** политика одной ветки в `.rtools/branch.toml` (в дереве ветки), команды
  `list/view/config/validate/diff/sync/restore/backups`. Legacy-файлы продолжают
  работать без изменений.
- **v1.3 — `.github/branch.toml`:** мульти-ветвевая конфигурация
  (`[settings] version = 1`, `default_policy`, `[branches.<name>]` с
  `policy = "managed"|"unmanaged"`, `include`, `exclude`). Приоритет политики ветки:
  `[branches.<name>]` в `.github/branch.toml` → legacy `.rtools/branch.toml` (если в
  `.github/branch.toml` нет явного `unmanaged`) → политики нет. Ветка без записи в
  `.github/branch.toml` не считается `managed`; `default_policy` используется только
  генератором. Невалидный файл — ошибка с диагностикой (exit 2).
- **Branch Policy Auto Discovery & Generator:**
  - `rtools git branch config discover [--branches dev,main] [--json]` — read-only анализ
    локальных веток по Git-деревьям и истории (без checkout/index/working tree):
    Common files, Branch-specific files, Modified files, Shared directories,
    Branch-specific directories, Deleted paths, Uncertain paths; untracked-файлы в
    политику не попадают. Отсутствие файла **не** трактуется как запрет:
    `deliberately-excluded` / `missing-from-history` / `not-yet-ported` / `unknown`, при
    неуверенности auto-exclude не создаётся.
  - `rtools git branch config generate [--branches ...] [--output .github/branch.toml] [--apply] [--dry-run] [--yes]`
    — dry-run по умолчанию; запись только с `--apply` (подтверждение, в non-TTY нужен
    `--yes`), атомарно (tmp + rename), с бэкапом в
    `<git-common-dir>/rtools-branch-backups/`; идемпотентно; в TTY без `--branches`
    запускается интерактивный мастер.
  - `rtools git branch config import-legacy [--output ...] [--apply] [--dry-run] [--yes]`
    — перенос legacy-политик в `.github/branch.toml`; конфликт с существующей записью
    останавливает импорт до записи; legacy-файлы не удаляются.
  - `rtools git branch config check` / `config show [--json]` — проверка и effective-политики
    по веткам (exit 2 на невалидном файле).
  - Флаги `--json` (синоним `--format json`), `--pretty`, `--quiet`, `--workspace`,
    `--branches`, `--output`, `--apply`, `--dry-run`, `--yes`.
- **`rtools git merge <source> <target>`:** политика `target` берётся из Git-дерева
  `target` (не из рабочего дерева) и проверяется до и после merge. План (dry-run по
  умолчанию) показывает ожидаемый состав дерева; `--apply` выполняет merge без
  auto-commit после подтверждения (`--yes` в non-TTY), затем reconciliation запрещённых
  Git-tracked файлов с бэкапом; конфликты не обходятся (merge отменяется, exit 2);
  `--commit` (отдельное подтверждение) создаёт merge commit только после успешной
  проверки политики; push не выполняется. Подробности, JSON-схемы и exit codes — в
  [`git/branch-policy.md`](./git/branch-policy.md).
- Аудит реализации: [`docs/audits/BRANCH_POLICY_DISCOVERY.md`](../audits/BRANCH_POLICY_DISCOVERY.md).

### Local CI (`rtools git ci`)

- **`.github/ci.toml`:** `[ci] version = 1`, `fail_fast = false`, `[ci.environment] offline = false`,
  `[stages.<name>]` с `enabled`/`command` (+ опционально `depends_on`). Встроенные этапы:
  `format` (`cargo fmt --all -- --check`), `check` (`cargo check --workspace --all-targets`),
  `clippy` (`cargo clippy --workspace --all-targets -- -D warnings`, после `check`), `test`
  (`cargo test --workspace --no-fail-fast`), `docs` (`cargo doc --workspace --no-deps`),
  `security` (`cargo audit`, disabled по умолчанию, `skipped` без `cargo-audit`), плюс
  пользовательские этапы (`custom` и др.). Неизвестные поля — предупреждения `unknown field`.
- **CLI:** `rtools git ci` (= `ci run`), `ci list`, `ci run [STAGES]...` (`--stage`,
  `--stages`, `--jobs N`, `--fail-fast`, `--offline`, `--verbose`, `--dry-run`, `--yes`,
  `--trust`, `--label`), `ci plan`, `ci history [--limit N]`, `ci report <RUN_ID> [--verbose]`,
  `ci init [--force]`; везде `--format json`/`--json`, `--pretty`, `--quiet`, `--workspace`.
- **Выполнение:** команды этапов — `sh -c` в корне репозитория с `RTOOLS_CI=1`,
  `RTOOLS_CI_STAGE`, `RTOOLS_CI_RUN_ID`; при offline — `CARGO_NET_OFFLINE=true`; Cargo
  target — `<repo>/target` (если существует) или `.rtools/ci/target`. Независимые этапы
  параллельны до `--jobs` (по умолчанию CPU, 1..8); `clippy` после `check`; упавшая
  зависимость → `blocked`; `--fail-fast` → `skipped` (`fail-fast: a previous stage failed`).
  История: `.rtools/ci/runs/<run_id>/run.json` + `<stage>.log` (атомарная запись).
- **Безопасность:** `.github/ci.toml`, отличающийся от blob-а в `HEAD` (изменён/untracked/
  принесён merge-ем/detached HEAD), — `untrusted`: `run` отказывает (exit 2) без `--yes`
  (один запуск), `--trust` (персистентный грант `.rtools/ci/trust/<sha256>.json` для точного
  содержимого) или TTY-подтверждения. `list`/`plan`/`--dry-run` ничего не выполняют и
  согласия не требуют. Изменение конфига инвалидирует грант.
- **Merge-интеграция:** `rtools git merge <source> <target> --ci [--ci-on-fail keep|abort]` —
  CI запускается после reconciliation и до merge-коммита; при FAIL коммит не создаётся
  (exit 2): `keep` (по умолчанию) оставляет согласованный merge незакоммиченным
  (`ci_action = kept-uncommitted`), `abort` откатывает ветку (`ci_action = aborted`).
  `rtools git merge --abort` отменяет незакоммиченный merge (без `SOURCE`/`TARGET`).
- **Exit codes:** `0` — успех; `1` — этап упал (CI FAIL); `2` — невалидные аргументы/конфиг,
  недоверенный конфиг без согласия, неизвестный `RUN_ID`, merge с FAIL CI.
- Подробности — [`git/ci.md`](./git/ci.md), аудит —
  [`docs/audits/CI_ENGINE.md`](../audits/CI_ENGINE.md).

### Git Branch Management (`rtools git branch create|checkout|rename|delete|track|publish`)

- Реальные Git-операции над ветками, отдельные от Branch Policy Management: файлы
  `.github/branch.toml` и `.rtools/branch.toml` не читаются и не изменяются.
- `create <NAME> [--base <BRANCH>] [--checkout]` — создать ветку от `HEAD`/`--base`
  (по умолчанию без checkout); существующие ref-ы не перезаписываются.
- `checkout <NAME | remote/branch>` — переключение на локальную ветку или явный
  `<remote>/<branch>` (создаёт локальную tracking-ветку из локального remote-tracking
  ref, без сети); требуется чистое рабочее дерево, без auto-stash/force.
- `rename <OLD> <NEW>` — переименование локальной ветки (текущая — `HEAD` следует),
  upstream (`branch.<old>.*`) сохраняется; удалённые ветки не переименовываются.
- `delete <NAME> [--remote <REMOTE>] [--force] [--yes]` — удаление локальной ветки
  (по умолчанию только влитой в `HEAD`; текущая ветка запрещена; `--force` для
  не влитой — с отдельным подтверждением) или удалённой ветки (`--remote`); сводка
  печатается до запроса подтверждения, в не-TTY нужен `--yes`.
- `track <REMOTE>/<BRANCH> [--local <BRANCH>] [--force]` — настроить upstream
  локальной ветки (remote-tracking ref должен существовать; идемпотентно; без
  merge/rebase/fetch).
- `publish <NAME> [--remote <REMOTE>] [--no-set-upstream]` — push ветки (по умолчанию
  `-u`), никогда не force; при расхождении с remote — отказ `remote_diverged`.
- Вывод: `--format text|json`, `--pretty`, `--quiet`; JSON-ошибки
  `{success:false, operation, error:{kind, message}}`; exit `2` для ошибок
  аргументов/отказов/подтверждения, `1` для runtime/remote ошибок.
- Подробности, JSON-схемы, kinds и примеры — [`git-branch-management.md`](./git-branch-management.md).

- [`git/README.md`](./git/README.md) — индекс всех `docs/tools/git/*.md`.
- [`README.md`](./README.md) — индекс всех инструментов `rtools`.
- [`Code.md`](./Code.md) — `code.diff` (file-based unified diff, без git).
