# `rtools search` — инструменты поиска

| Tool | Permissions | Phase |
|---|---|---|
| `search.text` | `FsRead` | P1 |
| `search.files` | `FsRead` | P1 |
| `search.symbols` | `FsRead` | P4 (regex); P9a (AST, `.rs`) |
| `search.references` | `FsRead` | P4 (regex); P9b (AST, `.rs` identifiers) |

## `search.text`

**Назначение:** regex-поиск по содержимому файлов проекта.

**Permissions:** `FsRead`. **Category:** `Search`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `pattern` | string | — | regex |
| `path` | string | `"."` | корень поиска |
| `include` | `[glob]` | `[]` | только файлы |
| `exclude` | `[regex]` | `[]` | `-I/--exclude`, см. ниже |
| `case_insensitive` | bool | `false` | `-i` |
| `max_results` | `u64` | `1000` | `0` = без лимита |
| `context_before` | `u64` | `0` | строк до |
| `context_after` | `u64` | `0` | строк после |

**Output:** `{matches: [{path, line, column, content, context_before, context_after}], count, truncated, warnings?}`.

**Семантика:**

- Один проход по строкам на файл; файл открывается один раз.
- `max_results` — глобальный лимит; `truncated == (max_results > 0 && count >= max_results)`.
- `column` — 1-based, начало первого совпадения на строке.
- Binary / не-UTF-8 файлы — пропускаются без падения (не считаются skipped).
- `context_before` / `context_after` — массивы строк; могут быть неполными на границах файла.
- `warnings` — например, `--include`/`--exclude` проигнорированы, когда `path` указывает на один файл.

**Errors:** `InvalidArgument` (regex), `NotFound`, `OutsideWorkspace`, `Io`.

**CLI:**

```bash
rtools search text 'fn\s+\w+'
rtools search text 'hello' -i
rtools search text 'MATCH' --context-before 2 --context-after 2
rtools search text 'x' --max-results 3 --format json
rtools search text 'TODO' --include '*.rs' -I 'target'
rtools search text 'TODO' -I 'target/'
rtools search text 'TODO' -I 'target/|\.git/'
rtools search text 'TODO' -I 'vendor/' -I 'build/'
rtools search text 'TODO' -I '^src/generated/'
# Windows PowerShell:
rtools search text 'TODO' -I 'target/'
rtools search text 'TODO' -I 'target/|\.git/'
```

**Agent tool:** `search.text`.

### Семантика `-I/--exclude`

- Каждое выражение используется **как есть** (никогда не переписывается и не обрезается) и должно совпасть с кандидатом **целиком** — эквивалент `^(?:<expr>)$`.
- Кандидаты (разделитель всегда `/`, на всех ОС; выражения не нормализуются):
  1. полный относительный путь (например, `src/target/build/out.rs`);
  2. каждый префикс родительского каталога с `/` на конце (`target/`, `src/target/`);
  3. полный путь с `/` на конце, если это каталог;
  4. каждый компонент пути как есть (`target`);
  5. каждый компонент каталога с `/` на конце (`target/`).
- Следствия: `target` и `target/` исключают каталоги `target` на любой глубине; `^src/target/` привязывает путь к корню; `vendor/` исключает любой каталог `vendor`; `^target/$` исключает только каталоги `target`, но не обычный файл с именем `target`; `target/build` исключает `target/build/` в корне и каталог `target/build/` на любой глубине (полный путь), но не `src/target/build/` как подстроку пути.
- Регулярное выражение: синтаксис `regex` crate (Rust); `.` и другие метасимволы сохраняют regex-смысл — для литерального `.git` используйте `\.git`; альтернация `|` и группы `(...)` работают как обычно (заворачивайте в `(?:...)`, если сомневаетесь); без `(?i)` поиск регистрозависим, `(?i)` включает case-insensitive.
- Пустой regex (`''`) не совпадает ни с чем; невалидный regex — ошибка (`search *`/`fs list`: exit 1; `tree`: exit 2).
- Экранирование в shell: берите шаблон в одинарные кавычки (`'target/'`, `'target/|\.git/'`), чтобы `|`, `\` и `*` не интерпретировались shell. В Windows PowerShell одинарные кавычки удерживают `|` от конвейера; обратный слэш в regex — это escape символа, а не разделитель пути (`target\out\.txt` в regex не соответствует `target/out.txt`).
- `--include` и `--exclude` комбинируются: файл должен удовлетворять include-фильтру и не попадать под exclude; исключённые каталоги не обходятся.

**Примечание:** дефолтных excludes у `search text` / `search files` / `search symbols` / `search references` нет — исключайте явно через `-I`.

---

## `search.files`

**Назначение:** поиск файлов по имени / расширению / размеру / времени модификации.

**Permissions:** `FsRead`. **Category:** `Search`.

**Input:**

| Field | Type | Default | Notes |
|---|---|---|---|
| `path` | string | `"."` | |
| `name` | `string?` | `null` | glob |
| `extension` | `string?` | `null` | case-insensitive, без точки |
| `min_size` | `u64?` | `null` | байты |
| `max_size` | `u64?` | `null` | байты |
| `modified_after_ms` | `i64?` | `null` | epoch ms |
| `modified_before_ms` | `i64?` | `null` | epoch ms |
| `include_hidden` | bool | `false` | `--hidden` |
| `respect_gitignore` | bool | `true` | |
| `exclude` | `[regex]` | `[]` | `-I/--exclude`, см. ниже |
| `max_results` | `u64` | `10000` | `0` = без лимита |

**Output:** `{files: [{path, size, mtime_ms?}], count, truncated, warnings?}`.

**Семантика:**

- `modified_after_ms` / `modified_before_ms` — **epoch milliseconds**, не RFC3339 (RFC3339 отложен).
- Файлы без `mtime` не проходят фильтр `modified_*`.
- `name` — glob; `*` соответствует `/` (текущее поведение `globset`).
- `extension` — без точки (`"rs"`, не `".rs"`).
- `exclude` — см. [Семантика `-I/--exclude`](#семантика--i--exclude).

**Errors:** `NotFound`, `OutsideWorkspace`, `InvalidArgument`, `Io`.

**CLI:**

```bash
rtools search files --extension rs
rtools search files --name '*ma*'
rtools search files --min-size 1024 --format json
rtools search files --modified-after-ms 1700000000000
rtools search files -I 'target|node_modules'
rtools search files -I 'target/'
rtools search files -I 'target/|\.git/'
# Windows PowerShell:
rtools search files -I 'target/'
rtools search files -I 'target/|\.git/'
```

**Agent tool:** `search.files`.

---

## `search.symbols`

**Permissions:** `FsRead`. **Category:** `Search`.

**Input:** `[SYMBOL]` (optional, exact full name; use `--name-pattern` for regex), `path="."`, `include` (default `["*.rs","*.py","*.js","*.ts","*.tsx"]`), `exclude` (`-I/--exclude`, regex, см. [Семантика `-I/--exclude`](#семантика--i--exclude)), `kind?` (filter), `name_pattern?` (regex), `max_symbols=10_000`.

**Output:** `{symbols: [{path, line, column, kind, name, visibility?}], truncated, method, warnings?}`.

**Semantics:**

- **P9a (Rust AST):** `.rs` files are parsed with `syn`. Extracted kinds: `fn`, `struct`, `enum`, `trait`, `type`, `const`, `mod`, `impl` (+methods inside `impl`). Parse errors fall back to regex for that file. `method: "ast"` when at least one `.rs` file was AST-parsed; `"regex"` otherwise.
- **P4 (regex MVP for non-Rust):** `.py` (`def`/`class`), `.js`/`.ts`/`.tsx` (`function`/`class`/`interface`/`type`/`const`/`let`/`var`).
- `kind ∈ fn|struct|enum|impl|trait|class|def|function|interface|type|const|var|mod`.
- **`[SYMBOL]` is optional.** If provided, it matches by exact full name (not as a regex); use `--name-pattern` for regex filtering. If both are given, `--name-pattern` wins and `warning: positional SYMBOL ignored because --name-pattern was provided` is printed to stderr (respects `--quiet`).

**CLI:**

```bash
rtools search symbols                          # all symbols
rtools search symbols cmd_scan                 # symbols named cmd_scan
rtools search symbols cmd_scan src/            # named cmd_scan, under src/
rtools search symbols --name-pattern '^cmd_'   # regex filter
rtools search symbols '' src/                  # all symbols under src/
rtools search symbols -I 'target'              # skip a subtree
```

**Agent tool:** `search.symbols`.

## `search.references`

**Permissions:** `FsRead`. **Category:** `Search`.

**Input:** `symbol` (required), `path="."`, `include: [glob]`, `exclude` (`-I/--exclude`, regex, см. [Семантика `-I/--exclude`](#семантика--i--exclude)), `include_strings` (bool, default `false`), `max_results=1000` (0 = unlimited).

**Output:** `{references: [{path, line, column, kind, content}], count, truncated, method, warnings?}`.

**Semantics:**

- **P9b (Rust AST):** for `.rs` files and Rust-identifier symbols (no `.`/`::`), use `syn` walk. Classification: `ExprCall` callee → `call`; `UseTree` → `use`; `ItemImpl` self-ty / trait path → `impl`; declarations → `other`; other `ExprPath`/`TypePath`/`PatIdent` → `other`. Strings are skipped naturally. `method: "ast"` when at least one `.rs` file was AST-parsed.
- **P4 (regex):** non-Rust files, non-identifier symbols (`a.b`, `foo::bar`, `_`), and parse errors fall back to word-boundary regex + `is_inside_string` heuristic.
- `kind ∈ call|use|impl|import|other`.
- **`--include-strings`** keeps matches inside string literals (regex fallback path only); by default they are skipped.

**CLI:**

```bash
rtools search references cmd_scan --include '*.rs'
rtools search references cmd_scan --include-strings
rtools search references foo -I 'tests'
```

## См. также

- [`README.md`](./README.md) — индекс всех инструментов.
- [`Fs.md`](./Fs.md) — `fs.list` (для листинга без поиска).
