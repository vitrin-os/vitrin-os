// SPDX-License-Identifier: MPL-2.0
//! [`Outbox::pause_reading`] and [`vitrin_ipc::Waker`]: the core handed a
//! message to another thread, and the ones behind it have to wait their turn
//! without anything else waiting with them (GHSA-xw4h-mw8h-qx9r).
//!
//! Gated on the `server` feature (the calloop glue); a `--features client`
//! build compiles this file to nothing.
#![cfg(feature = "server")]

use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use calloop::EventLoop;
use vitrin_ipc::{reply, Connection, ConnectionEvent, ConnectionSource, FrameHeader, Outbox};

/// An 8-byte frame whose opcode is all a test needs to tell it by.
fn frame(opcode: u8) -> Vec<u8> {
    let mut out = Vec::new();
    FrameHeader {
        object_id: 1,
        size: 8,
        opcode,
        fd_count: 0,
    }
    .encode_with_placeholder_size(&mut out);
    vitrin_protocol::wire::patch_size(&mut out);
    out
}

/// The opcode whose handler pauses the connection.
const PAUSE: u8 = 7;

struct Core {
    outbox: Outbox,
    seen: Vec<String>,
    /// Resume on the next wake, after answering with this frame.
    resume_on_wake: bool,
}

fn core(conn: Connection) -> (EventLoop<'static, Core>, Core) {
    let event_loop = EventLoop::try_new().unwrap();
    let (source, outbox) = ConnectionSource::with_outbox(conn).unwrap();
    event_loop
        .handle()
        .insert_source(source, |event, conn, core: &mut Core| {
            match event {
                ConnectionEvent::Message(msg) => {
                    core.seen.push(format!("message {}", msg.header.opcode));
                    if msg.header.opcode == PAUSE {
                        core.outbox.pause_reading();
                    }
                }
                ConnectionEvent::Woken => {
                    core.seen.push("woken".into());
                    if core.resume_on_wake {
                        reply(conn, &frame(99), None).unwrap();
                        core.outbox.resume_reading();
                    }
                }
                ConnectionEvent::Disconnected => core.seen.push("disconnected".into()),
                ConnectionEvent::Fault(reason) => core.seen.push(format!("fault: {reason}")),
            }
            ControlFlow::Continue(())
        })
        .unwrap();
    let core = Core {
        outbox,
        seen: Vec::new(),
        resume_on_wake: true,
    };
    (event_loop, core)
}

/// Run the loop for `time`; how often it came round.
fn run(event_loop: &mut EventLoop<'static, Core>, core: &mut Core, time: Duration) -> usize {
    let until = Instant::now() + time;
    let mut rounds = 0;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        event_loop.dispatch(Some(left), core).unwrap();
        rounds += 1;
    }
    rounds
}

const A_WHILE: Duration = Duration::from_millis(100);

#[test]
fn frames_behind_a_pause_wait_for_the_other_thread_and_keep_their_order() {
    let (ours, mut peer) = Connection::pair().unwrap();
    let (mut event_loop, mut core) = core(ours);
    // Together, so that some are already read off the socket at the pause.
    let burst: Vec<u8> = [1, PAUSE, 2, 3].into_iter().flat_map(frame).collect();
    rustix::net::send(&peer, &burst, rustix::net::SendFlags::empty()).unwrap();
    run(&mut event_loop, &mut core, A_WHILE);
    peer.send_message(&frame(4), None).unwrap();
    run(&mut event_loop, &mut core, A_WHILE);
    assert_eq!(core.seen, ["message 1", "message 7"]);

    // What the core has to say meanwhile still goes out.
    core.outbox.send(&frame(50)).unwrap();
    run(&mut event_loop, &mut core, A_WHILE);
    assert_eq!(peer.recv_message().unwrap().unwrap().header.opcode, 50);

    let waker = core.outbox.waker();
    let worker = std::thread::spawn(move || waker.wake());
    // However late the thread gets to run.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while core.seen.len() < 6 && std::time::Instant::now() < deadline {
        run(&mut event_loop, &mut core, A_WHILE);
    }
    worker.join().unwrap();
    assert_eq!(
        core.seen[2..],
        ["woken", "message 2", "message 3", "message 4"]
    );
    assert_eq!(peer.recv_message().unwrap().unwrap().header.opcode, 99);
}

#[test]
fn a_wake_that_does_not_resume_leaves_the_connection_paused() {
    let (ours, mut peer) = Connection::pair().unwrap();
    let (mut event_loop, mut core) = core(ours);
    core.resume_on_wake = false;
    peer.send_message(&frame(PAUSE), None).unwrap();
    peer.send_message(&frame(1), None).unwrap();
    run(&mut event_loop, &mut core, A_WHILE);
    for _ in 0..2 {
        core.outbox.wake();
        let rounds = run(&mut event_loop, &mut core, A_WHILE);
        assert!(rounds < 10, "{rounds} rounds for one wake");
    }
    assert_eq!(core.seen, ["message 7", "woken", "woken"]);
}

/// The kernel reports a hangup whatever the interest, so a paused connection
/// left level-triggered would spin the loop until it is resumed.
#[test]
fn a_peer_that_hangs_up_during_a_pause_is_noticed_after_it_without_a_spin() {
    let (ours, mut peer) = Connection::pair().unwrap();
    let (mut event_loop, mut core) = core(ours);
    peer.send_message(&frame(PAUSE), None).unwrap();
    peer.send_message(&frame(1), None).unwrap();
    run(&mut event_loop, &mut core, A_WHILE);
    drop(peer);
    let rounds = run(&mut event_loop, &mut core, A_WHILE);
    assert!(
        rounds < 10,
        "the loop came round {rounds} times for nothing"
    );
    assert_eq!(core.seen, ["message 7"]);

    // Resumed from outside a dispatch of the connection.
    core.outbox.resume_reading();
    run(&mut event_loop, &mut core, A_WHILE);
    assert_eq!(core.seen, ["message 7", "message 1", "disconnected"]);
}
