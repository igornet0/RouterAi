# RouterAi documentation

Index of project documentation. Start here, then follow the link for the
topic you need.

For contributing and local setup see [CONTRIBUTING.md](../CONTRIBUTING.md);
for the test map see [TESTING.md](../TESTING.md). The top-level
[README.md](../README.md) is the project showcase.

## Architecture and lifecycle

| Document | Covers |
|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | Project-level architecture: layers, workspace, dependency direction, extension platform. Model-layer architecture is at `crates/universal-ai/docs/ARCHITECTURE.md` |
| [LIFECYCLE.md](LIFECYCLE.md) | agent lifecycle: Draft → Testing → Ready → Published → Paused → Archived, publish validation, control plane |
| [WEB_CONSOLE.md](WEB_CONSOLE.md) | web console: pages, REST + SSE, how the loop is proved end-to-end |
| [WEBHOOK.md](WEBHOOK.md) | webhook ingress / sink, `X-Reply-To`, event normalization |

## Runtime and extensions

| Document | Covers |
|---|---|
| [PLUGIN_SYSTEM.md](PLUGIN_SYSTEM.md) | plugin manifest, lifecycle, host boundary, permissions, sandbox limits, known gaps |
| [SKILL_SYSTEM.md](SKILL_SYSTEM.md) | skill manifest, discovery, selection, activation, permission intersection |
| [ROADMAP.md](ROADMAP.md) | production-readiness roadmap; the extension backlog links into `docs/archive/` |

## Model layer (universal-ai)

| Document | Covers |
|---|---|
| [PROVIDERS.md](PROVIDERS.md) | provider summary; crate-level detail in `crates/universal-ai/docs/PROVIDERS.md` |
| [ADDING_PROVIDER.md](ADDING_PROVIDER.md) | how to add a provider (imperative, small) |
| [ACCOUNT_MANAGEMENT.md](ACCOUNT_MANAGEMENT.md) | accounts, keys, per-key binding, isolation |
| [COST_MANAGEMENT.md](COST_MANAGEMENT.md) | cost / pricing / budget overview; crate-level reference in `crates/universal-ai/docs/` |

## Security and terminology

| Document | Covers |
|---|---|
| [SECURITY.md](SECURITY.md) | threat model, secrets, permissions, cooperative sandbox, server security, reporting |
| [GLOSSARY.md](GLOSSARY.md) | canonical terms (agent, handler, run, tool, plugin, skill, …) |

## `rtools` CLI

One file per domain. Full index and exit codes in `Tools/README.md`.

| Document | Covers |
|---|---|
| [Tools/README.md](Tools/README.md) | all `rtools` tools, exit codes, snapshot harness |
| [Tools/Tree.md](Tools/Tree.md) | `filesystem.tree` / `fs.tree` |
| [Tools/Fs.md](Tools/Fs.md) | `fs.read / list / write / patch / delete` |
| [Tools/Search.md](Tools/Search.md) | `search.text / files / symbols / references` |
| [Tools/Code.md](Tools/Code.md) | `code.diff / analyze / lint / format` |
| [Tools/Project.md](Tools/Project.md) | `project.*` |
| [Tools/Git.md](Tools/Git.md) | `git.status / diff / log / blame / branch / commit` (and `git changes`) |
| [Tools/Exec.md](Tools/Exec.md) | `exec.command / build / test / check` + `ShellPolicy` |
| [Tools/Diagnostics.md](Tools/Diagnostics.md) | `diagnostics.errors / explain / health` |

## Crate-level docs

- [`universal-ai/README.md`](universal-ai/README.md) -- index of the universal-ai model-layer docs (13 files) and crate README. Start here for model-layer detail.
- `crates/universal-ai/docs/` — model layer: `ARCHITECTURE`, `BUDGETS`,
  `CONFIGURATION`, `ERRORS`, `MIGRATIONS`, `OBSERVABILITY`, `PRICING`,
  `PROVIDERS`, `RETRY_AND_FALLBACK`, `SECURITY`, `STORAGE`, `STREAMING`,
  `TESTING`.
- `crates/rtools/tests/snapshots/README.md` — help-snapshot harness.

## Archive

Historical / one-off documents live in [`archive/`](archive/README.md).
Nothing there is current; use it for traceability only.

## Conventions

- Phase markers (`P11_`, `P12_`, …) do not appear in active filenames.
- Date-stamped filenames (`*_YYYY-MM.md`) are point-in-time snapshots.
- Cross-links between docs must resolve; broken links become a CI failure
  once `scripts/docs-lint.sh` lands (PR-A7).
- Every active `.md` in this folder is listed above; adding a file here
  means adding a row.
