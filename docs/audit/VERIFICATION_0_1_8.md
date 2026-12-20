# VERIFICATION_0_1_8 — Extended Verification & Completion `rtools 0.1.8`

- **Дата:** 2026-12-21
- **Версия:** `0.1.8` (по решению пользователя версия оставлена `0.1.8`; `cargo`/`rtools --version` → `rtools 0.1.8`)
- **Основание:** завершение ремедиации 0.1.7 ([`REMEDIATION_REPORT.md`](REMEDIATION_REPORT.md), исторический снимок) — этап Extended Verification & Completion: Stage A (GitHub CLI), Stage B (Branch Management), Stage C (кроссплатформенность), Stage D (бенчмарки), оставшиеся P2/P3-пункты (`SEC-08`, `BUG-12`/`FEATURE-11`, `DOC-01..03/07/09`, `PERF-01`, `COMPAT-02/05`) и P3-фичи (`FEATURE-01/02/03/06`), плюс матрица команд [`COMMAND_MATRIX.md`](COMMAND_MATRIX.md).
- **Ограничения этапа:** коммиты не делались (working tree, HEAD `fcafacd`, ветка `main`); реальные мутации GitHub API (issue/PR/release/tag/secret/variable/workflow) не выполнялись — только mock-сервер и read-only GET на публичные репозитории/собственный профиль; тестовые данные — только в изолированных временных каталогах.
- **Артефакты прогонов:** `/tmp/rtools-018/` (`scripts/stage_a_matrix.py`, `stage-a/{results.json,matrix_run.log,real_get*,real_get*_summary.txt}`, `scripts/stage_b.py`, `stage-b/{run-final.log,results-final.json}`, `stage-c-linux-{arm64,x86_64}-tests5.log`, `stage-c-results5-{arm64,amd64}/`, `scripts/linux_tests_norust.sh`, `stage-d/{results.json,results.md,bench.py}`, `final-test.log`). Каталог временный, не входит в репозиторий.

---

## 1. Итог по этапам

| Этап | Что проверялось | Результат | Статус |
|---|---|---|---|
| **A — GitHub CLI (mock)** | все 97 листовых GitHub-подкоманд `rtools git {issue,pr,actions,workflow,run,job,secrets,variables,tag,release,milestone,label,repo,github check}` против wiremock-подобного `gh_mock.py` (порт 18190), 150 кейсов | **150/150 PASS** (`TOTAL 150 PASS 150 FAIL 0`); 102 кейса rc=0, 48 — ожидаемый отказ rc=2; утечек токена в выводе/логах — 0 | **DONE** |
| **A — GitHub CLI (реальный read-only GET)** | `git github check`, `repo info/url`, `issue list/view/comments/labels/search`, `milestone list`, `label list`, `pr list/view/diff/files/commits/reviews/checks/status`, `actions workflows/runs/view`, `secrets list` (свой — 0 записей; чужой — 401), `variables list` (свой), `tag list`, `release list/latest/view/validate` на `cli/cli` и `igornet0/RouterAi` | **25 + 15 + 18 = 58 строк** в трёх summary-файлах; суммарно реальных GET-вызовов с rc=0 — 46, ожидаемые отказы (нет релиза/объекта → rc=2, нет доступа → rc=1) — 8; 4 строки «FAIL» — расхождение ожиданий скрипта, не продукта: C03/C04 (`secrets/variables list` своего репо возвращают rc=0 `count:0` — корректно) и I07/G07 (запрос без токена упирается в анонимный rate limit 403 → rc=1 — корректно); токен в вывод не попал | **DONE** |
| **B — Branch Management** | `git branch {list,view,validate,config [show|check|discover|generate|import-legacy|init|current|add-exclude],diff,sync [--dry-run/--apply/--yes/--force],backups,restore}`, `git merge` (policy merge) в изолированных репозиториях; 78 сценариев × SHA-1 и SHA-256 | **156/156 PASS** три прогона подряд (`run-final.log`, `results-final.json`): SHA-1 78/78 + SHA-256 78/78; 48 кейсов rc=0, 29 — rc=2 (ожидаемые отказы), включая refusals, corrupted configs, concurrency | **DONE** |
| **C — кроссплатформенность** | сборка и тесты: macOS arm64 (host), macOS x86_64 (Rosetta), Linux x86_64 (amd64-контейнер), Linux arm64 (arm64-контейнер), Windows x86_64 (MSVC, только сборка) | см. §4: macOS arm64 — полный прогон 1607 passed; macOS x86_64 — сборка + Rosetta smoke; Linux arm64 46/50 test-бинарников (1324 passed / 8 failed — все 8 в 3 `exec_*` тестах из-за отсутствия cargo/rustfmt в контейнере); Linux amd64 46/50 (1324 passed / 8 failed — те же 3); Windows — сборка `rtools.exe` (42.9 MB) и test-бинарников, запуск не выполнялся (нет Wine) | **DONE (с ограничениями)** |
| **D — бенчмарки** | release-бинарник, Apple M4 arm64, `/usr/bin/time -l`: `tree` 10k/100k/1M файлов, `search text`, `search symbols`, `fs search`, `project scan/dependencies/symbols`, `diagnostics health`, `code analyze/lint`, `git diff/status/log`, `fs list/read` | 25 результатов (`results.json`, таблица §5); масштабирование `tree` ~линейное (10k → 100k → 1M: 0.20 s → 7.85 s → 62.37 s, cl100k JSON), `--tokenizer approx` быстрее и легче по RSS на 10k (14.2 vs 38.9 MB) | **DONE** |

### 1.1 Stage A — детали

- **Матрица (mock).** `/tmp/rtools-018/scripts/stage_a_matrix.py` поднимает `gh_mock.py` (порт 18190; после прогона остановлен) и прогоняет 150 кейсов по всем 97 листовым подкомандам (39 команд — 1 кейс, 58 команд — ≥2: success/error/validation/JSON/text/флаги). Все кейсы `ok=true`; 102 rc=0, 48 rc=2 (сценарии отказов: отсутствие `--yes`, невалидный slug, csv для неподдерживаемых команд, 404 и т.п.). Ни один кейс не содержит токен в stdout/stderr/запросах-ответах.
- **Реальные read-only GET** выполнялись через `gh auth token` (аккаунт `igornet0`, токен не печатался) на `cli/cli` и `igornet0/RouterAi`:
  - `real_get_summary.txt` (25 строк): G01–G06 `github check`/`repo info`/`repo url` (в т.ч. 404 → rc=1), I01–I06 `issue list/view/comments/labels/search` и отсутствующий issue → rc=2, M01 `milestone list`, L01 `label list` (99), P01–P09 `pr list/view/diff/files/commits/reviews/checks/status` и отсутствующий PR → rc=2. Квота: 4270/5000.
  - `real_get_rest_summary.txt` / `real_get_rest3_summary.txt` (15 + 18 строк): C01 `actions workflow list` `cli/cli` (25), C01b свой репо (1), C02 `run list` (5), C03/C04 `secrets/variables list` своего репо → rc=0 `count:0`, C05 `secrets list` чужого репо → 401 rc=1, C06 `workflow view`; T01 свой `tag list` (0), T02 `cli/cli` `tag list` (30); R01–R05 `release list/latest/view/validate` (R02 своим репо без релиза → rc=2; R03/R04 `cli/cli` v2.108.0; R05 validate уже опубликованного → rc=2, 22 assets); G07/G08 no-token 403 → rc=1; I07 no-token rate limit → rc=1.
- **Исправления продукта, найденные Stage A:**
  - `BUG-13` — `IssueService::unlabel` (issue `unlabel` корректно обрабатывает несколько меток / ошибки);
  - `BUG-14` — `rtools git github check --repo` с невалидным slug `owner/repo` теперь возвращает exit 2 (`cli/github.rs::check_cmd`), а не падает/принимает мусор;
  - `BUG-15` — `release download --output` вне workspace → exit 2 (`cli/release.rs::download_cmd`);
  - `BUG-16`/`GH-1` — `actions workflow list` берёт самую свежую страницу API и подтягивает runs по каждому workflow; YAML-чтение workflow-файлов распараллелено (`github/actions/workflows.rs`).
- **`SEC-11` (остаток):** CLI резолвит пути через `Session::{resolve_input,resolve_output_file,resolve_output_dir}` (`cli/release.rs`, `cli/actions.rs`, `cli/pr.rs`, `cli/github.rs`) — абсолютные пути, `..`, symlink-выход за workspace отклоняются. Библиотечные `ReleaseService::download_assets` (санитизация имени ассета через `file_name()`) и `ActionsService::job_logs` (`options.output` пишется через `File::create`) **не** привязаны к workspace; встроенный агент использует `filesystem`-инструменты, а не эти сервисы. Зафиксировано как остаточный риск библиотечного API (статус `FIXED (CLI)`).
- **`SEC-08` (FIXED):** `GitHubClient::token: Option<Zeroizing<String>>`; ручной `Debug` печатает `Some("<redacted>")`; `build`/`build_streaming` принимают `Option<Zeroizing<String>>`; `with_base_and_token` оборачивает; `config::token_zeroizing(&SecretString) -> Zeroizing<String>`; `cli/github.rs::build_client` использует его; `apply_auth` — `bearer_auth(token.as_str())`. Тест `client_debug_redacts_token_and_zeroizing_copy_roundtrips`.
- **`TD-03`:** `USER_AGENT_VALUE = concat!("rtools/", env!("CARGO_PKG_VERSION"))` → `rtools/0.1.8` (`github/client.rs`).

### 1.2 Stage B — детали

- 156 сценариев (`stage_b.py`): 78 на SHA-1 + те же 78 на SHA-256 (`git init --object-format=sha256`), все в изолированных temp-репозиториях. Покрытие: `list`, `view`, `validate`, `config show` (нет/есть), `config check` (absent/present), `config discover`, `config generate` (dry-run/apply), `config import-legacy` (dry-run/apply + show), `config init` (в т.ч. пересоздание закоммиченного), `config current`, `config add-exclude`, отказ редактирования чужой ветки, staged-policy effective, `diff` (обычный/отсутствующая ветка/та же ветка), `sync` (dry-run, apply без `--yes` — отказ, apply `--yes`, идемпотентность, dirty-отказ, dirty `--force` сохраняет пользовательский файл, untracked-конфликт — отказ, policy-конфликты, отсутствующий source/target, target не зачекаутнут dry-run/apply-отказ), `backups list`, `restore` (dry-run, apply, повтор, неизвестный id, path traversal), повреждённый конфиг (`validate`/`list`/`sync`/`sync --apply` — отказы), traversal-pattern / unknown-policy / пустой конфиг — ошибки валидации, конкурентный `sync` (rc1=2, rc2=0, `git fsck` ok).
- **Контракт `branch sync`:** ранний конфликт-гвард возвращает rc=2 и для dry-run, и для apply при `!plan.conflicts.is_empty()`; в JSON-режиме план печатается в stdout (`branch_emit`), human-план — в stderr (если не `--quiet`); в text-режиме план + уведомление (`Policy conflicts would prevent synchronization.` / `Policy conflicts prevent synchronization.`) в stdout, rc=2. Dirty-отказ без `--force`: JSON — план в stdout + текст в stderr + `error: ...`; text — план + уведомление + `error:` в stderr; rc=2. `branch_sync_fail` в JSON печатает `ManagementError::from_error("sync", err)` в stdout + `error:` в stderr; rc=2. `merge` в JSON-режиме при отказе печатает plan/report JSON в stdout + `error: ...` в stderr; `policy_conflicts` в merge носят информационный характер, отказ только при `policy_valid:false`/`policy_errors`.
- **Блокировка `sync`:** `BranchSynchronizer::apply` берёт `repo_lock(toplevel)` — process-wide `FALLBACK_LOCK: Mutex<()>` + межпроцессный lock-файл `.git/rtools-branch.lock` (`create_new`, удаляется при Drop, stale через 120 s, fallback на in-process mutex если `.git` недоступен для записи). Dry-run лок не берёт.
- **Политики:** CLI-команды `git branch {sync,restore,backups,validate,config}` оперируют legacy per-branch `.rtools/branch.toml` (`[branch] name/policy` + `[paths] include/exclude`), закоммиченным в дерево ветки; `.github/branch.toml` (`[settings] version=1`, `[branches.<name>]`) — только для `config discover/generate/import-legacy/check/show`. `.rtools/branch.toml` никогда не планируется как `addition`, только как `modification` (`policy file differs between branches; target policy is kept`); `has_sync_changes`/`plan.has_changes` его игнорируют, sync его не пишет. `validate`/`list`/`view`/`plan_with_effective_target` используют эффективный манифест (`load_effective_manifest`), не зачекаутнутые ветки — только закоммиченное дерево.
- **SHA-256:** все OID веток/merge представлены строковым валидированным `CommitOid` (40 или 64 hex), в `git2::Oid` конвертируется только на `Backend::Libgit2` (SHA-1); `local_branch_oid` для CLI-бэкенда обрезает вывод `git rev-parse --verify` (`parse_oid(String::from_utf8_lossy(&out).trim())`).
- **Тестовая правка:** `crates/rtools/tests/git_sha256_full.rs::init_repo` использует `git init -q -b main --object-format=<fmt>` (Debian git по умолчанию создаёт `master`, а тесты ожидают `main`) → `git_sha256_full` 18/18 на macOS, Linux arm64 и Linux amd64.
- Юнит/integration наборы: `git_branch_management` 25/25, `git_ci` 31/31, `git_merge_policy` 23/23, `git_branch_policy` 23/23, `git_branch_discovery` 21/21, `git_sha256_full` 18/18.

---

## 2. Статусы находок аудита 0.1.7 (по состоянию на 0.1.8)

Итог по **72 записям**, перечисленным в таблице статусов 0.1.7 (`REMEDIATION_REPORT.md` §12.1 = `RTOOLS_FULL_AUDIT.md` §22): **50 FIXED, 4 PARTIALLY_FIXED/MITIGATED, 18 OPEN, 0 NEEDS_VERIFICATION** (50 + 4 + 18 = 72; контроль по ID — §2.3).

### 2.1 Изменения относительно 0.1.7

В 0.1.7 по этим 72 ID было **35 FIXED** (34 FIXED + `SEC-11` FIXED (CLI)), **5 PARTIALLY_FIXED/MITIGATED**, **32 OPEN** (включая `SEC-07` — OPEN by design). В 0.1.8:
- из `OPEN` закрыто 14 записей: `SEC-08`, `BUG-12`, `DOC-01`, `DOC-02`, `DOC-03`, `DOC-07`, `DOC-09`, `COMPAT-02`, `COMPAT-05`, `PERF-01`, `FEATURE-01`, `FEATURE-02`, `FEATURE-03`, `FEATURE-06` (все — с тестами/проверками, см. таблицу §2.2);
- `FEATURE-11` переведён из `PARTIALLY_FIXED` в `FIXED` (рекурсивная структура/deps — в составе `BUG-12`; git-часть — `BUG-11`);
- `FEATURE-04` остался `OPEN` и задокументирован (матрица csv/ndjson в `docs/tools/Project.md`).

Итого: 35 + 14 + 1 (`FEATURE-11`) = **50 FIXED**; 5 − 1 = **4 PARTIALLY_FIXED/MITIGATED**; 32 − 14 = **18 OPEN**.

> **Примечание о счёте 79 vs 72.** Итоговые документы аудита заявляют 79 записей (36 FIXED / 5 PARTIALLY / 38 OPEN, `REMEDIATION_REPORT.md` §12.2, `AUDIT_PROGRESS.md`), но таблица §12.1 (и `RTOOLS_FULL_AUDIT.md` §22) перечисляет только 72 ID в 69 строках: в строке `OPEN` §12.2 перечислено 32 ID, а не 38, и 7 ID из заявленных 79 нигде в отчётах не названы (сверка по категориям: SEC 11, BUG 12 vs перечислено 11, FUNC 14 vs 11, PERF 4, ARCH 4, TEST 5, DOC 9, COMPAT 5, FEATURE 12). Расхождение унаследовано из аудита 0.1.7 и в этом этапе не устранялось; ниже — статусы всех 72 реально перечисленных ID, сверенные построчно.

### 2.2 Сводная таблица (72 ID из `REMEDIATION_REPORT.md` §12.1)

| ID | Приоритет | Статус 0.1.8 | Примечание |
|---|---|---|---|
| SEC-01 / BUG-01 | P0 | FIXED | 0.1.7 |
| BUG-02 | P1 | FIXED | 0.1.7 |
| BUG-03 | P1 | FIXED | 0.1.7 |
| BUG-04 | P1 | FIXED | 0.1.7 |
| BUG-06 | P1 | FIXED | 0.1.7 |
| BUG-07 | P1 | FIXED | unified diff (0.1.7) |
| DOC-04 | P1 | FIXED | 0.1.7 |
| DOC-05 | P1 | FIXED | 0.1.7 |
| TEST-02 | P1 | FIXED | 0.1.7 |
| TEST-03 | P1 | FIXED | 0.1.7 |
| COMPAT-04 | P1 | FIXED | 0.1.7 |
| FEATURE-07 | P1 | FIXED | 0.1.7 |
| FEATURE-09 | P1 | FIXED | 0.1.7 |
| SEC-02 | P2 | FIXED | 0.1.7 |
| SEC-03 | P2 | FIXED | 0.1.7 |
| SEC-04 | P2 | FIXED | 0.1.7 |
| SEC-05 | P2 | FIXED | 0.1.7 |
| SEC-06 | P2 | FIXED | 0.1.7 |
| SEC-09 | P2 | PARTIALLY_FIXED / MITIGATED | таймаут, kill дерева, env; нет ФС/сетевой песочницы `git ci` |
| BUG-05 | P2 | FIXED | CRLF в `fs patch` (0.1.7) |
| BUG-08 | P2 | PARTIALLY_FIXED / MITIGATED | `git ci` таймаут/env; без песочницы |
| BUG-10 | P2 | FIXED | `project scan --summary` (0.1.7) |
| BUG-11 | P2 | FIXED | `diagnostics health` git (0.1.7) |
| BUG-12 | P2 | FIXED | рекурсивная структура/deps (0.1.8) |
| FUNC-01 | P2 | FIXED | 0.1.7 |
| FUNC-08 | P2 | FIXED | 0.1.7 |
| FUNC-09 | P2 | FIXED | 0.1.7 |
| PERF-01 | P2 | FIXED | `--tokenizer approx` задокументирован (0.1.8) |
| ARCH-02 | P2 | FIXED | 0.1.7 |
| TEST-04 | P2 | FIXED | 0.1.7 |
| TEST-05 | P2 | FIXED | 0.1.7 |
| DOC-06 | P2 | PARTIALLY_FIXED | `git ci`: ограничение песочницы описано в `ci.md` |
| DOC-08 | P2 | FIXED | `diagnostics health` git (0.1.7) |
| COMPAT-01 | P2 | FIXED | 0.1.7 |
| COMPAT-02 | P2 | FIXED | `shell_argv` + `PATHEXT` (0.1.8) |
| COMPAT-03 | P2 | FIXED | 0.1.7 |
| FEATURE-05 | P2 | FIXED | 0.1.7 |
| FEATURE-08 | P2 | FIXED | 0.1.7 |
| FEATURE-10 | P2 | PARTIALLY_FIXED | `git ci` таймаут/env, нет песочницы |
| FEATURE-11 | P2 | FIXED | рекурсивная структура/deps (BUG-12, 0.1.8) |
| FEATURE-12 | P2 | FIXED | 0.1.7 |
| SEC-07 | P3 | OPEN (by design) | by design: CLI-only |
| SEC-08 | P3 | FIXED | `Zeroizing<String>` + redacted `Debug` (0.1.8) |
| SEC-10 | P3 | FIXED | 0.1.7 |
| SEC-11 | P3 | FIXED (CLI) | `FIXED (CLI)`; библиотечные `download_assets`/`job_logs` — остаточный риск |
| FUNC-04 | P3 | OPEN | вне объёма этапа |
| FUNC-06 | P3 | OPEN | вне объёма этапа |
| FUNC-07 | P3 | OPEN | вне объёма этапа (warning в stderr был и раньше) |
| FUNC-10 | P3 | OPEN | вне объёма этапа |
| FUNC-11 | P3 | OPEN | вне объёма этапа |
| FUNC-12 | P3 | OPEN | вне объёма этапа |
| FUNC-13 | P3 | OPEN | вне объёма этапа |
| FUNC-14 | P3 | OPEN | вне объёма этапа |
| BUG-09 | P3 | OPEN | вне объёма этапа |
| PERF-02 | P3 | OPEN | `project stats` — не профилировался |
| PERF-03 | P3 | OPEN | `diagnostics errors` — не профилировался |
| PERF-04 | P3 | OPEN | `exec check --check build` — не профилировался |
| ARCH-01 | P3 | OPEN | дублирование CLI-парсеров/форматтеров; частично смягчено `Session::resolve_*` |
| ARCH-03 | P3 | OPEN | `scripts/rtools_inspect.sh` вне объёма этапа (не изменялся) |
| ARCH-04 | P3 | OPEN | `scripts/rtools_audit.sh` вне объёма этапа (не изменялся) |
| TEST-01 | P3 | OPEN | `scripts/rtools_audit.sh` не менялся |
| DOC-09 | P3 | FIXED | 0.1.8: `docs-lint.sh` anchor-stripping (WARN по `--i--exclude` в прозе `docs/tools/{Fs,Search}.md` остаётся — см. §6) |
| COMPAT-05 | P3 | FIXED | документировано (0.1.8) |
| FEATURE-01 | P2 | FIXED | `project symbols` (0.1.8) |
| FEATURE-02 | P3 | FIXED | `fs search` alias (0.1.8) |
| FEATURE-03 | P3 | FIXED | `actions list` alias (0.1.8) |
| FEATURE-04 | P3 | OPEN | csv/ndjson — только `tree`/`project scan`; остальное rc=2; `docs/tools/Project.md` |
| FEATURE-06 | P3 | FIXED | `code lint --deny-warnings` (0.1.8) |
| DOC-01, DOC-02, DOC-03, DOC-07 | P2/P3 | FIXED | `DOC-01`: `filesystem.tree` (0.1.8); `DOC-02`: `#limitations` (0.1.8); `DOC-03`: `filesystem.tree` (0.1.8); `DOC-07`: переформулировано про `panic!`/`unwrap` (0.1.8) |

### 2.3 Контроль счёта (72 ID)

| Статус | Кол-во | ID |
|---|---:|---|
| FIXED (включая `SEC-11` — `FIXED (CLI)`) | **50** | SEC-01 / BUG-01, BUG-02, BUG-03, BUG-04, BUG-06, BUG-07, DOC-04, DOC-05, TEST-02, TEST-03, COMPAT-04, FEATURE-07, FEATURE-09, SEC-02, SEC-03, SEC-04, SEC-05, SEC-06, BUG-05, BUG-10, BUG-11, BUG-12, FUNC-01, FUNC-08, FUNC-09, PERF-01, ARCH-02, TEST-04, TEST-05, DOC-08, COMPAT-01, COMPAT-02, COMPAT-03, FEATURE-05, FEATURE-08, FEATURE-11, FEATURE-12, SEC-08, SEC-10, SEC-11, DOC-09, COMPAT-05, FEATURE-01, FEATURE-02, FEATURE-03, FEATURE-06, DOC-01, DOC-02, DOC-03, DOC-07 |
| PARTIALLY_FIXED / MITIGATED | **4** | SEC-09, BUG-08, DOC-06, FEATURE-10 |
| OPEN | **18** | SEC-07, FUNC-04, FUNC-06, FUNC-07, FUNC-10, FUNC-11, FUNC-12, FUNC-13, FUNC-14, BUG-09, PERF-02, PERF-03, PERF-04, ARCH-01, ARCH-03, ARCH-04, TEST-01, FEATURE-04 |
| NEEDS_VERIFICATION | 0 | — |
| **Итого** | **72** | 50 + 4 + 18 = 72 |

**Контроль по категориям (72 ID):** SEC 11 (FIXED 9, PARTIAL 1, OPEN 1); BUG 11 (FIXED 9, PARTIAL 1, OPEN 1); FUNC 11 (FIXED 3, PARTIAL 0, OPEN 8); PERF 4 (FIXED 1, PARTIAL 0, OPEN 3); ARCH 4 (FIXED 1, PARTIAL 0, OPEN 3); TEST 5 (FIXED 4, PARTIAL 0, OPEN 1); DOC 9 (FIXED 8, PARTIAL 1, OPEN 0); COMPAT 5 (FIXED 5, PARTIAL 0, OPEN 0); FEATURE 12 (FIXED 10, PARTIAL 1, OPEN 1); итого 72.

### 2.4 Новые находки 0.1.8 (вне реестра 0.1.7) — все FIXED

| ID | Что | Где | Проверка |
|---|---|---|---|
| BUG-13 | `IssueService::unlabel` | `github/issues/` | Stage A mock 150/150 |
| BUG-14 | `rtools git github check --repo <bad>` → exit 2 (а не panic/мусор) | `cli/github.rs::check_cmd` | Stage A mock |
| BUG-15 | `rtools git release download --output` вне workspace → exit 2 | `cli/release.rs::download_cmd` | Stage A mock |
| BUG-16 / GH-1 | `actions workflow list`: самая свежая страница API + runs per workflow + параллельное чтение YAML | `github/actions/workflows.rs` | Stage A mock + read-only GET |
| TD-03 | `User-Agent: rtools/0.1.8` из `CARGO_PKG_VERSION` | `github/client.rs` | Stage A read-only GET |

---

## 3. Публичные изменения поведения 0.1.8

| Команда / API | Было | Стало | Документация |
|---|---|---|---|
| `rtools project symbols` | отсутствовала | обёртка над `search_symbols`: те же флаги, text\|json (csv/ndjson → rc=2), `--name-pattern` приоритетнее позиционного `SYMBOL` | `docs/tools/Project.md` |
| `rtools fs search` | отсутствовала | deprecated-алиас `search text`, предупреждение в stderr (подавляется `--quiet`) | `docs/tools/Fs.md`, `Search.md` |
| `rtools git actions list` | отсутствовала | алиас `git actions workflows` | `docs/tools/git/actions.md` |
| `rtools code lint --deny-warnings` | — | exit 1 при `warnings > 0` | `docs/tools/Code.md` |
| `rtools diagnostics health` | корень проекта | рекурсия до глубины 3 (≤256 каталогов, пропуск hidden/`target`/`node_modules`), deps по манифестам | `docs/tools/Diagnostics.md` |
| `rtools git branch sync` | — | ранний конфликт-гвард rc=2 (dry-run и apply); JSON-план в stdout; refusals с rc=2; блокировка `.git/rtools-branch.lock` | `docs/tools/git/branch-policy.md` |
| `rtools git ci` (Windows) | `sh -c` | `cmd.exe /D /S /C` через `shell_argv`; `PATHEXT` при поиске бинарей | `docs/tools/git/ci.md`, `Exec.md` |
| `GitHubClient` | `Option<String>` | `Option<Zeroizing<String>>`; `Debug` → `Some("<redacted>")`; `User-Agent: rtools/0.1.8` | — |
| `rtools git github check --repo <bad>` | — | exit 2 | `docs/tools/git/README` (help) |
| `rtools release download --output` вне workspace | писал куда угодно | exit 2 | `docs/tools/git/release.md` |
| `rtools tree --tokenizer approx` | недокументирован | быстрый путь (одобрен, см. §5) | `docs/tools/Tree.md` |

---

## 4. Stage C — кроссплатформенная матрица

| Платформа | Сборка | Тесты | Примечания |
|---|---|---|---|
| **macOS arm64 (host)** — Apple M4, rustc/cargo 1.100.1 | OK | `cargo test --workspace`: **1607 passed, 0 failed, 3 ignored** (92 test-бинарника); `cargo test -p rtools --tests`: **1321 passed, 0 failed, 0 ignored** (49 бинарников) | 3 ignored — pre-existing в `universal-ai` |
| **macOS x86_64** | OK: `target/x86_64-apple-darwin/debug/rtools` (Mach-O 64-bit executable x86_64) | Rosetta smoke: `--version` → `rtools 0.1.8`, `--help`, `tree --json` — OK | полный тест-прогон на x86_64 не выполнялся (Rosetta smoke) |
| **Linux arm64** (`debian:bookworm-slim --platform linux/arm64`) | OK: ELF `aarch64` (кросс-линкер `aarch64-linux-gnu-gcc`, изолированный `CARGO_TARGET_DIR`), 50 test-бинарников | **46/50 бинарников OK**, 1324 passed / 8 failed; `exec_build` 2/3, `exec_check` 4/6, `exec_test` 1/2 — 8 падений в 3 бинарниках | все 8 падений — из-за отсутствия `cargo`/`rustfmt` в контейнере (`linter cargo not found in PATH`, `io error: No such file or directory`); git 2.39+, fs, github, code, search, cli_dispatcher (235/235), git_sha256_full (18/18), git_branch_management (25/25), git_ci (31/31) — OK |
| **Linux amd64** (`debian:bookworm-slim --platform linux/amd64`, под Rosetta) | OK: ELF `x86_64` (линкер `x86_64-linux-gnu-gcc`), 50 test-бинарников | **46/50 бинарников OK**, 1324 passed / 8 failed; те же 3 `exec_*` бинарника | идентично arm64; ранее наблюдавшийся сбой «git init empty stderr / git_branch_management 25 failed» объяснён дефолтной веткой `master` в Debian git и исправлен в тестовом хелпере (`-b main`), плюс скрипт выставляет `GIT_AUTHOR_*`/`GIT_COMMITTER_*` |
| **Windows x86_64 (MSVC)** | OK: `target/x86_64-pc-windows-msvc/debug/rtools.exe` (PE32+ console x86-64, 42.9 MB) + test-бинарники собраны | **не запускались** — нет Wine на хосте/в контейнере | проверена только компиляция (включая Windows-ветки `shell_argv`, `PATHEXT`, `taskkill`, `child_pid`) |

**Кроссплатформенные темы (код и тесты):**
- **Process groups:** `execution/command.rs` — Unix process group (`killpg`) / Windows `taskkill /T /F` (fallback), `child_pid` доступен на всех платформах; тест `exec_command::test_exec_timeout_kills_process_tree` (13/13 на macOS и Linux-контейнерах).
- **FS security:** `WorkspaceSecurity` (`resolve_existing`/`resolve_new_creating`/`resolve_output_dir` с по-компонентной канонизацией и откатом при гонке) — работает на Unix; на macOS/Linux прогон `fs_write`, `fs_patch_delete`, `fs_read_list` зелёный в обоих контейнерах.
- **RNG:** `getrandom::fill` (SEC-04/SEC-10/COMPAT-03), без fallback на время/PID.
- **Shell:** `shell_argv` — `sh -c` на Unix, `cmd.exe /D /S /C` на Windows (`git ci`); `PATHEXT`-поиск исполняемых в `execution/policy.rs`.
- **Git OID:** SHA-1 и SHA-256 (`git_sha256_full` 18/18 на macOS arm64, Linux arm64, Linux amd64).

**Воспроизведение Linux-прогона:** `docker run --rm --platform linux/arm64|amd64 -v /tmp/rtools-018/cross/bins-<arch>:/bins:ro -v /tmp/rtools-018/scripts:/scripts:ro -v /tmp/rtools-018/stage-c-results5-<arch>:/results -e TARGET_TRIPLE=aarch64-unknown-linux-gnu|x86_64-unknown-linux-gnu -e ARCHDIR=arm64|amd64 debian:bookworm-slim sh -c 'apt-get update -qq && apt-get install -y -qq git ca-certificates procps; sh /scripts/linux_tests_norust.sh'`. Логи: `/tmp/rtools-018/stage-c-linux-{arm64,x86_64}-tests5.log`, `/tmp/rtools-018/cross/build-{arm64,amd64}-test.log`.

---

## 5. Stage D — бенчмарки (release, Apple M4 arm64, 10 CPU, 16 GB RAM)

Метод: `/usr/bin/time -l` (wall/user/sys/Max RSS) для `./target/release/rtools`; фикстуры — `/tmp/rtools-018/stage-d/fixtures/` (`tree_10k`, `tree_100k`, `tree_1m` — по 10 файлов в каталоге, `rust_ws` 4.9 MB). 25 результатов, сырые данные — `/tmp/rtools-018/stage-d/results.json`, скрипт — `bench.py`.

| Бенчмарк | rc | wall, s | user, s | sys, s | Max RSS, MB | Вывод, MB |
|---|---:|---:|---:|---:|---:|---:|
| `tree` 10 000 файлов, JSON, cl100k_base | 0 | 0.20 | 0.08 | 0.11 | 38.9 | 2.21 |
| `tree` 10 000 файлов, JSON, approx | 0 | 0.14 | 0.03 | 0.10 | 14.2 | 2.21 |
| `tree` 10 000 файлов, text, approx | 0 | 0.13 | 0.02 | 0.10 | 14.8 | 0.91 |
| `tree` 100 000 файлов, JSON, cl100k_base | 0 | 7.85 | 0.63 | 2.50 | 61.8 | 22.05 |
| `tree` 100 000 файлов, JSON, approx | 0 | 7.68 | 0.40 | 2.49 | 34.3 | 22.05 |
| `tree` 100 000 файлов, text, approx | 0 | 6.64 | 0.34 | 2.28 | 47.3 | 9.12 |
| `tree` 1 000 000 файлов, JSON, cl100k_base | 0 | 62.37 | 6.68 | 25.55 | 274.0 | 220.51 |
| `tree` 1 000 000 файлов, JSON, approx | 0 | 55.11 | 3.45 | 24.62 | 266.7 | 220.51 |
| `tree` 1 000 000 файлов, text, approx | 0 | 55.60 | 3.22 | 24.99 | 353.9 | 91.20 |
| `search text helper` (rust_ws, 4.9 MB) | 0 | 0.01 | 0.00 | 0.00 | 12.0 | 0.07 |
| `search symbols --name-pattern '^fn_'` | 0 | 0.05 | 0.04 | 0.00 | 15.6 | 0.29 |
| `search symbols fn_` (позиционный, невалидный regex) | 2 | 0.00 | 0.00 | 0.00 | 9.4 | 0.00 |
| `fs search helper` (deprecated alias) | 0 | 0.01 | 0.00 | 0.00 | 11.9 | 0.07 |
| `project scan` | 0 | 0.08 | 0.03 | 0.01 | 36.8 | 0.00 |
| `project dependencies` | 0 | 0.01 | 0.00 | 0.00 | 11.1 | 0.00 |
| `project symbols` | 0 | 0.12 | 0.05 | 0.02 | 16.7 | 0.57 |
| `diagnostics health` | 0 | 0.04 | 0.00 | 0.01 | 11.4 | 0.00 |
| `code analyze` | 0 | 0.06 | 0.05 | 0.01 | 15.3 | 0.39 |
| `code lint` (clippy) | 0 | 0.19 | 0.05 | 0.04 | 38.1 | 0.00 |
| `git diff` | 0 | 0.02 | 0.00 | 0.01 | 11.2 | 0.00 |
| `git status` | 0 | 0.02 | 0.00 | 0.00 | 11.2 | 0.00 |
| `git log --limit 100` | 0 | 0.00 | 0.00 | 0.00 | 10.7 | 0.00 |
| `fs list crates` | 0 | 0.01 | 0.00 | 0.00 | 11.7 | 0.00 |
| `fs read crates/m000/src/m0.rs` | 0 | 0.00 | 0.00 | 0.00 | 9.9 | 0.00 |
| `fs list .` (tree_10k) | 0 | 0.02 | 0.00 | 0.00 | 11.7 | 0.01 |

**Анализ масштабирования:**
- `tree` масштабируется примерно линейно: 10k → 100k → 1M (cl100k JSON) — 0.20 s → 7.85 s (×39.3 при ×10 файлов) → 62.37 s (×7.9); RSS 38.9 → 61.8 → 274.0 MB; вывод 2.21 → 22.05 → 220.51 MB (ровно ×10). Преобладает системное время (обход ФС: 0.11 → 2.50 → 25.55 s) и формирование JSON/токенизация в user time (0.08 → 0.63 → 6.68 s).
- `--tokenizer approx` против `cl100k_base`: на 10k — 0.14 vs 0.20 s и RSS 14.2 vs 38.9 MB (∼−40 % времени, −63 % памяти); на 100k — почти паритет по wall (7.68 vs 7.85 s) при RSS 34.3 vs 61.8 MB; на 1M — 55.11 vs 62.37 s (−12 %), RSS 266.7 vs 274.0 MB; текстовый вывод `approx` 55.60 s / 353.9 MB RSS / 91.20 MB вывода. Вывод: для больших деревьев доминируют ФС-операции и запись вывода, `approx` даёт основной выигрыш по памяти на умеренных деревьях и небольшую экономию на 1M; `cl100k_base` остаётся дефолтом.
- Все точечные команды на `rust_ws` (4.9 MB) укладываются в ≤0.19 s; `code lint` (0.19 s) включает запуск clippy (внешний процесс).
- Замечание: `search symbols fn_` — позиционный аргумент трактуется как regex, `fn_` невалиден как regex → rc=2 (быстрый отказ); корректный вызов — `--name-pattern`.

---

## 6. Качество и проверки

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | OK (exit 0) |
| `cargo check --workspace` | Finished (exit 0) |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | Finished (0 ошибок; только pre-existing manifest-предупреждения `unused dependency`) |
| `cargo test --workspace` | **1607 passed, 0 failed, 3 ignored** (92 test-бинарника; лог `/tmp/rtools-018/final-test.log`) |
| `cargo test -p rtools --tests` | **1321 passed, 0 failed, 0 ignored** (49 бинарников) |
| `cargo doc --no-deps -p rtools` | 0 doc-предупреждений (3 manifest-предупреждения pre-existing); битые intra-doc ссылки заменены на backticks в `cli/{actions,release,tag}.rs`, `git/branch/{auto,merge}.rs`, `github/{actions/logs,pr/merge,releases/notes,releases/operations,releases/types,tags/operations}.rs`, `git/branch/management/mod.rs` |
| `bash scripts/docs-lint.sh` | `errors=0, warnings=2`: ложный `--i--exclude` идёт из подписи якоря заголовка (`#семантика--i--exclude`) — снимается тем же `sed -E 's/\]\(#[^)]*\)/]/g'` (см. `scripts/docs-lint.sh`); остаётся известный `--porcelain` (упоминается в `docs/tools/**`, нет в help-снапшотах/ALLOWLIST). Запускать через `bash` (`sh` не поддерживает process substitution на строке 119) |
| Help-снапшоты | 163 файла (было 160): + `help_fs_search.txt`, `help_git_actions_list.txt`, `help_project_symbols.txt`; изменены `help_code_lint.txt`, `help_exec_command.txt`, `help_git_actions.txt`, `help_git_branch.txt`, `help_git_branch_track.txt`; `snapshots/README.md` обновлён; `cli_dispatcher` 235/235 |
| Stage A / B | 150/150 mock; 156/156 branch (SHA-1+SHA-256); реальные read-only GET — см. §1 |

**Примечание по snapshot `help_git_branch*.txt`:** doc-комментарий `BranchCmd::Track` намеренно содержит backticks (`` `<remote>/<branch>` ``), чтобы `cargo doc` не ругался на unclosed HTML tag; clap печатает первую строку doc-комментария дословно, поэтому в help появились backticks — снапшоты обновлены.

---

## 7. Что осталось и осознанные решения

- **Windows runtime:** проверена только сборка (MSVC) — нет Wine; `COMPAT-02` закрыт на уровне кода/веток и компиляции, поведение `cmd.exe /D /S /C` и `taskkill /T /F` в рантайме не проверялось.
- **Linux-контейнеры:** 4 падения на 3 `exec_*` бинарника — из-за отсутствия `cargo`/`rustfmt` в `debian:bookworm-slim` (не дефекты продукта; на macOS-хосте `exec_command` 13/13, `exec_build` 3/3, `exec_check` 6/6, `exec_test` 2/2).
- **FEATURE-04 (OPEN):** csv/ndjson только для `tree` и `project scan`; для остальных команд — exit 2; матрица поддержки — в `docs/tools/Project.md`.
- **SEC-11:** библиотечные `ReleaseService::download_assets` / `ActionsService::job_logs` не привязаны к workspace (CLI-путь защищён); встроенный агент использует `filesystem`-инструменты.
- **PERF-02/03/04 (OPEN):** медленные команды не профилировались (нет целей по производительности в этом этапе); `exec check` получил общий таймаут-бюджет (FUNC-08/09), но не оптимизацию скорости.
- **ARCH-01, ARCH-03, ARCH-04, TEST-01 (OPEN):** `ARCH-01` — дублирование парсеров/форматтеров остаётся (частично смягчено `Session::resolve_*`); `scripts/rtools_inspect.sh` и `scripts/rtools_audit.sh` вне объёма этапа и не изменялись (`rtools_audit.sh` проверен только `--help`; его запуск без аргумента `--help` трактует `--help` как имя бинаря — поведение скрипта не менялось).
- **`SEC-07` (OPEN by design), `BUG-09`, `FUNC-04/06/07/10..14` (OPEN):** не входили в объём этапа.
- **`SEC-09`, `BUG-08`, `DOC-06`, `FEATURE-10` (PARTIALLY_FIXED/MITIGATED):** `git ci` получил таймаут, kill дерева и очистку env, но не ФС/сетевую песочницу; ограничение задокументировано в `docs/tools/git/ci.md`.

---

## 8. Git-состояние и hygiene

- HEAD `fcafacd`, ветка `main`, **коммитов нет**, push не выполнялся.
- Отслеживаемые файлы изменены (working tree): **92 файла** (`+6053/−899` по `git diff --stat` до правок документации этого отчёта); неотслеживаемые: `docs/audit/` (7 → 8 файлов после добавления этого отчёта), `crates/rtools/tests/snapshots/{help_fs_search,help_git_actions_list,help_project_symbols}.txt`.
- Мок-сервер `gh_mock.py` остановлен; docker-контейнеров не осталось (`docker ps` пуст).
- Временные артефакты `/tmp/rtools-018/` (~42 GB свободно после чистки `target-{amd64,arm64}` и фикстур `tree_100k`/`tree_1m`; оставлены `bins-{arm64,amd64}`, `tree_10k`, `rust_ws`, `results*`).
- Связанные документы: [`RTOOLS_FULL_AUDIT.md`](RTOOLS_FULL_AUDIT.md), [`REMEDIATION_REPORT.md`](REMEDIATION_REPORT.md), [`COMMAND_MATRIX.md`](COMMAND_MATRIX.md), [`AUDIT_PROGRESS.md`](AUDIT_PROGRESS.md), [`ROADMAP.md`](ROADMAP.md); пользовательские гайды — [`docs/tools/README.md`](../tools/README.md).
