// SPDX-License-Identifier: MPL-2.0
//! What `vitrind` and `vitrin-egress-proxy` say to each other (P2.7.3 and
//! P2.7.4, issues #197 and #198).
//!
//! The proxy is a process of its own, started beside `vitrind` and never by
//! it. It makes every outbound connection a grant designates, and it decides
//! nothing: for each connection an app in a realm asks for, it sends the core
//! an [`ToCore::Ask`] and does what the answer says. It holds no grant, so
//! there is nothing in it to revoke.
//!
//! # Names
//!
//! The proxy is the only party that resolves one, and only when the core asks
//! ([`ToProxy::Lookup`]): once for a petition, so that the addresses are on the
//! consent card and in the grant row, and once for each connection a grant
//! already names, so that the core can compare the answer with that row. What
//! the proxy is then told to connect to is always addresses. It keeps none of
//! them, so a restarted proxy has nothing to forget.
//!
//! This library is the vocabulary of that link and nothing else, because the
//! trusted core links it. The code that parses what an app or a far end wrote
//! is in the binary half, which the core does not link.
//!
//! # The link
//!
//! One `AF_UNIX` stream, framed by `vitrin-ipc` like every other connection
//! the core holds: an 8-byte header, at most one descriptor per frame. The
//! proxy listens and the core connects, so either can be restarted alone. The
//! core speaks first; both sides send [`VERSION`] and close on any other.
//!
//! The frames are private to this pair and are **not** part of the Vitrin
//! wire protocol. No client speaks them, and [`VERSION`] is the only
//! compatibility they promise.
//!
//! # Order is what makes teardown safe
//!
//! The stream is ordered and the proxy reads it on one thread. The core sends
//! [`ToProxy::Allow`] or [`ToProxy::Open`] only while the grant's row is live,
//! and [`ToProxy::Ended`] once, when it stops being. So by the time the proxy
//! reads `Ended`, it has already registered every connection that row
//! admitted, and closing the registered ones closes all of them.
//!
//! If the link is lost, the proxy closes every connection it made for that
//! core: with nobody left to say a row has ended, none can be assumed live.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddrV4};

use vitrin_protocol::generated::vitrin_egress::Failure;
use vitrin_protocol::generated::vitrin_grant::Refusal;
use vitrin_protocol::wire::{self, FrameHeader, HEADER_LEN};
use vitrin_protocol::DecodeError;

/// Sent by both sides in their first frame. Any other value ends the link.
pub const VERSION: u32 = 2;

/// Where a realm finds its proxy, on the realm's own loopback. The namespace
/// is new and the listener is bound before any program in the realm runs, so
/// the port is always free.
pub const REALM_ADDR: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::LOCALHOST, REALM_PORT);
const REALM_PORT: u16 = 1080;

/// What the core puts in a realm's environment so that its programs use the
/// proxy. The names are also in the core's `RESERVED_ENV`.
///
/// `http_proxy` names the SOCKS5 half on purpose. For an `http://` URL an
/// HTTP proxy is sent the whole request to rewrite and forward, not a
/// `CONNECT`, and this proxy forwards bytes and rewrites nothing.
pub const REALM_ENV: [(&str, &str); 3] = [
    ("http_proxy", "socks5h://127.0.0.1:1080"),
    ("https_proxy", "http://127.0.0.1:1080"),
    ("ALL_PROXY", "socks5h://127.0.0.1:1080"),
];

/// The longest host either side names, the IDL's bound on
/// `vitrin_egress.request_connect.host`.
pub const HOST_MAX: u32 = 253;

/// The most addresses one name leads to, on this link and in a grant row. The
/// rest of a longer answer is left out, so a grant reaches fewer addresses than
/// the name has and never more.
pub const MAX_ADDRESSES: usize = 16;

/// How long the proxy tries to reach a far end before it answers `timed_out`.
pub const DIAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// How many connections per second one realm may ask about, with a burst of
/// the same size. More wait their turn; none is refused for it.
pub const ASKS_PER_SEC: u32 = 50;

/// `vitrind` to the proxy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToProxy {
    /// The first frame.
    Hello { version: u32 },
    /// Serve this realm. Carries the listening socket, bound inside the
    /// realm's network namespace. `realm` is a number the core chose.
    Listen { realm: u32 },
    /// The realm is gone: stop accepting for it and close its connections.
    Unlisten { realm: u32 },
    /// Answer to [`ToCore::Ask`]: connect to one of these addresses, on the
    /// port that was asked for. `grant` is the row that admitted it, and the
    /// connection lives no longer than that row.
    Allow {
        ask: u32,
        grant: u64,
        addresses: Vec<IpAddr>,
    },
    /// Answer to [`ToCore::Ask`]: do not connect. The code and the hint are
    /// the enforcement chokepoint's own.
    Refuse {
        ask: u32,
        code: Refusal,
        retry_after_ms: u32,
    },
    /// A principal's admitted `request_connect`: connect to one of these
    /// addresses, and answer with [`ToCore::Connected`], [`ToCore::Failed`] or
    /// [`ToCore::Faulted`].
    Open {
        ask: u32,
        grant: u64,
        addresses: Vec<IpAddr>,
        port: u16,
    },
    /// The row is dead: close every connection it admitted.
    Ended { grant: u64 },
    /// Look this name up, and answer with [`ToCore::Found`],
    /// [`ToCore::Failed`] or [`ToCore::Faulted`]. `ask` is from the numbers
    /// [`ToProxy::Open`] uses.
    Lookup { ask: u32, host: String },
    /// Answer to [`ToCore::Ask`]: it was allowed, and the name leads nowhere.
    Fail { ask: u32, reason: Failure },
}

/// The proxy to `vitrind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToCore {
    /// The answer to the core's `Hello`.
    Hello { version: u32 },
    /// A program in `realm` wants a connection to this endpoint. `ask` is a
    /// number the proxy chose, and the core's one answer names it.
    Ask {
        ask: u32,
        realm: u32,
        host: String,
        port: u16,
    },
    /// The connection an [`ToProxy::Open`] asked for is made. Carries the
    /// principal's end of it.
    Connected { ask: u32 },
    /// The far end of an [`ToProxy::Open`] did not answer, or the name of a
    /// [`ToProxy::Lookup`] has no address.
    Failed { ask: u32, reason: Failure },
    /// The proxy itself could not carry out an [`ToProxy::Open`] or a
    /// [`ToProxy::Lookup`].
    Faulted { ask: u32 },
    /// The addresses the name of a [`ToProxy::Lookup`] leads to.
    Found { ask: u32, addresses: Vec<IpAddr> },
}

/// Why a frame could not be read. The side that meets one closes the link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// Not a frame of this direction.
    UnknownOpcode(u8),
    /// The header's descriptor count is not the one this frame has.
    WrongFdCount { opcode: u8, fd_count: u8 },
    /// Bytes left over after the last field.
    TrailingBytes(usize),
    /// A port outside 1-65535.
    BadPort(u32),
    /// No address, or more than [`MAX_ADDRESSES`].
    BadAddressCount(u32),
    /// A field could not be decoded.
    Malformed(DecodeError),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::UnknownOpcode(opcode) => write!(f, "unknown opcode {opcode}"),
            FrameError::WrongFdCount { opcode, fd_count } => {
                write!(f, "opcode {opcode} with {fd_count} descriptors")
            }
            FrameError::TrailingBytes(n) => write!(f, "{n} bytes after the last field"),
            FrameError::BadPort(port) => write!(f, "port {port}"),
            FrameError::BadAddressCount(n) => write!(f, "{n} addresses"),
            FrameError::Malformed(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<DecodeError> for FrameError {
    fn from(e: DecodeError) -> Self {
        FrameError::Malformed(e)
    }
}

mod op {
    pub const HELLO: u8 = 0;
    pub const LISTEN: u8 = 1;
    pub const UNLISTEN: u8 = 2;
    pub const ALLOW: u8 = 3;
    pub const REFUSE: u8 = 4;
    pub const OPEN: u8 = 5;
    pub const ENDED: u8 = 6;
    pub const LOOKUP: u8 = 7;
    pub const FAIL: u8 = 8;

    pub const ASK: u8 = 1;
    pub const CONNECTED: u8 = 2;
    pub const FAILED: u8 = 3;
    pub const FAULTED: u8 = 4;
    pub const FOUND: u8 = 5;
}

impl ToProxy {
    /// Encode one frame. A [`ToProxy::Listen`] must be sent with its
    /// descriptor beside it, and no other frame with one.
    ///
    /// # Panics
    ///
    /// If a host is longer than [`HOST_MAX`], or there are no addresses or more
    /// than [`MAX_ADDRESSES`].
    pub fn encode(&self) -> Vec<u8> {
        match self {
            ToProxy::Hello { version } => frame(op::HELLO, false, |out| {
                wire::write_uint(out, *version);
            }),
            ToProxy::Listen { realm } => frame(op::LISTEN, true, |out| {
                wire::write_uint(out, *realm);
            }),
            ToProxy::Unlisten { realm } => frame(op::UNLISTEN, false, |out| {
                wire::write_uint(out, *realm);
            }),
            ToProxy::Allow {
                ask,
                grant,
                addresses,
            } => frame(op::ALLOW, false, |out| {
                wire::write_uint(out, *ask);
                write_u64(out, *grant);
                write_addresses(out, addresses);
            }),
            ToProxy::Refuse {
                ask,
                code,
                retry_after_ms,
            } => frame(op::REFUSE, false, |out| {
                wire::write_uint(out, *ask);
                wire::write_uint(out, code.to_wire());
                wire::write_uint(out, *retry_after_ms);
            }),
            ToProxy::Open {
                ask,
                grant,
                addresses,
                port,
            } => frame(op::OPEN, false, |out| {
                wire::write_uint(out, *ask);
                write_u64(out, *grant);
                write_addresses(out, addresses);
                wire::write_uint(out, u32::from(*port));
            }),
            ToProxy::Ended { grant } => frame(op::ENDED, false, |out| {
                write_u64(out, *grant);
            }),
            ToProxy::Lookup { ask, host } => frame(op::LOOKUP, false, |out| {
                wire::write_uint(out, *ask);
                wire::write_string(out, host, HOST_MAX);
            }),
            ToProxy::Fail { ask, reason } => frame(op::FAIL, false, |out| {
                wire::write_uint(out, *ask);
                wire::write_uint(out, reason.to_wire());
            }),
        }
    }

    /// Decode one complete frame.
    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        let mut body = Body::open(bytes)?;
        let decoded = match body.opcode {
            op::HELLO => ToProxy::Hello {
                version: body.uint()?,
            },
            op::LISTEN => ToProxy::Listen {
                realm: body.uint()?,
            },
            op::UNLISTEN => ToProxy::Unlisten {
                realm: body.uint()?,
            },
            op::ALLOW => ToProxy::Allow {
                ask: body.uint()?,
                grant: body.u64()?,
                addresses: body.addresses()?,
            },
            op::REFUSE => ToProxy::Refuse {
                ask: body.uint()?,
                code: Refusal::from_wire(body.uint()?)?,
                retry_after_ms: body.uint()?,
            },
            op::OPEN => ToProxy::Open {
                ask: body.uint()?,
                grant: body.u64()?,
                addresses: body.addresses()?,
                port: body.port()?,
            },
            op::ENDED => ToProxy::Ended { grant: body.u64()? },
            op::LOOKUP => ToProxy::Lookup {
                ask: body.uint()?,
                host: body.host()?,
            },
            op::FAIL => ToProxy::Fail {
                ask: body.uint()?,
                reason: Failure::from_wire(body.uint()?)?,
            },
            other => return Err(FrameError::UnknownOpcode(other)),
        };
        body.close(matches!(decoded, ToProxy::Listen { .. }))?;
        Ok(decoded)
    }
}

impl ToCore {
    /// Encode one frame. A [`ToCore::Connected`] must be sent with its
    /// descriptor beside it, and no other frame with one.
    ///
    /// # Panics
    ///
    /// If a host is longer than [`HOST_MAX`], or there are no addresses or more
    /// than [`MAX_ADDRESSES`].
    pub fn encode(&self) -> Vec<u8> {
        match self {
            ToCore::Hello { version } => frame(op::HELLO, false, |out| {
                wire::write_uint(out, *version);
            }),
            ToCore::Ask {
                ask,
                realm,
                host,
                port,
            } => frame(op::ASK, false, |out| {
                wire::write_uint(out, *ask);
                wire::write_uint(out, *realm);
                wire::write_string(out, host, HOST_MAX);
                wire::write_uint(out, u32::from(*port));
            }),
            ToCore::Connected { ask } => frame(op::CONNECTED, true, |out| {
                wire::write_uint(out, *ask);
            }),
            ToCore::Failed { ask, reason } => frame(op::FAILED, false, |out| {
                wire::write_uint(out, *ask);
                wire::write_uint(out, reason.to_wire());
            }),
            ToCore::Faulted { ask } => frame(op::FAULTED, false, |out| {
                wire::write_uint(out, *ask);
            }),
            ToCore::Found { ask, addresses } => frame(op::FOUND, false, |out| {
                wire::write_uint(out, *ask);
                write_addresses(out, addresses);
            }),
        }
    }

    /// Decode one complete frame.
    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        let mut body = Body::open(bytes)?;
        let decoded = match body.opcode {
            op::HELLO => ToCore::Hello {
                version: body.uint()?,
            },
            op::ASK => ToCore::Ask {
                ask: body.uint()?,
                realm: body.uint()?,
                host: body.host()?,
                port: body.port()?,
            },
            op::CONNECTED => ToCore::Connected { ask: body.uint()? },
            op::FAILED => ToCore::Failed {
                ask: body.uint()?,
                reason: Failure::from_wire(body.uint()?)?,
            },
            op::FAULTED => ToCore::Faulted { ask: body.uint()? },
            op::FOUND => ToCore::Found {
                ask: body.uint()?,
                addresses: body.addresses()?,
            },
            other => return Err(FrameError::UnknownOpcode(other)),
        };
        body.close(matches!(decoded, ToCore::Connected { .. }))?;
        Ok(decoded)
    }
}

fn frame(opcode: u8, has_fd: bool, body: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut out = Vec::new();
    FrameHeader {
        object_id: 0,
        size: 0,
        opcode,
        fd_count: u8::from(has_fd),
    }
    .encode_with_placeholder_size(&mut out);
    body(&mut out);
    wire::patch_size(&mut out);
    out
}

fn write_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// How many, then sixteen bytes each, an IPv4 address in its IPv4-mapped form.
fn write_addresses(out: &mut Vec<u8>, addresses: &[IpAddr]) {
    assert!(
        (1..=MAX_ADDRESSES).contains(&addresses.len()),
        "a frame names 1 to {MAX_ADDRESSES} addresses, not {}",
        addresses.len()
    );
    wire::write_uint(out, addresses.len() as u32);
    for address in addresses {
        let bytes = match address {
            IpAddr::V4(v4) => v4.to_ipv6_mapped().octets(),
            IpAddr::V6(v6) => v6.octets(),
        };
        out.extend_from_slice(&bytes);
    }
}

/// A frame being read, field by field.
struct Body<'a> {
    bytes: &'a [u8],
    pos: usize,
    opcode: u8,
    fd_count: u8,
}

impl<'a> Body<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, FrameError> {
        let header = FrameHeader::decode(bytes)?;
        if usize::from(header.size) != bytes.len() {
            return Err(FrameError::Malformed(DecodeError::SizeMismatch {
                declared: header.size,
                actual: bytes.len(),
            }));
        }
        Ok(Body {
            bytes,
            pos: HEADER_LEN,
            opcode: header.opcode,
            fd_count: header.fd_count,
        })
    }

    fn uint(&mut self) -> Result<u32, FrameError> {
        Ok(wire::read_uint(self.bytes, &mut self.pos)?)
    }

    fn u64(&mut self) -> Result<u64, FrameError> {
        let low = u64::from(self.uint()?);
        let high = u64::from(self.uint()?);
        Ok(high << 32 | low)
    }

    fn host(&mut self) -> Result<String, FrameError> {
        Ok(wire::read_string(self.bytes, &mut self.pos, HOST_MAX)?)
    }

    fn port(&mut self) -> Result<u16, FrameError> {
        let port = self.uint()?;
        match u16::try_from(port) {
            Ok(port) if port != 0 => Ok(port),
            _ => Err(FrameError::BadPort(port)),
        }
    }

    fn addresses(&mut self) -> Result<Vec<IpAddr>, FrameError> {
        let count = self.uint()?;
        if !(1..=MAX_ADDRESSES as u32).contains(&count) {
            return Err(FrameError::BadAddressCount(count));
        }
        (0..count)
            .map(|_| {
                let mut octets = [0; 16];
                for four in octets.chunks_exact_mut(4) {
                    four.copy_from_slice(&self.uint()?.to_le_bytes());
                }
                Ok(IpAddr::V6(Ipv6Addr::from(octets)).to_canonical())
            })
            .collect()
    }

    fn close(self, has_fd: bool) -> Result<(), FrameError> {
        if self.pos != self.bytes.len() {
            return Err(FrameError::TrailingBytes(self.bytes.len() - self.pos));
        }
        if self.fd_count != u8::from(has_fd) {
            return Err(FrameError::WrongFdCount {
                opcode: self.opcode,
                fd_count: self.fd_count,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some_addresses() -> Vec<IpAddr> {
        ["192.0.2.7", "2001:db8::1"]
            .map(|address| address.parse().unwrap())
            .to_vec()
    }

    fn to_proxy() -> Vec<ToProxy> {
        vec![
            ToProxy::Hello { version: VERSION },
            ToProxy::Listen { realm: 3 },
            ToProxy::Unlisten { realm: u32::MAX },
            ToProxy::Allow {
                ask: 7,
                grant: 0x0123_4567_89ab_cdef,
                addresses: some_addresses(),
            },
            ToProxy::Refuse {
                ask: 8,
                code: Refusal::RateLimited,
                retry_after_ms: 250,
            },
            ToProxy::Open {
                ask: 9,
                grant: u64::MAX,
                addresses: some_addresses(),
                port: 443,
            },
            ToProxy::Ended { grant: 1 << 40 },
            ToProxy::Lookup {
                ask: 10,
                host: "example.com".into(),
            },
            ToProxy::Fail {
                ask: 11,
                reason: Failure::ResolutionFailed,
            },
        ]
    }

    fn to_core() -> Vec<ToCore> {
        vec![
            ToCore::Hello { version: VERSION },
            ToCore::Ask {
                ask: 1,
                realm: 2,
                host: "2001:db8::1".into(),
                port: 65535,
            },
            ToCore::Connected { ask: 3 },
            ToCore::Failed {
                ask: 4,
                reason: Failure::TimedOut,
            },
            ToCore::Faulted { ask: 5 },
            ToCore::Found {
                ask: 6,
                addresses: some_addresses(),
            },
        ]
    }

    #[test]
    fn every_frame_round_trips() {
        for frame in to_proxy() {
            assert_eq!(ToProxy::decode(&frame.encode()), Ok(frame));
        }
        for frame in to_core() {
            assert_eq!(ToCore::decode(&frame.encode()), Ok(frame));
        }
    }

    #[test]
    fn only_the_two_frames_with_a_descriptor_declare_one() {
        for frame in to_proxy() {
            let declared = frame.encode()[7];
            let expected = matches!(frame, ToProxy::Listen { .. });
            assert_eq!(declared, u8::from(expected), "{frame:?}");
        }
        for frame in to_core() {
            let declared = frame.encode()[7];
            let expected = matches!(frame, ToCore::Connected { .. });
            assert_eq!(declared, u8::from(expected), "{frame:?}");
        }
    }

    #[test]
    fn a_frame_with_the_wrong_descriptor_count_is_refused() {
        for (frame, wrong) in [
            (ToProxy::Listen { realm: 1 }, 0),
            (ToProxy::Ended { grant: 1 }, 1),
        ] {
            let mut bytes = frame.encode();
            bytes[7] = wrong;
            assert!(matches!(
                ToProxy::decode(&bytes),
                Err(FrameError::WrongFdCount { .. })
            ));
        }
    }

    #[test]
    fn a_cut_or_padded_frame_is_refused() {
        for frame in to_proxy() {
            let whole = frame.encode();
            for len in 0..whole.len() {
                assert!(ToProxy::decode(&whole[..len]).is_err(), "{frame:?} {len}");
            }
            let mut longer = whole.clone();
            longer.extend_from_slice(&[0; 4]);
            wire::patch_size(&mut longer);
            assert_eq!(
                ToProxy::decode(&longer),
                Err(FrameError::TrailingBytes(4)),
                "{frame:?}"
            );
        }
    }

    #[test]
    fn a_port_outside_the_range_is_refused() {
        for port in [0u32, 65_536, u32::MAX] {
            let bytes = frame(op::ASK, false, |out| {
                wire::write_uint(out, 1);
                wire::write_uint(out, 1);
                wire::write_string(out, "a", HOST_MAX);
                wire::write_uint(out, port);
            });
            assert_eq!(ToCore::decode(&bytes), Err(FrameError::BadPort(port)));
        }
    }

    #[test]
    fn a_frame_names_at_least_one_address_and_at_most_the_bound() {
        let found = |count: usize| {
            frame(op::FOUND, false, |out| {
                wire::write_uint(out, 1);
                wire::write_uint(out, count as u32);
                out.resize(out.len() + 16 * count, 0);
            })
        };
        assert!(ToCore::decode(&found(MAX_ADDRESSES)).is_ok());
        for count in [0, MAX_ADDRESSES + 1] {
            assert_eq!(
                ToCore::decode(&found(count)),
                Err(FrameError::BadAddressCount(count as u32))
            );
        }
    }

    /// One address has one spelling on both sides of the link, so that the core
    /// compares addresses and never spellings.
    #[test]
    fn an_ipv4_mapped_address_arrives_as_the_ipv4_address_it_is() {
        let found = ToCore::Found {
            ask: 1,
            addresses: vec!["::ffff:192.0.2.7".parse().unwrap()],
        };
        assert_eq!(
            ToCore::decode(&found.encode()),
            Ok(ToCore::Found {
                ask: 1,
                addresses: vec!["192.0.2.7".parse().unwrap()],
            })
        );
    }

    #[test]
    fn the_realm_environment_names_the_realm_address() {
        for (name, value) in REALM_ENV {
            assert!(
                value.ends_with(&format!("//{REALM_ADDR}")),
                "{name}={value} does not name {REALM_ADDR}"
            );
        }
    }
}
