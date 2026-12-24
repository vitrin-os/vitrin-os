# SPDX-License-Identifier: Apache-2.0
"""P2.7.5 (issue #199): how many prompts an egress template saves.

The shipped `vitrind` with **interactive** consent, the real C shim, the shipped
`vitrin-egress-proxy` and the pinned Firefox ESR, in a scripted ten-minute
browsing session over P2.2.7's checked-in page corpus. The session is run twice,
as two cores side by side: once by an agent that petitions for each site as the
session comes to it, once by one that petitions for an `[[egress_template]]`
listing them all. The number is the prompts a human was shown, counted from the
flight recorder: `petition_requested`, and `consent_transition` to `shown`. It is
published in docs/benchmarks/egress-prompts.md, from this test's own table.

# The session

Four sites, one per document of the corpus: the article page, and the identity
corpus's three classes, which play their own traces on timers. Each is an HTTP
origin of its own on this host's loopback (`127.0.0.2:PORT` and so on), serving
the checked-in bytes unchanged. A page is up for `DWELL_S`, and then an HTTP
`Refresh` header takes Firefox to the next site, round and round until
`SESSION_S` is over. So the session needs no agent input, and nothing about it
depends on how fast the runner is. The origins forbid caching and close every
connection, so each visit is a new connection that the core judges.

An app's refused connection raises no prompt: only a petition does. So the
agent without a template asks one site ahead, while the page before it is up.
The scripted human presses "Allow while running" on every card. The grants last,
so a site asked for once is not asked for again.

# What the number is

Without the template the count is the number of sites, and that is this
script's choice and nothing about the web. What the run adds is that one prompt
was enough for real Firefox to load every page of the session, with no
connection to a listed site refused. The table also names the endpoints Firefox
tried that nobody asked for, which are its own background services: the core
refuses them, and no one is prompted.

# Skip or fail

`firefox_realm.py`'s: skip with `VITRIN_SKIP_FIREFOX_GATE=1` or with no
`VITRIN_C_SHIM_BIN`; fail when the shim is named and it, the proxy or the pinned
Firefox is missing.
"""

from __future__ import annotations

import concurrent.futures
import hashlib
import http.server
import json
import os
import socketserver
import threading
import time
import unittest

from firefox_realm import FF_DIR, PAGES, FirefoxRealm
from harness import EGRESS_PROXY, require_binaries

require_binaries()

from vitrin_os.protocol import Persistence  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

#: Issue #199's ten minutes. A shorter one is for trying the script out; the
#: table says how long the session it counted was.
SESSION_S = int(os.environ.get("VITRIN_EGRESS_PROMPTS_S", "600"))
#: How long a page is up.
DWELL_S = 20
#: How long Firefox stays on the start page: the first petition is answered
#: well inside it.
LEAD_S = 30
#: No new page for this long after one was due is a session that stopped.
STALL_S = 90

#: One site per document of the corpus: the file, and the class its URL names.
DOCUMENTS = (
    ("browse-article.html", ""),
    ("identity-corpus.html", "#text"),
    ("identity-corpus.html", "#sibling"),
    ("identity-corpus.html", "#rerender"),
)

#: SOCKS5 to the realm's own proxy address, names included, for every scheme.
#: The template points all of them at a port where nothing listens. No upgrade
#: to HTTPS, which these origins do not speak, and no going offline because the
#: realm's one network interface is loopback.
PROXY_PREFS = tuple(
    f'user_pref("{name}", {json.dumps(value)});\n'
    for name, value in (
        ("network.proxy.http", ""),
        ("network.proxy.http_port", 0),
        ("network.proxy.ssl", ""),
        ("network.proxy.ssl_port", 0),
        ("network.proxy.socks", "127.0.0.1"),
        ("network.proxy.socks_port", 1080),
        ("network.proxy.socks_version", 5),
        ("network.proxy.socks_remote_dns", True),
        ("network.manage-offline-status", False),
        ("dom.security.https_first", False),
        ("dom.security.https_only_mode", False),
    )
)


class Site(http.server.ThreadingHTTPServer):
    """One origin: one document of the corpus, and where Firefox goes next."""

    daemon_threads = True

    def __init__(self, tour: Tour, index: int) -> None:
        super().__init__((f"127.0.0.{index + 2}", 0), Page)
        self.tour, self.index = tour, index
        name, self.fragment = DOCUMENTS[index]
        self.path, self.body = f"/{name}", (PAGES / name).read_bytes()
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def server_bind(self) -> None:
        """`HTTPServer`'s own looks the address up in DNS."""
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]

    @property
    def endpoint(self) -> str:
        return f"{self.server_name}:{self.server_port}"

    @property
    def url(self) -> str:
        return f"http://{self.endpoint}{self.path}{self.fragment}"

    def handle_error(self, *_args: object) -> None:
        """A connection Firefox gave up on."""


class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self) -> None:
        site = self.server
        if self.path != site.path:  # the icon Firefox asks every site for
            self.send_error(404)
            return
        onward = site.tour.visited(site)
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(site.body)))
        self.send_header("Cache-Control", "no-store")
        if onward is not None:
            self.send_header("Refresh", f"{DWELL_S}; url={onward.url}")
        self.end_headers()
        self.wfile.write(site.body)

    def log_message(self, *_args: object) -> None:
        pass


class Tour:
    """One session's sites, and the pages it has been served."""

    def __init__(self) -> None:
        self.changed = threading.Condition()
        self.visits: list[int] = []
        self.began = 0.0
        self.took: float | None = None
        self.sites = [Site(self, index) for index in range(len(DOCUMENTS))]

    def visited(self, site: Site) -> Site | None:
        """Note a page served; the site after it, or `None` at the end."""
        with self.changed:
            now = time.monotonic()
            if not self.visits:
                self.began = now
            self.visits.append(site.index)
            if now - self.began >= SESSION_S:
                self.took = now - self.began
            self.changed.notify_all()
            return None if self.took is not None else self.after(site.index)

    def after(self, index: int) -> Site:
        return self.sites[(index + 1) % len(self.sites)]

    def next_page(self, seen: int, timeout: float) -> bool:
        """Wait for a page after the first `seen`."""
        with self.changed:
            return self.changed.wait_for(lambda: len(self.visits) > seen, timeout)


class Session:
    """One arm: a core running Firefox, its agent, and its scripted human."""

    def __init__(self, test: RealEgressPrompts, name: str, template: bool) -> None:
        self.test, self.name, self.template = test, name, template
        self.tour = Tour()
        for site in self.tour.sites:
            test.addCleanup(site.server_close)
            test.addCleanup(site.shutdown)
        self.held: set[str] = set()

        start = test.work / f"start-{int(template)}"
        start.mkdir()
        start.chmod(0o755)
        page = start / "start.html"
        first = self.tour.sites[0]
        page.write_text(
            "<!DOCTYPE html><meta charset=utf-8><title>Start</title>"
            f'<meta http-equiv="refresh" content="{LEAD_S}; url={first.url}">'
            "<p>The session starts in a moment.</p>\n"
        )
        page.chmod(0o644)
        socket_path = start.with_suffix(".sock")
        test.egress_proxy(socket_path)
        listed = [site.endpoint for site in self.tour.sites]
        self.core = test.boot(
            page,
            prefs=PROXY_PREFS,
            consent="interactive",
            consent_injector=True,
            egress_proxy=socket_path,
            egress_templates={"tour": listed} if template else None,
        )
        self.core.injector.await_banner()
        self.agent = self.core.connect()
        test.addCleanup(self.agent.close)
        self.ask_for(first)

    def ask_for(self, site: Site) -> None:
        """Hold `egress` for `site`, petitioning if the agent does not yet."""
        if site.endpoint in self.held:
            return
        human = self.core.injector
        grant = self.agent.request_grant(
            resource="egress_template:tour" if self.template else f"net:{site.endpoint}",
            verbs=("egress",),
            persistence=Persistence.WHILE_RUNNING,
        )
        card, token = human.await_raised()
        self.test.assertEqual(human.decide(token, "allow-while-running"), "queued")
        human.await_lowered(card)
        grant.await_consent()
        covered = self.tour.sites if self.template else [site]
        self.held.update(each.endpoint for each in covered)

    def browse(self) -> dict:
        """Follow Firefox to the end of the session; what it took."""
        seen = 0
        while self.tour.took is None:
            if not self.tour.next_page(seen, (DWELL_S if seen else LEAD_S) + STALL_S):
                refused = [e for e in self.core.entries() if e["kind"] == "use_decision"][-5:]
                self.test.fail(
                    f"{self.name}: Firefox stopped after {seen} pages. Last decisions: {refused}\n"
                    f"The realm's log:\n{self.core.realm_output()[-4000:]}"
                )
            seen += 1
            self.ask_for(self.tour.after(self.tour.visits[seen - 1]))
        time.sleep(2)  # the last page's icon
        self.core.terminate()
        return self.count(self.core.entries())

    def count(self, entries: list[dict]) -> dict:
        asked = [e for e in entries if e["kind"] == "petition_requested"]
        shown = [
            e for e in entries if e["kind"] == "consent_transition" and e["state"] == "shown"
        ]
        uses = [e for e in entries if e["kind"] == "use_decision" and e["verb"] == "egress"]
        ours = {site.endpoint for site in self.tour.sites}

        def where(decisions: set[str]) -> list[str]:
            return [
                f"{e['connect']['host']}:{e['connect']['port']}"
                for e in uses
                if e["decision"] in decisions
            ]

        # Each endpoint's first refusal has a line of its own, unless there were
        # more of them than the recorder keeps apart.
        self.test.assertFalse([e for e in entries if e["kind"] == "use_refusal_overflow"])
        refused = where({"refused"})
        return {
            "session": self.name,
            "petitions": len(asked),
            "resources": [e["resource"] for e in asked],
            "prompts": len(shown),
            "seconds": round(self.tour.took, 1),
            "pages": len(self.tour.visits),
            "sites": len(set(self.tour.visits)),
            "admitted": len(where({"allowed", "owed"})),
            "refused": sum(endpoint in ours for endpoint in refused),
            "elsewhere": sorted(set(refused) - ours),
        }


def corpus() -> dict[str, str]:
    """The SHA-256 of each corpus file, and of all of them together."""
    files = sorted({name for name, _ in DOCUMENTS})
    each = {name: hashlib.sha256((PAGES / name).read_bytes()).hexdigest() for name in files}
    whole = "".join(f"{digest}  {name}\n" for name, digest in each.items())
    return {**each, "corpus": hashlib.sha256(whole.encode()).hexdigest()}


def pin() -> dict[str, str]:
    """The pinned Firefox, which `FirefoxRealm` has verified the browser is."""
    lines = (FF_DIR / "firefox-esr.pin").read_text().splitlines()
    pairs = dict(line.split("=", 1) for line in lines if line.startswith("VITRIN_FIREFOX_"))
    return {name: pairs[name].strip('"') for name in
            ("VITRIN_FIREFOX_VERSION", "VITRIN_FIREFOX_SHA256")}


class RealEgressPrompts(FirefoxRealm):
    """The same ten minutes with and without a template, in prompts."""

    ALARM_S = SESSION_S + 600

    def setUp(self) -> None:
        super().setUp()
        if not os.access(EGRESS_PROXY, os.X_OK):
            self.fail(f"{EGRESS_PROXY} is not an executable file, and a real run was requested")

    def test_prompts_for_a_ten_minute_session_with_and_without_a_template(self) -> None:
        # Booted one after the other, and then left to run at the same time:
        # each has its own sites, proxy, realm and human.
        sessions = [
            Session(self, "without a template", template=False),
            Session(self, "with a template", template=True),
        ]
        for session in sessions:
            self.spine(session.core)
        with concurrent.futures.ThreadPoolExecutor(len(sessions)) as pool:
            without, with_ = pool.map(Session.browse, sessions)

        ratio = without["prompts"] / with_["prompts"] if with_["prompts"] else None
        result = {
            "session_s": SESSION_S,
            "dwell_s": DWELL_S,
            "ratio": ratio,
            "corpus_sha256": corpus(),
            "firefox": pin(),
            "sessions": [without, with_],
        }
        head = ("| Session | Prompts shown | Petitions | Length | Pages | Sites "
                "| Connections admitted | Refused | Endpoints tried and not listed |\n"
                "|---|---|---|---|---|---|---|---|---|")
        print(f"\n{head}")
        for row in (without, with_):
            print(f"| {row['session']} | **{row['prompts']}** | {row['petitions']} "
                  f"| {row['seconds']:.0f} s | {row['pages']} | {row['sites']} | {row['admitted']} "
                  f"| {row['refused']} | {', '.join(row['elsewhere']) or 'none'} |")
        print(f"[egress-prompts] ratio: {ratio}")
        print(f"[egress-prompts] everything: {json.dumps(result)}", flush=True)
        out = os.environ.get("VITRIN_EGRESS_PROMPTS_OUT")
        if out:
            with open(out, "w") as fh:
                json.dump(result, fh, indent=1)

        for row in (without, with_):
            self.assertGreaterEqual(row["seconds"], SESSION_S)
            self.assertEqual(row["sites"], len(DOCUMENTS), "a session that missed a site")
            self.assertGreaterEqual(row["admitted"], row["pages"], "a page nobody admitted")
            self.assertEqual(row["refused"], 0, "a site was refused after it was asked for")
            self.assertEqual(row["petitions"], row["prompts"])
        self.assertEqual(with_["resources"], ["egress_template:tour"])
        self.assertEqual(with_["prompts"], 1)
        self.assertEqual(without["prompts"], len(DOCUMENTS))


if __name__ == "__main__":
    unittest.main()
