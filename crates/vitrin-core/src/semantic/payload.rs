// SPDX-License-Identifier: MPL-2.0
//! A strict `canonical_v1` reader, for the core's node identity (P2.2.1).
//!
//! `docs/protocol/12-semantic-nodes.md`, "The payload: canonical_v1", is
//! normative and this module is written against it: every rule of "What
//! makes a payload well-formed" is checked, and a payload that breaks one is
//! rejected whole with a [`PayloadError`] naming the rule. There is no "best
//! effort": identity built on half a tree would carry ids on evidence the
//! core never checked.
//!
//! **Why the core reads records now.** In E2.1 the core stored and served
//! the payload without parsing it (`semantic/mod.rs` says why). Node
//! identity is the first core work that has to read records: the ids the
//! core will serve are its own, assigned by [`super::identity`] from the
//! records' roles, names and source keys. The reader is here so that
//! decision has something checked to stand on.
//!
//! **Interim.** P2.2.2 writes the reference reader and writer of the same
//! page in `vitrin_protocol::tree` (with deltas). Whichever of the two lands
//! second moves the core onto that one and deletes this file: one grammar,
//! one reader. Until then this one reads only what identity needs, and keeps
//! every property as opaque bytes, so an id it does not know survives
//! untouched.
//!
//! Nothing here is on the serving path yet: the core still serves exactly
//! the bytes a shim committed (P2.1.6). Wiring identity into what observers
//! receive is P2.2.3/P2.2.4's.

#![cfg_attr(not(test), allow(dead_code))]

use std::fmt;

use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole, NodeState};

/// The page's bounds ("Bounds that hold the core's memory, not just a
/// reader's").
pub(crate) const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_NODES: usize = 65_536;
pub(crate) const MAX_STATES: usize = 64;
pub(crate) const MAX_PROPERTIES: usize = 64;
pub(crate) const MAX_STRING_BYTES: usize = 4096;
/// `source_key`'s bound ("The source key").
pub(crate) const MAX_SOURCE_KEY_BYTES: usize = 255;

const MAGIC: [u8; 4] = *b"VTRE";
const FORMAT_CANONICAL_V1: u32 = 1;
const HEADER_BYTES: usize = 16;
const HAS_BOUNDS: u32 = 1;

/// A node's rectangle, in the surface's buffer coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// One record, with its place in the tree resolved to indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    /// The payload's own id: meaningful within this payload only.
    pub id: u32,
    pub role: u32,
    pub bounds: Option<Bounds>,
    pub states: Vec<u32>,
    /// Indices into [`Tree::nodes`], in document order.
    pub children: Vec<usize>,
    /// Index of the parent in [`Tree::nodes`]; `None` for the root.
    pub parent: Option<usize>,
    /// Every property, known or not, in ascending id, as opaque bytes.
    pub properties: Vec<(u32, Vec<u8>)>,
}

impl Node {
    fn property(&self, id: NodeProperty) -> Option<&[u8]> {
        let id = id.to_wire();
        self.properties
            .iter()
            .find(|(p, _)| *p == id)
            .map(|(_, v)| v.as_slice())
    }

    /// `name`'s bytes (valid UTF-8, checked), or `None` when absent.
    pub fn name(&self) -> Option<&[u8]> {
        self.property(NodeProperty::Name)
    }

    pub fn description(&self) -> Option<&[u8]> {
        self.property(NodeProperty::Description)
    }

    pub fn value(&self) -> Option<&[u8]> {
        self.property(NodeProperty::Value)
    }

    pub fn source_key(&self) -> Option<&[u8]> {
        self.property(NodeProperty::SourceKey)
    }
}

/// A decoded, well-formed tree. `nodes` is in record order (ascending id).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tree {
    /// Index of the root in `nodes`; `None` exactly for the empty tree.
    pub root: Option<usize>,
    pub nodes: Vec<Node>,
}

impl Tree {
    /// Indices in depth-first preorder from the root: parents before their
    /// children, siblings in document order.
    pub fn preorder(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<usize> = self.root.into_iter().collect();
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(self.nodes[i].children.iter().rev());
        }
        out
    }
}

/// Which rule a rejected payload broke.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PayloadError {
    TooLarge(usize),
    Truncated(&'static str),
    BadMagic,
    BadFormat(u32),
    TooManyNodes(u32),
    TrailingBytes(usize),
    IdZero,
    IdsNotAscending { id: u32, previous: u32 },
    RecordLength { id: u32, declared: u32, used: usize },
    BadRole { id: u32, role: u32 },
    BadRecordFlags { id: u32, flags: u32 },
    BoundsWithoutFlag { id: u32 },
    TooManyStates { id: u32, count: u32 },
    BadState { id: u32, state: u32 },
    StatesNotAscending { id: u32 },
    TooManyProperties { id: u32, count: u32 },
    PropertiesNotAscending { id: u32 },
    BadString { id: u32, property: u32 },
    BadConfidence { id: u32, len: usize },
    BadSourceKey { id: u32, len: usize },
    BadRoot(u32),
    RootIsAChild(u32),
    UnknownChild { id: u32, child: u32 },
    TwoParents(u32),
    Unreachable(usize),
}

impl fmt::Display for PayloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "malformed canonical_v1 payload: {self:?}")
    }
}

impl std::error::Error for PayloadError {}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn u32(&mut self, what: &'static str) -> Result<u32, PayloadError> {
        let b = self.take(4, what)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn take(&mut self, n: usize, what: &'static str) -> Result<&'a [u8], PayloadError> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.bytes.len())
            .ok_or(PayloadError::Truncated(what))?;
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }
}

/// Decode and check one payload. Fails closed on any broken rule.
pub(crate) fn decode(bytes: &[u8]) -> Result<Tree, PayloadError> {
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(PayloadError::TooLarge(bytes.len()));
    }
    let mut r = Reader { bytes, at: 0 };
    if r.take(4, "magic")? != MAGIC {
        return Err(PayloadError::BadMagic);
    }
    let format = r.u32("format")?;
    if format != FORMAT_CANONICAL_V1 {
        return Err(PayloadError::BadFormat(format));
    }
    let count = r.u32("node_count")?;
    if count as usize > MAX_NODES {
        return Err(PayloadError::TooManyNodes(count));
    }
    let root_id = r.u32("root")?;
    debug_assert_eq!(r.at, HEADER_BYTES);

    let mut nodes: Vec<Node> = Vec::with_capacity(count as usize);
    let mut child_ids: Vec<Vec<u32>> = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let (node, kids) = record(&mut r, nodes.last().map(|n: &Node| n.id))?;
        nodes.push(node);
        child_ids.push(kids);
    }
    if r.at != bytes.len() {
        return Err(PayloadError::TrailingBytes(bytes.len() - r.at));
    }

    // Rules 3 and 4: one tree, rooted at `root`, every record reachable.
    let ids: Vec<u32> = nodes.iter().map(|n| n.id).collect();
    let index_of = |id: u32| ids.binary_search(&id).ok();
    let root = if count == 0 {
        if root_id != 0 {
            return Err(PayloadError::BadRoot(root_id));
        }
        None
    } else {
        Some(index_of(root_id).ok_or(PayloadError::BadRoot(root_id))?)
    };
    let mut resolved: Vec<Vec<usize>> = Vec::with_capacity(nodes.len());
    for (i, kids) in child_ids.iter().enumerate() {
        let mut out = Vec::with_capacity(kids.len());
        for &k in kids {
            let c = index_of(k).ok_or(PayloadError::UnknownChild {
                id: nodes[i].id,
                child: k,
            })?;
            if Some(c) == root {
                return Err(PayloadError::RootIsAChild(k));
            }
            if nodes[c].parent.is_some() {
                return Err(PayloadError::TwoParents(k));
            }
            nodes[c].parent = Some(i);
            out.push(c);
        }
        resolved.push(out);
    }
    for (n, kids) in nodes.iter_mut().zip(resolved) {
        n.children = kids;
    }
    let tree = Tree { root, nodes };
    // Every non-root has exactly one parent now; a cycle is the only way a
    // record can still be off the tree, and the walk from the root finds it.
    let reached = tree.preorder().len();
    if reached != tree.nodes.len() {
        return Err(PayloadError::Unreachable(tree.nodes.len() - reached));
    }
    Ok(tree)
}

fn record(r: &mut Reader<'_>, previous: Option<u32>) -> Result<(Node, Vec<u32>), PayloadError> {
    let declared = r.u32("record_len")?;
    let start = r.at;
    let id = r.u32("id")?;
    if id == 0 {
        return Err(PayloadError::IdZero);
    }
    if let Some(previous) = previous {
        if id <= previous {
            return Err(PayloadError::IdsNotAscending { id, previous });
        }
    }
    let role = r.u32("role")?;
    if NodeRole::from_wire(role).is_err() {
        return Err(PayloadError::BadRole { id, role });
    }
    let flags = r.u32("record_flags")?;
    if flags & !HAS_BOUNDS != 0 {
        return Err(PayloadError::BadRecordFlags { id, flags });
    }
    let x = r.u32("x")? as i32;
    let y = r.u32("y")? as i32;
    let width = r.u32("width")?;
    let height = r.u32("height")?;
    let bounds = if flags & HAS_BOUNDS != 0 {
        Some(Bounds {
            x,
            y,
            width,
            height,
        })
    } else {
        if (x, y, width, height) != (0, 0, 0, 0) {
            return Err(PayloadError::BoundsWithoutFlag { id });
        }
        None
    };

    let state_count = r.u32("state_count")?;
    if state_count as usize > MAX_STATES {
        return Err(PayloadError::TooManyStates {
            id,
            count: state_count,
        });
    }
    let mut states = Vec::with_capacity(state_count as usize);
    for _ in 0..state_count {
        let s = r.u32("state")?;
        if NodeState::from_wire(s).is_err() {
            return Err(PayloadError::BadState { id, state: s });
        }
        if states.last().is_some_and(|&p| s <= p) {
            return Err(PayloadError::StatesNotAscending { id });
        }
        states.push(s);
    }

    let child_count = r.u32("child_count")?;
    // Each child id takes 4 bytes; a count the payload cannot hold is
    // refused before anything is allocated for it.
    if (child_count as usize).saturating_mul(4) > r.bytes.len() - r.at {
        return Err(PayloadError::Truncated("children"));
    }
    let mut kids = Vec::with_capacity(child_count as usize);
    for _ in 0..child_count {
        kids.push(r.u32("child")?);
    }

    let property_count = r.u32("property_count")?;
    if property_count as usize > MAX_PROPERTIES {
        return Err(PayloadError::TooManyProperties {
            id,
            count: property_count,
        });
    }
    let mut properties: Vec<(u32, Vec<u8>)> = Vec::with_capacity(property_count as usize);
    for _ in 0..property_count {
        let pid = r.u32("property id")?;
        if properties.last().is_some_and(|&(p, _)| pid <= p) {
            return Err(PayloadError::PropertiesNotAscending { id });
        }
        let len = r.u32("property length")? as usize;
        let value = r.take(len, "property value")?;
        check_property(id, pid, value)?;
        properties.push((pid, value.to_vec()));
    }

    let used = r.at - start;
    if used != declared as usize {
        return Err(PayloadError::RecordLength { id, declared, used });
    }
    Ok((
        Node {
            id,
            role,
            bounds,
            states,
            children: Vec::new(),
            parent: None,
            properties,
        },
        kids,
    ))
}

fn check_property(id: u32, property: u32, value: &[u8]) -> Result<(), PayloadError> {
    match NodeProperty::from_wire(property) {
        Ok(NodeProperty::Name | NodeProperty::Description | NodeProperty::Value) => {
            if value.len() > MAX_STRING_BYTES
                || value.contains(&0)
                || std::str::from_utf8(value).is_err()
            {
                return Err(PayloadError::BadString { id, property });
            }
        }
        Ok(NodeProperty::Confidence) => {
            if value.len() != 1 {
                return Err(PayloadError::BadConfidence {
                    id,
                    len: value.len(),
                });
            }
        }
        Ok(NodeProperty::SourceKey) => {
            if value.is_empty() || value.len() > MAX_SOURCE_KEY_BYTES {
                return Err(PayloadError::BadSourceKey {
                    id,
                    len: value.len(),
                });
            }
        }
        // An id this reader does not know is skipped, which is how the set
        // grows inside canonical_v1; its bytes are kept, unread.
        Err(_) => {}
    }
    Ok(())
}

/// A canonical_v1 writer, for tests only: the identity tests and the
/// corpus build trees in code and need their bytes. The shim's encoder
/// (`shim/src/a11y_norm.c`) is the producer that matters.
#[cfg(test)]
pub(crate) fn encode(tree: &Tree) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT_CANONICAL_V1.to_le_bytes());
    out.extend_from_slice(&(tree.nodes.len() as u32).to_le_bytes());
    let root = tree.root.map_or(0, |r| tree.nodes[r].id);
    out.extend_from_slice(&root.to_le_bytes());
    for n in &tree.nodes {
        let mut rec = Vec::new();
        let put = |rec: &mut Vec<u8>, v: u32| rec.extend_from_slice(&v.to_le_bytes());
        put(&mut rec, n.id);
        put(&mut rec, n.role);
        put(&mut rec, u32::from(n.bounds.is_some()));
        let b = n.bounds.unwrap_or(Bounds {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        });
        put(&mut rec, b.x as u32);
        put(&mut rec, b.y as u32);
        put(&mut rec, b.width);
        put(&mut rec, b.height);
        put(&mut rec, n.states.len() as u32);
        for &s in &n.states {
            put(&mut rec, s);
        }
        put(&mut rec, n.children.len() as u32);
        for &c in &n.children {
            put(&mut rec, tree.nodes[c].id);
        }
        put(&mut rec, n.properties.len() as u32);
        for (p, v) in &n.properties {
            put(&mut rec, *p);
            put(&mut rec, v.len() as u32);
            rec.extend_from_slice(v);
        }
        out.extend_from_slice(&(rec.len() as u32).to_le_bytes());
        out.extend_from_slice(&rec);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page's second worked example, byte for byte.
    const ONE_BUTTON: [u8; 70] = [
        0x56, 0x54, 0x52, 0x45, 0x01, 0, 0, 0, 0x01, 0, 0, 0, 0x01, 0, 0, 0, // header
        0x32, 0, 0, 0, // record_len 50
        0x01, 0, 0, 0, 0x12, 0, 0, 0, 0x01, 0, 0, 0, // id 1, button, has bounds
        0x0a, 0, 0, 0, 0x14, 0, 0, 0, 0x50, 0, 0, 0, 0x1e, 0, 0, 0, // 10,20 80x30
        0, 0, 0, 0, 0, 0, 0, 0, // no states, no children
        0x01, 0, 0, 0, 0x01, 0, 0, 0, 0x02, 0, 0, 0, b'O', b'K', // name "OK"
    ];

    #[test]
    fn reads_the_pages_worked_examples() {
        let empty = decode(&crate::semantic::EMPTY_TREE).unwrap();
        assert_eq!(empty.root, None);
        assert!(empty.nodes.is_empty());

        let t = decode(&ONE_BUTTON).unwrap();
        assert_eq!(t.root, Some(0));
        let n = &t.nodes[0];
        assert_eq!((n.id, n.role), (1, NodeRole::Button.to_wire()));
        assert_eq!(
            n.bounds,
            Some(Bounds {
                x: 10,
                y: 20,
                width: 80,
                height: 30
            })
        );
        assert_eq!(n.name(), Some(&b"OK"[..]));
        assert_eq!(encode(&t), ONE_BUTTON.to_vec(), "the test writer is canonical");
    }

    fn two_nodes() -> Tree {
        Tree {
            root: Some(0),
            nodes: vec![
                Node {
                    id: 1,
                    role: NodeRole::Window.to_wire(),
                    bounds: None,
                    states: vec![],
                    children: vec![1],
                    parent: None,
                    properties: vec![],
                },
                Node {
                    id: 2,
                    role: NodeRole::Button.to_wire(),
                    bounds: None,
                    states: vec![],
                    children: vec![],
                    parent: Some(0),
                    properties: vec![
                        (NodeProperty::Name.to_wire(), b"Go".to_vec()),
                        (NodeProperty::SourceKey.to_wire(), b":1.4\0/a/7".to_vec()),
                        (0x9999, vec![0xff, 0x00]),
                    ],
                },
            ],
        }
    }

    #[test]
    fn keeps_source_key_and_unknown_properties_and_round_trips() {
        let t = two_nodes();
        let back = decode(&encode(&t)).unwrap();
        assert_eq!(back, t);
        assert_eq!(back.nodes[1].source_key(), Some(&b":1.4\0/a/7"[..]));
    }

    /// One mutation per rule, each must be refused: the reader fails closed.
    #[test]
    fn refuses_every_broken_rule() {
        let good = encode(&two_nodes());
        let mutate = |f: &dyn Fn(&mut Tree)| {
            let mut t = two_nodes();
            f(&mut t);
            encode(&t)
        };
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("truncated", good[..good.len() - 1].to_vec()),
            ("trailing", [good.clone(), vec![0]].concat()),
            ("magic", [b"VTRX".to_vec(), good[4..].to_vec()].concat()),
            ("format", {
                let mut b = good.clone();
                b[4] = 2;
                b
            }),
            ("root not a record", {
                let mut b = good.clone();
                b[12] = 9;
                b
            }),
            ("zero id", mutate(&|t| t.nodes[0].id = 0)),
            ("ids not ascending", mutate(&|t| t.nodes[1].id = 1)),
            ("bad role", mutate(&|t| t.nodes[1].role = 0x7777)),
            (
                "bad state",
                mutate(&|t| t.nodes[1].states = vec![0x7777]),
            ),
            (
                "states not ascending",
                mutate(&|t| {
                    t.nodes[1].states = vec![NodeState::Focused.to_wire(), 0];
                }),
            ),
            (
                "string not utf-8",
                mutate(&|t| t.nodes[1].properties[0].1 = vec![0xc3]),
            ),
            (
                "string with NUL",
                mutate(&|t| t.nodes[1].properties[0].1 = b"a\0b".to_vec()),
            ),
            (
                "empty source key",
                mutate(&|t| t.nodes[1].properties[1].1 = vec![]),
            ),
            (
                "source key over 255",
                mutate(&|t| t.nodes[1].properties[1].1 = vec![1; 256]),
            ),
            (
                "properties not ascending",
                mutate(&|t| t.nodes[1].properties.swap(0, 1)),
            ),
            ("root is a child", mutate(&|t| t.nodes[1].children = vec![0])),
            (
                "two parents",
                mutate(&|t| t.nodes[0].children = vec![1, 1]),
            ),
        ];
        for (what, bytes) in cases {
            assert!(decode(&bytes).is_err(), "{what}: accepted");
        }
        assert!(decode(&good).is_ok());
    }

    #[test]
    fn refuses_a_cycle_off_the_root() {
        // Root 1 alone; 2 and 3 parent each other: each appears in exactly
        // one child list, and neither is reachable.
        let mut t = two_nodes();
        t.nodes[0].children = vec![];
        t.nodes[1].children = vec![2];
        t.nodes.push(Node {
            id: 3,
            role: NodeRole::Button.to_wire(),
            bounds: None,
            states: vec![],
            children: vec![1],
            parent: None,
            properties: vec![],
        });
        assert!(matches!(
            decode(&encode(&t)),
            Err(PayloadError::Unreachable(2))
        ));
    }
}
