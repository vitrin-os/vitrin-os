// SPDX-License-Identifier: MPL-2.0
//! Where a committed tree is read and prepared: one thread per shim
//! connection, one tree at a time (GHSA-xw4h-mw8h-qx9r).
//!
//! Reading the largest legal tree and working out which of its nodes are
//! which takes hundreds of milliseconds, and the event loop is the only
//! thread every other client, realm, input device and signal has. So the
//! commit that carries a tree waits for this thread, and only its own
//! connection waits with it: the core stops reading that connection until the
//! tree is ready and then latches the whole commit, pixels and tree, in one
//! step. So the shim's messages keep their order, a tree still never describes
//! pixels that are not on screen, and until the latch the view is exactly what
//! it was before the commit, for a compare-and-swap as for an observer.
//!
//! # What bounds it
//!
//! - **One job per connection.** The next commit is not read before this one
//!   is latched, so there is no queue here to grow.
//! - **One latched tree per presented frame.** A second tree committed before
//!   the first was presented waits for the presentation
//!   ([`crate::shim::ShimServer::presented`]). A shim that paces on
//!   `frame_done`, as every shim should, never meets this.
//! - **A rate of nodes** ([`NodeBudget`]), or a hostile shim would keep this
//!   thread, and a core of the machine, busy for good.
//!
//! The thread starts with the connection's first tree and ends with the
//! connection. It is not joined: a job in progress finishes on its own and
//! its result is dropped.

use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use vitrin_ipc::Waker;

use super::{InvalidTree, LatchBase, Prepared, StagedTree};

/// Nodes a connection may have latched per second, sustained.
///
/// A tree of 2 000 nodes, a busy page, stays under it at 60 trees a second.
/// The largest tree costs the same work as 65 536 small nodes, so what a
/// realm can keep busy is a share of one core.
pub(crate) const NODES_PER_SECOND: u32 = 131_072;

/// Nodes a connection may have latched at once after a quiet time: one tree
/// at the node bound does not wait.
const BURST_NODES: u32 = vitrin_protocol::tree::MAX_NODES as u32;

/// Payload bytes that count as one node, so that a tree of few nodes and long
/// strings is charged for its strings. The two payload bounds divided: a tree
/// at either one costs the same.
const BYTES_PER_NODE: u32 = super::MAX_TREE_BYTES / BURST_NODES;

/// When the next tree of a connection may be read.
#[derive(Debug, Default)]
pub(crate) struct NodeBudget {
    /// When every tree charged so far will have been paid for.
    paid_at: Option<Instant>,
}

impl NodeBudget {
    /// Charge `tree` at `now`; when its reading may start.
    fn charge(&mut self, tree: &StagedTree, now: Instant) -> Instant {
        self.charge_nodes(tree.nodes.max(tree.size / BYTES_PER_NODE), now)
    }

    fn charge_nodes(&mut self, nodes: u32, now: Instant) -> Instant {
        let time_for = |nodes: u32| Duration::from_secs(1) * nodes / NODES_PER_SECOND;
        let paid_at = self.paid_at.map_or(now, |at| at.max(now)) + time_for(nodes);
        self.paid_at = Some(paid_at);
        // Whatever fits in the burst is lent.
        let start = paid_at.checked_sub(time_for(BURST_NODES));
        start.map_or(now, |start| start.max(now))
    }
}

struct Job {
    tree: StagedTree,
    base: LatchBase,
    not_before: Instant,
}

type Outcome = Result<Prepared, InvalidTree>;

/// One connection's tree reader.
pub(crate) struct TreeWorker {
    /// Asked for a turn on the connection when a tree is ready. `None` in a
    /// server no event loop drives, which reads its trees in place.
    waker: Option<Waker>,
    thread: Option<Thread>,
    budget: NodeBudget,
    /// The tree read in place, or the reason it could not be handed over.
    in_place: Option<Outcome>,
}

struct Thread {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<Outcome>,
}

impl TreeWorker {
    /// A worker that reads in place, on the caller's thread.
    pub fn in_place() -> Self {
        Self {
            waker: None,
            thread: None,
            budget: NodeBudget::default(),
            in_place: None,
        }
    }

    /// From now on, read on a thread and call `waker` when a tree is ready.
    pub fn use_thread(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    /// Start reading `tree`, to be latched on `base`. The answer comes from
    /// [`finished`](Self::finished); there must be none outstanding.
    pub fn start(&mut self, tree: StagedTree, base: LatchBase) {
        let Some(waker) = &self.waker else {
            self.in_place = Some(tree.read().map(|tree| base.prepare(tree)));
            return;
        };
        let not_before = self.budget.charge(&tree, Instant::now());
        let thread = match &mut self.thread {
            Some(thread) => thread,
            none => match spawn(waker.clone()) {
                Ok(thread) => none.insert(thread),
                Err(err) => {
                    let err = format!("no thread to read it on: {err}");
                    self.in_place = Some(Err(InvalidTree::Unreadable(err)));
                    waker.wake();
                    return;
                }
            },
        };
        // It fails only if the thread is gone, which `finished` reports.
        let _ = thread.jobs.send(Job {
            tree,
            base,
            not_before,
        });
    }

    /// The outcome of the last [`start`](Self::start), once there is one.
    pub fn finished(&mut self) -> Option<Outcome> {
        if let Some(outcome) = self.in_place.take() {
            return Some(outcome);
        }
        match self.thread.as_ref()?.done.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            // Only a panic ends the thread before its connection. Fail
            // closed: the realm goes, the core stays.
            Err(TryRecvError::Disconnected) => Some(Err(InvalidTree::Unreadable(
                "the thread reading it is gone".into(),
            ))),
        }
    }
}

/// Start the reading thread. It inherits the event loop's signal mask, so a
/// signal the loop collects through a signalfd is not delivered here instead.
fn spawn(waker: Waker) -> std::io::Result<Thread> {
    let (jobs, inbox) = mpsc::channel::<Job>();
    let (outbox, done) = mpsc::channel();
    std::thread::Builder::new()
        .name("vitrin-tree".into())
        .spawn(move || {
            // Declared first, so dropped last: when a panic unwinds, the
            // connection is woken after `outbox` is gone and finds out.
            let waker = WakeOnDrop(waker);
            let outbox = outbox;
            while let Ok(job) = inbox.recv() {
                // Nothing is sent while a job is in hand, so waiting here is
                // a sleep that the end of the connection cuts short.
                let wait = job.not_before.saturating_duration_since(Instant::now());
                if !wait.is_zero()
                    && inbox.recv_timeout(wait).err() != Some(RecvTimeoutError::Timeout)
                {
                    return;
                }
                let outcome = job.tree.read().map(|tree| job.base.prepare(tree));
                if outbox.send(outcome).is_err() {
                    return;
                }
                waker.0.wake();
            }
        })?;
    Ok(Thread { jobs, done })
}

struct WakeOnDrop(Waker);

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        self.0.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_connection_may_latch_one_full_tree_at_once_and_then_pays() {
        let start = Instant::now();
        let mut budget = NodeBudget::default();
        assert_eq!(budget.charge_nodes(BURST_NODES, start), start);
        let full = Duration::from_secs(1) * BURST_NODES / NODES_PER_SECOND;
        assert_eq!(budget.charge_nodes(BURST_NODES, start), start + full);
        // Once paid for, all of it is lent again, and no more than that.
        let later = start + 10 * full;
        assert_eq!(budget.charge_nodes(BURST_NODES, later), later);
        assert_eq!(budget.charge_nodes(BURST_NODES, later), later + full);
    }

    #[test]
    fn a_busy_page_at_sixty_trees_a_second_never_waits() {
        let start = Instant::now();
        let mut budget = NodeBudget::default();
        for frame in 0..600 {
            let now = start + Duration::from_secs(1) * frame / 60;
            assert_eq!(budget.charge_nodes(2_000, now), now, "frame {frame}");
        }
    }
}
