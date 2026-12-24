// SPDX-License-Identifier: MPL-2.0
//! The proxy against a core played by the test, over the real link and real
//! sockets on this machine's loopback. What the *core* decides is not tested
//! here: these say only that the proxy does what it is told.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Duration;

use vitrin_egress_proxy::{ToCore, ToProxy, VERSION};
use vitrin_ipc::Connection;
use vitrin_protocol::generated::vitrin_egress::Failure;
use vitrin_protocol::generated::vitrin_grant::Refusal;

use crate::{arguments, link, Action};

const SOON: Duration = Duration::from_secs(10);
/// Long enough to notice something that must not happen.
const A_WHILE: Duration = Duration::from_millis(200);
const REALM: u32 = 4;
const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// The core's end of a link whose version exchange is done.
struct Core(Connection);

impl Core {
    fn new() -> Core {
        let (core, proxy) = Connection::pair().unwrap();
        thread::spawn(move || link::serve(proxy));
        let mut core = Core(core);
        core.tell(ToProxy::Hello { version: VERSION });
        assert_eq!(core.hear().0, ToCore::Hello { version: VERSION });
        core
    }

    fn tell(&mut self, frame: ToProxy) {
        self.0.send_message(&frame.encode(), None).unwrap();
    }

    fn hear(&mut self) -> (ToCore, Option<OwnedFd>) {
        let message = self.0.recv_message().unwrap().expect("the link is open");
        let fd = message
            .fd
            .as_ref()
            .map(|fd| fd.as_fd().try_clone_to_owned().unwrap());
        (ToCore::decode(&message.bytes).unwrap(), fd)
    }

    /// Give the proxy a realm's listener; the test plays the realm.
    fn realm(&mut self) -> TcpListener {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        self.0
            .send_message(
                &ToProxy::Listen { realm: REALM }.encode(),
                Some(listener.as_fd()),
            )
            .unwrap();
        listener
    }

    /// Have the proxy try a port nothing listens on, and hear that it did.
    fn fails_to_open(&mut self, ask: u32) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        self.tell(ToProxy::Open {
            ask,
            grant: 99,
            addresses: vec![HERE],
            port,
        });
        let reason = Failure::Refused;
        assert_eq!(self.hear().0, ToCore::Failed { ask, reason });
    }

    fn allow(&mut self, ask: u32, grant: u64) {
        self.tell(ToProxy::Allow {
            ask,
            grant,
            addresses: vec![HERE],
        });
    }

    fn asked(&mut self) -> (u32, String, u16) {
        match self.hear().0 {
            ToCore::Ask {
                ask,
                realm: REALM,
                host,
                port,
            } => (ask, host, port),
            other => panic!("{other:?}"),
        }
    }
}

/// An origin that sends back what it is sent.
fn echo() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || {
                let mut copy = stream.try_clone().unwrap();
                let _ = std::io::copy(&mut copy, &mut stream);
            });
        }
    });
    port
}

fn program(realm: &TcpListener) -> TcpStream {
    let stream = TcpStream::connect(realm.local_addr().unwrap()).unwrap();
    stream.set_read_timeout(Some(SOON)).unwrap();
    stream
}

fn connect(realm: &TcpListener, port: u16) -> TcpStream {
    let mut stream = program(realm);
    write!(stream, "CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").unwrap();
    stream
}

/// Read one HTTP head.
fn head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    String::from_utf8(head).unwrap()
}

fn echoes(stream: &mut (impl Read + Write)) -> bool {
    let mut got = [0; 4];
    stream.write_all(b"ping").is_ok() && stream.read_exact(&mut got).is_ok() && &got == b"ping"
}

fn ends(stream: &mut impl Read) -> bool {
    matches!(stream.read(&mut [0; 16]), Ok(0))
        || matches!(stream.read(&mut [0; 16]), Err(e) if e.kind() == ErrorKind::ConnectionReset)
}

/// Establish one connection from the realm under `grant`.
fn admitted(core: &mut Core, realm: &TcpListener, port: u16, grant: u64) -> TcpStream {
    let mut stream = connect(realm, port);
    let (ask, host, asked_port) = core.asked();
    assert_eq!((host.as_str(), asked_port), ("127.0.0.1", port));
    core.allow(ask, grant);
    assert!(head(&mut stream).starts_with("HTTP/1.1 200 "));
    assert!(echoes(&mut stream));
    stream
}

#[test]
fn an_allowed_connection_reaches_the_endpoint_it_named() {
    let (mut core, port) = (Core::new(), echo());
    let realm = core.realm();
    admitted(&mut core, &realm, port, 1);
}

#[test]
fn socks5_is_served_on_the_same_port() {
    let (mut core, port) = (Core::new(), echo());
    let realm = core.realm();
    let mut stream = program(&realm);
    stream.write_all(&[5, 1, 0]).unwrap();
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).unwrap();
    assert_eq!(greeting, [5, 0]);
    let mut request = vec![5, 1, 0, 3, 9];
    request.extend_from_slice(b"localhost");
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).unwrap();
    let (ask, host, asked_port) = core.asked();
    assert_eq!((host.as_str(), asked_port), ("localhost", port));
    core.allow(ask, 1);
    let mut reply = [0; 10];
    stream.read_exact(&mut reply).unwrap();
    assert_eq!(reply[..2], [5, 0]);
    assert!(echoes(&mut stream));
}

#[test]
fn a_refused_connection_touches_nothing_and_says_why() {
    let mut core = Core::new();
    let realm = core.realm();
    let origin = TcpListener::bind("127.0.0.1:0").unwrap();
    origin.set_nonblocking(true).unwrap();
    let mut stream = connect(&realm, origin.local_addr().unwrap().port());
    let (ask, ..) = core.asked();
    core.tell(ToProxy::Refuse {
        ask,
        code: Refusal::RateLimited,
        retry_after_ms: 77,
    });
    let head = head(&mut stream);
    assert!(head.starts_with("HTTP/1.1 429 "), "{head}");
    assert!(head.contains("X-Vitrin-Retry-After-Ms: 77\r\n"), "{head}");
    assert!(ends(&mut stream));
    thread::sleep(A_WHILE);
    assert_eq!(origin.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn a_dead_row_ends_its_connections_and_no_others() {
    let (mut core, port) = (Core::new(), echo());
    let realm = core.realm();
    let mut one = admitted(&mut core, &realm, port, 1);
    let mut two = admitted(&mut core, &realm, port, 2);
    core.tell(ToProxy::Ended { grant: 1 });
    assert!(ends(&mut one));
    assert!(echoes(&mut two));
}

#[test]
fn a_row_that_dies_right_after_allowing_leaves_nothing_connected() {
    // Both frames are read before the connection's thread can have dialled.
    let (mut core, port) = (Core::new(), echo());
    let realm = core.realm();
    for grant in 1..=20 {
        let mut stream = connect(&realm, port);
        let (ask, ..) = core.asked();
        core.allow(ask, grant);
        core.tell(ToProxy::Ended { grant });
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        assert!(!echoes(&mut stream));
    }
}

#[test]
fn a_realm_that_ends_takes_its_connections_with_it() {
    let (mut core, port) = (Core::new(), echo());
    let realm = core.realm();
    let mut stream = admitted(&mut core, &realm, port, 1);
    core.tell(ToProxy::Unlisten { realm: REALM });
    assert!(ends(&mut stream));
    // The socket still exists, because the core and this test hold it, but
    // the proxy takes nothing more from it.
    let _late = connect(&realm, port);
    thread::sleep(A_WHILE);
    assert!(realm.accept().is_ok(), "still in the queue");
}

#[test]
fn a_connection_whose_realm_ended_while_it_waited_is_never_made() {
    let mut core = Core::new();
    let realm = core.realm();
    let origin = TcpListener::bind("127.0.0.1:0").unwrap();
    origin.set_nonblocking(true).unwrap();
    let mut stream = connect(&realm, origin.local_addr().unwrap().port());
    let (ask, ..) = core.asked();
    core.tell(ToProxy::Unlisten { realm: REALM });
    assert!(ends(&mut stream));
    // The core sends no answer then. One that does arrive finds nobody.
    core.allow(ask, 1);
    thread::sleep(A_WHILE);
    assert_eq!(origin.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn losing_the_core_ends_every_connection() {
    let (mut core, port) = (Core::new(), echo());
    let realm = core.realm();
    let mut stream = admitted(&mut core, &realm, port, 1);
    let mut waiting = connect(&realm, port);
    core.asked();
    drop(core);
    assert!(ends(&mut stream));
    let mut rest = Vec::new();
    let _ = waiting.read_to_end(&mut rest);
    assert!(!String::from_utf8_lossy(&rest).contains(" 200 "));
}

#[test]
fn a_principal_is_given_a_socket_that_cannot_be_pointed_elsewhere() {
    let (mut core, port) = (Core::new(), echo());
    core.tell(ToProxy::Open {
        ask: 11,
        grant: 5,
        addresses: vec![HERE],
        port,
    });
    let (frame, fd) = core.hear();
    assert_eq!(frame, ToCore::Connected { ask: 11 });
    // `UnixStream` calls fail on a TCP socket, this one included.
    let mut stream = UnixStream::from(fd.unwrap());
    assert!(stream.peer_addr().unwrap().is_unnamed());
    stream.set_read_timeout(Some(SOON)).unwrap();
    assert!(echoes(&mut stream));
    core.tell(ToProxy::Ended { grant: 5 });
    assert!(ends(&mut stream));
}

/// A principal that does not read keeps its connection from draining. That
/// must not let anything through once the grant has ended.
#[test]
fn nothing_reaches_a_principal_that_was_not_reading_when_its_row_died() {
    let mut core = Core::new();
    let origin = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = origin.local_addr().unwrap().port();
    let flood = thread::spawn(move || {
        let (mut far, _) = origin.accept().unwrap();
        while far.write_all(&[7; 4096]).is_ok() {}
    });
    core.tell(ToProxy::Open {
        ask: 11,
        grant: 5,
        addresses: vec![HERE],
        port,
    });
    let mut stream = UnixStream::from(core.hear().1.unwrap());
    stream.set_read_timeout(Some(SOON)).unwrap();
    // Let it back up: the socket pair full, and more waiting in the proxy.
    thread::sleep(A_WHILE);
    core.tell(ToProxy::Ended { grant: 5 });
    // The proxy does things in order, so this answer comes after the cut.
    core.fails_to_open(12);
    let held = rustix::io::ioctl_fionread(&stream).unwrap();
    assert_ne!(held, 0);
    let mut rest = Vec::new();
    stream.read_to_end(&mut rest).unwrap();
    assert_eq!(rest.len() as u64, held);
    // The far end was let go as well, though nobody read a byte until then.
    flood.join().unwrap();
}

#[test]
fn a_far_end_that_refuses_is_a_failure_and_not_a_fault() {
    Core::new().fails_to_open(12);
}

#[test]
fn a_name_is_looked_up_when_the_core_asks_and_at_no_other_time() {
    let mut core = Core::new();
    let realm = core.realm();
    let mut stream = program(&realm);
    write!(stream, "CONNECT host.invalid:80 HTTP/1.1\r\n\r\n").unwrap();
    // The question comes with the name unresolved: whether to look it up is
    // the core's to say.
    let (ask, host, _) = core.asked();
    assert_eq!(host, "host.invalid");
    core.tell(ToProxy::Lookup { ask: 21, host });
    let reason = Failure::ResolutionFailed;
    assert_eq!(core.hear().0, ToCore::Failed { ask: 21, reason });
    core.tell(ToProxy::Fail { ask, reason });
    let head = head(&mut stream);
    assert!(!head.starts_with("HTTP/1.1 200 "), "{head}");
    assert!(ends(&mut stream));

    core.tell(ToProxy::Lookup {
        ask: 22,
        host: "localhost".into(),
    });
    match core.hear().0 {
        ToCore::Found { ask: 22, addresses } => assert!(addresses.contains(&HERE)),
        other => panic!("{other:?}"),
    }
}

/// The name a program wrote decides nothing here: the addresses the core sends
/// are the ones connected to.
#[test]
fn an_allowed_connection_goes_to_the_addresses_it_was_allowed() {
    let (mut core, port) = (Core::new(), echo());
    let realm = core.realm();
    let mut stream = program(&realm);
    write!(stream, "CONNECT host.invalid:{port} HTTP/1.1\r\n\r\n").unwrap();
    let (ask, ..) = core.asked();
    core.allow(ask, 1);
    assert!(head(&mut stream).starts_with("HTTP/1.1 200 "));
    assert!(echoes(&mut stream));
}

#[test]
fn a_core_of_another_version_is_not_served() {
    let (mut core, proxy) = Connection::pair().unwrap();
    let served = thread::spawn(move || link::serve(proxy));
    let hello = ToProxy::Hello {
        version: VERSION + 1,
    };
    core.send_message(&hello.encode(), None).unwrap();
    assert!(core.recv_message().unwrap().is_none());
    assert!(served.join().unwrap().is_err());
}

#[test]
fn a_realm_is_paced_after_its_burst() {
    use std::time::Instant;
    use vitrin_egress_proxy::ASKS_PER_SEC;

    let start = Instant::now() + Duration::from_secs(60);
    let mut pace = link::Pace::new(start);
    for _ in 0..ASKS_PER_SEC {
        assert_eq!(pace.wait(start), Duration::ZERO);
    }
    let each = Duration::from_secs(1) / ASKS_PER_SEC;
    assert_eq!(pace.wait(start), each);
    assert_eq!(pace.wait(start), each * 2);
    // An hour of silence buys one burst and no more.
    let later = start + Duration::from_secs(3600);
    for _ in 0..ASKS_PER_SEC {
        assert_eq!(pace.wait(later), Duration::ZERO);
    }
    assert_eq!(pace.wait(later), each);
}

#[test]
fn the_arguments_name_one_socket() {
    let parse = |args: &[&str]| arguments(args.iter().map(Into::into));
    assert_eq!(
        parse(&["--listen", "/run/x"]),
        Ok(Action::Listen("/run/x".into()))
    );
    for wrong in [&[][..], &["--listen"], &["/run/x"], &["--listen", "a", "b"]] {
        assert!(parse(wrong).is_err(), "{wrong:?}");
    }
}
