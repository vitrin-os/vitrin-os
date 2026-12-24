// SPDX-License-Identifier: MPL-2.0
//! The core's half of the egress proxy link (P2.7.3 and P2.7.4, issues #197 and
//! #198).
//!
//! A realm has no route out. What it has, in a session started with
//! `--egress-proxy`, is a listening socket on its own loopback, and the
//! process that accepts on it is `vitrin-egress-proxy`: started beside this
//! one, never by it, and outside every realm. That process speaks to the apps
//! and to the far ends. This module speaks only to that process, in the frames
//! [`vitrin_egress_proxy`] defines, and no byte of any connection passes
//! through here.
//!
//! # Who decides
//!
//! The chokepoint, for every connection ([`crate::enforcement`]). This module
//! carries questions to it and answers back, and holds three things the proxy
//! cannot know:
//!
//! - **which realm a connection came from**: the core numbers the listening
//!   sockets it hands over, and a question names one of its numbers;
//! - **which rows the proxy has connections under** ([`Egress::sweep`]): the
//!   proxy is told the moment one stops being live, and closes them;
//! - **which of its own requests are unanswered** ([`Opening`], [`LookingUp`]):
//!   a principal's `request_connect` is owed exactly one terminal, whatever
//!   becomes of the proxy.
//!
//! # Names
//!
//! This process resolves none. The proxy does, and only when it is asked to
//! ([`ToProxy::Lookup`]): once for each host of a petition, whose card and row
//! then hold what it found, and once for each connection to a name a live grant
//! already has.
//! What is found is not kept here. The petition's goes into its row, and a
//! connection's back to the chokepoint, which compares it with the row's. What
//! the proxy is told to connect to is always addresses that comparison let
//! through, so what a name leads to a moment later is nothing to anybody.
//!
//! # When the proxy goes away
//!
//! It closes every connection it made for this core, and the core settles what
//! it was owed as `internal`. Nothing stays open that nobody could close. The
//! core keeps the realms' listening sockets and tries the proxy again once a
//! second, so a restarted one serves the same realms, under rows that still say
//! what their names led to. A petition whose name it was looking up waits for
//! it, as long as a petition waits for anything.
//!
//! The runtime half (event loop, connections) is in [`crate::session`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use calloop::RegistrationToken;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
use vitrin_egress_proxy::{ToProxy, DIAL_TIMEOUT, VERSION};
use vitrin_ipc::{Connection, Outbox, TransportError};
use vitrin_protocol::generated::vitrin_egress::Failure;
use vitrin_protocol::generated::vitrin_grant::Refusal;

use crate::enforcement::Onward;
use crate::grants::{ConnectionStanding, GrantId, GrantTable, Lookup, NetEndpoint, RealmId};
use crate::identity::PrincipalIdentity;
use crate::petitions::{ConnectionId, PetitionId};
use crate::principal::PrincipalServer;

/// How long the core waits for the proxy to settle a `request_connect`: its
/// own deadline for connecting, and time to say so.
///
/// A lookup has as long. The proxy cannot cut one short, so past this the core
/// stops waiting, and what the proxy says later is about nothing.
const OPEN_DEADLINE: Duration = DIAL_TIMEOUT.saturating_add(Duration::from_secs(5));

/// The most lookups for petitions the proxy has in hand at once, everybody's
/// together: sixteen of the longest templates, and half of what the proxy takes.
/// A petition that goes away does not end its lookups. The next petition waits
/// its turn.
const MAX_PETITION_LOOKUPS: usize = 16 * crate::realm::MAX_TEMPLATE_HOSTS;

/// How many petitions are looked up for one identity in a burst, and how
/// long until each further one (P2.7.4, issue #198).
///
/// Nobody has approved the petitioner when the name it chose leaves this
/// machine, and a name can carry a message. The petition caps do not bound
/// that: a host without an address gives its slot back at once, and so does a
/// petitioner that leaves. This is counted for the identity, so a new
/// connection starts with what the last one left. A petition past it is not
/// refused; it waits, as it does for a proxy that is away.
///
/// A petition for a template counts once, whatever is on its list: the names
/// are the operator's, and which list was asked for is all the petitioner can
/// say with it.
const PETITION_LOOKUP_BURST: u32 = 8;
const PETITION_LOOKUP_EVERY: Duration = Duration::from_secs(10);

/// The most `request_connect`s one connection may have in hand at once: being
/// looked up, being connected, or answered with a socket that waits for its
/// turn to go out. One past it is answered `internal`, because each can cost
/// this process a descriptor.
pub(crate) const MAX_OPENING: usize = 16;

/// One thing the proxy was asked for, by the number the core gave it: a
/// principal's connection, or a name to look up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ConnectId(u32);

impl ConnectId {
    pub fn new(id: u32) -> Self {
        Self(id)
    }
}

impl fmt::Display for ConnectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "connect-{}", self.0)
    }
}

/// How one admitted `request_connect` ended.
#[derive(Debug)]
pub(crate) enum ConnectEnd {
    /// The proxy's end of a connected socket.
    Connected(OwnedFd),
    /// What the far end did instead.
    Failed(Failure),
    /// The core hands nothing over, and says why in the grant's own voice.
    Denied(Refusal),
}

impl ConnectEnd {
    /// The journal's word for it.
    pub fn label(&self) -> &'static str {
        match self {
            ConnectEnd::Connected(_) => "connected",
            ConnectEnd::Failed(reason) => vitrin_protocol::terminals::egress_failure_label(*reason),
            ConnectEnd::Denied(Refusal::Revoked) => "revoked",
            ConnectEnd::Denied(Refusal::Expired) => "expired",
            ConnectEnd::Denied(_) => "internal",
        }
    }
}

/// One `request_connect` the proxy is working on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Opening {
    /// Whose it is.
    pub connection: ConnectionId,
    /// The row that admitted it.
    pub grant: GrantId,
    deadline: Instant,
    /// Its name led nowhere, so the proxy was not asked: it ends with the turn.
    nowhere: Option<Failure>,
}

/// Whose name the proxy is looking up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LookingUp {
    /// One of a petition's hosts: what is found is what the human approves and
    /// the row holds.
    Petition { petition: PetitionId, host: String },
    /// A connection's, which is judged again with what is found.
    Connection {
        asked: Asked,
        endpoint: NetEndpoint,
        /// The row it was judged on the first time.
        grant: GrantId,
    },
}

impl LookingUp {
    /// Whether it is for a `request_connect` made on `connection`.
    fn is_for(&self, connection: ConnectionId) -> bool {
        matches!(self, LookingUp::Connection { asked: Asked::Principal(id), .. }
            if *id == connection)
    }

    /// The row it was started under.
    fn grant(&self) -> Option<GrantId> {
        match self {
            LookingUp::Petition { .. } => None,
            LookingUp::Connection { grant, .. } => Some(*grant),
        }
    }
}

/// Who asked for a connection, and where the answer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// A principal, by `request_connect` on this connection.
    Principal(ConnectionId),
    /// An app, by the proxy's number for the question and for its realm.
    App { ask: u32, realm: u32 },
}

/// What one end of the wait for the proxy leaves to be done
/// ([`Egress::sweep`]).
pub(crate) enum Over {
    /// Give the principal this end.
    Opening(ConnectId, Opening, ConnectEnd),
    /// Go on with this, or without it.
    Lookup(ConnectId, LookingUp, Option<Lookup>),
}

/// The connection to the proxy.
pub(crate) struct Link {
    pub id: ConnectionId,
    /// Judges the connections no grant covers.
    pub server: PrincipalServer,
    pub outbox: Outbox,
    pub token: RegistrationToken,
}

/// Everything the core holds about the proxy: see the module docs.
#[derive(Default)]
pub(crate) struct Egress {
    /// `--egress-proxy`; `None` is a session without one.
    socket: Option<PathBuf>,
    /// Whether the last attempt to reach it failed, so that the log says so
    /// once and not every second.
    unreachable: bool,
    link: Option<Link>,
    /// Whether the proxy answered this link's greeting.
    greeted: bool,
    /// Frames for the proxy, in order, waiting for a turn to be sent in. One
    /// queue for all of them, because the order is what makes teardown safe
    /// ([`vitrin_egress_proxy`]).
    queue: VecDeque<(Vec<u8>, Option<OwnedFd>)>,
    /// The realms with a listening socket, by the number the proxy knows them
    /// by. A number is never used twice, so a question about a realm that
    /// ended cannot be taken for one about its successor.
    realms: BTreeMap<u32, (RealmId, OwnedFd)>,
    next_realm: u32,
    opening: BTreeMap<ConnectId, Opening>,
    /// Numbered with the openings: one answer cannot be taken for the other's.
    looking_up: BTreeMap<ConnectId, (LookingUp, Instant)>,
    /// How far ahead of the clock each identity's lookups for petitions are
    /// ([`PETITION_LOOKUP_EVERY`] each). Bounded by the configured identities:
    /// only a verified one petitions.
    spent: BTreeMap<PrincipalIdentity, Instant>,
    next_connect: u32,
    /// The rows the proxy was told admitted something, and not yet that they
    /// ended.
    told: BTreeSet<GrantId>,
    /// The timer for the next instant a told row or an opening runs out.
    pub alarm: Option<(Instant, RegistrationToken)>,
}

impl Egress {
    pub fn new(socket: Option<PathBuf>) -> Self {
        Self {
            socket,
            ..Self::default()
        }
    }

    /// Whether this session was given a proxy at all.
    pub fn is_configured(&self) -> bool {
        self.socket.is_some()
    }

    /// Reach the proxy, if there is one to reach and no link to it yet.
    ///
    /// Never blocks: a proxy whose queue is full is one to try again later.
    pub fn dial(&mut self) -> Option<Connection> {
        let socket = self.socket.as_deref()?;
        if self.link.is_some() {
            return None;
        }
        match open(socket) {
            Ok(conn) => {
                self.unreachable = false;
                Some(conn)
            }
            Err(err) => {
                if !std::mem::replace(&mut self.unreachable, true) {
                    tracing::warn!(
                        socket = %socket.display(),
                        %err,
                        "the egress proxy cannot be reached: every connection is refused until it \
                         is. Trying again every second"
                    );
                }
                None
            }
        }
    }

    /// Take a new link, and greet the proxy on it.
    pub fn attach(&mut self, link: Link) {
        self.greeted = false;
        self.queue.clear();
        self.link = Some(link);
        self.queue(&ToProxy::Hello { version: VERSION }, None);
        self.wake();
    }

    /// The proxy answered the greeting: tell it which realms to serve.
    /// `false` if it had answered already.
    pub fn greeted(&mut self) -> bool {
        if std::mem::replace(&mut self.greeted, true) {
            return false;
        }
        for realm in self.realms.keys().copied().collect::<Vec<_>>() {
            self.announce(realm);
        }
        true
    }

    /// Whether the proxy can be asked for anything.
    pub fn is_ready(&self) -> bool {
        self.greeted
    }

    /// Whether `id` is the link.
    pub fn is_link(&self, id: ConnectionId) -> bool {
        self.link.as_ref().is_some_and(|link| link.id == id)
    }

    /// The server for connections no grant covers.
    pub fn server(&mut self) -> Option<&mut PrincipalServer> {
        self.link.as_mut().map(|link| &mut link.server)
    }

    /// The link is gone. Returns it, with everything it leaves unanswered.
    ///
    /// The proxy closes its connections when it loses the link, so there is
    /// nothing left for a row to be told about. An app that waited is one of
    /// them, and a petition is looked up again when there is a proxy to ask.
    pub fn detach(&mut self) -> Option<(Link, Vec<Over>)> {
        let link = self.link.take()?;
        self.greeted = false;
        self.queue.clear();
        self.told.clear();
        let openings = std::mem::take(&mut self.opening).into_iter();
        let lost =
            |(id, opening)| Over::Opening(id, opening, ConnectEnd::Denied(Refusal::Internal));
        let mut over: Vec<Over> = openings.map(lost).collect();
        let lookups = std::mem::take(&mut self.looking_up).into_iter();
        over.extend(lookups.filter_map(|(id, (whose, _))| {
            let owed = matches!(
                whose,
                LookingUp::Connection {
                    asked: Asked::Principal(_),
                    ..
                }
            );
            owed.then_some(Over::Lookup(id, whose, None))
        }));
        Some((link, over))
    }

    /// Serve `realm` on its listening socket, now and after every reattach.
    pub fn serve_realm(&mut self, realm: RealmId, listener: OwnedFd) {
        let number = self.next_realm;
        self.next_realm += 1;
        self.realms.insert(number, (realm, listener));
        if self.greeted {
            self.announce(number);
            self.wake();
        }
    }

    fn announce(&mut self, number: u32) {
        let Some((realm, listener)) = self.realms.get(&number) else {
            return;
        };
        match listener.try_clone() {
            Ok(copy) => self.queue(&ToProxy::Listen { realm: number }, Some(copy)),
            Err(err) => tracing::error!(
                %realm,
                %err,
                "the realm's listening socket could not be copied for the egress proxy; its apps' \
                 connections will not be answered"
            ),
        }
    }

    /// The realm the proxy means by `number`, if it still has one.
    pub fn realm(&self, number: u32) -> Option<&RealmId> {
        self.realms.get(&number).map(|(realm, _)| realm)
    }

    /// Tell the proxy that an app's connection was refused.
    pub fn refuse(&mut self, ask: u32, code: Refusal, retry_after_ms: u32) {
        let frame = ToProxy::Refuse {
            ask,
            code,
            retry_after_ms,
        };
        self.queue(&frame, None);
        self.wake();
    }

    /// The number [`Self::go_on`] would answer with, or `None` when it would
    /// not: there is no proxy, or the principal, for whom `held` sockets
    /// already wait for their turn to be handed over, is at [`MAX_OPENING`].
    pub fn room_for(&self, asked: Asked, held: usize) -> Option<ConnectId> {
        let full = match asked {
            Asked::App { .. } => false,
            Asked::Principal(connection) => {
                let opening = self.opening.values();
                let opening = opening.filter(|opening| opening.connection == connection);
                let looking_up = self.looking_up.values();
                let looking_up = looking_up.filter(|(whose, _)| whose.is_for(connection));
                opening.count() + looking_up.count() + held >= MAX_OPENING
            }
        };
        (self.greeted && !full).then_some(ConnectId(self.next_connect))
    }

    /// Do what the chokepoint has done with one connection
    /// ([`crate::enforcement::UseEnv::connect`]).
    pub fn go_on(
        &mut self,
        asked: Asked,
        held: usize,
        grant: GrantId,
        endpoint: &NetEndpoint,
        onward: Onward,
        now: Instant,
    ) -> Option<ConnectId> {
        let connect = self.room_for(asked, held)?;
        let nowhere = match &onward {
            Onward::Nowhere(reason) => Some(*reason),
            Onward::LookUp | Onward::Connect(_) => None,
        };
        let frame = match (asked, onward) {
            (_, Onward::LookUp) => {
                let whose = LookingUp::Connection {
                    asked,
                    endpoint: endpoint.clone(),
                    grant,
                };
                self.look_up(whose, &endpoint.host, now);
                return Some(connect);
            }
            (Asked::App { ask, .. }, Onward::Nowhere(reason)) => {
                Some(ToProxy::Fail { ask, reason })
            }
            (Asked::App { ask, .. }, Onward::Connect(addresses)) => {
                self.told.insert(grant);
                Some(ToProxy::Allow {
                    ask,
                    grant: grant.as_u64(),
                    addresses,
                })
            }
            (Asked::Principal(_), Onward::Nowhere(_)) => None,
            (Asked::Principal(_), Onward::Connect(addresses)) => {
                self.told.insert(grant);
                Some(ToProxy::Open {
                    ask: connect.0,
                    grant: grant.as_u64(),
                    addresses,
                    port: endpoint.port,
                })
            }
        };
        if let Asked::Principal(connection) = asked {
            self.next_connect = self.next_connect.wrapping_add(1);
            let opening = Opening {
                connection,
                grant,
                deadline: now + OPEN_DEADLINE,
                nowhere,
            };
            self.opening.insert(connect, opening);
        }
        if let Some(frame) = frame {
            self.queue(&frame, None);
            self.wake();
        }
        Some(connect)
    }

    fn look_up(&mut self, whose: LookingUp, host: &str, now: Instant) {
        let connect = ConnectId(self.next_connect);
        self.next_connect = self.next_connect.wrapping_add(1);
        self.looking_up
            .insert(connect, (whose, now + OPEN_DEADLINE));
        let frame = ToProxy::Lookup {
            ask: connect.0,
            host: host.to_owned(),
        };
        self.queue(&frame, None);
        self.wake();
    }

    /// Look up the `hosts` a petition of `identity` waits for, all at once,
    /// unless that is under way, there is no proxy yet to ask, or it has to wait
    /// its turn ([`MAX_PETITION_LOOKUPS`], [`PETITION_LOOKUP_BURST`]). Asked
    /// again every turn, so whatever waits is looked up when it may be.
    pub fn look_up_for(
        &mut self,
        petition: PetitionId,
        identity: &PrincipalIdentity,
        hosts: &[String],
        now: Instant,
    ) {
        let mut in_hand = 0;
        for (whose, _) in self.looking_up.values() {
            match whose {
                LookingUp::Petition { petition: of, .. } if *of == petition => return,
                LookingUp::Petition { .. } => in_hand += 1,
                LookingUp::Connection { .. } => {}
            }
        }
        if !self.greeted || in_hand + hosts.len() > MAX_PETITION_LOOKUPS {
            return;
        }
        let spent = self
            .spent
            .get(identity)
            .map_or(now, |spent| now.max(*spent));
        if spent - now > PETITION_LOOKUP_EVERY * (PETITION_LOOKUP_BURST - 1) {
            return;
        }
        self.spent
            .insert(identity.clone(), spent + PETITION_LOOKUP_EVERY);
        for host in hosts {
            let whose = LookingUp::Petition {
                petition,
                host: host.clone(),
            };
            self.look_up(whose, host, now);
        }
    }

    /// The proxy answered a lookup. `None` for a number none waits on: it took
    /// too long, or whoever asked is gone.
    pub fn looked_up(&mut self, connect: ConnectId) -> Option<LookingUp> {
        self.looking_up.remove(&connect).map(|(whose, _)| whose)
    }

    /// The proxy settled one. `None` for a number nothing waits on: settled
    /// already, by its deadline or its row's end.
    pub fn settled(&mut self, connect: ConnectId) -> Option<Opening> {
        self.opening.remove(&connect)
    }

    /// A principal's connection closed: what it was owed. A use of its that
    /// was still being looked up was not judged, and is owed nothing.
    pub fn forget_connection(&mut self, connection: ConnectionId) -> Vec<(ConnectId, Opening)> {
        self.looking_up
            .retain(|_, (whose, _)| !whose.is_for(connection));
        let gone = |opening: &Opening| opening.connection == connection;
        self.take_openings(gone)
    }

    fn take_openings(&mut self, which: impl Fn(&Opening) -> bool) -> Vec<(ConnectId, Opening)> {
        let taken: Vec<_> = self
            .opening
            .iter()
            .filter(|(_, opening)| which(opening))
            .map(|(id, opening)| (*id, *opening))
            .collect();
        for (id, _) in &taken {
            self.opening.remove(id);
        }
        taken
    }

    fn take_lookups(
        &mut self,
        which: impl Fn(&LookingUp, Instant) -> bool,
    ) -> Vec<(ConnectId, LookingUp)> {
        let ids: Vec<_> = self
            .looking_up
            .iter()
            .filter(|(_, (whose, deadline))| which(whose, *deadline))
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter_map(|id| Some((id, self.looked_up(id)?)))
            .collect()
    }

    /// **Tell the proxy which rows and realms have ended**, and return what
    /// ends with them or with its time, each with what it is owed.
    ///
    /// Run once every turn of the loop, whatever the turn was for. So it is
    /// one place that notices a revocation, an expiry, a connection closing
    /// with its grants or a realm dying, and none of those has to remember
    /// the proxy.
    pub fn sweep(
        &mut self,
        grants: &GrantTable,
        realm_is_served: impl Fn(&RealmId) -> bool,
        now: Instant,
    ) -> Vec<Over> {
        let mut over = Vec::new();
        // Judged again with nothing found, which says how the row ended.
        let ended = self.take_lookups(|whose, _| {
            whose.grant().is_some_and(|grant| {
                !matches!(
                    grants.connection_standing(grant, now),
                    ConnectionStanding::Stands { .. }
                )
            })
        });
        over.extend(
            ended
                .into_iter()
                .map(|(id, whose)| Over::Lookup(id, whose, None)),
        );
        let late = self.take_lookups(|_, deadline| deadline <= now);
        over.extend(
            late.into_iter()
                .map(|(id, whose)| Over::Lookup(id, whose, Some(Err(Failure::TimedOut)))),
        );
        for (id, opening) in self.take_openings(|opening| opening.nowhere.is_some()) {
            let end = opening
                .nowhere
                .map_or(ConnectEnd::Denied(Refusal::Internal), ConnectEnd::Failed);
            over.push(Over::Opening(id, opening, end));
        }
        for grant in self.told.iter().copied().collect::<Vec<_>>() {
            let code = match grants.connection_standing(grant, now) {
                ConnectionStanding::Stands { .. } => continue,
                ConnectionStanding::Expired => Refusal::Expired,
                ConnectionStanding::Revoked => Refusal::Revoked,
            };
            self.told.remove(&grant);
            self.queue(
                &ToProxy::Ended {
                    grant: grant.as_u64(),
                },
                None,
            );
            let ended = self.take_openings(|opening| opening.grant == grant);
            over.extend(
                ended
                    .into_iter()
                    .map(|(id, opening)| Over::Opening(id, opening, ConnectEnd::Denied(code))),
            );
        }
        let late = self.take_openings(|opening| opening.deadline <= now);
        over.extend(late.into_iter().map(|(id, opening)| {
            Over::Opening(id, opening, ConnectEnd::Denied(Refusal::Internal))
        }));
        let dead: Vec<u32> = self
            .realms
            .iter()
            .filter(|(_, (realm, _))| !realm_is_served(realm))
            .map(|(number, _)| *number)
            .collect();
        for realm in dead {
            self.realms.remove(&realm);
            if self.greeted {
                self.queue(&ToProxy::Unlisten { realm }, None);
            }
        }
        if !self.queue.is_empty() {
            self.wake();
        }
        over
    }

    /// Whether the proxy may have a connection open under `grant`.
    ///
    /// May: it was told of the grant and not yet that it ended, and it does
    /// not say when a connection closes.
    pub fn may_be_open(&self, grant: GrantId) -> bool {
        self.told.contains(&grant)
    }

    /// The next instant [`Self::sweep`] has something to do by the clock
    /// alone.
    pub fn next_deadline(&self, grants: &GrantTable, now: Instant) -> Option<Instant> {
        let looking_up = self.looking_up.values();
        let rows = looking_up
            .filter_map(|(whose, _)| whose.grant())
            .chain(self.told.iter().copied())
            .filter_map(|grant| match grants.connection_standing(grant, now) {
                ConnectionStanding::Stands { until } => until,
                ConnectionStanding::Expired | ConnectionStanding::Revoked => None,
            });
        rows.chain(self.opening.values().map(|opening| opening.deadline))
            .chain(self.looking_up.values().map(|(_, deadline)| *deadline))
            .min()
    }

    fn queue(&mut self, frame: &ToProxy, fd: Option<OwnedFd>) {
        self.queue.push_back((frame.encode(), fd));
    }

    /// Ask for a turn to send what is queued in.
    fn wake(&self) {
        if let Some(link) = &self.link {
            link.outbox.wake();
        }
    }

    /// Send everything queued, in a turn the link gave.
    pub fn flush(
        &mut self,
        mut send: impl FnMut(&[u8], Option<BorrowedFd<'_>>) -> Result<(), TransportError>,
    ) -> Result<(), TransportError> {
        while let Some((frame, fd)) = self.queue.pop_front() {
            send(&frame, fd.as_ref().map(AsFd::as_fd))?;
        }
        Ok(())
    }
}

/// Connect to the proxy's socket, and check that it is this user's process.
fn open(socket: &Path) -> io::Result<Connection> {
    let fd = rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )?;
    rustix::net::connect(&fd, &SocketAddrUnix::new(socket)?)?;
    let conn = Connection::from_fd(fd)?;
    let ours = rustix::process::geteuid().as_raw();
    let theirs = conn.peer_cred().uid;
    if theirs != ours {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("it runs as uid {theirs}, and this core as uid {ours}"),
        ));
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the proxy cannot cut short, the core stops waiting for.
    #[test]
    fn a_lookup_ends_by_the_clock_and_is_answered_once() {
        let now = Instant::now();
        let grants = GrantTable::new();
        let mut registry = crate::petitions::PetitionRegistry::new(
            crate::petitions::ConsentPolicy::Interactive,
            crate::petitions::PetitionConfig::default(),
        );
        let petition = PetitionId::from_u64_for_test(1);
        let mut egress = Egress {
            greeted: true,
            ..Egress::default()
        };
        egress.look_up_for(petition, &agent(0), &hosts(1), now);
        egress.look_up_for(petition, &agent(0), &hosts(1), now);
        assert_eq!(egress.queue.len(), 1, "one petition is one lookup");
        let ends = now + OPEN_DEADLINE;
        assert_eq!(egress.next_deadline(&grants, now), Some(ends));
        assert!(egress.sweep(&grants, |_| true, now).is_empty());
        let over = egress.sweep(&grants, |_| true, ends);
        let [Over::Lookup(connect, whose, Some(Err(Failure::TimedOut)))] = &over[..] else {
            panic!("the lookup, and that it took too long");
        };
        let host = hosts(1).remove(0);
        assert_eq!(*whose, LookingUp::Petition { petition, host });
        assert_eq!(
            egress.looked_up(*connect),
            None,
            "a late answer is nobody's"
        );

        // Petitions that come and go do not take all the proxy can do.
        for n in 0..=MAX_PETITION_LOOKUPS as u64 {
            let petition = PetitionId::from_u64_for_test(n);
            egress.look_up_for(petition, &agent(n), &hosts(1), ends);
        }
        assert_eq!(egress.looking_up.len(), MAX_PETITION_LOOKUPS);
        let asked = Asked::Principal(registry.register_connection());
        assert!(
            egress.room_for(asked, 0).is_some(),
            "nor count as anyone's uses"
        );
    }

    fn hosts(n: usize) -> Vec<String> {
        (0..n).map(|n| format!("h{n}.test")).collect()
    }

    fn agent(n: u64) -> PrincipalIdentity {
        PrincipalIdentity::parse(&format!("vitrin://local/agent/a{n}")).unwrap()
    }

    /// A name that has no address, and a petitioner that leaves, cost no slot.
    /// They cost a lookup all the same, however it ends.
    #[test]
    fn an_identitys_petitions_are_looked_up_at_a_bounded_rate() {
        let t0 = Instant::now();
        let mut egress = Egress {
            greeted: true,
            ..Egress::default()
        };
        let mut petitions = (1..).map(PetitionId::from_u64_for_test);
        // Ten petitions of `who`, one after the other, each answered at once.
        let mut looked_up = |who: u64, now: Instant| {
            for petition in petitions.by_ref().take(10) {
                egress.look_up_for(petition, &agent(who), &hosts(1), now);
            }
            std::mem::take(&mut egress.looking_up).len()
        };
        assert_eq!(looked_up(1, t0), PETITION_LOOKUP_BURST as usize);
        assert_eq!(looked_up(1, t0), 0);
        assert_eq!(looked_up(2, t0), PETITION_LOOKUP_BURST as usize);
        let almost = t0 + PETITION_LOOKUP_EVERY - Duration::from_millis(1);
        assert_eq!(looked_up(1, almost), 0);
        assert_eq!(looked_up(1, t0 + PETITION_LOOKUP_EVERY), 1);
        assert_eq!(looked_up(1, t0 + PETITION_LOOKUP_EVERY * 3), 2);
        let later = t0 + PETITION_LOOKUP_EVERY * 1000;
        assert_eq!(looked_up(1, later), PETITION_LOOKUP_BURST as usize);
    }

    /// A template's hosts are looked up together or not yet, and for one turn
    /// of its petitioner's.
    #[test]
    fn a_petitions_hosts_are_looked_up_at_once_and_count_as_one() {
        let now = Instant::now();
        let mut egress = Egress {
            greeted: true,
            ..Egress::default()
        };
        let most = crate::realm::MAX_TEMPLATE_HOSTS;
        let mut petitions = (1..).map(PetitionId::from_u64_for_test);
        let mut ask = |egress: &mut Egress, who, n| {
            let petition = petitions.next().unwrap();
            egress.look_up_for(petition, &agent(who), &hosts(n), now);
            egress.looking_up.len()
        };
        for n in 1..=PETITION_LOOKUP_BURST as usize {
            assert_eq!(ask(&mut egress, 0, most), n * most);
        }
        let burst = PETITION_LOOKUP_BURST as usize * most;
        assert_eq!(ask(&mut egress, 0, 1), burst, "its burst is spent");
        // What is left is one short of a whole template: none of it is asked.
        let short = MAX_PETITION_LOOKUPS - burst - (most - 1);
        for who in 1..=short as u64 {
            ask(&mut egress, who, 1);
        }
        let taken = egress.looking_up.len();
        assert_eq!(taken + most - 1, MAX_PETITION_LOOKUPS);
        let last = short as u64 + 1;
        assert_eq!(ask(&mut egress, last, most), taken);
        assert!(!egress.spent.contains_key(&agent(last)), "nor counted");
        assert_eq!(ask(&mut egress, last, most - 1), MAX_PETITION_LOOKUPS);
    }
}
