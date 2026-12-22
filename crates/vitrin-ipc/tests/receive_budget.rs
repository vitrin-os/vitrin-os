// SPDX-License-Identifier: MPL-2.0
//! GHSA-m327-vrg8-qjjc: one peer that keeps sending must not keep the loop.
//!
//! These are component tests of the [`ConnectionSource`] receive loop. The
//! claim about the shipped binary -- other clients are answered and the
//! dead-man switch fires while a realm floods the core -- is
//! `tests/integration/test_hostile_client.py`'s.
//!
//! Gated on the `server` feature, like the glue it tests.
#![cfg(feature = "server")]

use std::io::Write as _;
use std::ops::ControlFlow;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use calloop::{EventLoop, LoopHandle, RegistrationToken};
use vitrin_ipc::{
    Connection, ConnectionEvent, ConnectionSource, DisconnectReason, FrameHeader,
    MAX_FRAMES_PER_DISPATCH, MAX_RECEIVE_TIME_PER_DISPATCH,
};
use vitrin_protocol::wire::patch_size;

/// `count` 8-byte frames back to back: the cheapest thing a peer can send.
fn frames(count: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..count {
        let mut one = Vec::new();
        FrameHeader {
            object_id: 1,
            size: 0,
            opcode: 0,
            fd_count: 0,
        }
        .encode_with_placeholder_size(&mut one);
        patch_size(&mut one);
        out.extend_from_slice(&one);
    }
    out
}

/// What the core side saw on the one connection under test.
struct Core {
    handle: LoopHandle<'static, Core>,
    token: Option<RegistrationToken>,
    messages: usize,
    disconnected: bool,
    fault: Option<DisconnectReason>,
    /// Handler cost per message.
    work: Duration,
    /// Close the connection from inside the first message's handler, the way
    /// `vitrind` does on a protocol violation.
    close_on_first: bool,
}

fn wire() -> (EventLoop<'static, Core>, Core, UnixStream) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let event_loop: EventLoop<'static, Core> = EventLoop::try_new().unwrap();
    let handle = event_loop.handle();
    let source = ConnectionSource::new(Connection::from_fd(ours.into()).unwrap()).unwrap();
    let token = handle
        .insert_source(source, |event, _conn, core: &mut Core| {
            match event {
                ConnectionEvent::Message(_) => {
                    core.messages += 1;
                    thread::sleep(core.work);
                    if core.close_on_first {
                        if let Some(token) = core.token.take() {
                            core.handle.remove(token);
                        }
                        return ControlFlow::Break(());
                    }
                }
                ConnectionEvent::Woken => unreachable!("no outbox on this connection"),
                ConnectionEvent::Disconnected => core.disconnected = true,
                ConnectionEvent::Fault(reason) => core.fault = Some(reason),
            }
            ControlFlow::Continue(())
        })
        .unwrap();
    let core = Core {
        handle,
        token: Some(token),
        messages: 0,
        disconnected: false,
        fault: None,
        work: Duration::ZERO,
        close_on_first: false,
    };
    (event_loop, core, theirs)
}

/// One iteration of the loop; what it delivered.
fn turn(event_loop: &mut EventLoop<'static, Core>, core: &mut Core) -> usize {
    let before = core.messages;
    event_loop
        .dispatch(Some(Duration::from_millis(20)), core)
        .unwrap();
    core.messages - before
}

fn pump_until(
    event_loop: &mut EventLoop<'static, Core>,
    core: &mut Core,
    done: impl Fn(&Core) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(core) {
        assert!(
            Instant::now() < deadline,
            "not reached in time: {} messages, disconnected = {}, fault = {:?}",
            core.messages,
            core.disconnected,
            core.fault
        );
        turn(event_loop, core);
    }
}

/// The advisory's shape: a peer that never stops writing. Every iteration
/// still returns, and none delivers more than the budget.
#[test]
fn a_peer_that_never_stops_writing_does_not_keep_the_loop() {
    let (mut event_loop, mut core, mut peer) = wire();
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let stop = stop.clone();
        // Bounded by itself too, so an unbudgeted loop fails the assertion
        // below instead of hanging the harness.
        let give_up = Instant::now() + Duration::from_secs(5);
        thread::spawn(move || {
            let chunk = frames(8192);
            while !stop.load(Ordering::Relaxed) && Instant::now() < give_up {
                if peer.write_all(&chunk).is_err() {
                    break;
                }
            }
        })
    };
    let mut full_turns = 0;
    for _ in 0..200 {
        let delivered = turn(&mut event_loop, &mut core);
        assert!(
            delivered <= MAX_FRAMES_PER_DISPATCH,
            "one iteration delivered {delivered} frames of one peer"
        );
        full_turns += usize::from(delivered == MAX_FRAMES_PER_DISPATCH);
    }
    assert!(full_turns > 0, "the peer never even filled one budget");
    assert!(core.fault.is_none(), "writing fast is not misbehavior");
    stop.store(true, Ordering::Relaxed);
    // Close our end, so a writer blocked on it wakes. The source lives until
    // the last loop handle goes, and `core` holds one.
    core.handle.remove(core.token.take().unwrap());
    writer.join().unwrap();
}

/// The frame budget does not bound a loop whose frames are expensive.
#[test]
fn slow_frames_end_the_turn_on_time() {
    let (mut event_loop, mut core, mut peer) = wire();
    core.work = MAX_RECEIVE_TIME_PER_DISPATCH / 2;
    peer.write_all(&frames(20)).unwrap();
    // Each handler takes at least half the time budget, so the third frame
    // can never be started.
    let delivered = turn(&mut event_loop, &mut core);
    assert!((1..=2).contains(&delivered), "delivered {delivered}");
    pump_until(&mut event_loop, &mut core, |c| c.messages == 20);
}

/// Frames past the budget have already left the socket, so nothing will ever
/// make it readable for them again. They must arrive all the same.
#[test]
fn frames_past_the_budget_arrive_without_another_byte_from_the_peer() {
    let (mut event_loop, mut core, mut peer) = wire();
    let count = MAX_FRAMES_PER_DISPATCH * 5 + 3;
    peer.write_all(&frames(count)).unwrap();
    pump_until(&mut event_loop, &mut core, |c| c.messages == count);
    assert!(core.fault.is_none() && !core.disconnected);
    // And once they are delivered the source goes quiet: no busy loop.
    let start = Instant::now();
    assert_eq!(turn(&mut event_loop, &mut core), 0);
    assert!(
        start.elapsed() >= Duration::from_millis(15),
        "an idle connection kept waking the loop"
    );
}

/// A peer that says a lot and leaves is heard to the end, then forgotten.
#[test]
fn everything_sent_before_a_close_is_delivered_before_the_close() {
    let (mut event_loop, mut core, mut peer) = wire();
    let count = MAX_FRAMES_PER_DISPATCH * 3;
    peer.write_all(&frames(count)).unwrap();
    drop(peer);
    pump_until(&mut event_loop, &mut core, |c| c.disconnected);
    assert_eq!(core.messages, count);
}

/// A violation the budget left in the buffer still kills the connection.
#[test]
fn a_violation_past_the_budget_is_still_reported() {
    let (mut event_loop, mut core, mut peer) = wire();
    let mut bytes = frames(MAX_FRAMES_PER_DISPATCH);
    let mut bad = frames(1);
    bad[4..6].copy_from_slice(&3u16.to_le_bytes()); // size < header
    bytes.extend_from_slice(&bad);
    peer.write_all(&bytes).unwrap();
    pump_until(&mut event_loop, &mut core, |c| c.fault.is_some());
    assert!(matches!(core.fault, Some(DisconnectReason::Oversized(_))));
    assert_eq!(core.messages, MAX_FRAMES_PER_DISPATCH);
}

/// Closing the connection from inside the handler ends its receive loop
/// there, whatever else the peer had already sent.
#[test]
fn a_connection_the_core_closed_delivers_nothing_more() {
    let (mut event_loop, mut core, mut peer) = wire();
    core.close_on_first = true;
    peer.write_all(&frames(50)).unwrap();
    for _ in 0..5 {
        turn(&mut event_loop, &mut core);
    }
    assert_eq!(core.messages, 1);
    assert!(!core.disconnected && core.fault.is_none());
    // The descriptor is really gone, not parked in a dead source.
    let mut poll = [rustix::event::PollFd::new(
        &peer,
        rustix::event::PollFlags::IN,
    )];
    rustix::event::poll(
        &mut poll,
        Some(&rustix::event::Timespec {
            tv_sec: 1,
            tv_nsec: 0,
        }),
    )
    .unwrap();
    assert!(poll[0].revents().contains(rustix::event::PollFlags::HUP));
}
