// SPDX-License-Identifier: MPL-2.0
//! A peer that leaves a slow close behind and connects again must not pile up
//! closing threads: over all connections there are at most
//! [`MAX_CLOSING_THREADS`], and then nobody is accepted until one is done.
//!
//! Alone in its file, because the count is the process's.

#![cfg(feature = "server")]

use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

use calloop::EventLoop;
use rustix::net::{sockopt, AddressFamily, SocketType};
use vitrin_ipc::received_fd::closing_threads;
use vitrin_ipc::{
    Connection, Listener, ListenerEvent, ListenerSource, ACCEPT_RETRY_DELAY, MAX_CLOSING_THREADS,
};
use vitrin_protocol::wire::{patch_size, FrameHeader};

const LINGER: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Seen {
    accepted: usize,
    held: usize,
}

/// A socket whose last close sleeps for as long as the returned peer lives.
/// Small buffers: there are many of these at once.
fn lingering(server: &OwnedFd, at: SocketAddr) -> (OwnedFd, OwnedFd) {
    let mut sender = TcpStream::connect(at).unwrap();
    let peer = rustix::net::accept(server).unwrap();
    sockopt::set_socket_send_buffer_size(&sender, 4096).unwrap();
    sender.set_nonblocking(true).unwrap();
    let full = loop {
        if let Err(err) = sender.write(&[0; 4096]) {
            break err;
        }
    };
    assert_eq!(full.kind(), io::ErrorKind::WouldBlock);
    sockopt::set_socket_linger(&sender, Some(LINGER)).unwrap();
    (sender.into(), peer)
}

#[test]
fn reconnecting_does_not_pile_up_closing_threads() {
    const EXTRA: usize = 20;
    let server = rustix::net::socket(AddressFamily::INET, SocketType::STREAM, None).unwrap();
    sockopt::set_socket_recv_buffer_size(&server, 4096).unwrap();
    rustix::net::bind(&server, &SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    rustix::net::listen(&server, 16).unwrap();
    let at = SocketAddr::try_from(rustix::net::getsockname(&server).unwrap()).unwrap();

    let mut header = Vec::new();
    FrameHeader {
        object_id: 1,
        size: 0,
        opcode: 0,
        fd_count: 1,
    }
    .encode_with_placeholder_size(&mut header);
    patch_size(&mut header);

    let dir = std::env::temp_dir().join(format!("vitrin-reconnect-{}", std::process::id()));
    let path = dir.join("core.sock");
    let mut event_loop: EventLoop<Seen> = EventLoop::try_new().unwrap();
    let listener = ListenerSource::new(Listener::bind(&path).unwrap()).unwrap();
    event_loop
        .handle()
        .insert_source(listener, |event, _, seen| match event {
            // As the core drops a peer: what it sent was never read.
            ListenerEvent::Incoming(conn) => {
                seen.accepted += 1;
                drop(conn);
            }
            ListenerEvent::Held => seen.held += 1,
            ListenerEvent::AcceptError(err) => panic!("accept: {err}"),
        })
        .unwrap();

    let mut seen = Seen::default();
    let mut far = Vec::new();
    // Kept, because closing this end would take a thread of its own.
    let mut peers = Vec::new();
    for _ in 0..MAX_CLOSING_THREADS + EXTRA {
        let mut peer = Connection::connect(&path).unwrap();
        let (fd, end) = lingering(&server, at);
        peer.send_message(&header, Some(fd.as_fd())).unwrap();
        // Before the core sees it, or the last close would be this one.
        drop(fd);
        far.push(end);
        peers.push(peer);
        event_loop.dispatch(Duration::ZERO, &mut seen).unwrap();
        assert!(closing_threads() <= MAX_CLOSING_THREADS);
    }
    let started = Instant::now();
    while started.elapsed() < 4 * ACCEPT_RETRY_DELAY {
        event_loop.dispatch(ACCEPT_RETRY_DELAY, &mut seen).unwrap();
    }
    assert_eq!(closing_threads(), MAX_CLOSING_THREADS);
    assert_eq!(seen.accepted, MAX_CLOSING_THREADS, "the rest must wait");
    assert!(seen.held >= 2, "it looks again: {} times", seen.held);

    // The closes end, and whoever waited is let in.
    drop(far);
    let started = Instant::now();
    while seen.accepted < MAX_CLOSING_THREADS + EXTRA && started.elapsed() < PATIENCE {
        event_loop.dispatch(ACCEPT_RETRY_DELAY, &mut seen).unwrap();
    }
    assert_eq!(seen.accepted, MAX_CLOSING_THREADS + EXTRA);
    drop(event_loop);
    std::fs::remove_dir_all(dir).unwrap();
}
