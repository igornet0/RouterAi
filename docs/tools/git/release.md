# `rtools git release` — GitHub Releases, assets и changelog

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

Управление GitHub Releases через REST API (`/repos/{o}/{r}/releases`,
`/releases/{id}/assets`, `/releases/assets/{id}`, `/compare/...`). Реализован слоем
`rtools::github::releases` (`ReleaseService` + модули `types`, `operations`, `assets`,
`notes`, `validation`); CLI — `crates/rtools/src/cli/release.rs`. Отдельного
HTTP-клиента нет: используется общий `GitHubClient`, в том числе потоковые методы
`get_stream` и `post_stream` (загрузка/выгрузка больших файлов без чтения целиком в
память). Аутентификация, репозиторий, пагинация, rate limit и маппинг ошибок — как у
`git issue`.

### Команды

| Команда | Назначение |
|---|---|
| `rtools git release list` | Список релизов (`--draft`, `--prerelease`, `--published`, `--limit` по умолчанию 30 / `0` — все, `--page`). `GET /releases` (пагинация `Link`), фильтры применяются клиентски |
| `rtools git release latest` | Последний опубликованный релиз (`GET /releases/latest`); отсутствие — `NotFound` (exit 2) |
| `rtools git release view <TAG>` | Релиз по тегу (`GET /releases/tags/{tag}`), включая notes и встроенные assets |
| `rtools git release create` | Создать релиз: `--tag` (обязателен), `--title`, `--notes` / `--notes-file`, `--draft`, `--prerelease`, `--target` (по умолчанию `main`), `--generate-notes`. Если тега ещё нет, GitHub создаёт его из `--target` |
| `rtools git release edit <TAG>` | Изменить релиз (`PATCH /releases/{id}`, id находится через `GET /releases/tags/{tag}`): `--title`, `--notes`, `--notes-file`, `--draft[=BOOL]` (публикация драфта: `--draft=false`; обратно в драфт: `--draft=true`), `--prerelease[=BOOL]`, `--tag-name`, `--target`, `--make-latest true\|false\|legacy` |
| `rtools git release delete <TAG>` | Удалить релиз (`DELETE /releases/{id}`); git-тег сохраняется; требуется подтверждение |
| `rtools git release assets <TAG>` | Список assets релиза (`GET /releases/{id}/assets`, пагинация): имя, размер, MIME, id, число скачиваний, `sha256:` digest (если GitHub его отдаёт) |
| `rtools git release upload <TAG> <FILE>` | Загрузить файл ассетом (потоково): `--name`, `--content-type`, `--clobber` (заменить одноимённый ассет), `--max-bytes` (по умолчанию 2 GiB) |
| `rtools git release download <TAG>` | Скачать ассеты в каталог (потоково): `--output <DIR>` (по умолчанию текущий), `--asset <NAME>` (только один), `--clobber` (перезаписать существующие; иначе пропуск) |
| `rtools git release asset delete <TAG> <NAME>` | Удалить один ассет по имени (`DELETE /releases/assets/{id}`); требуется подтверждение |
| `rtools git release notes generate --from <REF> --to <REF>` | Детерминированный changelog между двумя refs: `--title` (заголовок `# <title> <to>`), `--output <FILE>` (записать Markdown в файл) |
| `rtools git release validate <TAG>` | Read-only проверка готовности релиза (ничего не публикует): `--expect-asset <NAME>` (повторяемый), `--require-ci`, `--require-checks` |

Все подкоманды принимают общие флаги `--json`, `--pretty`, `--no-color`,
`--format text|json`, `--quiet`, `--workspace`, `--api-url` (`GITHUB_API_URL`),
`--repo`. `--format csv|ndjson` не поддерживается (exit 2). `--yes` есть только у
`release delete` и `release asset delete`.

### `release list`, `latest`, `view`

`list` запрашивает `GET /releases?per_page=100` (пагинация по `Link`); `--draft`,
`--prerelease`, `--published` фильтруют по `draft`/`prerelease` (published = не draft и
не prerelease). `--page N` запрашивает одну страницу (`per_page` = `--limit`, при
`--limit 0` — 100) и возвращает её как есть (клиентские фильтры и обрезка по `--limit`
применяются только без `--page`). Состояние релиза нормализуется в
`published` / `draft` / `prerelease`. `view` и `latest` показывают notes (секция
`── Notes ──`) и встроенные ассеты (`── Assets (N) ──`).

### `release create` и `release edit`

- `--notes-file <FILE>` читает тело из файла (путь относительно `--workspace`; файл вне workspace, абсолютный путь или `..` — exit 2 без запроса; нечитаемый файл — exit 2 без запроса).
  `--notes` и `--notes-file` вместе — exit 2. `--generate-notes` вместе с
  `--notes`/`--notes-file` — exit 2 (GitHub отклоняет такую комбинацию).
- Тело релиза обрезается по краям (`trim`); пустое тело в запрос не попадает.
- `create` без `--title` создаёт релиз без `name` (GitHub покажет тег); с `--draft`
  и/или `--prerelease` в запрос уходят `draft: true` / `prerelease: true`;
  `--generate-notes` → `generate_release_notes: true`.
- `edit` без единого изменяющего флага — exit 2 без сети (`nothing to edit`).
  `--draft=false` публикует драфт (релиз становится `published`), `--draft=true`
  возвращает релиз в драфт. `--make-latest` принимает `true|false|legacy`
  (`yes/no/1/0` тоже). `--tag-name` переименовывает тег релиза, `--target` меняет
  `target_commitish`.

### `release upload` — потоковая загрузка, проверка целостности

1. Читает метаданные локального файла (отсутствует/не обычный файл — exit 2).
2. Проверяет размер: больше `--max-bytes` (по умолчанию 2 GiB; суффиксы `K`/`M`/`G`) —
   exit 2 до любых запросов.
3. Определяет MIME по расширению встроенной таблицей (без крейта `mime`): `.tar`/`.tgz`/`.gz` →
   `application/gzip`, `.zip` → `application/zip`, `.md` → `text/markdown`,
   `.txt` → `text/plain`, `.png` → `image/png`, `.json` → `application/json`;
   бинарники без расширения/`.exe`/`.deb`/`.rpm` → `application/octet-stream`
   (fallback). Если `--content-type` задан, используется он. Имя ассета — `--name`
   или имя файла; проверяется на допустимость (без `/`, `..`).
4. Находит релиз по тегу (`GET /releases/tags/{tag}`). Если одноимённый ассет уже
   есть: без `--clobber` — `409 Conflict` (exit 2) с подсказкой про `--clobber`, POST не
   отправляется; с `--clobber` — `DELETE /releases/assets/{id}`, затем загрузка.
5. Считает локальный SHA-256 (lowercase hex) и потоково отправляет файл на URL из
   `upload_url` релиза (GitHub отдаёт
   `https://uploads.github.com/repos/.../releases/{id}/assets{?name,label}`): шаблон
   `{...}` отбрасывается, параметр `name=<urlencoded>` добавляется к URL. Токен
   отправляется только на доверенный хост — хост/схему `api_base` либо
   `https://uploads.github.com` (без порта); если `upload_url` отсутствует или указывает на
   посторонний хост, используется fallback
   `{api_base}/repos/{o}/{r}/releases/{id}/assets?name=<name>` (запрос на посторонний хост
   с `Authorization` отклоняется `Validation` до отправки). `Content-Type` — определённый
   MIME, `Content-Length` — размер файла; прогресс (`Uploading: ... (N%)`) печатается в
   `stderr` и только в текстовом режиме.
6. Перечитывает `GET /releases/{id}/assets` и сверяет размер и `sha256:` digest (если
   GitHub его вернул). В ответе: `size_verified`, `digest_verified?`, `sha256`,
   `replaced`, `warnings`.

### `release download` — проверка размера и digest

1. Находит релиз и список ассетов (`GET /releases/tags/{tag}`, затем
   `GET /releases/{id}/assets`). `--asset <NAME>` выбирает один ассет; неизвестное имя —
   `NotFound` (exit 2) со списком доступных.
2. Каждый ассет пишется потоково (`GET /releases/assets/{id}` с
   `Accept: application/octet-stream`) во временный `.<name>.rtools-part`, затем
   переименовывается в `<output>/<name>` (оригинальное имя сохраняется).
3. Существующий файл пропускается (`skipped: true`) без `--clobber`; с `--clobber`
   перезаписывается.
4. Загрузка ограничена по размеру: лимит — `min(размер ассета из метаданных,
   max_bytes)` (по умолчанию `max_bytes = 2 GiB`, `DEFAULT_MAX_ASSET_BYTES`; в CLI флага
   `--max-bytes` у `download` нет, лимит задаётся через `ReleaseDownloadOptions.max_bytes`
   в API). Если `Content-Length` больше лимита — ошибка `Validation` (exit 2) до создания
   файла; если фактически получено больше байт — загрузка прерывается, `.rtools-part`
   удаляется, итоговый файл не создаётся/не переименовывается.
5. После загрузки проверяются размер (несовпадение — ошибка) и, если GitHub вернул
   digest, SHA-256 (несовпадение — ошибка, временный файл не становится целевым).
6. Прогресс — в `stderr` (текстовый режим).

### `release asset delete`

Находит релиз и ассет по имени (`GET /releases/tags/{tag}` → `GET /releases/{id}/assets`);
неизвестное имя — `NotFound` (exit 2) со списком доступных, до подтверждения. Без
`--yes` в не-TTY — exit 2 без DELETE. С `--yes` — `DELETE /releases/assets/{id}`,
затем перечитывание списка (для `message`).

### `release notes generate` — детерминированный changelog

1. Резолвит `--from` и `--to` в commit SHA: `GET /git/ref/tags/{ref}` (annotated-тег
   «чистится» через `GET /git/tags/{sha}`), затем `GET /git/ref/heads/{ref}`;
   `refs/tags/...` и `refs/heads/...` тоже принимаются. Неизвестный ref — `NotFound`
   (exit 2).
2. `GET /compare/{from}...{to}` — коммиты диапазона (и PR, если GitHub их вернул).
3. Fallback: `GET /pulls?state=closed&per_page=100` — merged PR, у которых
   `merge_commit_sha` входит в множество коммитов сравнения (merged PR вне диапазона
   отбрасываются).
4. Категории детерминированы (LLM не используется):
   - по labels PR (`enhancement`/`feature` → Features, `bug`/`fix` → Bug Fixes,
     `docs`/`documentation`/`changelog` → Documentation);
   - по conventional-commit префиксу заголовка PR/темы коммита (`feat:`, `fix:`,
     `docs:`, ...);
   - по ключевым словам в заголовке/теме;
   - всё остальное — `Other Changes`.
5. Связанные issues извлекаются из тела PR (`Closes #42`, `Fixes #7`, `#N`).
6. Contributors — авторы PR/коммитов, отсортированы по числу вкладов (desc), затем по
   login.
7. Markdown: `# <title> <to>`, затем секции `## Features`, `## Bug Fixes`,
   `## Documentation`, `## Other Changes` (пустые секции опускаются) и
   `## Contributors`. В текстовом режиме команда печатает сам Markdown; `--output`
   дополнительно записывает его в файл.

### `release validate` — read-only проверка готовности

Никогда ничего не публикует и не изменяет: только GET-запросы. Проверки по порядку
(в JSON — `checks[]` с `name`, `status` `ok|warning|error`, `message`):

| `name` | Проверка |
|---|---|
| `tag_exists` | Тег существует (`GET /git/ref/tags/{tag}`); иначе проверка сразу `error` и остальные пропускаются |
| `target_commit` | Целевой коммит тега существует (`GET /git/commits/{sha}`, annotated тег предварительно «чистится») |
| `release_not_published` | Нет уже опубликованного (не-draft) релиза для тега (`GET /releases/tags/{tag}`); draft допустим и отмечается как draft |
| `release_notes` | У релиза/драфта непустые release notes |
| `assets` | Все `--expect-asset NAME` прикреплены; без `--expect-asset` пустой список ассетов — `warning`, иначе `ok` |
| `ci_checks` | Для коммита тега есть CI checks (`/commits/{sha}/check-runs` + `/commits/{sha}/status`); отсутствие — `warning`, с `--require-ci` — `error` |
| `required_checks` | Нет pending/failed проверок; иначе `warning`, с `--require-checks` — `error` |

`ready = true` (`Result: READY`, exit 0) только если нет ни одного `error`;
иначе `NOT READY` и exit 2. Текстовый вывод:

```text
$ rtools git release validate v2.5.0 --expect-asset datacode --require-ci
Release: v2.5.0
Validation:
  [OK] tag v2.5.0 exists (refs/tags/v2.5.0)
  [OK] target commit 222222222222 exists
  [OK] release for v2.5.0 is a draft (id 7); not published yet
  [OK] release notes present (42 chars)
  [OK] expected asset(s) present: datacode
  [OK] 2 CI check(s) found for commit 222222222222 (overall: success)
  [OK] all 2 check(s) completed successfully
Result: READY
```

### Текстовый вывод (релизы)

```text
$ rtools git release list
Releases in acme/widgets (3 release(s))
  v2.5.0       PUBLISHED   2026-05-01  #1         DataCode v2.5.0  1 asset(s)
  v2.6.0       DRAFT       2026-05-02  #2         Draft  0 asset(s)
  v3.0.0-rc.1  PRERELEASE  2026-05-03  #3         RC  0 asset(s)

$ rtools git release view v2.5.0
Release v2.5.0 in acme/widgets  PUBLISHED  id 7  DataCode v2.5.0
  target:        main
  author:        @alice
  created:       2026-05-01T10:00:00Z
  published:     2026-05-01T11:00:00Z
  url:           https://github.com/acme/widgets/releases/tag/v2.5.0

── Notes ──
  ## Changes
  - stuff

── Assets (1) ──
  datacode  2.0 KiB  application/octet-stream  id 20  3 download(s)

$ rtools git release assets v2.5.0
Assets of release v2.5.0 in acme/widgets (2 asset(s))
  datacode  2.0 KiB  application/octet-stream  id 20  sha256:cccc...
  checksums.txt  64 B  text/plain  id 21

$ rtools git release upload v2.5.0 ./target/release/datacode
✓ uploaded datacode (2.0 MiB) to release v2.5.0 in acme/widgets  application/octet-stream
  size verified:   yes
  digest verified: yes
  sha256:          <hex>

$ rtools git release download v2.5.0 --output ./downloads
✓ downloaded 2 file(s) from release v2.5.0 into ./downloads
  ok datacode  ./downloads/datacode  2.0 MiB  digest ok
  ok checksums.txt  ./downloads/checksums.txt  64 B

$ rtools git release delete v2.5.0 --yes
✓ deleted release v2.5.0 (id 7) in acme/widgets
  deleted release v2.5.0 (git tag was kept)
```

Пустой список — `No releases found in acme/widgets.`; нет ассетов —
`No assets on release v2.5.0 in acme/widgets.`.

### JSON-вывод

- `release list`: `{ "repository", "count", "items": [ReleaseJson...] }` (`ReleaseListJson`);
- `release latest` / `release view`: `{ "repository", "release": ReleaseJson }` (`ReleaseViewJson`);
- `release create` / `release edit`: `{ "repository", "action": "create"|"edit", "ok": true, "message"?, "release": ReleaseJson }` (`ReleaseResultJson`);
- `release delete`: `{ "repository", "action": "delete", "ok": true, "id", "tag_name", "message"? }` (`ReleaseDeleteJson`);
- `release assets`: `{ "repository", "tag_name", "release_id", "count", "items": [ReleaseAssetJson...] }` (`ReleaseAssetsJson`);
- `release upload`: `{ "repository", "tag_name", "ok", "asset", "uploaded_bytes", "content_type", "sha256"?, "size_verified", "digest_verified"?, "replaced", "warnings" }` (`ReleaseUploadJson`);
- `release download`: `--output <DIR>` (и путь в `--notes generate --output <FILE>`, и файл для `release upload`) ограничены workspace (`--workspace`, по умолчанию `.`): относительный путь разрешается от корня workspace, абсолютный путь и `..` отклоняются, симлинк, ведущий за пределы workspace, отклоняется; отсутствующие каталоги внутри workspace создаются. `release download`: `{ "repository", "tag_name", "output_dir", "count", "files": [{ "name", "asset_id", "path", "size", "expected_size", "sha256"?, "digest_verified"?, "skipped" }] }` (`ReleaseDownloadJson`);
- `release asset delete`: `{ "repository", "tag_name", "action": "delete", "ok": true, "asset_id", "name", "message"? }` (`ReleaseAssetDeleteJson`);
- `release notes generate`: `{ "repository", "from", "to", "title", "categories": [{ "category", "title", "pr"?, "issues", "labels", "authors", "commits" }], "contributors": [{ "login", "contributions" }], "markdown" }` (`ChangelogJson`);
- `release validate`: `{ "repository", "tag", "checks": [{ "name", "status", "message" }], "ready", "result": "READY"|"NOT READY" }` (`ReleaseValidateJson`).

`ReleaseJson`: `id`, `tag_name`, `state` (`draft`|`prerelease`|`published`), `draft`,
`prerelease`, `title?`, `target_commitish?`, `body`, `assets`, `assets_count`, `url?`,
`upload_url?`, `author?`, `created_at?`, `published_at?`.
`ReleaseAssetJson`: `id`, `name`, `label?`, `content_type`, `size`, `download_count?`,
`state?`, `digest?`, `browser_download_url?`, `url?`, `created_at?`, `updated_at?`.

```json
{
  "repository": "acme/widgets",
  "action": "create",
  "ok": true,
  "message": "created release v2.5.0",
  "release": {
    "id": 7,
    "tag_name": "v2.5.0",
    "state": "published",
    "draft": false,
    "prerelease": false,
    "title": "DataCode v2.5.0",
    "target_commitish": "main",
    "body": "## Changes\n- stuff",
    "assets": [],
    "assets_count": 0,
    "url": "https://github.com/acme/widgets/releases/tag/v2.5.0",
    "author": "alice",
    "created_at": "2026-05-01T10:00:00Z",
    "published_at": "2026-05-01T11:00:00Z"
  }
}
```

### Ошибки и exit codes

- `401`/`403` → `Unauthorized` (exit 1); `404` (нет тега/релиза/ассета/ref) →
  `NotFound` (exit 2); `409` (ассет уже существует, конфликт) → `Conflict` (exit 2);
  `422` → `Validation` (exit 2); rate limit (`429`/`403` с исчерпанным лимитом) →
  `RateLimited` (exit 1); сеть/прочие HTTP → exit 1.
- Валидация без сети (exit 2): пустой тег, невалидное имя тега/ассета, `--notes` и
  `--notes-file` вместе, `--generate-notes` с телом, нечитаемый `--notes-file`, файл
  загрузки отсутствует/не обычный файл/больше `--max-bytes`, `edit` без изменений,
  `--make-latest` не из `true|false|legacy`, неизвестный `--asset` при загрузке
  выгрузке. Превышение лимита размера при скачивании (`Content-Length` или фактически
  полученные байты больше лимита) — `Validation` (exit 2), `.rtools-part` удаляется.
- Подтверждение: `release delete` и `release asset delete` в TTY спрашивают `yes`; в
  не-TTY без `--yes` — exit 2 (`requires explicit confirmation ... --yes ... (nothing
  was changed)`), HTTP-мутация не отправляется.
- `release validate` при `NOT READY` — exit 2; при `READY` — exit 0.

### Примеры

```bash
export GITHUB_TOKEN=ghp_...

# Теги
rtools git tag list --json
rtools git tag view v2.4.6
rtools git tag create v2.5.0 --ref main
rtools git tag create v2.5.0 --ref main --message "Release v2.5.0"
rtools git tag delete v2.5.0 --yes

# Релизы
rtools git release list --prerelease
rtools git release latest
rtools git release view v2.5.0
rtools git release create --tag v2.5.0 --title "DataCode v2.5.0" --notes-file CHANGELOG.md --target main
rtools git release create --tag v2.6.0 --draft --prerelease --generate-notes
rtools git release edit v2.5.0 --title "DataCode v2.5.0" --notes-file CHANGELOG.md
rtools git release edit v2.6.0 --draft=false
rtools git release delete v2.5.0 --yes

# Ассеты
rtools git release assets v2.5.0
rtools git release upload v2.5.0 ./target/release/datacode
rtools git release upload v2.5.0 ./target/release/datacode --clobber --max-bytes 500M
rtools git release download v2.5.0 --output ./downloads
rtools git release download v2.5.0 --asset datacode --output ./downloads
rtools git release asset delete v2.5.0 datacode --yes

# Changelog и валидация
rtools git release notes generate --from v2.4.0 --to v2.5.0
rtools git release notes generate --from v2.4.0 --to v2.5.0 --title DataCode --output CHANGELOG.md
rtools git release validate v2.5.0
rtools git release validate v2.5.0 --expect-asset datacode --require-ci --require-checks
```

### Ограничения

- Нужен токен с правом записи в содержимое репозитория (PAT с scope `repo` или GitHub
  App с `contents: write` и `metadata: read`); чтение публичных релизов/тегов работает
  без токена. Для `release notes generate` в публичном репозитории без токена лимит
  запросов ниже.
- `release upload`/`download` работают потоково через `GitHubClient`
  (`for_streaming()`/`get_stream`/`post_stream`): общий таймаут запроса (30 с) для
  передачи файлов снимается, чтобы большие файлы могли грузиться дольше. Потоковый
  `reqwest::Client` строится один раз и переиспользуется (общий пул соединений для всех
  streaming-вызовов). `reqwest` по умолчанию следует редиректам (до 10) и снимает
  `Authorization` при смене хоста, поэтому при `302` на `objects.githubusercontent.com`
  скачивание идёт по целевому URL без передачи токена на сторонний хост; собственной
  политики редиректов в клиенте нет. Для абсолютных URL (upload) клиент дополнительно
  проверяет allowlist хостов (`api_base` или `uploads.github.com`) до отправки токена.
  `Link`-пагинация также не следует на посторонний хост.
- GitHub не всегда возвращает `digest` у ассета: тогда `digest_verified` опускается, а
  проверяется только размер.
- `release validate` проверяет CI checks для коммита, на который указывает тег
  (annotated тег предварительно «чистится»); для драфт-релиза без notes/assets
  выдаёт `error`/`warning` согласно правилам выше.
- `release notes generate` не использует LLM и не запрашивает GitHub's
  `generate-notes` endpoint: категоризация детерминирована по labels/префиксам/
  ключевым словам.
- Не поддерживаются `--format csv|ndjson`.

---
