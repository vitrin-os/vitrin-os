# SPDX-License-Identifier: Apache-2.0
"""The semantic tree's enums in `vitrin_os.protocol`, pinned to the IDL.

Same design as `test_verb_parity.py`, for the same reason (D8): the SDK's
`NodeRole`, `NodeState`, `NodeProperty`, `TreeFormat`, `TreeFlags`,
`ObserveOptions` and `RowsFailure` are transcriptions, and nothing else notices when the IDL
appends an entry they do not have. A role the SDK lacks is worse than a
missing name: `decode_tree` rejects a payload carrying a role it does not
know, so a stale `NodeRole` would turn every tree with the new role into
`MalformedTree`. This module asserts the transcription and the IDL agree,
both ways, and demonstrates that it goes red when they do not.

Skipped when the IDL is not on disk (an installed sdist, not a repo tree).
"""

from __future__ import annotations

import enum
import xml.etree.ElementTree as ET
from pathlib import Path

import pytest

from vitrin_os import protocol

IDL = Path(__file__).resolve().parents[3] / "protocol" / "vitrin-v0.xml"

pytestmark = [
    pytest.mark.capability("idl"),
    pytest.mark.skipif(
        not IDL.is_file(), reason=f"IDL not present at {IDL} (not a repo checkout)"
    ),
]

# IDL enum on vitrin_view -> the SDK's transcription.
PAIRS: dict[str, type[enum.Enum]] = {
    "node_role": protocol.NodeRole,
    "node_state": protocol.NodeState,
    "node_property": protocol.NodeProperty,
    "tree_format": protocol.TreeFormat,
    "tree_flags": protocol.TreeFlags,
    "observe_options": protocol.ObserveOptions,
    "rows_failure": protocol.RowsFailure,
}


def _entries(root: ET.Element, name: str) -> dict[str, int]:
    found = root.find(f".//interface[@name='vitrin_view']/enum[@name='{name}']")
    assert found is not None, f"no vitrin_view.{name} in the IDL"
    entries = {e.get("name").upper(): int(e.get("value"), 0) for e in found.findall("entry")}
    assert entries, f"vitrin_view.{name} has no entries"
    return entries


def _check(root: ET.Element, name: str) -> None:
    sdk = {member.name: int(member.value) for member in PAIRS[name]}
    assert sdk == _entries(root, name)


@pytest.mark.parametrize("name", sorted(PAIRS))
def test_transcription_matches_the_idl(name: str) -> None:
    _check(ET.parse(IDL).getroot(), name)


def test_the_role_vocabulary_is_the_pinned_one() -> None:
    """182 roles, 0 to 181, in order: what the schema page states."""
    values = [int(m) for m in protocol.NodeRole]
    assert values == list(range(182))
    assert protocol.NodeRole.UNKNOWN == 0 and protocol.NodeRole.TERMINAL == 181


def test_the_masks_cover_exactly_the_defined_bits() -> None:
    root = ET.parse(IDL).getroot()
    flags = 0
    for value in _entries(root, "tree_flags").values():
        flags |= value
    options = 0
    for value in _entries(root, "observe_options").values():
        options |= value
    assert protocol.TREE_FLAGS_MASK == flags
    assert protocol.OBSERVE_OPTIONS_MASK == options


def _idl_with_one_more(name: str) -> ET.Element:
    """The real IDL, with an entry appended to ``name`` the SDK lacks."""
    root = ET.parse(IDL).getroot()
    found = root.find(f".//interface[@name='vitrin_view']/enum[@name='{name}']")
    values = [int(e.get("value"), 0) for e in found.findall("entry")]
    bitfield = found.get("bitfield") == "true"
    if bitfield:
        new = max(values) << 1
    else:
        # The next derived-range value: what a later AccessKit pin appends.
        new = max(v for v in values if v < 0x8000) + 1
    ET.SubElement(
        found,
        "entry",
        name="parity_probe",
        value=str(new),
        summary="appended by test_semantic_parity.py; never in the real IDL",
    )
    return root


@pytest.mark.parametrize("name", sorted(PAIRS))
def test_an_appended_entry_turns_the_check_red(name: str) -> None:
    _check(ET.parse(IDL).getroot(), name)  # green first, or red means nothing
    with pytest.raises(AssertionError):
        _check(_idl_with_one_more(name), name)
