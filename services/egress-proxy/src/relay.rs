// SPDX-License-Identifier: MPL-2.0
//! Copy bytes between two connected sockets until both directions are done.
//!
//! One thread per connection and no state beyond two buffers. The bytes are
//! never looked at.
//!
//! Ending it from outside is `shutdown(2)` on both sockets, from any thread:
//! each then reads as closed, which is the way out of the loop below.

use std::os::fd::{AsFd, BorrowedFd};

use rustix::event::{poll, PollFd, PollFlags};
use rustix::io::Errno;
use rustix::net::{recv, send, shutdown, RecvFlags, SendFlags, Shutdown};

const BUFFER: usize = 16 * 1024;

/// One direction: read from one socket, waiting to be written to the other.
struct Pipe {
    buffer: Vec<u8>,
    start: usize,
    end: usize,
    /// The reading side has ended.
    ended: bool,
    /// ... and the writing side has been told.
    told: bool,
}

impl Pipe {
    fn new(early: &[u8]) -> Pipe {
        let mut buffer = early.to_vec();
        buffer.resize(BUFFER.max(early.len()), 0);
        Pipe {
            buffer,
            start: 0,
            end: early.len(),
            ended: false,
            told: false,
        }
    }

    fn holds(&self) -> bool {
        self.start < self.end
    }

    fn wants_read(&self) -> bool {
        !self.ended && !self.holds()
    }

    fn fill(&mut self, from: BorrowedFd<'_>) -> Result<(), Errno> {
        match recv(from, &mut self.buffer[..], RecvFlags::DONTWAIT) {
            Ok((_, 0)) => self.ended = true,
            Ok((_, n)) => (self.start, self.end) = (0, n),
            Err(Errno::AGAIN | Errno::INTR) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Write what is held, and once the reading side has ended and nothing is
    /// held, end the writing side too.
    ///
    /// A socket that takes no more ends this direction and not the other: a
    /// program that sent its last bytes and closed is still owed their
    /// delivery.
    fn drain(&mut self, to: BorrowedFd<'_>) {
        if self.holds() {
            let flags = SendFlags::DONTWAIT | SendFlags::NOSIGNAL;
            match send(to, &self.buffer[self.start..self.end], flags) {
                Ok(n) => self.start += n,
                Err(Errno::AGAIN | Errno::INTR) => {}
                Err(_) => {
                    self.start = self.end;
                    self.ended = true;
                }
            }
        }
        if self.ended && !self.holds() && !self.told {
            self.told = true;
            // Fails only if the socket is closed already, which is the state
            // asked for.
            let _ = shutdown(to, Shutdown::Write);
        }
    }
}

/// Relay between `near` and `far` until both have finished or either has
/// failed, then close both directions of both. `early` is what `near` had
/// already sent for `far`.
pub fn relay(near: impl AsFd, far: impl AsFd, early: &[u8]) {
    let (near, far) = (near.as_fd(), far.as_fd());
    // A failed read ends the connection as a whole: what was lost cannot be
    // told apart from what was never sent.
    let _ = run(near, far, early);
    let _ = shutdown(near, Shutdown::Both);
    let _ = shutdown(far, Shutdown::Both);
}

fn run(near: BorrowedFd<'_>, far: BorrowedFd<'_>, early: &[u8]) -> Result<(), Errno> {
    let mut out = Pipe::new(early);
    let mut back = Pipe::new(&[]);
    // A socket that has hung up reports it on every poll, asked or not. Once
    // nothing more can come of it, it is left out so the loop can wait.
    let (mut near_gone, mut far_gone) = (false, false);
    out.drain(far);
    while !(out.told && back.told) {
        let near_wants = interest(&out, &back);
        let far_wants = interest(&back, &out);
        let mut fds = Vec::with_capacity(2);
        if !near_gone || !near_wants.is_empty() {
            fds.push(PollFd::from_borrowed_fd(near, near_wants));
        }
        let near_polled = !fds.is_empty();
        if !far_gone || !far_wants.is_empty() {
            fds.push(PollFd::from_borrowed_fd(far, far_wants));
        }
        match poll(&mut fds, None) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(e) => return Err(e),
        }
        let mut seen = fds.iter().map(PollFd::revents);
        let empty = PollFlags::empty();
        let near_seen = if near_polled { seen.next() } else { None }.unwrap_or(empty);
        let far_seen = seen.next().unwrap_or(empty);

        const GONE: PollFlags = PollFlags::HUP.union(PollFlags::ERR);
        if near_seen.intersects(PollFlags::IN | GONE) && out.wants_read() {
            out.fill(near)?;
        }
        if far_seen.intersects(PollFlags::IN | GONE) && back.wants_read() {
            back.fill(far)?;
        }
        out.drain(far);
        back.drain(near);
        near_gone |= near_seen.intersects(GONE);
        far_gone |= far_seen.intersects(GONE);
        // One end hung up both ways and everything it sent has been passed
        // on. What the other end still says has nowhere to go.
        if (near_gone && out.told) || (far_gone && back.told) {
            return Ok(());
        }
    }
    Ok(())
}

/// What to wait for on a socket that `reads` is filled from and `writes` is
/// drained to.
fn interest(reads: &Pipe, writes: &Pipe) -> PollFlags {
    let mut flags = PollFlags::empty();
    if reads.wants_read() {
        flags |= PollFlags::IN;
    }
    if writes.holds() {
        flags |= PollFlags::OUT;
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Shutdown as Half, TcpListener, TcpStream};
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    const SOON: Duration = Duration::from_secs(10);

    fn tcp_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (b, _) = listener.accept().unwrap();
        for end in [&a, &b] {
            end.set_read_timeout(Some(SOON)).unwrap();
        }
        (a, b)
    }

    /// A relay between an `AF_UNIX` pair and a TCP pair, which is what a
    /// principal's connection is. Returns the two outer ends, handles that
    /// cut it, and a channel that says when it has ended.
    struct Rig {
        near: UnixStream,
        far: TcpStream,
        cut: (UnixStream, TcpStream),
        ended: mpsc::Receiver<()>,
    }

    fn rig(early: &'static [u8]) -> Rig {
        let (near, inner_near) = UnixStream::pair().unwrap();
        near.set_read_timeout(Some(SOON)).unwrap();
        let (far, inner_far) = tcp_pair();
        let cut = (
            inner_near.try_clone().unwrap(),
            inner_far.try_clone().unwrap(),
        );
        let (tell, ended) = mpsc::channel();
        thread::spawn(move || {
            relay(&inner_near, &inner_far, early);
            let _ = tell.send(());
        });
        Rig {
            near,
            far,
            cut,
            ended,
        }
    }

    #[test]
    fn early_bytes_arrive_first() {
        let mut rig = rig(b"early ");
        rig.near.write_all(b"late").unwrap();
        rig.near.shutdown(Half::Write).unwrap();
        let mut got = String::new();
        rig.far.read_to_string(&mut got).unwrap();
        assert_eq!(got, "early late");
    }

    #[test]
    fn a_half_closed_connection_still_answers() {
        let mut rig = rig(b"");
        rig.near.write_all(b"request").unwrap();
        rig.near.shutdown(Half::Write).unwrap();
        let mut got = Vec::new();
        rig.far.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"request");
        rig.far.write_all(b"answer").unwrap();
        drop(rig.far);
        got.clear();
        rig.near.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"answer");
        rig.ended.recv_timeout(SOON).unwrap();
    }

    #[test]
    fn more_than_both_buffers_crosses_whole_both_ways() {
        let rig = rig(b"");
        let sent: Vec<u8> = (0..4_000_000u32).map(|i| (i % 251) as u8).collect();
        thread::scope(|scope| {
            scope.spawn(|| {
                (&rig.near).write_all(&sent).unwrap();
                rig.near.shutdown(Half::Write).unwrap();
            });
            scope.spawn(|| {
                (&rig.far).write_all(&sent).unwrap();
                rig.far.shutdown(Half::Write).unwrap();
            });
            let near_got = scope.spawn(|| {
                let mut got = Vec::new();
                (&rig.near).read_to_end(&mut got).unwrap();
                got
            });
            let mut far_got = Vec::new();
            (&rig.far).read_to_end(&mut far_got).unwrap();
            assert!(far_got == sent);
            assert!(near_got.join().unwrap() == sent);
        });
        rig.ended.recv_timeout(SOON).unwrap();
    }

    #[test]
    fn last_bytes_sent_before_a_close_are_delivered() {
        // The far end keeps talking to a program that has already left.
        let mut rig = rig(b"");
        let sent = vec![7; 1_000_000];
        rig.far.write_all(b"ignored").unwrap();
        let writer = {
            let (mut near, sent) = (rig.near, sent.clone());
            thread::spawn(move || near.write_all(&sent).unwrap())
        };
        let mut got = Vec::new();
        rig.far.read_to_end(&mut got).unwrap();
        writer.join().unwrap();
        assert!(got == sent);
        rig.ended.recv_timeout(SOON).unwrap();
    }

    #[test]
    fn a_program_that_closes_ends_the_far_side_even_if_it_is_silent() {
        let rig = rig(b"");
        drop(rig.near);
        rig.ended.recv_timeout(SOON).unwrap();
        let mut got = Vec::new();
        (&rig.far).read_to_end(&mut got).unwrap();
        assert!(got.is_empty());
    }

    #[test]
    fn a_cut_ends_both_sides_with_the_far_end_still_sending() {
        let mut rig = rig(b"");
        rig.far.write_all(b"drip").unwrap();
        let mut first = [0; 4];
        rig.near.read_exact(&mut first).unwrap();
        rig.cut.0.shutdown(Half::Both).unwrap();
        rig.cut.1.shutdown(Half::Both).unwrap();
        rig.ended.recv_timeout(SOON).unwrap();
        let mut rest = Vec::new();
        rig.near.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());
        assert_eq!(rig.far.read(&mut first).unwrap_or(0), 0);
    }
}
