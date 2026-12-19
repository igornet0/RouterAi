# `rtools git repo` — информация о репозитории

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

| Команда | Назначение | Сеть |
|---|---|---|
| `rtools git repo info` | Метаданные репозитория из GitHub API (`GET /repos/{owner}/{repo}`) | да |
| `rtools git repo url` | Веб-URL репозитория (`https://github.com/owner/repo`) | нет |

### Флаги

Общие для обеих команд:

| Флаг | Описание |
|---|---|
| `--repo OWNER/REPO` | Явный репозиторий; приоритет выше git remote и `github.repository` |
| `--workspace PATH` | Workspace для поиска git remote (по умолчанию `.`) |
| `--json` | Вывод в JSON (синоним `--format json`); поддерживается `--pretty` |
| `--format text\|json` | Формат вывода; `csv`/`ndjson` не поддерживаются (exit 2) |
| `--quiet` | Подавить диагностику в stderr |

Дополнительно у `repo info` (как у `github check`): `--api-url URL` (env `GITHUB_API_URL`),
`--no-color`. Цвета включаются только при TTY и отключаются при `NO_COLOR=1` или
`--no-color`.

### `repo url`

Не обращается к сети: `owner/repo` определяется из `--repo`, git remote текущего
workspace или `repository` из `github.toml` (поддерживаются HTTPS и SSH remote,
включая `ssh://git@ssh.github.com:443/owner/repo.git`). Текстовый вывод — только URL
(удобно для подстановок: `$(rtools git repo url)`).

```bash
$ rtools git repo url
https://github.com/igornet0/RouterAi

$ rtools git repo url --json
{"owner":"igornet0","name":"RouterAi","full_name":"igornet0/RouterAi","url":"https://github.com/igornet0/RouterAi"}
```

### `repo info`

Текстовый вывод:

```text
igornet0/RouterAi  (public)
  url:           https://github.com/igornet0/RouterAi
  description:   Agent & tools workspace
  default branch: main
```

JSON-вывод:

```json
{
  "owner": "igornet0",
  "name": "RouterAi",
  "full_name": "igornet0/RouterAi",
  "url": "https://github.com/igornet0/RouterAi",
  "description": "Agent & tools workspace",
  "default_branch": "main",
  "private": false
}
```

`description` и `default_branch` опускаются, если API их не вернул; строка
`description:` в тексте печатается только для непустого описания.

Exit codes `repo info`: `0` — успех; `2` — `404 NotFound` (репозиторий не найден или
недоступен); `1` — остальные ошибки (сеть, HTTP, не удалось определить repo, невалидный
`--format` — также `2`).

---
