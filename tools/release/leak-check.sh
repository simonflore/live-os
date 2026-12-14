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
allow="$(mktemp)"
trap 'rm -f "$pat" "$allow"' EXIT
grep -v -e '^#' -e '^$' "$PATTERNS_FILE" > "$pat" || true
# An empty pattern file would pass everything.
[ -s "$pat" ] || { echo "leak-check: no patterns in $PATTERNS_FILE" >&2; exit 2; }
ALLOW_FILE="$(dirname "$PATTERNS_FILE")/leak-allow"
if [ -f "$ALLOW_FILE" ]; then grep -v -e '^#' -e '^$' "$ALLOW_FILE" > "$allow" || true; fi
set -- "$@" "$(basename "$PATTERNS_FILE")" "$(basename "$ALLOW_FILE")"
ex=""
for s in "$@"; do ex="$ex --exclude=$s"; done
# The lines of file $1 with a name that must not be released, lower case, after the allowed phrases
# are taken out: a forbidden name beside an allowed phrase on the same line still counts.
left() {
    # NUL bytes out first (a binary's "lines" hold them, and macOS awk ends a record at one),
    # and bytes as bytes (LC_ALL=C), so a name inside a binary is still seen.
    grep -aiE -f "$pat" "$1" | tr -d '\000' | LC_ALL=C awk -v allowf="$allow" -v patf="$pat" '
        BEGIN {
            while ((getline l < allowf) > 0) a[++na] = tolower(l)
            while ((getline l < patf) > 0) p[++np] = tolower(l)
        }
        {
            s = tolower($0)
            for (i = 1; i <= na; i++) gsub(a[i], "", s)
            for (i = 1; i <= np; i++) if (s ~ p[i]) { print s; next }
        }'
}
# shellcheck disable=SC2086
hits="$(grep -rlaiE -f "$pat" "$DIR" --exclude-dir=.git --exclude-dir=target $ex | while IFS= read -r f; do
    if [ -n "$(left "$f")" ]; then echo "$f"; fi
done || true)"
if [ -n "$hits" ]; then
    echo "leak-check: names that must not be released, in:" >&2
    echo "$hits" | while IFS= read -r f; do
        printf '  %s: %s\n' "$f" "$(left "$f" | grep -oaiE -f "$pat" | sort -u | tr '\n' ' ')" >&2
    done
    exit 1
fi
echo "leak-check: $DIR is clean"
