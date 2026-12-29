// SPDX-License-Identifier: MPL-2.0
//! Where a shim's payloads are read: one thread per shim connection for the
//! trees it commits, one tree at a time (GHSA-xw4h-mw8h-qx9r), and one for the
//! rows it hands over ([`crate::rows`]), one answer at a time.
//!
//! Reading the largest legal tree and working out which of its nodes are
//! which takes hundreds of milliseconds, and the event loop is the only
//! thread every other client, realm, input device and signal has. So the
//! commit that carries a tree waits for this thread, and only its own
//! connection waits with it: the core stops reading that connection until the
//! tree is ready and then latches the whole commit, pixels and tree, in one
//! step. So the shim's messages keep their order, a tree still never describes
//! pixels that are not on screen, and until the latch the view is exactly what
//! it was before the commit, for a compare-and-swap as for an observer. Rows
//! have a thread and a budget of their own ([`Reader`] is both), so they never
//! make a commit wait, and nothing of the connection waits for them.
//!
//! # What bounds it
//!
//! - **One job per reader.** The next commit is not read before this one
//!   is latched, so there is no queue here to grow. Rows wait where their asks
//!   are counted.
//! - **One latched tree per presented frame.** A second tree committed before
//!   the first was presented waits for the presentation
//!   ([`crate::shim::ShimServer::presented`]). A shim that paces on
//!   `frame_done`, as every shim should, never meets this.
//! - **A rate of nodes** ([`NodeBudget`]), or a hostile shim would keep this
//!   thread, and a core of the machine, busy for good.
//!
//! A thread starts with the connection's first payload of its kind and ends
//! with the connection. It is not joined: a job in progress finishes on its own
//! and its result is dropped.

use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use vitrin_ipc::Waker;

use super::{InvalidTree, LatchBase, Prepared, StagedTree};

/// Nodes a reader reads per second, sustained.
///
/// A tree of 2 000 nodes, a busy page, stays under it at 60 trees a second.
/// The largest tree costs the same work as 65 536 small nodes, so what a
/// realm can keep busy is a share of one core.
pub(crate) const NODES_PER_SECOND: u32 = 131_072;

/// Nodes a reader may read at once after a quiet time: one tree
/// at the node bound does not wait.
const BURST_NODES: u32 = vitrin_protocol::tree::MAX_NODES as u32;

/// When a reader's next payload may be read.
#[derive(Debug, Default)]
pub(crate) struct NodeBudget {
    /// When every payload charged so far will have been paid for.
    paid_at: Option<Instant>,
}

impl NodeBudget {
    fn charge_nodes(&mut self, nodes: u32, now: Instant) -> Instant {
        let time_for = |nodes: u32| Duration::from_secs(1) * nodes / NODES_PER_SECOND;
        let paid_at = self.paid_at.map_or(now, |at| at.max(now)) + time_for(nodes);
        self.paid_at = Some(paid_at);
        // Whatever fits in the burst is lent.
        let start = paid_at.checked_sub(time_for(BURST_NODES));
        start.map_or(now, |start| start.max(now))
    }
}

/// One payload to read, and what it is read for.
pub(crate) trait Job: Send + 'static {
    type Outcome: Send + 'static;
    /// The payload, which the budget is charged for.
    fn payload(&self) -> &StagedTree;
    fn run(self) -> Self::Outcome;
    /// The outcome when it could not be run at all.
    fn not_run(why: String) -> Self::Outcome;
}

/// The tree of a commit, to be latched on `base`.
pub(crate) struct CommitTree {
    pub tree: StagedTree,
    pub base: LatchBase,
}

impl Job for CommitTree {
    type Outcome = Result<Prepared, InvalidTree>;

    fn payload(&self) -> &StagedTree {
        &self.tree
    }

    fn run(self) -> Self::Outcome {
        self.tree.read().map(|tree| self.base.prepare(tree))
    }

    fn not_run(why: String) -> Self::Outcome {
        Err(InvalidTree::Unreadable(why))
    }
}

/// One connection's reader of one kind of payload.
pub(crate) struct Reader<J: Job> {
    /// Asked for a turn on the connection when a payload is read. `None` in a
    /// server no event loop drives, which reads in place.
    waker: Option<Waker>,
    thread: Option<Thread<J>>,
    budget: NodeBudget,
    /// What was read in place, or the reason it could not be handed over.
    in_place: Option<J::Outcome>,
}

struct Thread<J: Job> {
    /// Each with when it may start.
    jobs: mpsc::Sender<(J, Instant)>,
    done: mpsc::Receiver<J::Outcome>,
}

impl<J: Job> Reader<J> {
    /// A reader that reads in place, on the caller's thread.
    pub fn in_place() -> Self {
        Self {
            waker: None,
            thread: None,
            budget: NodeBudget::default(),
            in_place: None,
        }
    }

    /// From now on, read on a thread and call `waker` when a job is done.
    pub fn use_thread(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    /// Start `job`. The answer comes from [`finished`](Self::finished); there
    /// must be none outstanding.
    pub fn start(&mut self, job: J) {
        let Some(waker) = &self.waker else {
            self.in_place = Some(job.run());
            return;
        };
        let not_before = self
            .budget
            .charge_nodes(job.payload().cost(), Instant::now());
        let thread = match &mut self.thread {
            Some(thread) => thread,
            none => match spawn(waker.clone()) {
                Ok(thread) => none.insert(thread),
                Err(err) => {
                    self.in_place = Some(J::not_run(format!("no thread to read it on: {err}")));
                    waker.wake();
                    return;
                }
            },
        };
        // It fails only if the thread is gone, which `finished` reports.
        let _ = thread.jobs.send((job, not_before));
    }

    /// The outcome of the last [`start`](Self::start), once there is one.
    pub fn finished(&mut self) -> Option<J::Outcome> {
        if let Some(outcome) = self.in_place.take() {
            return Some(outcome);
        }
        match self.thread.as_ref()?.done.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            // Only a panic ends the thread before its connection. Fail
            // closed: what was to be read is not served, and the core stays.
            Err(TryRecvError::Disconnected) => {
                Some(J::not_run("the thread reading it is gone".into()))
            }
        }
    }
}

/// Start the reading thread. It inherits the event loop's signal mask, so a
/// signal the loop collects through a signalfd is not delivered here instead.
fn spawn<J: Job>(waker: Waker) -> std::io::Result<Thread<J>> {
    let (jobs, inbox) = mpsc::channel::<(J, Instant)>();
    let (outbox, done) = mpsc::channel();
    std::thread::Builder::new()
        .name("vitrin-tree".into())
        .spawn(move || {
            // Declared first, so dropped last: when a panic unwinds, the
            // connection is woken after `outbox` is gone and finds out.
            let waker = WakeOnDrop(waker);
            let outbox = outbox;
            while let Ok((job, not_before)) = inbox.recv() {
                // Nothing is sent while a job is in hand, so waiting here is
                // a sleep that the end of the connection cuts short.
                let wait = not_before.saturating_duration_since(Instant::now());
                if !wait.is_zero()
                    && inbox.recv_timeout(wait).err() != Some(RecvTimeoutError::Timeout)
                {
                    return;
                }
                if outbox.send(job.run()).is_err() {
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
