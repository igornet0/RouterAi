# `rtools git github` — диагностика GitHub API

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

`rtools git github check` проверяет доступность GitHub REST API, валидность токена и
доступность репозитория. Команда полезна как первый шаг настройки или в CI.

### Команда и флаги

| Команда | Назначение |
|---|---|
| `rtools git github check` | Проверить API (`GET /`), токен (`GET /user`, если токен задан) и репозиторий (`GET /repos/{owner}/{repo}`, если repo определён) |

| Флаг | Описание |
|---|---|
| `--api-url URL` (env `GITHUB_API_URL`) | Переопределить базовый URL REST API |
| `--repo OWNER/REPO` | Явный репозиторий; приоритет выше git remote и `github.repository` |
| `--workspace PATH` | Workspace для поиска git remote (по умолчанию `.`) |
| `--json` | Вывод в JSON (синоним `--format json`); поддерживается `--pretty` |
| `--format text\|json` | Формат вывода; `csv`/`ndjson` не поддерживаются (exit 2) |
| `--no-color` | Отключить ANSI-цвета |
| `--quiet` | Подавить диагностику в stderr |

`--repo` можно указать до подкоманды (`rtools git --repo owner/repo github check`) или после
неё (`rtools git github check --repo owner/repo`); действует одинаково для `github`, `repo`,
`issue`, `milestone` и `label`.

Репозиторий для `check` необязателен: если GitHub remote не найден и `--repo` не задан,
команда всё равно проверяет API и токен (в поле `repository` будет `null`). Ошибка
резолва репозитория сама по себе не считается ошибкой `check`.

Токен не требуется — без него `check` работает в режиме публичного чтения.
Источники токена и конфигурации описаны в разделе
[Аутентификация и конфигурация](./issue.md#аутентификация-и-конфигурация).

### Текстовый вывод

```text
✓ API: https://api.github.com (ok)
✓ Token: valid, user: igornet0
✓ Repository: igornet0/RouterAi (ok)
Status: ok
```

Без токена строка выглядит как `✗ Token: no token configured`, невалидный токен —
`✗ Token: invalid or rejected`. Если строка `message` содержит причины ошибок, они
печатаются перед `Status:`.

### JSON-вывод

```json
{
  "api_url": "https://api.github.com",
  "status": "ok",
  "api_reachable": true,
  "token_present": true,
  "token_valid": true,
  "username": "igornet0",
  "repository": "igornet0/RouterAi",
  "repository_accessible": true,
  "message": null
}
```

`status`:

| Значение | Смысл | Exit code |
|---|---|---|
| `ok` | API доступен, токен валиден (если задан), репозиторий доступен (если определён) | `0` |
| `unauthenticated` | Токен не задан, но API и репозиторий доступны (публичное чтение) | `0` |
| `error` | Сетевая ошибка, отклонённый токен или нет доступа к репозиторию; причина в `message` | `1` |

Все проверки выполняются независимо, поэтому `check` сообщает одновременно о состоянии
токена и репозитория (например, токен отклонён, но публичный репозиторий читается).
Недоступность API по сети (transport error) — всегда `status: "error"`.

### Примеры

```bash
# Проверка с токеном из GITHUB_TOKEN
rtools git github check

# JSON и явный репозиторий
rtools git github check --repo owner/repo --json --pretty

# Пользовательский endpoint (GitHub Enterprise)
rtools git github check --api-url https://ghe.example.com/api/v3
```

---
