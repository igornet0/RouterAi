# `rtools tree`

Scan a directory tree and print per-file statistics: lines (total / non-empty / code / comment / blank), token counts, file sizes, and skip reasons. Available as a CLI (`rtools tree`) and as the `filesystem.tree` agent tool.

## Usage

```
rtools tree [OPTIONS] [PATH]
```

`PATH` defaults to `.`. It must exist and be a directory.

### Options

| Flag | Description |
|---|---|
| `-I, --exclude <REGEX>` | Exclude regex (repeatable). Each expression is used **as-is** and matched against the whole candidate: the full relative path, trailing-slash directory prefixes, and path components (see [Exclude semantics](#exclude-semantics)). **`.` is a regex metacharacter** — use `\.git` to exclude `.git`. |
| `--include <GLOBS>` | Include glob (repeatable, comma-split at the top level; commas inside `{...}` do not split). Only files are filtered; directories are always traversed. |
| `--depth <N>` | Directory depth (`0` = root only; omitted = unlimited). |
| `--tokenizer <NAME>` | `approx` \| `cl100k_base` \| `o200k_base` (aliases `approximate`, `cl100k`, `o200k`; case-insensitive). |
| `--format <FMT>` | `text` (default) \| `json` \| `csv` \| `ndjson`. |
| `--summary` | Only statistics — no tree lines. Cannot be combined with `--depth`. |
| `--hidden` | Include hidden files and directories. |
| `--no-ignore` | Do not respect `.gitignore` / `.ignore` / `.git/info/exclude` / global gitignore (and ignore files in parent directories of the scan root; see [Ignore sources](#limitations)). |
| `--follow-links` | Follow symlinks (cycle-safe, confined to the scan root). |
| `--max-file-size <SIZE>` | Bytes; supports `K`/`M`/`G` (×1024); `0` = unlimited. Default `2M`. |
| `--max-nodes <N>` | Maximum node count; `0` = unlimited. Default `100000`. |
| `--no-default-excludes` | Drop the built-in excludes (`.git`, `target`, `node_modules`). |
| `--pretty` | Pretty-print JSON. Only valid with `--format json`. |
| `--quiet` | Suppress warnings on stderr. |

Default excludes: `^(?:\.git|target|node_modules)$` (dropped with `--no-default-excludes`). User `--exclude` expressions are added on top; they are matched against the full relative path, every trailing-slash directory prefix, and each path component, with `/` as the separator on every platform. Patterns are regexes (`regex` crate syntax): case-sensitive by default (`(?i)` opts in), `.`/`|`/groups retain regex meaning, an empty pattern matches nothing, an invalid regex exits `2`. Quote patterns in your shell (`'target/|\.git/'`; single quotes in Windows PowerShell keep `|` from being a pipeline).

### Exclude semantics

Each expression behaves as if wrapped in `^(?:<expr>)$` and is tested against: the normalized full relative path; every proper directory prefix ending in `/` (e.g. `target/`); the full path plus `/` when the entry is a directory; each path component as-is; and each component with `/` when it names a directory. Therefore `target`, `target/`, `^target/` all exclude every directory named `target` at any depth; `^src/target/` pins the `src/target/` directory and its contents (only the directory prefixes with trailing `/` are multi-segment; component candidates are single names like `target/`); `vendor/` excludes any `vendor` directory; `target/build` excludes `target/build/` at the repository root plus any path whose full relative path is `target/build` (not `src/target/build/`); `build` or `build/` excludes every `build` directory; `^target/$` matches `target` directories at any depth but never a regular file named `target`. Backslashes are never path separators (`target\out\.txt` is a regex escape sequence, not `target/out.txt`), and `target\out\.txt` as a shell-supplied regex is a Rust regex escape error for `\o`.

## Examples

```bash
rtools tree .
rtools tree . -I 'node_modules|target|\.git'
rtools tree . -I 'target/'
rtools tree . -I 'target/|\.git/'
rtools tree . --hidden --no-default-excludes -I '\.git/'
# Windows PowerShell:
rtools tree . -I 'target/'
rtools tree . -I 'target/|\.git/'
rtools tree . --include '*.rs,*.py,*.ts'
rtools tree . --depth 3
rtools tree . --tokenizer o200k_base
rtools tree . --tokenizer approx
rtools tree . --summary
rtools tree . --format json
rtools tree . --format json --pretty
rtools tree . --format csv
rtools tree . --format ndjson
rtools tree . --hidden --no-ignore
```

## Formats

### `text` (default)

```
<root name>
├── src/            [LOC: … | TOK: …]
│   ├── main.rs     [LOC: … | TOK: … | SIZE: … B]
│   └── lib.rs      [LOC: … | TOK: … | SIZE: … B]
└── .env            [skipped: symlink]

────────────────────────────────────────────────────
PROJECT STATISTICS
…
────────────────────────────────────────────────────
```

- `[skipped: binary|invalid_utf8|too_large|symlink|permission_denied|other]` marks entries the scanner could not include.
- `[truncated]` on a directory means the tree at that depth was not fully expanded (`--depth`, `--max-nodes`, or permission denied).
- With `--summary`, only the header and statistics block are printed.
- Warnings are printed to `stderr` (up to 20 + `… and N more`); `--quiet` suppresses them.

### `json`

Schema = `TreeReport`. Compact by default (agent-oriented); `--pretty` for humans. `root_node.path` is always `"."`. No `NaN`/`Infinity`; all numeric fields are `u64` for platform independence.

### `csv`

Header (always exactly these 11 columns):

```csv
path,depth,type,size_bytes,lines,non_empty_lines,code_lines,comment_lines,blank_lines,tokens,skipped_reason
```

- One row per node in pre-order; `depth` of the root is `0`.
- `type` ∈ `directory|file|symlink|summary`. When `is_symlink` is true, `type` is `symlink` regardless of whether the target is a directory (flat formats lose the “target is a directory” bit; use `json` if you need it).
- `skipped_reason` is empty for normal entries, otherwise `binary`, `invalid_utf8`, `too_large`, `symlink`, `permission_denied`, or `other`.
- With `--summary`, a single row is emitted with `type=summary` and per-project aggregates; `skipped_reason` is empty.
- Names containing `,`, `"`, or `\n` are escaped per RFC 4180.

### `ndjson`

Three record kinds, one valid JSON object per line:

```json
{"type":"meta","schema_version":1,"root":"/abs","tokenizer":{...},"options":{...}}
{"type":"node","depth":0,"path":".","name":"project","type_kind":"directory","is_symlink":false,"size_bytes":4096,"lines":120,"non_empty_lines":90,"code_lines":70,"comment_lines":20,"blank_lines":30,"tokens":812,"skipped":null,"truncated":false}
{"type":"summary","statistics":{...},"warnings":{...},"skipped":{...},"truncated":false,"omitted_nodes":0}
```

- Order: `meta`, then every `node` in pre-order, then `summary`.
- `type_kind` ∈ `directory|file|symlink`; when `is_symlink` is true, `type_kind` is `symlink` regardless of `is_directory`.
- With `--summary`: only `meta` + `summary`.

## Skip reasons

| Reason | Meaning |
|---|---|
| `binary` | File contains a NUL byte. |
| `invalid_utf8` | File is not valid UTF-8. UTF-16 BOM files are currently classified here (see Limitations). |
| `too_large` | `metadata.len() > --max-file-size`. Content was not read. |
| `symlink` | Symlink not followed, target outside the scan root, or a symlink cycle. |
| `permission_denied` | `fs::read` returned `PermissionDenied`. |
| `other` | Any other error (FIFO, socket, stat failure, …). |

`skipped.total_files` equals the sum of all reason counters; `skipped.unreadable_directories` counts directories whose `read_dir` failed (the directory stays in the tree with `truncated = true` and a warning is emitted).

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success (even with warnings or skipped files). |
| `1` | Fatal runtime error (missing path, not a directory, unreadable root, output error). |
| `2` | Usage error (invalid regex/glob, unknown tokenizer/format, invalid flags). |

`--help` and `--version` exit `0`.

## Agent tool

`filesystem.tree` (permissions: `FsRead`) accepts the same options as a JSON object:

```json
{
  "path": ".",
  "exclude": ["node_modules|target|\\.git"],
  "include": ["*.rs", "*.py"],
  "depth": null,
  "tokenizer": "cl100k_base",
  "follow_symlinks": false,
  "include_hidden": false,
  "respect_gitignore": true,
  "max_file_size": 2097152,
  "max_nodes": 100000,
  "summary": false
}
```

All fields are optional (`additionalProperties: false`). The resolved `path` is confined to `ToolContext::workspace()`; anything outside is rejected with `PermissionDenied`. The response is the full `TreeReport` JSON object (same shape as `--format json`). Scans run on a blocking thread so the async runtime is not blocked.

## Tokenizers

- `cl100k_base` (default) — GPT-4 family.
- `o200k_base` — GPT-4o family.
- `approx` — `ceil(chars / 4)`. **Heuristic only**; the report sets `tokenizer.approximate = true` and the text output prefixes the tokenizer name with `approx`. No accuracy claim is made.

### Performance note (PERF-01)

`cl100k_base`/`o200k_base` load their BPE tables and tokenize every file's text; `approx` does not load a table and is a pure character-count fast path. The benchmark on a synthetic flat tree (files filled with repeated text, release build, Apple M4) measured:

| Tree size | `cl100k_base` json | `approx` json | `approx` text |
|---|---|---|---|
| 10 000 files (39 MB) | 0.20 s, 38.9 MB RSS | 0.14 s, 14.2 MB RSS | 0.13 s, 14.8 MB RSS |
| 100 000 files (391 MB) | 7.85 s, 61.8 MB RSS | 7.68 s, 34.3 MB RSS | 6.64 s, 47.3 MB RSS |
| 1 000 000 files (3.8 GB) | 62.4 s, 274 MB RSS | 55.1 s, 267 MB RSS | 55.6 s, 354 MB RSS |

On large trees the cost is dominated by per-file I/O/syscalls; the memory difference between tokenizers is visible at 10k–100k (the BPE table is ~25 MB). Use `--tokenizer approx` (+ `--summary` for estimates) when the exact GPT token count is not required or the tree is very large; use `--tokenizer cl100k_base` (default) when token counts feed a budget. Note that `--max-nodes` defaults to `100000`: a 1M-file tree is truncated unless `--max-nodes 0` is passed.

## Statistics semantics

- `total_lines = non_empty_lines + blank_lines`.
- `non_empty_lines = code_lines + comment_lines`.
- `blank_lines` — lines whose `trim()` is empty.
- `comment_lines` — lines that consist only of comment markers and whitespace (best-effort; see Limitations).
- `total_bytes` ≥ `text_bytes`: `total_bytes` counts every file that passed the filters (including skipped ones), `text_bytes` counts only successfully read text.
- `files + skipped_files` equals the number of file-level nodes (when not truncated).
- With `--summary`, the tree is not materialized: `root_node.children` is empty, `omitted_nodes` equals the number of descendants that would have been emitted, and `truncated` is `true` — this is a signal that the tree is not included, not that the project is empty.

## Limitations

- Only **line-prefix** comments are counted (`//`, `#`, `--`, `<!--`, `%`, and `/*` for `/* */` at the start of a line). Block comments (`/* … */`) and inline trailing comments (`code // note`) are classified as code.
- Comment scanning is best-effort: string literals are not parsed, so a line like `let s = "// not a comment";` is counted as code (correct), but `let s = "/* */";` is also counted as code (also acceptable).
- UTF-16 BOM files are currently classified as `invalid_utf8`, not decoded.
- Ignore sources: `.git/info/exclude`, `.gitignore`, and `.ignore` in every scanned directory, the global gitignore (`core.excludesFile` from `$GIT_CONFIG_GLOBAL` / `~/.gitconfig`, else `$XDG_CONFIG_HOME/git/ignore`, else `~/.config/git/ignore`), and — when the scan root is inside a git repository — ignore files in parent directories up to the repository root. Patterns use gitignore semantics (`!` whitelist, leading `/` anchoring, trailing `/` directory-only, `**`, `[abc]`, `\#`/`\!` escapes); inner files take precedence over outer ones.
- `FilterMatchedNothing` is emitted by the CLI when a user-supplied `--include` glob matched no files, or a user-supplied `--exclude` regex matched no paths (`excluded_paths == 0`). Default excludes never trigger the warning. Excludes are checked before the hidden/gitignore skips so a pattern such as `\.git` counts as matched even when `.git` would otherwise be hidden.
- `--max-nodes` uses an approximate node counter (files + skipped files + directories); the exact `omitted_nodes` count may be slightly off on very large trees. The `truncated` flag and the fact of truncation are always correct.
- Deeply nested trees may exceed the serializer’s stack; use `--summary` or `--depth` for very large repositories.
- Piping machine-readable output into `head` can surface an `EPIPE` error on `stderr` (`error: csv: csv error: Broken pipe`). The exit code is `1`. Wrap with `|| true`, redirect `2>/dev/null`, or read the full output if you need a clean exit.
- `--summary` and `--depth` are mutually exclusive by design (the summary has no tree lines).
- `--pretty` is only meaningful with `--format json`.

## See also

- [`README.md`](./README.md) — index of all `rtools` tools.
- `rtools --help` — generated CLI help (matches the Options table above).
