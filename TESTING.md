# Testing

RouterAi ships tests at every layer: Rust unit + integration tests, doctests,
CLI help snapshots for `rtools`, and the web console build as its own gate.
This document is the top-level map; per-crate detail lives under
`crates/universal-ai/docs/TESTING.md` and `docs/Tools/README.md`.

## Commands you will use

```bash
cargo test --workspace                        # everything (recommended)
cargo test --workspace --locked               # same, against Cargo.lock (CI)
cargo test -p universal-ai --all-features     # model layer only
cargo test -p routerai                        # runtime + integration
cargo test -p rtools                          # CLI + snapshots
cargo test -p routerai --test extensions      # plugin/skill e2e
cargo test -p universal-ai --doc              # README doctests
cargo bench -p universal-ai --bench overhead  # release-mode benchmarks
```

No test needs network access or a real API key: providers are mocked
in-process, storage is SQLite on a temp file or `MemoryStorage`, and the
server tests use `wiremock` or an in-process scripted client.

## Layers

| Layer | Where | What it proves |
|---|---|---|
| Unit tests | `crates/*/src/**` `#[cfg(test)]` | module contracts |
| Integration | `crates/*/tests/*.rs` | cross-module behaviour (see below) |
| Doctests | `crates/*/src/lib.rs`, README examples | public API examples compile and run |
| Snapshot tests | `crates/rtools/tests/snapshots/*.txt` | `rtools <sub> --help` byte-exact |
| Web build | `web/` (`npm run build`) | TypeScript + Vite build passes |

## Notable suites

- **`crates/universal-ai/tests/financial_invariants.rs`** — every scenario
  (success, retry, timeout, fallback, malformed, cancel, dropped, streams)
  asserts the ledger invariants: one row per dispatched call, no free money,
  no double charge.
- **`crates/universal-ai/tests/crash_recovery.rs`** — real `SIGKILL` at
  reserve, before settle, after settle; schema migrations.
- **`crates/universal-ai/tests/shared_budget.rs`** — one budget per SQLite
  database, across clients and processes.
- **`crates/routerai/tests/extensions.rs`** — plugin tool discovered, invoked,
  hidden after `stop`, restored after `start`; skill discovery → selection →
  activation → runtime trace.
- **`crates/rtools/tests/cli_dispatcher.rs`** — every help text is a snapshot;
  intentional changes regenerate with `RTOOLS_UPDATE_SNAPSHOTS=1`.

See [crates/universal-ai/docs/TESTING.md](crates/universal-ai/docs/TESTING.md)
for the full model-layer matrix and [docs/Tools/README.md](docs/Tools/README.md)
for the `rtools` snapshot harness.

## CI matrix

| Job | Toolchain | What |
|---|---|---|
| `fmt` | pinned 1.98 | `cargo fmt --check` |
| `clippy` | pinned 1.98 | `-D warnings`, all targets |
| `test` | pinned 1.98 | Linux + macOS |
| `msrv` | 1.88 | `cargo test --locked` on Linux |
| `web` | Node 22 | `npm ci && npm run build` |

CI runs every cargo command with `--locked`. A dependency update that raises
the effective MSRV fails the `msrv` job — this is intentional.

## Adding a test

- Prefer an integration test in `crates/<crate>/tests/` over a unit test for
  anything that crosses a module or crate boundary.
- For a new CLI flag in `rtools`: regenerate the help snapshot (see above) and
  commit the `.txt` diff alongside the code.
- For a new error variant in `universal-ai`: add a case to
  `financial_invariants.rs` if it affects money.
