// SPDX-License-Identifier: MPL-2.0
//! The core's half of the egress proxy link (P2.7.3, issue #197).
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
//! - **which of its own requests are unanswered** ([`Opening`]): a
//!   principal's `request_connect` is owed exactly one terminal, whatever
//!   becomes of the proxy.
//!
//! # When the proxy goes away
//!
//! It closes every connection it made for this core, and the core settles what
//! it was owed as `internal`. Nothing stays open that nobody could close. The
//! core keeps the realms' listening sockets and tries the proxy again once a
//! second, so a restarted one serves the same realms.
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

use crate::grants::{ConnectionStanding, GrantId, GrantTable, NetEndpoint, RealmId};
use crate::petitions::ConnectionId;
use crate::principal::PrincipalServer;

/// How long the core waits for the proxy to settle a `request_connect`: its
/// own deadline for connecting, and time to say so.
const OPEN_DEADLINE: Duration = DIAL_TIMEOUT.saturating_add(Duration::from_secs(5));

/// The most `request_connect`s one connection may have in hand at once: with
/// the proxy, or answered with a socket that waits for its turn to go out. One
/// past it is answered `internal`, because each can cost this process a
/// descriptor.
pub(crate) const MAX_OPENING: usize = 16;

/// One admitted `request_connect`, by the number the core gave it.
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

    /// The link is gone. Returns it, with every request it leaves unanswered.
    ///
    /// The proxy closes its connections when it loses the link, so there is
    /// nothing left for a row to be told about.
    pub fn detach(&mut self) -> Option<(Link, BTreeMap<ConnectId, Opening>)> {
        let link = self.link.take()?;
        self.greeted = false;
        self.queue.clear();
        self.told.clear();
        Some((link, std::mem::take(&mut self.opening)))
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

    /// Answer an app's connection: `answer` is what the chokepoint said.
    pub fn answer(&mut self, ask: u32, answer: Result<GrantId, (Refusal, u32)>) {
        let frame = match answer {
            Ok(grant) => {
                self.told.insert(grant);
                ToProxy::Allow {
                    ask,
                    grant: grant.as_u64(),
                }
            }
            Err((code, retry_after_ms)) => ToProxy::Refuse {
                ask,
                code,
                retry_after_ms,
            },
        };
        self.queue(&frame, None);
    }

    /// Ask the proxy to make a principal's admitted connection. `held` is how
    /// many sockets wait to be handed to that principal already. `None` if
    /// there is no proxy, or the connection is at [`MAX_OPENING`].
    pub fn open(
        &mut self,
        connection: ConnectionId,
        grant: GrantId,
        endpoint: &NetEndpoint,
        held: usize,
        now: Instant,
    ) -> Option<ConnectId> {
        let theirs = self
            .opening
            .values()
            .filter(|opening| opening.connection == connection)
            .count();
        if !self.greeted || theirs + held >= MAX_OPENING {
            return None;
        }
        let connect = ConnectId(self.next_connect);
        self.next_connect = self.next_connect.wrapping_add(1);
        self.opening.insert(
            connect,
            Opening {
                connection,
                grant,
                deadline: now + OPEN_DEADLINE,
            },
        );
        self.told.insert(grant);
        let frame = ToProxy::Open {
            ask: connect.0,
            grant: grant.as_u64(),
            host: endpoint.host.clone(),
            port: endpoint.port,
        };
        self.queue(&frame, None);
        self.wake();
        Some(connect)
    }

    /// The proxy settled one. `None` for a number nothing waits on: settled
    /// already, by its deadline or its row's end.
    pub fn settled(&mut self, connect: ConnectId) -> Option<Opening> {
        self.opening.remove(&connect)
    }

    /// A principal's connection closed: what it was owed.
    pub fn forget_connection(&mut self, connection: ConnectionId) -> Vec<(ConnectId, Opening)> {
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

    /// **Tell the proxy which rows and realms have ended**, and return the
    /// requests that end with them, each with the refusal it is owed.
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
    ) -> Vec<(ConnectId, Opening, Refusal)> {
        let mut over = Vec::new();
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
            over.extend(ended.into_iter().map(|(id, opening)| (id, opening, code)));
        }
        let late = self.take_openings(|opening| opening.deadline <= now);
        over.extend(
            late.into_iter()
                .map(|(id, opening)| (id, opening, Refusal::Internal)),
        );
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
        let rows =
            self.told
                .iter()
                .filter_map(|grant| match grants.connection_standing(*grant, now) {
                    ConnectionStanding::Stands { until } => until,
                    ConnectionStanding::Expired | ConnectionStanding::Revoked => None,
                });
        rows.chain(self.opening.values().map(|opening| opening.deadline))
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
