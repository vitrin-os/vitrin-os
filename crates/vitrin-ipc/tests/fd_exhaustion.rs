// SPDX-License-Identifier: MPL-2.0
//! What the transport does when this process is out of descriptors, and that a
//! peer with no use for them cannot get it there (GHSA-xc7x-6cpc-v8rx).
//!
//! The tests lower this process's own `RLIMIT_NOFILE` and count its open
//! descriptors, so they have a binary to themselves and take turns in it.

#![cfg(feature = "server")]

use std::io;
use std::ops::ControlFlow;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use calloop::EventLoop;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
use vitrin_ipc::{
    Connection, ConnectionEvent, ConnectionSource, DisconnectReason, FrameHeader, Listener,
    ListenerEvent, ListenerSource, PeerViolation, TransportError, ACCEPT_RETRY_DELAY,
};
use vitrin_protocol::wire::patch_size;

static ALONE: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// While this lives, the process can open nothing more.
struct NoRoom(Rlimit);

impl NoRoom {
    fn new() -> Self {
        let before = getrlimit(Resource::Nofile);
        let none = Rlimit {
            current: Some(0),
            maximum: before.maximum,
        };
        setrlimit(Resource::Nofile, none).unwrap();
        NoRoom(before)
    }
}

impl Drop for NoRoom {
    fn drop(&mut self) {
        setrlimit(Resource::Nofile, self.0).unwrap();
    }
}

/// Dropped connections close on a thread of their own, so wait for those.
fn open_fds() -> usize {
    while vitrin_ipc::received_fd::pending_closes() > 0 {
        std::thread::yield_now();
    }
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}

fn frame(fd_count: u8) -> Vec<u8> {
    let mut out = Vec::new();
    FrameHeader {
        object_id: 1,
        size: 0,
        opcode: 0,
        fd_count,
    }
    .encode_with_placeholder_size(&mut out);
    patch_size(&mut out);
    out
}

fn send_raw(conn: &Connection, bytes: &[u8], fds: &[BorrowedFd<'_>]) {
    let mut space = vec![std::mem::MaybeUninit::uninit(); 2048];
    let mut cmsg = SendAncillaryBuffer::new(&mut space);
    assert!(cmsg.push(SendAncillaryMessage::ScmRights(fds)));
    let iov = [io::IoSlice::new(bytes)];
    rustix::net::sendmsg(conn, &iov, &mut cmsg, SendFlags::NOSIGNAL).unwrap();
}

#[test]
fn a_full_table_here_is_not_the_peers_violation() {
    let _alone = alone();
    let (mut peer, mut core) = Connection::pair().unwrap();
    let (pipe, _writer) = io::pipe().unwrap();
    peer.send_message(&frame(1), Some(pipe.as_fd())).unwrap();
    let received = {
        let _no_room = NoRoom::new();
        core.recv_message()
    };
    assert!(
        matches!(received, Err(TransportError::OutOfDescriptors)),
        "{received:?}"
    );
    // The fd is lost for good, so room now does not bring the stream back.
    peer.send_message(&frame(0), None).unwrap();
    assert!(matches!(
        core.recv_message(),
        Err(TransportError::OutOfDescriptors)
    ));
    assert!(matches!(
        DisconnectReason::from(TransportError::OutOfDescriptors),
        DisconnectReason::LocalExhaustion(_)
    ));
}

#[test]
fn a_peer_that_may_send_no_fd_never_gets_one_into_the_table() {
    let _alone = alone();
    let (pipe, _writer) = io::pipe().unwrap();
    // On the frame's first bytes, on later ones, and more than a frame may
    // carry.
    for (first, rest, count) in [
        (&frame(0)[..], &[][..], 1),
        (&frame(1)[..], &[][..], 1),
        (&frame(0)[..4], &frame(0)[4..], 1),
        (&[0][..], &[][..], 200),
    ] {
        let (peer, mut core) = Connection::pair().unwrap();
        core.refuse_fds();
        // Something honest ahead of it, in the same `recvmsg` if the kernel
        // had its way.
        send_plain(&peer, &frame(0));
        send_raw(&peer, first, &vec![pipe.as_fd(); count]);
        if !rest.is_empty() {
            send_plain(&peer, rest);
        }
        let before = open_fds();
        let refusal = loop {
            match core.recv_message() {
                Ok(Some(message)) => assert!(message.fd.is_none()),
                Ok(None) => panic!("the stream did not end"),
                Err(err) => break err,
            }
        };
        assert!(
            matches!(
                refusal,
                TransportError::PeerViolation(PeerViolation::UnsolicitedFd)
            ),
            "{refusal:?}"
        );
        assert_eq!(open_fds(), before, "{count} fds");
    }
}

fn send_plain(conn: &Connection, bytes: &[u8]) {
    rustix::net::send(conn, bytes, SendFlags::NOSIGNAL).unwrap();
}

#[test]
fn a_peer_that_may_send_no_fd_is_otherwise_served_as_before() {
    let _alone = alone();
    let (mut peer, mut core) = Connection::pair().unwrap();
    core.refuse_fds();
    let mut big = Vec::new();
    FrameHeader {
        object_id: 2,
        size: 0,
        opcode: 3,
        fd_count: 0,
    }
    .encode_with_placeholder_size(&mut big);
    big.resize(60_000, 0x5a);
    patch_size(&mut big);
    for _ in 0..3 {
        peer.send_message(&frame(0), None).unwrap();
        peer.send_message(&big, None).unwrap();
        assert_eq!(core.recv_message().unwrap().unwrap().bytes, frame(0));
        assert_eq!(core.recv_message().unwrap().unwrap().bytes, big);
    }
    drop(peer);
    assert!(core.recv_message().unwrap().is_none());
}

#[test]
fn nothing_is_parked_past_the_ceiling() {
    let _alone = alone();
    let (_peer, mut core) = Connection::pair().unwrap();
    rustix::io::ioctl_fionbio(&core, true).unwrap();
    let (pipe, _writer) = io::pipe().unwrap();
    // Until the kernel takes no more and the first frame parks.
    while core.queued_send_fds() == 0 {
        core.send_or_queue(&frame(1), Some(pipe.as_fd())).unwrap();
    }
    assert!(core.next_fd_is_below(i32::MAX));
    assert!(!core.next_fd_is_below(3));
    core.set_fd_ceiling(3);
    assert!(matches!(
        core.send_or_queue(&frame(1), Some(pipe.as_fd())),
        Err(TransportError::SendQueueFull { .. })
    ));
    assert_eq!(core.queued_send_fds(), 1);
}

#[derive(Default)]
struct Seen {
    accepted: usize,
    errors: usize,
}

#[test]
fn a_listener_that_cannot_accept_rests_and_then_recovers() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("vitrin-exhaustion-{}", std::process::id()));
    let listener = Listener::bind(dir.join("core.sock")).unwrap();
    let path = listener.socket_path().to_path_buf();
    let mut event_loop: EventLoop<'_, Seen> = EventLoop::try_new().unwrap();
    event_loop
        .handle()
        .insert_source(
            ListenerSource::new(listener).unwrap(),
            |event, (), seen| match event {
                ListenerEvent::Incoming(_) => seen.accepted += 1,
                ListenerEvent::AcceptError(_) => seen.errors += 1,
                ListenerEvent::Held => panic!("nothing here is slow to close"),
            },
        )
        .unwrap();
    let _waiting: Vec<UnixStream> = (0..3)
        .map(|_| UnixStream::connect(&path).unwrap())
        .collect();

    let mut seen = Seen::default();
    let mut turns = 0;
    {
        let _no_room = NoRoom::new();
        let started = Instant::now();
        while started.elapsed() < 4 * ACCEPT_RETRY_DELAY {
            event_loop.dispatch(ACCEPT_RETRY_DELAY, &mut seen).unwrap();
            turns += 1;
        }
    }
    assert_eq!(seen.accepted, 0);
    assert!((2..=6).contains(&seen.errors), "{} attempts", seen.errors);
    assert!(turns < 30, "the loop turned {turns} times over nothing");

    // Nothing but the timer tells it there is room again.
    let started = Instant::now();
    while seen.accepted < 3 && started.elapsed() < Duration::from_secs(5) {
        event_loop.dispatch(ACCEPT_RETRY_DELAY, &mut seen).unwrap();
    }
    assert_eq!(seen.accepted, 3);
    // And it is listening as before, not once per delay.
    let _late = UnixStream::connect(&path).unwrap();
    event_loop
        .dispatch(Duration::from_secs(5), &mut seen)
        .unwrap();
    assert_eq!(seen.accepted, 4);
    drop(event_loop);
    let _ = std::fs::remove_dir_all(dir);
}

/// Through the event loop: the peer is told apart from one that misbehaved.
#[test]
fn the_loop_reports_local_exhaustion() {
    let _alone = alone();
    let (mut peer, core) = Connection::pair().unwrap();
    let mut event_loop: EventLoop<'_, Option<DisconnectReason>> = EventLoop::try_new().unwrap();
    event_loop
        .handle()
        .insert_source(ConnectionSource::new(core).unwrap(), |event, _, fault| {
            if let ConnectionEvent::Fault(reason) = event {
                *fault = Some(reason);
            }
            ControlFlow::Continue(())
        })
        .unwrap();
    let (pipe, _writer) = io::pipe().unwrap();
    peer.send_message(&frame(1), Some(pipe.as_fd())).unwrap();
    drop::<OwnedFd>(pipe.into());
    let mut fault = None;
    {
        let _no_room = NoRoom::new();
        event_loop
            .dispatch(Duration::from_secs(5), &mut fault)
            .unwrap();
    }
    assert!(
        matches!(fault, Some(DisconnectReason::LocalExhaustion(_))),
        "{fault:?}"
    );
}
