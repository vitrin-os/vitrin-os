// SPDX-License-Identifier: MPL-2.0
//! Reach one far end. The only place this process opens an outbound
//! connection or resolves a name.

use std::io::{self, ErrorKind};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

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

/// Connect to `host`, trying each address it resolves to in turn, for at most
/// `timeout` in all, and touching no address once it is not `wanted`.
///
/// Looking a name up counts toward `timeout` and cannot be cut short: the C
/// library's own limits end it.
///
/// The name is resolved again for every connection, on the host. Nothing pins
/// it to the addresses it had when the grant was approved (P2.7.4).
pub fn dial(
    host: &str,
    port: u16,
    timeout: Duration,
    wanted: impl Fn() -> bool,
) -> Result<TcpStream, DialError> {
    let deadline = Instant::now() + timeout;
    let addresses = match (host, port).to_socket_addrs() {
        Ok(addresses) => addresses,
        Err(e) if is_local(&e) => return Err(DialError::Here(e)),
        Err(_) if Instant::now() >= deadline => return Err(DialError::Far(Failure::TimedOut)),
        Err(_) => return Err(DialError::Far(Failure::ResolutionFailed)),
    };
    let mut last = Failure::ResolutionFailed;
    for address in addresses {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(DialError::Far(Failure::TimedOut));
        }
        if !wanted() {
            return Err(DialError::Unwanted);
        }
        match TcpStream::connect_timeout(&address, left) {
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

    #[test]
    fn a_listening_port_is_reached_by_address_and_by_name() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(dial("127.0.0.1", port, SOON, || true).is_ok());
        assert!(dial("localhost", port, SOON, || true).is_ok());
    }

    #[test]
    fn a_connection_nobody_wants_any_more_is_not_made() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(matches!(
            dial("127.0.0.1", port, SOON, || false),
            Err(DialError::Unwanted)
        ));
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }

    #[test]
    fn a_lookup_that_fails_after_the_deadline_timed_out() {
        assert!(matches!(
            dial("host.invalid", 80, Duration::ZERO, || true),
            Err(DialError::Far(Failure::TimedOut))
        ));
    }

    #[test]
    fn a_closed_port_is_refused() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        assert!(matches!(
            dial("127.0.0.1", port, SOON, || true),
            Err(DialError::Far(Failure::Refused))
        ));
    }

    #[test]
    fn a_name_reserved_never_to_resolve_fails_to_resolve() {
        // RFC 6761 section 6.4.
        assert!(matches!(
            dial("host.invalid", 80, SOON, || true),
            Err(DialError::Far(Failure::ResolutionFailed))
        ));
    }
}
