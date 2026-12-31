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
whose marker names it and that was at least CUT_S old when the next marker
came: the tree as it stood just before the next step began.

WHY NOT SIMPLY THE LAST ONE. Firefox announces one task's changes one by one,
and the marker's is the last of them, so the shim can push a tree in between:
the nodes the next step removes are gone and the marker still names this step.
Until 2026-12-31 that dump was kept, and the corpus read as if the collector
lost nodes the page still had (row Cid, one step before the page removes it).
The recorder prints each step it dropped such a dump from.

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
LABEL = re.compile(rb' desc="t:')
LIMIT_S = float(os.environ.get("LIMIT", "400"))
#: A dump younger than this when the next step's marker shows is that step's.
CUT_S = 0.5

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

    seen = {}   # (trace, step) -> [(when it was first read, dump)], oldest first
    ended = {}  # (trace, step) -> when the marker after it was first read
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
                now = time.monotonic()
                if key not in seen and order:
                    ended.setdefault(order[-1], now)
                if key[0] == "end":
                    break
                if key[0] != "boot":
                    if key not in seen:
                        order.append(key)
                        seen[key] = []
                    if not seen[key] or seen[key][-1][1] != dump:
                        seen[key].append((now, dump))
            time.sleep(0.1)
    finally:
        proc.terminate()
        try:
            proc.wait(10)
        except subprocess.TimeoutExpired:
            proc.kill()
        shutil.copy(os.path.join(rt, "shim.log"), os.path.join(outdir, cls + ".shim.log"))

    kept = {}
    for key in order:
        old = [d for t, d in seen[key] if ended[key] - t >= CUT_S]
        if not old:
            sys.exit("identity-record %s: %s:%d has no dump older than %.1fs"
                     % (cls, key[0], key[1], CUT_S))
        kept[key] = old[-1]
        last = seen[key][-1][1]
        if last != kept[key]:
            print("identity-record %s: %s:%d dropped the next step's start, %d labelled nodes "
                  "for %d" % (cls, key[0], key[1], len(LABEL.findall(last)),
                              len(LABEL.findall(kept[key]))))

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
