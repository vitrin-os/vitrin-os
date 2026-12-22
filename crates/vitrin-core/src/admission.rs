// SPDX-License-Identifier: MPL-2.0
//! How many principal connections the core holds, and how much of its
//! descriptor table they may use (GHSA-xc7x-6cpc-v8rx).
//!
//! Anyone who can reach the core socket can open connections to it, before
//! presenting any credential. Each costs descriptors, and the table they come
//! out of is the one every realm's next buffer has to fit in. Two bounds, for
//! two different jobs:
//!
//! - **A count** ([`MAX_UNAUTHENTICATED`], [`MAX_PRINCIPAL_CONNECTIONS`]). When
//!   it is reached the *oldest* connection that has not authenticated makes
//!   room. Turning the newcomer away instead would let a handful of silent
//!   connections keep every honest agent out for as long as they are renewed;
//!   an honest agent sends its `hello` at once and is not the oldest for long.
//! - **A share of the table** ([`principal_fd_ceiling`]). A count is an
//!   estimate of descriptors; this is the descriptors. The kernel hands out
//!   the lowest free number, so if no number from the ceiling up ever goes to
//!   a principal, that many stay free for realms whatever filled the rest.

use std::os::fd::RawFd;
use std::time::{Duration, Instant};

use rustix::process::{getrlimit, Resource};

/// Connections that have not completed a handshake. An honest one is in this
/// state for a round trip, so this is a burst of agents all starting at once.
/// Twice what one dispatch accepts, so each has had at least one turn of the
/// loop to deliver its `hello` before it can be the one that makes room.
pub(crate) const MAX_UNAUTHENTICATED: usize = 32;
const _: () = assert!(MAX_UNAUTHENTICATED >= 2 * vitrin_ipc::MAX_ACCEPTS_PER_DISPATCH);

/// Principal connections in total. Two descriptors each, so at a soft limit of
/// 1024 [`principal_fd_ceiling`] is reached first, at about a hundred.
pub(crate) const MAX_PRINCIPAL_CONNECTIONS: usize = 128;

/// Descriptors kept from principals: the most
/// [`MAX_REALMS`](crate::realm::MAX_REALMS) realms can use, the most one
/// `recvmsg` from a shim can install before the core judges it (253), and 64
/// for the core itself, its display backend included.
const RESERVED_FDS: u64 =
    (crate::realm::MAX_REALMS * crate::realm::MAX_FDS_PER_REALM) as u64 + 253 + 64;

/// The first descriptor number principals may not use, from this process's
/// own soft limit.
pub(crate) fn principal_fd_ceiling() -> RawFd {
    ceiling_for(getrlimit(Resource::Nofile).current)
}

/// Under a limit too small for the whole reserve, principals keep a quarter
/// of the table: a core nobody can connect to is no use either. The usual
/// 1024 is such a limit. The three quarters left still hold every realm at
/// its worst and the core, short only of a whole 253 on top of that.
fn ceiling_for(soft_limit: Option<u64>) -> RawFd {
    let Some(soft) = soft_limit else {
        return RawFd::MAX;
    };
    let ceiling = soft.saturating_sub(RESERVED_FDS).max(soft / 4);
    RawFd::try_from(ceiling).unwrap_or(RawFd::MAX)
}

/// Lets a log line through once per interval and counts what it held back, so
/// that a peer cannot turn being refused into a full disk.
#[derive(Default)]
pub(crate) struct LogThrottle {
    last: Option<Instant>,
    held_back: u64,
}

impl LogThrottle {
    const INTERVAL: Duration = Duration::from_secs(1);

    /// `Some(n)` when the line should be written, `n` being how many were not
    /// since the last one that was.
    pub fn admit(&mut self, now: Instant) -> Option<u64> {
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < Self::INTERVAL)
        {
            self.held_back += 1;
            return None;
        }
        self.last = Some(now);
        Some(std::mem::take(&mut self.held_back))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usual_limit_holds_every_realm_and_a_burst_of_agents() {
        let ceiling = ceiling_for(Some(1024)) as u64;
        assert_eq!(ceiling, 256);
        assert!(1024 - ceiling >= RESERVED_FDS - 253);
        // Next to the 59 that 16 honest realms and the core were measured at.
        assert!(ceiling - 59 >= 2 * 2 * MAX_UNAUTHENTICATED as u64);
    }

    #[test]
    fn a_large_limit_keeps_the_whole_reserve_and_a_full_house() {
        let ceiling = ceiling_for(Some(4096)) as u64;
        assert_eq!(4096 - ceiling, RESERVED_FDS);
        assert!(ceiling >= 2 * MAX_PRINCIPAL_CONNECTIONS as u64);
    }

    #[test]
    fn a_small_limit_leaves_principals_a_quarter() {
        assert_eq!(ceiling_for(Some(256)), 64);
    }

    #[test]
    fn no_limit_is_no_ceiling() {
        assert_eq!(ceiling_for(None), RawFd::MAX);
        assert_eq!(ceiling_for(Some(u64::MAX)), RawFd::MAX);
    }

    #[test]
    fn a_throttled_line_comes_back_with_the_count_it_missed() {
        let mut throttle = LogThrottle::default();
        let start = Instant::now();
        assert_eq!(throttle.admit(start), Some(0));
        assert_eq!(throttle.admit(start), None);
        assert_eq!(throttle.admit(start), None);
        assert_eq!(throttle.admit(start + LogThrottle::INTERVAL), Some(2));
        assert_eq!(throttle.admit(start + LogThrottle::INTERVAL), None);
    }
}
