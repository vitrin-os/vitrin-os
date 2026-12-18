#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Record a golden normalization fixture's AT-SPI dump (P2.1.5, issue #327).
#
# Runs APP as the real shim's app -- spawned by the shim, so it gets exactly
# the environment the shim composes, private accessibility bus included --
# in standalone mode, then walks that bus with tests/a11y_walk.py until two
# walks SETTLE seconds apart agree, and writes the walk as OUT, headed by `#`
# lines naming the app.
#
# WHY A FRESH WALK AND NOT THE COLLECTOR'S MIRROR. A fixture pins what the
# normalizer makes of what the APP reports. The walk is that report, read by
# a client that shares no code with the collector (a11y_walk.py says how),
# in the mirror dump's own format, so it replays through the same parser.
# Recording the mirror would pin the collector's view instead, and would
# carry whatever the collector misses into the expected tree.
#
# This is how tests/golden/a11y/*.atspi were made. The .vtree beside each is
# never made here: `cargo xtask bless` makes it, from the .atspi, through the
# shim's own normalizer.
#
# Usage: shim/tests/a11y_record.sh SHIM OUT 'APP DESCRIPTION' -- APP [ARG...]
#   SETTLE (default 5) seconds two equal walks must be apart
#   LIMIT (default 120) seconds before giving up
#   WIDTH, HEIGHT (default 1024x768) the headless output
#   KEEP_LOG (unset) a path to copy the shim's log to
set -Eeuo pipefail

if [[ $# -lt 5 || "$4" != "--" ]]; then
	echo "usage: $0 SHIM OUT 'APP DESCRIPTION' -- APP [ARG...]" >&2
	exit 2
fi
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SHIM="$1"
OUT="$2"
WHAT="$3"
shift 4
SETTLE="${SETTLE:-5}"
LIMIT="${LIMIT:-120}"

RT="$(mktemp -d)"
chmod 0700 "$RT"
export XDG_RUNTIME_DIR="$RT"
cleanup() {
	[[ -n "${KEEP_LOG:-}" ]] && cp "$RT/shim.log" "$KEEP_LOG" 2>/dev/null || true
	[[ -n "${SHIM_PID:-}" ]] && kill -TERM "$SHIM_PID" 2>/dev/null || true
	wait 2>/dev/null || true
	rm -rf "$RT"
}
trap cleanup EXIT

"$SHIM" --no-upstream --socket vitrin-record \
	--width "${WIDTH:-1024}" --height "${HEIGHT:-768}" -- "$@" >"$RT/shim.log" 2>&1 &
SHIM_PID=$!

walk() {
	python3 -I -c '
import sys
sys.path.insert(0, sys.argv[1])
import a11y_walk
conn = a11y_walk.connect(sys.argv[2])
sys.stdout.buffer.write(b"".join(l + b"\n" for l in a11y_walk.walk(conn)))
' "$HERE" "unix:path=$RT/a11y-bus" 2>/dev/null
}

start=$(date +%s)
prev=""
while :; do
	if ! kill -0 "$SHIM_PID" 2>/dev/null; then
		echo "a11y-record: the shim exited before the tree settled" >&2
		tail -30 "$RT/shim.log" >&2
		exit 1
	fi
	if (( $(date +%s) - start > LIMIT )); then
		echo "a11y-record: no settled tree within ${LIMIT}s" >&2
		tail -30 "$RT/shim.log" >&2
		exit 1
	fi
	cur=""
	[[ -S "$RT/a11y-bus" ]] && cur="$(walk || true)"
	# A walk that met a node it could not finish prints `?`: not settled.
	if [[ -n "$cur" && "$cur" == "$prev" && "$cur" != *" ?"* ]]; then
		break
	fi
	prev="$cur"
	sleep "$SETTLE"
done

{
	echo "# AT-SPI dump: a golden normalization fixture (P2.1.5, issue #327)."
	echo "# app: $WHAT"
	echo "# recorded by shim/tests/a11y_record.sh: a fresh walk (a11y_walk.py) of the shim's"
	echo "# private bus, equal to the walk ${SETTLE}s before it. Format: write_dump in"
	echo "# shim/src/a11y.c. Expected tree: the .vtree beside this, made only by"
	echo "# \`cargo xtask bless\`."
	printf '%s\n' "$cur"
} >"$OUT"
echo "a11y-record: $(printf '%s\n' "$cur" | wc -l) nodes -> $OUT"
