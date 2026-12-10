#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Fails when a file under DIR matches a line of the pattern file (extended regex, case-insensitive):
# names that must not reach a release. Binaries are searched too (grep -a). Extra arguments are file
# names (not paths) to skip. The pattern file is private (tools/release/leak-patterns, not exported:
# it would name what it hides); LIVEOS_LEAK_PATTERNS points elsewhere. Lines matching the allow file
# beside it (leak-allow, if there is one) do not count.
# usage: tools/release/leak-check.sh DIR [SKIP...]
set -eu
DIR="${1:?usage: leak-check.sh DIR [SKIP...]}"
shift
PATTERNS_FILE="${LIVEOS_LEAK_PATTERNS:-$(dirname "$0")/leak-patterns}"
[ -f "$PATTERNS_FILE" ] || { echo "leak-check: no pattern file $PATTERNS_FILE" >&2; exit 2; }
pat="$(mktemp)"
trap 'rm -f "$pat"' EXIT
grep -v -e '^#' -e '^$' "$PATTERNS_FILE" > "$pat"
ALLOW_FILE="$(dirname "$PATTERNS_FILE")/leak-allow"
allow="$(mktemp)"
trap 'rm -f "$pat" "$allow"' EXIT
if [ -f "$ALLOW_FILE" ]; then grep -v -e '^#' -e '^$' "$ALLOW_FILE" > "$allow"; fi
[ -s "$allow" ] || echo '^$^' > "$allow"
set -- "$@" "$(basename "$PATTERNS_FILE")" "$(basename "$ALLOW_FILE")"
ex=""
for s in "$@"; do ex="$ex --exclude=$s"; done
# shellcheck disable=SC2086
# Files with a matching line that the allow file does not cover.
hits="$(grep -rlaiE -f "$pat" "$DIR" --exclude-dir=.git --exclude-dir=target $ex | while IFS= read -r f; do
    if grep -aiE -f "$pat" "$f" | grep -qviE -f "$allow"; then echo "$f"; fi
done || true)"
if [ -n "$hits" ]; then
    echo "leak-check: names that must not be released, in:" >&2
    echo "$hits" | while IFS= read -r f; do
        printf '  %s: %s\n' "$f" "$(grep -aiE -f "$pat" "$f" | grep -viE -f "$allow" | grep -oaiE -f "$pat" | sort -u | tr '\n' ' ')" >&2
    done
    exit 1
fi
echo "leak-check: $DIR is clean"
