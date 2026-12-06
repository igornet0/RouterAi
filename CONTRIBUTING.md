# Contributing to RouterAi

RouterAi is a Rust workspace (`universal-ai`, `routerai-*`, `rtools`) plus a
Vite/React console under `web/`. This document covers local setup, the change
protocol, and what a good PR looks like.

## Prerequisites

- Rust **1.88** minimum (see `rust-version` in `Cargo.toml`); CI runs the
  pinned **1.98.0** toolchain as "known good". Latest stable is expected to
  work but is not gated.
- Node **22** for `web/` (only needed to build the console).
- No network access is required for tests — providers are mocked in-process.

## Setup

```bash
git clone <repo> && cd RouterAi
cargo test --workspace
cargo run -p routerai-cli -- doctor
```

Console (optional; pulled into the server binary at compile time):

```bash
cd web && npm ci && npm run build   # refresh web/dist
cd web && npm run dev               # hot-reload at :5173
```

## Before you push

Run the same gates CI runs:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

The MSRV job runs the same commands on Rust 1.88; if your change bumps
`Cargo.lock` to a dep that requires a newer toolchain, the MSRV job will
fail — check `cargo tree` before updating.

Web changes: `cd web && npm ci && npm run build` and make sure the resulting
`web/dist` is committed (the server binary embeds it).

## Change protocol

1. **Open an issue first** for anything non-trivial — the architecture is
   deliberate (see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) after PR-A4).
2. **One PR = one concern.** A rename and a content change should be two PRs.
3. **Docs follow code.** If you change a CLI flag, help text, error code, or
   public API, update the matching `.md` in the same PR:
   - `docs/` — project-level docs (index: [docs/README.md](docs/README.md))
   - `crates/universal-ai/docs/` — model layer
   - `docs/Tools/` — `rtools` CLI. Help snapshots
     (`crates/rtools/tests/snapshots/`) must be regenerated with
     `RTOOLS_UPDATE_SNAPSHOTS=1 cargo test -p rtools --test cli_dispatcher`.
4. **No `unwrap` / `panic!` in non-test code.** Return a typed error.
5. **No new dependency** without a justification in the PR body — some
   crates (MSRV) cannot move without breaking the `msrv` CI job.
6. **No secrets.** Keys never appear in code, tests, docs, or PR descriptions.

## Commit and PR style

- Imperative subject line (`Add X`, `Fix Y`), ≤ 72 chars.
- PR description: what, why, how to test, and a link to any audit / finding.
- CI must be green: `fmt`, `clippy`, `test` on Linux + macOS, MSRV, web build.
- Small PRs get merged faster; large PRs need a reviewer's plan approval first.

## Where docs live

| Path | Contains |
|---|---|
| `README.md` | top-level showcase, quick start |
| `docs/` | project-level docs; index at `docs/README.md` |
| `docs/Tools/` | `rtools` CLI reference (one file per domain) |
| `crates/universal-ai/docs/` | model layer (pricing, budgets, providers, …) |
| `docs/archive/` | historical docs (point-in-time; do not edit) |

## Reporting security issues

Do **not** open a public issue. See [docs/SECURITY.md](docs/SECURITY.md).

## License

Contributions are accepted under MIT OR Apache-2.0 (see `LICENSE`).
