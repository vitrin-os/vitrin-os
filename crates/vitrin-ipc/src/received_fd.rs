// SPDX-License-Identifier: MPL-2.0
//! Ownership of descriptors a peer chose, so that closing one never blocks
//! the thread that received it (GHSA-324v-j43p-g446).
//!
//! `close(2)` can sleep, and what a descriptor *is* decides for how long. The
//! last close of a TCP socket with `SO_LINGER` and unsent data sleeps for as
//! many seconds as its owner asked, `O_NONBLOCK` or not; a file on a FUSE
//! mount runs its server's `flush`. The trusted core is one thread, so a
//! close made there stops every client, realm, input device and signal, the
//! dead-man switch among them.
//!
//! Refusing a bad descriptor does not help, because refusing it closes it.
//! Nor does undoing the linger first: the sender may hold a duplicate and set
//! it again. So a received descriptor lives in a [`ReceivedFd`], and dropping
//! one gives it to a thread that has nothing else to do.
//!
//! # Closed at once, all the same
//!
//! A descriptor that answers `F_GET_SEALS` is memory (memfd, tmpfs or
//! hugetlbfs). The kernel implements that call for nothing else and no peer
//! can fake it, so its close waits for nobody and happens in place. That is
//! every buffer and every tree an honest shim sends, which is why the
//! ordinary frame path starts no thread.
//!
//! # One thread per connection, while there is something to close
//!
//! A single shared thread would let one peer's slow close hold up everyone
//! else's. Each connection therefore has its own [`Closer`], whose thread
//! starts with the first descriptor it is given and ends when it runs out. It
//! is never joined: a process that exits does not wait for it, and the kernel
//! interrupts the sleep.
//!
//! What a peer can pile up this way is bounded by
//! [`MAX_DEFERRED_CLOSES`](crate::MAX_DEFERRED_CLOSES): the connection is
//! refused further descriptors, and so dies, once that many are waiting. What
//! it can pile up by connecting again is bounded by
//! `MAX_CLOSING_THREADS`: a listener accepts nobody new while that many threads
//! are at it.

use std::collections::VecDeque;
use std::fmt;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The sum of every [`Closer`]'s outstanding closes.
static PENDING: AtomicUsize = AtomicUsize::new(0);

/// How many received descriptors this process still has to close, over all
/// connections. Whoever counts open descriptors has to wait for zero first,
/// or it counts these too.
pub fn pending_closes() -> usize {
    PENDING.load(Ordering::Acquire)
}

/// How many [`Closer`] threads are running.
static THREADS: AtomicUsize = AtomicUsize::new(0);

/// How many threads this process has closing descriptors, over all
/// connections: what `MAX_CLOSING_THREADS` bounds.
pub fn closing_threads() -> usize {
    THREADS.load(Ordering::Acquire)
}

/// Where one connection's received descriptors go to be closed. Clones share
/// the same thread and the same count.
#[derive(Clone, Default)]
pub struct Closer {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// Waiting for the thread. Non-empty only while `running`.
    queue: VecDeque<OwnedFd>,
    /// Handed over and not closed yet: the queue, plus the one the thread is
    /// closing now.
    outstanding: usize,
    running: bool,
}

impl Closer {
    /// Take ownership of `fd` as a peer's descriptor.
    pub fn guard(&self, fd: OwnedFd) -> ReceivedFd {
        ReceivedFd {
            fd: Some(fd),
            closer: self.clone(),
        }
    }

    /// How many descriptors are still waiting to be closed.
    pub fn outstanding(&self) -> usize {
        self.lock().outstanding
    }

    /// Close `fd` on this connection's closing thread.
    fn close(&self, fd: OwnedFd) {
        let mut state = self.lock();
        state.outstanding += 1;
        PENDING.fetch_add(1, Ordering::Release);
        state.queue.push_back(fd);
        if state.running {
            return;
        }
        let shared = self.clone();
        // The thread inherits this one's signal mask, so a signal the event
        // loop collects through a signalfd is not delivered there instead.
        let spawned = std::thread::Builder::new()
            .name("vitrin-close".into())
            .spawn(move || shared.run());
        match spawned {
            // Before the lock is let go, so before the thread can take it off.
            Ok(_detached) => {
                state.running = true;
                THREADS.fetch_add(1, Ordering::Release);
            }
            Err(_) => {
                // No thread to be had. Closing here could block, so the
                // descriptor leaks instead. It stays counted, which makes
                // the leak bounded and ends the connection at the cap.
                while let Some(fd) = state.queue.pop_front() {
                    std::mem::forget(fd);
                }
            }
        }
    }

    /// The closing thread: close what is queued, then end.
    fn run(&self) {
        let mut state = self.lock();
        while let Some(fd) = state.queue.pop_front() {
            drop(state);
            drop(fd);
            state = self.lock();
            state.outstanding -= 1;
            PENDING.fetch_sub(1, Ordering::Release);
        }
        state.running = false;
        THREADS.fetch_sub(1, Ordering::Release);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // Nothing panics while holding the lock, and the state would still
        // be consistent if something did.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for Closer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Closer")
            .field("outstanding", &self.outstanding())
            .finish()
    }
}

/// A descriptor received from a peer. Dropping it never blocks: see the
/// [module docs](self).
///
/// Converting it into an [`OwnedFd`] gives that up. Do so only for a
/// descriptor already known to close promptly, or on a thread that may wait.
#[derive(Debug)]
pub struct ReceivedFd {
    /// `None` only once [`From`] has taken it out.
    fd: Option<OwnedFd>,
    closer: Closer,
}

impl ReceivedFd {
    /// The closer this descriptor belongs to, for guarding it again after a
    /// generated `decode` has unwrapped it.
    pub fn closer(&self) -> Closer {
        self.closer.clone()
    }
}

impl From<OwnedFd> for ReceivedFd {
    /// Guard a descriptor that came with no connection, with a closer of its
    /// own.
    fn from(fd: OwnedFd) -> Self {
        Closer::default().guard(fd)
    }
}

impl From<ReceivedFd> for OwnedFd {
    fn from(mut received: ReceivedFd) -> Self {
        received
            .fd
            .take()
            .expect("the descriptor is only taken by value, here")
    }
}

impl AsFd for ReceivedFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd
            .as_ref()
            .expect("the descriptor is only taken by value, in `From`")
            .as_fd()
    }
}

impl Drop for ReceivedFd {
    fn drop(&mut self) {
        let Some(fd) = self.fd.take() else { return };
        if rustix::fs::fcntl_get_seals(&fd).is_ok() {
            drop(fd);
        } else {
            self.closer.close(fd);
        }
    }
}
