#!/usr/bin/env bash

# ============================================================
# RTools Full CLI Auditor
# Version: 3.0.0
# Compatibility: Bash 3.2+
# Platforms: macOS / Linux
#
# Read-only CLI inspection.
# ============================================================

set -u

TOOL="${1:-rtools}"
OUTPUT="${2:-rtools_audit_$(date '+%Y%m%d_%H%M%S')}"

MAX_DEPTH=12

TOTAL=0
SUCCESS=0
FAILED=0
SKIPPED=0

ROOT="$OUTPUT"

HELP_DIR="$ROOT/help"
META_DIR="$ROOT/metadata"
LOG_DIR="$ROOT/logs"

REPORT="$ROOT/REPORT.md"
COMMANDS="$ROOT/commands.txt"
INVENTORY="$ROOT/inventory.json"

LOG="$LOG_DIR/audit.log"
ERRORS="$LOG_DIR/errors.log"
EXECUTION="$LOG_DIR/execution.log"
VISITED="$META_DIR/visited.txt"
JSON_TMP="$META_DIR/inventory.tmp"

mkdir -p "$HELP_DIR" "$META_DIR" "$LOG_DIR"

: > "$LOG"
: > "$ERRORS"
: > "$EXECUTION"
: > "$VISITED"
: > "$COMMANDS"
: > "$JSON_TMP"

# ------------------------------------------------------------
# Logging
# ------------------------------------------------------------

log() {
    printf '[%s] %s\n' "$(date '+%H:%M:%S')" "$*" \
        | tee -a "$LOG"
}

error() {
    printf '[%s] ERROR: %s\n' "$(date '+%H:%M:%S')" "$*" \
        | tee -a "$ERRORS" >&2
}

# ------------------------------------------------------------
# Binary resolution
# ------------------------------------------------------------

if [[ "$TOOL" == */* ]]; then
    if [[ ! -x "$TOOL" ]]; then
        echo "Executable not found: $TOOL"
        exit 1
    fi

    TOOL_PATH="$TOOL"
else
    TOOL_PATH="$(command -v "$TOOL" 2>/dev/null || true)"

    if [[ -z "$TOOL_PATH" ]]; then
        echo "Tool not found: $TOOL"
        exit 1
    fi
fi

log "Starting audit"
log "Binary: $TOOL_PATH"
log "Output: $ROOT"

# ------------------------------------------------------------
# JSON escaping
# ------------------------------------------------------------

json_escape() {
    printf '%s' "$1" | python3 -c '
import json
import sys
print(json.dumps(sys.stdin.read(), ensure_ascii=False)[1:-1])
' 2>/dev/null
}

# ------------------------------------------------------------
# Visited protection
# ------------------------------------------------------------

is_visited() {
    grep -Fqx -- "$1" "$VISITED" 2>/dev/null
}

# ------------------------------------------------------------
# Execute help
# ------------------------------------------------------------

run_help() {
    local command_line="$1"
    local stdout_file="$2"
    local stderr_file="$3"

    local mode="$4"
    local exit_code

    if [[ -z "$command_line" ]]; then

        if [[ "$mode" == "long" ]]; then
            "$TOOL_PATH" --help > "$stdout_file" 2> "$stderr_file"
        else
            "$TOOL_PATH" -h > "$stdout_file" 2> "$stderr_file"
        fi

    else

        # Command tokens are discovered from CLI help.
        # They are passed as separate arguments.

        set -- $command_line

        if [[ "$mode" == "long" ]]; then
            "$TOOL_PATH" "$@" --help > "$stdout_file" 2> "$stderr_file"
        else
            "$TOOL_PATH" "$@" -h > "$stdout_file" 2> "$stderr_file"
        fi
    fi

    exit_code=$?

    return "$exit_code"
}

# ------------------------------------------------------------
# Extract commands from Clap help
# ------------------------------------------------------------

extract_commands() {
    local input="$1"

    awk '
    BEGIN {
        inside = 0
    }

    /^[[:space:]]*Commands:[[:space:]]*$/ {
        inside = 1
        next
    }

    inside && /^[[:space:]]*$/ {
        exit
    }

    inside {
        # Clap command entries use exactly two leading spaces.
        # Deeper indentation belongs to descriptions or formatting.

        if ($0 !~ /^  [a-zA-Z0-9_-]+[[:space:]][[:space:]]/)
            next

        line = $0

        sub(/^  +/, "", line)

        split(line, fields, /[[:space:]]+/)

        command = fields[1]

        # Clap-generated help command is not traversed.
        if (command == "help")
            next

        if (command ~ /^[a-zA-Z0-9_-]+$/)
            print command
    }
    ' "$input" | awk '!seen[$0]++'
}

# ------------------------------------------------------------
# Extract description
# ------------------------------------------------------------

extract_description() {
    local input="$1"

    awk '
    /^Usage:/ {
        getline
        print
        exit
    }
    ' "$input"
}

# ------------------------------------------------------------
# JSON inventory
# ------------------------------------------------------------

append_json() {
    local name="$1"
    local parent="$2"
    local status="$3"
    local exit_code="$4"
    local duration="$5"
    local subcommands="$6"

    local first=1
    local sub

    [[ -s "$JSON_TMP" ]] && printf ',\n' >> "$JSON_TMP"

    {
        printf '  {\n'
        printf '    "name": "%s",\n' "$(json_escape "$name")"
        printf '    "parent": "%s",\n' "$(json_escape "$parent")"
        printf '    "status": "%s",\n' "$status"
        printf '    "exit_code": %s,\n' "$exit_code"
        printf '    "duration_ms": %s,\n' "$duration"
        printf '    "subcommands": ['

        for sub in $subcommands; do
            if [[ "$first" -eq 0 ]]; then
                printf ','
            fi

            printf '"%s"' "$(json_escape "$sub")"
            first=0
        done

        printf ']\n'
        printf '  }'
    } >> "$JSON_TMP"
}

# ------------------------------------------------------------
# Recursive discovery
# ------------------------------------------------------------

discover() {
    local depth="$1"
    local command_line="$2"
    local parent="$3"

    local safe_name
    local stdout_file
    local stderr_file
    local combined_file

    local exit_code
    local status
    local start
    local end
    local duration

    local subcommands
    local subcommand

    if (( depth > MAX_DEPTH )); then
        log "Maximum depth reached: $command_line"
        SKIPPED=$((SKIPPED + 1))
        return
    fi

    if is_visited "$command_line"; then
        log "Already visited: $command_line"
        return
    fi

    printf '%s\n' "$command_line" >> "$VISITED"

    safe_name=$(printf '%s' "${command_line:-root}" \
        | tr ' /' '__' | tr -cd '[:alnum:]_.-')

    stdout_file="$HELP_DIR/$safe_name.stdout.txt"
    stderr_file="$HELP_DIR/$safe_name.stderr.txt"
    combined_file="$HELP_DIR/$safe_name.txt"

    TOTAL=$((TOTAL + 1))

    log "Inspecting: ${command_line:-rtools}"

    start=$(date +%s)

    # First attempt: --help
    if run_help "$command_line" "$stdout_file" "$stderr_file" long; then
        exit_code=0
    else
        exit_code=$?

        # Second attempt: -h
        if run_help "$command_line" "$stdout_file" "$stderr_file" short; then
            exit_code=0
        else
            exit_code=$?
        fi
    fi

    end=$(date +%s)

    duration=$(( (end - start) * 1000 ))

    cat "$stdout_file" "$stderr_file" > "$combined_file"

    if [[ "$exit_code" -eq 0 ]] && [[ -s "$stdout_file" ]]; then
        status="success"
        SUCCESS=$((SUCCESS + 1))
    else
        status="failed"
        FAILED=$((FAILED + 1))

        error "Help failed: $command_line (exit=$exit_code)"

        {
            echo "COMMAND: $command_line"
            echo "EXIT CODE: $exit_code"
            echo "STDERR:"
            cat "$stderr_file"
            echo
        } >> "$EXECUTION"
    fi

    printf '%s %s\n' "$TOOL" "$command_line" >> "$COMMANDS"

    subcommands=""

    if [[ "$status" == "success" ]]; then
        subcommands=$(extract_commands "$stdout_file")

        {
            echo "### ${command_line:-rtools}"
            echo
            echo '```text'
            cat "$combined_file"
            echo '```'
            echo
        } >> "$REPORT"
    fi

    append_json \
        "$command_line" \
        "$parent" \
        "$status" \
        "$exit_code" \
        "$duration" \
        "$subcommands"

    # Traverse only explicitly documented commands.

    for subcommand in $subcommands; do

        if [[ -z "$command_line" ]]; then
            discover "$((depth + 1))" "$subcommand" "$command_line"
        else
            discover "$((depth + 1))" \
                "$command_line $subcommand" \
                "$command_line"
        fi

    done
}

# ------------------------------------------------------------
# Metadata
# ------------------------------------------------------------

log "Collecting binary information"

{
    echo "Path: $TOOL_PATH"
    echo
    ls -l "$TOOL_PATH" 2>&1
    file "$TOOL_PATH" 2>&1
} > "$META_DIR/binary.txt"

{
    echo "Date: $(date)"
    echo "OS: $(uname -a)"
    echo "Bash: $BASH_VERSION"
    echo "Shell: ${SHELL:-unknown}"
    echo
    sw_vers 2>/dev/null || true
    rustc --version 2>/dev/null || true
    cargo --version 2>/dev/null || true
} > "$META_DIR/system.txt"

"$TOOL_PATH" --version > "$META_DIR/version.txt" 2>&1
VERSION_EXIT=$?

VERSION=$(cat "$META_DIR/version.txt")

# ------------------------------------------------------------
# Report header
# ------------------------------------------------------------

cat > "$REPORT" <<EOF
# RTools Technical Audit

- Date: $(date)
- Binary: $TOOL_PATH
- Version: $VERSION
- Bash: $BASH_VERSION
- Maximum depth: $MAX_DEPTH

---

## Discovered CLI commands

EOF

# ------------------------------------------------------------
# Start
# ------------------------------------------------------------

discover 0 "" ""

# ------------------------------------------------------------
# Generate inventory
# ------------------------------------------------------------

{
    printf '{\n'
    printf '  "tool": "%s",\n' "$(json_escape "$TOOL")"
    printf '  "version": "%s",\n' "$(json_escape "$VERSION")"
    printf '  "total": %s,\n' "$TOTAL"
    printf '  "success": %s,\n' "$SUCCESS"
    printf '  "failed": %s,\n' "$FAILED"
    printf '  "skipped": %s,\n' "$SKIPPED"
    printf '  "commands": [\n'

    cat "$JSON_TMP"

    printf '\n  ]\n'
    printf '}\n'

} > "$INVENTORY"

# ------------------------------------------------------------
# JSON validation
# ------------------------------------------------------------

JSON_VALID=0

if command -v python3 >/dev/null 2>&1; then

    if python3 -m json.tool "$INVENTORY" >/dev/null 2>&1; then
        JSON_VALID=1
        log "JSON validation: OK"
    else
        error "JSON validation failed"
    fi

fi

# ------------------------------------------------------------
# Final report
# ------------------------------------------------------------

cat >> "$REPORT" <<EOF

---

## Audit summary

| Metric | Value |
|---|---:|
| Inspected | $TOTAL |
| Successful | $SUCCESS |
| Failed | $FAILED |
| Skipped | $SKIPPED |
| JSON valid | $JSON_VALID |

## Generated files

- REPORT.md
- inventory.json
- commands.txt
- help/
- metadata/
- logs/
EOF

log "Audit finished"
log "Total: $TOTAL"
log "Success: $SUCCESS"
log "Failed: $FAILED"
log "Skipped: $SKIPPED"

if [[ "$TOTAL" -eq 0 ]] || [[ "$SUCCESS" -eq 0 ]] || [[ "$JSON_VALID" -ne 1 ]]; then
    error "AUDIT FAILED"
    exit 1
fi

echo
echo "=========================================="
echo " RTOOLS FULL CLI AUDIT"
echo "=========================================="
echo "Total:     $TOTAL"
echo "Success:   $SUCCESS"
echo "Failed:    $FAILED"
echo "Skipped:   $SKIPPED"
echo "JSON:      $JSON_VALID"
echo
echo "Report:    $REPORT"
echo "Inventory: $INVENTORY"
echo "Commands:  $COMMANDS"
echo "Help:      $HELP_DIR"
echo