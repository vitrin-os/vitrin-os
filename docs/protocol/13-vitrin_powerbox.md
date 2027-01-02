# vitrin_powerbox — the designation facet

**Interface version:** 1 · **Since:** protocol version 2 · **Connection class:** principal · **Messages:** 2 requests + 2 events · **`@verb`:** `designate_file`

> Framing, object-id allocation, the fatal/recoverable error taxonomy, delivery
> classification, and versioning are defined once on the [conventions
> page](./00-conventions.md); this page cites those rules rather than restating
> them. Where this page and the IDL's `<description>` text disagree, **the IDL
> wins**.

## Purpose

`vitrin_powerbox` is the capability object through which the
[`designate_file`](./04-vitrin_grant.md#verb) verb is exercised: it asks the
human to choose one file or one directory subtree, and has the resulting **file
descriptor** delivered — a **file** to the asking agent and to the granted
realm, a **directory** [to the asking agent
alone](#a-directory-reaches-the-asking-agent-only). It is minted by
[`vitrin_grant.get_powerbox`](./04-vitrin_grant.md#get_powerbox) and is born
**inert** — it confers nothing until its grant resolves `granted` with
`designate_file` in the *effective* verb set, every ask passes the single
server-side enforcement chokepoint, and a chokepoint refusal arrives
recoverably as [`vitrin_grant.refused`](./04-vitrin_grant.md#refused), never as
a connection death.

A *powerbox* is the classic capability-system answer to "how does a confined
program get at a file it was never given?" The answer is that it does not open
one — a trusted mediator shows the human a picker and hands back an already-open
descriptor. That inverts the ordinary desktop arrangement, in which an app has
ambient reach over `$HOME` and a file dialog is a *convenience* drawn by the app
itself. Here the dialog is the authority, it is drawn by the core, and there is
no ambient reach for it to be a convenience over.

## Served status

**Whether `designate_file` is served is a property of the deployment, and the
reference core has served it since P2.6.6 (issue #190) landed the core-drawn
picker.** In a session whose realms are [confined well
enough](#the-isolation-it-needs), a petition naming the verb is admitted on the
same terms as any other served verb's, a grant may carry the bit, and an ask
through a facet minted from such a grant raises the picker. The IDL's sentence on the verb is
the one this section restates: a deployment with no picker root it can open
answers `internal` rather than serving a verb with nothing behind it, and the
human-readable consent copy that names what approving it costs landed at
P2.6.8 (issue #192, D-048), replacing the minimum line that had named the
verb without describing it.

### The isolation it needs

**The reference core grants `designate_file` only in a session whose realms are
confined, by a Landlock ruleset at or above the ABI that build requires**
(issue #350, D-058). Anywhere else it refuses the petition
[`unsupported`](./04-vitrin_grant.md#outcome), **whole**, before a human is
asked. In `vitrind`'s terms that is `--isolation=off`, `--landlock=off`, and a
`--landlock=abi:N` cap below the floor `--print-floor` prints.

The reason is what a descriptor is. A realm runs as the operator's own uid, so a
file the human hands over belongs to the realm's user too. A realm that was given
it read-only can open it again through its own `/proc/self/fd`, this time for
writing, and the kernel allows that unless a filesystem ruleset on the realm
refuses it. Without the ruleset the `mode` the human approved binds nothing in
the realm, and a deployment MUST NOT grant a verb it does not enforce.

**The ruleset is on the realm and not on the asking agent**, at any setting. The
agent gets a copy of the same descriptor and runs outside every realm. One that
runs as the operator's uid can open a file it was given with `read` again for
writing, as it can any other file of that user.

**Directories are refused with files**, though a subtree reaches the asking
agent only and no realm. One verb carries both asks and a petition does not say
which it will make, so it is answered as a whole.

**This is the petition's answer and not the ask's**, unlike a missing picker
root. A missing root is a mechanism that is not there, and `internal` says so
when it is needed. A grant that nothing enforces should never be held, and a
human should not be asked to approve one.

### What the reference core dispatches

**The reference core dispatches the facet's messages, and dispatch is the
weaker half of that claim.** Since issue #322 `vitrind` dispatches
[`get_powerbox`](./04-vitrin_grant.md#get_powerbox),
[`request_file`](#request_file) and [`request_dir`](#request_dir): the mint is
always legal and puts nothing on the wire, and each ask is decoded (an
out-of-range `mode` is fatal `invalid_argument` from the decoder, as every enum
argument is) and judged at the chokepoint. Until P2.6.6 every ask was then
refused [`refused(designate_file, not_granted)`](./04-vitrin_grant.md#refused)
— recoverably, connection intact — because no grant anywhere carried the bit,
and **this interface's own [`refused`](#refused) event was unreachable**, since
that event belongs to an ask the chokepoint *allowed*. Since P2.6.6 an ask
under a grant whose effective verb set holds `designate_file` is admitted, the
picker is raised, and every terminal on this page is reachable.

> **Until issue #322 there was no arm for any of the three**, so a conformant
> version-2 client that minted this facet was answered fatal `invalid_opcode`
> and disconnected for sending a documented request of the version that core
> negotiates. Three paragraphs — this one, the IDL's and
> [page 04's](./04-vitrin_grant.md#get_powerbox) — described the gap and a core
> test pinned the fatal answer; none of them made the arm land. What replaced
> them is structural: a core test derives `vitrin_grant`'s mint opcodes from
> generated code and fails on any one of them no arm dispatches.

**The verb left the
[defined-but-unserved](./04-vitrin_grant.md#defined-but-unserved) staging at
P2.6.6, and unlike `observe_cursor`'s its stay there had a scheduled end.** Two
things were owed, both named in `docs/plan/02-phase-2-semantic-epochs.md` §2
E2.6, and both have landed:

| owed | task | status |
|---|---|---|
| the core-drawn picker, with `openat2 RESOLVE_NO_SYMLINKS` resolution from a directory fd and `SCM_RIGHTS` delivery | P2.6.6 | **landed** — before it nothing could mint a descriptor, so a granted verb would have had no request the server could carry out |
| the human-readable consent copy for the verb | P2.6.8 | **landed** (P2.6.8, D-048) — Q13's rule is that no verb is served before a human can be told, in plain language, what approving it costs; from P2.6.6 to P2.6.8 the card named the verb, which is Q13's letter, and did not describe it. The line is `VERB_CATALOGUE`'s `designate_file` entry in `crates/vitrin-core/src/consent/render.rs`, deliberately not quoted here: the rendered card is checked against that entry, and a second copy on this page would be checked against nothing |

In the reference core the bit's status is **structural rather than a
promise**: `designate_file` is in `SERVED_VERB_BITS` since P2.6.6, the unserved
set is *derived* from the wire's `VALID_MASK`, and admission refuses a petition
naming an unserved bit **whole** — never narrowed to the served remainder. The
bit alone still admits nothing: an admitted ask is handed to a sink the
deployment installs, and a deployment with no picker root it can open answers
`internal`, loudly, rather than serving a verb with no mechanism behind it.
Forgetting the rest of E2.6 therefore still produces a refusal, not a grant
nothing enforces. And a session whose realms' isolation
[cannot hold a designated file](#the-isolation-it-needs) refuses the petition
before any of that.

This interface's messages are `since="2"`, so they do not exist on a version-1
connection at all; sending one there is fatal `invalid_opcode`. The verb *bit*
is not version-gated — a bitfield is one mask checked identically on every
negotiated version — so a version-1 client may name `designate_file` in a
petition and is answered `unsupported` rather than killed.

## The path never crosses the wire

`request_file` and `request_dir` name **no file**. They raise the core-drawn
picker; the human chooses in front of the trusted indicator; what comes back is
a descriptor. Nothing in either direction carries a path.

An agent holding this verb therefore holds authority *to ask*, never authority
over any file it can name. That is what makes a designation grant safe to hand
out long before any particular file is safe to hand over — and it is the reason
`file:` and `dir:` are useful as
[`request_grant`](./03-vitrin_realm.md#request_grant) resource prefixes at all:
the selector says what **kind** of thing this grant may cover, not which one.
(The reference core does not serve the two prefixes: a petition that names one
resolves `unsupported`, and one that leaves `resource` null is served.)

The consequence a client must accept is stated rather than left to be
discovered: **an agent cannot script a designation.** There is no request by
which it says which file it wants, no filter, no suggestion, no starting
directory. Each of those would be an agent-supplied string steering what the
human sees in a window the human is meant to trust, and a message signature is
immutable forever, so a hint added here could never be taken back. A deployment
that wants a sensible starting directory chooses one itself.

[`designated.name`](#designated) is a **display label** — the basename of what
the human picked — and withholding the full path is **not** claimed as
confidentiality: whoever holds the descriptor can read its path out of
`/proc/self/fd`. It is withheld so that no path is ever part of this
interface's contract.

## What the human sees, and four scripts it will not draw

*This section and [the next](#while-an-ask-is-pending) say what a conformant
picker does. Whether a deployment has one is a different question, answered
under [Served status](#served-status): the reference core has since P2.6.6,
and a deployment without one answers `internal` rather than serving the verb.*

The picker is drawn by the core, with the core's own **shaping-free** text
path. It draws real Unicode where it can, and it draws **Arabic, Hebrew,
Devanagari and Thai as a transcription of their bytes** rather than as their own
glyphs. Which repertoire a deployment's face covers is that deployment's — the
reference core's is Latin, Greek and Cyrillic plus kana and subsetted kanji —
but the two prohibitions below are normative, and so is the injectivity
guarantee that follows from them.

**That is permanent, and it is a published limit rather than work owed.**
Drawing those four correctly needs a shaping engine (GSUB joining, GPOS mark
positioning) and a bidi algorithm, and **a bidi algorithm on the trusted surface
is itself the RTL-override filename spoof** — the attack in which a filename
reorders its own visible extension in front of the human. The picker is the one
surface in this system that must never misstate what a name is, so neither the
shaping engine nor the bidi algorithm is added, at any version.

**The transcription is a property of the pixels and never of the wire.**
[`designated.name`](#designated) carries the exact basename bytes, unchanged and
unmarked, at every version; a receiver that re-renders it gets whatever its own
text stack can do, which may be more than the picker's. Two consequences a
client must accept:

- a human designating a file whose name is in one of those four scripts
  approves a name they were shown a **transcription** of, so what the core
  guarantees is **injectivity** — distinct bytes are drawn distinctly, and the
  human is never shown one name for two different files — rather than
  legibility;
- an agent must not infer anything about a filename from what the picker drew,
  because it never sees what the picker drew.

## While an ask is pending

While a designation of this principal's own is waiting on the human — the
chokepoint admitted the ask and no terminal has arrived — that principal's
**actuation is muted and its observation is not**:

| this principal's use | while its own designation is pending |
|---|---|
| `actuate_pointer`, `actuate_text` | refused [`vitrin_grant.refused(verb, consent_held)`](./04-vitrin_grant.md#refusal) |
| `layout_focus`, `layout_arrange` | refused `consent_held` |
| `observe` (`capture_frame`) | **not refused** — a human answering a security question does not stop agents watching |
| `designate_file` (another ask) | admitted by the chokepoint, then [`refused(busy)`](#refusal) on this facet |

Other principals are unaffected in every row.

**`consent_held` is reused rather than duplicated**, and the reuse is argued on
[its own entry](./04-vitrin_grant.md#refusal): a pending petition of this
principal's already raises it, the retry advice is identical, both prompts end
with a terminal the agent is already waiting for, and an agent knows which of
its own asks are outstanding — so a distinct code would buy a distinction no
client can act on and would oblige every SDK to name a second exception.

**What it must be distinguished from is "no".** `consent_held` means *wait, a
human is choosing*; `not_granted`, `expired` and `revoked` mean the authority is
gone. An agent that folds the first into the second stops asking when it should
have waited, and one that folds the second into the first retries against a
wall. That distinction, not which prompt is up, is the one the code carries.

## Two parties receive the same file designation

One **file** designation, two connections (a directory has
[one receiver](#a-directory-reaches-the-asking-agent-only)):

| receiver | message | connection |
|---|---|---|
| the asking agent | [`designated`](#designated) on this facet | principal |
| the realm's shim, which relays to its app | [`vitrin_shim_session.designation`](./09-vitrin_shim_session.md#designation-since-2) | shim |

Both carry the same `designation_id`, so a human reading the journal can put
the two halves together. Neither is derived from the other on the wire.

An agent that only wanted the *app* to have the file may close its own
descriptor immediately; holding it is not required for the realm's copy to
work, and closing it does not revoke the realm's.

### A directory reaches the asking agent only

**A server MUST NOT deliver a descriptor of a directory outside the realm's own
mount tree into the realm.** [`request_dir`](#request_dir) is answered on the
agent's connection; the realm's shim receives no event and the app is told
nothing.

A directory descriptor is an **anchor, not a boundary**. Its holder can
`fchdir` to it and follow `..` to the root of the tree it was opened in, and for
a directory of the host's tree that is the host's `/`. None of the realm's
layers stops the walk: the mount namespace governs which names resolve, not
which descriptors may be held; Landlock does not gate `chdir`, `stat` or
`chmod`, nor `connect` to a pathname socket on most kernels; and the network
namespace does not scope pathname sockets. Until GHSA-v3r7-86c8-7868 the
reference core sent the realm its copy, and an app at the default isolation used
it to change the mode of host files and to connect to host sockets, the core's
own among them.

The realm loses nothing it could use: under the default ruleset, opening a file
through that descriptor was already refused `EACCES`. Handing a subtree to a
realm needs a form whose `..` stops inside the realm — a mount in the realm's
own tree — and no version defines one yet. The agent's copy is unchanged,
because an agent is outside every realm and already runs with the operator's
own reach.

### The two halves share one file offset

The core resolves the human's choice **once** and sends that one descriptor
twice. `SCM_RIGHTS` installs in each receiver a descriptor referring to the
**same open file description** — which is what `dup(2)` produces, not what a
second `open` would — so the agent's fd and the realm's fd are not two
independent handles. They share the file position:

- a `read` by either **advances the other's cursor**, and an `lseek` by either
  moves the other;
- `O_APPEND` and a truncation seen through one are seen through both.

A receiver that must not be disturbed by the other uses **positional I/O**
(`pread`, `pwrite`, which never touch the shared offset). **`dup` and `dup2` do
not help**: they make another descriptor onto the very description being shared.
A directory designation has one receiver, so nothing is shared.

**This is inherent to the one-resolution rule rather than a defect to be fixed
by opening twice.** Two opens would resolve the human's choice twice, and
between the two resolutions the name could come to mean a different file — so
one confirmation could hand the agent and the realm two different files, which
is exactly what a core-drawn picker exists to make impossible. A shared cursor
is the price of both halves naming the same object, and it is by a wide margin
the cheaper of the two costs.

**The realm is never told which principal asked.** Naming the agent would make
every designation a cross-principal identifier the app could fingerprint and
correlate, in the one direction this protocol otherwise keeps closed: the app
is the least-trusted process in the system, with no petition, no grant, and no
name for any principal.

**One residual survives that, and it is published rather than fixed.**
`designation_id` is a session-global counter minted when an ask is *admitted*,
not when it is answered, and it is the same number on both halves. So an app
that receives ids 7 and 12 learns that four asks — by any principal, for any
realm — were admitted between its two designations: not who asked, not what
for, not whether the human approved any of them, but that they happened and
how many. It is one low-bandwidth cross-principal observation, of the same
family as [`vitrin_grant.refusal.capacity`](./04-vitrin_grant.md#refusal)'s,
and it is core-side: no shim can remove it, since the id is the correlation
key the journal and the agent's `designated` both carry, and the IDL says an
app must treat it as opaque and *"must not be parsed or predicted"*. A
deployment that cannot afford it needs a per-realm id space, which is not
this core's.

The shim relays rather than the core serving the app directly (P2.6.7): giving
the least-trusted process a socket into the TCB would add an attacker-facing
surface to the core for no gain, while the shim is already the app's
confinement peer and holds nothing it did not already hold.

**The shipped shim receives the second half and relays it, as of P2.6.7
(#191).** `designation` was the first fd-bearing core→shim event this protocol
ever defined; P2.6.6 gave the shim's transport a receive-side pending-fd queue
(a handler claims a descriptor by writing `-1` through its `int *fd`, and one
that does not claim it has it closed the moment it returns), and P2.6.7 built
the relay on top of it. The reference shim serves one `AF_UNIX`
`SOCK_SEQPACKET` socket at `$XDG_RUNTIME_DIR/designation.sock` — a sibling of
`wayland-0`, announced by nothing, mode `0700`, bound before the app is forked
— holds **one** connection at a time (the first holds until it closes; a
second is accepted and closed with EOF), queues nothing itself (a designation
with no connected app is closed, and a connected app that does not read pins
them in the kernel only until the shim socket's send buffer is full — a few
hundred — before the connection is dropped), and relays each designation as
**one message**: the byte-identical
`vitrin_shim_session.designation` frame at protocol version 2, plus exactly one
`SCM_RIGHTS` descriptor. The socket accepts nothing back. The full app-facing
contract — the version pin, the receive contract and a C snippet decodable
with the Apache-2.0 header alone — is on the shim-session page under
[*What the app connects to*](./09-vitrin_shim_session.md#what-the-app-connects-to);
that is the reference shim's contract and not this protocol's, and an
alternate shim MAY relay differently.

## Revocation cannot recall a delivered descriptor

**This is the limitation of this interface that will be misread if it is left
unstated, and it is stated in the IDL's normative `<description>` text as well
as here.**

A file descriptor that has crossed a socket is **kernel authority**. No
revocation, no expiry, no dead-man chord and no core-side bookkeeping closes it
in another process. Revoking the grant stops **future** designations and kills
the grant row; every descriptor **already delivered** keeps working until its
realm dies. That holds on both connections, the asking client's and the realm's.

The human reads the same sentence where they revoke: the reference core prints
it on its grants panel, which also lists what each grant has handed over. A test
in the core compares the three texts.

So PRD P2's *"revocation is immediate and transitive"* is **false for
designations already made**. The residue ends with the **realm**, not with the
grant.

This is inherent to handing out descriptors at all rather than a defect in any
implementation, and **no attenuation of a designation grant removes it**. A
deployment that cannot accept the residue must not serve `designate_file`.
E3.7's durable designation grants multiply exactly this residue rather than
reducing it, which is why it is exported as a limitation of artifact C5
(`docs/plan/02-phase-2-semantic-epochs.md` §1, risk R2.10) rather than left for
that epic to discover.

Two things this does *not* say. It does not say a designation is unbounded: what
reaches the realm is a descriptor of one file, chosen by a human, and the
realm's confinement still bounds everything else it can reach. And it does not say
revocation is useless: an agent that has been revoked cannot ask again, which
is the half revocation *can* deliver.

## What this facet is not

It designates. It does not enumerate, browse, `stat`, or open by name. There is
no request that lists what a previous designation covered, no request that
re-opens one, and no request that revokes one — the last because there would be
nothing for it to do (see above).

A subtree arrives as **one directory fd** that the asking agent walks with the
kernel's own `openat`. That descriptor **names** a subtree and does not confine
its holder to it: the containment of the core's own resolution (no symlink,
nothing above the root the deployment chose) is a property of that one open and
is not carried by the descriptor it returned.

## Lifecycle

The facet comes into existence when a principal calls
[`get_powerbox`](./04-vitrin_grant.md#get_powerbox) on a grant, which allocates
the client-supplied `new_id` and binds it to this interface. Minting is always
structurally successful and is **not an authority oracle**: a server mints
successfully whatever the grant holds and whether or not it has resolved, and
the *use* is what is judged — so a facet minted from a grant whose effective
verb set lacks `designate_file`, or that has not resolved `granted`, refuses
every ask `not_granted`. That is what the reference core does: issue #322
landed the mint, and P2.6.6 the picker behind the ask; see [Served
status](#served-status).

It is grant-derived, so it follows the inert-object rule: when its grant dies
(expiry or revocation) the facet goes **inert**, and requests on it are refused
*recoverably* via [`vitrin_grant.refused`](./04-vitrin_grant.md#refused), never
`invalid_object`. Neither version defines a destructor; the object lives for
the connection and its id is never reused.

## Requests

### request_file

`request_file(mode: mode)` — **since version 2**

| arg | type | description |
|---|---|---|
| `mode` | `uint` — enum [`mode`](#mode) | the access this ask is **for**; the human may narrow it |

Raises the core-drawn picker for a single file and, on the human's
confirmation, delivers its descriptor.

**Delivery class:** **reply-bearing**. Exactly one terminal per request, in
request order, never coalesced — and it is one of **three**:

| terminal | when | answered by |
|---|---|---|
| [`designated(…)`](#designated) | the human chose and the core resolved the choice safely | the human |
| [`refused(code)`](#refused) | the ask was **admitted** and still produced no descriptor | the human, the core's own safety check, or the core declining to raise a card ([`busy`](#refusal)) |
| [`vitrin_grant.refused(designate_file, …)`](./04-vitrin_grant.md#refused) | the chokepoint declined the ask; **nothing reached the human** | the chokepoint |

A three-way one-of rather than the usual pair, because there are genuinely two
different questions with two different answerers: the chokepoint decides
whether this grant may ask, and the human decides what to designate.
Collapsing them would make *"the human said no"* indistinguishable from *"your
grant expired"* — and an agent must be able to tell those apart, because one is
worth asking again and the other is not.

**This pair reached three first, and is no longer alone.**
[`vitrin_egress.request_connect`](19-vitrin_egress.md#three-terminals-not-two)
(P2.7.2) is the third member of the family, on an argument that shares nothing
with this one but the arity — its extra arm is the *far end's* non-answer, not a
second answerer. Recorded on both pages because *"the only request with three
terminals"* is exactly the sentence that went stale when these two facets landed
on parallel branches; [conventions
§6.1](00-conventions.md#61-reply-bearing-requests) holds the whole table and
says why no tool checks it.

**`mode` is what the agent asks for, never what it gets.** It selects which
picker chrome the human sees: a `read` ask is an open dialog, a `read_write`
ask is one that also offers to create. The human may narrow it, and
[`designated.mode`](#designated) carries the **effective** answer — the same
shape [`resolved.verbs`](./04-vitrin_grant.md#resolved) has toward
`request_grant`'s `verbs`.

Pipelining is legal and terminals pair in request order, exactly as
[`capture_frame`](./06-vitrin_view.md)'s do. Asks are rate-limited by the
grant's `max_event_rate` like every other use of a grant, which is what stops
an agent raising pickers faster than a human can dismiss them; the
per-principal single-card rule ([`busy`](#refusal)) is the other half of the
same protection. An ask that ended before any card was up is paced too: the
server MAY answer `busy` for a moment after it (one second in the reference
core). And so are pickers the human turns down: a server MAY answer `busy` for a
while after several in a row were dismissed, left until they expired, or taken
away by a disconnect. The reference core does so from the second on, for 5
seconds and then twice as long each time, up to 10 minutes; a chosen file, or an
hour without a refused picker, starts it over.

**Request-order pairing is normative, and it is a named open gap here.** The
rule above binds every implementation, and **the reference core's designation
machinery does not meet it** — a live mispairing now that the core serves the
verb, not a latent one; it was recorded before P2.6.6 landed rather than found
afterwards, and the *do not pipeline* advice below is what a client acts on.
The shape of the miss is structural rather than a slip: an
ask that is
*admitted* has its terminal owed across human time — seconds, or the whole
deadline — while a second ask arriving behind it is refused
[`busy`](#refusal) inside its own dispatch turn and answered immediately, so the
second terminal precedes the first and a client pairing positionally mispairs
them. Closing it needs **per-facet ordering state** — a queue that holds a
synchronous refusal until every earlier ask on the same facet has been answered
— which the enforcement chokepoint does not have.
[`request_connect`](./19-vitrin_egress.md#request_connect) has the same shape —
its admitted terminal is the *far end's* answer — and does not have the gap: the
reference core queues its terminals per grant, refusals included. Designation is
the sole instance.

Until it closes, **do not pipeline designation asks**: send one, wait for its
terminal, send the next. [`refused`](#refused) carries **no `designation_id`**
— its only argument is the code — so out-of-order terminals cannot be re-paired
after the fact, and a signature is immutable forever, so the id cannot be added
to that event; a `since`-gated sibling event would be the only route and none is
reserved for. This is written down so the condition is met as a known one rather
than found through a client that pairs positionally.

### request_dir

`request_dir()` — **since version 2**

No arguments. Raises the core-drawn picker for a single directory and, on the
human's confirmation, delivers **one directory fd** naming that subtree **to the asking
agent**; [the realm receives nothing](#a-directory-reaches-the-asking-agent-only).
Otherwise identical to [`request_file`](#request_file) in delivery class, terminals,
ordering, rate limiting, and the absence of any steering argument.

**A subtree is one descriptor, not a batch.** That is the
[one-fd-per-message](./00-conventions.md) framing invariant doing real work
rather than being worked around. The descriptor does not contain the agent's
walk — `..` and an absolute path leave the subtree as they leave any directory —
so an agent that wants to stay inside resolves with `openat2` and
`RESOLVE_BENEATH`. It is also why there is no request that
designates several files at once: a picker that let a human multi-select emits
one [`designated`](#designated) per file.

**No `mode` argument, deliberately**, and the asymmetry with `request_file` is
argued rather than accidental. `request_file`'s `mode` selects which picker
chrome the human sees; a subtree picker has one chrome, so a mode here would
steer nothing — and it would put the widest ask this verb can make (read-write
over a whole subtree) into the least visible place. The human's tick in the
picker decides it, and `designated.mode` carries the answer, so nothing is left
unstated on the wire. A chrome-selecting mode for directories, if ever needed,
is a `since`-gated sibling request; this signature is frozen forever.

## Events

### designated

`designated(fd: fd, designation_id: uint, kind: kind, mode: mode, name: string)` — **since version 2**

| arg | type | description |
|---|---|---|
| `fd` | `fd` | the designated file or directory descriptor; ownership transfers to the receiver, which MUST close it |
| `designation_id` | `uint` | the core's **opaque** id for this designation, matching the journal record and the realm's `designation` |
| `kind` | `uint` — enum [`kind`](#kind) | file, or directory subtree |
| `mode` | `uint` — enum [`mode`](#mode) | the **effective** access the human approved |
| `name` | `string` (max 255 bytes) | basename of what the human chose, **for display only** |

Exactly one per successful ask, in request order, never coalesced, carrying
**exactly one** fd. Ownership transfers to the receiver, which MUST close it
after use; the core closes its own copy after sending.

**This fd outlives the grant** — see [revocation cannot recall a delivered
descriptor](#revocation-cannot-recall-a-delivered-descriptor) — and, for a
file, **it shares its file offset with the realm's copy**, so a read by either party moves the
other's cursor; see [the two halves share one file
offset](#the-two-halves-share-one-file-offset).

`kind` is redundant with which request was answered, since terminals pair in
request order, and is carried anyway so a receiver that logs — or that hands
the descriptor onward — need not reconstruct it from a request it may no longer
have.

`mode` describes what the core **opened the descriptor with**. It is not a
promise about the file's permissions, which the kernel enforces and may change
underneath any holder.

### refused

`refused(code: refusal)` — **since version 2**

| arg | type | description |
|---|---|---|
| `code` | `uint` — enum [`refusal`](#refusal) | why the ask produced no descriptor |

The terminal of an ask that the chokepoint **allowed** and that still yielded
nothing — the human's answer, the core's own refusal to designate what they
chose, or the core's refusal to raise a card for this ask at all
([`busy`](#refusal), the one code of the four for which nothing reached the
human). Exactly one per refused ask, in request order, never coalesced — and
[request order is the one rule here no implementation yet keeps](#request_file).

**Not a second enforcement voice.** Authority questions are answered by
[`vitrin_grant.refused`](./04-vitrin_grant.md#refused), from the one
chokepoint, for every verb. This event answers a different question the
chokepoint never sees, and reading a code here as an authority verdict is a
mistake: **every code below is compatible with a perfectly live grant.**

**This event is not an oracle about the filesystem**, and the codes are chosen
so it cannot become one. None of them says anything about what exists, what is
readable, or where the human was looking. A code that distinguished *"you chose
a file you may not open"* from *"you cancelled"* would let an agent probe the
human's filesystem one prompt at a time, which is exactly the power a powerbox
exists to deny.

A refused ask leaves **no residue**: no descriptor was delivered, the realm was
told nothing, and the journal records the ask and its outcome. Asking again is
legal and is bounded by the same rate ceiling as any other use.

## Enums

### mode

The access a designation carries. Values are immutable and entries append; an
out-of-range value is fatal `invalid_argument`.

| entry | value | meaning |
|---|---|---|
| `read` | 0 | the descriptor is opened for reading, so the holder cannot change the contents through it; [what else it may do](#the-isolation-it-needs) depends on what confines it |
| `read_write` | 1 | opened for reading and writing, so the holder may change or truncate what it names |

**There is no write-only rung, deliberately.** The pair exists to be put to a
human in one sentence — *may this app read it, or read and change it* — and a
third rung whose difference the human cannot act on is prompt noise rather than
attenuation. A save-only flow is served by `read_write`.

### kind

What a designated descriptor names. Values are immutable and entries append; an
out-of-range value is fatal `invalid_argument`.

| entry | value | meaning |
|---|---|---|
| `file` | 0 | a single file |
| `directory` | 1 | a directory, designating the whole subtree beneath it as one descriptor |

### refusal

Why an admitted ask produced no descriptor. Answers are exhaustive rather than
optional: every ask the chokepoint allows gets exactly one terminal, and an ask
that designated nothing says why.

| entry | value | meaning |
|---|---|---|
| `cancelled` | 0 | the human dismissed the picker without choosing — the ordinary answer; asking again later is legal |
| `timed_out` | 1 | the picker was raised and expired unanswered, on the deployment's own deadline; distinct from `cancelled` because **nobody decided anything** |
| `busy` | 2 | **no card could be raised for this principal right now**, so nothing reached the human and asking again later is legal — either one is already up for it (at most one at a time, the consent-fatigue shape [`busy`](./04-vitrin_grant.md#outcome) already names at petition time), or its previous ask ended a moment ago without any card, or the human turned down its last pickers one after another, or the deployment's designation ledger is at its own resource bound |
| `unresolvable` | 3 | the core **would not** designate anything: its picker folder could not be listed, so no card went up, or the human chose and the entry could not be resolved without following a symlink, the path lost a race between the confirmation and the open, or what a `file` ask named is not a regular file (a FIFO, a socket, a device, a directory). The core refuses rather than delivering a descriptor that may not name what the human saw. It says **nothing** about whether the entry exists |

The set is deliberately small, and each entry is distinguished only because it
means something different to a client deciding whether to ask again — which is
the only decision this event informs.

**This enum is where "no card could be raised" is answered**, which the header
sentence would otherwise hide: three of the four codes describe a card that
*was* raised, and `busy` describes an admitted ask for which none was. It
belongs here rather than in
[`vitrin_grant.refusal`](./04-vitrin_grant.md#refusal) because it is discovered
*after* the chokepoint admitted the ask — the boundary between the two voices —
and because that enum's `capacity` means the deployment is at its **realm**
limit, an answer about a different mechanism.

**`busy`'s four conditions are deliberately not distinguished.** The retry advice
is identical, and merging them refuses to widen a cross-principal observation.
It does not *remove* one, and saying so is the honest version: an agent with no
ask of its own outstanding that hears `busy` learns that the deployment's
designation capacity is exhausted by somebody else — one bit, at whatever rate
its `max_event_rate` allows, on the same terms
[`capacity`](./04-vitrin_grant.md#refusal) states for `realm_launch`. A
deployment that cannot afford it bounds its ledger per principal, which the
one-card rule already very nearly does.

**No SDK typed-exception mapping exists**, and that is recorded rather than
invented: the Python SDK returns this event as a value rather than raising it —
a human declining to hand over a file is the system working, not an error — so
naming four exceptions a second implementation would then be obliged to
transcribe would be fiction
([conventions § 5.3](./00-conventions.md#53-recoverable-errors)).

## Failure modes

*Fatal (the connection dies).* Sending any of this interface's opcodes on a
version-1 connection is `invalid_opcode`, as is an opcode this interface does
not define. An out-of-range `mode` on `request_file` is `invalid_argument`. A
frame whose declared size or `fd_count` disagrees with the signature is
`oversized` or `fd_violation` — and `designated` is one of the protocol's four
fd-bearing messages, so its `fd_count` **must** be 1 in the header *and* an fd
must actually accompany the frame; either disjunct alone failing is
`fd_violation` ([conventions § 2.4](./00-conventions.md#24-the-one-fd-per-message-invariant)).

*Recoverable.* Either [`refused`](#refused) above, or
`vitrin_grant.refused(designate_file, code, retry_after_ms)`:

| code | when |
|---|---|
| `not_granted` | the grant never held `designate_file`, or has not resolved `granted` — the answer every ask got before P2.6.6, and still the answer through a facet whose grant lacks the verb |
| `expired` | the grant's expiry passed |
| `revoked` | the grant was revoked |
| `rate_limited` | the grant's token bucket is empty; `retry_after_ms` > 0 |
| `internal` | a server-side failure while carrying the ask out — including a deployment with no picker root it can open, which answers this rather than serving a verb with nothing behind it |

**That set is now closed**, and the four codes it excludes are excluded for
three different reasons rather than one. `no_surface` is never produced: a
designation reaches the realm's *shim*, which exists whether or not its app has
committed a surface. **`capacity` is never produced**, and it is the code most
likely to be reached for by mistake — a card already up for this principal, or
a designation ledger at its own resource bound, both genuinely resemble it.
Both are answered on **this** facet by [`refused(busy)`](#refusal), because both
are discovered *after* the chokepoint admitted the ask; `capacity` means the
deployment is at its **realm** limit, and a server that voiced it here would
tell an agent it could launch no realm. **`preempted` is never produced**: it
mutes something delivered *into* the human's realm past the human, and an ask
whose whole purpose is to put a card in front of that same human is refused by
their presence only if presence is read backwards. **`consent_held` is never
produced *for a designation ask*** — a second card in front of one human is a
real hazard, and it is answered by `busy` where the card is. The reason is the
**admission boundary**, not any ignorance on the chokepoint's part: the
chokepoint can perfectly well learn that a card of this principal's is up — it
learns exactly that from the mechanism it consults, and it acts on that
knowledge to mute the same principal's actuation, one paragraph down. What it
may not do is answer the ask's *own* terminal for a condition found **after** it
admitted the ask; and `busy`'s last condition, a ledger at its resource bound,
is deployment-wide state rather than anything about this principal's screen.

`consent_held` **does** reach this facet in the other direction, and reading the
paragraph above as covering both is the misreading to avoid — see
[while an ask is pending](#while-an-ask-is-pending). P2.6.6 closed the set; it
was left open by P2.6.5, and the IDL's own note that a server "must not read the
silence as licence" is what the closure discharges.

## Flows

Direction key: **A→C** agent→core, **C→A** core→agent, **C→S** core→shim.

### 1. A deployment that does not serve the verb

```
1. A→C  vitrin_realm.request_grant(…, verbs=designate_file, …)
2. C→A  vitrin_grant.resolved(unsupported, 0, once, 0)
```

Every deployment before P2.6.6, and any deployment that declines the verb now,
the reference core [at an isolation that cannot hold the
file](#the-isolation-it-needs) included: this is the whole interaction. A petition mixing `designate_file` with a
served verb is refused **whole**, never narrowed to the served remainder.

### 2. The served path (the reference core since P2.6.6)

```
1. [grant resolved granted with verbs=designate_file]
2. A→C  vitrin_grant.get_powerbox(powerbox=9)     [structural mint, no reply]
3. A→C  vitrin_powerbox.request_file(mode=read_write)
4.      [the core draws the picker; the human chooses]
5. C→A  vitrin_powerbox.designated(fd, id=7, kind=file, mode=read, "notes.txt")
6. C→S  vitrin_shim_session.designation(fd, id=7, kind=file, mode=read,
                                        "notes.txt")
```

Step 5 shows the narrowing that makes `designated.mode` load-bearing: the ask
was `read_write` and the human approved `read`.

### 3. The human declines

```
1. A→C  vitrin_powerbox.request_file(mode=read)
2. C→A  vitrin_powerbox.refused(cancelled)
```

The grant is live throughout. Nothing was delivered, the realm was told
nothing, and asking again is legal.

### 4. Minting without the verb

```
1. [grant resolved granted with verbs=observe only]
2. A→C  vitrin_grant.get_powerbox(powerbox=9)   [legal; mints fine]
3. A→C  vitrin_powerbox.request_dir()
4. C→A  vitrin_grant.refused(designate_file, not_granted, 0)
```

The mint succeeds and the *use* refuses. Refusing at mint time would turn the
mint into an oracle for what a grant holds.

Since issue #322 this is exactly what the reference core does, rather than the
shape a conforming server would have — and until P2.6.6 it was the answer for
**every** verb set, not only `observe`, because no grant anywhere carried
`designate_file`; now it is the answer for every grant whose effective verb set
lacks the bit. The same four lines against a still-**pending** grant give the
same answer:
minting before resolution is legal, and "use while pending, through an
ungranted facet" is one of the things
[`not_granted`](./04-vitrin_grant.md#refusal) names.

## The socket half: what a `net:` grant names

The other designation this protocol makes is a connection, and it has [a facet
of its own](./19-vitrin_egress.md). What it shares with this one is the rule that
the grant holds what the human approved and not a way to find it again. Here
that is a descriptor instead of a path. There it is this:

> A `net:` grant names a **host** and the **addresses that host resolved to at
> grant time**. Both bound every use. A server MUST look the host up before the
> human is asked, MUST hold the addresses in the grant itself, and MUST refuse
> `not_granted` a connection that would lead to any other address, whether the
> use names the host or an address. Each host of an `egress_template:` list is
> held to the same.

The full statement is at [the `net:`
prefix](./04-vitrin_grant.md#a-net-grant-is-pinned-to-addresses).

## Growth

- **`request_connect` and the `egress` verb — a facet of its own, not a
  request here.** `docs/plan/02-phase-2-semantic-epochs.md` E2.7 (P2.7.2) was
  drafted as a `request_connect(host, port)` on **this** interface, delivering
  a connected socket, on the reasoning that egress is "the socket analog of
  `request_file`". `interface/@verb` is **one value per interface** — it is what
  generates the single-site authority check — and this interface already
  declares `designate_file`, so a second verb's requests would reach the
  chokepoint with no entry. That is precisely the failure the
  [layout split](./04-vitrin_grant.md#get_layout_arrange) exists to prevent, so
  **`egress` takes its own facet interface and its own `get_*` mint on
  `vitrin_grant`**, exactly as the layout pair was forced to. The plan's
  sentence is the thing that was wrong, and it is corrected under E2.7's own
  issue rather than here; this interface stays a `designate_file` facet at
  every version.
- **A chrome-selecting `mode` for `request_dir`.** A `since`-gated sibling
  request, never arguments added to `request_dir`.
- **Further `mode` or `kind` entries.** Appended enum entries; values are
  immutable.
- **Re-designation and enumeration.** Not reserved for. A request that re-opened
  a previous designation would put an id where a human's choice belongs, and a
  request that enumerated live designations would be the filesystem oracle
  [`refused`](#refused) is written to deny. Either would need its own answer to
  those objections, not a widening of these two requests.

## Version history

| Version | Change |
|---|---|
| 1 | interface not defined |
| 2 | `request_file` (request opcode 0), `request_dir` (opcode 1), `designated` (event opcode 0), `refused` (opcode 1); enums `mode`, `kind`, `refusal`; minted by `vitrin_grant.get_powerbox`; exercises the `designate_file` verb (64) |

