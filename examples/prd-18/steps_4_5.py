# SPDX-License-Identifier: Apache-2.0
"""PRD Doc 2 §18, steps 4 and 5, as running code: the epoch API's reference client.

The PRD's API sketch (docs/PRD.md, "API sketch — example agent session") is
pseudocode. Steps 4 and 5 are the part of it that P2.3.6 makes real: observe a
frame, a semantic tree and its epoch; find a button; act on it under
compare-and-swap, and re-observe when the target changed. The lines between
the two marker comments below are those steps **verbatim**, character for
character once the function body's indentation is removed, and
sdk/python/tests/test_prd_18.py holds them to the PRD's own code block: a
change to either side alone fails the build, in whichever direction it
happens.

The function runs against the real chain inside ★P2.3.7's gate
(tests/integration/test_real_epoch_cas.py), on a page with a button named
"Search", and the gate reads the page to see the press land. What the lines
rely on:

- ``grant.observe()`` returns the frame, and ``obs.tree`` / ``obs.epoch`` are
  the semantic tree observed on first read and its version
  (:class:`vitrin_os.Frame`);
- ``grant.actuate(click(node.id), expected_epoch = obs.epoch)`` is one
  node-addressed act, performed only if the node is still as observed, and
  :class:`vitrin_os.StaleEpoch` is what the core answers when it is not;
- the SDK does not retry: the ``except`` branch is the agent's, as written,
  and it re-observes and stops there.

Run it as ``steps_4_5(grant)`` with a grant holding ``observe`` and
``actuate.pointer`` on a realm whose page has that button. It returns the
last observation and the node it found.
"""

from __future__ import annotations

from vitrin_os import StaleEpoch, click


def steps_4_5(grant):
    """Run PRD Doc 2 §18 steps 4-5 on ``grant``; return ``(obs, node)``."""
    # --- PRD Doc 2 §18 steps 4-5, verbatim ---
    # 4. Observe: get frame + semantic tree + epoch (KB diff, not MB screenshot)
    obs  = grant.observe()         # obs.tree, obs.epoch
    node = obs.tree.find(role="button", name="Search")

    # 5. Act with compare-and-swap on the observed epoch
    try:
        grant.actuate(click(node.id), expected_epoch = obs.epoch)
    except StaleEpoch:
        obs = grant.observe()      # target changed since observation; re-observe & retry
    # --- end verbatim ---
    return obs, node
