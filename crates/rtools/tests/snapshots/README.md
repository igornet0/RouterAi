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

- `fs`: `read`, `list`, `write`, `patch`, `delete`, `search` (deprecated alias for `search text`)
- `search`: `text`, `files`, `symbols`, `references`
- `code`: `diff`, `analyze`, `lint`, `format`
- `exec`: `command`, `build`, `test`, `check`
- `git`: `status`, `diff`, `log`, `blame`, `branch` (`list`, `view`, `config`, `validate`, `diff`, `sync`, `restore`, `backups`, `create`, `checkout`, `rename`, `delete`, `track`, `publish`), `changes`, `commit` (+ group snapshot `help_git.txt`)
- `git issue`: `list`, `view`, `create`, `edit`, `close`, `reopen`, `search`, `comment`, `comments`, `label`, `unlabel`, `assign`, `unassign`, `labels` (+ group snapshot `help_git_issue.txt`)
- `git milestone`: `list`, `view`, `create`, `edit`, `delete` (+ group snapshot `help_git_milestone.txt`)
- `git label`: `list`, `view`, `create`, `edit`, `delete` (+ group snapshot `help_git_label.txt`)
- `git github`: `check` (+ group snapshot `help_git_github.txt`)
- `git repo`: `info`, `url` (+ group snapshot `help_git_repo.txt`)
- `git pr`: `list`, `view`, `diff`, `commits`, `files`, `create`, `edit`, `close`, `reopen`, `ready`, `draft`, `reviews`, `review`, `checks`, `status`, `merge` (+ group snapshot `help_git_pr.txt`)
- `git actions`: `workflows`, `list` (alias for `workflows`), `workflow` (`list`, `view`, `enable`, `disable`), `runs`, `run` (`view`, `rerun`, `rerun-failed`, `cancel`, `delete`, `trigger`), `jobs`, `job` (`view`, `logs`), `secrets` (`list`, `set`, `delete`), `variables` (`list`, `set`, `delete`), `diagnose` (+ group snapshot `help_git_actions.txt`)
- `git tag`: `list`, `view`, `create`, `delete` (+ group snapshot `help_git_tag.txt`)
- `git release`: `list`, `latest`, `view`, `create`, `edit`, `delete`, `assets`, `upload`, `download`, `asset` (`delete`), `notes` (`generate`), `validate` (+ group snapshots `help_git_release.txt`, `help_git_release_asset.txt`, `help_git_release_notes.txt`)
- `project`: `scan`, `stats`, `anomalies`, `detect`, `structure`, `dependencies`, `symbols`
- `diagnostics`: `errors`, `explain`, `health`

`tree` and `project tree` are intentionally excluded — they share the same
`TreeArgs` struct, so a single snapshot of one covers both.
