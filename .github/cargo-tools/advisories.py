#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Say who answers for a RustSec advisory: the change that brings it, or main.

`cargo deny check advisories` reads the advisory database live, so its verdict
on an unchanged tree moves by itself. Run bare on a pull request, it turns every
open one red on the day an advisory is published for a crate `main` already has.
This runs the same check and puts what it finds where it belongs (issue #422):

    advisories.py change [BASE]
        For a pull request (ci.yml, the `deny` job). Fails only for an advisory
        that BASE does not have. BASE is HEAD^1 unless named: CI checks a pull
        request out merged into its base, and the first parent is that base.
        To ask the same of a branch that is not merged yet, name the commit it
        left main at: `advisories.py change "$(git merge-base origin/main HEAD)"`.

    advisories.py report
        For main (dependency-audit.yml). Prints everything the check finds, as
        JSON.

    advisories.py issue REPORT
        Keeps one open issue that says what REPORT says. Needs `gh`, GH_TOKEN
        with `issues: write`, and GITHUB_REPOSITORY.

Each tree is judged by its own `deny.toml`, so a change that deletes an accepted
advisory brings it, and a change that accepts one does not have it.

Exit codes: 0, 1 the change brings an advisory, 2 the audit did not run. The
last is never reported as "nothing found".
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time

BRINGS = 1
DID_NOT_RUN = 2

AUDIT = ("cargo", "deny", "--format", "json", "check", "--hide-inclusion-graph", "advisories")
#: The database and the crates come from the network, so one more try.
ATTEMPTS = 2
RETRY_SECONDS = 10

#: What the audit's verdict is a function of, the database aside. Used only when
#: a tree could not be audited: a change to none of these brings no advisory.
INPUTS = (
    "*Cargo.toml", "*Cargo.lock", ".cargo", "deny.toml", "rust-toolchain.toml",
    ".github/cargo-tools",
)

#: The first line of the issue's text, which GitHub does not show. The issue is
#: found by it, and only among those this account opened: the repository is
#: public, and anybody can write the marker into an issue of their own.
MARKER = "<!-- dependency-audit: open advisories on main -->"
AUTHOR = "github-actions[bot]"
#: Every issue has one track label and a parent epic (CLAUDE.md, "Phase &
#: tracking model"). #440 is the engineering baseline: supply chain, checks.
LABEL = "track:ci-docs"
EPIC = 440


class DidNotRun(Exception):
    """The audit gave no verdict; the message says why."""


@dataclasses.dataclass(frozen=True)
class Finding:
    """One thing the check refuses. `id` alone says whether two are the same:
    a RustSec id names one crate, and moving that crate from one affected
    version to another does not bring the advisory."""

    id: str
    kind: str
    crate: str
    versions: tuple[str, ...]
    title: str
    solution: str

    def __str__(self) -> str:
        where = " ".join((self.crate, ", ".join(self.versions))).strip()
        return one_line(f"{self.id} ({self.kind}, {where}): {self.title}. {self.solution}")


def one_line(text: str) -> str:
    return " ".join(text.split())


# ---------------------------------------------------------------------------
# cargo-deny
# ---------------------------------------------------------------------------


def read_report(text: str) -> list[Finding]:
    """The errors in what AUDIT wrote to stderr.

    Held to cargo-deny's own count, so a line this cannot read, or a format that
    moved with a version bump, is an audit that did not run and never a clean one.
    """
    found: dict[str, Finding] = {}
    errors, counted = 0, None
    for line in text.splitlines():
        # cargo and rustup write their progress to the same stream.
        if not line.startswith("{"):
            continue
        try:
            entry = json.loads(line)
            fields = entry["fields"]
            if entry["type"] == "summary":
                counted = fields["advisories"]["errors"]
            elif entry["type"] == "diagnostic" and fields["severity"] == "error":
                errors += 1
                finding = _finding(fields)
                seen = found.get(finding.id)
                if seen:
                    versions = tuple(sorted({*seen.versions, *finding.versions}))
                    finding = dataclasses.replace(seen, versions=versions)
                found[finding.id] = finding
        except (ValueError, KeyError, IndexError, TypeError) as error:
            raise DidNotRun(f"cannot read a line of cargo-deny's report: {error!r}") from error
    if counted is None:
        last = text.strip().splitlines()[-1:] or ["no output"]
        raise DidNotRun(f"cargo-deny stopped before its summary: {one_line(last[0])}")
    if counted != errors:
        raise DidNotRun(f"cargo-deny counts {counted} errors and its report shows {errors}")
    return [found[key] for key in sorted(found)]


def _finding(fields: dict) -> Finding:
    # "quick-xml 0.39.2 registry+https://..." for a crate.
    crate, *rest = fields["labels"][0]["span"].split()
    versions = tuple(rest[:1])
    advisory = fields.get("advisory")
    solution = next((n for n in fields.get("notes", ()) if n.startswith("Solution: ")), "")
    return Finding(
        # A yanked crate is an error only if deny.toml says so, and has no id.
        id=advisory["id"] if advisory else " ".join((fields["code"], crate, *versions)),
        kind=fields["code"],
        crate=crate,
        versions=versions,
        title=fields["message"],
        solution=solution,
    )


def audit(tree: pathlib.Path) -> list[Finding]:
    for attempt in range(1, ATTEMPTS + 1):
        run = subprocess.run(AUDIT, cwd=tree, stderr=subprocess.PIPE, text=True, check=False)
        try:
            return read_report(run.stderr)
        except DidNotRun as reason:
            print(f"Attempt {attempt} of {ATTEMPTS} in {tree}: {reason}\n{run.stderr[-2000:]}",
                  file=sys.stderr)
            if attempt == ATTEMPTS:
                raise
            time.sleep(RETRY_SECONDS)
    raise AssertionError("unreachable")


# ---------------------------------------------------------------------------
# A change against its base
# ---------------------------------------------------------------------------


def git(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(("git", *args), check=False)


def annotate(level: str, message: str) -> None:
    """A workflow command, which a line break would end."""
    message = message.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    print(f"::{level}::{message}")


def change(base: str) -> int:
    root = pathlib.Path.cwd()
    try:
        # The change first: an advisory published between the two audits is then
        # in the base's as well.
        findings = audit(root)
        if not findings:
            print("No open advisory in this tree.")
            return 0
        with tempfile.TemporaryDirectory() as work:
            tree = pathlib.Path(work, "base")
            added = git("worktree", "add", "--quiet", "--detach", str(tree), base)
            if added.returncode:
                raise DidNotRun(f"cannot check {base} out")
            try:
                known = {finding.id for finding in audit(tree)}
            finally:
                git("worktree", "remove", "--force", str(tree))
    except DidNotRun as reason:
        if git("diff", "--quiet", base, "HEAD", "--", *INPUTS).returncode == 0:
            annotate("warning", f"The advisory audit did not run: {reason}. This change touches "
                                "nothing the audit reads, so it brings no advisory.")
            return 0
        annotate("error", f"The advisory audit did not run: {reason}. This change touches what "
                          "the audit reads, so it needs an answer: run the job again.")
        return DID_NOT_RUN

    brought = [finding for finding in findings if finding.id not in known]
    for finding in findings:
        if finding not in brought:
            # Seen on the pull request, because it may lean on the crate more than
            # the base does. That does not fail it: the advisory is the base's.
            annotate("warning", f"Already on the base, so it does not fail this change: {finding}")
    for finding in brought:
        annotate("error", f"This change brings {finding}")
    if not brought:
        print("This change brings no advisory.")
        return 0
    print("Change the dependency, or accept the advisory in deny.toml under `[advisories] ignore` "
          "with why it is not reachable and what ends the exception. `cargo deny check "
          "advisories` shows what pulls the crate in.")
    return BRINGS


# ---------------------------------------------------------------------------
# main's issue
# ---------------------------------------------------------------------------


def code(text: str) -> str:
    """A code span: text from the database links nothing and notifies nobody."""
    return f"`{one_line(text).replace('`', chr(39))}`"


def name(finding: Finding) -> str:
    if re.fullmatch(r"RUSTSEC-\d{4}-\d{4}", finding.id):
        return f"[{finding.id}](https://rustsec.org/advisories/{finding.id})"
    return code(finding.id)


def item(finding: Finding) -> str:
    where = " ".join((finding.crate, ", ".join(finding.versions))).strip()
    solution = f" {code(finding.solution)}" if finding.solution else ""
    return f"- {name(finding)}, {finding.kind}, {code(where)}: {code(finding.title)}.{solution}"


def issue_body(findings: list[Finding]) -> str:
    return "\n".join((
        MARKER,
        "## Summary",
        "",
        "`cargo deny check advisories` fails on `main`. These advisories reach the dependency",
        "graph and `deny.toml` does not accept them:",
        "",
        *map(item, findings),
        "",
        "`.github/workflows/dependency-audit.yml` checks `main` once a day. It rewrites this text",
        "when the list changes and closes the issue when nothing is left, so write notes in a",
        "comment. Pull requests that did not bring these stay green.",
        "",
        "## Tasks",
        "",
        "- [ ] For each one, change the dependency, or accept it in `deny.toml` under",
        "      `[advisories] ignore` with why it is not reachable and what ends the exception.",
        "",
        "## Depends on",
        "",
        "Nothing open.",
        "",
        "## Acceptance criteria",
        "",
        "- [ ] `cargo deny check advisories` passes on `main`.",
        "",
        "## References",
        "",
        "- `deny.toml`",
        "- `docs/plan/01-phase-1-mvp.md`, risk R7",
        "",
    ))


def github(method: str, path: str, body: dict | None = None):
    """One call to this repository's REST API, through `gh`."""
    command = ["gh", "api", "--method", method, f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"]
    if body is not None:
        command += ["--input", "-"]
    answer = subprocess.run(
        command, input=json.dumps(body) if body is not None else None,
        stdout=subprocess.PIPE, text=True, check=True,
    )
    return json.loads(answer.stdout)


def open_issue() -> dict | None:
    query = f"state=open&creator={AUTHOR.replace('[', '%5B').replace(']', '%5D')}&per_page=100"
    for issue in github("GET", f"issues?{query}"):
        if issue["user"]["login"] == AUTHOR and (issue["body"] or "").startswith(MARKER):
            return issue
    return None


def link_to_epic(issue: dict) -> None:
    github("POST", f"issues/{EPIC}/sub_issues", {"sub_issue_id": issue["id"]})


def keep_issue(findings: list[Finding]) -> None:
    issue = open_issue()
    if issue is None:
        if not findings:
            print("No open advisory on main, and no open issue.")
            return
        issue = github("POST", "issues", {
            "title": "Open dependency advisories on main",
            "body": issue_body(findings),
            "labels": [LABEL],
        })
        print(f"Opened {issue['html_url']}")
        link_to_epic(issue)
        return

    comments = f"issues/{issue['number']}/comments"
    if not findings:
        github("POST", comments, {"body": "The audit finds no open advisory on `main` any more."})
        github("PATCH", f"issues/{issue['number']}",
               {"state": "closed", "state_reason": "completed"})
        print(f"Closed {issue['html_url']}")
        return

    # A rewritten text notifies nobody, so what is new is also said in a comment.
    # It goes first: should it fail, the text still lacks the advisory and the
    # next run says it again.
    new = [finding for finding in findings if name(finding) not in issue["body"]]
    if new:
        github("POST", comments, {"body": "\n".join(("New on `main`:", "", *map(item, new)))})
    body = issue_body(findings)
    # GitHub may hand the text back with its own line ends.
    if body.split() != issue["body"].split():
        github("PATCH", f"issues/{issue['number']}", {"body": body})
    if not issue.get("parent_issue_url"):
        # The run that opened it failed in between.
        link_to_epic(issue)
    print(f"{issue['html_url']} says what the audit found")


def load(path: str) -> list[Finding]:
    findings = [Finding(**entry) for entry in json.loads(pathlib.Path(path).read_text("utf-8"))]
    return [dataclasses.replace(f, versions=tuple(f.versions)) for f in findings]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("change").add_argument("base", nargs="?", default="HEAD^1")
    commands.add_parser("report")
    commands.add_parser("issue").add_argument("report")
    args = parser.parse_args()

    if args.command == "change":
        return change(args.base)
    if args.command == "issue":
        keep_issue(load(args.report))
        return 0
    try:
        findings = audit(pathlib.Path.cwd())
    except DidNotRun as reason:
        print(f"::error::The advisory audit did not run: {one_line(str(reason))}", file=sys.stderr)
        return DID_NOT_RUN
    print(json.dumps([dataclasses.asdict(finding) for finding in findings], indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
