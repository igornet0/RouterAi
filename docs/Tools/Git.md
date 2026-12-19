# `rtools git` — инструменты работы с git

Документация по `rtools git` разбита по одному файлу на инструмент/семейство команд.
Каждый файл в этой папке (`docs/Tools/git/`) описывает один инструмент или группу
GitHub CLI; индекс — в [`git/README.md`](./git/README.md).

| Tool / семейство | Permissions | Файл |
|---|---|---|
| `git.status` | `FsRead` | [`git/status.md`](./git/status.md) |
| `git.diff` | `FsRead` | [`git/diff.md`](./git/diff.md) |
| `git.log` | `FsRead` | [`git/log.md`](./git/log.md) |
| `git.blame` | `FsRead` | [`git/blame.md`](./git/blame.md) |
| `git.branch` (legacy `list`) | `FsRead` | [`git/branch.md`](./git/branch.md) |
| `rtools git branch` — Local Branch Management v1.2 + v1.3 (`list/view/config/validate/diff/sync/restore/backups`, `config discover/generate/import-legacy/check/show`) | локально | [`git/branch-policy.md`](./git/branch-policy.md) |
| `rtools git merge <source> <target>` — merge с политикой `target` из Git-дерева `target` (план, подтверждение, reconciliation, без auto-commit/push) | локально | [`git/branch-policy.md`](./git/branch-policy.md) |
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

- [`git/README.md`](./git/README.md) — индекс всех `docs/Tools/git/*.md`.
- [`README.md`](./README.md) — индекс всех инструментов `rtools`.
- [`Code.md`](./Code.md) — `code.diff` (file-based unified diff, без git).
