# SPDX-License-Identifier: Apache-2.0
"""How `Core.entries` reads a flight recorder that is still being written.

**A test of the harness, not of the core**: nothing is booted. The core appends
each line with one write(2), but a reader can see that write stop at a page
boundary, and main's CI went red on exactly that (run 52652456516): two gates
read the journal while the core was recording the end of a connection.
"""

from __future__ import annotations

import json
import pathlib
import tempfile
import unittest

from harness import Core

WHOLE = b'{"seq":1,"kind":"run_started"}\n{"seq":2,"kind":"use_decision"}\n'
HALF = '{"seq":3,"kind":"grant_revoked","by":"José"}\n'.encode()


class Process:
    """As much of a `Popen` as `entries` asks: has it ended?"""

    def __init__(self) -> None:
        self.returncode: int | None = None

    def poll(self) -> int | None:
        return self.returncode


class JournalReader(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory(prefix="vitrin-it-")
        self.addCleanup(folder.cleanup)
        # Without `__init__`, which boots a core.
        self.core = Core.__new__(Core)
        self.core.recorder = pathlib.Path(folder.name) / "flight.jsonl"
        self.core.proc = Process()
        self.core._entries = None

    def test_a_line_still_being_written_is_left_for_the_next_read(self):
        # Every place the write can stop at, the middle of "é" included.
        for cut in range(1, len(HALF)):
            with self.subTest(cut=cut):
                self.core.recorder.write_bytes(WHOLE + HALF[:cut])
                self.assertEqual(self.core.kinds(), ["run_started", "use_decision"])
        self.core.recorder.write_bytes(WHOLE + HALF)
        self.assertEqual(self.core.kinds(), ["run_started", "use_decision", "grant_revoked"])

    def test_a_broken_line_before_the_last_newline_is_an_error(self):
        self.core.recorder.write_bytes(HALF[:20] + b"\n" + WHOLE)
        with self.assertRaises(json.JSONDecodeError):
            self.core.entries()

    def test_a_line_the_core_never_finished_is_an_error_once_it_has_ended(self):
        self.core.recorder.write_bytes(WHOLE + HALF[:20])
        self.core.proc.returncode = 0
        with self.assertRaises(json.JSONDecodeError):
            self.core.entries()

    def test_only_what_was_read_after_the_end_is_kept(self):
        self.core.recorder.write_bytes(WHOLE)
        self.core.entries()
        self.core.recorder.write_bytes(WHOLE + HALF)
        self.core.proc.returncode = 0
        self.assertEqual(self.core.kinds()[-1], "grant_revoked")
        self.core.recorder.unlink()
        self.assertEqual(self.core.kinds()[-1], "grant_revoked")


if __name__ == "__main__":
    unittest.main()
