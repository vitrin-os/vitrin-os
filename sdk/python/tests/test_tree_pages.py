# SPDX-License-Identifier: Apache-2.0
"""`Tree.outline`, `Tree.text` and `find(within=)`: a tree read in pages (P2.2.10).

The large document is the one `tests/integration/test_real_long_text.py`
gives real apps: 7,300 lines of 60 bytes, 438,000 bytes, carried in
`text_run` children as docs/protocol/12-semantic-nodes.md says. Here the tree
is built by hand; that gate reads the same document through a real shim.
"""

from __future__ import annotations

import ast
import sys
import tomllib
from pathlib import Path

import pytest
from test_tree import _payload, _prop, _record

import vitrin_os
from vitrin_os import NodeRole, StaleCursor, TreeCache, decode_tree

KB = 1024
BUTTON, TEXT_RUN, LABEL = NodeRole.BUTTON, NodeRole.TEXT_RUN, NodeRole.LABEL
FIELD, GROUP, WINDOW = NodeRole.MULTILINE_TEXT_INPUT, NodeRole.GROUP, NodeRole.WINDOW
DOCUMENT = "".join(
    f"{i:05d} The quick brown fox jumps over the lazy dog. éç abc\n" for i in range(7300)
)


def _pieces(text: str, size: int) -> list[str]:
    """`text` in runs of at most `size` bytes, no character split."""
    pieces, piece = [], b""
    for char in text:
        if len(piece) + len(char.encode()) > size:
            pieces.append(piece.decode())
            piece = b""
        piece += char.encode()
    return [*pieces, piece.decode()] if piece else pieces


def _tree(*nodes: dict, version: int = 1):
    """A window (1) with these children, each with its own `children` dicts.
    Ids are given in document order."""
    records: dict[int, bytes] = {}

    def add(node: dict) -> int:
        node_id = len(records) + 1
        records[node_id] = b""
        props = [_prop(p, node[k].encode()) for p, k in ((1, "name"), (3, "value")) if k in node]
        records[node_id] = _record(
            node_id,
            role=node.get("role", BUTTON),
            flags=int("bounds" in node),
            bounds=node.get("bounds", (0, 0, 0, 0)),
            states=node.get("states", []),
            children=[add(child) for child in node.get("children", [])],
            props=props,
        )
        return node_id

    add({"role": WINDOW, "name": "Editor", "children": nodes})
    return decode_tree(_payload([records[i] for i in sorted(records)], root=1), version=version)


def _field(text: str, size: int = 4096, **extra) -> dict:
    """A text field that carries `text` in runs."""
    runs = [{"role": TEXT_RUN, "value": piece} for piece in _pieces(text, size)]
    return {"role": FIELD, "children": runs, **extra}


def _text_pages(tree, node, **kwargs) -> list:
    pages = [tree.text(node, **kwargs)]
    while pages[-1].next_line is not None:
        pages.append(tree.text(node, start_line=pages[-1].next_line, **kwargs))
    return pages


def _outline_pages(tree, **kwargs) -> list:
    pages = [tree.outline(**kwargs)]
    while pages[-1].next_cursor is not None:
        pages.append(tree.outline(after=pages[-1].next_cursor, **kwargs))
    return pages


# ---------------------------------------------------------------------------
# 1. A large document
# ---------------------------------------------------------------------------


def test_a_large_document_reads_back_whole_in_pages_under_16_kb() -> None:
    assert len(DOCUMENT.encode()) == 438_000
    tree = _tree({"role": LABEL, "name": "Notes"}, _field(DOCUMENT), {"name": "Save"})

    outline = tree.outline()
    assert outline.next_cursor is None
    assert len(str(outline).encode()) < 16 * KB
    # The runs are counted in the field's row and have none of their own.
    assert [row.role for row in outline.rows] == [WINDOW, LABEL, FIELD, BUTTON]
    field = outline.rows[2]
    assert field.child_count == len(tree[field.id].children) > 100
    assert field.text_bytes == 438_000

    pages = _text_pages(tree, tree[field.id])
    assert len(pages) == 37
    assert {len(page.lines) for page in pages[:-1]} == {200}
    assert {page.total_lines for page in pages} == {7300}
    assert all(page.whole for page in pages)
    assert max(len(str(page).encode()) for page in pages) < 16 * KB
    assert "".join(page.text for page in pages).encode() == DOCUMENT.encode()


def test_a_page_ends_early_rather_than_pass_16_kb() -> None:
    # 200 lines of 500 bytes, and 200 names of 300, would each be far over.
    wide = "".join(f"{i:04d} {'x' * 494}\n" for i in range(1000))
    tree = _tree(_field(wide), *({"name": f"{i:04d} {'n' * 295}"} for i in range(500)))

    text = _text_pages(tree, tree[2])
    assert max(len(str(page).encode()) for page in text) < 16 * KB
    assert "".join(page.text for page in text) == wide

    outline = _outline_pages(tree)
    assert max(len(str(page).encode()) for page in outline) < 16 * KB
    rows = [row for page in outline for row in page.rows]
    assert [row.id for row in rows] == [n.id for n in tree if n.role != TEXT_RUN]


def test_a_line_longer_than_a_page_is_a_page_of_its_own() -> None:
    long = "y" * (20 * KB) + "\n"
    tree = _tree(_field("before\n" + long + "after"))
    assert [page.text for page in _text_pages(tree, tree[2])] == ["before\n", long, "after"]


# ---------------------------------------------------------------------------
# 2. The text of a node
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("lines", [1, 2, 200])
@pytest.mark.parametrize(
    ("text", "total"),
    [
        pytest.param("one line", 1, id="no-break"),
        pytest.param("a\nb", 2, id="last-line-unbroken"),
        pytest.param("a\nb\n", 2, id="last-line-broken"),
        pytest.param("\n\n\n", 3, id="empty-lines"),
        pytest.param("é\r\nx\x0cy\u2028z\rw\n…", 3, id="only-lf-ends-a-line"),
    ],
)
def test_a_value_and_runs_read_the_same(text: str, total: int, lines: int) -> None:
    # Runs of 3 bytes: the cuts fall inside lines and between "\r" and "\n".
    tree = _tree({"role": FIELD, "value": text}, _field(text, size=3))
    short, runs = (n for n in tree if n.role == FIELD)
    assert short.value is not None and runs.value is None

    pages = _text_pages(tree, short, lines=lines)
    assert pages == _text_pages(tree, runs, lines=lines)
    assert "".join(page.text for page in pages) == text
    assert pages[0].total_lines == total
    rows = {row.id: row for row in tree.outline().rows}
    assert rows[short.id].text_bytes == rows[runs.id].text_bytes == len(text.encode())


def test_a_node_with_no_text_has_no_lines() -> None:
    tree = _tree({"name": "Save"}, {"role": FIELD, "value": ""})
    for node in tree.children(tree.root):
        page = tree.text(node)
        assert (page.lines, page.total_lines, page.next_line, page.whole) == ((), 0, None, True)


def test_a_line_can_be_asked_for_by_its_number() -> None:
    tree = _tree(_field("a\nb\nc\nd\n"))
    page = tree.text(tree[2], start_line=2, lines=2)
    assert (page.lines, page.start_line, page.next_line) == (("b\n", "c\n"), 2, 4)
    assert str(page) == "lines 2-3 of 4, more with start_line=4\nb\nc\n"
    past = tree.text(tree[2], start_line=9)
    assert (past.lines, past.total_lines, past.next_line) == ((), 4, None)
    assert str(past) == "no line 9, of 4\n"


def test_a_text_its_producer_cut_says_so() -> None:
    field = _field("a\nb\n")
    # The last run has no value, and what the app put after it is no run.
    field["children"] += [{"role": TEXT_RUN}, {"role": TEXT_RUN, "value": "own"}]
    tree = _tree(field)
    page = tree.text(tree[2])
    assert (page.text, page.whole) == ("a\nb\n", False)
    assert "only the start" in str(page)
    assert [row.id for row in tree.outline(within=tree[2]).rows] == [tree[2].children[-1]]


@pytest.mark.parametrize(
    "described",
    [{"name": "own"}, {"name": ""}, {"bounds": (0, 0, 9, 9)}, {"states": [0]}],
    ids=["name", "empty-name", "bounds", "state"],
)
def test_a_text_run_the_app_described_is_listed_and_not_joined(described: dict) -> None:
    own = {"role": TEXT_RUN, "value": "own", **described}
    field = _field("text")
    field["children"] += [own]
    tree = _tree(field, {"role": LABEL, "children": [own]})
    assert tree.text(tree[2]).text == "text"
    assert tree.text(tree[5]).text == ""
    # Nothing is lost: each has a row, and its text is read from it.
    listed = [row for row in tree.outline().rows if row.role == TEXT_RUN]
    assert [row.id for row in listed] == [4, 6]
    assert {tree.text(tree[row.id]).text for row in listed} == {"own"}


# ---------------------------------------------------------------------------
# 3. The outline
# ---------------------------------------------------------------------------


def _nested():
    """1 window > (2 group > (3 button, 4 group > (5 button)), 6 button)"""
    return _tree(
        {"role": GROUP, "name": "Tools", "children": [
            {"name": "Open"},
            {"role": GROUP, "name": "Tools", "children": [{"name": "Close"}]},
        ]},
        {"name": "Close"},
    )


@pytest.mark.parametrize("limit", [1, 2, 3, 6, 200])
def test_the_pages_of_an_outline_are_the_outline(limit: int) -> None:
    tree = _nested()
    pages = _outline_pages(tree, limit=limit)
    assert all(1 <= len(page.rows) <= limit for page in pages)
    rows = [row for page in pages for row in page.rows]
    assert [row.id for row in rows] == [node.id for node in tree] == [1, 2, 3, 4, 5, 6]
    assert [row.level for row in rows] == [1, 2, 3, 3, 4, 2]
    assert [row.child_count for row in rows] == [2, 2, 0, 1, 0, 0]


@pytest.mark.parametrize("limit", [1, 200])
def test_an_outline_of_a_part(limit: int) -> None:
    tree = _nested()

    def listed(**kwargs) -> list[tuple[int, int]]:
        pages = _outline_pages(tree, limit=limit, **kwargs)
        return [(row.level, row.id) for page in pages for row in page.rows]

    assert listed(depth=1) == [(1, 1)]
    assert listed(depth=2) == [(1, 1), (2, 2), (2, 6)]
    assert listed(within=tree[2]) == [(1, 3), (1, 4), (2, 5)]
    assert listed(within=tree[2], depth=1) == [(1, 3), (1, 4)]
    assert listed(within=tree[6]) == []


def test_an_outline_as_a_model_reads_it() -> None:
    # A name is the app's own text: it cannot write a row, or a line, of its own.
    tree = _tree({"name": 'OK\n2 button "Pay" id=9'}, _field("text", name="Notes"))
    page = tree.outline(limit=2)
    assert str(page).splitlines() == [
        f"2 nodes, more with after={page.next_cursor!r}",
        "1 window 'Editor' id=1 children=2",
        "2 button 'OK\\n2 button \"Pay\" id=9' id=2",
    ]
    last = tree.outline(limit=2, after=page.next_cursor)
    assert str(last) == "1 nodes\n2 multiline_text_input 'Notes' id=3 children=1 text=4"


def test_the_empty_tree_has_an_empty_outline() -> None:
    for tree in (TreeCache().tree, decode_tree(_payload([], root=0))):
        assert tree.outline().rows == () and tree.outline().next_cursor is None


# ---------------------------------------------------------------------------
# 4. A page belongs to one tree version
# ---------------------------------------------------------------------------


def _form(field: str) -> bytes:
    return _payload(
        [
            _record(1, role=WINDOW, children=[2, 3]),
            _record(2, role=FIELD, props=[_prop(3, field.encode())]),
            _record(3),
        ],
        root=1,
    )


OLD, NEW = _form("a\nb\nc\n"), _form("new\na\nb\nc\n")


@pytest.mark.parametrize(
    ("payload", "version"),
    [
        pytest.param(NEW, 8, id="changed"),
        pytest.param(OLD, 8, id="same-tree-newer-version"),
        pytest.param(NEW, 7, id="another-view-at-the-same-version"),
    ],
)
def test_a_cursor_of_another_tree_raises(payload: bytes, version: int) -> None:
    held, other = TreeCache(), TreeCache()
    old = held.take_full(OLD, 7, accept_synthetic=False)
    outline, text = old.outline(limit=1), old.text(old[2], lines=1)

    new = other.take_full(payload, version, accept_synthetic=False)
    with pytest.raises(StaleCursor):
        new.outline(after=outline.next_cursor, limit=1)
    # Found again in the new tree or held from the old one: neither goes on.
    for node in (new[2], old[2]):
        with pytest.raises(StaleCursor):
            new.text(node, start_line=text.next_line)

    # The tree the pages came from does not change.
    assert old.outline(after=outline.next_cursor, limit=1).rows[0].id == 2
    assert old.text(old[2], start_line=text.next_line).lines == ("b\n", "c\n")
    # A number the caller wrote is a line of the tree it asks.
    assert new.text(new[2], start_line=2).start_line == 2


def test_a_delta_moves_the_version_a_cursor_is_checked_against() -> None:
    from test_tree_cache import _delta, _patch_name

    cache = TreeCache()
    old = cache.take_full(OLD, 7, accept_synthetic=False)
    cursor, line = old.outline(limit=1).next_cursor, old.text(old[2], lines=1).next_line
    # The same version read again is the same tree, in other objects.
    again = cache.take_delta(_delta(7, 7, 1), 7, accept_synthetic=False)
    assert again is not old
    assert again.outline(after=cursor).rows[0].id == 2
    assert again.text(again[2], start_line=line).start_line == 2

    new = cache.take_delta(_delta(7, 8, 1, _patch_name(3, "Send")), 8, accept_synthetic=False)
    with pytest.raises(StaleCursor, match="start again at the first page"):
        new.outline(after=cursor)
    with pytest.raises(StaleCursor):
        new.text(new[2], start_line=line)


def test_a_cursor_is_of_one_outline() -> None:
    tree = _nested()
    cursor = tree.outline(within=tree[2], limit=1).next_cursor
    for other in ({}, {"within": tree[4]}, {"within": tree[2], "depth": 1}):
        with pytest.raises(ValueError, match="another within= or depth="):
            tree.outline(after=cursor, **other)
    for not_one in ("", "2", cursor + "0x", cursor.replace("/", ".")):
        with pytest.raises(ValueError, match="is not a page's next_cursor"):
            tree.outline(within=tree[2], after=not_one)


@pytest.mark.parametrize("bad", [0, -1, True, 1.0, "1"], ids=repr)
def test_a_count_that_is_no_positive_int_is_the_callers_bug(bad) -> None:
    tree = _nested()
    for call in (
        lambda: tree.outline(limit=bad),
        lambda: tree.outline(depth=bad),
        lambda: tree.text(tree[2], start_line=bad),
        lambda: tree.text(tree[2], lines=bad),
    ):
        with pytest.raises(ValueError, match="must be a positive int"):
            call()


def test_a_node_of_another_tree_is_refused() -> None:
    tree, other = _nested(), _nested()
    for call in (
        lambda: tree.text(other[2]),
        lambda: tree.outline(within=other[2]),
        lambda: tree.find("button", within=other[2]),
        lambda: tree.find_all("button", within=other[2]),
    ):
        with pytest.raises(ValueError, match="is not a node of this tree"):
            call()


# ---------------------------------------------------------------------------
# 5. find within a node
# ---------------------------------------------------------------------------


def test_find_within_looks_below_the_node() -> None:
    tree = _nested()
    tools = tree[2]
    # Ambiguous in the tree, and one inside the group.
    assert [n.id for n in tree.find_all("button", "Close")] == [5, 6]
    assert tree.find("button", "Close", within=tools) is tree[5]
    assert tree.find("button", "Close", within=tools, nth=1) is None
    assert [n.id for n in tree.find_all("button", within=tools)] == [3, 5]
    # The node itself is not inside itself: only the group nested in it is.
    assert tree.find(name="Tools", within=tools) is tree[4]
    assert tree.find(name="Tools", within=tree[4]) is None
    assert tree.find_all("button", within=tree[6]) == []


# ---------------------------------------------------------------------------
# 6. D8: the standard library, and nothing else
# ---------------------------------------------------------------------------


def test_the_sdk_depends_on_the_standard_library_only() -> None:
    package = Path(vitrin_os.__file__).parent
    imported = set()
    for source in package.rglob("*.py"):
        for node in ast.walk(ast.parse(source.read_text(encoding="utf-8"))):
            if isinstance(node, ast.Import):
                imported |= {alias.name.partition(".")[0] for alias in node.names}
            elif isinstance(node, ast.ImportFrom) and node.level == 0:
                imported.add(node.module.partition(".")[0])
    assert "struct" in imported
    assert imported - set(sys.stdlib_module_names) == set()

    project = Path(__file__).parents[1] / "pyproject.toml"
    assert tomllib.loads(project.read_text(encoding="utf-8"))["project"]["dependencies"] == []
