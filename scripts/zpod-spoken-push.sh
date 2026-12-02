#!/bin/sh
# Copyright (C) 2026 Paul Lambert
# SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
# Copy spoken-word items (Librarian item folders) to the ZPOD's
# /data/media/spoken, the library of the Spoken app (docs/SPOKEN-AUDIO-PLAN.md).
# The fallback from the Mac mini; T-Base does the same from the SSD.
#
#   scripts/zpod-spoken-push.sh [options] <item folder>...
#     -n, --dry-run   show the plan only; write nothing anywhere
#     -H host  -u user    ZPOD (default 10.12.194.1 over USB, else zpod.local; $ZPOD_USER or root)
#
# An item folder is <Creator>/<Title (year)>/ with item.yaml (or just audio);
# it lands as /data/media/spoken/<Creator>/<Title (year)>/. Copies go to a
# hidden staging folder first and appear only after every file matched its
# sha256 (from files.tsv when the Librarian wrote one), so the player never
# sees half an item. Sources are never modified; nothing on the ZPOD is
# deleted or overwritten (an item already there: "same" when files.tsv
# matches, else "CONFLICT", skipped). Original files are copied as they are
# (original profile), so the copy can count toward redundancy in the
# Librarian's copy register (copies/copies.jsonl); this script does not
# write the register (T-Base records copies) but prints the line to record.
# SSH keys only (BatchMode).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
case "${1:-}" in -h|--help|"") sed -n '2,23p' "$0"; [ -n "${1:-}" ] && exit 0 || exit 2 ;; esac
exec python3 "$here/zpod_spoken_push.py" "$@"
