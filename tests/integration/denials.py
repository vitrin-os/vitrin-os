# SPDX-License-Identifier: Apache-2.0
"""What a realm was refused, read out of a tracer's log, and who has ruled on it.

The parsing half of `landlock-denials.sh`, and the check P2.6.12 (issue #336)
adds to it. "Neither confinement policy needs widening" is a claim about what
real apps reached for and did not get. So every refusal the policies are
responsible for has to be on :data:`RULED_ON`, with the reason it stays
refused. One that is not there fails the check, and somebody has to decide:
either it is deliberate and gets a ruling here, or the policy has to open up,
and then it gets a named row in `crates/vitrin-realm-init/src/widening.rs`.

    python3 denials.py parse TRACE                     # errno, syscall, path
    python3 denials.py syscalls DENY-LIST              # what strace has to trace
    python3 denials.py check --default A --control B --deny-list C [--bound DIR]

`check` takes two traces of one workload: the shipped default, and
`--landlock=off`. What only the first one holds is the ruleset's doing. The
seccomp filter is on in both, so its refusals are found another way: a syscall
the table denies (`vitrind --print-seccomp`), answered with the errno its row
promises.

Not a `test_*.py` module: `test_denials.py` tests it.
"""

from __future__ import annotations

import argparse
import dataclasses
import pathlib
import re
import sys

#: One line of `strace -f -y -e status=failed`: pid, call, arguments, errno.
LINE = re.compile(r"^\d+(?:<[^>]*>)?\s+([a-z_0-9]+)\((.*)\)\s+= -1 ([A-Z0-9]+) ")

#: A quoted argument. strace writes a quote inside one as `\"`.
QUOTED = re.compile(r'"((?:[^"\\]|\\.)*)"')

#: A descriptor or `AT_FDCWD` as `-y` prints it, `5</etc>`. strace escapes a
#: `<` or `>` inside the path itself.
AT = re.compile(r"(?:\d+|AT_FDCWD)<(/[^<>]*)")

#: The same, followed by the name it is the directory of.
AT_NAME = re.compile(r'((?:\d+|AT_FDCWD)(?:<[^>]*>)?), "((?:[^"\\]|\\.)*)"')

#: Syscalls whose path arguments come as (directory descriptor, name) pairs.
AT_CALLS = {
    "openat", "openat2", "execveat", "unlinkat", "mkdirat", "mknodat", "symlinkat",
    "linkat", "renameat", "renameat2", "faccessat", "faccessat2", "fchmodat",
    "fchownat", "newfstatat", "readlinkat", "statx", "utimensat",
}

#: The syscalls the deny-list's rows are about. A row is named after its
#: syscall, except the one that denies by argument.
ROW_SYSCALL = {"socket_family": "socket"}

#: Refusals. A Landlock path rule answers `EACCES`; `EPERM` is what it answers
#: a mount with, and `EXDEV` a rename across directories.
REFUSED = {"EACCES", "EPERM", "EXDEV"}

#: What the workload lists on purpose, before it starts its app and after the
#: last thing the harness watched it do. Refused at the shipped default and
#: allowed at `--landlock=off`, so a harvest without both saw nothing, lost its
#: tracer on the way, or compared a run with itself.
SENTINELS = ("/", "/vitrin")


@dataclasses.dataclass(frozen=True, order=True)
class Denial:
    errno: str
    syscall: str
    path: str

    def __str__(self) -> str:
        return f"{self.errno}\t{self.syscall}\t{self.path}"


def _join(base: str, name: str) -> str:
    if name.startswith("/") or not base:
        return name
    return f"{base.rstrip('/')}/{name}" if name else base


def normal(path: str) -> str:
    """`path` without what differs between two runs of one workload: pids."""
    return re.sub(r"^/proc/\d+(/task/\d+)?(?=/|$)",
                  lambda m: "/proc/PID" + ("/task/TID" if m[1] else ""), path)


def paths_of(syscall: str, args: str) -> list[str]:
    """The paths a traced call named, in order.

    A rename or a link names two and both are kept: which side was refused is
    not in the trace. `execve`'s are its program alone, never its argv.
    """
    if syscall in AT_CALLS:
        found = []
        for m in AT_NAME.finditer(args):
            base = AT.match(m[1])
            found.append(_join(base[1] if base else "", m[2]))
            if syscall in ("execveat", "symlinkat"):
                break
        # Not a shape this knows. The name alone is still a refusal, and
        # dropping it would hide one.
        return found or [m[1] for m in QUOTED.finditer(args)][:1]
    quoted = [m[1] for m in QUOTED.finditer(args)]
    if syscall in ("bind", "connect"):
        # The descriptor's own annotation may quote nothing; sun_path does.
        named = re.search(r'sun_path=(@?)"((?:[^"\\]|\\.)*)"', args)
        return [named[1] + named[2]] if named else []
    if syscall == "execve":
        return quoted[:1]
    if syscall in ("mount", "rename", "link"):
        return quoted[:2]
    if quoted:
        return quoted[:1]
    # `ioctl`, `ftruncate`: the descriptor is all there is.
    fd = AT.match(args)
    return [fd[1]] if fd else []


def failed_calls(text: str):
    """(syscall, arguments, errno) for every failed call in a trace."""
    for line in text.splitlines():
        m = LINE.match(line)
        if m:
            yield m[1], m[2], m[3]


def parse(text: str) -> set[Denial]:
    """Every refusal in a trace that names a path."""
    return {
        Denial(errno, syscall, normal(path))
        for syscall, args, errno in failed_calls(text)
        if errno in REFUSED
        for path in paths_of(syscall, args)
    }


def deny_list(table: str) -> dict[str, tuple[str, str]]:
    """`vitrind --print-seccomp` as syscall -> (row name, errno)."""
    rows = {}
    for line in table.splitlines():
        if line.startswith("row "):
            kv = dict(f.split("=", 1) for f in line.split()[1:] if "=" in f)
            rows[ROW_SYSCALL.get(kv["name"], kv["name"])] = (kv["name"], kv["errno"])
    return rows


def met_the_deny_list(text: str, table: str) -> set[Denial]:
    """Every call the filter answered. The row's name stands where a path would."""
    rows = deny_list(table)
    return {
        Denial(errno, syscall, rows[syscall][0])
        for syscall, _, errno in failed_calls(text)
        if syscall in rows and rows[syscall][1] == errno
    }


@dataclasses.dataclass(frozen=True)
class Ruling:
    """A refusal somebody looked at and decided to keep."""

    name: str
    syscalls: tuple[str, ...]
    #: Matched against the whole path. `None` for :data:`SCAFFOLDING`.
    path: str | None
    #: What granting it would give back, and why the app does without it.
    why: str

    def covers(self, denial: Denial, scaffolding: set[str]) -> bool:
        if denial.syscall not in self.syscalls:
            return False
        if self.path is None:
            return denial.path in scaffolding
        return re.fullmatch(self.path, denial.path) is not None


OPEN = ("open", "openat", "openat2", "creat")

#: What `/proc/<pid>` shows only to a process that could trace `<pid>`.
PTRACE_GUARDED = (
    "environ|auxv|maps|smaps|smaps_rollup|numa_maps|map_files|mem|pagemap|cwd|root|exe|"
    "fd|fdinfo|ns|io|stack|syscall|personality"
)

#: **The refusals that stay.** Read next to `landlock::grants` in
#: `crates/vitrin-realm-init/src/landlock.rs` and to the app's own domain in
#: `shim/src/app_landlock.c`; each entry follows from a decision made there.
#: None is about the seccomp filter: a call that meets the deny-list has to be
#: ruled on when it is first seen.
RULED_ON: tuple[Ruling, ...] = (
    Ruling(
        "scaffolding",
        OPEN,
        None,
        "Directories the mount table made only to hold a bind target: /, /run, /vitrin and "
        "the parents of what realm.toml binds. They hold no data. A rule on / would make every "
        "directory below it listable, which is the enumeration P2.6.3 chose not to give up.",
    ),
    Ruling(
        "app-runtime-dir",
        ("unlink", "unlinkat", "rename", "renameat", "renameat2", "link", "linkat", "bind"),
        r"/run/vitrin/.*",
        "The app's own domain (P2.6.11) keeps it from removing, renaming or binding beneath "
        "/run/vitrin, because an app that can may replace the shim's display, designation and "
        "accessibility sockets. AT-SPI's peer-to-peer socket and Firefox's Wayland proxy are the "
        "known costs, on limits.md.",
    ),
    Ruling(
        "other-process",
        OPEN + ("readlink", "readlinkat"),
        rf"/proc/PID(/task/TID)?/({PTRACE_GUARDED})(/.*)?",
        "The app's domain is nested in the shim's, so the kernel's ptrace check keeps it out "
        "of the shim's and the bus daemon's environ, maps and descriptors. A compromised app "
        "reading its shim is the class that closes.",
    ),
    Ruling(
        "proc-truncate",
        OPEN,
        r"/proc/(self|thread-self|PID)(/task/TID)?/(oom_score_adj|coredump_filter)",
        "/proc is granted write without truncate. An app that opens its own knob with O_TRUNC "
        "is refused and keeps the default value; the same write without O_TRUNC succeeds.",
    ),
    Ruling(
        "device-ioctl",
        ("ioctl",),
        r"/dev/(null|zero|full|random|urandom|tty)",
        "Device ioctls are granted on the render nodes and on /dev/pts only. What asks here is "
        "isatty() on /dev/null, which reads the refusal as the 'no' it was going to get.",
    ),
    Ruling(
        "mount",
        ("mount", "umount2", "pivot_root", "move_mount", "open_tree", "fsopen"),
        r".*",
        "A process in a Landlock filesystem domain cannot change the mount topology. No right "
        "gives that back, so there is nothing to widen (limits.md, "
        "landlock-breaks-nested-image-sandboxes).",
    ),
)


def scaffolding(bound: list[str]) -> set[str]:
    """The realm directories that exist only to hold what is mounted below them."""
    out = {"/", "/run", "/vitrin"}
    for path in bound:
        out |= {str(p) for p in pathlib.PurePosixPath(path).parents}
    # /tmp has a grant of its own, so a refusal there would be news.
    return out - set(bound) - {"/tmp"}


@dataclasses.dataclass
class Verdict:
    ruled: dict[Denial, str]
    unruled: set[Denial]
    also_without_landlock: set[Denial]

    def lines(self) -> list[str]:
        out = ["| errno | syscall | path | ruling |", "|---|---|---|---|"]
        for denial, name in sorted(self.ruled.items()):
            out.append(f"| `{denial.errno}` | `{denial.syscall}` | `{denial.path}` | {name} |")
        for denial in sorted(self.unruled):
            out.append(f"| `{denial.errno}` | `{denial.syscall}` | `{denial.path}` | **none** |")
        return out


def judge(default: str, control: str, table: str, bound: list[str]) -> Verdict:
    """Rule on what the two policies refused in the `default` trace."""
    scaffold = scaffolding(bound)
    everywhere = parse(control)
    denials = (parse(default) - everywhere) | met_the_deny_list(default, table)
    ruled: dict[Denial, str] = {}
    for denial in denials:
        for ruling in RULED_ON:
            if ruling.covers(denial, scaffold):
                ruled[denial] = ruling.name
                break
    return Verdict(ruled, denials - set(ruled), parse(default) & everywhere)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="verb", required=True)
    one = sub.add_parser("parse")
    one.add_argument("trace", type=pathlib.Path)
    three = sub.add_parser("syscalls")
    three.add_argument("deny_list", type=pathlib.Path)
    two = sub.add_parser("check")
    two.add_argument("--default", type=pathlib.Path, required=True)
    two.add_argument("--control", type=pathlib.Path, required=True)
    two.add_argument("--deny-list", type=pathlib.Path, required=True)
    two.add_argument("--bound", action="append", default=[])
    args = parser.parse_args(argv)

    def read(path: pathlib.Path) -> str:
        return path.read_text(errors="replace")

    if args.verb == "parse":
        for denial in sorted(parse(read(args.trace))):
            print(denial)
        return 0

    table = read(args.deny_list)
    if not deny_list(table):
        print(f"denials: {args.deny_list} holds no deny-list rows", file=sys.stderr)
        return 2
    if args.verb == "syscalls":
        print(",".join(sorted(deny_list(table))))
        return 0
    verdict = judge(read(args.default), read(args.control), table, args.bound)
    refused = {d.path for d in verdict.ruled if d.syscall in OPEN}
    missing = [path for path in SENTINELS if path not in refused]
    print("\n".join(verdict.lines()))
    print(f"\nalso refused at --landlock=off, so not the ruleset's: "
          f"{len(verdict.also_without_landlock)}")
    if missing:
        print(
            f"denials: the default run was not refused {' and '.join(missing)}, or the "
            "--landlock=off run was too. The workload lists them first and last, to prove the "
            "tracer saw all of it and the control lifts what the ruleset refuses. This harvest "
            "cannot say what it missed.",
            file=sys.stderr,
        )
        return 2
    if verdict.unruled:
        print(
            f"denials: {len(verdict.unruled)} refusal(s) nobody has ruled on. For each: if it "
            "is deliberate, add a ruling with its reason to RULED_ON in "
            "tests/integration/denials.py; if the app needs it, add a grant and its named row "
            "in crates/vitrin-realm-init/src/widening.rs.",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
