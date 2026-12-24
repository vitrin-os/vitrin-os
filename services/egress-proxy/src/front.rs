// SPDX-License-Identifier: MPL-2.0
//! What a program in a realm says to the proxy: SOCKS5 or HTTP `CONNECT`, on
//! one port, told apart by the first byte.
//!
//! Two protocols because programs differ in which one they speak, and both
//! name the destination rather than an address, so the name reaches the core
//! as the program wrote it. Nothing here resolves a name or judges one.
//!
//! The parser is a function over the bytes read so far and holds no socket,
//! so every input can be tested without one.

use std::net::{Ipv4Addr, Ipv6Addr};

use vitrin_egress_proxy::HOST_MAX;
use vitrin_protocol::generated::vitrin_egress::Failure;
use vitrin_protocol::generated::vitrin_grant::Refusal;

/// The most a program may send before its request is complete.
pub const REQUEST_MAX: usize = 8 * 1024;

/// SOCKS5's version byte (RFC 1928 section 3). No HTTP method starts with it.
const SOCKS5: u8 = 0x05;
const SOCKS_NO_AUTH: u8 = 0x00;
const SOCKS_NO_METHOD: u8 = 0xff;
const SOCKS_CONNECT: u8 = 0x01;
const SOCKS_IPV4: u8 = 0x01;
const SOCKS_NAME: u8 = 0x03;
const SOCKS_IPV6: u8 = 0x04;

/// Which protocol the program spoke, and so how it is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Socks5,
    Http,
}

/// One destination a program asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// As the program wrote it; an IPv6 literal without brackets, which is
    /// how the core spells it too.
    pub host: String,
    pub port: u16,
    pub dialect: Dialect,
}

/// What to do with the bytes read so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Not enough yet: read more.
    More,
    /// Drop the first `used` bytes, send `reply`, and go on.
    Reply { used: usize, reply: Vec<u8> },
    /// The request is complete in the first `used` bytes. What follows them
    /// already belongs to the far end.
    Request { used: usize, request: Request },
    /// Not a request this proxy serves: send `reply` and close.
    Reject { reply: Vec<u8> },
}

/// The state of one program's side of the exchange.
#[derive(Debug, Default)]
pub struct Front {
    /// Past the SOCKS5 greeting.
    greeted: bool,
}

impl Front {
    /// Judge the bytes read so far and not used yet.
    pub fn step(&mut self, bytes: &[u8]) -> Step {
        let step = match bytes.first() {
            None => return Step::More,
            Some(_) if self.greeted => socks_request(bytes),
            Some(&SOCKS5) => self.socks_greeting(bytes),
            Some(_) => http_connect(bytes),
        };
        if step == Step::More && bytes.len() >= REQUEST_MAX {
            // Only HTTP can get here: a SOCKS5 message is at most 262 bytes.
            return Step::Reject {
                reply: http(431, "Request Header Fields Too Large", &[], ""),
            };
        }
        step
    }

    fn socks_greeting(&mut self, bytes: &[u8]) -> Step {
        let Some(&count) = bytes.get(1) else {
            return Step::More;
        };
        let used = 2 + usize::from(count);
        let Some(methods) = bytes.get(2..used) else {
            return Step::More;
        };
        if !methods.contains(&SOCKS_NO_AUTH) {
            return Step::Reject {
                reply: vec![SOCKS5, SOCKS_NO_METHOD],
            };
        }
        self.greeted = true;
        Step::Reply {
            used,
            reply: vec![SOCKS5, SOCKS_NO_AUTH],
        }
    }
}

fn socks_request(bytes: &[u8]) -> Step {
    const GENERAL_FAILURE: u8 = 0x01;
    const COMMAND_NOT_SUPPORTED: u8 = 0x07;
    const ADDRESS_NOT_SUPPORTED: u8 = 0x08;

    let reject = |code| Step::Reject {
        reply: socks_reply(code),
    };
    let &[version, command, _reserved, kind, ref rest @ ..] = bytes else {
        return Step::More;
    };
    if version != SOCKS5 {
        return reject(GENERAL_FAILURE);
    }
    if command != SOCKS_CONNECT {
        return reject(COMMAND_NOT_SUPPORTED);
    }
    let (host, after) = match kind {
        SOCKS_IPV4 => match rest.split_first_chunk::<4>() {
            Some((octets, after)) => (Ipv4Addr::from(*octets).to_string(), after),
            None => return Step::More,
        },
        SOCKS_IPV6 => match rest.split_first_chunk::<16>() {
            Some((octets, after)) => (Ipv6Addr::from(*octets).to_string(), after),
            None => return Step::More,
        },
        SOCKS_NAME => {
            let Some((&len, rest)) = rest.split_first() else {
                return Step::More;
            };
            let Some((name, after)) = rest.split_at_checked(usize::from(len)) else {
                return Step::More;
            };
            match host_of(name) {
                Some(host) => (host, after),
                None => return reject(GENERAL_FAILURE),
            }
        }
        _ => return reject(ADDRESS_NOT_SUPPORTED),
    };
    let Some((port, after)) = after.split_first_chunk::<2>() else {
        return Step::More;
    };
    let port = u16::from_be_bytes(*port);
    if port == 0 {
        return reject(GENERAL_FAILURE);
    }
    Step::Request {
        used: bytes.len() - after.len(),
        request: Request {
            host,
            port,
            dialect: Dialect::Socks5,
        },
    }
}

fn http_connect(bytes: &[u8]) -> Step {
    const END: &[u8] = b"\r\n\r\n";
    let reject = |status, reason, headers: &[(&str, String)], text| Step::Reject {
        reply: http(status, reason, headers, text),
    };
    // Said at once, so that a program speaking something else is answered
    // rather than waited for.
    if !bytes[0].is_ascii_uppercase() {
        return reject(400, "Bad Request", &[], NOT_SERVED);
    }
    let Some(end) = bytes.windows(END.len()).position(|w| w == END) else {
        return Step::More;
    };
    let line = bytes[..end].split(|&b| b == b'\r').next().unwrap_or(b"");
    let mut words = line.split(|&b| b == b' ');
    let (method, target, version) = (words.next(), words.next(), words.next());
    if words.next().is_some() || !matches!(version, Some(b"HTTP/1.1" | b"HTTP/1.0")) {
        return reject(400, "Bad Request", &[], NOT_SERVED);
    }
    if method != Some(b"CONNECT") {
        return reject(
            405,
            "Method Not Allowed",
            &[("Allow", "CONNECT".into())],
            NOT_SERVED,
        );
    }
    match target.and_then(authority) {
        Some((host, port)) => Step::Request {
            used: end + END.len(),
            request: Request {
                host,
                port,
                dialect: Dialect::Http,
            },
        },
        None => reject(400, "Bad Request", &[], NOT_SERVED),
    }
}

const NOT_SERVED: &str = "This realm's proxy serves CONNECT host:port and SOCKS5, nothing else.\n";

/// `host:port`, with an IPv6 literal in brackets (RFC 9110 section 9.3.6).
fn authority(target: &[u8]) -> Option<(String, u16)> {
    let target = std::str::from_utf8(target).ok()?;
    let (host, port) = target.rsplit_once(':')?;
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port.parse().ok().filter(|&port| port != 0)?;
    let host = match host.strip_prefix('[') {
        Some(rest) => {
            let literal = rest.strip_suffix(']')?;
            literal.parse::<Ipv6Addr>().ok()?;
            literal
        }
        None if host.contains(':') => return None,
        None => host,
    };
    Some((host_of(host.as_bytes())?, port))
}

/// A host the link to the core can carry. Whether it names anything, and
/// whether anyone may reach it, is not asked here.
fn host_of(name: &[u8]) -> Option<String> {
    let fits = !name.is_empty() && name.len() <= HOST_MAX as usize;
    let host = std::str::from_utf8(name).ok().filter(|_| fits)?;
    (!host.chars().any(|c| c.is_control() || c.is_whitespace())).then(|| host.to_owned())
}

impl Dialect {
    /// The connection is made: what follows is the far end's.
    pub fn connected(self) -> Vec<u8> {
        match self {
            Dialect::Socks5 => socks_reply(0x00),
            Dialect::Http => b"HTTP/1.1 200 Connection established\r\n\r\n".to_vec(),
        }
    }

    /// The core refused. HTTP carries the refusal's name and its hint; SOCKS5
    /// has one code for every ruling ("not allowed by ruleset") and no room
    /// for either.
    pub fn refused(self, code: Refusal, retry_after_ms: u32) -> Vec<u8> {
        let name = refusal_name(code);
        match self {
            Dialect::Socks5 if code == Refusal::Internal => socks_reply(0x01),
            Dialect::Socks5 => socks_reply(0x02),
            Dialect::Http => {
                let mut headers = vec![("X-Vitrin-Refused", name.to_owned())];
                let (status, reason) = match code {
                    Refusal::RateLimited => {
                        headers.push(("Retry-After", retry_after_ms.div_ceil(1000).to_string()));
                        headers.push(("X-Vitrin-Retry-After-Ms", retry_after_ms.to_string()));
                        (429, "Too Many Requests")
                    }
                    Refusal::Internal => (502, "Bad Gateway"),
                    _ => (403, "Forbidden"),
                };
                http(status, reason, &headers, "")
            }
        }
    }

    /// The core allowed it and the far end did not answer.
    pub fn failed(self, reason: Failure) -> Vec<u8> {
        let (socks, status, text, name) = match reason {
            Failure::Refused => (0x05, 502, "Bad Gateway", "refused"),
            Failure::Unreachable => (0x04, 502, "Bad Gateway", "unreachable"),
            Failure::TimedOut => (0x06, 504, "Gateway Timeout", "timed_out"),
            Failure::ResolutionFailed => (0x04, 502, "Bad Gateway", "resolution_failed"),
        };
        match self {
            Dialect::Socks5 => socks_reply(socks),
            Dialect::Http => http(
                status,
                text,
                &[("X-Vitrin-Connect-Failed", name.to_owned())],
                "",
            ),
        }
    }
}

/// The IDL's own name for a refusal.
fn refusal_name(code: Refusal) -> &'static str {
    match code {
        Refusal::NotGranted => "not_granted",
        Refusal::Expired => "expired",
        Refusal::Revoked => "revoked",
        Refusal::Preempted => "preempted",
        Refusal::ConsentHeld => "consent_held",
        Refusal::RateLimited => "rate_limited",
        Refusal::NoSurface => "no_surface",
        Refusal::Internal => "internal",
        Refusal::Capacity => "capacity",
    }
}

/// A SOCKS5 reply (RFC 1928 section 6). The bound address is always the
/// unspecified one: which address the host used is not the realm's to know.
fn socks_reply(code: u8) -> Vec<u8> {
    vec![SOCKS5, code, 0, SOCKS_IPV4, 0, 0, 0, 0, 0, 0]
}

fn http(status: u16, reason: &str, headers: &[(&str, String)], text: &str) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
        text.len()
    );
    if !text.is_empty() {
        out.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    }
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(text);
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed `bytes` one at a time, applying replies, until the exchange ends.
    /// Returns every reply sent, the last step, and what was left over.
    fn drive(bytes: &[u8]) -> (Vec<u8>, Step, Vec<u8>) {
        let mut front = Front::default();
        let (mut held, mut sent) = (Vec::new(), Vec::new());
        for (at, &byte) in bytes.iter().enumerate() {
            held.push(byte);
            loop {
                match front.step(&held) {
                    Step::More => break,
                    Step::Reply { used, reply } => {
                        held.drain(..used);
                        sent.extend(reply);
                    }
                    done @ Step::Request { used, .. } => {
                        held.drain(..used);
                        held.extend_from_slice(&bytes[at + 1..]);
                        return (sent, done, held);
                    }
                    done @ Step::Reject { .. } => return (sent, done, held),
                }
            }
        }
        (sent, Step::More, held)
    }

    fn asked(bytes: &[u8]) -> (String, u16) {
        match drive(bytes).1 {
            Step::Request { request, .. } => (request.host, request.port),
            other => panic!("{other:?}"),
        }
    }

    fn rejected(bytes: &[u8]) -> String {
        match drive(bytes).1 {
            Step::Reject { reply } => String::from_utf8_lossy(&reply).into_owned(),
            other => panic!("{other:?}"),
        }
    }

    fn socks(kind_and_address: &[u8], port: u16) -> Vec<u8> {
        let mut bytes = vec![5, 1, 0, 5, 1, 0];
        bytes.extend_from_slice(kind_and_address);
        bytes.extend_from_slice(&port.to_be_bytes());
        bytes
    }

    #[test]
    fn socks5_carries_a_name_and_both_address_families() {
        let mut name = vec![3, 11];
        name.extend_from_slice(b"Example.com");
        assert_eq!(asked(&socks(&name, 443)), ("Example.com".into(), 443));
        assert_eq!(
            asked(&socks(&[1, 127, 0, 0, 1], 8080)),
            ("127.0.0.1".into(), 8080)
        );
        let mut v6 = vec![4];
        v6.extend_from_slice(&"2001:db8::1".parse::<Ipv6Addr>().unwrap().octets());
        assert_eq!(asked(&socks(&v6, 1)), ("2001:db8::1".into(), 1));
    }

    #[test]
    fn socks5_answers_the_greeting_before_the_request() {
        let (sent, step, left) = drive(&socks(&[1, 10, 0, 0, 1], 80));
        assert_eq!(sent, [5, 0]);
        assert!(matches!(step, Step::Request { .. }));
        assert!(left.is_empty());
    }

    #[test]
    fn socks5_refuses_what_it_does_not_serve() {
        // No method without a password.
        let (_, step, _) = drive(&[5, 1, 2]);
        assert_eq!(
            step,
            Step::Reject {
                reply: vec![5, 0xff]
            }
        );
        // BIND and UDP ASSOCIATE; an unknown address kind; port 0.
        let code = |bytes: &[u8]| match drive(bytes).1 {
            Step::Reject { reply } => reply[1],
            other => panic!("{other:?}"),
        };
        assert_eq!(code(&[5, 1, 0, 5, 2, 0, 1]), 7);
        assert_eq!(code(&[5, 1, 0, 5, 3, 0, 1]), 7);
        assert_eq!(code(&[5, 1, 0, 5, 1, 0, 9]), 8);
        assert_eq!(code(&socks(&[1, 127, 0, 0, 1], 0)), 1);
        // An empty name, one with a newline, and one that is not UTF-8.
        assert_eq!(code(&socks(&[3, 0], 80)), 1);
        assert_eq!(code(&socks(&[3, 2, b'a', b'\n'], 80)), 1);
        assert_eq!(code(&socks(&[3, 1, 0xff], 80)), 1);
    }

    #[test]
    fn connect_carries_a_name_and_both_address_families() {
        let connect = |target: &str| {
            asked(format!("CONNECT {target} HTTP/1.1\r\nHost: ignored\r\n\r\n").as_bytes())
        };
        assert_eq!(connect("Example.com:443"), ("Example.com".to_string(), 443));
        assert_eq!(connect("127.0.0.1:1"), ("127.0.0.1".to_string(), 1));
        // The brackets go, as the core's own spelling has none.
        assert_eq!(
            connect("[2001:db8::1]:443"),
            ("2001:db8::1".to_string(), 443)
        );
    }

    #[test]
    fn bytes_after_the_request_are_the_far_ends() {
        let (_, _, left) = drive(b"CONNECT a:1 HTTP/1.1\r\n\r\nearly");
        assert_eq!(left, b"early");
        let mut bytes = socks(&[1, 1, 1, 1, 1], 1);
        bytes.extend_from_slice(b"early");
        assert_eq!(drive(&bytes).2, b"early");
    }

    #[test]
    fn http_refuses_what_it_does_not_serve() {
        // The request a program sends an HTTP proxy for an http:// URL.
        let plain = rejected(b"GET http://example.com/ HTTP/1.1\r\n\r\n");
        assert!(plain.starts_with("HTTP/1.1 405 "), "{plain}");
        assert!(plain.contains("\r\nAllow: CONNECT\r\n"), "{plain}");
        for target in [
            "example.com",
            "example.com:",
            "example.com:0",
            "example.com:65536",
            "example.com:+80",
            ":80",
            "2001:db8::1:443",
            "[2001:db8::1:443",
            "[example.com]:443",
        ] {
            let head = format!("CONNECT {target} HTTP/1.1\r\n\r\n");
            assert!(
                rejected(head.as_bytes()).starts_with("HTTP/1.1 400 "),
                "{target}"
            );
        }
        assert!(rejected(b"CONNECT a:1 HTTP/2\r\n\r\n").starts_with("HTTP/1.1 400 "));
        assert!(rejected(b"CONNECT a:1 x HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 400 "));
        assert!(rejected(b"\x16\x03\x01").starts_with("HTTP/1.1 400 "));
    }

    #[test]
    fn a_request_that_never_ends_is_refused_at_the_bound() {
        let mut bytes = b"CONNECT a:1 HTTP/1.1\r\n".to_vec();
        bytes.resize(REQUEST_MAX - 1, b'x');
        assert_eq!(Front::default().step(&bytes), Step::More);
        bytes.push(b'x');
        let Step::Reject { reply } = Front::default().step(&bytes) else {
            panic!("still waiting at the bound");
        };
        assert!(reply.starts_with(b"HTTP/1.1 431 "));
    }

    #[test]
    fn a_rate_limited_refusal_carries_its_hint_over_http() {
        let reply = String::from_utf8(Dialect::Http.refused(Refusal::RateLimited, 1001)).unwrap();
        assert!(reply.starts_with("HTTP/1.1 429 "), "{reply}");
        assert!(reply.contains("\r\nRetry-After: 2\r\n"), "{reply}");
        assert!(reply.contains("\r\nX-Vitrin-Retry-After-Ms: 1001\r\n"));
        assert!(reply.contains("\r\nX-Vitrin-Refused: rate_limited\r\n"));
        assert_eq!(Dialect::Socks5.refused(Refusal::RateLimited, 1001)[1], 2);
    }

    #[test]
    fn a_refusal_and_a_failure_never_read_alike() {
        let refused = String::from_utf8(Dialect::Http.refused(Refusal::NotGranted, 0)).unwrap();
        assert!(refused.starts_with("HTTP/1.1 403 "), "{refused}");
        assert!(refused.contains("X-Vitrin-Refused: not_granted"));
        let failed = String::from_utf8(Dialect::Http.failed(Failure::Refused)).unwrap();
        assert!(failed.starts_with("HTTP/1.1 502 "), "{failed}");
        assert!(!failed.contains("X-Vitrin-Refused"), "{failed}");
        assert_ne!(
            Dialect::Socks5.refused(Refusal::NotGranted, 0)[1],
            Dialect::Socks5.failed(Failure::Refused)[1]
        );
    }
}
