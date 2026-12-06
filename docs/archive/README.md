# Archive

Historical, one-off, and superseded documents. Nothing in this folder is
current documentation; it is kept for traceability — what was decided, what
was shipped, what an audit found at a point in time.

## Files

| File | Date | What it is |
|---|---|---|
| `EXTENSIONS_AUDIT_2026-11.md` | 2026-11-14 | Audit of the plugin/skill extension platform: starting point, findings (P0–P3), implemented vs designed, remaining backlog |
| `ROUTERAI_TZ_2026.md` | 2026 | Technical spec for the RouterAi agent runtime v1, Phases A–E (all shipped) |
| `ARCHITECTURE_universal-ai_2026.md` | 2026-12-05 | Former `docs/ARCHITECTURE.md`: universal-ai model-layer architecture as of Phase 1. Superseded by `crates/universal-ai/docs/ARCHITECTURE.md`; the current project-level architecture is `docs/ARCHITECTURE.md` |
| `AUDIT_2026-12-05.md` | 2026-12-06 | Documentation audit that drove PR-A1..A7 of the docs cleanup plan. All findings applied; the plan is closed. Live index is `docs/README.md` |

## Conventions

- Filenames carry a date (`YYYY-MM` or `YYYY-MM-DD`) — they are point-in-time
  snapshots, not evolving documents.
- Phase prefixes (`P11_`, `P12_`, `P13_`, …) are not used for new files; phase
  markers belong in git history, not in active filenames.
- Active docs link into this folder only with a note that the target is
  historical; the current file should be preferred.
