# `docs/tools/git/` — индекс документации по инструментам git

Один файл на инструмент/семейство команд `rtools git`. Обзор и общие сведения —
[`Git.md`](../Git.md).

## Локальные инструменты (`git.*`, `git2`, без сети)

| Инструмент | CLI | Файл |
|---|---|---|
| `git.status` — working-tree status | `rtools git status` | [`status.md`](./status.md) |
| `git.diff` — unified diff | `rtools git diff` | [`diff.md`](./diff.md) |
| `git.log` — commit history | `rtools git log` | [`log.md`](./log.md) |
| `git.blame` — per-line authorship | `rtools git blame` | [`blame.md`](./blame.md) |
| `git.branch` — список веток (legacy, read-only) | `rtools git branch [PATH] [--name NAME]` | [`branch.md`](./branch.md) |
| `git.changes` — агрегированный отчёт об изменениях | `rtools git changes` | [`changes.md`](./changes.md) |
| `git.commit` — создание коммита (`GitWrite`) | `rtools git commit` | [`commit.md`](./commit.md) |

## Local Branch Management (v1.2 + v1.3, полностью локально)

| Команды | CLI | Файл |
|---|---|---|
| `list/view/config/validate/diff/sync/restore/backups` — Branch Manifest/Policy в `.rtools/branch.toml` | `rtools git branch <sub>` | [`branch-policy.md`](./branch-policy.md) |
| `config discover/generate/import-legacy/check/show` — Branch Policy Auto Discovery & Generator, `.github/branch.toml` (несколько веток, приоритет над legacy) | `rtools git branch config <sub>` | [`branch-policy.md`](./branch-policy.md) |
| `create/checkout/rename/delete/track/publish` — **Git Branch Management**: реальные Git-операции с ветками (ref-ы, checkout, upstream, push), файлы политики не читаются и не изменяются | `rtools git branch create\|checkout\|rename\|delete\|track\|publish <sub>` | [`../git-branch-management.md`](../git-branch-management.md) |
| `merge <source> <target>` — merge с политикой `target` из Git-дерева `target`, план, reconciliation запрещённых Git-tracked файлов, `--commit` только после проверки политики, опциональный локальный CI (`--ci`, `--ci-on-fail=keep|abort`), `--abort` | `rtools git merge <source> <target>` | [`branch-policy.md`](./branch-policy.md) |
| `rtools git ci` — локальный CI-движок: этапы в `.github/ci.toml` (или встроенные дефолты), `list`/`run`/`plan`/`history`/`report`/`init`, история в `.rtools/ci/runs/`, согласие на недоверенный конфиг (`--yes`/`--trust`) | `rtools git ci [PATH] [COMMAND]` | [`ci.md`](./ci.md) |

Новое в v1.3: `.github/branch.toml` (`[settings] version = 1`, `default_policy`,
`[branches.<name>]` с `policy = "managed"|"unmanaged"`, `include`, `exclude`), read-only
`config discover`, dry-run `config generate`, `config import-legacy`, `config check`,
`config show`, интерактивный мастер `generate` в TTY и локальный `rtools git merge`.
Аудит: [`docs/audits/BRANCH_POLICY_DISCOVERY.md`](../../audits/BRANCH_POLICY_DISCOVERY.md).

## Local CI (`rtools git ci`, полностью локально)

Локальный CI-движок без GitHub API, без auto-commit и push: этапы и команды в
`.github/ci.toml` (или встроенные дефолты: `format`, `check`, `clippy` после `check`,
`test`, `docs`, `security` — disabled и пропускается без `cargo-audit`; пользовательские
этапы в `[stages.<name>]`), `rtools git ci list|run|plan|history|report|init`, флаги
`--offline`, `--verbose`, `--format json`/`--json`, `--jobs`, `--fail-fast`, `--dry-run`,
`--yes`, `--trust`. История прогонов — `.rtools/ci/runs/<run_id>/` (`run.json` + логи).
Недоверенный `.github/ci.toml` (изменён/untracked/принесён merge-ем/detached HEAD) не
выполняется без явного согласия. `rtools git merge --ci [--ci-on-fail keep|abort]` запускает
CI на согласованном незакоммиченном результате merge до создания коммита; при FAIL merge не
коммитится (keep — оставить незакоммиченным, abort — откатить), `rtools git merge --abort`
отменяет незакоммиченный merge.

Подробности, формат конфига, JSON-схемы и exit codes — в [`ci.md`](./ci.md). Аудит:
[`docs/audits/CI_ENGINE.md`](../../audits/CI_ENGINE.md).

Legacy-вызов `rtools git branch [PATH] --name` описан в [`branch.md`](./branch.md).

Git Branch Management (`create`, `checkout`, `rename`, `delete`, `track`, `publish`) —
отдельная от Branch Policy Management подсистема реальных Git-операций — описана в
[`git-branch-management.md`](../git-branch-management.md).

## GitHub CLI (`rtools git ...`, REST API / GraphQL, GitHub PAT)

| Семейство | CLI | Файл |
|---|---|---|
| Диагностика GitHub API, токена и доступа к репозиторию | `rtools git github check` | [`github.md`](./github.md) |
| Информация о репозитории и его веб-URL | `rtools git repo info\|url` | [`repo.md`](./repo.md) |
| GitHub Issues | `rtools git issue <sub>` | [`issue.md`](./issue.md) |
| GitHub Pull Requests | `rtools git pr <sub>` | [`pr.md`](./pr.md) |
| GitHub Milestones | `rtools git milestone <sub>` | [`milestone.md`](./milestone.md) |
| GitHub Labels | `rtools git label <sub>` | [`label.md`](./label.md) |
| GitHub Actions | `rtools git actions <sub>` | [`actions.md`](./actions.md) |
| GitHub Tags | `rtools git tag <sub>` | [`tag.md`](./tag.md) |
| GitHub Releases | `rtools git release <sub>` | [`release.md`](./release.md) |

## См. также

- [`Git.md`](../Git.md) — обзор `rtools git`, таблица инструментов и общие сведения.
- [`git-branch-management.md`](../git-branch-management.md) — `rtools git branch create|checkout|rename|delete|track|publish` (Git Branch Management).
- [`tools/README.md`](../README.md) — индекс всех инструментов `rtools` и exit codes.
- [`tools/Code.md`](../Code.md) — `code.diff` (file-based unified diff, без git).
