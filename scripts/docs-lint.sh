#!/usr/bin/env bash
# scripts/docs-lint.sh — documentation consistency checks.
#
# Checks:
#   1. Coverage: every docs/**.md (except docs/README.md and docs/archive/*)
#      is referenced from docs/README.md or docs/tools/README.md (the
#      tools index; docs/tools/git/*.md are indexed from docs/tools/git/README.md
#      which itself must be referenced).
#   2. Names: no P\d+_*.md filenames outside docs/archive/.
#   3. Links: every relative Markdown link to a .md file resolves.
#   4. Flags: every --flag mentioned in docs/tools/*.md appears in some
#      crates/rtools/tests/snapshots/help_*.txt, or in ALLOWLIST_FLAGS.
#
# Usage:
#   scripts/docs-lint.sh             # errors are fatal; warnings are not
#   scripts/docs-lint.sh --strict    # warnings are also fatal
#   scripts/docs-lint.sh --self-test # expect failure when a fake issue is injected
#
# Exit codes: 0 = success, 1 = failure, 2 = bad usage.

set -uo pipefail

SCRIPT_PATH="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
ROOT="${DOCS_LINT_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
if [ -f "$ROOT/docs/tools/README.md" ]; then
  TOOLS_IDX="$ROOT/docs/tools/README.md"
else
  echo "tools index not found" >&2
  exit 1
fi

STRICT=0
SELF_TEST=0
for arg in "$@"; do
  case "$arg" in
    --strict) STRICT=1 ;;
    --self-test) SELF_TEST=1 ;;
    -h|--help)
      sed -n '2,19p' "$SCRIPT_PATH"
      exit 0
      ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done

cd "$ROOT" || { echo "cannot cd to $ROOT" >&2; exit 1; }

ERRORS=0
WARNINGS=0
err()  { echo "ERROR: $*" >&2; ERRORS=$((ERRORS + 1)); }
warn() { echo "WARN:  $*" >&2; WARNINGS=$((WARNINGS + 1)); }
ok()   { echo "ok:    $*"; }

# Allowlist for check #4. Every flag here is documented in docs/tools/*.md
# but intentionally absent from crates/rtools/tests/snapshots/help_*.txt —
# e.g. `rtools tree`, which shares its args with `rtools project tree` and is
# excluded from the snapshot harness (see crates/rtools/tests/snapshots/README.md).
ALLOWLIST_FLAGS='
# rtools tree flags: the tree tool shares args with `rtools project tree`
# and is intentionally excluded from the help-snapshot harness.
--depth
--summary
--follow-links
--max-nodes
--no-default-excludes
# Flags of wrapped external tools, not rtools CLI flags.
# --message-format: cargo check --message-format=json (diagnostics.errors, exec.*)
# --output-format:  ruff check --output-format=json (code.lint)
# --edition:        rustfmt --edition 2021 (code.format)
# --check:          rustfmt --check (code.format)
# --features:       cargo build --features a,b (exec.build)
--message-format
--output-format
--edition
--check
--features
# Flags of cargo commands in the built-in stages of `.github/ci.toml` (`rtools git ci`):
# --all:         cargo fmt --all -- --check (format stage)
# --all-targets: cargo check/clippy --workspace --all-targets (check, clippy stages)
# --no-deps:     cargo doc --workspace --no-deps (docs stage)
# --no-fail-fast: cargo test --workspace --no-fail-fast (test stage)
--all
--all-targets
--no-deps
--no-fail-fast
# Flags of the git CLI invoked internally (not rtools CLI flags):
# --stdin/--root/--no-renames: git diff-tree in branch discovery history
# --no-ff/--no-commit:         git merge in `rtools git merge`
# --abort:                     git merge --abort on a merge conflict
--stdin
--root
--no-renames
--no-ff
--no-commit
--abort
# Git Branch Management internals (not rtools CLI flags):
# --delete: git push <remote> --delete refs/heads/<name> (`branch delete --remote`)
# --heads:  git ls-remote --heads <remote> <name> (`branch publish`)
--delete
--heads
# Auto-added by clap; the snapshot harness only captures `--help`.
--version
'

check_coverage() {
  local missing=0 f rel
  while IFS= read -r f; do
    rel="${f#docs/}"
    case "$f" in
      docs/README.md|docs/archive/*) continue ;;
    esac
    if ! grep -qF "$rel" "$ROOT/docs/README.md" && ! grep -qF "$rel" "$TOOLS_IDX"; then
      err "docs/README.md does not mention $f (expected reference: $rel)"
      missing=$((missing + 1))
    fi
  done < <(find docs -name '*.md' -type f | sort)
  [ "$missing" -eq 0 ] && ok "coverage: all docs/*.md referenced from docs/README.md or docs/tools/README.md"
}

check_names() {
  local hits
  hits=$(find docs -name 'P[0-9]*_*.md' -not -path 'docs/archive/*' -type f)
  if [ -n "$hits" ]; then
    local f
    while IFS= read -r f; do
      err "phase-prefixed filename outside docs/archive/: $f"
    done <<< "$hits"
  else
    ok "names: no P-prefixed filenames outside docs/archive/"
  fi
}

check_links() {
  local bad=0 f dir target path
  while IFS= read -r f; do
    case "$f" in
      docs/archive/*) continue ;;
    esac
    dir=$(dirname "$f")
    while IFS= read -r target; do
      case "$target" in
        ''|'#'*) continue ;;
        http://*|https://*|mailto:*) continue ;;
      esac
      path="${target%%#*}"
      [ -z "$path" ] && continue
      if [ ! -e "$dir/$path" ]; then
        err "broken link in $f -> $target (resolved: $dir/$path)"
        bad=$((bad + 1))
      fi
    done < <(grep -oE '\]\([^)]+\.md[^)]*\)' "$f" 2>/dev/null | sed 's/^](//; s/)$//' | sort -u)
  done < <(find docs -name '*.md' -type f | sort)
  [ "$bad" -eq 0 ] && ok "links: all relative markdown links resolve"
}

check_flags() {
  local help_flags
  help_flags=$(grep -hoE -- '--[a-z][a-z0-9-]+' crates/rtools/tests/snapshots/help_*.txt 2>/dev/null | sort -u)
  if [ -z "$help_flags" ]; then
    warn "flags: no help snapshots under crates/rtools/tests/snapshots/; skipping"
    return
  fi
  local flagged=0 flag
  # Strip in-page anchor fragments (`](#heading-slug)`) before scanning for
  # flags: the trailing `-issues`/`-milestones` of a GitHub heading slug looks
  # like a `--flag` to grep.
  local stripped
  stripped=$(find docs/tools -name '*.md' -type f -exec sed -E 's/\]\(#[^)]*\)/]/g' {} + 2>/dev/null)
  while IFS= read -r flag; do
    [ -z "$flag" ] && continue
    if grep -qxF -- "$flag" <<< "$help_flags"; then
      continue
    fi
    if grep -qxF -- "$flag" <<< "$ALLOWLIST_FLAGS"; then
      continue
    fi
    warn "flags: '$flag' used in docs/tools/**/*.md but not in any help snapshot and not in ALLOWLIST_FLAGS"
    flagged=$((flagged + 1))
  done < <(grep -hoE -- '--[a-z][a-z0-9-]+' <<< "$stripped" | sort -u)
  [ "$flagged" -eq 0 ] && ok "flags: every documented flag appears in a help snapshot or allowlist"
}

run_self_test() {
  local tmp
  tmp=$(mktemp -d)
  mkdir -p "$tmp/docs"
  {
    echo '# Test docs'
    echo
    echo '[broken](does-not-exist.md)'
  } > "$tmp/docs/README.md"
  echo '# fixture' > "$tmp/docs/broken.md"
  if DOCS_LINT_ROOT="$tmp" bash "$SCRIPT_PATH" >/dev/null 2>&1; then
    echo "self-test: FAILED — injected broken link did not trigger failure" >&2
    rm -rf "$tmp"
    return 1
  fi
  rm -rf "$tmp"
  echo "self-test: ok"
  return 0
}

if [ "$SELF_TEST" -eq 1 ]; then
  run_self_test
  exit $?
fi

echo "docs-lint: root=$ROOT"
echo

check_coverage
check_names
check_links
check_flags

echo
echo "summary: errors=$ERRORS, warnings=$WARNINGS"
if [ "$ERRORS" -gt 0 ]; then
  exit 1
fi
if [ "$STRICT" -eq 1 ] && [ "$WARNINGS" -gt 0 ]; then
  exit 1
fi
exit 0
