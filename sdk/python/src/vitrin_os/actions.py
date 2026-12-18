# SPDX-License-Identifier: Apache-2.0
"""Node-addressed acts for :meth:`Grant.actuate <vitrin_os.client.Grant.actuate>`.

PRD Doc 2 §18 step 5 spells the call ``grant.actuate(click(node.id),
expected_epoch = obs.epoch)``; these are its ``click``. Each act names a node
of an observed semantic tree by its core-owned id, and is sent as the
version-2 sibling request on its facet: ``click_node`` on the pointer facet,
``type_into`` on the text facet. Both are performed only under
compare-and-swap on the epoch the node was observed at (P2.3.2), so a target
that moved, changed, or is mid-animation is answered
:class:`~vitrin_os.errors.StaleEpoch` and nothing is delivered.

They are plain values: building one sends nothing.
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


NodeAct = Click | TypeInto


def click(node_id: int) -> Click:
    """A click on one node (``vitrin_actuator_pointer.click_node``)."""
    return Click(node_id)


def type_into(node_id: int, text: str) -> TypeInto:
    """Text into one focused node (``vitrin_actuator_text.type_into``)."""
    return TypeInto(node_id, text)
