#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
#
# The shim's private accessibility bus (P2.1.3, issue #325), from the app's
# side. The acceptance criterion, verbatim from docs/plan/02-phase-2-semantic-
# epochs.md's P2.1.3 row: "the shim starts, the private bus socket exists at
# mode 0700 inside the shim's runtime dir, and a probe execed with the app's
# exact composed environment reaches that bus and only that bus."
#
# "EXECED WITH THE APP'S EXACT COMPOSED ENVIRONMENT" is taken literally: the
# probe (tests/a11y_bus_probe.c) IS the shim's app, spawned through the shim's
# own vitrin_spawn_app, so it reads the environment the shim composed rather
# than one this script reconstructs. Its header lists the twenty checks.
#
# "AND ONLY THAT BUS" needs something else to be reachable, or it is vacuous.
# So the script first starts a DECOY "host session bus" and puts its address
# into the SHIM's environment three ways -- DBUS_SESSION_BUS_ADDRESS,
# AT_SPI_BUS_ADDRESS and DBUS_STARTER_ADDRESS, the variables a host session
# hands every process it starts -- and the probe asserts that none of them
# reaches the app and that the bus it does reach is not the decoy. That is the
# component-level claim: the composed environment names one bus. The realm-
# level claim -- that no OTHER route from inside a realm reaches the host's
# accessibility bus (the well-known path, the abstract namespace, activation)
# -- is P2.1.10's adversarial gate against the shipped binaries, not this.
#
# THREE ARMS:
#   A. the probe as the app: twenty `ok` lines, no `FAIL`, and the daemon gone
#      once the shim exits;
#   B. a second shim in the SAME runtime dir comes up over the stale socket
#      node the first one left (teardown never unlinks, a11y_bus.h says why);
#   C. a planted non-socket at the name makes the shim refuse to start, naming
#      the reason -- it removes only a stale socket, never something it did
#      not create.
#
# Usage: bash shim/tests/acceptance/a11y_private_bus.sh [SHIM_BIN] [PROBE_BIN]
set -Eeuo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SHIM_DIR="$(cd "$HERE/../.." && pwd)"
BUILD_DIR="${BUILD_DIR:-$SHIM_DIR/build}"
SHIM_BIN="${1:-${SHIM_BIN:-$BUILD_DIR/vitrin-shim}}"
PROBE_BIN="${2:-${PROBE_BIN:-$BUILD_DIR/a11y-bus-probe}}"
DBUS_DAEMON="${DBUS_DAEMON:-/usr/bin/dbus-daemon}"

[[ -x "$SHIM_BIN" ]] || { echo "FAIL: missing $SHIM_BIN (run: meson compile -C $BUILD_DIR)" >&2; exit 1; }
[[ -x "$PROBE_BIN" ]] || { echo "FAIL: missing $PROBE_BIN (run: meson compile -C $BUILD_DIR)" >&2; exit 1; }
# Not a skip: a shim that cannot start its bus refuses to start at all, so a
# machine without the daemon cannot run ANY shim, and saying so is the result.
[[ -x "$DBUS_DAEMON" ]] || { echo "FAIL: missing $DBUS_DAEMON (shim/ci/install-deps.sh installs dbus-daemon)" >&2; exit 1; }
SHIM_BIN="$(cd "$(dirname "$SHIM_BIN")" && pwd)/$(basename "$SHIM_BIN")"
PROBE_BIN="$(cd "$(dirname "$PROBE_BIN")" && pwd)/$(basename "$PROBE_BIN")"

RUN_TIMEOUT="${RUN_TIMEOUT:-30}"
# Pinned: deleting a check from the probe must fail this script, not pass it.
EXPECT_OK=20

export WLR_BACKENDS=headless
export WLR_RENDERER=pixman
export WLR_RENDERER_ALLOW_SOFTWARE=1
export WLR_LIBINPUT_NO_DEVICES=1
unset WAYLAND_DISPLAY DISPLAY || true

WORK="$(mktemp -d "${TMPDIR:-/tmp}/vitrin-a11ybus.XXXXXX")"
chmod 700 "$WORK"
RUNTIME_DIR="$WORK/run"
mkdir -m 700 "$RUNTIME_DIR"
export XDG_RUNTIME_DIR="$RUNTIME_DIR"
DECOY_PID=""

cleanup() {
	local rc=$?
	if [[ -n "$DECOY_PID" ]]; then
		kill "$DECOY_PID" 2>/dev/null || true
		wait "$DECOY_PID" 2>/dev/null || true
	fi
	rm -rf "$WORK"
	exit "$rc"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL: $*" >&2; exit 1; }

# ---- the decoy host session bus -------------------------------------------
mkdir -m 700 "$WORK/host"
cat >"$WORK/host/bus.conf" <<CONF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$WORK/host/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
CONF
"$DBUS_DAEMON" --nofork --nopidfile --nosyslog --config-file="$WORK/host/bus.conf" \
	--print-address=3 3>"$WORK/host/address" &
DECOY_PID=$!
deadline=$(( $(date +%s) + 10 ))
until [[ -s "$WORK/host/address" ]]; do
	kill -0 "$DECOY_PID" 2>/dev/null || fail "the decoy bus daemon exited"
	(( $(date +%s) >= deadline )) && fail "the decoy bus daemon never printed its address"
	sleep 0.05
done
DECOY_ADDRESS="$(head -n1 "$WORK/host/address")"
DECOY_ID="$("$PROBE_BIN" --bus-id "$DECOY_ADDRESS")" || fail "cannot read the decoy bus's id"
echo "OK: decoy host session bus at $DECOY_ADDRESS (id $DECOY_ID)"

# What a host session hands every process it starts.
export DBUS_SESSION_BUS_ADDRESS="$DECOY_ADDRESS"
export AT_SPI_BUS_ADDRESS="$DECOY_ADDRESS"
export DBUS_STARTER_ADDRESS="$DECOY_ADDRESS"
export DBUS_STARTER_BUS_TYPE=session

# run_shim LOG -- [app...]: one shim, to completion, bounded.
run_shim() {
	local log="$1"; shift
	local rc=0
	timeout "$RUN_TIMEOUT" "$SHIM_BIN" --socket wl-a11ybus --no-upstream "$@" >"$log" 2>&1 || rc=$?
	return "$rc"
}

# ---- arm A: the probe as the app ------------------------------------------
RESULT="$WORK/probe.txt"
LOG_A="$WORK/shim-a.log"
run_shim "$LOG_A" -- "$PROBE_BIN" "$RESULT" "$DECOY_ADDRESS" "$DECOY_ID" \
	|| fail "arm A: the shim did not exit cleanly within ${RUN_TIMEOUT}s; log:
$(cat "$LOG_A")"
grep -q "a11y-bus: serving $RUNTIME_DIR/a11y-bus (socket mode 0700, tier=host-path)" "$LOG_A" \
	|| fail "arm A: the shim never reported its bus as serving; log:
$(cat "$LOG_A")"
[[ -s "$RESULT" ]] || fail "arm A: the probe wrote no result (did the shim exec it?); log:
$(cat "$LOG_A")"
cat "$RESULT"
if grep -q '^FAIL ' "$RESULT"; then
	fail "arm A: the probe reported failures (above); shim log:
$(cat "$LOG_A")"
fi
ok_count="$(grep -c '^ok ' "$RESULT" || true)"
[[ "$ok_count" == "$EXPECT_OK" ]] || fail "arm A: $ok_count ok lines, expected exactly $EXPECT_OK (a check was added or removed: update EXPECT_OK and the probe's header together)"
grep -q '^RESULT failures=0$' "$RESULT" || fail "arm A: the probe did not reach its verdict line"
grep -Eq 'app \(pid [0-9]+\) exited status=0' "$LOG_A" || fail "arm A: the probe app did not exit 0; log:
$(cat "$LOG_A")"
daemon_pid="$(sed -n 's/.*a11y-bus: serving .* daemon_pid=\([0-9]*\) .*/\1/p' "$LOG_A" | head -n1)"
[[ -n "$daemon_pid" ]] || fail "arm A: no daemon_pid in the serving line"
if kill -0 "$daemon_pid" 2>/dev/null && grep -q dbus-daemon "/proc/$daemon_pid/comm" 2>/dev/null; then
	fail "arm A: the bus daemon (pid $daemon_pid) outlived its shim"
fi
echo "OK: arm A -- $ok_count/$EXPECT_OK checks from inside the app's composed environment; daemon $daemon_pid gone with the shim"

# ---- arm B: the stale node the first shim left ----------------------------
[[ -S "$RUNTIME_DIR/a11y-bus" ]] || fail "arm B: expected arm A's stale socket node to remain (teardown never unlinks)"
LOG_B="$WORK/shim-b.log"
run_shim "$LOG_B" -- /bin/true || fail "arm B: a shim over a stale node did not come up and down cleanly; log:
$(cat "$LOG_B")"
grep -q "a11y-bus: serving $RUNTIME_DIR/a11y-bus" "$LOG_B" || fail "arm B: no serving line over the stale node; log:
$(cat "$LOG_B")"
echo "OK: arm B -- a second shim took over the stale node"

# ---- arm C: a planted non-socket ------------------------------------------
rm -f "$RUNTIME_DIR/a11y-bus" "$RUNTIME_DIR/designation.sock"
echo planted >"$RUNTIME_DIR/a11y-bus"
LOG_C="$WORK/shim-c.log"
if run_shim "$LOG_C" -- /bin/true; then
	fail "arm C: the shim started over a planted regular file at the bus name"
fi
grep -q "a11y-bus: $RUNTIME_DIR/a11y-bus exists and is not a socket" "$LOG_C" || fail "arm C: refusal without the reason; log:
$(cat "$LOG_C")"
[[ "$(cat "$RUNTIME_DIR/a11y-bus")" == planted ]] || fail "arm C: the planted file was modified or removed"
echo "OK: arm C -- refused to bind over a node it did not create, and left it alone"

echo "PASS: the private accessibility bus is 0700 in the runtime dir and is the only bus the app's environment names"
