// SPDX-License-Identifier: MPL-2.0
//! Resolve a name, and reach a far end. The only place this process does
//! either, and they never happen together: what is connected to is addresses
//! the core has named, never what a name leads to at that moment.

use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use vitrin_egress_proxy::MAX_ADDRESSES;
use vitrin_protocol::generated::vitrin_egress::Failure;

/// Why there is no connection.
#[derive(Debug)]
pub enum DialError {
    /// Something at or beyond the far end.
    Far(Failure),
    /// This process: no descriptors, no memory.
    Here(io::Error),
    /// The caller stopped wanting it.
    Unwanted,
}

/// The addresses `host` leads to now, by this machine's own resolver: at least
/// one, each once, the resolver's order kept and what is past
/// [`MAX_ADDRESSES`] left out.
///
/// It cannot be cut short: the C library's own limits end it. One that fails
/// after `patience` is `timed_out`.
pub fn lookup(host: &str, patience: Duration) -> Result<Vec<IpAddr>, DialError> {
    let started = Instant::now();
    match (host, 0).to_socket_addrs() {
        Ok(found) => match distinct(found) {
            none if none.is_empty() => Err(DialError::Far(Failure::ResolutionFailed)),
            addresses => Ok(addresses),
        },
        Err(e) if is_local(&e) => Err(DialError::Here(e)),
        Err(_) if started.elapsed() >= patience => Err(DialError::Far(Failure::TimedOut)),
        Err(_) => Err(DialError::Far(Failure::ResolutionFailed)),
    }
}

/// An IPv6 address that means something only with an interface beside it is
/// left out: the interface is not part of what a grant can name.
fn distinct(found: impl Iterator<Item = SocketAddr>) -> Vec<IpAddr> {
    let mut addresses = Vec::new();
    for address in found {
        let scoped = matches!(address, SocketAddr::V6(v6) if v6.scope_id() != 0);
        let ip = address.ip().to_canonical();
        if !scoped && !addresses.contains(&ip) && addresses.len() < MAX_ADDRESSES {
            addresses.push(ip);
        }
    }
    addresses
}

/// Connect to one of `addresses`, trying each in turn, for at most `timeout` in
/// all, and touching none once it is not `wanted`.
pub fn dial(
    addresses: &[IpAddr],
    port: u16,
    timeout: Duration,
    wanted: impl Fn() -> bool,
) -> Result<TcpStream, DialError> {
    let deadline = Instant::now() + timeout;
    let mut last = Failure::Unreachable;
    for address in addresses {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(DialError::Far(Failure::TimedOut));
        }
        if !wanted() {
            return Err(DialError::Unwanted);
        }
        match TcpStream::connect_timeout(&SocketAddr::new(*address, port), left) {
            Ok(stream) => return Ok(stream),
            Err(e) if is_local(&e) => return Err(DialError::Here(e)),
            Err(e) => last = failure_of(&e),
        }
    }
    Err(DialError::Far(last))
}

/// The IDL's four outcomes, and the closest of them for anything else.
fn failure_of(e: &io::Error) -> Failure {
    match e.kind() {
        ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset => Failure::Refused,
        ErrorKind::TimedOut => Failure::TimedOut,
        _ => Failure::Unreachable,
    }
}

fn is_local(e: &io::Error) -> bool {
    use rustix::io::Errno;
    e.kind() == ErrorKind::OutOfMemory
        || [Errno::MFILE, Errno::NFILE, Errno::NOBUFS, Errno::NOMEM]
            .into_iter()
            .any(|errno| e.raw_os_error() == Some(errno.raw_os_error()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const SOON: Duration = Duration::from_secs(5);

    const HERE: [IpAddr; 1] = [IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)];

    #[test]
    fn a_listening_port_is_reached() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(dial(&HERE, port, SOON, || true).is_ok());
    }

    #[test]
    fn a_later_address_is_tried_when_an_earlier_one_refuses() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let both = ["127.0.0.2".parse().unwrap(), HERE[0]];
        let stream = dial(&both, port, SOON, || true).unwrap();
        assert_eq!(stream.peer_addr().unwrap().ip(), HERE[0]);
    }

    #[test]
    fn a_connection_nobody_wants_any_more_is_not_made() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(matches!(
            dial(&HERE, port, SOON, || false),
            Err(DialError::Unwanted)
        ));
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }

    #[test]
    fn a_closed_port_is_refused() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        assert!(matches!(
            dial(&HERE, port, SOON, || true),
            Err(DialError::Far(Failure::Refused))
        ));
    }

    #[test]
    fn a_name_leads_to_its_addresses() {
        assert!(lookup("localhost", SOON).unwrap().contains(&HERE[0]));
    }

    #[test]
    fn a_name_reserved_never_to_resolve_fails_to_resolve() {
        // RFC 6761 section 6.4.
        assert!(matches!(
            lookup("host.invalid", SOON),
            Err(DialError::Far(Failure::ResolutionFailed))
        ));
    }

    #[test]
    fn a_lookup_that_fails_after_its_patience_timed_out() {
        assert!(matches!(
            lookup("host.invalid", Duration::ZERO),
            Err(DialError::Far(Failure::TimedOut))
        ));
    }

    #[test]
    fn an_answer_is_each_address_once_in_order_and_no_more_than_the_bound() {
        let v6 = |ip: &str, scope| {
            SocketAddr::V6(std::net::SocketAddrV6::new(
                ip.parse().unwrap(),
                0,
                0,
                scope,
            ))
        };
        let v4 = |last: u8| SocketAddr::from(([192, 0, 2, last], 0));
        let found = [
            v4(2),
            v6("fe80::1", 3),
            v4(1),
            v6("::ffff:192.0.2.2", 0),
            v6("2001:db8::1", 0),
        ];
        assert_eq!(
            distinct(found.into_iter()),
            ["192.0.2.2", "192.0.2.1", "2001:db8::1"].map(|ip| ip.parse::<IpAddr>().unwrap())
        );
        assert_eq!(distinct((0..=255).map(v4)).len(), MAX_ADDRESSES);
    }
}
