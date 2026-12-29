# SPDX-License-Identifier: Apache-2.0
"""Node-addressed acts for :meth:`Grant.actuate <vitrin_os.client.Grant.actuate>`.

PRD Doc 2 §18 step 5 spells the call ``grant.actuate(click(node.id),
expected_epoch = obs.epoch)``; these are its ``click``. Each act names a node
of an observed semantic tree by its core-owned id, and is sent as the
version-2 sibling request on its facet: ``click_node`` and ``reveal_node`` on
the pointer facet, ``type_into`` on the text facet. All are performed only under
compare-and-swap on the epoch the node was observed at (P2.3.2), so a target
that moved, changed, or is mid-animation is answered
:class:`~vitrin_os.errors.StaleEpoch` and nothing is delivered.

They are plain values: building one sends nothing.

``reveal`` asks the app to scroll the node into view and learns nothing of
what came of it. :meth:`Grant.reveal <vitrin_os.client.Grant.reveal>` asks,
waits for the node's new bounds and turns the wheel when they do not come;
:meth:`Grant.click <vitrin_os.client.Grant.click>` does that first for a node
that is out of view, and then clicks it.
"""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class Click:
    """A primary-button click on node ``node_id``, at its centre in the view."""

    node_id: int


@dataclass(frozen=True)
class TypeInto:
    """``text`` delivered to node ``node_id``, which must hold focus."""

    node_id: int
    text: str


@dataclass(frozen=True)
class Reveal:
    """A request to the app to scroll node ``node_id`` into view."""

    node_id: int


NodeAct = Click | TypeInto | Reveal


def click(node_id: int) -> Click:
    """A click on one node (``vitrin_actuator_pointer.click_node``)."""
    return Click(node_id)


def type_into(node_id: int, text: str) -> TypeInto:
    """Text into one focused node (``vitrin_actuator_text.type_into``)."""
    return TypeInto(node_id, text)


def reveal(node_id: int) -> Reveal:
    """An ask to show one node (``vitrin_actuator_pointer.reveal_node``)."""
    return Reveal(node_id)
