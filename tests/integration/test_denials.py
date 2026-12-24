# SPDX-License-Identifier: Apache-2.0
"""Component test of `denials.py`, the harvest's parser and its rulings.

Starts nothing: no core, no shim, no realm. It holds the two ways that check
could go green while saying nothing, a refusal the parser drops and a ruling
that covers more than it argues for. The harvest itself is
`landlock-denials.sh` over `test_real_a11y_confinement.py`, in CI.
"""

from __future__ import annotations

import contextlib
import io
import pathlib
import tempfile
import unittest

import denials
from denials import RULED_ON, Denial, judge, main, parse

#: Taken with strace 6.19 on Linux 7.0.0-48 from a process in a Landlock domain
#: of this policy's shape (2026-12-24), with the directory names and pids
#: replaced. The run's own directory held a comma, and `a/f` is named through a
#: descriptor, which is where a parser loses a path.
TRACE = """\
301 openat(AT_FDCWD</vitrin/home>, "/", O_RDONLY|O_NONBLOCK|O_CLOEXEC|O_DIRECTORY) = -1 EACCES (Permission denied)
301 unlinkat(10</run/vitrin/a,b>, "a/f", 0) = -1 EACCES (Permission denied)
301 renameat(10</run/vitrin/a,b>, "a/f", 10</run/vitrin/a,b>, "b/f") = -1 EACCES (Permission denied)
301 rename("/run/vitrin/a/f", "/run/vitrin/b/f") = -1 EACCES (Permission denied)
301 bind(11<socket:[498526114]>, {sa_family=AF_UNIX, sun_path="/run/vitrin/at-spi2-X1/socket"}, 31) = -1 EACCES (Permission denied)
301 openat(AT_FDCWD</vitrin/home>, "/proc/self/oom_score_adj", O_WRONLY|O_TRUNC|O_CLOEXEC) = -1 EACCES (Permission denied)
301 ioctl(12</dev/null>, TCGETS, 0x7ffe2b122d38) = -1 EACCES (Permission denied)
301 readlink("/proc/1/cwd", 0x7ffe2b122090, 4096) = -1 EACCES (Permission denied)
301 openat(AT_FDCWD</vitrin/home>, "/proc/17/environ", O_RDONLY|O_CLOEXEC) = -1 EACCES (Permission denied)
301 openat(AT_FDCWD</vitrin/home>, "/vitrin", O_RDONLY|O_NONBLOCK|O_CLOEXEC|O_DIRECTORY) = -1 EACCES (Permission denied)
301 mount("none", "/usr", "tmpfs", 0, NULL) = -1 EPERM (Operation not permitted)
301 openat(AT_FDCWD</vitrin/home>, "/vitrin/home/missing", O_RDONLY) = -1 ENOENT (No such file or directory)
301 --- SIGCHLD {si_signo=SIGCHLD, si_code=CLD_EXITED, si_pid=302, si_uid=1001} ---
"""

EXPECTED = {
    Denial("EACCES", "openat", "/"),
    Denial("EACCES", "unlinkat", "/run/vitrin/a,b/a/f"),
    Denial("EACCES", "renameat", "/run/vitrin/a,b/a/f"),
    Denial("EACCES", "renameat", "/run/vitrin/a,b/b/f"),
    Denial("EACCES", "rename", "/run/vitrin/a/f"),
    Denial("EACCES", "rename", "/run/vitrin/b/f"),
    Denial("EACCES", "bind", "/run/vitrin/at-spi2-X1/socket"),
    Denial("EACCES", "openat", "/proc/self/oom_score_adj"),
    Denial("EACCES", "ioctl", "/dev/null"),
    Denial("EACCES", "readlink", "/proc/PID/cwd"),
    Denial("EACCES", "openat", "/proc/PID/environ"),
    Denial("EACCES", "openat", "/vitrin"),
    Denial("EPERM", "mount", "none"),
    Denial("EPERM", "mount", "/usr"),
}

#: Two rows as `vitrind --print-seccomp` prints them.
TABLE = """\
vitrin-seccomp 1
row name=socket_family nr=41 errno=EAFNOSUPPORT class=Reachable-service lateral escape predicate=arg0-not-in shadow=yes
row name=ptrace nr=101 errno=EPERM class=Compromised shim predicate=always shadow=yes
"""

FIRST, LAST = (
    f'301 openat(AT_FDCWD</x>, "{path}", O_RDONLY) = -1 EACCES (Permission denied)\n'
    for path in denials.SENTINELS
)


def refusal(call: str, errno: str = "EACCES (Permission denied)") -> str:
    return f"301 {call} = -1 {errno}\n"


class Parsing(unittest.TestCase):
    def test_every_refusal_of_a_real_trace_is_read_with_its_path(self):
        self.assertEqual(parse(TRACE), EXPECTED)

    def test_argv_is_not_mistaken_for_the_program(self):
        line = refusal('execve("/etc/tool", ["tool", "/usr/lib"], 0x7ffe /* 43 vars */)')
        self.assertEqual(parse(line), {Denial("EACCES", "execve", "/etc/tool")})

    def test_an_at_call_of_an_unknown_shape_keeps_its_name(self):
        line = refusal('openat(0xffffff9c, "/srv/data", O_RDONLY)')
        self.assertEqual(parse(line), {Denial("EACCES", "openat", "/srv/data")})

    def test_a_pid_does_not_make_two_runs_differ(self):
        one = refusal('openat(AT_FDCWD</x>, "/proc/41/task/42/maps", O_RDONLY)')
        two = refusal('openat(AT_FDCWD</x>, "/proc/7/task/9/maps", O_RDONLY)')
        self.assertEqual(parse(one), parse(two))


class Judging(unittest.TestCase):
    def test_every_ruling_covers_something_the_kernel_really_answers(self):
        verdict = judge(TRACE, "", TABLE, [])
        self.assertEqual(verdict.unruled, set())
        self.assertEqual(set(verdict.ruled.values()), {r.name for r in RULED_ON})
        for ruling in RULED_ON:
            self.assertGreater(len(ruling.why), 100, ruling.name)

    def test_what_the_control_run_is_refused_too_is_not_the_rulesets(self):
        verdict = judge(TRACE, TRACE, TABLE, [])
        self.assertEqual((verdict.ruled, verdict.unruled), ({}, set()))
        self.assertEqual(verdict.also_without_landlock, EXPECTED)

    def test_a_refusal_on_data_is_never_covered(self):
        for call in (
            'openat(AT_FDCWD</x>, "/etc/fonts/fonts.conf", O_RDONLY)',
            'openat(AT_FDCWD</x>, "/run/vitrin/dconf/user", O_RDWR|O_CREAT, 0600)',
            'openat(AT_FDCWD</x>, "/run/user", O_RDONLY)',
            'openat(AT_FDCWD</x>, "/proc/self/maps", O_RDONLY)',
            'openat(AT_FDCWD</x>, "/proc/17/stat", O_RDONLY)',
            'openat(AT_FDCWD</x>, "/tmp", O_RDONLY|O_DIRECTORY)',
            'openat(AT_FDCWD</x>, "/dev/null", O_RDWR)',
            'mkdir("/run/vitrin/dconf", 0700)',
            'unlink("/vitrin/home/.cache/x")',
            'ioctl(9</dev/dri/renderD128>, DRM_IOCTL_VERSION, 0x7ffe)',
            'connect(9<socket:[1]>, {sa_family=AF_UNIX, sun_path="/run/vitrin/a11y-bus"}, 24)',
            'execve("/etc/tool", ["tool"], 0x7ffe /* 43 vars */)',
        ):
            with self.subTest(call):
                self.assertEqual(len(judge(refusal(call), "", TABLE, []).unruled), 1)

    def test_the_parents_of_a_bind_are_scaffolding_and_the_bind_is_not(self):
        bound = ["/home/u/pages", "/tmp/scratch"]
        for path, unruled in (
            ("/home/u", 0),
            ("/home", 0),
            ("/home/u/pages", 1),
            ("/srv", 1),
            ("/tmp", 1),
        ):
            line = refusal(f'openat(AT_FDCWD</x>, "{path}", O_RDONLY|O_DIRECTORY)')
            self.assertEqual(len(judge(line, "", TABLE, bound).unruled), unruled, path)

    def test_a_call_that_meets_the_deny_list_needs_a_ruling(self):
        vsock = refusal("socket(AF_VSOCK, SOCK_STREAM, 0)", "EAFNOSUPPORT (Address family ...)")
        # The filter is on in both runs, so the control cannot excuse it.
        verdict = judge(vsock, vsock, TABLE, [])
        self.assertEqual(verdict.unruled, {Denial("EAFNOSUPPORT", "socket", "socket_family")})
        # Another errno from the same syscall is not the filter's.
        other = refusal("socket(AF_INET, SOCK_RAW, 1)", "EPERM (Operation not permitted)")
        self.assertEqual(judge(other, other, TABLE, []).unruled, set())


class Verdicts(unittest.TestCase):
    def check(self, default: str, control: str, table: str = TABLE) -> int:
        with tempfile.TemporaryDirectory() as tmp:
            argv = ["check"]
            for flag, text in (("default", default), ("control", control), ("deny-list", table)):
                path = pathlib.Path(tmp) / flag
                path.write_text(text)
                argv += [f"--{flag}", str(path)]
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(
                io.StringIO()
            ):
                return main(argv)

    def test_exit_statuses(self):
        self.assertEqual(self.check(TRACE, ""), 0)
        unruled = refusal('openat(AT_FDCWD</x>, "/etc/hosts", O_RDONLY)')
        self.assertEqual(self.check(FIRST + unruled + LAST, ""), 1)

    def test_a_harvest_that_saw_nothing_is_not_a_pass(self):
        self.assertEqual(self.check("", ""), 2, "an empty trace")
        both = FIRST + LAST
        self.assertEqual(self.check(both, both), 2, "a control that lifted nothing")
        self.assertEqual(self.check(FIRST, ""), 2, "a tracer that died on the way")
        self.assertEqual(self.check(both, "", "vitrin-seccomp 1\n"), 2, "no deny-list")


class Names(unittest.TestCase):
    def test_every_row_that_is_not_its_own_syscall_is_translated(self):
        rows = denials.deny_list(TABLE)
        self.assertEqual(rows["socket"], ("socket_family", "EAFNOSUPPORT"))
        self.assertEqual(rows["ptrace"], ("ptrace", "EPERM"))

    def test_the_proc_knob_is_ruled_on_as_one_whoever_spells_it(self):
        for who in ("self", "17", "17/task/18"):
            line = refusal(f'openat(AT_FDCWD</x>, "/proc/{who}/oom_score_adj", O_WRONLY|O_TRUNC)')
            verdict = judge(line, "", TABLE, [])
            self.assertEqual(list(verdict.ruled.values()), ["proc-truncate"], who)


if __name__ == "__main__":
    unittest.main()
