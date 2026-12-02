#!/bin/sh
# Copyright (C) 2026 Paul Lambert
# SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
# Spoken screenshots in the headless simulator (Linux host or the zpod-br
# container): seeds listening state through the player CLI, then drives the
# UI with tools/sim/spoken.txt. Needs a spoken library: SPOKEN_LIB (default
# /tmp/spoken-simlib/spoken); the item ids below are the Librarian's.
#   sh tools/spoken-sim.sh     -> PNGs in $ZPOD_SIM (default /tmp/zpod-sim/spoken)
set -eu
cd "$(dirname "$0")/.."
cargo build -q -p zpod-spoken
. tools/sim/env.sh
export ZPOD_SIM=/tmp/zpod-sim/spoken ZPOD_DATA_DIR=/tmp/zpod-sim/spoken-data
export ZPOD_SPOKEN_ROOT=${SPOKEN_LIB:-/tmp/spoken-simlib/spoken} ZPOD_SPOKEN_MPD=off ZPOD_SPOKEN_SINK=null
S=target/debug/spoken
pkill -f 'spoken --daemon' 2>/dev/null && sleep 1 || true
rm -rf "$ZPOD_SIM" "$ZPOD_DATA_DIR"; mkdir -p "$ZPOD_SIM"
rm -rf "$ZPOD_SPOKEN_ROOT/.trash"
c() { $S cmd "$1" >/dev/null; }
play() { c "{\"op\":\"play\",\"item_id\":\"$1\",\"pos_ms\":$2}"; c '{"op":"pause"}'; }
# a few books part-way, one finished, one podcast at speed
play 77f5c234-7a62-5e6b-80ef-24c916324b93 15230000   # Altered Carbon
play dd4aa73a-c0d3-59eb-8a14-d888f73b6aa6 8100000    # Wrath of the Khans
c '{"op":"speed","speed":1.3}'
play 1a06fa9c-60b1-5e43-b636-425046faff38 41000000   # The Diamond Age
c '{"op":"finished","item_id":"00fc594d-4efd-59c7-8a6b-1e232bd2acf6","finished":true}'   # Class Clown
c '{"op":"finished","item_id":"59392ee6-ff1a-5336-b49c-c4f766770d7f","finished":true}'   # War of the Worlds
# the one that really plays (its MP3s are real in the sim library)
F=5af41fd3-2594-5a0f-b214-5ce03f3788a9
c "{\"op\":\"play\",\"item_id\":\"$F\",\"pos_ms\":2412000}"
c '{"op":"bookmark","note":"Bayta and the Mule"}'
c '{"op":"seek","pos_ms":2160000}'
c '{"op":"bookmark","note":""}'
c '{"op":"speed","speed":1.4}'
c '{"op":"sleep","mode":{"kind":"minutes","min":30}}'
c '{"op":"pause"}'
ZPOD_SIM_SCRIPT=tools/sim/spoken.txt $S
pkill -f 'spoken --daemon' 2>/dev/null || true
ls "$ZPOD_SIM"
