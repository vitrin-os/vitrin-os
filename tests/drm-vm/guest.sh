#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
#
# PID 1 of the guest `run.py` boots, once its initramfs has mounted the build
# host's own root read-only. It starts what a bare-metal session needs (udev and
# seatd), puts the test on the active text VT, prints one verdict line on the
# serial console, and powers off. Run it nowhere else.
[ "$$" = 1 ] || { echo "guest.sh is the guest's PID 1; see run.py" >&2; exit 2; }

export PATH=/usr/sbin:/usr/bin:/sbin:/bin
env_file=$(sed -n 's/.*vitrin\.env=\([^ ]*\).*/\1/p' /proc/cmdline)

finish() {
  echo "VITRIN-VM-RESULT $1"
  sync
  echo o >/proc/sysrq-trigger
  sleep 60
}

. "$env_file" || finish no-env

mount -t tmpfs -o mode=1777 tmpfs /tmp
mount -t tmpfs -o mode=755 tmpfs /run
mkdir -p /dev/pts /dev/shm
mount -t devpts devpts /dev/pts
mount -t tmpfs -o mode=1777 tmpfs /dev/shm
ip link set lo up

# Realms need an unprivileged user namespace. Ubuntu's kernel turns them off for
# unconfined processes, and no AppArmor profile is loaded in here.
knob=/proc/sys/kernel/apparmor_restrict_unprivileged_userns
[ ! -e "$knob" ] || echo 0 >"$knob"

for udevd in /usr/lib/systemd/systemd-udevd /lib/systemd/systemd-udevd; do
  [ -x "$udevd" ] && break
done
"$udevd" --daemon
# Only what a seat is made of: the whole device tree takes minutes under tcg.
udevadm trigger --action=add --subsystem-match=drm --subsystem-match=input
udevadm settle --timeout=30
[ -e /dev/dri/card0 ] || [ -e /dev/dri/card1 ] || finish no-drm-device

chown "$RUN_UID:$RUN_GID" /dev/tty1
seatd -g "$(getent group "$RUN_GID" | cut -d: -f1)" &
mkdir -p -m 0700 /run/user/vm /tmp/home
chown "$RUN_UID:$RUN_GID" /run/user/vm /tmp/home
tries=0
while [ ! -S /run/seatd.sock ]; do
  tries=$((tries + 1))
  [ "$tries" -lt 100 ] || finish no-seatd
  sleep 0.1
done

# The test deletes the core's log when it ends, so a copy goes to the serial
# console as it is written.
(
  until core_log=$(ls /tmp/vitrin-ransomware-*/core.log 2>/dev/null); do sleep 1; done
  tail -f "$core_log" | sed 's/^/core: /'
) &

cd "$REPO" || finish no-repo
log=/tmp/test.log
: >"$log"
chown "$RUN_UID:$RUN_GID" "$log"
tail -f "$log" &
# stdin is the VT, because the test refuses to run anywhere else. The output is
# not, because `vitrind` owns the panel.
setsid -c setpriv --reuid="$RUN_UID" --regid="$RUN_GID" --clear-groups \
  --inh-caps=-all --bounding-set=-all \
  env -i PATH="$PATH" HOME=/tmp/home TMPDIR=/tmp LANG=C.UTF-8 \
  XDG_RUNTIME_DIR=/run/user/vm LIBSEAT_BACKEND=seatd VITRIN_RANSOM_DRM=1 \
  VITRIN_C_SHIM_BIN="$SHIM_BIN" VITRIN_CORE_BIN="$CORE_BIN" \
  PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$REPO/sdk/python/src:$REPO/tests/integration" \
  python3 -m unittest -v "$TEST" </dev/tty1 >>"$log" 2>&1
status=$?
sleep 1
finish "exit=$status"
