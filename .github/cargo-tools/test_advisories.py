#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Self-test for advisories.py. Needs git and nothing else: no network, no
cargo-deny, no GitHub.

    python3 -m unittest discover -s .github/cargo-tools

testdata/cargo-deny-0.20.2.jsonl is what the pinned cargo-deny wrote to stderr
for this repository on 2026-12-31, with `[advisories] ignore` in deny.toml
emptied so that its five accepted advisories are errors:

    cargo deny --format json --config <that deny.toml> \\
        check --hide-inclusion-graph advisories 2> <the file>

It is verbatim, and the advisories' text in it is RustSec's, under CC0-1.0. Take
it again when the pin moves: it is what says the format is still the one read
here.

The comparison is tested on real git history, with a `cargo` that answers in that
format from a database the test writes. GitHub is a list of issues in memory.
"""

import contextlib
import io
import os
import pathlib
import subprocess
import tempfile
import unittest
import urllib.parse
from unittest import mock

import advisories

REPORT = pathlib.Path(__file__).with_name("testdata") / "cargo-deny-0.20.2.jsonl"

#: Cargo.lock holds a crate and a version per line, deny.toml an accepted id per
#: line, and the database an id and the crate it is about per line.
CARGO = '''#!/usr/bin/env python3
import json, os, pathlib, sys
if sys.argv[1:] != "deny --format json check --hide-inclusion-graph advisories".split():
    sys.exit(f"error: not the command the comparison rests on: {sys.argv[1:]}")
outages = pathlib.Path(os.environ["OUTAGES"])
if left := int(outages.read_text()):
    outages.write_text(str(left - 1))
    sys.exit("error: failed to fetch advisory database")
accepted = pathlib.Path("deny.toml").read_text().split()
errors = 0
for crate in pathlib.Path("Cargo.lock").read_text().splitlines():
    for row in pathlib.Path(os.environ["DATABASE"]).read_text().splitlines():
        advisory, about = row.split()
        if about == crate.split()[0] and advisory not in accepted:
            errors += 1
            print(json.dumps({"type": "diagnostic", "fields": {
                "advisory": {"id": advisory}, "code": "vulnerability", "severity": "error",
                "message": "a defect", "labels": [{"span": crate + " registry+https://x"}],
                "notes": ["Solution: Upgrade"]}}), file=sys.stderr)
print(json.dumps({"type": "summary", "fields": {"advisories": {"errors": errors}}}),
      file=sys.stderr)
sys.exit(bool(errors))
'''


def finding(number: int, crate: str = "foo", title: str = "a defect") -> advisories.Finding:
    return advisories.Finding(
        f"RUSTSEC-2026-{number:04}", "vulnerability", crate, ("1.0.0",), title, "Solution: Upgrade"
    )


class ReadReport(unittest.TestCase):
    def setUp(self):
        self.report = REPORT.read_text(encoding="utf-8")

    def test_what_cargo_deny_really_writes(self):
        found = advisories.read_report(self.report)
        self.assertEqual(
            [(f.id, f.kind, f.crate, f.versions) for f in found],
            [
                ("RUSTSEC-2024-0436", "unmaintained", "paste", ("1.0.15",)),
                ("RUSTSEC-2026-0192", "unmaintained", "ttf-parser", ("0.21.1",)),
                ("RUSTSEC-2026-0194", "vulnerability", "quick-xml", ("0.39.4",)),
                ("RUSTSEC-2026-0195", "vulnerability", "quick-xml", ("0.39.4",)),
                ("RUSTSEC-2026-0196", "unmaintained", "cgmath", ("0.18.0",)),
            ],
        )
        self.assertTrue(all(f.title and f.solution.startswith("Solution: ") for f in found))

    def test_progress_on_the_same_stream_is_passed_over(self):
        noisy = "    Updating crates.io index\n" + self.report + "  Downloaded foo v1.0.0\n"
        self.assertEqual(advisories.read_report(noisy), advisories.read_report(self.report))

    def test_two_versions_of_a_crate_are_one_advisory(self):
        *diagnostics, summary = self.report.splitlines()
        again = diagnostics[0].replace("cgmath 0.18.0", "cgmath 0.17.0")
        summary = summary.replace('"errors":5', '"errors":6')
        found = advisories.read_report("\n".join((*diagnostics, again, summary)))
        self.assertEqual(len(found), 5)
        self.assertEqual(found[-1].versions, ("0.17.0", "0.18.0"))

    def test_no_verdict_is_never_a_clean_one(self):
        *diagnostics, summary = self.report.splitlines()
        for name, report in {
            "empty": "",
            "an error of cargo's": "error: no such command: `deny`",
            "no summary": "\n".join(diagnostics),
            "an error the report does not show": "\n".join((*diagnostics[1:], summary)),
            "a diagnostic of another shape": '{"type":"diagnostic","fields":{"severity":"error"}}',
            "half a line": self.report[: len(self.report) // 2],
            "a summary of another check": '{"type":"summary","fields":{"bans":{"errors":0}}}',
        }.items():
            with self.subTest(name), self.assertRaises(advisories.DidNotRun):
                advisories.read_report(report)


class Change(unittest.TestCase):
    """`main` holds foo and bar, and has no advisory when the change is made."""

    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.repo = pathlib.Path(work.name, "repo")
        self.repo.mkdir()
        self.database = pathlib.Path(work.name, "database")
        self.database.touch()
        #: How many more times the advisory database does not answer.
        self.outages = pathlib.Path(work.name, "outages")
        self.outages.write_text("0")
        cargo = pathlib.Path(work.name, "bin", "cargo")
        cargo.parent.mkdir()
        cargo.write_text(CARGO)
        cargo.chmod(0o755)
        env = {
            "PATH": f"{cargo.parent}:{os.environ['PATH']}",
            "DATABASE": str(self.database),
            "OUTAGES": str(self.outages),
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_CONFIG_SYSTEM": "/dev/null",
        }
        for patch in (
            mock.patch.dict(os.environ, env),
            mock.patch.object(advisories, "RETRY_SECONDS", 0),
        ):
            patch.start()
            self.addCleanup(patch.stop)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.repo)
        self.git("init", "--quiet", "--initial-branch=main")
        self.commit({"Cargo.lock": "foo 1.0.0\nbar 1.0.0\n", "deny.toml": "", "README.md": "one"})

    def git(self, *args):
        identity = ("-c", "user.name=t", "-c", "user.email=t@example.invalid")
        subprocess.run(("git", *identity, *args), check=True)

    def commit(self, files):
        for name, text in files.items():
            pathlib.Path(name).parent.mkdir(parents=True, exist_ok=True)
            pathlib.Path(name).write_text(text)
        self.git("add", ".")
        self.git("commit", "--quiet", "--message", "x")

    def pull_request(self, files):
        """Check a change out as CI does: merged into its base."""
        self.git("checkout", "--quiet", "-B", "change")
        self.commit(files)
        self.git("checkout", "--quiet", "main")
        self.git("merge", "--quiet", "--no-ff", "--no-edit", "change")

    def command(self, *args):
        """The command line, as the workflows call it."""
        out = io.StringIO()
        with (
            mock.patch("sys.argv", ["advisories.py", *args]),
            contextlib.redirect_stdout(out),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            return advisories.main(), out.getvalue()

    def run_change(self):
        code, out = self.command("change")
        left = subprocess.run(
            ("git", "worktree", "list"), stdout=subprocess.PIPE, text=True, check=True
        )
        self.assertEqual(len(left.stdout.splitlines()), 1, "the base's checkout stays behind")
        return code, out

    def test_an_unrelated_change_stays_green_when_an_advisory_is_published(self):
        """Issue #422's acceptance criterion."""
        self.pull_request({"README.md": "two"})
        self.assertEqual(self.run_change()[0], 0)
        self.database.write_text("RUSTSEC-2026-0001 foo\n")
        code, out = self.run_change()
        self.assertEqual(code, 0, out)
        self.assertIn("::warning::Already on the base", out)
        self.assertIn("RUSTSEC-2026-0001", out)
        self.assertNotIn("::error::", out)

    def test_a_change_fails_for_what_it_brings_and_only_for_that(self):
        self.database.write_text("RUSTSEC-2026-0001 foo\nRUSTSEC-2026-0002 new\n")
        self.pull_request({"Cargo.lock": "foo 1.0.0\nbar 1.0.0\nnew 3.0.0\n"})
        code, out = self.run_change()
        self.assertEqual(code, advisories.BRINGS)
        errors = [line for line in out.splitlines() if line.startswith("::error::")]
        self.assertEqual(len(errors), 1, out)
        self.assertIn("RUSTSEC-2026-0002 (vulnerability, new 3.0.0)", errors[0])

    def test_an_affected_crate_moved_to_another_affected_version_is_not_brought(self):
        self.database.write_text("RUSTSEC-2026-0001 foo\n")
        self.pull_request({"Cargo.lock": "foo 1.1.0\nbar 1.0.0\n"})
        self.assertEqual(self.run_change()[0], 0)

    def test_deny_toml_is_each_trees_own(self):
        self.commit({"deny.toml": "RUSTSEC-2026-0001\n"})
        self.database.write_text("RUSTSEC-2026-0001 foo\nRUSTSEC-2026-0002 bar\n")
        self.pull_request({"deny.toml": "RUSTSEC-2026-0002\n"})
        code, out = self.run_change()
        self.assertEqual(code, advisories.BRINGS, "dropping an acceptance brings the advisory")
        self.assertIn("::error::This change brings RUSTSEC-2026-0001", out)
        self.assertNotIn("RUSTSEC-2026-0002", out)

    def test_one_outage_is_tried_again(self):
        self.database.write_text("RUSTSEC-2026-0002 new\n")
        self.pull_request({"Cargo.lock": "foo 1.0.0\nnew 3.0.0\n"})
        self.outages.write_text("1")
        self.assertEqual(self.run_change()[0], advisories.BRINGS)

    def test_an_audit_that_did_not_run_does_not_fail_an_unrelated_change(self):
        self.pull_request({"README.md": "two"})
        self.outages.write_text("99")
        code, out = self.run_change()
        self.assertEqual(code, 0)
        self.assertIn("::warning::The advisory audit did not run", out)

    def test_an_audit_that_did_not_run_fails_a_change_to_what_it_reads(self):
        for name in (
            "Cargo.toml", "crates/x/Cargo.toml", "Cargo.lock", "deny.toml", ".cargo/config.toml",
            "rust-toolchain.toml", ".github/cargo-tools/cargo-deny.sh",
        ):
            with self.subTest(name):
                self.outages.write_text("0")
                self.pull_request({name: "changed 1.0.0\n"})
                self.outages.write_text("99")
                code, out = self.run_change()
                self.assertEqual(code, advisories.DID_NOT_RUN)
                self.assertIn("::error::The advisory audit did not run", out)

    def test_the_report_on_main(self):
        self.database.write_text("RUSTSEC-2026-0001 foo\n")
        code, out = self.command("report")
        self.assertEqual(code, 0, "an advisory is the issue's to tell, not a red run")
        path = pathlib.Path("report.json")
        path.write_text(out)
        self.assertEqual([f.id for f in advisories.load(str(path))], ["RUSTSEC-2026-0001"])
        self.assertEqual(advisories.load(str(path))[0].versions, ("1.0.0",))
        self.outages.write_text("99")
        self.assertEqual(self.command("report"), (advisories.DID_NOT_RUN, ""))

    def test_a_base_that_is_not_there_is_not_a_base_without_advisories(self):
        self.database.write_text("RUSTSEC-2026-0001 foo\n")
        self.assertEqual(self.command("change")[0], advisories.DID_NOT_RUN)

    def test_an_annotation_is_one_line(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            advisories.annotate("error", "100%\r\n::warning::x")
        self.assertEqual(out.getvalue(), "::error::100%25%0D%0A::warning::x\n")


class GitHub:
    """The five calls advisories.py makes, over issues kept in memory."""

    def __init__(self, *issues):
        self.issues = list(issues)
        self.calls = []
        self.epic_answers = True

    def __call__(self, method, path, body=None):
        if method == "GET":
            query = urllib.parse.parse_qs(path.removeprefix("issues?"))
            return [
                issue for issue in self.issues
                if [issue["state"]] == query["state"]
                and query["creator"] == ["github-actions[bot]"]
            ]
        self.calls.append((method, path, body))
        if path.endswith("/sub_issues"):
            if not self.epic_answers:
                raise subprocess.CalledProcessError(1, "gh")
            child = next(i for i in self.issues if i["id"] == body["sub_issue_id"])
            child["parent_issue_url"] = path.removesuffix("/sub_issues")
            return {}
        if (method, path) == ("POST", "issues"):
            number = 500 + len(self.issues)
            self.issues.append(issue(number, body["body"]))
            return self.issues[-1]
        if method == "PATCH":
            next(i for i in self.issues if path == f"issues/{i['number']}").update(body)
        return {}


def issue(number, body, login=advisories.AUTHOR):
    return {"number": number, "id": number * 1000, "state": "open", "body": body,
            "user": {"login": login}, "parent_issue_url": None, "html_url": f"https://example.invalid/{number}"}


class KeepIssue(unittest.TestCase):
    def keep(self, github, *findings):
        github.calls.clear()
        with (
            mock.patch.object(advisories, "github", github),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            advisories.keep_issue(list(findings))
        return [(method, path) for method, path, _ in github.calls]

    def test_one_issue_from_the_first_advisory_to_the_last(self):
        github = GitHub()
        self.assertEqual(self.keep(github), [], "nothing found and nothing open")

        self.assertEqual(self.keep(github, finding(1)),
                         [("POST", "issues"), ("POST", f"issues/{advisories.EPIC}/sub_issues")])
        self.assertEqual(github.calls[0][2]["labels"], [advisories.LABEL])
        self.assertEqual(github.calls[1][2], {"sub_issue_id": 500_000})

        github.issues[0]["body"] = github.issues[0]["body"].replace("\n", "\r\n")
        self.assertEqual(self.keep(github, finding(1)), [], "the same list again")

        self.assertEqual(self.keep(github, finding(1), finding(2)),
                         [("POST", "issues/500/comments"), ("PATCH", "issues/500")])
        self.assertIn("RUSTSEC-2026-0002", github.calls[0][2]["body"])
        self.assertNotIn("RUSTSEC-2026-0001", github.calls[0][2]["body"], "that one is not new")

        self.assertEqual(self.keep(github, finding(2)), [("PATCH", "issues/500")])
        self.assertNotIn("RUSTSEC-2026-0001", github.issues[0]["body"])

        self.assertEqual(self.keep(github),
                         [("POST", "issues/500/comments"), ("PATCH", "issues/500")])
        self.assertEqual(github.issues[0]["state"], "closed")
        self.assertEqual(len(github.issues), 1)

    def test_a_link_to_the_epic_that_failed_is_made_by_the_next_run(self):
        github = GitHub()
        github.epic_answers = False
        with self.assertRaises(subprocess.CalledProcessError):
            self.keep(github, finding(1))
        github.epic_answers = True
        link = [("POST", f"issues/{advisories.EPIC}/sub_issues")]
        self.assertEqual(self.keep(github, finding(1)), link)
        self.assertEqual(self.keep(github, finding(1)), [])

    def test_an_issue_that_is_not_this_ones_is_left_alone(self):
        ours = advisories.issue_body([finding(1)])
        for other in (issue(7, ours, login="somebody"), issue(7, "Another workflow's"),
                      issue(7, None), {**issue(7, ours), "state": "closed"}):
            with self.subTest(other):
                github = GitHub(other)
                self.assertIn(("POST", "issues"), self.keep(github, finding(1)))
                self.assertNotIn("issues/7", " ".join(path for _, path, _ in github.calls))

    def test_text_from_the_database_stays_text(self):
        line = advisories.item(finding(1, title="`x` by @somebody\n\n## fixes #1"))
        self.assertIn("`'x' by @somebody ## fixes #1`", line)
        self.assertEqual(len(line.splitlines()), 1)

    def test_gh_is_given_the_request(self):
        with tempfile.TemporaryDirectory() as work:
            gh = pathlib.Path(work, "gh")
            gh.write_text("#!/usr/bin/env python3\nimport json, sys\n"
                          "print(json.dumps([sys.argv[1:], json.load(sys.stdin)]))\n")
            gh.chmod(0o755)
            env = {"PATH": f"{work}:{os.environ['PATH']}", "GITHUB_REPOSITORY": "o/r"}
            with mock.patch.dict(os.environ, env):
                args, body = advisories.github("POST", "issues", {"title": "t"})
        self.assertEqual(args, ["api", "--method", "POST", "repos/o/r/issues", "--input", "-"])
        self.assertEqual(body, {"title": "t"})


if __name__ == "__main__":
    unittest.main()
