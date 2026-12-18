# SPDX-License-Identifier: MPL-2.0
"""The toolkit fixtures of the accessibility coverage matrix (P2.1.11, #333).

For each pinned toolkit (shim/tests/toolkits/toolkits.pin) it runs one app,
the same form in every toolkit, as the REAL shim's app under mock_core.c,
and checks that the app's tree reaches the shim:

  1. RESOLVE   The fixture's pinned build is present and reports the pinned
               version. A missing build or a wrong version fails the run, and
               the toolkit is never reported as "not tested".
  2. PUSH      The shim pushed at least one non-empty canonical_v1 tree to
               the core, as mock_core.c logs it (`EV push_tree ... nodes=N`).
  3. WALK      A fresh walk of the shim's private bus (a11y_walk.py, which
               shares no code with the collector) settles: two walks SETTLE
               seconds apart agree.
  4. MAP       That walk, normalized by the shim's own normalizer
               (a11y-normalize, linking src/a11y_norm.c), is a canonical_v1
               tree with at least MIN_MAPPED nodes of a known role, among
               them the form's check boxes and its buttons.

PUSH and MAP measure different things. PUSH proves the pushed path works
for each toolkit; it demands a non-empty tree, not a whole one, because
whether the collector's mirror keeps up with an app is the convergence
tests' question (a11y-mirror-convergence, a11y-mirror-gtk4), not this
one's. MAP proves the shim maps each toolkit's tree once it has it. The
JSON records the pushed, walked and mapped counts, so the coverage matrix
(P2.1.8) shows any gap between them.

On success it writes --out, one record per toolkit with its pinned version.
On any failure it writes nothing, removes a stale --out, and exits 1, so the
matrix generation behind it fails too (the issue's third criterion).

Usage:
  a11y_toolkits.py SHIM MOCK_CORE NORMALIZE [--out JSON] [TOOLKIT ...]
TOOLKIT is gtk4, qt6, chromium or gpui; the default is all four. fetch.sh must
have run first. VITRIN_A11Y_KEEP=1 keeps each run's logs.
"""
import argparse
import json
import os
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import a11y_walk  # noqa: E402

PIN = os.path.join(HERE, "toolkits", "toolkits.pin")
IDL = os.path.join(ROOT, "protocol", "vitrin-v0.xml")
FORM_PAGE = os.path.join(HERE, "firefox", "pages", "a11y-form.html")

SETTLE = float(os.environ.get("SETTLE", "4"))
LIMIT = float(os.environ.get("LIMIT", "150"))
MIN_MAPPED = 10
#: Roles the form has in every toolkit: its check boxes and the Send button.
REQUIRED_ROLES = ("check_box", "button")

TREE_HEADER = struct.Struct("<4sIII")


class FixtureError(Exception):
    pass


def read_pin(path):
    """KEY=VALUE lines of the shell-sourceable pin, without expansion."""
    pin = {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            m = re.match(r"^([A-Z0-9_]+)=(\S*)\s*$", line)
            if m:
                pin[m.group(1)] = m.group(2)
    return pin


def role_names(idl):
    for enum in ET.parse(idl).getroot().iter("enum"):
        if enum.get("name") == "node_role":
            return {int(e.get("value"), 0): e.get("name") for e in enum.iter("entry")}
    raise SystemExit("no node_role enum in %s" % idl)


def output(argv, what):
    try:
        return subprocess.run(argv, check=True, capture_output=True, text=True,
                              timeout=60).stdout.strip()
    except (OSError, subprocess.SubprocessError) as e:
        raise FixtureError("%s: %s" % (what, e)) from None


# -- the four fixtures ---------------------------------------------------------
#
# Each returns (pinned version string, provenance, app argv, extra env).


def gtk4(pin, rt):
    got = output([sys.executable, "-I", "-c",
                  "import gi; gi.require_version('Gtk', '4.0');"
                  "from gi.repository import Gtk;"
                  "print('%d.%d.%d' % (Gtk.get_major_version(), Gtk.get_minor_version(),"
                  " Gtk.get_micro_version()))"],
                 "GTK 4 does not import through python3-gi")
    if got != pin["VITRIN_GTK4_VERSION"]:
        raise FixtureError("GTK 4 is %s, the pin says %s (runner: %s)"
                           % (got, pin["VITRIN_GTK4_VERSION"], pin["VITRIN_TOOLKITS_RUNNER"]))
    try:
        deb = output(["dpkg-query", "-W", "-f=${Version}", "libgtk-4-1"], "dpkg-query")
    except FixtureError:
        deb = "unknown"
    return ("GTK %s" % got,
            "%s, libgtk-4-1 %s" % (pin["VITRIN_TOOLKITS_RUNNER"], deb),
            [sys.executable, os.path.join(HERE, "a11y_gtk4_app.py")],
            # Software rendering: the shim's headless output has no GPU.
            {"GDK_BACKEND": "wayland", "GSK_RENDERER": "cairo"})


def qt6(pin, rt):
    py = os.path.join(ROOT, pin["VITRIN_TOOLKITS_DIR"], "qt6-venv", "bin", "python")
    if not os.access(py, os.X_OK):
        raise FixtureError("no Qt 6 venv at %s: run shim/tests/toolkits/fetch.sh qt6" % py)
    # qVersion() is the Qt the wheel loaded at run time. QT_VERSION_STR is
    # only the Qt PyQt6 was compiled against (6.12.0 for PyQt6 6.12.1).
    got = output([py, "-I", "-c", "from PyQt6.QtCore import qVersion, PYQT_VERSION_STR;"
                  "print(qVersion(), PYQT_VERSION_STR)"], "PyQt6 does not import")
    want = "%s %s" % (pin["VITRIN_QT6_VERSION"], pin["VITRIN_PYQT6_VERSION"])
    if got != want:
        raise FixtureError("PyQt6 reports %r, the pin says %r" % (got, want))
    return ("Qt %s" % pin["VITRIN_QT6_VERSION"],
            "PyQt6 %s wheels from PyPI, sha256-pinned" % pin["VITRIN_PYQT6_VERSION"],
            [py, os.path.join(HERE, "toolkits", "qt6_app.py")],
            {"QT_QPA_PLATFORM": "wayland",
             # Accessibility on without the org.a11y.Status lookup.
             "QT_LINUX_ACCESSIBILITY_ALWAYS_ON": "1"})


def chromium(pin, rt):
    version = pin["VITRIN_CHROME_VERSION"]
    chrome = os.path.join(ROOT, pin["VITRIN_TOOLKITS_DIR"], "chrome-%s" % version,
                          "chrome-linux64", "chrome")
    if not os.access(chrome, os.X_OK):
        raise FixtureError("no Chrome for Testing at %s: run shim/tests/toolkits/fetch.sh "
                           "chromium" % chrome)
    got = output([chrome, "--version"], "chrome --version")
    if " %s" % version not in got:
        raise FixtureError("the unpacked Chrome says %r, the pin says %s" % (got, version))
    argv = [chrome,
            "--ozone-platform=wayland",
            # Chromium leaves accessibility off until something asks for it.
            # This flag builds the web content's tree; ACCESSIBILITY_ENABLED
            # (below) turns on the ATK bridge that exports it, browser UI
            # included.
            "--force-renderer-accessibility",
            # The fixture measures what Chromium exports, not its sandbox: a
            # stock CI runner refuses the unprivileged user namespace
            # Chromium's sandbox needs, and confinement has its own gates.
            "--no-sandbox",
            "--disable-gpu",
            "--disable-dev-shm-usage",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-component-update",
            "--disable-background-networking",
            "--user-data-dir=%s" % os.path.join(rt, "chrome-profile"),
            "file://%s" % FORM_PAGE]
    return ("Chromium %s" % version,
            "Chrome for Testing %s linux64, sha256-pinned" % version,
            argv,
            {"ACCESSIBILITY_ENABLED": "1"})


def gpui(pin, rt):
    app = os.path.join(ROOT, pin["VITRIN_TOOLKITS_DIR"], "gpui-target", "debug", "vitrin-gpui-form")
    if not os.access(app, os.X_OK):
        raise FixtureError("no GPUI fixture at %s: run shim/tests/toolkits/fetch.sh gpui" % app)
    # The versions Cargo.lock resolved, baked in by build.rs: what was built,
    # not what Cargo.toml asked for.
    got = output([app, "--version"], "vitrin-gpui-form --version")
    want = ("gpui %s, gpui_platform_linux %s, accesskit %s, accesskit_unix %s"
            % (pin["VITRIN_GPUI_VERSION"], pin["VITRIN_GPUI_VERSION"],
               pin["VITRIN_GPUI_ACCESSKIT_VERSION"], pin["VITRIN_GPUI_ACCESSKIT_UNIX_VERSION"]))
    if got != want:
        raise FixtureError("the GPUI fixture was built from %r, the pin says %r" % (got, want))
    return ("GPUI %s (AccessKit %s)" % (pin["VITRIN_GPUI_VERSION"],
                                        pin["VITRIN_GPUI_ACCESSKIT_VERSION"]),
            "%s; built from crates.io with Cargo.lock (sha256-pinned), Rust %s"
            % (got, pin["VITRIN_GPUI_RUST"]),
            [app],
            # Nothing to switch on: accesskit_unix exports the tree once the
            # session bus says org.a11y.Status.IsEnabled, which the shim's
            # does. Nothing to switch off: wgpu finds Mesa's lavapipe, a
            # Vulkan device on the CPU, by itself.
            {})


FIXTURES = {"gtk4": gtk4, "qt6": qt6, "chromium": chromium, "gpui": gpui}


# -- running one -----------------------------------------------------------------


def pushed_trees(core_log):
    try:
        with open(core_log, "rb") as f:
            lines = f.read().decode("utf-8", "replace").splitlines()
    except FileNotFoundError:
        return [], []
    bad = [l for l in lines if l.startswith("FAIL")]
    trees = [dict(kv.split("=", 1) for kv in l.split()[2:])
             for l in lines if l.startswith("EV push_tree ")]
    return [int(t["nodes"]) for t in trees], bad


def walk_once(bus):
    if not os.path.exists(bus):
        return None
    try:
        conn = a11y_walk.connect("unix:path=%s" % bus)
        try:
            return a11y_walk.walk(conn)
        finally:
            conn.close_sync(None)
    except Exception:  # noqa: BLE001 -- an app mid-startup answers anything
        return None


def decode_vtree(path, names):
    with open(path, "rb") as f:
        data = f.read()
    magic, fmt, count, _root = TREE_HEADER.unpack_from(data, 0)
    if magic != b"VTRE" or fmt != 1:
        raise FixtureError("a11y-normalize wrote no canonical_v1 tree")
    roles, pos = {}, TREE_HEADER.size
    for _ in range(count):
        (record_len,) = struct.unpack_from("<I", data, pos)
        (role,) = struct.unpack_from("<I", data, pos + 8)
        name = names.get(role, "role %d" % role)
        roles[name] = roles.get(name, 0) + 1
        pos += 4 + record_len
    return count, roles


def run_one(name, args, pin, names):
    rt = tempfile.mkdtemp(prefix="vitrin-tk-%s." % name, dir="/tmp")
    os.chmod(rt, 0o700)
    os.mkdir(os.path.join(rt, "home"), 0o700)
    core = None
    try:
        pinned, provenance, app, extra = FIXTURES[name](pin, rt)
        env = {k: v for k, v in os.environ.items()
               if k not in ("WAYLAND_DISPLAY", "DISPLAY", "GTK_A11Y", "NO_AT_BRIDGE",
                            "QT_ACCESSIBILITY", "DBUS_SESSION_BUS_ADDRESS",
                            "AT_SPI_BUS_ADDRESS")}
        env.update(XDG_RUNTIME_DIR=rt, HOME=os.path.join(rt, "home"),
                   WLR_BACKENDS="headless", WLR_RENDERER="pixman",
                   WLR_RENDERER_ALLOW_SOFTWARE="1", WLR_LIBINPUT_NO_DEVICES="1")
        env.update(extra)
        argv = [args.mock_core, "--size", "1024x768", "--run-ms", "600000", "--",
                args.shim, "--socket", "a11y-tk", "--width", "1024", "--height", "768",
                "--"] + app
        core_log = os.path.join(rt, "core.log")
        with open(core_log, "wb") as out, open(os.path.join(rt, "shim.log"), "wb") as err:
            core = subprocess.Popen(argv, env=env, stdout=out, stderr=err)

        bus = os.path.join(rt, "a11y-bus")
        start, prev, walk = time.monotonic(), None, None
        while True:
            if core.poll() is not None:
                raise FixtureError("the core (and with it the shim) exited with %s before "
                                   "the tree settled" % core.returncode)
            pushes, bad = pushed_trees(core_log)
            if bad:
                raise FixtureError("mock_core refused what the shim sent: %s" % bad[:3])
            cur = walk_once(bus)
            settled = (cur and cur == prev and not any(b" ?" in l for l in cur))
            if settled and pushes and max(pushes) > 0:
                walk = cur
                break
            if time.monotonic() - start > LIMIT:
                raise FixtureError(
                    "no settled tree within %.0fs: walk %s nodes, pushes %s"
                    % (LIMIT, len(cur) if cur else 0, pushes[-5:] or "none"))
            prev = cur
            time.sleep(SETTLE)

        dump, vtree = os.path.join(rt, "walk.atspi"), os.path.join(rt, "walk.vtree")
        with open(dump, "wb") as f:
            f.write(b"# a11y_toolkits.py walk of %s\n" % name.encode())
            f.write(b"".join(l + b"\n" for l in walk))
        r = subprocess.run([args.normalize, dump, vtree], capture_output=True, timeout=60)
        if r.returncode != 0:
            raise FixtureError("a11y-normalize refused the walk: %s"
                               % r.stderr.decode("utf-8", "replace").strip()[-400:])
        count, roles = decode_vtree(vtree, names)
        mapped = count - roles.get("unknown", 0)
        missing = [r for r in REQUIRED_ROLES if r not in roles]
        if mapped < MIN_MAPPED or missing:
            raise FixtureError("the walk maps to %d nodes of a known role (at least %d "
                               "needed), missing %s; roles: %s"
                               % (mapped, MIN_MAPPED, missing or "none", roles))
        return {
            "toolkit": name,
            "version": pinned,
            "provenance": provenance,
            "pushed_nodes": {"last": pushes[-1], "max": max(pushes), "pushes": len(pushes)},
            "walked_nodes": len(walk),
            "mapped_nodes": mapped,
            "roles": dict(sorted(roles.items())),
        }
    except FixtureError as e:
        tail = ""
        for log in ("shim.log", "core.log"):
            p = os.path.join(rt, log)
            if os.path.exists(p):
                with open(p, "rb") as f:
                    lines = f.read().decode("utf-8", "replace").splitlines()[-15:]
                tail += "\n  --- %s (last lines) ---\n  " % log + "\n  ".join(lines)
        raise FixtureError("%s: %s%s" % (name, e, tail)) from None
    finally:
        if core is not None and core.poll() is None:
            core.send_signal(signal.SIGTERM)
            try:
                core.wait(10)
            except subprocess.TimeoutExpired:
                core.kill()
                core.wait()
        if os.environ.get("VITRIN_A11Y_KEEP"):
            print("kept: %s" % rt)
        else:
            shutil.rmtree(rt, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    ap.add_argument("shim")
    ap.add_argument("mock_core")
    ap.add_argument("normalize")
    ap.add_argument("toolkits", nargs="*", metavar="TOOLKIT")
    ap.add_argument("--out")
    args = ap.parse_args()
    unknown = [t for t in args.toolkits if t not in FIXTURES]
    if unknown:
        ap.error("unknown toolkit %s (%s)" % (unknown, ", ".join(FIXTURES)))
    for attr in ("shim", "mock_core", "normalize"):
        setattr(args, attr, os.path.abspath(getattr(args, attr)))
    if args.out and os.path.exists(args.out):
        os.unlink(args.out)
    pin, names = read_pin(PIN), role_names(IDL)

    results, failures = [], []
    for name in args.toolkits or list(FIXTURES):
        try:
            rec = run_one(name, args, pin, names)
        except FixtureError as e:
            failures.append(str(e))
            print("FAIL %s" % e, flush=True)
            continue
        results.append(rec)
        print("OK %s (%s): pushed %d nodes (max %d over %d pushes), walked %d, mapped %d: %s"
              % (name, rec["version"], rec["pushed_nodes"]["last"], rec["pushed_nodes"]["max"],
                 rec["pushed_nodes"]["pushes"], rec["walked_nodes"], rec["mapped_nodes"],
                 ", ".join("%s=%d" % kv for kv in rec["roles"].items())), flush=True)
    if failures:
        print("a11y_toolkits: %d of %d fixtures failed; no matrix input written"
              % (len(failures), len(failures) + len(results)))
        return 1
    if args.out:
        tmp = args.out + ".part"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump({"format": 1, "fixtures": results}, f, indent=2)
            f.write("\n")
        os.replace(tmp, args.out)
    print("PASS: shim/tests/a11y_toolkits.py (%s)"
          % ", ".join("%s %s" % (r["toolkit"], r["version"]) for r in results))
    return 0


if __name__ == "__main__":
    sys.exit(main())
