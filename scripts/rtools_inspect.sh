#!/usr/bin/env bash

# ============================================================
# RTools Command Inspector
# Version: 1.0.0
# Compatible: macOS Bash 3.2+, Linux
#
# Usage:
#   ./scripts/rtools_inspect.sh
#   ./scripts/rtools_inspect.sh git
#   ./scripts/rtools_inspect.sh "git branch"
#   ./scripts/rtools_inspect.sh "git issue create"
#
# Only executes help/version requests.
# ============================================================

set -u
set -f

TOOL="${RTOOLS_BIN:-rtools}"

TIMESTAMP="$(date '+%Y%m%d_%H%M%S')"
OUTPUT_DIR="rtools_inspections"

mkdir -p "$OUTPUT_DIR"

# ------------------------------------------------------------
# Resolve binary
# ------------------------------------------------------------

if [[ "$TOOL" == */* ]]; then
    TOOL_PATH="$TOOL"
else
    TOOL_PATH="$(command -v "$TOOL" 2>/dev/null || true)"
fi

if [[ -z "$TOOL_PATH" || ! -x "$TOOL_PATH" ]]; then
    echo "ERROR: rtools executable not found"
    exit 1
fi

# ------------------------------------------------------------
# Input
# ------------------------------------------------------------

if [[ $# -gt 0 ]]; then
    COMMAND_LINE="$*"
else
    echo
    echo "=========================================="
    echo " RTOOLS COMMAND INSPECTOR"
    echo "=========================================="
    echo
    echo "Enter command without 'rtools' prefix."
    echo
    echo "Examples:"
    echo "  git"
    echo "  git branch"
    echo "  git issue create"
    echo "  fs read"
    echo "  search symbols"
    echo
    printf "Command: "
    IFS= read -r COMMAND_LINE
fi

if [[ -z "$COMMAND_LINE" ]]; then
    echo "ERROR: Empty command"
    exit 1
fi

SAFE_NAME="$(printf '%s' "$COMMAND_LINE" \
    | tr ' /' '__' \
    | tr -cd '[:alnum:]_.-')"

OUTPUT_FILE="$OUTPUT_DIR/${SAFE_NAME}_${TIMESTAMP}.txt"

# ------------------------------------------------------------
# Helpers
# ------------------------------------------------------------

section() {
    {
        echo
        echo "============================================================"
        echo "$1"
        echo "============================================================"
        echo
    } >> "$OUTPUT_FILE"
}

run_command() {
    local label="$1"
    local mode="$2"
    local command_line="$3"

    local tmp_out
    local tmp_err
    local exit_code

    tmp_out="$(mktemp)"
    tmp_err="$(mktemp)"

    {
        echo
        echo "[$label]"
        echo "Command: rtools $command_line"
        echo

        # Tokens originate from interactive command input.
        # No eval is used.
        set -- $command_line

        if [[ "$mode" == "long" ]]; then
            "$TOOL_PATH" "$@" --help > "$tmp_out" 2> "$tmp_err"
        elif [[ "$mode" == "short" ]]; then
            "$TOOL_PATH" "$@" -h > "$tmp_out" 2> "$tmp_err"
        elif [[ "$mode" == "version" ]]; then
            "$TOOL_PATH" --version > "$tmp_out" 2> "$tmp_err"
        fi

        exit_code=$?

        echo "Exit code: $exit_code"
        echo
        echo "--- STDOUT ---"
        cat "$tmp_out"

        echo
        echo "--- STDERR ---"
        cat "$tmp_err"

        echo
    } >> "$OUTPUT_FILE"

    rm -f "$tmp_out" "$tmp_err"
}

# ------------------------------------------------------------
# Report header
# ------------------------------------------------------------

cat > "$OUTPUT_FILE" <<EOF
RTOOLS COMMAND INSPECTION
=========================

Date: $(date)
Binary: $TOOL_PATH
Version: $("$TOOL_PATH" --version 2>&1)
OS: $(uname -a)
Bash: $BASH_VERSION

Target command:
rtools $COMMAND_LINE

EOF

# ------------------------------------------------------------
# Root context
# ------------------------------------------------------------

section "ROOT CLI HELP"

run_command "Root help" long ""

# ------------------------------------------------------------
# Parent command context
# ------------------------------------------------------------

section "PARENT COMMAND HELP"

PARENT="$COMMAND_LINE"

case "$COMMAND_LINE" in
    *" "*)
        PARENT="${COMMAND_LINE% *}"
        run_command "Parent help" long "$PARENT"
        ;;
    *)
        echo "No parent command." >> "$OUTPUT_FILE"
        ;;
esac

# ------------------------------------------------------------
# Target command
# ------------------------------------------------------------

section "TARGET COMMAND HELP"

run_command "Target help (--help)" long "$COMMAND_LINE"

section "TARGET COMMAND SHORT HELP"

run_command "Target help (-h)" short "$COMMAND_LINE"

# ------------------------------------------------------------
# Command ancestry
# ------------------------------------------------------------

section "COMMAND ANCESTRY"

echo "rtools $COMMAND_LINE" >> "$OUTPUT_FILE"

REST="$COMMAND_LINE"

while [[ "$REST" == *" "* ]]; do
    REST="${REST% *}"
    echo "Parent: rtools $REST" >> "$OUTPUT_FILE"
done

# ------------------------------------------------------------
# Summary
# ------------------------------------------------------------

section "INSPECTION SUMMARY"

cat >> "$OUTPUT_FILE" <<EOF
Target: rtools $COMMAND_LINE

Collected:
- Root CLI help
- Parent CLI help
- Target CLI help (--help)
- Target CLI help (-h)
- Command ancestry
- Binary version
- Execution exit codes
- STDOUT / STDERR

No actual tool operations were executed.

EOF

echo
echo "=========================================="
echo " INSPECTION COMPLETED"
echo "=========================================="
echo
echo "Command: rtools $COMMAND_LINE"
echo "Report:  $OUTPUT_FILE"
echo
echo "Send the report contents for analysis:"
echo
cat "$OUTPUT_FILE"

echo
echo "=========================================="