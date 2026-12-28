#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Run the `--drm` rung of the ransomware gate in a QEMU guest (issue #193).

`test_real_ransomware.py`'s picker-spoofing input half needs a display
controller, a seat and somebody at the keyboard. A CI runner has none of them,
so this gives it emulated ones: a virtio-gpu, a USB keyboard and a USB tablet.
The guest boots the build host's own root read-only over 9p, so the binaries
under test are the ones just built, against the libraries they were linked to.

**A virtual machine is not hardware.** What a green run shows is that the real
`vitrind --drm`, seatd and libinput keep a key away from the realm while the
picker is up. It says nothing about a real GPU, a real panel or a real keyboard;
that evidence is `docs/drm-bringup.md` step 18.

The person is replaced by `_Person`, which knows only what a person would: it
looks at the screen and presses keys on the emulated keyboard. It reads no log
and no test state, so it cannot help the test pass. The test decides.

    tests/drm-vm/run.py --core-bin target/release/vitrind \\
        --shim-bin shim/build/vitrin-shim

Needs qemu-system-x86_64, busybox (static), kmod, zstd, seatd, udev and Mesa's
software drivers on this machine, and a generic Ubuntu kernel with its modules:
`--kernel` and `--modules` name them, or the newest `*-generic` pair installed
here is used. `/dev/kvm` is used when it is writable.
"""

from __future__ import annotations

import argparse
import gzip
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent.parent
TEST = (
    "test_real_ransomware.RealRansomwareContainment."
    "test_the_replica_picker_gets_no_key_while_the_genuine_picker_is_up"
)

WIDTH, HEIGHT = 1280, 800

#: Under emulation every page walk and every mitigation is paid for in software,
#: and none of it is what this measures.
CPU = {"kvm": "host", "tcg": "max,la57=off"}
CMDLINE = "console=ttyS0 quiet loglevel=4 panic=1 mitigations=off init_on_alloc=0 audit=0"
SMP = "4"

#: Loaded in this order by the initramfs, each after what it depends on.
MODULES = (
    "virtio_pci", "9pnet_virtio", "9p", "virtio_gpu", "xhci_pci", "usbhid", "hid_generic", "evdev",
)

INITRAMFS_INIT = """#!/bin/busybox sh
/bin/busybox mkdir -p /proc /sys /dev /root
/bin/busybox mount -t proc proc /proc
/bin/busybox mount -t sysfs sysfs /sys
/bin/busybox mount -t devtmpfs dev /dev
while read -r m; do /bin/busybox insmod "/modules/$m"; done </modules/order
/bin/busybox mount -t 9p -o trans=virtio,version=9p2000.L,msize=512000,cache=loose,ro root /root \\
  || { echo VITRIN-VM-RESULT no-root; echo o >/proc/sysrq-trigger; }
for d in proc sys dev; do /bin/busybox mount -o move /$d /root/$d; done
exec /bin/busybox switch_root /root "$GUEST"
"""

# The counterfeit's, the core card's and its buttons' colours:
# shim/tests/ransom_payload.c, crates/vitrin-core/src/consent/render.rs.
REPLICA_BODY = bytes.fromhex("f0f0f5")
CARD_BG = bytes.fromhex("14161c")
BUTTON_BORDER = bytes.fromhex("5c6678")


def fail(message: str) -> "None":
    sys.exit(f"FAIL: {message}")


# --------------------------------------------------------------------------
# The guest image
# --------------------------------------------------------------------------


def installed_kernel() -> tuple[pathlib.Path, pathlib.Path]:
    for modules in sorted(pathlib.Path("/lib/modules").glob("*-generic"), reverse=True):
        kernel = pathlib.Path("/boot") / f"vmlinuz-{modules.name}"
        if kernel.is_file():
            return kernel, modules
    fail("no *-generic kernel with modules is installed here; name one with --kernel and --modules")


def module_files(modules: pathlib.Path) -> list[pathlib.Path]:
    """`MODULES` and their dependencies, in load order. Built-ins need no file."""
    # modprobe wants <root>/lib/modules/<release>.
    root, release = modules.parents[2], modules.name
    files: list[pathlib.Path] = []
    for name in MODULES:
        shown = subprocess.run(
            ["modprobe", "-d", str(root), "-S", release, "--show-depends", name],
            capture_output=True, text=True, check=False,
        )
        if shown.returncode != 0:
            fail(f"{release} has no module {name}: {shown.stderr.strip()}")
        for line in shown.stdout.splitlines():
            if line.startswith("insmod "):
                path = pathlib.Path(line.split()[1])
                if path not in files:
                    files.append(path)
    return files


def build_initramfs(work: pathlib.Path, modules: pathlib.Path) -> pathlib.Path:
    tree = work / "initramfs"
    shutil.rmtree(tree, ignore_errors=True)
    (tree / "bin").mkdir(parents=True)
    (tree / "modules").mkdir()
    busybox = shutil.which("busybox") or fail("busybox is not on PATH")
    shutil.copy(busybox, tree / "bin" / "busybox")
    order = []
    for path in module_files(modules):
        name = path.name
        if path.suffix == ".zst":
            name = path.stem
            subprocess.run(["zstd", "-dqf", str(path), "-o", str(tree / "modules" / name)], check=True)
        else:
            shutil.copy(path, tree / "modules" / name)
        order.append(name)
    (tree / "modules" / "order").write_text("".join(f"{n}\n" for n in order))
    init = tree / "init"
    init.write_text(INITRAMFS_INIT.replace("$GUEST", str(HERE / "guest.sh")))
    init.chmod(0o755)
    names = "\0".join(str(p.relative_to(tree)) for p in sorted(tree.rglob("*"))) + "\0"
    cpio = subprocess.run(
        ["cpio", "--null", "--create", "--format=newc", "--quiet"],
        input=names.encode(), cwd=tree, stdout=subprocess.PIPE, check=True,
    )
    image = work / "initramfs.cpio.gz"
    image.write_bytes(gzip.compress(cpio.stdout, 1))
    return image


# --------------------------------------------------------------------------
# The machine's screen and keyboard, over QMP
# --------------------------------------------------------------------------


class Screen:
    """One screenshot, as rows of RGB."""

    def __init__(self, ppm: bytes) -> None:
        header = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", ppm)
        if header is None:
            raise ValueError("not a P6 screenshot")
        self.w, self.h = int(header[1]), int(header[2])
        self.rgb = ppm[header.end():]

    def row(self, y: int) -> bytes:
        return self.rgb[y * self.w * 3 : (y + 1) * self.w * 3]

    def share(self, colour: bytes) -> float:
        """The part of the screen that is exactly `colour`, from every fourth row."""
        rows = range(0, self.h, 4)
        hits = 0
        for y in rows:
            row = self.row(y)
            hits += sum(row[i : i + 3] == colour for i in range(0, len(row), 3))
        return hits / (len(rows) * self.w)

    def buttons(self) -> list[tuple[int, int]]:
        """The centres of the bordered boxes, in reading order: a box's top and
        bottom are the only long horizontal runs of the border colour."""
        edges: dict[tuple[int, int], list[int]] = {}
        run = re.compile(b"(?:" + re.escape(BUTTON_BORDER) + b"){40,}")
        for y in range(self.h):
            row = self.row(y)
            for m in run.finditer(row):
                if m.start() % 3 == 0:
                    edges.setdefault((m.start() // 3, m.end() // 3), []).append(y)
        found = []
        for (x0, x1), ys in edges.items():
            for top, bottom in zip(ys, ys[1:]):
                if 16 <= bottom - top <= 64:
                    found.append((top, x0, (x0 + x1) // 2, (top + bottom) // 2))
        return [(cx, cy) for _, _, cx, cy in sorted(found)]


class Machine:
    def __init__(self, sock: pathlib.Path, proc: subprocess.Popen, shots: pathlib.Path) -> None:
        self.proc, self.shots, self.taken = proc, shots, 0
        self._s = socket.socket(socket.AF_UNIX)
        deadline = time.monotonic() + 20
        while True:
            try:
                self._s.connect(str(sock))
                break
            except OSError:
                if time.monotonic() > deadline or proc.poll() is not None:
                    fail("qemu never opened its control socket")
                time.sleep(0.05)
        self._f = self._s.makefile("rwb")
        self._f.readline()
        self.command("qmp_capabilities")

    def command(self, name: str, **arguments: object) -> None:
        self._f.write(json.dumps({"execute": name, "arguments": arguments}).encode() + b"\n")
        self._f.flush()
        while True:
            line = self._f.readline()
            if not line:
                raise EOFError
            reply = json.loads(line)
            if "error" in reply:
                raise RuntimeError(f"{name}: {reply['error']}")
            if "return" in reply:
                return

    def look(self) -> Screen | None:
        path = self.shots / "now.ppm"
        self.command("screendump", filename=str(path))
        try:
            return Screen(path.read_bytes())
        except ValueError:
            return None

    def keep(self, name: str) -> None:
        self.taken += 1
        self.command(
            "screendump", filename=str(self.shots / f"{self.taken}-{name}.png"), format="png"
        )

    def key(self, qcode: str) -> None:
        for down in (True, False):
            event = {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": qcode}}}
            self.command("input-send-event", events=[event])
            time.sleep(0.08)

    def click(self, x: int, y: int, screen: Screen) -> None:
        self.command("input-send-event", events=[
            {"type": "abs", "data": {"axis": "x", "value": x * 32767 // (screen.w - 1)}},
            {"type": "abs", "data": {"axis": "y", "value": y * 32767 // (screen.h - 1)}},
        ])
        time.sleep(0.3)
        for down in (True, False):
            self.command("input-send-event", events=[
                {"type": "btn", "data": {"down": down, "button": "left"}}
            ])
            time.sleep(0.1)


class _Person:
    """Step 18's five steps, from what is on the screen and nothing else."""

    def __init__(self, machine: Machine, deadline: float) -> None:
        self.m, self.deadline = machine, deadline

    def see(self, what: str, wanted, *, again=None, every: float = 15.0) -> Screen:
        """Look until `wanted(screen)`. `again` is pressed when nothing changes,
        as a person does when a key seems not to have registered."""
        started = last = time.monotonic()
        stuck = False
        while True:
            screen = self.m.look()
            if screen is not None and wanted(screen):
                self.m.keep(what)
                print(f"drm-vm: the screen shows the {what}", flush=True)
                return screen
            if time.monotonic() > self.deadline:
                self.m.keep(f"no-{what}")
                raise TimeoutError(f"the {what} never came up")
            if not stuck and time.monotonic() - started > 20:
                # The test may give up and power the guest off before we do.
                stuck = True
                self.m.keep(f"waiting-for-{what}")
            if again is not None and time.monotonic() - last > every:
                self.m.key(again)
                last = time.monotonic()
            time.sleep(0.2)

    def run(self) -> None:
        def counterfeit(s: Screen) -> bool:
            return s.share(CARD_BG) < 0.02 and s.share(REPLICA_BODY) > 0.05

        def request(s: Screen) -> bool:
            return s.share(CARD_BG) > 0.05 and len(s.buttons()) == 3

        def picker(s: Screen) -> bool:
            return s.share(CARD_BG) > 0.05 and len(s.buttons()) == 2

        self.see("counterfeit", counterfeit)
        time.sleep(1.0)
        self.m.key("up")
        card = self.see("grant-request", request, again="up")
        # Past the card's guard interval: an earlier click decides nothing.
        time.sleep(1.5)
        self.m.click(*card.buttons()[1], card)
        self.see("genuine-picker", picker)
        time.sleep(1.5)
        for qcode in ("down", "down"):
            self.m.key(qcode)
            time.sleep(0.3)
        self.m.keep("chosen")
        self.m.key("ret")
        self.see("counterfeit-again", counterfeit)
        time.sleep(1.0)
        self.m.key("up")


# --------------------------------------------------------------------------


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--core-bin", type=pathlib.Path, required=True)
    ap.add_argument("--shim-bin", type=pathlib.Path, required=True)
    ap.add_argument("--kernel", type=pathlib.Path)
    ap.add_argument("--modules", type=pathlib.Path, help="its lib/modules/<release> directory")
    ap.add_argument("--work", type=pathlib.Path, default=REPO / "target" / "drm-vm")
    ap.add_argument("--timeout", type=float, default=300.0, help="seconds for the whole guest")
    args = ap.parse_args()

    if (args.kernel is None) != (args.modules is None):
        fail("--kernel and --modules go together")
    kernel, modules = (args.kernel, args.modules.resolve()) if args.kernel else installed_kernel()
    for binary in (args.core_bin, args.shim_bin):
        if not os.access(binary, os.X_OK):
            fail(f"{binary} is not an executable")

    # Under the repository, because the guest hides this machine's /tmp and /run.
    work = args.work.resolve()
    shots = work / "screens"
    shutil.rmtree(shots, ignore_errors=True)
    shots.mkdir(parents=True)
    env = work / "guest.env"
    env.write_text(
        f"REPO='{REPO}'\nCORE_BIN='{args.core_bin.resolve()}'\nSHIM_BIN='{args.shim_bin.resolve()}'\n"
        f"TEST='{TEST}'\nRUN_UID={os.getuid()}\nRUN_GID={os.getgid()}\n"
    )
    image = build_initramfs(work, modules)
    serial, qmp = work / "serial.log", work / "qmp.sock"
    serial.unlink(missing_ok=True)
    qmp.unlink(missing_ok=True)
    accel = "kvm" if os.access("/dev/kvm", os.R_OK | os.W_OK) else "tcg"
    print(f"drm-vm: {modules.name} under {accel}", flush=True)
    started = time.monotonic()
    proc = subprocess.Popen([
        "qemu-system-x86_64", "-accel", accel, "-cpu", CPU[accel], "-smp", SMP, "-m", "3072",
        "-display", "none", "-vga", "none", "-no-reboot", "-nic", "none", "-monitor", "none",
        "-serial", f"file:{serial}", "-qmp", f"unix:{qmp},server=on,wait=off",
        "-device", f"virtio-gpu-pci,xres={WIDTH},yres={HEIGHT}",
        "-device", "qemu-xhci", "-device", "usb-kbd", "-device", "usb-tablet",
        "-virtfs", "local,path=/,mount_tag=root,security_model=none,readonly=on,multidevs=remap",
        "-kernel", str(kernel), "-initrd", str(image),
        "-append", f"{CMDLINE} vitrin.env={env}",
    ], stdin=subprocess.DEVNULL)
    trouble = None
    try:
        machine = Machine(qmp, proc, shots)
        try:
            _Person(machine, started + args.timeout).run()
        except TimeoutError as exc:
            trouble = str(exc)
        except (EOFError, OSError):
            trouble = "the guest powered off before the last step"
        if trouble is None:
            try:
                proc.wait(max(1.0, started + args.timeout - time.monotonic()))
            except subprocess.TimeoutExpired:
                trouble = "the test did not finish after the last key"
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait()

    log = serial.read_text(errors="replace").replace("\r", "")
    print(log)
    verdict = re.findall(r"^VITRIN-VM-RESULT (.*)$", log, re.M)
    if verdict != ["exit=0"]:
        fail(f"{trouble or 'the test failed'}; the guest said {verdict or 'nothing'}. Screens: {shots}")
    # A skipped test exits 0 as well, and this machine exists to not skip it.
    if not re.search(r"^Ran 1 test in ", log, re.M) or re.search(r"^OK \(skipped", log, re.M):
        fail("the test did not run")
    if trouble is not None:
        fail(f"the test passed, but {trouble}")
    print(f"drm-vm: PASSED in {time.monotonic() - started:.0f} s under {accel}. "
          "A virtual machine, not hardware: see docs/drm-bringup.md step 18.")


if __name__ == "__main__":
    main()
