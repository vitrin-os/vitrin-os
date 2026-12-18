# SPDX-License-Identifier: Apache-2.0
"""PRD Doc 2 §18 steps 4-5: the document and the running code are one text (P2.3.6).

``examples/prd-18/steps_4_5.py`` carries the PRD's steps 4 and 5 between two
marker comments. This test cuts the same lines out of docs/PRD.md's code block
(from the line that starts ``# 4.`` up to the line that starts ``# 6.``) and
requires the two to be equal once the example's function-body indentation is
removed and the trailing blank lines are dropped. Either side edited alone
fails here, which is the plan's "a divergence between document and running
code fails the build in whichever direction it happens".

It also executes the example's lines against the mock core, so the block is
running code and not only text: the PRD's names resolve, ``obs.tree`` and
``obs.epoch`` exist on what ``grant.observe()`` returns, and a stale act takes
the ``except`` branch. The real chain runs it in ★P2.3.7's gate.
"""

from __future__ import annotations

import importlib.util
import pathlib
import textwrap

import flows
from vectors import frame, u32
from vitrin_os import connect
from vitrin_os.messages import encode_capture_frame, encode_observe_tree, encode_sync

REPO = pathlib.Path(__file__).resolve().parents[3]
PRD = REPO / "docs" / "PRD.md"
EXAMPLE = REPO / "examples" / "prd-18" / "steps_4_5.py"
BEGIN = "# --- PRD Doc 2 §18 steps 4-5, verbatim ---"
END = "# --- end verbatim ---"


def prd_block() -> str:
    lines = PRD.read_text(encoding="utf-8").splitlines()
    head = lines.index("## 18. API sketch — example agent session (pseudocode)")
    start = next(i for i in range(head, len(lines)) if lines[i].startswith("# 4."))
    stop = next(i for i in range(start, len(lines)) if lines[i].startswith("# 6."))
    return "\n".join(lines[start:stop]).rstrip("\n") + "\n"


def example_block() -> str:
    lines = EXAMPLE.read_text(encoding="utf-8").splitlines()
    begin = next(i for i, l in enumerate(lines) if l.strip() == BEGIN)
    end = next(i for i, l in enumerate(lines) if l.strip() == END)
    return textwrap.dedent("\n".join(lines[begin + 1 : end])).rstrip("\n") + "\n"


def test_the_example_carries_prd_18_steps_4_5_verbatim() -> None:
    prd, ex = prd_block(), example_block()
    assert prd.startswith("# 4. Observe") and "StaleEpoch" in prd, prd
    assert ex == prd, (
        "examples/prd-18/steps_4_5.py and docs/PRD.md §18 steps 4-5 differ; edit both "
        f"together.\n--- PRD ---\n{prd}--- example ---\n{ex}"
    )


def _steps_4_5():
    spec = importlib.util.spec_from_file_location("prd_18_steps_4_5", EXAMPLE)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module.steps_4_5


def search_button_tree() -> tuple[bytes, int]:
    """One button named "Search", as 12-semantic-nodes.md's worked payload
    lays one out (that page's "OK" button, renamed): its bytes and its id."""
    name = b"Search"
    record = (
        u32(1) + u32(18) + u32(1)  # id 1, role button (18), has bounds
        + u32(10) + u32(20) + u32(80) + u32(30)  # x, y, width, height
        + u32(0) + u32(0)  # no states, no children
        + u32(1) + u32(1) + u32(len(name)) + name  # one property: name (1)
    )
    header = bytes.fromhex("56545245" "01000000") + u32(1) + u32(1)  # 1 node, root 1
    return header + u32(len(record)) + record, 1


def _tree_reply(version: int, payload: bytes) -> list[tuple]:
    return [("send_memfd", flows.tree_ready_frame(size=len(payload), version=version), payload)]


def test_the_steps_run_and_a_stale_act_takes_the_except_branch(server) -> None:
    payload, search_id = search_button_tree()
    capture = [
        ("expect", encode_capture_frame(flows.VIEW_ID)),
        ("send_memfd", flows.frame_ready_frame(width=1, height=1, stride=4), b"\x00" * 4),
    ]
    server.run(
        [
            *flows.granted_steps(),
            *capture,
            ("expect", encode_observe_tree(flows.VIEW_ID, since_version=0, options=0)),
            *_tree_reply(41, payload),
            ("expect", frame(flows.POINTER_ID, 3, u32(search_id) + u32(41))),
            ("expect", encode_sync(1)),
            ("send", frame(flows.GRANT_ID, 2, u32(2) + u32(search_id) + u32(43) + u32(0))),
            ("send", flows.done_frame(1)),
            *capture,
        ]
    )
    conn = connect(server.path, identity=flows.IDENTITY, credential_type=flows.CREDENTIAL_TYPE,
                   credential=flows.CREDENTIAL, timeout=5.0)
    grant = conn.request_grant().await_consent()
    obs, node = _steps_4_5()(grant)
    assert node.id == search_id and node.name == "Search"
    # The except branch re-observed: obs is a new frame, its tree not yet read.
    assert obs._tree_obs is None
    conn.close()
