# SPDX-License-Identifier: Apache-2.0
"""The **address-pin gate** (P2.7.4, issue #198): a grant over a name reaches
the addresses that name led to when it was granted, and no others.

Mock-free. The shipped `vitrind` and `vitrin-realm-init`, the built C
`vitrin-shim`, the shipped `vitrin-egress-proxy`, and real `curl` inside a real
confined realm. What this file controls is what surrounds the proxy on any host:
`egress_outside.py` gives it a network with a DNS server and web servers, in
namespaces of their own, so that a name can be pointed somewhere else while a
grant over it lives.

A property gate, not a milestone gate: M2.5 is ★P2.6.9 with ★P2.7.6 (#200).

## What each step would let through if it were missing

* **The rebind** (the name leads to B now) is refused, and the same name leading
  to A works before it and after it. Without that, a proxy that refuses
  everything passes.
* **B as a literal address** is refused on its own. A core that looked only at
  the name asked for would pass the rebind and fail this.
* **The proxy is killed and started again** before the rebind. A pin the proxy
  kept would be gone by then, and the new one would take B for the answer.
* **The web server at B counts its connections**, and there are none: refused
  means that no socket was opened, not that the answer was withheld.
* **`getaddrinfo` fails inside the realm for a name the proxy looked up in the
  same run**, so it is the realm that has no resolver and not the name.
* **A host of a template is moved to another host's address**, one the same grant
  holds. A core that kept one set of addresses for the whole list would pass
  everything above and connect there.

It does not capture packets. That a realm without a grant sends nothing is
★P2.7.6's.

## Skip or fail

As `test_real_egress.py`: skipped with `VITRIN_SKIP_REAL_APP=1` or without
`VITRIN_C_SHIM_BIN`; with it set, anything missing is a failure. It needs an
unprivileged user namespace, as every confined realm does.
"""

from __future__ import annotations

import itertools
import json
import os
import pathlib
import signal
import subprocess
import sys
import time
import unittest

from egress_realm import REALM_ENV, EgressRealm
from harness import EGRESS_PROXY

from vitrin_os.errors import RealmUnavailable

ONE, SEVERAL, NOWHERE = "one.vitrin.test", "several.vitrin.test", "nowhere.vitrin.test"
#: Where the first name leads when it is granted, and where it is moved to.
A, B = "127.0.0.11", "127.0.0.66"
#: Where the second one leads.
MANY = ["127.0.0.21", "127.0.0.22"]

#: Documentation, private and link-local: no address outside is reachable.
ELSEWHERE = ["192.0.2.53", "10.0.0.53", "169.254.0.53"]


class Outside:
    """`egress_outside.py`, and what it is told."""

    def __init__(self, proxy_socket: pathlib.Path) -> None:
        script = pathlib.Path(__file__).parent / "egress_outside.py"
        self.process = subprocess.Popen(
            [sys.executable, "-B", script, EGRESS_PROXY, proxy_socket, A, B, *MANY],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        self.port = self._answer()["port"]

    def _answer(self) -> dict:
        line = self.process.stdout.readline()
        if not line:
            raise AssertionError(
                f"egress_outside.py exited {self.process.wait()}; its error is above. It needs "
                "an unprivileged user namespace that keeps its capabilities, as a realm does"
            )
        return json.loads(line)

    def tell(self, **order: object) -> dict:
        self.process.stdin.write(json.dumps(order) + "\n")
        self.process.stdin.flush()
        return self._answer()

    def close(self) -> None:
        self.process.stdin.close()
        self.process.wait(timeout=30)
        self.process.stdout.close()


class RealEgressPin(EgressRealm):
    def setUp(self) -> None:
        super().setUp()
        self.outside = Outside(self.proxy_socket)
        self.addCleanup(self.outside.close)
        self.port = self.outside.port
        self.pages = itertools.count(1)
        self.zone: dict[str, list[str]] = {}

    def lead(self, name: str, *addresses: str) -> None:
        """Have `name` lead to `addresses` from now on."""
        self.zone[name] = list(addresses)
        self.outside.tell(zone=self.zone)

    def reaches(self, host: str, address: str) -> None:
        """A `CONNECT` to `host` arrives at `address`, and bytes go both ways."""
        path = f"/{next(self.pages)}"
        got = self.curl("--proxytunnel", "--proxy", REALM_ENV["https_proxy"],
                        f"http://{host}:{self.port}{path}")
        self.assertEqual((got["status"], got["stdout"].decode()), (0, f"{address} {path}"),
                         got["stderr"])

    def refused(self, host: str) -> str | None:
        """Why a `CONNECT` to `host` was refused."""
        [answer] = self.tunnels(host, self.port)
        return answer["refused"]

    def await_recorded(self, kind: str, times: int = 1) -> None:
        """Until the core's own record has `times` entries of this kind."""
        deadline = time.monotonic() + 30
        while self.live.recorder.read_text().count(f'"{kind}"') < times:
            self.assertLess(time.monotonic(), deadline, f"no {kind} number {times}")
            time.sleep(0.02)

    def test_a_name_grant_reaches_what_it_led_to_when_granted(self) -> None:
        self.lead(ONE, A)
        self.outside.tell(start=True)
        self.start_core()
        self.await_recorded("egress_proxy_attached")

        # A name with no address is no grant.
        with self.assertRaises(RealmUnavailable):
            self.grant(self.port, host=NOWHERE)

        # The positive control, over both of the proxy's protocols.
        self.grant(self.port, host=ONE)
        self.reaches(ONE, A)
        over_socks = self.curl(f"http://{ONE}:{self.port}/socks")
        self.assertEqual(over_socks["stdout"].decode(), f"{A} /socks", over_socks["stderr"])

        self.no_resolver_inside()

        # The proxy dies and another takes its place, which is told the pin and
        # does not look for it.
        before = self.outside.tell(seen=True)["asked"]
        self.assertIn(ONE, before, "it is this DNS server that the proxy asks")
        self.outside.tell(kill=True)
        self.outside.tell(start=True)
        self.await_recorded("egress_proxy_attached", 2)
        self.assertEqual(self.outside.tell(seen=True)["asked"], before)

        # The rebind.
        self.lead(ONE, B)
        print(f"[real-egress-pin] {ONE} led to {A} when it was granted, and leads to {B} now")
        self.assertEqual(self.refused(ONE), "not_granted")
        self.assertGreater(len(self.outside.tell(seen=True)["asked"]), len(before),
                           "the name was looked up, and led to B")
        # B itself, with no name in the question.
        self.assertEqual(self.refused(B), "not_granted")
        # A itself is what was approved, wherever the name leads now.
        self.reaches(A, A)
        # And the name again, once it leads back.
        self.lead(ONE, A)
        self.reaches(ONE, A)
        # The other refusal, which the journal must tell from the rebind.
        self.lead(SEVERAL, *MANY)
        self.assertEqual(self.refused(SEVERAL), "not_granted")

        # Every address of a name with several, by name and by itself.
        self.grant(self.port, host=SEVERAL)
        for address in MANY:
            self.lead(SEVERAL, address)
            self.reaches(SEVERAL, address)
            self.reaches(address, address)
        self.lead(SEVERAL, B)
        self.assertEqual(self.refused(SEVERAL), "not_granted")
        # One address in the pin and one outside it: only the first is tried.
        self.lead(SEVERAL, B, MANY[1])
        self.reaches(SEVERAL, MANY[1])

        # The pin ends with its row (SIGUSR1 is the dead-man chord's stand-in,
        # `test_real_deadman.py`), and a dead grant's name is not looked up.
        asked = self.outside.tell(seen=True)["asked"]
        os.kill(self.live.pid, signal.SIGUSR1)
        self.await_recorded("dead_man_triggered")
        self.assertEqual(self.refused(A), "revoked")
        self.assertEqual(self.refused(ONE), "revoked")
        seen = self.outside.tell(seen=True)
        self.assertEqual(seen["asked"], asked)
        self.assertNotIn(B, seen["reached"], "a connection was opened to B")
        self.assertEqual(set(seen["reached"]), {A, *MANY})

        self.live.terminate()
        self.assert_journal()

    def test_each_host_of_a_template_is_held_to_its_own_addresses(self) -> None:
        """P2.7.5's list under P2.7.4's pin: one grant, and each name goes only
        where that name led."""
        self.lead(ONE, A)
        self.lead(SEVERAL, *MANY)
        self.outside.tell(start=True)
        both = [f"{host}:{self.port}" for host in (ONE, SEVERAL)]
        gap = [*both, f"{NOWHERE}:{self.port}"]
        self.start_core(egress_templates={"both": both, "gap": gap})
        self.await_recorded("egress_proxy_attached")

        # One name with no address, and there is no grant for the others.
        with self.assertRaises(RealmUnavailable):
            self.grant_over("egress_template:gap")
        self.assertEqual(self.refused(ONE), "not_granted")

        self.grant_over("egress_template:both")
        self.reaches(ONE, A)
        for address in MANY:
            self.lead(SEVERAL, address)
            self.reaches(SEVERAL, address)
            self.reaches(address, address)
        # Moved to an address this very grant reaches, under another name.
        self.lead(ONE, MANY[0])
        self.assertEqual(self.refused(ONE), "not_granted")
        self.lead(ONE, A)
        self.reaches(ONE, A)

        self.live.terminate()
        [pin] = [e["pinned_addrs"] for e in self.live.entries()
                 if e["kind"] == "petition_resolved" and e.get("pinned_addrs")]
        print(f"[real-egress-pin] a template is pinned to {pin}")
        self.assertEqual({host: sorted(led) for host, led in pin.items()},
                         {ONE: [A], SEVERAL: MANY})

    def no_resolver_inside(self) -> None:
        """The three places a resolver could be, looked at by the realm's app."""
        found = self.report(self.order(resolve=ONE, send=ELSEWHERE))
        print(f"\n[real-egress-pin] inside the realm: {found}")
        self.assertEqual(found["sent"], dict.fromkeys(ELSEWHERE, "ENETUNREACH"))
        self.assertIsNotNone(found["getaddrinfo"])
        # A realm's `/etc` is the host's, so the file is missing where the host
        # links it into `/run`, as CI's does. Where it is a file in `/etc`
        # itself the realm can read it, and the two answers above are what
        # holds; `docs/book/src/limits.md` publishes that.
        if os.path.realpath("/etc/resolv.conf").startswith("/etc/"):
            self.assertNotIn("VITRIN_REQUIRE_REAL_APPS", os.environ,
                             "CI's host must be one where the file is missing")
            return
        self.assertEqual(found["resolv_conf"], "ENOENT")

    def assert_journal(self) -> None:
        """The core's record says what each grant is pinned to, where each use
        led, and which half of the grant a refused one was outside of."""
        entries = self.live.entries()
        self.assertEqual(sum(e["kind"] == "egress_proxy_attached" for e in entries), 2)
        pins = [e["pinned_addrs"] for e in entries
                if e["kind"] == "petition_resolved" and e.get("pinned_addrs")]
        self.assertEqual([{host: sorted(led) for host, led in pin.items()} for pin in pins],
                         [{ONE: [A]}, {SEVERAL: MANY}])

        refusals = [e for e in entries
                    if e["kind"] == "use_decision" and e.get("refusal") == "not_granted"]
        why = [(e["connect"]["host"], e["connect"].get("resolved_addrs"), e["refusal_reason"])
               for e in refusals]
        print(f"[real-egress-pin] the journal: pinned to {pins}, refused {why}")
        # A literal address leads to itself, so there is nothing it was found to be.
        self.assertEqual([(host, reason) for host, _, reason in why], [
            (ONE, "address_not_in_pin"),
            (B, "address_not_in_pin"),
            (SEVERAL, "name_not_in_grant"),
            (SEVERAL, "address_not_in_pin"),
        ])
        self.assertEqual(why[0][1], [B])
        self.assertEqual(why[3][1], [B])
        self.assertTrue(all(e["grant_id"] for e in refusals if
                            e["refusal_reason"] == "address_not_in_pin"))


if __name__ == "__main__":
    unittest.main()
