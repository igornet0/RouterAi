# `rtools git branch` — Local Branch Management (v1.2 + v1.3)

> Назад: [`Git.md`](../Git.md) · [`git/README.md`](./README.md)

> **Статус:** v1.2 (Branch Manifest/Policy в `.rtools/branch.toml`) + v1.3
> (**Branch Policy Auto Discovery & Generator**, `.github/branch.toml`,
> `rtools git merge <source> <target>`). Полностью локально (без GitHub API), рядом
> с GitHub CLI (`crates/rtools/src/github/**` не затрагивается). Механизм —
> **Branch Manifest / Branch Policy**: состав файлов ветки описывается политикой
> (`.github/branch.toml` — несколько веток, `.rtools/branch.toml` — legacy-политика
> одной ветки в её дереве), а `sync`/`merge` приводят ветку `target` к композиции
> `source` по политике `target`. Работает для любых пар веток (`dev → main`,
> `feature → dev`, `release → main`) — политика `target` определяет итог.

### Legacy `git.branch` и новая форма

- `rtools git branch [PATH] [--name NAME]` — прежний read-only вывод списка веток
  (обратная совместимость с `git.branch` / `GitBranchOptions` / `git_branch`).
- `rtools git branch <SUBCOMMAND>` — управление составом веток. При наличии
  подкоманды `PATH` (позиционный, по умолчанию `.`) стоит **перед** подкомандой:
  `rtools git branch <PATH> sync dev main`. `--name` остаётся глобальным флагом.

### Подкоманды

| Команда | Назначение |
|---|---|
| `rtools git branch list [--remote] [--name <NAME>]` | Список локальных (или удалённых с `--remote`) веток и их политик (`.rtools/branch.toml`, если есть). |
| `rtools git branch view <BRANCH>` | Политика ветки и состав: какие файлы допущены политикой, что есть в дереве ветки, какие файлы не допускаются (`disallowed`). |
| `rtools git branch config [--branch <B>] [--init] [--include <P>...] [--exclude <P>...] [--add-include <P>...] [--add-exclude <P>...] [--dry-run]` | Показать/создать/отредактировать `.rtools/branch.toml` ветки (по умолчанию — текущей checkout-ветки). Без флагов — показать конфигурацию. `--dry-run` — показать результат без записи. |
| `rtools git branch config discover [--branches <B>...] [--json]` | Read-only анализ локальных веток (Git-деревья + история, без checkout/index/working tree): классификация файлов/каталогов, `uncertain`, предлагаемые политики `.github/branch.toml`. Ничего не пишет. |
| `rtools git branch config generate [--branches <B>...] [--output .github/branch.toml] [--apply] [--dry-run] [--yes]` | Сгенерировать `.github/branch.toml` (несколько веток). По умолчанию dry-run; запись только с `--apply` + подтверждение (`--yes` в не-TTY). В TTY без `--branches` — интерактивный мастер. |
| `rtools git branch config import-legacy [--output .github/branch.toml] [--apply] [--dry-run] [--yes]` | Собрать `.github/branch.toml` из legacy `.rtools/branch.toml` всех локальных веток. Конфликт с существующей записью — стоп до записи; legacy-файлы не удаляются. |
| `rtools git branch config check [--json]` | Проверить `.github/branch.toml`, legacy-файлы и их приоритет по веткам. Exit 2 — невалидная конфигурация/конфликт. |
| `rtools git branch config show [--json]` | Показать effective-политики по веткам (источник, policy, include/exclude, valid). Exit 2 — невалидная конфигурация. |
| `rtools git branch validate [BRANCH]` | Проверить политику и файлы ветки (или всех веток с политикой). Exit 2 — невалидная политика или файлы не соответствуют политике. |
| `rtools git branch diff <SOURCE> <TARGET>` | Сравнить политики и состав двух веток (`only_in_source`, `only_in_target`, `modified`, `same`, `source_disallowed`, `target_disallowed`, `source_only_patterns`, `target_only_patterns`). |
| `rtools git branch sync <SOURCE> <TARGET> [--dry-run] [--apply] [--force] [--yes]` | Привести состав `target` к `source` по политике `target`. По умолчанию — dry-run план. |
| `rtools git branch restore <BACKUP_ID> [--dry-run]` | Восстановить файлы, удалённые/изменённые предыдущим `sync`, из бэкапа. |
| `rtools git branch backups` | Список бэкапов, созданных `sync --apply`. |
| `rtools git merge <SOURCE> <TARGET> [--dry-run] [--apply] [--commit] [--yes] [--json]` | Локальный merge `source → target` с политикой `target` из Git-дерева `target`: план, подтверждение, merge без auto-commit, reconciliation запрещённых Git-tracked файлов, проверка политики после merge. |

Общие флаги (`--format text|json`, `--pretty`, `--quiet`, `--workspace <DIR>`) —
как у остальных `rtools git` команд; `--format json` печатает JSON-отчёт в stdout.

### `.rtools/branch.toml` (Branch Manifest / Policy)

```toml
[branch]
name = "main"            # имя ветки
policy = "managed"       # "managed" | "unmanaged" (по умолчанию "managed")

[paths]
include = ["src/**", "tests/**", "Cargo.toml", "README.md", ".rtools/**"]
exclude = ["target/**", ".env", "*.log"]
```

- `policy = "managed"` — состав ветки определяется политикой; `include` обязателен
  и не может быть пустым. `policy = "unmanaged"` — политика не применяется:
  `sync` ничего не планирует, `validate` не находит недопущенных файлов.
- Паттерны: `\` приводится к `/`; абсолютные пути и `..` запрещены; ведущий `./`
  снимается; завершающий `/` эквивалентен `/**`; `include` + `exclude`, при
  пересечении **побеждает `exclude`**.
- `.rtools/branch.toml` — политика ветки-цели; `sync` **никогда её не удаляет и не
  перезаписывает** (при различиях между ветками она остаётся в плане как
  `modifications` с причиной `policy file differs between branches; target policy is kept`,
  но не считается реальным изменением синхронизации и не изменяет ветку).
- Невалидный TOML/паттерн → ошибка `InvalidArgument` (exit 2).

### Политика и конфликты (`BranchComparator`)

- Ограничения: `InvalidArgument`, `NotFound`, `OutsideWorkspace`,
  `PermissionDenied` → exit 2; прочие ошибки git/IO → exit 1.
- План строится только по Git-деревьям (детерминированно, до мутаций):
  - `additions` — файлы `source`, допущенные политикой `target` и отсутствующие в `target`;
  - `modifications` — файлы, допущенные `target`, но отличающиеся blob/режимом;
  - `removals` — файлы `target`, **не** допущенные политикой `target` (кроме
    `.rtools/branch.toml`), только если у `source` есть политика; `removed_paths` —
    свёрнутый список каталогов для пользовательского вывода;
  - `preserved` — совпадающие допущенные файлы; `conflicts` — конфликты политик.
- Конфликты политик (`detect_policy_conflicts`), план не применяется и завершается exit 2
  **как в dry-run, так и в `--apply`**: `target-contradiction` (include и exclude `target`
  указывают на один literal-паттерн), `source-excludes-target-include` (источник исключает
  файл, который `target` включает literal-паттерном), `empty-target-name`/`empty-source-name`,
  `invalid-target-config`/`invalid-source-config`.
- **Контракт отказа `sync`/`merge` (0.1.8):**
  - `sync`: при непустом `conflicts` в `--format json` на stdout печатается JSON плана
    (с `conflicts`), человекочитаемый план — в stderr (если не `--quiet`); в текстовом
    режиме — план + строка `Policy conflicts would prevent synchronization.` (dry-run)
    или `Policy conflicts prevent synchronization.` (`--apply`) в stdout. Код возврата 2
    в обоих режимах, ничего не изменяется.
  - `sync --apply` по грязному дереву без `--force`: `--format json` — JSON плана на stdout
    + план и `error: ...` в stderr; текст — план + сообщение + `error:` в stderr; exit 2.
  - `branch_sync_fail` (ошибки применения уже после подтверждения): в JSON-режиме на
    stdout печатается `ManagementError` JSON (`{"error": {...}}`), `error:` — в stderr; exit 2.
  - `merge`: `policy_conflicts` — информационны (не блокируют); отказ только при
    `policy_valid: false` / непустом `policy_errors`. В JSON-режиме отказ печатает
    отчёт/план JSON на stdout + `error: ...` в stderr; exit 2.
  - **Параллельные запуски:** `BranchSynchronizer::apply` сериализуется по репозиторию —
    внутрипроцессный mutex + межпроцессный lock-файл `<git-dir>/rtools-branch.lock`
    (атомарный `create_new`, удаляется на drop; «протухший» старше 120 s перехватывается;
    если `.git` недоступен для записи, используется только внутрипроцессный mutex).
    `sync` без `--apply` (dry-run) блокировку не берёт.
- **Effective target (идемпотентность):** если `target` сейчас checkout, его git-дерево
  накладывается на index (staged изменения) и staged `.rtools/branch.toml`; `apply`
  вносит изменения в working tree и index (без commit), поэтому повторный `plan`
  видит результат и `sync --apply` становится no-op (`Nothing to synchronize`).
  Для не-checkout ветки используется её закоммиченное дерево.

### `sync` — безопасность и подтверждения

1. **Dry-run по умолчанию.** Без `--apply` печатается полный план (`Files to
   preserve`, `Exclude patterns`, `Files to add/modify/remove`, `Summary`, отметка
   `Dry-run: completed` / `Use --apply to execute synchronization.`, статус working
   tree) и ничего не меняется. В JSON: `has_changes`, `additions`, `modifications`,
   `removals`, `removed_paths`, `conflicts`, `preserved` и т. д. `has_changes`
   (и `has_sync_changes`) **не учитывают** policy-only расхождение `.rtools/branch.toml`:
   политика `target` при синхронизации не переписывается, поэтому единственное отличие
   политик не делает план применимым — `sync --apply` для такого плана выводит
   `Nothing to synchronize: target already matches the policy.` и выходит с кодом 0.
   В плане `.rtools/branch.toml` может присутствовать в `modifications` с пояснением
   `policy file differs between branches; target policy is kept`.
2. **`--apply`:** конфликты политик → exit 2 до любых изменений. Цель `target`
   должна быть checkout (иначе exit 2: `target branch <T> is not checked out ...`) —
   проверяется до запроса подтверждения; `--force` снимает эту проверку.
3. **Грязное рабочее дерево** (staged/unstaged/untracked): без `--force` → exit 2
   с перечнем; `--force` разрешает, но **пользовательские изменения не
   перезаписываются**: любой запланированный путь, пересекающийся с
   staged/unstaged/untracked, пропускается (`skipped` + предупреждение);
   untracked-файл в пути добавления также приводит к отказу без `--force`.
4. **Подтверждение:** в интерактивном TTY требуется ввести `yes`; в не-TTY без
   `--yes` — ошибка (`--yes`) и exit 2, ничего не мутируется. `--force` требует
   **второго** подтверждения (`force branch synchronization`).
5. **Удаления** выполняются только после подтверждения и полного списка
   удаляемого в плане; перед применением создаётся бэкап (для removals и modify),
   который можно восстановить через `restore <BACKUP_ID>`.
6. **Path traversal / инъекция опций:** `..` и абсолютные пути в паттернах
   запрещены; имена веток/бэкапов, начинающиеся с `-`, отклоняются (не попадают в
   git как опции).
7. `sync` не делает `git commit`, `git push` и не создаёт новых веток. Повторный
   `sync --apply` для уже применённого плана — `Nothing to synchronize: target
   already matches the policy.` и exit 0.

### Бэкапы

- Бэкапы `sync --apply` хранятся в `<git-common-dir>/rtools-branch-backups/`
  (`.git/rtools-branch-backups/<id>.json` для обычного репозитория, вне working tree);
  `rtools git branch backups [--format json]` возвращает массив записей
  (`BackupRecord`: id, ветки, время, файлы), `rtools git branch restore <ID> [--dry-run]`
  возвращает удалённые файлы (и содержимое изменённых), с защитой от path traversal по id.

### Примеры

```bash
# Посмотреть ветки и политики
rtools git branch list
rtools git branch view dev

# Создать/отредактировать политику текущей ветки
rtools git branch config --init
rtools git branch config --include "src/**" --include "Cargo.toml"
rtools git branch config --add-include "docs/**" --add-exclude "secret/**" --dry-run

# Проверка и сравнение
rtools git branch validate
rtools git branch diff dev main --format json

# План синхронизации (dry-run по умолчанию) и применение
rtools git branch sync dev main --dry-run
rtools git branch sync dev main --apply          # спросит подтверждение в TTY
rtools git branch sync dev main --apply --yes
rtools git branch sync dev main --apply --force --yes

# Бэкапы и откат
rtools git branch backups
rtools git branch restore <backup-id>
```

---

## `.github/branch.toml` (multi-branch policy, v1.3)

Новая конфигурация описывает политики нескольких веток одним файлом в корне
репозитория:

```toml
[settings]
version = 1                    # обязателен; поддерживается только 1
default_policy = "managed"     # "managed" | "unmanaged"; по умолчанию "managed"

[branches.main]
policy = "managed"
include = ["src/**", "Cargo.toml", "README.md", ".github/**"]
exclude = ["target/**"]

[branches.dev]
policy = "managed"
include = ["src/**", "docs/**", "Cargo.toml", "README.md", ".github/**"]
exclude = ["target/**", ".env"]

[branches.legacy-feature]
policy = "unmanaged"
```

- `[settings].version` обязателен и должен быть `1`; отсутствие/другое значение —
  ошибка парсинга (exit 2).
- Неизвестные поля в `[settings]`, `[branches.<name>]` и других секциях
  **игнорируются** с предупреждением `unknown field ...` (не ошибка).
- Семантика паттернов — как в v1.2: `\` → `/`, ведущий `./` снимается,
  абсолютные пути и `..` запрещены, завершающий `/` эквивалентен `/**`,
  `include` + `exclude`, при пересечении побеждает `exclude`. Невалидный паттерн —
  ошибка с диагностикой (exit 2).
- `default_policy` используется **только генератором** (для веток, которых нет в
  `[branches]`); при разрешении политики ветка без записи в `.github/branch.toml`
  и без legacy-файла политики **не имеет** (не считается `managed` по умолчанию).
- Файл полностью локален: никаких GitHub API-вызовов.

### Приоритет политик и legacy `.rtools/branch.toml`

Для ветки `B` effective-политика выбирается так:

1. `[branches.B]` в `.github/branch.toml` (в дереве ветки; для рабочего дерева —
   файл в рабочем дереве);
2. иначе `.rtools/branch.toml` из дерева ветки (legacy, v1.2) — **кроме**
   случая, когда `[branches.B]` явно `policy = "unmanaged"` (тогда политики нет);
3. иначе политики нет (`None`).

- Старые репозитории с `.rtools/branch.toml` продолжают работать без изменений.
- Ветки, отсутствующие в `.github/branch.toml`, не получают `managed`-политику
  автоматически — у них либо legacy-политика, либо политики нет.
- Невалидный `.github/branch.toml` (в рабочем дереве или в дереве ветки) →
  ошибка с диагностикой (exit 2), а не тихий откат к legacy.
- Legacy-файлы **никогда не удаляются и не переписываются** — ни `generate`, ни
  `import-legacy`, ни `merge`.
- `config check` показывает расхождения `include`/`exclude`/`policy` между
  legacy-файлом и записью `.github/branch.toml` для той же ветки (запись
  `.github/branch.toml` выигрывает, но расхождение — предупреждение/конфликт в
  отчёте).

### Branch Policy Auto Discovery

`rtools git branch config discover [--branches dev,main] [--json] [--pretty]` —
**read-only** анализ без checkout, без обращения к index и рабочему дереву
(читаются только Git-деревья и история через существующие абстракции
`BranchManifest`/`load_manifest`, `RepoHandle`, `Backend::{Libgit2, Cli}`):

- Анализируются локальные ветки (при `--branches` — только указанные; имена
  валидируются, `-`/path traversal отклоняются exit 2). Ветки без коммитов
  попадают в `skipped_branches`.
- Для каждой ветки читается Git tree (пути, blob SHA, mode), история добавлений/
  удалений (`git diff-tree --stdin --root --no-renames -r -z`) и общая история
  ветвления (`merge-base`, ahead/behind).
- Классификация:
  - **Common files** — одинаковый blob во всех проанализированных ветках;
  - **Branch-specific files** — файл есть не во всех ветках (или в ветке есть, в
    другой нет);
  - **Modified files** — одинаковый путь с разными blob/mode между ветками;
  - **Shared directories** — каталоги, в которых есть файлы, общие для всех
    веток;
  - **Branch-specific directories** — каталоги, присутствующие не во всех ветках;
  - **Deleted paths** — пути, удалённые в истории ветки (с атрибуцией ветки);
  - **Uncertain paths** — не попавшие в автоматические `exclude`;
  - **Untracked data** — untracked-файлы рабочего дерева только подсчитываются и
    выводятся как warning, в политику **не попадают**.
- **Критическое правило:** отсутствие файла в ветке **не равно** запрету. Для
  каждого отсутствующего пути определяется причина: `deliberately-excluded`
  (файл есть в других ветках/истории и осознанно исключён), `missing-from-history`
  (удалён/никогда не был в истории ветки), `not-yet-ported` (ветка отстаёт от
  предка) или `unknown`. При неуверенности **auto-exclude не создаётся** — путь
  остаётся в `uncertain` с причиной, а генератор предпочитает безопасные общие
  `include`-паттерны.
- Существующие явные записи `[branches.<name>]` в `.github/branch.toml`
  сохраняются (`origin = "existing"`, `preserved = true`) и не перезаписываются.
- Текстовый отчёт до записи: `Branch Policy Discovery`, `Repository: ...`,
  `Detected branches:`, `Analysis:` (counts), `Suggested policies:` (include/
  exclude counts), `Warnings:` с `[WARN] ...` и завершающая строка
  `No files modified. Use --apply to write configuration.`.
- JSON (`--json` / `--format json`, `--pretty`): `DiscoveryReport`
  (`repository`, `current_branch`, `detached_head`, `analysed_branches`,
  `skipped_branches`, `common_files`, `branch_specific_files`,
  `modified_files`, `common_dirs`, `branch_specific_dirs`, `deleted_paths`,
  `relationships`, `uncertain`, `untracked`, `warnings`, `suggested`, `toml`,
  `dirty`, `dirty_files`).

### `config generate` — генерация и запись

`rtools git branch config generate [--branches dev,main] [--output .github/branch.toml] [--apply] [--dry-run] [--yes]`:

- По умолчанию **dry-run**: печатает отчёт discovery + предлагаемый TOML, ничего
  не пишет. `--dry-run` вместе с `--apply` — всё равно dry-run.
- `--output <PATH>` — путь относительно корня репозитория (по умолчанию
  `.github/branch.toml`); абсолютные пути, `..`, симлинк за пределы репозитория и
  `-` отклоняются (exit 2).
- `--apply` — запись после подтверждения: в TTY — ввод `yes`, в не-TTY без
  `--yes` — ошибка и exit 2 (ничего не пишется).
- Запись атомарная: содержимое пишется во временный файл в том же каталоге и
  `rename`-ится на место; существующий файл предварительно бэкапится в
  `<git-common-dir>/rtools-branch-backups/<id>.json` + `<id>.raw` (вне working
  tree).
- Повторная генерация идемпотентна: если TOML не изменился — `unchanged`,
  файл не переписывается (`written = false`).
- Генерация для подмножества `--branches` **сохраняет** явные записи существующего
  `.github/branch.toml` для неанализированных веток.
- Пустая ветка/ветка без общего предка/большое число файлов/rename/delete/
  вложенные каталоги — все обрабатываются детерминированно; `uncertain`-пути не
  превращаются в `exclude`.

### Интерактивный режим (`generate` в TTY)

В TTY без `--branches` и без `--json` запускается мастер:

1. выбрать анализируемые ветки (список обнаруженных; пустой ввод = все);
2. подтвердить/отредактировать `include`-паттерны каждой ветки;
3. исключить каталоги (добавить в `exclude`);
4. добавить произвольные паттерны `include`/`exclude`;
5. изменить `policy` ветки (`managed` / `unmanaged`);
6. просмотреть итоговый TOML;
7. подтвердить запись (ввод `yes`; отказ — файл не пишется).

В non-TTY мастер **не запускается** — работают только явные параметры
(`--branches`, `--apply`, `--yes`, `--output`).

### `config import-legacy`

- Читает `.rtools/branch.toml` из дерева каждой локальной ветки, собирает
  `.github/branch.toml` и сливает с существующим файлом.
- Если для ветки уже есть запись `[branches.<name>]` с другими `policy`/
  `include`/`exclude` — `conflict`, импорт останавливается **до записи**
  (exit 2); ничего не перезаписывается.
- Legacy-файлы не удаляются. `--apply` — та же схема подтверждения и атомарной
  записи с бэкапом, что и у `generate`.

### `config check` и `config show`

- `check`: проверяет `.github/branch.toml`, legacy-файлы и приоритет по веткам;
  отчёт `CheckReport` (`config_path`, `config_present`, `legacy_present`, `valid`,
  `errors`, `warnings`, `branches[]` с `has_github_entry`, `has_legacy`,
  `source`, `policy`, `valid`, `errors`, `warnings`, `conflicts`,
  `unknown_branches`). Невалидный файл → `valid = false`, exit 2.
- `show`: effective-политики по веткам (`ShowReport` с `valid`; `valid = false`,
  если `.github/branch.toml` в рабочем дереве или в дереве любой ветки невалиден,
  либо есть ошибка legacy). Невалидный файл → exit 2.

---

## `rtools git merge <source> <target>` — merge с политикой target

Локальный merge `source → target`, где политика `target` берётся из **Git-дерева
ветки `target`** (никогда из рабочего дерева) и проверяется до и после merge.

```bash
rtools git merge dev main                      # план (dry-run по умолчанию)
rtools git merge dev main --json --pretty      # тот же план в JSON
rtools git merge dev main --apply              # подтверждение, merge + reconciliation, без коммита
rtools git merge dev main --apply --yes        # то же без интерактивного подтверждения
rtools git merge dev main --apply --commit --yes   # финальный merge commit после проверки политики
```

Флаги: `--dry-run` (по умолчанию), `--apply`, `--commit`, `--yes`, `--json`
(синоним `--format json`), общие `--workspace`, `--format`, `--pretty`, `--quiet`.

### Этапы

1. **План (read-only).** Резолвится и валидируется политика `target` из
   Git-дерева `target` (`.github/branch.toml` → legacy `.rtools/branch.toml` →
   политики нет). Невалидная политика → `policy_valid = false`, `--apply`
   завершается exit 2 до любых изменений. Считаются merge base, ожидаемый
   итоговый состав дерева (`expected_additions`, `expected_modifications`,
   `expected_removals` — запрещённые политикой пути результата с `origin`:
   `source`/`target`/`both`), `target_forbidden` (уже tracked-файлы `target` вне
   его собственной политики), состояние рабочего дерева (staged/unstaged/
   untracked) и предупреждения. Ничего не меняется.
   - `up-to-date` — `target` уже содержит `source` (`Nothing to merge`).
   - `fast-forward` — `source` впереди `target`; merge всё равно создаётся с
     `--no-ff`, чтобы политика была проверена на реальном результате.
   - `normal` / `unrelated-histories` — обычный merge / без общего предка.
   - Политика `unmanaged` или её отсутствие — merge выполняется **без**
     reconciliation (warning `policy unmanaged` / `target branch ... has no
     policy: the merge is not reconciled`).
2. **Проверки до apply.** Грязное рабочее дерево (staged/unstaged) → exit 2,
   изменения пользователя не трогаются. `target` не checkout → exit 2 (проверяется
   до подтверждения). Untracked-файл, который merge перезапишет → отказ (exit 2).
   `target` уже содержит файлы вне своей политики → отказ до merge с указанием
   `reconcile the target branch first (rtools git branch sync)`.
3. **Подтверждение.** `--apply` без `--yes`: в TTY — ввод `yes`, в non-TTY —
   ошибка и exit 2, ничего не выполняется. Перед подтверждением план
   пересчитывается заново (свежая проверка политики на Git-дереве `target`).
4. **Merge без коммита.** `source` вливается в checkout-ветку `target` с
   `--no-commit --no-ff`. **Конфликты не обходятся и не разрешаются
   автоматически:** merge отменяется (`git merge --abort` / reset к HEAD),
   состояние очищается (`MERGE_HEAD`/маркер удаляются), ветка остаётся
   неизменной, отчёт перечисляет `conflicts`, exit 2.
5. **Reconciliation.** После чистого merge фактический результат (index +
   рабочее дерево; затем HEAD-дерево при коммите) проверяется по политике
   `target`: запрещённые Git-tracked файлы удаляются из index и рабочего дерева
   (`removed`), после бэкапа в `<git-common-dir>/rtools-branch-backups/<id>.json`
   (`backup_id`/`backup_path`). Пропускаются файлы политики (`.github/branch.toml`,
   `.rtools/branch.toml`), пути, разрешённые политикой, и всё, что
   staged/unstaged/untracked (пользовательские данные не трогаются; если
   запрещённый файл изменён локально — он в `skipped`, `reconciliation_complete =
   false`, merge остаётся в безопасном незакоммиченном состоянии).
6. **Завершение.** Без `--commit` merge остаётся незакоммиченным (`MERGE_HEAD` +
   маркер `<git-dir>/rtools-merge-state`, `committed = false`): пользователь
   просматривает результат и коммитит сам либо повторяет
   `--apply --commit --yes`. С `--commit` (отдельное подтверждение / `--yes`)
   коммит создаётся **только после** успешной проверки политики; при pending
   merge `--commit` финализирует уже отreconciliation-енный merge, не повторяя
   его (перед коммитом проверяется, что запрещённые файлы не изменены в рабочем
   дереве). Ничего не пушится, hooks не устанавливаются (и не обходятся — только
   исследуются/документируются).

### Отчёт `MergeReport` (JSON)

`repository`, `source`, `target`, `source_commit`, `target_commit`, `merge_base`,
`mergeable`, `analysis` (`up-to-date|fast-forward|normal|unrelated-histories|
missing-source`), `policy_source`, `policy_path`, `policy_valid`, `policy_errors`,
`policy_warnings`, `policy_conflicts`, `expected_additions`,
`expected_modifications`, `expected_removals`, `dirty`, `staged`, `unstaged`,
`untracked`, `warnings`, `applied`, `merge_performed`, `conflicted`, `conflicts`,
`forbidden`, `target_forbidden`, `removed`, `skipped`, `reconciliation_complete`,
`backup_id`, `backup_path`, `committed`, `commit_oid`, `merge_state_cleaned`,
`pending_merge`.

---

**Exit codes:** `0` — успех; `1` — runtime error (IO, git, доменная ошибка);
`2` — невалидные аргументы/формат, конфликт политик, невалидная политика,
грязное дерево, target не checkout, отсутствие `--yes` в не-TTY, невалидный
бэкап, path traversal, merge-конфликт, pending merge без `--commit`.

---
