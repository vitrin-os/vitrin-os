// SPDX-License-Identifier: MPL-2.0
//! **Rows an app has not drawn** (P2.5.7, issue #416): what one shim was asked
//! for and has not answered.
//!
//! A tree holds the rows an app draws. `vitrin_view.request_rows` asks the app
//! for others, and between the request and its terminal stands an app that may
//! be slow, hang or lie. This module is what the core keeps in between, one
//! [`Asks`] per shim connection:
//!
//! 1. the chokepoint admits the use, like any other of the `observe` verb
//!    ([`crate::enforcement`]), and says no more about it;
//! 2. the runtime puts it to the realm's shim ([`Asks::ask`]), or ends it here
//!    and now;
//! 3. the shim answers ([`Asks::answered`], [`Asks::declined`]) and the rows are
//!    read off the event loop, or nobody waits any more ([`Asks::sweep`]);
//! 4. the chokepoint is asked once more, at the instant of delivery, and gives
//!    the request its terminal ([`crate::enforcement::Chokepoint::settle_rows`]).
//!
//! # What an app that does not answer costs
//!
//! Its own rows, and nothing else. Nothing in the core waits for it: an ask is
//! an entry in a table with a deadline. When that passes, the agent is told
//! `timed_out` and the entry stays, because the app still owes the answer; while
//! one such entry stands, nothing more is asked of the app and every further
//! request is `timed_out` at once. So a hung app is sent a handful of messages in
//! all, however often it is asked for.
//!
//! # What an app that answers too much costs
//!
//! A payload is held to every bound of a tree, and read on a thread of this
//! connection's own, one at a time and under a rate of nodes
//! ([`crate::semantic::worker`]). Until then it is a descriptor: at most
//! [`MAX_PER_VIEW`] of them, because an answer that is not read yet still takes
//! its ask's place. That thread is not the one the commits' trees are read on,
//! so rows never make a frame wait.
//!
//! The descriptors come out of the principals' share of the table, because it is
//! principals that ask ([`crate::admission`]). An answer that would be held above
//! it, or whose copy would, is closed and its request ends as `internal`.

use std::collections::BTreeMap;
use std::fmt;
use std::os::fd::{AsRawFd, RawFd};
use std::time::{Duration, Instant};

use vitrin_protocol::generated::vitrin_grant::Refusal;
use vitrin_protocol::generated::vitrin_shim_surface::events::RequestRows;
use vitrin_protocol::generated::vitrin_view::RowsFailure;

use crate::grants::{GrantId, NodeTarget};
use crate::petitions::ConnectionId;
use crate::semantic::worker::Reader;
use crate::semantic::{HandedRows, InvalidTree, ReadRows, RowsWanted, StagedTree};

/// The most rows one request may ask for (IDL `vitrin_view.request_rows`).
pub(crate) const MAX_ROWS: u32 = 4096;

/// How long an app has to answer. A deadline that passes is noticed by the turn
/// after it, at most a second later.
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// The most asks one principal connection may have unanswered. An answer can
/// be 16 MiB, and each is copied out for the agent it goes to.
pub(crate) const MAX_PER_CONNECTION: usize = 4;

/// The most asks one shim may have unanswered (IDL
/// `vitrin_shim_surface.request_rows`), everybody's together.
pub(crate) const MAX_PER_VIEW: usize = 16;

/// One `request_rows` of a principal connection, by the number its server gave
/// it: what joins the journal's two entries about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowsId(pub u64);

impl fmt::Display for RowsId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "rows-{}", self.0)
    }
}

/// What a `request_rows` asks for: `count` rows from `first` on, of `node`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowsRange {
    pub node: u32,
    pub first: u32,
    pub count: u32,
}

/// An admitted `request_rows`, and where its terminal goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AskedRows {
    pub id: RowsId,
    pub connection: ConnectionId,
    pub facet_id: u32,
    pub grant_wire_id: u32,
    pub grant: GrantId,
    /// The grant's `node:` target, if it has one.
    pub scope: Option<NodeTarget>,
    pub cookie: u32,
    pub range: RowsRange,
}

/// How an admitted `request_rows` ended.
#[derive(Debug)]
pub(crate) enum RowsEnd {
    Ready(HandedRows),
    Unavailable(RowsFailure),
    /// The grant ended first.
    Denied(Refusal),
}

impl RowsEnd {
    /// The journal's word for it.
    pub fn label(&self) -> &'static str {
        match self {
            RowsEnd::Ready(_) => "ready",
            RowsEnd::Unavailable(RowsFailure::NotOffered) => "not_offered",
            RowsEnd::Unavailable(RowsFailure::TimedOut) => "timed_out",
            RowsEnd::Unavailable(RowsFailure::Busy) => "busy",
            RowsEnd::Unavailable(RowsFailure::Gone) => "gone",
            RowsEnd::Unavailable(RowsFailure::Internal) => "internal",
            RowsEnd::Denied(Refusal::Expired) => "expired",
            RowsEnd::Denied(_) => "revoked",
        }
    }
}

/// One ask the shim has not answered, or whose answer is not read yet.
struct Ask {
    wanted: RowsWanted,
    until: Instant,
    /// Who waits for it. Nobody once the request had its terminal, or its
    /// connection closed; the shim owes the answer all the same.
    asked: Option<AskedRows>,
    answer: Answer,
}

enum Answer {
    Owed,
    Unread(StagedTree),
    BeingRead,
}

/// What one shim was asked for ([module docs](self)).
pub(crate) struct Asks {
    last_serial: u32,
    open: BTreeMap<u32, Ask>,
    reader: Reader<ReadRows>,
    /// The first descriptor number an answer may not be held at.
    fd_ceiling: RawFd,
    /// What ended since the runtime last looked ([`Self::take_ended`]).
    ended: Vec<(AskedRows, RowsEnd)>,
}

/// An answer that ends the shim's connection.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BadAnswer {
    /// It names no ask that is unanswered.
    NotAsked,
    Invalid(InvalidTree),
}

impl From<InvalidTree> for BadAnswer {
    fn from(why: InvalidTree) -> Self {
        BadAnswer::Invalid(why)
    }
}

impl Asks {
    /// None yet, and answers read in place until [`Self::read_on_a_thread`].
    pub fn new() -> Self {
        Self {
            last_serial: 0,
            open: BTreeMap::new(),
            reader: Reader::in_place(),
            fd_ceiling: crate::admission::principal_fd_ceiling(),
            ended: Vec::new(),
        }
    }

    pub fn read_on_a_thread(&mut self, waker: vitrin_ipc::Waker) {
        self.reader.use_thread(waker);
    }

    /// Whether an ask ran out and the app still owes its answer.
    pub fn overdue(&self, now: Instant) -> bool {
        self.open
            .values()
            .any(|ask| matches!(ask.answer, Answer::Owed) && ask.until <= now)
    }

    /// How many of `connection`'s requests wait here.
    pub fn waiting_for(&self, connection: ConnectionId) -> usize {
        let theirs = |ask: &&Ask| ask.asked.as_ref().map(|a| a.connection) == Some(connection);
        self.open.values().filter(theirs).count()
    }

    /// Take `asked` on, of the container `key`: the event to send the shim, or
    /// why it is asked nothing.
    pub fn ask(
        &mut self,
        key: &[u8],
        asked: AskedRows,
        now: Instant,
    ) -> Result<RequestRows, (AskedRows, RowsFailure)> {
        if self.overdue(now) {
            return Err((asked, RowsFailure::TimedOut));
        }
        if self.open.len() >= MAX_PER_VIEW {
            return Err((asked, RowsFailure::Busy));
        }
        let Some(serial) = self.last_serial.checked_add(1) else {
            return Err((asked, RowsFailure::Internal));
        };
        self.last_serial = serial;
        let RowsRange { first, count, .. } = asked.range;
        let ask = Ask {
            wanted: RowsWanted {
                key: key.to_vec(),
                first,
                count,
            },
            until: now + ANSWER_WITHIN,
            asked: Some(asked),
            answer: Answer::Owed,
        };
        self.open.insert(serial, ask);
        Ok(RequestRows {
            serial,
            // As `reveal_node` spells one: a key may hold a NUL.
            source_key: key.iter().map(|b| format!("{b:02x}")).collect(),
            first,
            count,
        })
    }

    fn owed(&mut self, serial: u32) -> Result<&mut Ask, BadAnswer> {
        self.open
            .get_mut(&serial)
            .filter(|ask| matches!(ask.answer, Answer::Owed))
            .ok_or(BadAnswer::NotAsked)
    }

    /// The shim says its app does not hand these rows over.
    pub fn declined(&mut self, serial: u32) -> Result<(), BadAnswer> {
        self.owed(serial)?;
        self.end(serial, RowsEnd::Unavailable(RowsFailure::NotOffered));
        Ok(())
    }

    /// The shim answered with `payload`, whose envelope is checked once it is
    /// known to be an answer. The rest is read in its turn, and not at all when
    /// nobody waits for it any more.
    pub fn answered(
        &mut self,
        serial: u32,
        payload: impl FnOnce() -> Result<StagedTree, InvalidTree>,
    ) -> Result<(), BadAnswer> {
        self.owed(serial)?;
        let payload = payload()?;
        if payload.raw_fd() >= self.fd_ceiling {
            self.end(serial, RowsEnd::Unavailable(RowsFailure::Internal));
            return Ok(());
        }
        self.owed(serial)?.answer = Answer::Unread(payload);
        self.read_next();
        Ok(self.finish_reading()?)
    }

    /// The ask whose answer the reader has in hand.
    fn being_read(&self) -> Option<u32> {
        let mut open = self.open.iter();
        open.find(|(_, ask)| matches!(ask.answer, Answer::BeingRead))
            .map(|(&serial, _)| serial)
    }

    /// Hand the reader the next answer, unless it has one in hand.
    fn read_next(&mut self) {
        // One nobody waits for is not read. It was the answer that was owed.
        self.open
            .retain(|_, ask| ask.asked.is_some() || !matches!(ask.answer, Answer::Unread(_)));
        if self.being_read().is_some() {
            return;
        }
        for ask in self.open.values_mut() {
            if !matches!(ask.answer, Answer::Unread(_)) {
                continue;
            }
            if let Answer::Unread(payload) = std::mem::replace(&mut ask.answer, Answer::BeingRead) {
                self.reader.start(ReadRows {
                    payload,
                    wanted: ask.wanted.clone(),
                });
            }
            return;
        }
    }

    /// End the asks whose answers are read. An answer that is not what a
    /// `push_rows` may hold is the shim's violation, whether or not anybody
    /// still waits for it.
    pub fn finish_reading(&mut self) -> Result<(), InvalidTree> {
        // Asked only while it has one, because a reader whose thread is gone
        // has an outcome every time.
        while let Some(serial) = self.being_read() {
            let Some(outcome) = self.reader.finished() else {
                break;
            };
            let end = match outcome? {
                Ok(rows) if rows.fd.as_raw_fd() >= self.fd_ceiling => {
                    RowsEnd::Unavailable(RowsFailure::Internal)
                }
                Ok(rows) => RowsEnd::Ready(rows),
                Err(err) => {
                    tracing::warn!(%err, "an app's rows could not be copied out");
                    RowsEnd::Unavailable(RowsFailure::Internal)
                }
            };
            self.end(serial, end);
            self.read_next();
        }
        Ok(())
    }

    /// The shim owes nothing for `serial` any more.
    fn end(&mut self, serial: u32, end: RowsEnd) {
        if let Some(asked) = self.open.remove(&serial).and_then(|ask| ask.asked) {
            self.ended.push((asked, end));
        }
    }

    /// End the requests that `denied` says the grant of has ended, and those
    /// nobody should wait for any longer. The shim still owes the answers.
    pub fn sweep(&mut self, now: Instant, denied: impl Fn(GrantId) -> Option<Refusal>) {
        for ask in self.open.values_mut() {
            let end = match ask.asked.as_ref().map(|asked| denied(asked.grant)) {
                Some(Some(code)) => RowsEnd::Denied(code),
                Some(None) if ask.until <= now => RowsEnd::Unavailable(RowsFailure::TimedOut),
                _ => continue,
            };
            if let Some(asked) = ask.asked.take() {
                self.ended.push((asked, end));
            }
        }
    }

    /// `connection` closed: nobody waits for what it asked for, nor for an end
    /// it was not told of yet.
    pub fn forget_connection(&mut self, connection: ConnectionId) -> Vec<AskedRows> {
        let ended = self
            .ended
            .extract_if(.., |(asked, _)| asked.connection == connection)
            .map(|(asked, _)| asked);
        let asked = self.open.values_mut().map(|ask| &mut ask.asked);
        ended
            .chain(asked.filter_map(|asked| asked.take_if(|asked| asked.connection == connection)))
            .collect()
    }

    /// The requests that ended and are owed their terminals.
    pub fn take_ended(&mut self) -> Vec<(AskedRows, RowsEnd)> {
        std::mem::take(&mut self.ended)
    }

    /// The shim is gone, and with it the view: what is owed ends as `gone`.
    pub fn abandon(mut self) -> Vec<(AskedRows, RowsEnd)> {
        for (_, ask) in std::mem::take(&mut self.open) {
            if let Some(asked) = ask.asked {
                let end = RowsEnd::Unavailable(RowsFailure::Gone);
                self.ended.push((asked, end));
            }
        }
        self.ended
    }
}

#[cfg(test)]
mod tests {
    use vitrin_mock_shim::{rows_tree, sealed_memfd_with_bytes};
    use vitrin_protocol::tree::Tree;

    use super::*;

    /// A `request_rows` of connection `from` for rows 5 to 7, under grant 1.
    fn asked(from: u64, id: u64) -> AskedRows {
        AskedRows {
            id: RowsId(id),
            connection: ConnectionId::from_u64_for_test(from),
            facet_id: 6,
            grant_wire_id: 4,
            grant: GrantId::from_u64_for_test(1),
            scope: None,
            cookie: id as u32,
            range: RowsRange {
                node: 1,
                first: 5,
                count: 3,
            },
        }
    }

    fn payload(tree: &Tree) -> Result<StagedTree, InvalidTree> {
        let bytes = tree.encode();
        let fd = sealed_memfd_with_bytes(&bytes).unwrap();
        StagedTree::of(fd.into(), bytes.len() as u32)
    }

    /// What ended since the last look: the request's number, and how.
    fn ended(asks: &mut Asks) -> Vec<(u64, &'static str)> {
        let ended = asks.take_ended();
        ended.iter().map(|(a, end)| (a.id.0, end.label())).collect()
    }

    fn stands(_: GrantId) -> Option<Refusal> {
        None
    }

    /// Answers pair by serial, so an app may answer in any order, and one ask
    /// is answered once.
    #[test]
    fn each_answer_goes_to_the_request_it_names_and_only_once() {
        let mut asks = Asks::new();
        let now = Instant::now();
        let event = asks.ask(b"li\0st", asked(1, 10), now).unwrap();
        assert_eq!(
            event,
            RequestRows {
                serial: 1,
                source_key: "6c69007374".into(),
                first: 5,
                count: 3
            }
        );
        assert_eq!(asks.ask(b"list", asked(2, 20), now).unwrap().serial, 2);
        assert_eq!(asks.ask(b"list", asked(1, 11), now).unwrap().serial, 3);
        let one = ConnectionId::from_u64_for_test(1);
        assert_eq!(asks.waiting_for(one), 2);

        asks.declined(3).unwrap();
        asks.answered(2, || payload(&rows_tree("list", 5, 3)))
            .unwrap();
        assert_eq!(ended(&mut asks), [(11, "not_offered"), (20, "ready")]);
        assert_eq!(asks.waiting_for(one), 1);
        for serial in [0, 2, 3, 4] {
            assert_eq!(asks.declined(serial), Err(BadAnswer::NotAsked));
            let unread = || panic!("an answer to nothing is refused unread");
            assert_eq!(asks.answered(serial, unread), Err(BadAnswer::NotAsked));
        }
        assert_eq!(ended(&mut asks), []);
    }

    /// What the app hands over is held to what was asked of it, for this ask
    /// and not another.
    #[test]
    fn an_answer_that_is_not_the_rows_asked_for_is_the_shims_fault() {
        let mut asks = Asks::new();
        asks.ask(b"list", asked(1, 10), Instant::now()).unwrap();
        assert_eq!(
            asks.answered(1, || payload(&rows_tree("list", 6, 3))),
            Err(BadAnswer::Invalid(InvalidTree::NotTheRows("position")))
        );
        // The connection ends for it, and the request with it.
        let abandoned = asks.abandon();
        let labels: Vec<_> = abandoned.iter().map(|(_, end)| end.label()).collect();
        assert_eq!(labels, ["gone"]);
    }

    /// **An app that does not answer** is told of once and asked nothing more
    /// until it has: everything else asked of it ends at once.
    #[test]
    fn an_ask_that_ran_out_ends_and_holds_back_the_next_until_it_is_answered() {
        let mut asks = Asks::new();
        let now = Instant::now();
        asks.ask(b"list", asked(1, 10), now).unwrap();
        let soon = now + Duration::from_secs(1);
        asks.ask(b"list", asked(1, 11), soon).unwrap();
        asks.sweep(now + ANSWER_WITHIN - Duration::from_millis(1), stands);
        assert_eq!(ended(&mut asks), []);

        let late = now + ANSWER_WITHIN;
        asks.sweep(late, stands);
        assert_eq!(ended(&mut asks), [(10, "timed_out")]);
        asks.sweep(late, stands);
        assert_eq!(ended(&mut asks), [], "one terminal");
        let (_, why) = asks.ask(b"list", asked(2, 20), late).unwrap_err();
        assert_eq!(why, RowsFailure::TimedOut);

        // Its answer, whatever is in it, is nobody's by now.
        asks.answered(1, || payload(&Tree::empty())).unwrap();
        assert_eq!(ended(&mut asks), []);
        asks.ask(b"list", asked(2, 20), late).unwrap();
        // The other one ran out later, and holds back in its turn.
        let (_, why) = asks
            .ask(b"list", asked(2, 21), soon + ANSWER_WITHIN)
            .unwrap_err();
        assert_eq!(why, RowsFailure::TimedOut);
    }

    /// The table is bounded whoever asks, and an answer makes room.
    #[test]
    fn a_shim_is_asked_for_so_many_at_a_time() {
        let mut asks = Asks::new();
        let now = Instant::now();
        for id in 0..MAX_PER_VIEW as u64 {
            asks.ask(b"list", asked(id, id), now).unwrap();
        }
        let (_, why) = asks.ask(b"list", asked(99, 99), now).unwrap_err();
        assert_eq!(why, RowsFailure::Busy);
        asks.declined(7).unwrap();
        asks.ask(b"list", asked(99, 99), now).unwrap();
    }

    /// A request ends with its grant or its connection, at once, and the shim
    /// still owes the answer: it is not refused for giving it.
    #[test]
    fn a_request_ends_with_its_grant_and_with_its_connection() {
        let mut asks = Asks::new();
        let now = Instant::now();
        let mut other = asked(1, 10);
        other.grant = GrantId::from_u64_for_test(2);
        asks.ask(b"list", other, now).unwrap();
        asks.ask(b"list", asked(1, 11), now).unwrap();
        asks.ask(b"list", asked(2, 20), now).unwrap();

        let two = GrantId::from_u64_for_test(2);
        asks.sweep(now, |grant| (grant == two).then_some(Refusal::Revoked));
        assert_eq!(ended(&mut asks), [(10, "revoked")]);
        let gone = asks.forget_connection(ConnectionId::from_u64_for_test(1));
        assert_eq!(gone.len(), 1);
        assert_eq!(ended(&mut asks), [], "nobody to tell");

        let rows = || payload(&rows_tree("list", 5, 3));
        for serial in 1..=3 {
            asks.answered(serial, rows).unwrap();
        }
        assert_eq!(ended(&mut asks), [(20, "ready")]);
    }

    /// A connection may close in the turn its answer came, before it was told.
    #[test]
    fn a_connection_that_closes_before_it_is_told_is_not_told() {
        let mut asks = Asks::new();
        let now = Instant::now();
        asks.ask(b"list", asked(1, 10), now).unwrap();
        asks.ask(b"list", asked(1, 11), now).unwrap();
        asks.ask(b"list", asked(2, 20), now).unwrap();
        asks.declined(1).unwrap();
        asks.declined(3).unwrap();
        let gone = asks.forget_connection(ConnectionId::from_u64_for_test(1));
        assert_eq!(gone.iter().map(|a| a.id.0).collect::<Vec<_>>(), [10, 11]);
        assert_eq!(ended(&mut asks), [(20, "not_offered")]);
    }

    /// Rows are held in the principals' share of the descriptor table, or not
    /// at all. The shim did nothing wrong, and is asked again.
    #[test]
    fn an_answer_there_is_no_descriptor_for_is_not_kept() {
        let mut asks = Asks::new();
        let now = Instant::now();
        asks.fd_ceiling = 3;
        asks.ask(b"list", asked(1, 10), now).unwrap();
        asks.answered(1, || payload(&rows_tree("list", 5, 3)))
            .unwrap();
        assert_eq!(ended(&mut asks), [(10, "internal")]);
        asks.fd_ceiling = RawFd::MAX;
        asks.ask(b"list", asked(1, 11), now).unwrap();
        asks.answered(2, || payload(&rows_tree("list", 5, 3)))
            .unwrap();
        assert_eq!(ended(&mut asks), [(11, "ready")]);
    }

    /// Answers are read one at a time, off the loop.
    #[test]
    fn answers_are_read_on_the_thread_in_their_turn() {
        let (ours, _theirs) = vitrin_ipc::Connection::pair().unwrap();
        let (_source, outbox) = vitrin_ipc::ConnectionSource::with_outbox(ours).unwrap();
        let mut asks = Asks::new();
        asks.read_on_a_thread(outbox.waker());
        let now = Instant::now();
        for id in 0..3 {
            asks.ask(b"list", asked(1, id), now).unwrap();
        }
        for serial in 1..=3 {
            asks.answered(serial, || payload(&rows_tree("list", 5, 3)))
                .unwrap();
        }
        let mut done = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while done.len() < 3 {
            assert!(Instant::now() < deadline, "read {done:?}");
            asks.finish_reading().unwrap();
            done.extend(ended(&mut asks));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(done, [(0, "ready"), (1, "ready"), (2, "ready")]);
    }
}
