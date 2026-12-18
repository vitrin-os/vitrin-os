#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Record the node-identity corpus (P2.2.1) from real Firefox ESR in the shim.

Runs Firefox as the real shim's app (spawned by the shim, so it gets the
shim's private accessibility bus) on shim/tests/firefox/pages/identity-corpus.html
for one mutation CLASS (text, sibling or rerender), and keeps the collector's
own mirror dump (`--a11y-mirror`) as it stood at the end of every step of
every trace the page plays. Each kept dump is then normalized through the
shim's own normalizer (`a11y-normalize`, the code the shim runs at a push),
so a corpus tree is byte for byte the `canonical_v1` payload the shim would
have pushed to the core at that moment, source keys included.

WHY THE MIRROR AND NOT A FRESH WALK. a11y_record.sh records goldens from a
fresh walk, because a golden pins what the normalizer makes of what the app
reports. The identity corpus pins what the CORE receives, so it records the
mirror: its keys, its stale nodes and its misses are exactly what identity
has to live with.

WHICH DUMP IS A STEP. The page sets #marker's text to
"corpus:TRACE:STEP" in the same task as the step's mutation, and waits
STEP_MS (3 s) before the next. The dump kept for a step is the last one
whose marker names it: the tree as it stood just before the next step began.

Usage (inside the shim's dev image; see the corpus README):
  identity_record.py SHIM NORMALIZE FIREFOX OUTDIR CLASS
"""

import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
PAGE = os.path.join(HERE, "firefox", "pages", "identity-corpus.html")
PROFILE_TEMPLATE = os.path.join(HERE, "firefox", "profile.user.js")
MARKER = re.compile(rb'text="corpus:([^:"]+):(\d+)"')
LIMIT_S = float(os.environ.get("LIMIT", "400"))

# test_real_semantic_firefox.py's environment and its one added preference.
ENV = {
    "WLR_BACKENDS": "headless",
    "WLR_RENDERER": "pixman",
    "WLR_RENDERER_ALLOW_SOFTWARE": "1",
    "WLR_LIBINPUT_NO_DEVICES": "1",
    "MOZ_ENABLE_WAYLAND": "1",
    "GDK_BACKEND": "wayland",
    "MOZ_ACCELERATED": "0",
    "LIBGL_ALWAYS_SOFTWARE": "1",
    "MOZ_CRASHREPORTER_DISABLE": "1",
}
PREFS = 'user_pref("security.sandbox.warn_unprivileged_namespaces", false);\n'


def main():
    if len(sys.argv) != 6:
        sys.exit(__doc__)
    shim, normalize, firefox, outdir, cls = sys.argv[1:]
    rt = tempfile.mkdtemp(prefix="idrec-")
    os.chmod(rt, 0o700)
    profile = os.path.join(rt, "profile")
    os.mkdir(profile)
    with open(PROFILE_TEMPLATE) as f, open(os.path.join(profile, "user.js"), "w") as g:
        g.write(f.read() + PREFS)
    mirror = os.path.join(rt, "mirror.txt")
    env = dict(os.environ, XDG_RUNTIME_DIR=rt, **ENV)
    log = open(os.path.join(rt, "shim.log"), "wb")
    proc = subprocess.Popen(
        [shim, "--no-upstream", "--socket", "vitrin-idrec-" + cls, "--width", "1024",
         "--height", "768", "--a11y-mirror", mirror, "--", firefox, "--profile", profile,
         "--no-remote", "file://%s#%s" % (PAGE, cls)],
        env=env, stdout=log, stderr=subprocess.STDOUT)

    kept = {}   # (trace, step) -> the last dump that showed it
    order = []
    start = time.monotonic()
    try:
        while True:
            if proc.poll() is not None:
                sys.exit("identity-record %s: the shim exited (%s)" % (cls, proc.returncode))
            if time.monotonic() - start > LIMIT_S:
                sys.exit("identity-record %s: no end marker within %ss (got %d steps)"
                         % (cls, LIMIT_S, len(order)))
            try:
                with open(mirror, "rb") as f:
                    dump = f.read()
            except FileNotFoundError:
                time.sleep(0.1)
                continue
            m = MARKER.search(dump)
            if m:
                key = (m.group(1).decode(), int(m.group(2)))
                if key[0] == "end":
                    break
                if key[0] != "boot":
                    if key not in kept:
                        order.append(key)
                    kept[key] = dump
            time.sleep(0.1)
    finally:
        proc.terminate()
        try:
            proc.wait(10)
        except subprocess.TimeoutExpired:
            proc.kill()
        shutil.copy(os.path.join(rt, "shim.log"), os.path.join(outdir, cls + ".shim.log"))

    for trace, step in order:
        d = os.path.join(outdir, cls, trace)
        os.makedirs(d, exist_ok=True)
        atspi = os.path.join(d, "%02d.atspi" % step)
        with open(atspi, "wb") as f:
            f.write(kept[(trace, step)])
        subprocess.run([normalize, atspi, os.path.join(d, "%02d.vtree" % step)], check=True)
    print("identity-record %s: %d trees in %d traces" %
          (cls, len(order), len({t for t, _ in order})))
    shutil.rmtree(rt, ignore_errors=True)


if __name__ == "__main__":
    main()
