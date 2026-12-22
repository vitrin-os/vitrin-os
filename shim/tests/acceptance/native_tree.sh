#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# P2.5.2 COMPONENT proof: the shim serves vitrin-semantic-v1 and relays an
# app's own tree upstream as push_tree, one per commit whose tree changed.
#
# THIS IS A COMPONENT TEST, NOT MILESTONE ACCEPTANCE. It drives the real shim
# against `tests/mock_core.c`, a hand-written stand-in for the trusted core
# (that file's own header, and CLAUDE.md's definition-of-done rule). It proves
# what the SHIM sends; what `vitrind` does with a native tree is P2.5.3's, and
# E2.5's gate is P2.5.5's real-app test, not this.
#
# The client (tests/semantic_client.c) prints the FNV-1a digest of every tree
# it sets; the mock core traces the same digest of every push_tree it reads
# (`EV push_tree ... digest=`), and the shim's ledger records it for every
# tree it relays (`semantic-tree: ... digest=`). Three accounts of the same
# bytes, so "the core read exactly what the app wrote" is a string comparison.
#
#   (A) THE SEQUENCE. One toplevel, seven commits: a tree with the buffer that
#       maps the window, the same tree again, a new tree with a buffer, a
#       tree-only commit, a buffer-only commit, a 65536-node chain tree, and
#       the object's destroy. The push_trees the core sees must be exactly the
#       client's `push=yes` steps, in order -- one per changed tree, none for
#       an unchanged one or a commit with no set_tree -- and each must sit
#       where push_tree's IDL puts it: after that frame's attach and damage,
#       immediately before its commit, and a tree committed with a buffer in
#       a frame that attaches one. The destroy's push is the empty tree.
#
#   (B) THE REFUSALS. Twenty-seven malformed requests, each on a connection
#       of its own whose surface is the front toplevel's, each answered with
#       the protocol error page 15 names (`BAD ... result=ok`), and none of
#       them reaching the core. Then one more connection sets a good tree and
#       destroys it: the core sees exactly those two push_trees, and the shim
#       never closed its link (`EV shim_eof`) -- it outlived every refusal.
#
# THE CLIENT CONTRACT, for P2.5.6, whose spec-only client must pass this test
# unchanged (CLIENT=path/to/it): `--sequence --out FILE` runs the seven steps
# above and writes one `STEP n name=NAME digest=HEX16 push=yes|no` line per
# step and a final `SUMMARY status=done steps=7`; `--bad --out FILE` writes
# `BAD name=NAME want=IFACE:CODE got=IFACE:CODE result=ok|wrong` per case,
# `GOOD digest=HEX16`, `EMPTY digest=HEX16` and `SUMMARY status=done`. HEX16 is
# FNV-1a 64 of the payload, lower-case, zero-padded. Exit 0 only if it says
# `status=done`.
#
# Requires: vitrin-shim, mock-core, semantic-client (all built by
# `meson compile -C build`). Headless, pixman, no GPU, no Rust.
#
# Usage:
#   BUILD_DIR=./build bash shim/tests/acceptance/native_tree.sh
set -Eeuo pipefail

BUILD_DIR="${BUILD_DIR:-./build}"
SHIM_BIN="${SHIM_BIN:-$BUILD_DIR/vitrin-shim}"
MOCK_CORE="${MOCK_CORE:-$BUILD_DIR/mock-core}"
CLIENT="${CLIENT:-$BUILD_DIR/semantic-client}"

VIEW_W="${VIEW_W:-400}"
VIEW_H="${VIEW_H:-300}"
# A BACKSTOP, not the pace: each run is ended by the script once its client
# exits (designation_relay.sh's pattern), so this bounds only a run that hangs.
RUN_MS="${RUN_MS:-60000}"

for bin in "$SHIM_BIN" "$MOCK_CORE" "$CLIENT"; do
	[[ -x "$bin" ]] || { echo "FAIL: missing $bin (run: meson compile -C $BUILD_DIR)" >&2; exit 1; }
done

export WLR_BACKENDS=headless
export WLR_RENDERER=pixman
export WLR_RENDERER_ALLOW_SOFTWARE=1
export WLR_LIBINPUT_NO_DEVICES=1

RUNTIME_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vitrin-native-tree.XXXXXX")"
chmod 700 "$RUNTIME_DIR"
export XDG_RUNTIME_DIR="$RUNTIME_DIR"
unset WAYLAND_DISPLAY DISPLAY

# By pid, never by name: meson runs acceptance scripts in parallel, and each
# has its own mock core (idle_inhibit.sh's note).
cleanup() {
	local rc=$?
	[[ -n "${CORE_PID:-}" ]] && kill "$CORE_PID" 2>/dev/null || true
	if (( rc != 0 )) && [[ -n "${KEEP_LOGS:-}" ]]; then
		echo "logs kept in $RUNTIME_DIR" >&2
	else
		rm -rf "$RUNTIME_DIR"
	fi
	exit "$rc"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "OK: $*"; }

dump() {
	echo "--- app log"; cat "$APP_LOG" 2>/dev/null || true
	echo "--- core log (EV, FAIL)"; grep -E '^(EV|FAIL)' "$CORE_LOG" 2>/dev/null | tail -60 || true
	echo "--- ledger (semantic)"; grep '^semantic-' "$LEDGER" 2>/dev/null || true
	echo "--- shim log (tail)"; tail -30 "$SHIM_LOG" 2>/dev/null || true
}

# $1 = tag, rest = client argv. Starts the mock core (which spawns the shim as
# the real core does), runs the client against the shim to its end, then ends
# the run the way designation_relay.sh does: SIGTERM to the core, whose link
# closing makes the shim tear down and write its ledger's summary.
run_scenario() {
	TAG="$1"; shift
	local socket="vitrin-$TAG-$$"
	CORE_LOG="$RUNTIME_DIR/$TAG.core.log"
	SHIM_LOG="$RUNTIME_DIR/$TAG.shim.log"
	APP_LOG="$RUNTIME_DIR/$TAG.app.log"
	LEDGER="$RUNTIME_DIR/$TAG.ledger"

	"$MOCK_CORE" --size "${VIEW_W}x${VIEW_H}" --run-ms "$RUN_MS" \
		-- "$SHIM_BIN" --socket "$socket" --globals-log "$LEDGER" \
		>"$CORE_LOG" 2>"$SHIM_LOG" &
	CORE_PID=$!

	local sock="$XDG_RUNTIME_DIR/$socket"
	local deadline=$(( $(date +%s) + 10 ))
	until [[ -S "$sock" ]]; do
		kill -0 "$CORE_PID" 2>/dev/null || fail "[$TAG] the shim never bound a socket:
$(dump)"
		(( $(date +%s) >= deadline )) && fail "[$TAG] timeout waiting for $sock"
		sleep 0.1
	done

	local rc=0
	WAYLAND_DISPLAY="$socket" timeout 60 "$CLIENT" "$@" --out "$APP_LOG" \
		>/dev/null 2>"$RUNTIME_DIR/$TAG.client.err" || rc=$?
	# One more frame period for the last upstream commit to be traced.
	sleep 0.3
	grep -q '^EV shim_eof' "$CORE_LOG" && fail "[$TAG] the shim's link to the core closed \
during the run -- the shim died:
$(dump)"
	kill -TERM "$CORE_PID" 2>/dev/null || true
	wait "$CORE_PID" || true
	CORE_PID=""
	(( rc == 0 )) || fail "[$TAG] the client exited $rc:
$(cat "$RUNTIME_DIR/$TAG.client.err")
$(dump)"
	if grep -q '^FAIL' "$CORE_LOG"; then
		fail "[$TAG] the mock core reported wire violations:
$(grep '^FAIL' "$CORE_LOG")"
	fi
	grep -q '^semantic-summary: ' "$LEDGER" || fail "[$TAG] the shim wrote no semantic-summary:
$(dump)"
}

field() { sed -n 's/.*[[:space:]]'"$2"'=\([^[:space:]]*\).*/\1/p' <<<"$1"; }
pushed_digests() { grep '^EV push_tree ' "$CORE_LOG" | sed 's/.*digest=\([0-9a-f]*\).*/\1/'; }
summary() { grep '^semantic-summary: ' "$LEDGER"; }

# The tokens of each upstream frame around its push_tree: for every push_tree,
# what came before it since the previous commit (A attach, D damage), and
# whether the very next of these events is that frame's commit.
push_frames() {
	grep -E '^EV (attach|damage|push_tree|commit) ' "$CORE_LOG" | awk '
		/^EV attach/    { since = since "A"; if (open) bad = 1; next }
		/^EV damage/    { since = since "D"; if (open) bad = 1; next }
		/^EV push_tree/ { if (open) bad = 1; open = 1; before = since; next }
		/^EV commit/    { if (open) { print (before == "" ? "-" : before), (bad ? "misordered" : "ok") }
		                  open = 0; bad = 0; since = ""; next }
		END             { if (open) print (before == "" ? "-" : before), "no_commit" }'
}

echo "== (A) seven commits: one push_tree per changed tree, in the frame's order =="
run_scenario sequence --sequence
grep -q '^SUMMARY status=done steps=7' "$APP_LOG" || fail "the client did not finish:
$(dump)"
grep -q '^WARN' "$APP_LOG" && echo "note: $(grep '^WARN' "$APP_LOG" | head -3)"

mapfile -t want < <(grep '^STEP .* push=yes' "$APP_LOG" | sed 's/.*digest=\([0-9a-f]*\).*/\1/')
mapfile -t got < <(pushed_digests)
(( ${#want[@]} == 5 )) || fail "the client's sequence names ${#want[@]} pushes, not 5"
[[ "${got[*]}" == "${want[*]}" ]] || fail "the core read these trees:
  ${got[*]:-(none)}
the client's changed trees were:
  ${want[*]}
$(dump)"
ok "the core read exactly the five changed trees, in order: t0, t1, t2, deep, the empty tree"

deep_nodes="$(grep '^EV push_tree ' "$CORE_LOG" | sed -n 4p)"
[[ "$(field "$deep_nodes" nodes)" == 65536 ]] || fail "the deep tree reached the core as: $deep_nodes"
[[ "$(field "$(grep '^EV push_tree ' "$CORE_LOG" | sed -n 5p)" size)" == 16 ]] \
	|| fail "the destroy's push_tree is not the 16-byte empty tree"
ok "a 65536-deep chain was checked and relayed whole, and the destroy relayed the empty tree"

# P2.5.5: the producer travels beside each tree, never inside it. The mock
# core traces the set_tree_source it saw before each push_tree (source=...),
# and a relayed app's tree is named native, every time.
mapfile -t sources < <(grep '^EV push_tree ' "$CORE_LOG" | sed 's/.* source=\([a-z]*\) .*/\1/' | sort -u)
[[ "${sources[*]:-}" == native ]] || fail "the pushes were named '${sources[*]:-}', not native:
$(grep -E '^EV (set_tree_source|push_tree) ' "$CORE_LOG")"
ok "set_tree_source named every push native, right before it"

# GHSA-mfwp-6fhv-hw52: an app that sets its own tree sets it with the commit it
# describes, so every commit that carried one is marked described. The destroy's
# empty tree is the shim's word that there is none, and covers nothing.
unmarked="$(awk '/^EV push_tree /{t=!/ size=16 /} /^EV commit /{if (t && !/ described=1$/) print; t=0}' "$CORE_LOG")"
[[ -z "$unmarked" ]] || fail "commits with a native tree and no mark_described: $unmarked"
ok "every commit that carried a native tree was marked described"

# t0 and t1 were committed with a buffer, so their trees must ride a frame
# that attaches one. t2, deep and the destroy were not: their frame may be a
# tree-only commit or a re-presentation of unchanged pixels -- which of the two
# is the output path's business (output.c draws whenever its scene does) and
# not this protocol's. What the IDL fixes, for all five, is the order: the
# frame's attach and damage, then push_tree, then that frame's commit.
mapfile -t frames < <(push_frames)
expect_frames=("^AD+ ok$" "^AD+ ok$" "^(-|AD+) ok$" "^(-|AD+) ok$" "^(-|AD+) ok$")
for i in "${!expect_frames[@]}"; do
	[[ "${frames[$i]:-}" =~ ${expect_frames[$i]} ]] || fail "push_tree $i sat in its frame as \
'${frames[$i]:-missing}', expected ${expect_frames[$i]} (A attach, D damage, - none; then \
whether its commit came next):
$(grep -E '^EV (attach|damage|push_tree|commit) ' "$CORE_LOG")"
done
(( ${#frames[@]} == 5 )) || fail "expected 5 push frames, saw ${#frames[@]}"
ok "every push_tree sat after its frame's attach and damage and right before its commit; t0 \
and t1 rode their buffer's frame"

s="$(summary)"
[[ "$(field "$s" relayed)" == 5 ]] || fail "the ledger counts $(field "$s" relayed) relays, not 5: $s"
[[ "$(field "$s" refused)" == 0 && "$(field "$s" failed)" == 0 ]] || fail "unexpected refusals: $s"
(( $(field "$s" held) >= 1 )) || fail "the map's tree was not first held (wlroots' order): $s"
(( $(field "$s" unchanged) >= 1 )) || fail "the repeated tree was not recorded unchanged: $s"
mapfile -t ledgered < <(grep '^semantic-tree: .*outcome=relayed' "$LEDGER" \
	| sed 's/.*digest=\([0-9a-f]*\).*/\1/')
[[ "${ledgered[*]}" == "${want[*]}" ]] || fail "the ledger's relays disagree with the core:
  ${ledgered[*]}"
ok "the ledger agrees: $s"

echo "== (B) twenty-seven malformed requests: each refused on the app, none upstream =="
run_scenario bad --bad
grep -q '^SUMMARY status=done' "$APP_LOG" || fail "the refusals were not as page 15 names them:
$(grep -E '^(BAD .*result=wrong|SUMMARY|FAIL)' "$APP_LOG")
$(dump)"
n_bad="$(grep -c '^BAD .*result=ok' "$APP_LOG")"
(( n_bad == 27 )) || fail "expected 27 refused cases, saw $n_bad"
ok "all $n_bad refused with the protocol error page 15 names"

good="$(field "$(grep '^GOOD ' "$APP_LOG")" digest)"
empty="$(field "$(grep '^EMPTY ' "$APP_LOG")" digest)"
mapfile -t got < <(pushed_digests)
[[ "${got[*]}" == "$good $empty" ]] || fail "after the refusals the core read:
  ${got[*]:-(none)}
expected only the good tree and the empty tree:
  $good $empty
$(dump)"
ok "no refused tree reached the core; the shim then relayed a good tree and its destroy"

s="$(summary)"
n_surface="$(grep -c '^BAD .*want=vitrin_semantic_surface_v1:' "$APP_LOG")"
[[ "$(field "$s" refused)" == "$n_surface" ]] || fail "the ledger counts $(field "$s" refused) \
refusals, the client $n_surface set_tree errors: $s"
[[ "$(field "$s" relayed)" == 2 ]] || fail "expected 2 relays in (B): $s"
ok "the ledger agrees: $s"

echo "PASS: shim/tests/acceptance/native_tree.sh (COMPONENT test against mock_core.c)"
