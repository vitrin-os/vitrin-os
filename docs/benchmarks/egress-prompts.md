# Egress prompts: what a per-realm template saves (P2.7.5)

A confined realm reaches a host only through an `egress` grant, and a grant
names one `host:port`. An app that needs several hosts therefore costs the human
several prompts, and a human asked too often stops reading. An
`[[egress_template]]` in `realm.toml` lists the hosts once, and a petition that
names it raises one prompt that shows them all
(`docs/protocol/04-vitrin_grant.md`, the `egress_template:` prefix). This page
publishes how many prompts that saves in a scripted ten-minute Firefox session.
It is the first datum for Q12, how a browser's realm should be allowed out. The
plan sets no threshold for it.

The numbers come from `tests/integration/test_real_egress_prompts.py`.

## What is measured

Shipped `vitrind` with interactive consent, the real C shim, the shipped
`vitrin-egress-proxy` and the pinned Firefox ESR, in CI's `integration` job
(step "Egress prompts, P2.7.5").

The same session is run twice, as two cores side by side:

- **Without a template**, the agent petitions for each site as the session comes
  to it, one page ahead.
- **With a template**, the agent petitions once, for a template that lists all
  the sites.

The number is the prompts shown to the human, counted from each core's flight
recorder: `petition_requested`, and `consent_transition` to `shown`. A scripted
human presses *Allow while running* on every card, so a site that was asked for
once is not asked for again.

## The session

Four sites, one per document of the checked-in corpus under
`shim/tests/firefox/pages/` that [the delta-size page](semantic-deltas.md)
uses: the article page, and the identity corpus's three classes (`#text`,
`#sibling`, `#rerender`), which play their traces on their own timers. Each site
is an HTTP server on the host's loopback with an address of its own, and serves
the checked-in bytes unchanged. Nothing touches the live web.

A page is up for 20 seconds. Then an HTTP `Refresh` header takes Firefox to the
next site, round and round for 600 seconds. Nothing is cached and no connection
is kept, so every visit is a new connection that the core judges.

| Pinned | SHA-256 |
|---|---|
| `browse-article.html` | `95fc2c46605e66b8dfed919c9ab7f2ee9c0f0414ba6b027b66d862ff189da36d` |
| `identity-corpus.html` | `d50980dcc3aeeb21b9c1090c4baceb089c58311e54101c634fb23280ca209f2a` |
| The corpus (the hash of those two lines, as `sha256sum` prints them) | `38faaa908c92cfb969101a64c27e6465284d798118edb19dc249c83719c7ea23` |
| Firefox ESR 140.12.0esr, the archive (`shim/tests/firefox/firefox-esr.pin`) | `3323ee13ac6fe4877fa2e1f4a3aa6b8009f65a620c7bbca96fe86f1a6f433d92` |

## Results

Measured in CI on 2026-12-24 UTC (GitHub Actions run 51678644850, pull request
#431, commit f57b3db), Firefox ESR 140.12.0esr. **Four prompts without a
template, one with it: a ratio of 4.0.**

| Session | Prompts shown | Petitions | Length | Pages | Sites | Connections admitted | Refused |
|---|---|---|---|---|---|---|---|
| Without a template | **4** | 4 | 603 s | 31 | 4 | 35 | 0 |
| With a template | **1** | 1 | 604 s | 31 | 4 | 35 | 0 |

"Refused" counts connections to the four sites. In both sessions Firefox also
tried three endpoints that were on no list, and the core refused them:
`aus5.mozilla.org:443`, `firefox.settings.services.mozilla.com:443` and
`push.services.mozilla.com:443`.

The test fails unless the session with the template had exactly one prompt and
the one without had exactly one per site, so a green run can only say 1 against
4. What the run adds is the rest of the row: the same pages loaded either way.
Every run of the CI step prints the table in its job summary and keeps the
numbers as the `egress-prompts` artifact.

## What the number means, and what it does not

- **The count without a template is the script's, not the web's.** It equals the
  number of distinct `host:port` pairs in the session, and this session has four
  because the corpus has four documents. A real site can need many more, and a
  template can list at most 16. What a run shows is that one prompt is enough
  for real Firefox to load every page.
- **It counts prompts, not judgement.** One card with four hosts is less to
  answer than four cards, and more to read. Whether a human reads a list of 16
  as carefully as one host is not measured here, and it is the part of Q12 that
  stays open.
- **It assumes *Allow while running*.** Under *Allow once* a grant is one
  connection, with a template or without, and either session would prompt for
  every connection.
- **A host nobody listed is refused, not asked about.** Firefox tries background
  services of its own, such as `firefox.settings.services.mozilla.com`. An app's
  refused connection raises no prompt, so they add none to either count. The
  table names them.

## Reproducing

```sh
VITRIN_C_SHIM_BIN=shim/build/vitrin-shim VITRIN_EGRESS_PROMPTS_OUT=/tmp/egress-prompts.json \
  PYTHONPATH=sdk/python/src python3 -m unittest discover -s tests/integration \
  -p test_real_egress_prompts.py -v
```

It needs a host that permits realms (`tests/integration/README.md`), the pinned
Firefox (`bash shim/tests/firefox/fetch-esr.sh`), a `vitrind` built with
`vitrin-core/consent-injector`, and eleven minutes. `VITRIN_EGRESS_PROMPTS_S`
sets a shorter session for trying the script out; the table says how long the
session it counted was.
