// SPDX-License-Identifier: MPL-2.0
//! One core and everything done for it.
//!
//! One thread reads the link to the core, one per realm accepts, and one per
//! connection carries it. All of them share a [`Link`].
//!
//! Every connection is in [`State::live`] from the moment it exists until its
//! thread ends, with the grant row that admitted it once there is one. The
//! reading thread puts that row there itself, before it wakes the
//! connection's thread, so an [`ToProxy::Ended`] read later always finds it.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{poll, PollFd, PollFlags};
use rustix::net::{shutdown, Shutdown};
use vitrin_egress_proxy::{ToCore, ToProxy, ASKS_PER_SEC, DIAL_TIMEOUT, VERSION};
use vitrin_ipc::{Connection, TransportError};
use vitrin_protocol::generated::vitrin_egress::Failure;
use vitrin_protocol::generated::vitrin_grant::Refusal;

use crate::dial::{dial, lookup, DialError};
use crate::front::{Front, Request, Step};
use crate::relay::relay;

/// Connections one realm may have open at once. More wait in the kernel's
/// queue.
const MAX_PER_REALM: usize = 128;
/// Connections made for principals that may be open at once. One more is
/// answered [`ToCore::Faulted`].
const MAX_OPENED: usize = 512;
/// How many of those one grant may have, so that one agent cannot keep the
/// others from connecting.
const MAX_PER_GRANT: usize = 128;
/// Names that may be looked up at once. One more is answered
/// [`ToCore::Faulted`]. The core bounds what it asks for as well, but a lookup
/// it has given up on still has a thread here.
const MAX_LOOKUPS: usize = 512;
/// How long a program may take to say where it wants to go.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Enough for the C library's resolver, and far less than the default for
/// something there can be thousands of.
const STACK: usize = 256 * 1024;

/// The core's answer to one [`ToCore::Ask`].
enum Verdict {
    Allow(Vec<IpAddr>),
    /// Allowed, and there is nothing to connect to.
    Fail(Failure),
    Refuse {
        code: Refusal,
        retry_after_ms: u32,
    },
}

/// Who a connection was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    Realm(u32),
    Principal,
}

/// A connection that exists.
struct Live {
    whose: Whose,
    /// The row that admitted it; `None` until the core has.
    grant: Option<u64>,
    /// Handles to its sockets, only ever used to shut them down.
    near: Option<OwnedFd>,
    far: Option<OwnedFd>,
    /// Its authority ended, or its realm did.
    cut: bool,
}

impl Live {
    fn cut(&mut self) {
        self.cut = true;
        for end in [&self.near, &self.far].into_iter().flatten() {
            let _ = shutdown(end, Shutdown::Both);
        }
    }
}

struct State {
    next: u32,
    live: HashMap<u32, Live>,
    /// Connections waiting for the core's answer, by the same number.
    asks: HashMap<u32, SyncSender<Verdict>>,
    /// Dropping a realm's entry wakes and ends its accepting thread.
    realms: HashMap<u32, OwnedFd>,
    /// Names being looked up.
    lookups: usize,
}

impl State {
    fn count(&self, whose: Whose) -> usize {
        self.live.values().filter(|c| c.whose == whose).count()
    }

    /// Whether `grant`'s principal may have no further connection for now.
    fn is_full_for(&self, grant: u64) -> bool {
        let principals = self.live.values().filter(|c| c.whose == Whose::Principal);
        let of_grant = principals.filter(|c| c.grant == Some(grant)).count();
        of_grant >= MAX_PER_GRANT || self.count(Whose::Principal) >= MAX_OPENED
    }

    /// End every connection `which` picks. One that waits for the core's
    /// answer waits no longer, because the core may not send one.
    fn cut_where(&mut self, which: impl Fn(&Live) -> bool) {
        for (id, connection) in self.live.iter_mut().filter(|(_, c)| which(c)) {
            connection.cut();
            self.asks.remove(id);
        }
    }
}

struct Link {
    /// The writing half: a duplicate of the descriptor the reading thread
    /// holds, so that a write never waits for a read.
    writer: Mutex<Connection>,
    state: Mutex<State>,
    /// A connection ended, so a realm at its bound may accept again.
    ended: Condvar,
}

/// Serve one core until the link ends, then end everything done for it.
pub fn serve(mut core: Connection) -> io::Result<()> {
    let writer = Connection::from_fd(core.as_fd().try_clone_to_owned()?)?;
    let link = Arc::new(Link {
        writer: Mutex::new(writer),
        state: Mutex::new(State {
            next: 1,
            live: HashMap::new(),
            asks: HashMap::new(),
            realms: HashMap::new(),
            lookups: 0,
        }),
        ended: Condvar::new(),
    });
    let result = link.read(&mut core);
    link.close();
    result
}

fn bad(what: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

fn transport(e: TransportError) -> io::Error {
    match e {
        TransportError::Io(e) => e,
        other => bad(other),
    }
}

impl Link {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, frame: &ToCore, fd: Option<&UnixStream>) -> io::Result<()> {
        self.writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send_message(&frame.encode(), fd.map(AsFd::as_fd))
            .map_err(transport)
    }

    /// The reading thread. Never waits for a connection.
    fn read(self: &Arc<Self>, core: &mut Connection) -> io::Result<()> {
        let mut next = || -> io::Result<Option<(ToProxy, Option<OwnedFd>)>> {
            let Some(message) = core.recv_message().map_err(transport)? else {
                return Ok(None);
            };
            let frame = ToProxy::decode(&message.bytes).map_err(bad)?;
            let fd = match &message.fd {
                Some(fd) => Some(fd.as_fd().try_clone_to_owned()?),
                None => None,
            };
            Ok(Some((frame, fd)))
        };
        match next()? {
            Some((ToProxy::Hello { version: VERSION }, _)) => {}
            Some((ToProxy::Hello { version }, _)) => {
                return Err(bad(format!(
                    "the core speaks version {version} of this link and this proxy speaks \
                     {VERSION}: install both from one build"
                )))
            }
            Some(_) => return Err(bad("the core's first frame was not Hello")),
            None => return Ok(()),
        }
        self.send(&ToCore::Hello { version: VERSION }, None)?;
        while let Some((frame, fd)) = next()? {
            match (frame, fd) {
                (ToProxy::Listen { realm }, Some(listener)) => self.listen(realm, listener)?,
                (ToProxy::Unlisten { realm }, _) => {
                    let mut state = self.state();
                    state.realms.remove(&realm);
                    state.cut_where(|c| c.whose == Whose::Realm(realm));
                    self.ended.notify_all();
                }
                (
                    ToProxy::Allow {
                        ask,
                        grant,
                        addresses,
                    },
                    _,
                ) => {
                    let mut state = self.state();
                    if let Some(connection) = state.live.get_mut(&ask) {
                        connection.grant = Some(grant);
                    }
                    answer(&mut state, ask, Verdict::Allow(addresses));
                }
                (ToProxy::Fail { ask, reason }, _) => {
                    answer(&mut self.state(), ask, Verdict::Fail(reason));
                }
                (ToProxy::Lookup { ask, host }, _) => self.look_up(ask, host)?,
                (
                    ToProxy::Refuse {
                        ask,
                        code,
                        retry_after_ms,
                    },
                    _,
                ) => answer(
                    &mut self.state(),
                    ask,
                    Verdict::Refuse {
                        code,
                        retry_after_ms,
                    },
                ),
                (
                    ToProxy::Open {
                        ask,
                        grant,
                        addresses,
                        port,
                    },
                    _,
                ) => self.open(ask, grant, addresses, port)?,
                (ToProxy::Ended { grant }, _) => {
                    self.state().cut_where(|c| c.grant == Some(grant));
                }
                (ToProxy::Hello { .. }, _) => return Err(bad("a second Hello")),
                (ToProxy::Listen { .. }, None) => return Err(bad("Listen without a listener")),
            }
        }
        Ok(())
    }

    /// The link is gone: nobody is left to say that a row has ended, so every
    /// connection ends now.
    fn close(&self) {
        let mut state = self.state();
        state.realms.clear();
        state.cut_where(|_| true);
        self.ended.notify_all();
    }

    /// Add a connection.
    fn enter(self: &Arc<Self>, state: &mut State, connection: Live) -> Entered {
        while state.live.contains_key(&state.next) {
            state.next = state.next.wrapping_add(1);
        }
        let id = state.next;
        state.next = state.next.wrapping_add(1);
        state.live.insert(id, connection);
        Entered {
            link: Arc::clone(self),
            id,
        }
    }

    fn listen(self: &Arc<Self>, realm: u32, listener: OwnedFd) -> io::Result<()> {
        let (kept, wake) = UnixStream::pair()?;
        self.state().realms.insert(realm, kept.into());
        let link = Arc::clone(self);
        spawn("realm", move || {
            if let Err(e) = link.accept(realm, listener.into(), wake) {
                eprintln!("vitrin-egress-proxy: realm {realm}: stopped accepting: {e}");
            }
        })
    }

    /// One realm's accepting thread. Ends when the realm's entry goes.
    fn accept(
        self: &Arc<Self>,
        realm: u32,
        listener: TcpListener,
        wake: UnixStream,
    ) -> io::Result<()> {
        let mut pace = Pace::new(Instant::now());
        loop {
            let mut fds = [
                PollFd::new(&listener, PollFlags::IN),
                PollFd::new(&wake, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }
            if !fds[1].revents().is_empty() {
                return Ok(());
            }
            let near = match listener.accept() {
                Ok((near, _)) => near,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                // A connection that died in the queue, or no descriptors. The
                // queue keeps the rest either way.
                Err(_) => {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            thread::sleep(pace.wait(Instant::now()));
            let whose = Whose::Realm(realm);
            let mut state = self.state();
            while state.count(whose) >= MAX_PER_REALM && state.realms.contains_key(&realm) {
                state = self
                    .ended
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            // Checked and added under one lock: a realm that ended while this
            // waited must not gain a connection its end no longer reaches.
            if !state.realms.contains_key(&realm) {
                return Ok(());
            }
            // No descriptor for the handle means no way to cut it later.
            let Ok(handle) = near.as_fd().try_clone_to_owned() else {
                continue;
            };
            let entered = self.enter(
                &mut state,
                Live {
                    whose,
                    grant: None,
                    near: Some(handle),
                    far: None,
                    cut: false,
                },
            );
            drop(state);
            // No thread to be had: the closure is dropped, which closes the
            // connection and forgets it.
            let _ = spawn("connection", move || entered.carry(realm, near));
        }
    }

    /// Look one name up, on a thread of its own: nothing here can hurry it.
    fn look_up(self: &Arc<Self>, ask: u32, host: String) -> io::Result<()> {
        let mut state = self.state();
        let room = state.lookups < MAX_LOOKUPS;
        state.lookups += usize::from(room);
        drop(state);
        if !room {
            return self.send(&ToCore::Faulted { ask }, None);
        }
        let link = Arc::clone(self);
        let started = spawn("lookup", move || {
            let frame = match lookup(&host, DIAL_TIMEOUT) {
                Ok(addresses) => ToCore::Found { ask, addresses },
                Err(e) => unmade(ask, e),
            };
            link.state().lookups -= 1;
            let _ = link.send(&frame, None);
        });
        if started.is_err() {
            self.state().lookups -= 1;
            return self.send(&ToCore::Faulted { ask }, None);
        }
        Ok(())
    }

    /// Carry out a principal's admitted request.
    fn open(
        self: &Arc<Self>,
        ask: u32,
        grant: u64,
        addresses: Vec<IpAddr>,
        port: u16,
    ) -> io::Result<()> {
        let mut state = self.state();
        if state.is_full_for(grant) {
            drop(state);
            return self.send(&ToCore::Faulted { ask }, None);
        }
        let entered = self.enter(
            &mut state,
            Live {
                whose: Whose::Principal,
                grant: Some(grant),
                near: None,
                far: None,
                cut: false,
            },
        );
        drop(state);
        match spawn("connection", move || entered.deliver(ask, &addresses, port)) {
            Ok(()) => Ok(()),
            Err(_) => self.send(&ToCore::Faulted { ask }, None),
        }
    }
}

/// What the core is told of a lookup or a connection that came to nothing.
fn unmade(ask: u32, why: DialError) -> ToCore {
    match why {
        DialError::Far(reason) => ToCore::Failed { ask, reason },
        DialError::Here(e) => {
            eprintln!("vitrin-egress-proxy: cannot connect or look a name up: {e}");
            ToCore::Faulted { ask }
        }
        DialError::Unwanted => ToCore::Faulted { ask },
    }
}

fn answer(state: &mut State, ask: u32, verdict: Verdict) {
    if let Some(waiting) = state.asks.remove(&ask) {
        // Its thread may have given up; there is room for one answer either
        // way, so this never waits.
        let _ = waiting.try_send(verdict);
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new()
        .name(name.into())
        .stack_size(STACK)
        .spawn(body)
        .map(drop)
}

/// A connection's place in [`State::live`], given up when its thread ends.
struct Entered {
    link: Arc<Link>,
    id: u32,
}

impl Drop for Entered {
    fn drop(&mut self) {
        let mut state = self.link.state();
        state.live.remove(&self.id);
        state.asks.remove(&self.id);
        self.link.ended.notify_all();
    }
}

impl Entered {
    /// Whether this connection has been cut.
    fn is_cut(&self) -> bool {
        let state = self.link.state();
        state.live.get(&self.id).is_none_or(|live| live.cut)
    }

    /// Connect to the far end, and let it be cut with the rest from then on.
    /// `near` is the other socket, when the core has not been able to cut that
    /// one so far.
    fn reach(
        &self,
        addresses: &[IpAddr],
        port: u16,
        near: Option<&UnixStream>,
    ) -> Result<TcpStream, DialError> {
        let far = dial(addresses, port, DIAL_TIMEOUT, || !self.is_cut())?;
        let handle = |fd: BorrowedFd<'_>| fd.try_clone_to_owned().map_err(DialError::Here);
        let far_handle = handle(far.as_fd())?;
        let near_handle = near.map(|near| handle(near.as_fd())).transpose()?;
        let mut state = self.link.state();
        match state.live.get_mut(&self.id) {
            Some(live) if !live.cut => {
                live.far = Some(far_handle);
                live.near = live.near.take().or(near_handle);
                Ok(far)
            }
            _ => Err(DialError::Unwanted),
        }
    }

    /// Ask the core. `None` when the connection was cut instead.
    fn ask(&self, realm: u32, request: &Request) -> Option<Verdict> {
        let (tell, told): (_, Receiver<Verdict>) = sync_channel(1);
        {
            let mut state = self.link.state();
            // Cutting drops the sender, so a connection cut already must not
            // put a new one there.
            if state.live.get(&self.id).is_none_or(|live| live.cut) {
                return None;
            }
            state.asks.insert(self.id, tell);
        }
        let frame = ToCore::Ask {
            ask: self.id,
            realm,
            host: request.host.clone(),
            port: request.port,
        };
        self.link.send(&frame, None).ok()?;
        told.recv().ok()
    }

    /// A program's connection, from its first byte to its last.
    fn carry(self, realm: u32, mut near: TcpStream) {
        let Ok(Some((request, early))) = read_request(&mut near) else {
            return;
        };
        let dialect = request.dialect;
        let reply = match self.ask(realm, &request) {
            None => dialect.refused(Refusal::Internal, 0),
            Some(Verdict::Refuse {
                code,
                retry_after_ms,
            }) => dialect.refused(code, retry_after_ms),
            Some(Verdict::Fail(reason)) => dialect.failed(reason),
            Some(Verdict::Allow(addresses)) => match self.reach(&addresses, request.port, None) {
                Ok(far) => {
                    if near.write_all(&dialect.connected()).is_ok() {
                        relay(&near, &far, &early);
                    }
                    return;
                }
                Err(DialError::Unwanted) => return,
                Err(DialError::Far(reason)) => dialect.failed(reason),
                Err(DialError::Here(e)) => {
                    eprintln!("vitrin-egress-proxy: cannot connect: {e}");
                    dialect.refused(Refusal::Internal, 0)
                }
            },
        };
        let _ = near.write_all(&reply);
        let _ = shutdown(&near, Shutdown::Both);
    }

    /// A principal's connection. Its end is one half of a socket pair and
    /// never the TCP socket: that one can be disconnected and pointed at
    /// another host by whoever holds it.
    fn deliver(self, ask: u32, addresses: &[IpAddr], port: u16) {
        let made = UnixStream::pair()
            .map_err(DialError::Here)
            .and_then(|(near, theirs)| {
                Ok((self.reach(addresses, port, Some(&near))?, near, theirs))
            });
        let frame = match made {
            Ok((far, near, theirs)) => {
                let sent = self.link.send(&ToCore::Connected { ask }, Some(&theirs));
                drop(theirs);
                if sent.is_ok() {
                    relay(&near, &far, &[]);
                }
                return;
            }
            // Its row ended while it was being made, and the core has already
            // answered for it.
            Err(DialError::Unwanted) => return,
            Err(e) => unmade(ask, e),
        };
        let _ = self.link.send(&frame, None);
    }
}

/// Read one request, answering a SOCKS5 greeting on the way. `None` when the
/// program left or asked for something this proxy does not serve, which has
/// been answered.
fn read_request(near: &mut TcpStream) -> io::Result<Option<(Request, Vec<u8>)>> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    near.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    let mut front = Front::default();
    let mut held = Vec::new();
    let mut buffer = [0; 2048];
    loop {
        match front.step(&held) {
            Step::More => {}
            Step::Reply { used, reply } => {
                held.drain(..used);
                near.write_all(&reply)?;
                continue;
            }
            Step::Request { used, request } => {
                held.drain(..used);
                return Ok(Some((request, held)));
            }
            Step::Reject { reply } => {
                near.write_all(&reply)?;
                shutdown(&near, Shutdown::Both)?;
                return Ok(None);
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        near.set_read_timeout(Some(left))?;
        match near.read(&mut buffer) {
            Ok(0) => return Ok(None),
            Ok(n) => held.extend_from_slice(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// [`ASKS_PER_SEC`] for one realm: how long the next connection waits.
pub struct Pace {
    /// When the bucket was last empty, on a clock that a full bucket holds
    /// back by one second.
    empty_at: Instant,
}

impl Pace {
    const EACH: Duration = Duration::from_nanos(1_000_000_000 / ASKS_PER_SEC as u64);

    pub fn new(now: Instant) -> Pace {
        Pace {
            empty_at: now.checked_sub(Duration::from_secs(1)).unwrap_or(now),
        }
    }

    pub fn wait(&mut self, now: Instant) -> Duration {
        let oldest = now.checked_sub(Duration::from_secs(1)).unwrap_or(now);
        self.empty_at = self.empty_at.max(oldest) + Self::EACH;
        self.empty_at.saturating_duration_since(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_grant_cannot_take_every_principals_connections() {
        let mut state = State {
            next: 1,
            live: HashMap::new(),
            asks: HashMap::new(),
            realms: HashMap::new(),
            lookups: 0,
        };
        let fill = |state: &mut State, grant, until: usize| {
            for id in state.live.len()..until {
                let live = Live {
                    whose: Whose::Principal,
                    grant: Some(grant),
                    near: None,
                    far: None,
                    cut: false,
                };
                state.live.insert(id as u32, live);
            }
        };
        fill(&mut state, 1, MAX_PER_GRANT - 1);
        assert!(!state.is_full_for(1));
        fill(&mut state, 1, MAX_PER_GRANT);
        assert!(state.is_full_for(1));
        assert!(!state.is_full_for(2));
        // All of them together have a bound too.
        fill(&mut state, 3, MAX_OPENED);
        assert!(state.is_full_for(2));
    }
}
