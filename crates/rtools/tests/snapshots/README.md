# Help snapshots

Each file in this directory is a byte-exact snapshot of `rtools <sub> --help`
for one leaf subcommand. Paths follow the pattern `help_<domain>_<sub>.txt`
(e.g. `help_fs_read.txt`).

## Behavior

- **Missing file** → the test bootstraps the snapshot from the current output
  and passes. This makes the very first `cargo test` green without a manual
  pre-step.
- **File present, matches** → pass.
- **File present, differs** → fail with a diff, the snapshot path, and the
  exact regeneration command.

## Regenerating

After an intentional help-text change:

```sh
RTOOLS_UPDATE_SNAPSHOTS=1 cargo test -p rtools --test cli_dispatcher
```

This overwrites every snapshot in place. Commit the resulting `*.txt`
changes together with the code change that caused them.

## Determinism

The harness pins `COLUMNS=100` when invoking `rtools --help`, so line
wrapping is stable across terminals and CI environments. Piped stdout
suppresses ANSI coloring by default.

## Coverage

One snapshot per leaf subcommand:

- `fs`: `read`, `list`, `write`, `patch`, `delete`
- `search`: `text`, `files`, `symbols`, `references`
- `code`: `diff`, `analyze`, `lint`, `format`
- `exec`: `command`, `build`, `test`, `check`
- `git`: `status`, `diff`, `log`, `blame`, `branch`, `changes`, `commit`
- `project`: `scan`, `stats`, `anomalies`, `detect`, `structure`, `dependencies`
- `diagnostics`: `errors`, `explain`, `health`

`tree` and `project tree` are intentionally excluded — they share the same
`TreeArgs` struct, so a single snapshot of one covers both.
