// SPDX-License-Identifier: MPL-2.0
//! GHSA-324v-j43p-g446: a peer's descriptor whose `close(2)` sleeps must not
//! put the thread that received it to sleep.
//!
//! Every test makes this process the last holder of a TCP socket that lingers
//! for [`LINGER`], gets rid of it one way the transport can, and measures how
//! long that took.

use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};

use rustix::cmsg_space;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use vitrin_ipc::{
    Connection, Listener, PeerViolation, ReceivedFd, TransportError, MAX_DEFERRED_CLOSES,
};
use vitrin_protocol::wire::{patch_size, FrameHeader};

/// Long enough that one blocked close cannot be mistaken for a slow machine.
const LINGER: Duration = Duration::from_secs(60);
/// What any single step may take.
const PROMPT: Duration = Duration::from_secs(10);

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

/// A socket whose last close sleeps for [`LINGER`], and the peer that keeps
/// it so by staying open and reading nothing.
fn lingering() -> (OwnedFd, TcpStream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (peer, _) = listener.accept().unwrap();
    sender.set_nonblocking(true).unwrap();
    let block = [0u8; 64 * 1024];
    let full = loop {
        if let Err(err) = sender.write(&block) {
            break err;
        }
    };
    assert_eq!(full.kind(), io::ErrorKind::WouldBlock);
    rustix::net::sockopt::set_socket_linger(&sender, Some(LINGER)).unwrap();
    (sender.into(), peer)
}

fn send_raw(conn: &Connection, bytes: &[u8], fds: &[BorrowedFd<'_>]) {
    let mut space = vec![std::mem::MaybeUninit::uninit(); cmsg_space!(ScmRights(32))];
    let mut cmsg = SendAncillaryBuffer::new(&mut space);
    assert!(cmsg.push(SendAncillaryMessage::ScmRights(fds)));
    let iov = [io::IoSlice::new(bytes)];
    let sent = rustix::net::sendmsg(conn, &iov, &mut cmsg, SendFlags::NOSIGNAL).unwrap();
    assert_eq!(sent, bytes.len());
}

#[track_caller]
fn promptly<T>(what: &str, step: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let out = step();
    let took = started.elapsed();
    assert!(took < PROMPT, "{what} took {took:?}: it waited in close(2)");
    out
}

#[test]
fn refusing_an_undeclared_fd() {
    let (peer, mut core) = Connection::pair().unwrap();
    let (fd, _far) = lingering();
    send_raw(&peer, &frame(0), &[fd.as_fd()]);
    drop(fd);
    let refused = promptly("the refusal", || core.recv_message());
    assert!(matches!(
        refused,
        Err(TransportError::PeerViolation(PeerViolation::UnsolicitedFd))
    ));
    promptly("dropping the connection", || drop(core));
}

#[test]
fn dropping_a_message_nobody_decoded() {
    let (mut peer, mut core) = Connection::pair().unwrap();
    let (fd, _far) = lingering();
    peer.send_message(&frame(1), Some(fd.as_fd())).unwrap();
    drop(fd);
    let msg = core.recv_message().unwrap().unwrap();
    assert!(msg.fd.is_some());
    promptly("dropping the message", || drop(msg));
}

#[test]
fn a_failed_decode_drops_the_guarded_fd() {
    use vitrin_protocol::generated::vitrin_shim_surface::requests::{Attach, Commit};
    let (mut peer, mut core) = Connection::pair().unwrap();
    // `attach` cut short after its header, and `commit`, which has no fd.
    for wants_fd in [true, false] {
        let (fd, _far) = lingering();
        peer.send_message(&frame(1), Some(fd.as_fd())).unwrap();
        drop(fd);
        let msg = core.recv_message().unwrap().unwrap();
        promptly("the failed decode", || {
            if wants_fd {
                assert!(Attach::decode(&msg.bytes, msg.fd).is_err());
            } else {
                assert!(Commit::decode(&msg.bytes, msg.fd).is_err());
            }
        });
    }
}

/// The kernel closes the fds a `recvmsg` has no room for, and does so on the
/// receiving thread. The lingering one is last, so it is the first to go.
#[test]
fn more_fds_than_one_message_may_carry() {
    let (peer, mut core) = Connection::pair().unwrap();
    let (fd, _far) = lingering();
    let (pipe, _w) = io::pipe().unwrap();
    let mut fds = vec![pipe.as_fd(); 31];
    fds.push(fd.as_fd());
    send_raw(&peer, &[0], &fds);
    drop(fds);
    drop(fd);
    let refused = promptly("the refusal", || core.recv_message());
    assert!(matches!(
        refused,
        Err(TransportError::PeerViolation(
            PeerViolation::AncillaryTruncated
        ))
    ));
}

/// Closing a socket closes the fds still queued in it. The peer meanwhile
/// sees the end at once, however long that takes.
#[test]
fn dropping_a_connection_with_an_fd_nobody_read() {
    let (mut peer, core) = Connection::pair().unwrap();
    let (fd, _far) = lingering();
    peer.send_message(&frame(1), Some(fd.as_fd())).unwrap();
    drop(fd);
    promptly("dropping the connection", || drop(core));
    let end = promptly("the peer seeing the end", || peer.recv_message());
    // Linux resets a unix stream closed with data still unread, and another
    // thread does the close, so the peer reads either a clean end or a reset.
    // Both say the connection is over; how soon is what this test is about.
    let ended = match &end {
        Ok(None) => true,
        Err(TransportError::Io(err)) => err.kind() == io::ErrorKind::ConnectionReset,
        _ => false,
    };
    assert!(ended, "expected the end of the connection, got {end:?}");
}

#[test]
fn dropping_a_listener_with_a_connection_nobody_accepted() {
    let dir = std::env::temp_dir().join(format!("vitrin-slow-close-{}", std::process::id()));
    let listener = Listener::bind(dir.join("core.sock")).unwrap();
    let mut peer = Connection::connect(listener.socket_path()).unwrap();
    let (fd, _far) = lingering();
    peer.send_message(&frame(1), Some(fd.as_fd())).unwrap();
    drop(fd);
    promptly("dropping the listener", || drop(listener));
    std::fs::remove_dir_all(dir).unwrap();
}

/// Each connection closes on its own, so one that is stuck costs the others
/// nothing.
#[test]
fn a_stuck_close_holds_up_no_other_connection() {
    let (mut stuck_peer, mut stuck) = Connection::pair().unwrap();
    let (fd, _far) = lingering();
    stuck_peer
        .send_message(&frame(1), Some(fd.as_fd()))
        .unwrap();
    drop(fd);
    drop(stuck.recv_message().unwrap());

    let (mut peer, mut core) = Connection::pair().unwrap();
    let (mut reader, writer) = io::pipe().unwrap();
    peer.send_message(&frame(1), Some(writer.as_fd())).unwrap();
    drop(writer);
    drop(core.recv_message().unwrap());
    // Ends only once the core's copy of the write end is really closed.
    promptly("the other connection's close", || {
        io::copy(&mut reader, &mut io::sink()).unwrap()
    });
}

#[test]
fn waiting_closes_are_bounded_per_connection() {
    let (mut peer, mut core) = Connection::pair().unwrap();
    // The first one is being closed for a minute, and the rest wait for it.
    let (fd, _far) = lingering();
    peer.send_message(&frame(1), Some(fd.as_fd())).unwrap();
    drop(fd);
    drop(core.recv_message().unwrap());
    let (pipe, _w) = io::pipe().unwrap();
    for _ in 1..MAX_DEFERRED_CLOSES {
        peer.send_message(&frame(1), Some(pipe.as_fd())).unwrap();
        drop(core.recv_message().unwrap());
    }
    peer.send_message(&frame(0), None).unwrap();
    assert!(
        core.recv_message().is_ok(),
        "a message without an fd is fine"
    );
    peer.send_message(&frame(1), Some(pipe.as_fd())).unwrap();
    let refused = promptly("the refusal", || core.recv_message());
    assert!(matches!(
        refused,
        Err(TransportError::PeerViolation(
            PeerViolation::DeferredCloseOverflow
        ))
    ));
    promptly("dropping the connection", || drop(core));
}

/// Memory closes in place, which is what keeps an honest shim's frames off
/// the closing thread.
#[test]
fn a_memfd_never_waits() {
    let memfd = rustix::fs::memfd_create("slow-close", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    let received = ReceivedFd::from(memfd);
    let closer = received.closer();
    drop(received);
    assert_eq!(closer.outstanding(), 0);
}
