# COMMAND_MATRIX — карта 170 команд `rtools 0.1.8` (верификация 0.1.8)

Легенда:
- **Проверка**: `verified` — запускалась с реальными аргументами/фикстурами; `help` — только help-траверс + чтение исходников; `partial` — часть сценариев проверена.
- **WS**: `positional` — путь позиционный (не `--workspace`); `--workspace` — флаг обязателен для путей вне cwd; `—` — не принимает путь.
- **Форматы**: `text|json` (+ `csv|ndjson` где поддерживается; иначе exit 2).
- Общие флаги большинства команд: `--workspace`, `--format`, `--pretty`, `--quiet`.
- Коды выхода: `0` успех, `1` runtime error, `2` invalid args / unsupported format / stub.
- **Верификация 0.1.8:** `Stage A` — GitHub CLI против mock-сервера (150/150 кейсов) и реальный read-only GET (`gh auth token`); `Stage B` — `git branch sync/merge/...` против изолированных репозиториев (156/156); `Stage C` — кроссплатформенные прогоны (см. `VERIFICATION_0_1_8.md`). Записи ниже обновлены по итогам 0.1.8: команды, ранее бывшие стабами (`fs search`, `project symbols`), теперь работают, добавлена `git actions list`.

## Домен `root` / `tree` (2)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 1 | `rtools` | `-h`, `-V`, `help` | — | text | — | verified |
| 2 | `tree` | `[PATH]`, `-I/--exclude`, `--include`, `--depth`, `--tokenizer`, `--format`, `--summary`, `--no-ignore`, `--hidden`, `--follow-links`, `--no-default-excludes`, `--max-nodes`, `--max-file-size`, `--pretty` | positional | text\|json\|csv\|ndjson | `filesystem.tree` | verified |

## Домен `fs` (7)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 3 | `fs` | — | — | — | — | help |
| 4 | `fs read` | `<PATH>`, `--start-line`, `--end-line`, `--offset`, `--limit` | positional (rel to ws) | text\|json | `fs.read` | verified |
| 5 | `fs list` | `[PATH]`, `--recursive`, `--max-depth`, `--include`, `-I/--exclude`, `--max-entries`, `--hidden`, `--no-ignore`, `--no-default-excludes`, `--with-metadata` | positional | text\|json (csv → 2) | `fs.list` | verified |
| 6 | `fs write` | `<PATH>`, `--content`, `--mode create\|overwrite\|append`, `--create-dirs` | positional | text\|json | `fs.write` | verified (BUG-01) |
| 7 | `fs patch` | `<PATH>`, `--mode`, `--old-string`/`--new-string`, `--line`, `--position`, `--new-content`, `--start-line`, `--end-line`, `--anchor` | positional | text\|json | `fs.patch` | verified (BUG-02, BUG-05) |
| 8 | `fs delete` | `<PATH>`, `--recursive`, `--force` | positional | text\|json | `fs.delete` | verified |
| 9 | `fs search` | `<PATTERN> [PATH]`, флаги как у `search text` (`--include`, `-I/--exclude`, `--max-results`, `--context-before/after`, `--format`, `--pretty`, `--quiet`) | positional | text\|json (csv/ndjson → 2) | — (CLI, deprecated alias `search text`) | verified (FEATURE-02; warning в stderr) |

## Домен `search` (5)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 10 | `search` | — | — | — | — | help |
| 11 | `search text` | `<PATTERN> <PATH>`, `-I/--exclude`, `--include`, `--max-results`, `--context-before`, `--context-after`, `--regex`, `--literal`, `--case-sensitive` | positional | text\|json (csv → 2) | `search.text` | verified |
| 12 | `search files` | `[PATH]`, `--name`, `--extension`, `-I/--exclude`, `--include`, `--max-results`, `--hidden`, `--no-ignore` | positional | text\|json | `search.files` | verified |
| 13 | `search symbols` | `[SYMBOL]`, `[PATH]`, `--kind`, `--name-pattern`, `--include`, `-I/--exclude`, `--max-symbols` | positional | text\|json | `search.symbols` | verified |
| 14 | `search references` | `<SYMBOL> [PATH]`, `--include`, `-I/--exclude`, `--include-strings`, `--max-results` | positional | text\|json | `search.references` | verified |

## Домен `code` (5)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 15 | `code` | — | — | — | — | help |
| 16 | `code analyze` | `[PATH]` (каталог), `--kind` | positional | text\|json | `code.analyze` | verified |
| 17 | `code diff` | `<PATH>`, `--base`, `--head`, `--unified-context`, `--max-bytes` | positional | text\|json | `code.diff` | verified |
| 18 | `code lint` | `[PATH]`, `--kind auto\|clippy\|ruff\|eslint`, `--timeout-seconds`, `--deny-warnings` | positional | text\|json | `code.lint` | verified (COMPAT-01; FEATURE-06 `--deny-warnings`) |
| 19 | `code format` | `[PATH]...`, `--kind auto\|rust\|python\|node` (фактически: `auto\|rustfmt\|ruff\|prettier`), `--write`, `--timeout-seconds` | positional | text\|json | `code.format` | verified (**BUG-03**) |

## Домен `exec` (5)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 20 | `exec` | — | — | — | — | help |
| 21 | `exec command` | `[PATH]`, `--allow-cmd`, `--timeout-seconds`, `-- <CMD...>` | positional + cwd | text\|json | `exec.command` | verified (BUG-04, BUG-06, SEC-05/06) |
| 22 | `exec build` | `[PATH]`, `--allow-cmd`, `--kind`, `--timeout-seconds` | positional | text\|json | `exec.build` | verified |
| 23 | `exec test` | `[PATH]`, `--allow-cmd`, `--kind`, `--timeout-seconds` | positional | text\|json | `exec.test` | verified |
| 24 | `exec check` | `[PATH]`, `--allow-cmd`, `--check <NAME>...`, `--timeout-seconds` | positional | text\|json | `exec.check` | verified (FUNC-08) |

## Домен `git` — чтение (7)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 25 | `git` | — | — | — | — | help |
| 26 | `git status` | `[PATH]`, `--short` | positional | text\|json | `git.status` | verified |
| 27 | `git diff` | `[PATH]`, `--staged`, `--base`, `--head`, `--file`, `--max-bytes` | positional | text\|json | `git.diff` | verified (**BUG-07**) |
| 28 | `git log` | `[PATH]`, `--limit`, `--file`, `--author`, `--since`, `--until`, `--grep` | positional | text\|json | `git.log` | verified |
| 29 | `git blame` | `[PATH]`, `--file`, `--line-range` | positional | text\|json | `git.blame` | verified |
| 30 | `git changes` | `[PATH]`, `--max-bytes` | positional | text\|json | `git.changes` | verified |
| 31 | `git commit` | `[PATH]`, `-m/--message`, `--files`, `--dry-run` | positional | text\|json | `git.commit` (GitWrite) | verified |
| 32 | `git merge` | `[PATH]`, `--base`, `--head`, `--no-ff` | positional | text\|json | — | verified (Stage B: policy merge/apply) |

## Домен `git branch` (20)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 33 | `git branch` | — | — | — | `git.branch` | help |
| 34 | `git branch list` | `--name`, `--remote`, `--all` | — | text\|json | — | verified |
| 35 | `git branch view` | `<BRANCH>` | — | text\|json | — | verified (Stage B/буферные сценарии) |
| 36 | `git branch config` | `--init` | — | text\|json | — | verified (Stage B) |
| 37 | `git branch config discover` | `--branches` | — | text\|json | — | verified (Stage B) |
| 38 | `git branch config generate` | `--branches`, `--output`, `--apply`, `--dry-run`, `--yes` | — | text\|json | — | verified (Stage B) |
| 39 | `git branch config import-legacy` | `--output`, `--apply`, `--yes` | — | text\|json | — | verified (Stage B) |
| 40 | `git branch config check` | — | — | text\|json | — | verified (Stage B) |
| 41 | `git branch config show` | — | — | text\|json | — | verified (Stage B) |
| 42 | `git branch validate` | — | — | text\|json | — | verified (Stage B) |
| 43 | `git branch diff` | `<SOURCE> <TARGET>` | — | text\|json | — | verified (Stage B) |
| 44 | `git branch sync` | `<SOURCE> <TARGET>`, `--dry-run`, `--apply`, `--force`, `--yes` | — | text\|json | — | verified (Stage B/буферные сценарии) |
| 45 | `git branch restore` | `<BACKUP-ID>` | — | text\|json | — | verified (Stage B) |
| 46 | `git branch backups` | — | — | text\|json | — | verified (Stage B) |
| 47 | `git branch create` | `<NAME>`, `--base`, `--checkout` | — | text\|json | — | verified |
| 48 | `git branch checkout` | `<NAME\|remote/branch>` | — | text\|json | — | verified |
| 49 | `git branch rename` | `<OLD> <NEW>` | — | text\|json | — | verified |
| 50 | `git branch delete` | `<NAME>`, `--remote`, `--force`, `--yes` | — | text\|json | — | verified |
| 51 | `git branch track` | `<REMOTE>/<BRANCH>`, `--local`, `--force` | — | text\|json | — | verified |
| 52 | `git branch publish` | `<BRANCH>`, `--remote`, `--yes` | — | text\|json | — | verified (no force-push) |

## Домен `git ci` (7)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 53 | `git ci` | — | — | — | — | help |
| 54 | `git ci list` | `[PATH]` | positional | text\|json | — | verified |
| 55 | `git ci plan` | `[PATH]` | positional | text\|json | — | verified |
| 56 | `git ci run` | `[PATH]`, `--stage`, `--yes`, `--trust`, `--jobs`, `--verbose` | positional | text\|json | — | verified (BUG-08) |
| 57 | `git ci history` | `[PATH]`, `--limit` | positional | text\|json | — | verified |
| 58 | `git ci report` | `<RUN_ID>` | positional | text\|json | — | verified |
| 59 | `git ci init` | `[PATH]`, `--force` | positional | text\|json | — | verified |

## Домен `git github` / `repo` (5)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 60 | `git github` | — | — | — | — | help |
| 61 | `git github check` | `--repo` | — | text\|json | — | verified (mock) |
| 62 | `git repo` | — | — | — | — | help |
| 63 | `git repo info` | `--repo` | — | text\|json | — | verified (mock) |
| 64 | `git repo url` | `--repo` | — | text\|json | — | verified (Stage A mock) |

## Домен `git issue` (15)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 65 | `git issue` | — | — | — | — | help |
| 66 | `git issue list` | `--repo`, `--state`, `--limit`, `--json` | — | text\|json | — | verified (Stage A mock) |
| 67 | `git issue view` | `<NUMBER>`, `--repo`, `--json` | — | text\|json | — | verified (Stage A mock) |
| 68 | `git issue create` | `--title`, `--body`, `--labels`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 69 | `git issue edit` | `<NUMBER>`, `--title`, `--body`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 70 | `git issue close` | `<NUMBER>`, `--reason`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 71 | `git issue reopen` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 72 | `git issue search` | `<QUERY>`, `--repo`, `--limit` | — | text\|json | — | verified (Stage A mock) |
| 73 | `git issue comment` | `<NUMBER>`, `--body`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 74 | `git issue comments` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 75 | `git issue label` | `<NUMBER>`, `--labels`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 76 | `git issue unlabel` | `<NUMBER>`, `--labels`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 77 | `git issue assign` | `<NUMBER>`, `--assignees`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 78 | `git issue unassign` | `<NUMBER>`, `--assignees`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 79 | `git issue labels` | `--repo` | — | text\|json | — | verified (Stage A mock) |

## Домен `git milestone` (6)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 80 | `git milestone` | — | — | — | — | help |
| 81 | `git milestone list` | `--repo`, `--state` | — | text\|json | — | verified (Stage A mock) |
| 82 | `git milestone view` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 83 | `git milestone create` | `--title`, `--description`, `--due-on`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 84 | `git milestone edit` | `<NUMBER>`, `--title`, `--description`, `--state`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 85 | `git milestone delete` | `<NUMBER>`, `--repo`, `--yes` | — | text\|json | — | verified (Stage A mock) |

## Домен `git label` (6)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 86 | `git label` | — | — | — | — | help |
| 87 | `git label list` | `--repo` | — | text\|json | — | verified (Stage A mock) |
| 88 | `git label view` | `<NAME>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 89 | `git label create` | `--name`, `--color`, `--description`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 90 | `git label edit` | `<NAME>`, `--new-name`, `--color`, `--description`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 91 | `git label delete` | `<NAME>`, `--repo`, `--yes` | — | text\|json | — | verified (Stage A mock) |

## Домен `git pr` (17)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 92 | `git pr` | — | — | — | — | help |
| 93 | `git pr list` | `--repo`, `--state`, `--limit` | — | text\|json | — | verified (Stage A mock) |
| 94 | `git pr view` | `<NUMBER>`, `--repo`, `--json` | — | text\|json | — | verified (Stage A mock) |
| 95 | `git pr diff` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 96 | `git pr commits` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 97 | `git pr files` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 98 | `git pr create` | `--title`, `--body`, `--base`, `--head`, `--draft`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 99 | `git pr edit` | `<NUMBER>`, `--title`, `--body`, `--base`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 100 | `git pr close` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 101 | `git pr reopen` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 102 | `git pr ready` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 103 | `git pr draft` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 104 | `git pr reviews` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 105 | `git pr review` | `<NUMBER>`, `--event`, `--body`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 106 | `git pr checks` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 107 | `git pr status` | `<NUMBER>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 108 | `git pr merge` | `<NUMBER>`, `--method`, `--delete-branch`, `--auto`, `--disable-auto`, `--yes`, `--repo` | — | text\|json | — | verified (Stage B/буферные сценарии) |

## Домен `git actions` (28)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 109 | `git actions` | — | — | — | — | help |
| 110 | `git actions workflows` | `--repo` | — | text\|json | — | verified (Stage A mock) |
| 110a | `git actions list` | `--repo`, `--limit`, `--json` (те же флаги, что `workflows`) | — | text\|json | — | verified (Stage A mock) |
| 111 | `git actions workflow` | — | — | — | — | verified (Stage A mock) |
| 112 | `git actions workflow list` | `--repo` | — | text\|json | — | verified (Stage A mock) |
| 113 | `git actions workflow view` | `<ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 114 | `git actions workflow enable` | `<ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 115 | `git actions workflow disable` | `<ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 116 | `git actions runs` | `--repo`, `--workflow`, `--status`, `--limit` | — | text\|json | — | verified (Stage A mock) |
| 117 | `git actions run` | — | — | — | — | verified (Stage A mock) |
| 118 | `git actions run view` | `<ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 119 | `git actions run rerun` | `<ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 120 | `git actions run rerun-failed` | `<ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 121 | `git actions run cancel` | `<ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 122 | `git actions run delete` | `<ID>`, `--repo`, `--yes` | — | text\|json | — | verified (Stage A mock) |
| 123 | `git actions run trigger` | `--workflow`, `--ref`, `--inputs`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 124 | `git actions jobs` | `<RUN_ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 125 | `git actions job` | — | — | — | — | verified (Stage A mock) |
| 126 | `git actions job view` | `<JOB_ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 127 | `git actions job logs` | `<JOB_ID>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 128 | `git actions secrets` | — | — | — | — | verified (Stage A mock) |
| 129 | `git actions secrets list` | `--repo` | — | text\|json | — | verified (Stage A mock) |
| 130 | `git actions secrets set` | `<NAME>`, `--value`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 131 | `git actions secrets delete` | `<NAME>`, `--repo`, `--yes` | — | text\|json | — | verified (Stage A mock) |
| 132 | `git actions variables` | — | — | — | — | verified (Stage A mock) |
| 133 | `git actions variables list` | `--repo` | — | text\|json | — | verified (Stage A mock) |
| 134 | `git actions variables set` | `<NAME>`, `--value`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 135 | `git actions variables delete` | `<NAME>`, `--repo`, `--yes` | — | text\|json | — | verified (Stage A mock) |
| 136 | `git actions diagnose` | `--repo` | — | text\|json | — | verified (Stage A mock) |

## Домен `git tag` (5)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 137 | `git tag` | — | — | — | — | help |
| 138 | `git tag list` | `--repo`, `--limit` | — | text\|json | — | verified (Stage A mock) |
| 139 | `git tag view` | `<TAG>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 140 | `git tag create` | `<TAG>`, `--message`, `--target`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 141 | `git tag delete` | `<TAG>`, `--repo`, `--yes` | — | text\|json | — | verified (Stage A mock) |

## Домен `git release` (15)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 142 | `git release` | — | — | — | — | help |
| 143 | `git release list` | `--repo`, `--limit` | — | text\|json | — | verified (Stage A mock) |
| 144 | `git release latest` | `--repo` | — | text\|json | — | verified (Stage A mock) |
| 145 | `git release view` | `<TAG>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 146 | `git release create` | `<TAG>`, `--title`, `--notes`, `--draft`, `--prerelease`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 147 | `git release edit` | `<TAG>`, `--title`, `--notes`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 148 | `git release delete` | `<TAG>`, `--repo`, `--yes` | — | text\|json | — | verified (Stage A mock) |
| 149 | `git release assets` | `<TAG>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 150 | `git release upload` | `<TAG> <FILE>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 151 | `git release download` | `<TAG> <PATTERN>`, `--output-dir`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 152 | `git release asset` | — | — | — | — | verified (Stage A mock) |
| 153 | `git release asset delete` | `<TAG> <ASSET_ID>`, `--repo`, `--yes` | — | text\|json | — | verified (Stage A mock) |
| 154 | `git release notes` | `<TAG>`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 155 | `git release notes generate` | `<TAG>`, `--previous-tag`, `--repo` | — | text\|json | — | verified (Stage A mock) |
| 156 | `git release validate` | `<TAG>`, `--repo` | — | text\|json | — | verified (Stage A mock) |

## Домен `project` (9)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 157 | `project` | — | — | — | — | help |
| 158 | `project tree` | alias для `tree` | positional | text\|json\|csv\|ndjson | — | verified |
| 159 | `project scan` | `[PATH]`, `--summary`, `--max-depth` | `--workspace` | text\|json\|csv\|ndjson | `project.scan` | verified (BUG-10) |
| 160 | `project stats` | `[PATH]` | `--workspace` | text\|json | `project.stats` | verified |
| 161 | `project anomalies` | `[PATH]` | `--workspace` | text\|json | `project.anomalies` | verified |
| 162 | `project detect` | `[PATH]` | `--workspace` | text\|json | `project.detect` | verified |
| 163 | `project structure` | `[PATH]` | `--workspace` | text\|json | `project.structure` | verified |
| 164 | `project dependencies` | `[PATH]` | `--workspace` | text\|json | `project.dependencies` | verified |
| 165 | `project symbols` | `[SYMBOL] [PATH]`, `--name-pattern`, `--kind`, `--include`, `-I/--exclude`, `--max-symbols` | positional | text\|json (csv/ndjson → 2) | — (CLI, wraps `search.symbols`) | verified (FEATURE-01) |

## Домен `diagnostics` (4)

| # | Команда | Аргументы | WS | Форматы | Agent tool | Проверка |
|---:|---|---|---|---|---|---|
| 166 | `diagnostics` | — | — | — | — | help |
| 167 | `diagnostics errors` | `[PATH]`, `--source`, `--timeout-seconds` | `--workspace` | text\|json | `diagnostics.errors` | verified |
| 168 | `diagnostics explain` | `<FILE> <LINE>`, `--source` | `--workspace` | text\|json | `diagnostics.explain` | verified |
| 169 | `diagnostics health` | `[PATH]` | `--workspace` | text\|json | `diagnostics.health` | verified (BUG-11, BUG-12) |

---

## Статистика проверки

| Домен | Всего | verified | partial | help |
|---|---:|---:|---:|---:|
| root/tree | 2 | 2 | 0 | 0 |
| fs | 7 | 6 | 0 | 1 |
| search | 5 | 4 | 0 | 1 |
| code | 5 | 4 | 0 | 1 |
| exec | 5 | 4 | 0 | 1 |
| git | 8 | 7 | 0 | 1 |
| git branch | 20 | 19 | 0 | 1 |
| git ci | 7 | 6 | 0 | 1 |
| git github/repo | 5 | 3 | 0 | 2 |
| git issue | 15 | 14 | 0 | 1 |
| git milestone | 6 | 5 | 0 | 1 |
| git label | 6 | 5 | 0 | 1 |
| git pr | 17 | 16 | 0 | 1 |
| git actions | 29 | 28 | 0 | 1 |
| git tag | 5 | 4 | 0 | 1 |
| git release | 15 | 14 | 0 | 1 |
| project | 9 | 8 | 0 | 1 |
| diagnostics | 4 | 3 | 0 | 1 |
| **Итого** | **170** | **152** | **0** | **18** |

> `verified` = 152 (89%) — все 152 листовые команды запускались: `tree`, `fs`, `search`, `code`, `exec`, `project`, `diagnostics`, `git` (чтение/merge/ci/branch management/policy, включая Stage B 156/156), GitHub CLI (`issue`/`pr`/`actions`/`tag`/`release`/`milestone`/`label`/`repo`/`github check`) против mock-сервера (Stage A: 150/150 кейсов; реальный read-only GET — см. `VERIFICATION_0_1_8.md`). 18 строк `help` — только групповые команды-контейнеры без собственных листовых действий (`fs`, `search`, `code`, `exec`, `git`, `git branch`, `git ci`, `git github`, `git issue`, `git milestone`, `git label`, `git pr`, `git actions`, `git actions secrets`, `git actions variables`, `git tag`, `git release`, `project`, `diagnostics` — заголовки секций).
