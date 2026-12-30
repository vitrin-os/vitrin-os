// SPDX-License-Identifier: Apache-2.0
//! A mock per-app shim: the **permanent test fixture** for the shim-facing
//! side of the trusted core (issue #21, P1.3.4).
//!
//! This crate speaks the real shim wire protocol — `vitrin_shim_session` and
//! `vitrin_shim_surface`, encoded through the generated `vitrin-protocol`
//! types over a real `vitrin-ipc` [`Connection`] — so the core's shim server
//! is exercised end-to-end on actual frames and actual `SCM_RIGHTS` memfds
//! long before the real C shim (P1.6.2) exists. It is *not* throwaway test
//! scaffolding: it outlives P1.3.4 as the hostile-free reference peer for the
//! spawn path (P1.5.2, which may lift it into a small executable once the
//! fd-inheritance contract is defined there) and as the conformance
//! counterpart the C shim can be diffed against.
//!
//! The fixture is deliberately a *compliant* shim: it performs the canonical
//! flow g of `docs/protocol/10-vitrin_shim_surface.md` (read `configure`
//! synchronously, mint a surface, then attach/damage/commit and pace on
//! `frame_done`). Hostile behavior — bad geometry, fd bombs, protocol-order
//! violations — is handcrafted per-test in the core's own test modules, where
//! each violation is the point of the test.
//!
//! # Deterministic animation (plan hard constraint R7)
//!
//! Frame content is a pure integer function of the frame index —
//! [`frame_rgba`] / [`frame_xrgb8888`] — so pixel assertions need no image
//! codec anywhere: the core's tests regenerate the expected bytes in-process
//! and compare exactly. Every pixel of frame `n` differs from frame `n + 1`,
//! so any torn mix of two frames equals *neither* generator output — the
//! property the no-tearing acceptance test leans on.

use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsFd, OwnedFd};

use rustix::fs::{MemfdFlags, SealFlags};
use vitrin_ipc::{Connection, TransportError};
use vitrin_protocol::error::DecodeError;
use vitrin_protocol::generated::vitrin_actuator_pointer::{Axis, ButtonState};
use vitrin_protocol::generated::vitrin_shim_seat as shim_seat;
use vitrin_protocol::generated::vitrin_shim_seat::{KeyState, Origin};
use vitrin_protocol::generated::vitrin_shim_session as session;
use vitrin_protocol::generated::vitrin_shim_surface as shim_surface;
use vitrin_protocol::generated::vitrin_view::{Format, TreeFormat};
use vitrin_protocol::Fixed;

/// The shim-session bootstrap object: implicit object 1 on a shim connection
/// (conventions section 3).
pub const SHIM_SESSION_ID: u32 = 1;

/// Bytes per pixel of both version-1 formats (xrgb8888 / argb8888).
pub const BYTES_PER_PIXEL: usize = 4;

/// Everything that can go wrong on the mock shim's side of the wire.
#[derive(Debug)]
pub enum MockShimError {
    /// Transport failure (send/recv on the socketpair).
    Transport(TransportError),
    /// The core's bytes did not decode as the expected event.
    Decode(DecodeError),
    /// The core closed the connection while an event was awaited.
    Disconnected,
    /// The core sent an event the mock shim does not recognize (wrong
    /// object, unknown opcode) — a core-side bug the fixture surfaces
    /// loudly instead of skipping.
    UnexpectedEvent { object_id: u32, opcode: u8 },
    /// Local I/O failure building a buffer (memfd create/write).
    Io(io::Error),
}

impl From<TransportError> for MockShimError {
    fn from(e: TransportError) -> Self {
        MockShimError::Transport(e)
    }
}

impl From<DecodeError> for MockShimError {
    fn from(e: DecodeError) -> Self {
        MockShimError::Decode(e)
    }
}

impl From<io::Error> for MockShimError {
    fn from(e: io::Error) -> Self {
        MockShimError::Io(e)
    }
}

impl std::fmt::Display for MockShimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MockShimError::Transport(e) => write!(f, "transport: {e}"),
            MockShimError::Decode(e) => write!(f, "decode: {e}"),
            MockShimError::Disconnected => write!(f, "core closed the connection"),
            MockShimError::UnexpectedEvent { object_id, opcode } => {
                write!(f, "unexpected event: object {object_id}, opcode {opcode}")
            }
            MockShimError::Io(e) => write!(f, "io: {e}"),
        }
    }
}

impl std::error::Error for MockShimError {}

/// One decoded core-to-shim event on the surface object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SurfaceEvent {
    /// `vitrin_shim_surface.frame_done` — the pacing callback.
    FrameDone { time_ms: u32 },
    /// `vitrin_shim_surface.buffer_done` — buffer ownership returned.
    BufferDone {
        buffer_id: u32,
        status: shim_surface::BufferStatus,
    },
}

/// One decoded core-to-shim event on the seat object (`vitrin_shim_seat`).
/// Every variant carries the wire's `origin` tag — per-event, final
/// argument, per backward requirement B2 — so core-side tests assert tag
/// preservation on real wire bytes, exactly what the C shim (P1.6.3) will
/// decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeatEvent {
    /// `motion` — pointer moved, realm-view coordinates (24.8 fixed).
    Motion { x: Fixed, y: Fixed, origin: Origin },
    /// `button` — pointer button, Linux evdev code.
    Button {
        button: u32,
        state: ButtonState,
        origin: Origin,
    },
    /// `scroll` — high-resolution scroll, one notch = ±120.
    Scroll {
        axis: Axis,
        value120: i32,
        origin: Origin,
    },
    /// `key` — xkbcommon keysym, modifier-resolved.
    Key {
        keysym: u32,
        state: KeyState,
        origin: Origin,
    },
    /// `text` — UTF-8 string delivery.
    Text { text: String, origin: Origin },
}

/// What one paced animation run observed, for the harness to assert on.
#[derive(Debug, Default)]
pub struct AnimationStats {
    /// Frames fully rendered (attach + damage + commit + both terminals).
    pub frames_rendered: u32,
    /// Every `frame_done` presentation time, in arrival order.
    pub frame_done_times: Vec<u32>,
    /// Every `buffer_done`, in arrival order.
    pub buffer_dones: Vec<(u32, shim_surface::BufferStatus)>,
}

/// Deterministic frame content: tightly packed RGBA8888 (rows top-down,
/// alpha `0xFF`) for frame `n` at `width x height`. A pure integer function
/// of `(n, x, y)`; every pixel depends on `n`, so two frames never share a
/// pixel and a torn mix of frames matches neither.
pub fn frame_rgba(n: u32, width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(width as usize * height as usize * BYTES_PER_PIXEL);
    for y in 0..height {
        for x in 0..width {
            out.extend_from_slice(&[
                ((n.wrapping_mul(31)).wrapping_add(x) % 251) as u8,
                ((n.wrapping_mul(17)).wrapping_add(y) % 241) as u8,
                ((n.wrapping_mul(7)).wrapping_add(x ^ y) % 239) as u8,
                0xff,
            ]);
        }
    }
    out
}

/// [`frame_rgba`] converted to the wire's little-endian xrgb8888 byte order
/// (B, G, R, X with X = `0xFF`) — the bytes the mock shim writes into the
/// memfd it attaches.
pub fn frame_xrgb8888(n: u32, width: u32, height: u32) -> Vec<u8> {
    rgba_to_xrgb8888(&frame_rgba(n, width, height))
}

/// RGBA bytes → little-endian xrgb8888 bytes (B, G, R, X), X pinned `0xFF`.
pub fn rgba_to_xrgb8888(rgba: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; rgba.len()];
    for (src, dst) in rgba
        .chunks_exact(BYTES_PER_PIXEL)
        .zip(out.chunks_exact_mut(BYTES_PER_PIXEL))
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 0xff;
    }
    out
}

/// Create a memfd holding exactly `bytes` — the shm buffer of an `attach`.
/// Deliberately unsealed: version-1 shim buffers carry no seal contract
/// (unlike capture memfds), and the core's copy-in must stay robust against
/// that.
pub fn memfd_with_bytes(bytes: &[u8]) -> io::Result<OwnedFd> {
    let fd = rustix::fs::memfd_create("vitrin-mock-shim-buffer", MemfdFlags::CLOEXEC)?;
    let mut file = File::from(fd);
    file.write_all(bytes)?;
    Ok(OwnedFd::from(file))
}

/// The canonical_v1 payload of a one-node tree: a button named `name` at
/// (10, 20), 80 x 30, the shape of the second worked example in
/// `docs/protocol/12-semantic-nodes.md` (which `button_tree("OK")`
/// reproduces byte for byte). A **synthetic** tree (P2.1.6): the core
/// stores and serves bytes without parsing them, so what its tests need
/// is a valid payload whose bytes they can predict, not an app's tree.
pub fn button_tree(name: &str) -> Vec<u8> {
    let name = name.as_bytes();
    let le = |v: u32| v.to_le_bytes();
    let mut record = Vec::new();
    for word in [1, 18, 1, 10, 20, 80, 30, 0, 0, 1, 1] {
        // id 1, role button (18), has bounds, x, y, width, height, no
        // states, no children, one property: name (1)
        record.extend_from_slice(&le(word));
    }
    record.extend_from_slice(&le(name.len() as u32));
    record.extend_from_slice(name);
    let mut out = Vec::with_capacity(20 + record.len());
    out.extend_from_slice(b"VTRE");
    for word in [1, 1, 1] {
        // format 1, one node, root 1
        out.extend_from_slice(&le(word));
    }
    out.extend_from_slice(&le(record.len() as u32));
    out.extend_from_slice(&record);
    out
}

/// A tree the core must refuse (P2.5.3, `--bad-tree-at`): three nodes, sound
/// as records, whose children 2 and 3 name each other, so they hang off
/// nothing reachable from root 1. Within every bound and well framed, so the
/// refusal it draws is the reader's `Unreachable` and not an envelope check.
pub fn cyclic_tree() -> Vec<u8> {
    let le = |v: u32| v.to_le_bytes();
    let record = |id: u32, kid: Option<u32>| {
        let mut words = vec![id, 3, 0, 0, 0, 0, 0, 0];
        match kid {
            Some(kid) => words.extend([1, kid]),
            None => words.push(0),
        }
        words.push(0);
        let mut body: Vec<u8> = words.into_iter().flat_map(le).collect();
        let mut out = le(body.len() as u32).to_vec();
        out.append(&mut body);
        out
    };
    let mut out = b"VTRE".to_vec();
    for word in [1, 3, 1] {
        out.extend_from_slice(&le(word));
    }
    out.extend(record(1, None));
    out.extend(record(2, Some(3)));
    out.extend(record(3, Some(2)));
    out
}

/// The synthetic tree the fixture pushes with frame `n` under `--tree`: a
/// [`button_tree`] whose name carries the frame index, so two frames' trees
/// differ and a test can tell which one it was served.
pub fn synthetic_tree(n: u32) -> Vec<u8> {
    button_tree(&format!("frame {n}"))
}

/// The tree the fixture pushes with frame `n` under `--tree-list` (P2.2.1):
/// a list named `frame n` (source key `list`) holding, in order,
///
/// - `n % 3` items `pad 0`, `pad 1`, ... (keys `pad-0`, ...), so the items
///   after them move by position from one frame to the next;
/// - `keep` (key `keep`), in every frame;
/// - `item n` (key `item-n`), in frame `n` only.
///
/// The shim numbers records by preorder position, as every shim does, so
/// `keep` is record `2 + n % 3` and `item n` the one after it: a test that
/// holds `keep` across frames sees the core's id stay while the shim's
/// moves, and a test that holds `item n` sees it go. Which is exactly what
/// the core's node identity has to get right before a reference can stand
/// for an element.
pub fn list_tree(n: u32) -> Vec<u8> {
    use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole};
    use vitrin_protocol::tree::{Node, Tree};
    let named = |role: NodeRole, name: String, key: String| {
        let mut node = Node {
            role: role.to_wire(),
            ..Node::default()
        };
        node.properties
            .insert(NodeProperty::Name.to_wire(), name.into_bytes());
        node.properties
            .insert(NodeProperty::SourceKey.to_wire(), key.into_bytes());
        node
    };
    let mut items: Vec<Node> = (0..n % 3)
        .map(|k| named(NodeRole::ListItem, format!("pad {k}"), format!("pad-{k}")))
        .collect();
    items.push(named(NodeRole::ListItem, "keep".into(), "keep".into()));
    items.push(named(
        NodeRole::ListItem,
        format!("item {n}"),
        format!("item-{n}"),
    ));
    let mut list = named(NodeRole::List, format!("frame {n}"), "list".into());
    list.children = (2..2 + items.len() as u32).collect();
    let mut nodes = std::collections::BTreeMap::from([(1, list)]);
    nodes.extend((2..).zip(items));
    Tree { root: 1, nodes }.encode()
}

/// The rows `from..from + n` of the list `key`, as a shim hands them over
/// (`push_rows`, P2.5.7): the container, and under it a list item named
/// `Row <position>` with one cell for each.
pub fn rows_tree(key: &str, from: u32, n: u32) -> vitrin_protocol::tree::Tree {
    use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole};
    use vitrin_protocol::tree::{Node, Tree};
    let node = |role: NodeRole, properties: Vec<(NodeProperty, Vec<u8>)>, children: Vec<u32>| {
        let properties = properties.into_iter().map(|(p, v)| (p.to_wire(), v));
        Node {
            role: role.to_wire(),
            children,
            properties: properties.collect(),
            ..Node::default()
        }
    };
    let row = |i: u32| 2 + 2 * i;
    let list = vec![(NodeProperty::SourceKey, key.into())];
    let list = node(NodeRole::List, list, (0..n).map(row).collect());
    let mut nodes = std::collections::BTreeMap::from([(1, list)]);
    for i in 0..n {
        let position = from + i;
        let properties = vec![
            (NodeProperty::Name, format!("Row {position}").into()),
            (NodeProperty::PositionInSet, position.to_le_bytes().into()),
        ];
        let cell = row(i) + 1;
        nodes.insert(row(i), node(NodeRole::ListItem, properties, vec![cell]));
        nodes.insert(cell, node(NodeRole::Label, vec![], vec![]));
    }
    Tree { root: 1, nodes }
}

/// How [`MockShim::serve_rows`] answers a `request_rows` (P2.5.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rows {
    /// With the rows asked for.
    HandOver,
    /// With `decline_rows`.
    Decline,
    /// Not at all: the app that hangs.
    Silent,
    /// With one row more than was asked for, which no shim may.
    TooMany,
}

/// A tree of `count` nodes (at least 1): a root and its `count - 1`
/// children, every node covering the whole `width` x `height` surface. The
/// largest shape an app may push, for tests of what one use costs the core.
pub fn wide_tree(count: u32, width: u32, height: u32) -> Vec<u8> {
    use vitrin_protocol::generated::vitrin_view::NodeRole;
    use vitrin_protocol::tree::{Bounds, Node, Tree};
    let node = |role: NodeRole, children: Vec<u32>| Node {
        role: role.to_wire(),
        bounds: Some(Bounds {
            x: 0,
            y: 0,
            width,
            height,
        }),
        children,
        ..Node::default()
    };
    let mut nodes =
        std::collections::BTreeMap::from([(1, node(NodeRole::Window, (2..=count).collect()))]);
    nodes.extend((2..=count).map(|id| (id, node(NodeRole::Label, Vec::new()))));
    Tree { root: 1, nodes }.encode()
}

/// One of the costliest trees a shim may push (GHSA-xw4h-mw8h-qx9r): the
/// most nodes a payload may hold and the most properties a tree may, all of
/// them children of the root. Every property has an id no reader knows and an
/// empty value, so nearly all of the cost is in counts and little in bytes.
pub fn heavy_tree() -> Vec<u8> {
    use vitrin_protocol::generated::vitrin_view::NodeRole;
    use vitrin_protocol::tree::{Node, Tree, MAX_NODES};
    let node = Node {
        role: NodeRole::ListItem.to_wire(),
        properties: (0..HEAVY_PROPERTIES_PER_NODE)
            .map(|k| (100_000 + k, Vec::new()))
            .collect(),
        ..Node::default()
    };
    let mut nodes: std::collections::BTreeMap<u32, Node> = (1..=MAX_NODES as u32)
        .map(|id| (id, node.clone()))
        .collect();
    nodes.get_mut(&1).expect("the root").children = (2..=MAX_NODES as u32).collect();
    Tree { root: 1, nodes }.encode()
}

/// Times [`MAX_NODES`](vitrin_protocol::tree::MAX_NODES), this is the bound
/// on a whole tree's properties.
const HEAVY_PROPERTIES_PER_NODE: u32 = 8;

/// A memfd holding exactly `bytes`, **sealed** against shrinking, growing
/// and writing (and against further sealing): what `push_tree` requires,
/// unlike an attach's buffer.
pub fn sealed_memfd_with_bytes(bytes: &[u8]) -> io::Result<OwnedFd> {
    let fd = rustix::fs::memfd_create(
        "vitrin-mock-shim-tree",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?;
    let mut file = File::from(fd);
    file.write_all(bytes)?;
    rustix::fs::fcntl_add_seals(
        &file,
        SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL,
    )?;
    Ok(OwnedFd::from(file))
}

/// A descriptor whose last `close(2)` sleeps for `seconds`, whoever performs
/// it (GHSA-324v-j43p-g446): one end of a loopback TCP connection with
/// `SO_LINGER` set and data its peer never reads. `O_NONBLOCK` does not
/// shorten the wait.
///
/// The second descriptor is the peer. Keep it: once it closes, the
/// connection is reset and the first one closes at once.
pub fn lingering_socket(seconds: u64) -> io::Result<(OwnedFd, OwnedFd)> {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let mut sender = std::net::TcpStream::connect(listener.local_addr()?)?;
    let (peer, _) = listener.accept()?;
    sender.set_nonblocking(true)?;
    let block = [0u8; 64 * 1024];
    loop {
        match sender.write(&block) {
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
            Err(err) => return Err(err),
        }
    }
    rustix::net::sockopt::set_socket_linger(
        &sender,
        Some(std::time::Duration::from_secs(seconds)),
    )?;
    Ok((sender.into(), peer.into()))
}

/// A compliant mock shim bound to one core connection.
///
/// Construct with [`MockShim::start`], which performs the session bring-up
/// (flow G of `docs/protocol/09-vitrin_shim_session.md`): one synchronous
/// read for `configure`, then `create_surface`. After that the frame loop
/// belongs to the caller — per-frame via [`attach_frame`](Self::attach_frame)
/// / [`commit`](Self::commit) / [`next_surface_event`](Self::next_surface_event),
/// or whole via [`run_paced_animation`](Self::run_paced_animation).
pub struct MockShim {
    conn: Connection,
    /// The realm identity the core announced in `configure` (informational).
    pub realm: String,
    /// Realm-view width from `configure`; buffers are rendered at this size.
    pub width: u32,
    /// Realm-view height from `configure`.
    pub height: u32,
    /// The surface object id this shim minted (above the bootstrap id,
    /// per the watermark rule).
    pub surface_id: u32,
    /// The seat object id, once minted via [`get_seat`](Self::get_seat).
    pub seat_id: Option<u32>,
    /// When set, [`run_paced_animation`](Self::run_paced_animation) pushes
    /// [`synthetic_tree`]`(n)` before frame `n`'s commit (P2.1.6), so each
    /// committed frame has a committed tree beside it.
    pub push_trees: bool,
    /// With [`push_trees`](Self::push_trees), push [`list_tree`]`(n)`
    /// instead (P2.2.1).
    pub list_trees: bool,
    /// With [`push_trees`](Self::push_trees), push [`cyclic_tree`] instead
    /// at this frame (P2.5.3): a payload whose envelope is clean and whose
    /// shape is not, so the core's own reader is what refuses it.
    pub bad_tree_at: Option<u32>,
    /// When set, every [`push_tree`](Self::push_tree) is preceded by
    /// `set_tree_source` naming this producer (P2.5.5, `--tree-source`).
    pub tree_source: Option<shim_surface::TreeSource>,
    next_buffer_id: u32,
    /// The last `push_tree` serial sent; the next is one more.
    tree_serial: u32,
}

impl MockShim {
    /// Session bring-up on an established shim connection: block on the
    /// core's `configure` (guaranteed-first message), then mint the surface
    /// with `create_surface`.
    pub fn start(mut conn: Connection) -> Result<Self, MockShimError> {
        let msg = conn.recv_message()?.ok_or(MockShimError::Disconnected)?;
        let (object_id, configure) = session::events::Configure::decode(&msg.bytes, msg.fd)?;
        if object_id != SHIM_SESSION_ID {
            return Err(MockShimError::UnexpectedEvent {
                object_id,
                opcode: msg.header.opcode,
            });
        }

        // First client-allocated id above the bootstrap watermark.
        let surface_id = 2;
        let create = session::requests::CreateSurface {
            surface: surface_id,
        };
        conn.send_message(&create.encode(SHIM_SESSION_ID), None)?;

        Ok(Self {
            conn,
            realm: configure.realm,
            width: configure.width,
            height: configure.height,
            surface_id,
            seat_id: None,
            push_trees: false,
            list_trees: false,
            bad_tree_at: None,
            tree_source: None,
            next_buffer_id: 1,
            tree_serial: 0,
        })
    }

    /// Mint the session's input-delivery object (`get_seat`) — the seat
    /// the core addresses origin-tagged `vitrin_shim_seat` events to
    /// (P1.3.7). A well-behaved shim does this during startup; the fixture
    /// keeps it a separate step after [`start`](Self::start) so
    /// pre-existing surface-path tests keep their exact message counts.
    /// Returns the seat object id (minted above the surface id, per the
    /// watermark rule).
    pub fn get_seat(&mut self) -> Result<u32, MockShimError> {
        let seat_id = self.surface_id + 1;
        let get_seat = session::requests::GetSeat { seat: seat_id };
        self.conn
            .send_message(&get_seat.encode(SHIM_SESSION_ID), None)?;
        self.seat_id = Some(seat_id);
        Ok(seat_id)
    }

    /// Block for the next core-to-shim event on the seat object. Fails
    /// with [`MockShimError::UnexpectedEvent`] if the seat was never
    /// minted or the next event targets another object.
    pub fn next_seat_event(&mut self) -> Result<SeatEvent, MockShimError> {
        let msg = self
            .conn
            .recv_message()?
            .ok_or(MockShimError::Disconnected)?;
        let object_id = msg.header.object_id;
        let opcode = msg.header.opcode;
        if self.seat_id != Some(object_id) {
            return Err(MockShimError::UnexpectedEvent { object_id, opcode });
        }
        match opcode {
            shim_seat::events::Motion::OPCODE => {
                let (_, ev) = shim_seat::events::Motion::decode(&msg.bytes, msg.fd)?;
                Ok(SeatEvent::Motion {
                    x: ev.x,
                    y: ev.y,
                    origin: ev.origin,
                })
            }
            shim_seat::events::Button::OPCODE => {
                let (_, ev) = shim_seat::events::Button::decode(&msg.bytes, msg.fd)?;
                Ok(SeatEvent::Button {
                    button: ev.button,
                    state: ev.state,
                    origin: ev.origin,
                })
            }
            shim_seat::events::Scroll::OPCODE => {
                let (_, ev) = shim_seat::events::Scroll::decode(&msg.bytes, msg.fd)?;
                Ok(SeatEvent::Scroll {
                    axis: ev.axis,
                    value120: ev.value120,
                    origin: ev.origin,
                })
            }
            shim_seat::events::Key::OPCODE => {
                let (_, ev) = shim_seat::events::Key::decode(&msg.bytes, msg.fd)?;
                Ok(SeatEvent::Key {
                    keysym: ev.keysym,
                    state: ev.state,
                    origin: ev.origin,
                })
            }
            shim_seat::events::Text::OPCODE => {
                let (_, ev) = shim_seat::events::Text::decode(&msg.bytes, msg.fd)?;
                Ok(SeatEvent::Text {
                    text: ev.text,
                    origin: ev.origin,
                })
            }
            _ => Err(MockShimError::UnexpectedEvent { object_id, opcode }),
        }
    }

    /// Attach frame `n` as a fresh shm memfd at the configured view size
    /// (xrgb8888, tight stride), followed by a full-surface `damage`.
    /// Returns the buffer cookie used, for correlation with `buffer_done`.
    pub fn attach_frame(&mut self, n: u32) -> Result<u32, MockShimError> {
        let pixels = frame_xrgb8888(n, self.width, self.height);
        let fd = memfd_with_bytes(&pixels)?;
        let buffer_id = self.next_buffer_id;
        self.next_buffer_id += 1;
        let attach = shim_surface::requests::Attach {
            buffer_id,
            fd,
            kind: shim_surface::Kind::Shm,
            format: Format::Xrgb8888,
            width: self.width,
            height: self.height,
            stride: self.width * BYTES_PER_PIXEL as u32,
        };
        self.conn
            .send_message(&attach.encode(self.surface_id), Some(attach.fd.as_fd()))?;
        // `attach` drops here: the shim's copy of the memfd closes; the
        // core's SCM_RIGHTS duplicate is the one that matters.

        let damage = shim_surface::requests::Damage {
            x: 0,
            y: 0,
            width: self.width as i32,
            height: self.height as i32,
        };
        self.conn
            .send_message(&damage.encode(self.surface_id), None)?;
        Ok(buffer_id)
    }

    /// Attach an externally allocated buffer as `kind=dmabuf` (P1.3.5),
    /// followed by a full-surface `damage` — the compliant zero-copy attach
    /// of `docs/protocol/10-vitrin_shim_surface.md` flow g′, exactly what
    /// the real shim's v1 forwarding (P1.6.2) passes through untouched. The
    /// fixture does not allocate GPU buffers itself: the caller (a
    /// real-GPU test harness, or a hostile-path test passing a deliberate
    /// non-dmabuf) supplies the fd and its geometry. Returns the buffer
    /// cookie used, for correlation with `buffer_done`.
    pub fn attach_dmabuf(
        &mut self,
        fd: OwnedFd,
        format: Format,
        width: u32,
        height: u32,
        stride: u32,
    ) -> Result<u32, MockShimError> {
        let buffer_id = self.next_buffer_id;
        self.next_buffer_id += 1;
        let attach = shim_surface::requests::Attach {
            buffer_id,
            fd,
            kind: shim_surface::Kind::Dmabuf,
            format,
            width,
            height,
            stride,
        };
        self.conn
            .send_message(&attach.encode(self.surface_id), Some(attach.fd.as_fd()))?;
        // `attach` drops here: the shim's duplicate of the dmabuf fd
        // closes; the core's SCM_RIGHTS duplicate is the one that matters
        // (and, zero-copy, the one the GPU keeps sampling until release).

        let damage = shim_surface::requests::Damage {
            x: 0,
            y: 0,
            width: width as i32,
            height: height as i32,
        };
        self.conn
            .send_message(&damage.encode(self.surface_id), None)?;
        Ok(buffer_id)
    }

    /// Stage `payload` as the surface's pending tree (`push_tree`, since
    /// version 2): a sealed memfd and the next serial, which increases
    /// strictly as the IDL requires. Latched by the next
    /// [`commit`](Self::commit). Returns the serial sent.
    pub fn push_tree(&mut self, payload: &[u8]) -> Result<u32, MockShimError> {
        if let Some(source) = self.tree_source {
            let named = shim_surface::requests::SetTreeSource { source };
            self.conn
                .send_message(&named.encode(self.surface_id), None)?;
        }
        self.tree_serial += 1;
        let push = shim_surface::requests::PushTree {
            fd: sealed_memfd_with_bytes(payload)?,
            size: payload.len() as u32,
            version: self.tree_serial,
            format: TreeFormat::CanonicalV1,
        };
        self.conn
            .send_message(&push.encode(self.surface_id), Some(push.fd.as_fd()))?;
        Ok(self.tree_serial)
    }

    /// Say the tree describes the next commit's content (`mark_described`,
    /// since version 2). This fixture draws and describes in one step, so it
    /// can say so beside the push; a real shim's bridge learns it later.
    pub fn mark_described(&mut self) -> Result<(), MockShimError> {
        let mark = shim_surface::requests::MarkDescribed {};
        self.conn
            .send_message(&mark.encode(self.surface_id), None)?;
        Ok(())
    }

    /// Send `commit`, atomically latching the pending attach + damage.
    pub fn commit(&mut self) -> Result<(), MockShimError> {
        let commit = shim_surface::requests::Commit {};
        self.conn
            .send_message(&commit.encode(self.surface_id), None)?;
        Ok(())
    }

    /// Commit one frame with [`wide_tree`]`(count)` staged beside it.
    pub fn commit_wide_tree(&mut self, count: u32) -> Result<(), MockShimError> {
        self.attach_frame(0)?;
        self.push_tree(&wide_tree(count, self.width, self.height))?;
        self.mark_described()?;
        self.commit()
    }

    /// Serve until the core hangs up, answering each `request_rows` as `how`
    /// says and leaving every other event unread.
    pub fn serve_rows(&mut self, how: Rows) -> Result<(), MockShimError> {
        while let Some(msg) = self.conn.recv_message()? {
            let to = (msg.header.object_id, msg.header.opcode);
            if how == Rows::Silent
                || to != (self.surface_id, shim_surface::events::RequestRows::OPCODE)
            {
                continue;
            }
            let (_, ask) = shim_surface::events::RequestRows::decode(&msg.bytes, msg.fd)?;
            let serial = ask.serial;
            if how == Rows::Decline {
                let decline = shim_surface::requests::DeclineRows { serial };
                self.conn
                    .send_message(&decline.encode(self.surface_id), None)?;
                continue;
            }
            // This fixture's keys are text.
            let hex = ask.source_key.as_bytes().chunks_exact(2);
            let key: String = hex
                .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
                .map(char::from)
                .collect();
            let count = ask.count + u32::from(how == Rows::TooMany);
            let payload = rows_tree(&key, ask.first, count).encode();
            let push = shim_surface::requests::PushRows {
                serial,
                fd: sealed_memfd_with_bytes(&payload)?,
                size: payload.len() as u32,
                format: TreeFormat::CanonicalV1,
            };
            self.conn
                .send_message(&push.encode(self.surface_id), Some(push.fd.as_fd()))?;
        }
        Ok(())
    }

    /// Block for the next core-to-shim event on the surface object.
    pub fn next_surface_event(&mut self) -> Result<SurfaceEvent, MockShimError> {
        let msg = self
            .conn
            .recv_message()?
            .ok_or(MockShimError::Disconnected)?;
        let object_id = msg.header.object_id;
        let opcode = msg.header.opcode;
        if object_id != self.surface_id {
            return Err(MockShimError::UnexpectedEvent { object_id, opcode });
        }
        match opcode {
            shim_surface::events::FrameDone::OPCODE => {
                let (_, ev) = shim_surface::events::FrameDone::decode(&msg.bytes, msg.fd)?;
                Ok(SurfaceEvent::FrameDone {
                    time_ms: ev.time_ms,
                })
            }
            shim_surface::events::BufferDone::OPCODE => {
                let (_, ev) = shim_surface::events::BufferDone::decode(&msg.bytes, msg.fd)?;
                Ok(SurfaceEvent::BufferDone {
                    buffer_id: ev.buffer_id,
                    status: ev.status,
                })
            }
            _ => Err(MockShimError::UnexpectedEvent { object_id, opcode }),
        }
    }

    /// Turn hostile (GHSA-m327-vrg8-qjjc): paint one frame like any shim,
    /// then write one kind of legal message for as long as the core takes
    /// it, reading nothing. Returns when the core hangs up.
    ///
    /// Several threads write whole blocks at once, because a flood the core
    /// keeps up with floods nothing: one writer that is descheduled for a
    /// moment lets the socket run empty, and that is all the core needs to
    /// get back to its loop.
    pub fn flood(&mut self, kind: Flood) -> Result<(), MockShimError> {
        self.run_paced_animation(1)?;
        let message = match kind {
            Flood::Damage => shim_surface::requests::Damage {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            }
            .encode(self.surface_id),
            Flood::Commit => shim_surface::requests::Commit {}.encode(self.surface_id),
        };
        // Small enough for the kernel to queue in one piece, so blocks from
        // different threads never interleave inside a message.
        let block = message.repeat(16 * 1024 / message.len());
        let fd = self.conn.as_fd();
        std::thread::scope(|scope| {
            for _ in 0..FLOOD_WRITERS {
                scope.spawn(|| loop {
                    match rustix::net::send(fd, &block, rustix::net::SendFlags::NOSIGNAL) {
                        Ok(sent) if sent == block.len() => {}
                        Err(rustix::io::Errno::INTR) => {}
                        // The core hung up -- or took part of a block, after
                        // which the stream is no longer made of legal
                        // messages and this fixture would be lying.
                        _ => return,
                    }
                });
            }
        });
        Ok(())
    }

    /// Turn hostile (GHSA-324v-j43p-g446): paint one frame like any shim,
    /// then commit a `kind=dmabuf` attach whose descriptor takes `seconds`
    /// to close. Both messages are legal, and a core without a GPU importer
    /// answers `import_failed` and drops the descriptor.
    ///
    /// Returns the far end of the connection; the wait lasts only while the
    /// caller keeps it.
    pub fn commit_lingering_dmabuf(&mut self, seconds: u64) -> Result<OwnedFd, MockShimError> {
        self.run_paced_animation(1)?;
        let (fd, peer) = lingering_socket(seconds)?;
        // The message in flight holds the socket open from here on, so our
        // own copy closing is not the last close and does not wait.
        self.attach_dmabuf(fd, Format::Xrgb8888, 16, 16, 64)?;
        self.commit()?;
        Ok(peer)
    }

    /// Turn hostile (GHSA-xw4h-mw8h-qx9r): paint one frame like any shim,
    /// then send [`heavy_tree`]s in one of three ways, all of them legal.
    /// Only [`HeavyTrees::Commits`] ends with the connection; the others
    /// return with everything sent.
    pub fn send_heavy_trees(&mut self, how: HeavyTrees) -> Result<(), MockShimError> {
        self.run_paced_animation(1)?;
        let payload = heavy_tree();
        // One memfd for all of them: what a push costs its sender is a few
        // bytes, and the payload is written once.
        let fd = sealed_memfd_with_bytes(&payload)?;
        let push = |conn: &mut Connection, surface: u32, version: u32| {
            let push = shim_surface::requests::PushTree {
                fd: fd.try_clone()?,
                size: payload.len() as u32,
                version,
                format: TreeFormat::CanonicalV1,
            };
            conn.send_message(&push.encode(surface), Some(fd.as_fd()))?;
            Ok::<(), MockShimError>(())
        };
        match how {
            HeavyTrees::Staged(count) => {
                for version in 1..=count {
                    push(&mut self.conn, self.surface_id, version)?;
                }
            }
            HeavyTrees::Surfaces(count) => {
                for surface in (self.surface_id + 1..).take(count as usize) {
                    let create = session::requests::CreateSurface { surface };
                    self.conn
                        .send_message(&create.encode(SHIM_SESSION_ID), None)?;
                    push(&mut self.conn, surface, 1)?;
                }
            }
            HeavyTrees::Commits => {
                for version in 1.. {
                    push(&mut self.conn, self.surface_id, version)?;
                    self.commit()?;
                }
            }
        }
        Ok(())
    }

    /// The underlying transport connection, for harness-side wire probes
    /// (e.g. asserting that no event is pending before a presentation
    /// tick). The frame-loop methods above are the normal interface.
    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// The paced animation loop of the acceptance criteria: for each frame
    /// `0..frames`, attach + damage + commit, then **block until that
    /// commit's `frame_done` arrives** before rendering the next frame —
    /// the shim never runs ahead of the presentation cadence, exactly as a
    /// real shim fans `frame_done` out to its app's `wl_surface.frame`
    /// callbacks (PRD Doc 2 §4.4). Also collects each attach's
    /// `buffer_done`, asserting the exactly-once, attach-order contract.
    pub fn run_paced_animation(&mut self, frames: u32) -> Result<AnimationStats, MockShimError> {
        let mut stats = AnimationStats::default();
        for n in 0..frames {
            let buffer_id = self.attach_frame(n)?;
            if self.push_trees {
                let tree = if self.bad_tree_at == Some(n) {
                    cyclic_tree()
                } else if self.list_trees {
                    list_tree(n)
                } else {
                    synthetic_tree(n)
                };
                self.push_tree(&tree)?;
                self.mark_described()?;
            }
            self.commit()?;
            let mut frame_done = false;
            let mut buffer_done = false;
            while !(frame_done && buffer_done) {
                match self.next_surface_event()? {
                    SurfaceEvent::FrameDone { time_ms } => {
                        frame_done = true;
                        stats.frame_done_times.push(time_ms);
                    }
                    SurfaceEvent::BufferDone {
                        buffer_id: id,
                        status,
                    } => {
                        debug_assert_eq!(
                            id, buffer_id,
                            "buffer_done must return the cookie of this frame's attach"
                        );
                        buffer_done = true;
                        stats.buffer_dones.push((id, status));
                    }
                }
            }
            stats.frames_rendered = n + 1;
        }
        Ok(stats)
    }
}

/// What [`MockShim::send_heavy_trees`] does with its trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeavyTrees {
    /// Push this many on one surface, each replacing the one before, and
    /// commit none.
    Staged(u32),
    /// Create this many surfaces and push one tree on each, never committed.
    Surfaces(u32),
    /// Push and commit, over and over, waiting for nothing.
    Commits,
}

/// How many threads [`MockShim::flood`] writes from.
const FLOOD_WRITERS: usize = 4;

/// What [`MockShim::flood`] floods the core with. Every message is legal on
/// its own; only the amount is hostile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flood {
    /// `damage`: the core folds it into a bounded hint, so this never breaks
    /// a rule and lasts until the core exits.
    Damage,
    /// `commit` without waiting for `frame_done`: every one obliges the core
    /// to answer, so this breaches its cap on unanswered commits.
    Commit,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_deterministic_and_pairwise_distinct() {
        let a = frame_rgba(3, 16, 8);
        assert_eq!(a, frame_rgba(3, 16, 8), "generator must be pure");
        let b = frame_rgba(4, 16, 8);
        // Every pixel differs between consecutive frames: a torn mix of two
        // frames can therefore never equal either generator output.
        for (pa, pb) in a
            .chunks_exact(BYTES_PER_PIXEL)
            .zip(b.chunks_exact(BYTES_PER_PIXEL))
        {
            assert_ne!(pa[0], pb[0], "R channel must depend on the frame index");
        }
    }

    #[test]
    fn button_tree_is_the_schema_pages_worked_example() {
        // docs/protocol/12-semantic-nodes.md, "one button named "OK" at
        // (10, 20), 80 x 30 (70 bytes)".
        let expected: [u8; 70] = [
            0x56, 0x54, 0x52, 0x45, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, //
            0x32, 0, 0, 0, //
            1, 0, 0, 0, 0x12, 0, 0, 0, 1, 0, 0, 0, //
            0x0a, 0, 0, 0, 0x14, 0, 0, 0, 0x50, 0, 0, 0, 0x1e, 0, 0, 0, //
            0, 0, 0, 0, 0, 0, 0, 0, //
            1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0x4f, 0x4b,
        ];
        assert_eq!(button_tree("OK"), expected);
        assert_ne!(synthetic_tree(0), synthetic_tree(1));
    }

    #[test]
    fn list_tree_renumbers_keep_and_carries_its_frames_item() {
        use vitrin_protocol::generated::vitrin_view::NodeProperty;
        use vitrin_protocol::tree::Tree;
        for n in 0..6 {
            let tree = Tree::decode(&list_tree(n)).expect("a well-formed payload");
            let name = |id: u32| tree.nodes[&id].properties[&NodeProperty::Name.to_wire()].clone();
            let keep = 2 + n % 3;
            assert_eq!(name(keep), b"keep", "frame {n}");
            assert_eq!(name(keep + 1), format!("item {n}").into_bytes());
            assert_eq!(tree.nodes.len() as u32, keep + 1);
        }
    }

    #[test]
    fn wide_tree_is_a_well_formed_payload_of_that_many_nodes() {
        use vitrin_protocol::tree::Tree;
        for count in [1, 2, 500] {
            let tree = Tree::decode(&wide_tree(count, 64, 48)).expect("a well-formed payload");
            assert_eq!(tree.nodes.len() as u32, count);
            assert_eq!(tree.nodes[&1].children.len() as u32, count - 1);
        }
    }

    #[test]
    fn xrgb_conversion_swizzles_and_pins_padding() {
        assert_eq!(
            rgba_to_xrgb8888(&[0x11, 0x22, 0x33, 0x44]),
            [0x33, 0x22, 0x11, 0xff]
        );
        let n = 7;
        let rgba = frame_rgba(n, 4, 4);
        let xrgb = frame_xrgb8888(n, 4, 4);
        for (s, d) in rgba
            .chunks_exact(BYTES_PER_PIXEL)
            .zip(xrgb.chunks_exact(BYTES_PER_PIXEL))
        {
            assert_eq!([d[2], d[1], d[0]], [s[0], s[1], s[2]]);
            assert_eq!(d[3], 0xff);
        }
    }
}
