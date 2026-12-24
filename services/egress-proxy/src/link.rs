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
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{poll, PollFd, PollFlags};
use vitrin_egress_proxy::{ToCore, ToProxy, ASKS_PER_SEC, DIAL_TIMEOUT, VERSION};
use vitrin_ipc::{Connection, TransportError};
use vitrin_protocol::generated::vitrin_grant::Refusal;

use crate::dial::{dial, DialError};
use crate::front::{Front, Request, Step};
use crate::relay::relay;

/// Connections one realm may have open at once. More wait in the kernel's
/// queue.
const MAX_PER_REALM: usize = 128;
/// Connections made for principals that may be open at once. One more is
/// answered [`ToCore::Faulted`].
const MAX_OPENED: usize = 512;
/// How long a program may take to say where it wants to go.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Enough for the C library's resolver, and far less than the default for
/// something there can be thousands of.
const STACK: usize = 256 * 1024;

/// The core's answer to one [`ToCore::Ask`].
enum Verdict {
    Allow,
    Refuse { code: Refusal, retry_after_ms: u32 },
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
    near: Option<TcpStream>,
    far: Option<TcpStream>,
    /// Its authority ended, or its realm did.
    cut: bool,
}

impl Live {
    fn cut(&mut self) {
        self.cut = true;
        for end in [&self.near, &self.far].into_iter().flatten() {
            let _ = end.shutdown(Shutdown::Both);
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
    /// The link is gone. Nothing may be added.
    closed: bool,
}

impl State {
    fn count(&self, whose: Whose) -> usize {
        self.live.values().filter(|c| c.whose == whose).count()
    }

    fn cut_where(&mut self, which: impl Fn(&Live) -> bool) {
        for connection in self.live.values_mut().filter(|c| which(c)) {
            connection.cut();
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
            closed: false,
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
                (ToProxy::Allow { ask, grant }, _) => {
                    let mut state = self.state();
                    if let Some(connection) = state.live.get_mut(&ask) {
                        connection.grant = Some(grant);
                    }
                    answer(&mut state, ask, Verdict::Allow);
                }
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
                        host,
                        port,
                    },
                    _,
                ) => self.open(ask, grant, host, port)?,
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
        state.closed = true;
        state.realms.clear();
        state.asks.clear();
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
            let Ok(handle) = near.try_clone() else {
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

    /// Carry out a principal's admitted request.
    fn open(self: &Arc<Self>, ask: u32, grant: u64, host: String, port: u16) -> io::Result<()> {
        let mut state = self.state();
        if state.count(Whose::Principal) >= MAX_OPENED {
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
        match spawn("connection", move || entered.deliver(ask, &host, port)) {
            Ok(()) => Ok(()),
            Err(_) => self.send(&ToCore::Faulted { ask }, None),
        }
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
    /// Let the far end be cut with the rest. `false` if that happened already.
    fn attach(&self, far: &TcpStream) -> bool {
        let Ok(handle) = far.try_clone() else {
            return false;
        };
        let mut state = self.link.state();
        match state.live.get_mut(&self.id) {
            Some(live) if !live.cut => {
                live.far = Some(handle);
                true
            }
            _ => false,
        }
    }

    /// Ask the core. `None` when the link ended instead.
    fn ask(&self, realm: u32, request: &Request) -> Option<Verdict> {
        let (tell, told): (_, Receiver<Verdict>) = sync_channel(1);
        {
            let mut state = self.link.state();
            if state.closed {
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
            Some(Verdict::Allow) => match dial(&request.host, request.port, DIAL_TIMEOUT) {
                Ok(far) => {
                    if !self.attach(&far) {
                        return;
                    }
                    if near.write_all(&dialect.connected()).is_ok() {
                        relay(&near, &far, &early);
                    }
                    return;
                }
                Err(DialError::Far(reason)) => dialect.failed(reason),
                Err(DialError::Here(e)) => {
                    eprintln!("vitrin-egress-proxy: cannot connect: {e}");
                    dialect.refused(Refusal::Internal, 0)
                }
            },
        };
        let _ = near.write_all(&reply);
        let _ = near.shutdown(Shutdown::Both);
    }

    /// A principal's connection. Its end is one half of a socket pair and
    /// never the TCP socket: that one can be disconnected and pointed at
    /// another host by whoever holds it.
    fn deliver(self, ask: u32, host: &str, port: u16) {
        let made = match dial(host, port, DIAL_TIMEOUT) {
            Ok(far) if self.attach(&far) => UnixStream::pair().map(|(near, theirs)| {
                let sent = self.link.send(&ToCore::Connected { ask }, Some(&theirs));
                drop(theirs);
                sent.is_ok().then_some((near, far))
            }),
            // Its row ended while it was being made, and the core has already
            // answered for it.
            Ok(_) => return,
            Err(DialError::Far(reason)) => {
                let _ = self.link.send(&ToCore::Failed { ask, reason }, None);
                return;
            }
            Err(DialError::Here(e)) => Err(e),
        };
        match made {
            Ok(Some((near, far))) => relay(&near, &far, &[]),
            Ok(None) => {}
            Err(e) => {
                eprintln!("vitrin-egress-proxy: cannot connect: {e}");
                let _ = self.link.send(&ToCore::Faulted { ask }, None);
            }
        }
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
                near.shutdown(Shutdown::Both)?;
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
