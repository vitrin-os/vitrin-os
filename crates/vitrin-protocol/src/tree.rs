// SPDX-License-Identifier: Apache-2.0
//! The semantic tree payload: `canonical_v1` full trees and deltas (P2.2.2).
//!
//! `docs/protocol/12-semantic-nodes.md` is normative for both. This module is
//! the reference implementation of the page, written against it: a strict
//! reader and a canonical writer for full trees ("The payload:
//! canonical_v1"), and for deltas ("The delta payload") a strict reader, a
//! canonical writer, an applier and the reference differ.
//!
//! **Every reader fails closed.** A payload that breaks one rule of the page
//! is rejected whole, with a [`TreeError`] naming the rule, and nothing is
//! applied. A delta is never applied "as far as it goes": [`Delta::apply`]
//! builds its result on a copy and returns it only once the result passes
//! every rule a full tree must pass.
//!
//! **What this module does not decide.** Node identity across trees is the
//! core's (E2.2, P2.2.1): a delta names nodes by ids that the core keeps
//! stable from one version of a view's tree to the next, and this module
//! takes them as given. Which reply an observer gets, a delta or a full
//! tree, is the core's too, by the page's enumerated resync triggers; the
//! one trigger that is a property of the bytes is here, as
//! [`delta_is_worth_sending`].
//!
//! No I/O and no dependencies, like the rest of the crate. Property values
//! are kept as opaque bytes, so a property id a reader does not know
//! survives a decode, a diff and an apply unchanged (the page: a reader
//! skips what it does not know, and this reader skips it by not looking
//! inside it).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::generated::vitrin_view::{NodeProperty, NodeRole, NodeState};

/// A payload's size bound, full tree or delta: 16 MiB.
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
/// At most this many nodes in one tree.
pub const MAX_NODES: usize = 65_536;
/// At most this many states on one node.
pub const MAX_STATES: usize = 64;
/// At most this many properties on one node.
pub const MAX_PROPERTIES: usize = 64;
/// Properties of a whole tree: an average of eight a node at [`MAX_NODES`].
/// A property costs its reader far more than its bytes, and the size bound
/// alone would admit millions of empty ones (GHSA-xw4h-mw8h-qx9r).
pub const MAX_TREE_PROPERTIES: usize = 8 * MAX_NODES;
/// A string property's bound, in bytes.
pub const MAX_STRING_BYTES: usize = 4096;
/// A `source_key`'s bound, in bytes; it is never empty.
pub const MAX_SOURCE_KEY_BYTES: usize = 255;

/// `canonical_v1`'s `tree_format` value, repeated in both headers.
pub const FORMAT_CANONICAL_V1: u32 = 1;
/// A full tree's magic: ASCII `VTRE`.
pub const FULL_MAGIC: [u8; 4] = *b"VTRE";
/// A delta's magic: ASCII `VTRD`.
pub const DELTA_MAGIC: [u8; 4] = *b"VTRD";
/// A full tree's header, in bytes.
pub const FULL_HEADER_BYTES: usize = 16;
/// A delta's header, in bytes.
pub const DELTA_HEADER_BYTES: usize = 24;

const HAS_BOUNDS: u32 = 1;
const PATCH_ROLE: u32 = 1;
const PATCH_BOUNDS: u32 = 2;
const PATCH_STATES: u32 = 4;
const PATCH_FIELDS: u32 = PATCH_ROLE | PATCH_BOUNDS | PATCH_STATES;

/// The op kinds, in the order a delta lists and applies them.
const OP_SPLICE: u32 = 1;
const OP_REMOVE: u32 = 2;
const OP_INSERT: u32 = 3;
const OP_PATCH: u32 = 4;

/// A node's rectangle, in the surface's buffer coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// One node: everything a record carries except its id, which is the key it
/// is stored under.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    /// A `node_role` value.
    pub role: u32,
    /// `None` when the record's has-bounds bit is clear.
    pub bounds: Option<Bounds>,
    /// `node_state` values, strictly ascending.
    pub states: Vec<u32>,
    /// Child ids, in document order.
    pub children: Vec<u32>,
    /// Property id to value bytes. Ids a reader does not know are kept, not
    /// interpreted.
    pub properties: BTreeMap<u32, Vec<u8>>,
}

/// One tree: a root and its nodes by id. The empty tree has root `0` and no
/// nodes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub root: u32,
    pub nodes: BTreeMap<u32, Node>,
}

/// The per-node property patch of a [`Op::Patch`]. A field that is `None`
/// (or an empty set) is unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    pub role: Option<u32>,
    /// `Some(None)` clears the bounds; `Some(Some(b))` sets them.
    pub bounds: Option<Option<Bounds>>,
    /// The node's whole new state set, strictly ascending.
    pub states: Option<Vec<u32>>,
    /// Properties set to a new value, by id.
    pub set: BTreeMap<u32, Vec<u8>>,
    /// Properties removed, by id.
    pub unset: BTreeSet<u32>,
}

impl Patch {
    fn is_empty(&self) -> bool {
        self.role.is_none()
            && self.bounds.is_none()
            && self.states.is_none()
            && self.set.is_empty()
            && self.unset.is_empty()
    }
}

/// One op of a delta. The variants are declared in the order a delta lists
/// them, which is also the order it applies them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Replace `delete` children of `parent`, starting at `index`, with
    /// `insert`. How a node is attached, detached, reordered or reparented.
    Splice {
        parent: u32,
        index: u32,
        delete: u32,
        insert: Vec<u32>,
    },
    /// Remove a detached node and its whole subtree.
    Remove { id: u32 },
    /// Add a node the base tree does not have, with its full record.
    Insert { id: u32, node: Node },
    /// Change a node of the base tree in place.
    Patch { id: u32, patch: Patch },
}

impl Op {
    fn kind(&self) -> u32 {
        match self {
            Op::Splice { .. } => OP_SPLICE,
            Op::Remove { .. } => OP_REMOVE,
            Op::Insert { .. } => OP_INSERT,
            Op::Patch { .. } => OP_PATCH,
        }
    }

    fn key(&self) -> u32 {
        match self {
            Op::Splice { parent, .. } => *parent,
            Op::Remove { id } | Op::Insert { id, .. } | Op::Patch { id, .. } => *id,
        }
    }
}

/// A delta: what turns the tree at `base_version` into the tree at
/// `version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delta {
    /// The version the delta applies to: the `since_version` it answers.
    pub base_version: u32,
    /// The version the result is: `tree_ready.version`.
    pub version: u32,
    /// The result's root id; `0` if and only if the result is empty.
    pub root: u32,
    /// In canonical order: by kind (splice, remove, insert, patch), then
    /// by strictly ascending key (the parent for a splice, the node id for
    /// the rest).
    pub ops: Vec<Op>,
}

/// Why a payload was rejected, or a delta refused to apply. Each variant is
/// one rule of `docs/protocol/12-semantic-nodes.md`, so a failing test says
/// which.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeError {
    /// Over [`MAX_PAYLOAD_BYTES`].
    TooLarge(usize),
    /// The payload ended inside a field.
    Truncated,
    /// Bytes left over after everything the header accounts for.
    TrailingBytes,
    /// Neither `VTRE` nor `VTRD`, or the one the caller did not ask for.
    BadMagic,
    /// The header's format is not `canonical_v1`.
    BadFormat(u32),
    /// A record's or op's length field disagrees with its fields.
    LengthMismatch { id: u32 },
    /// A node id is zero, or records are not in strictly ascending id order.
    IdOrder { id: u32 },
    /// A role that is not a `node_role` entry.
    BadRole { id: u32, role: u32 },
    /// A record-flags bit other than has-bounds, or bounds without it.
    RecordFlags { id: u32 },
    /// States not strictly ascending, or one that is not a `node_state` entry.
    BadStates { id: u32 },
    /// Properties not strictly ascending, or a known one with a bad value.
    BadProperties { id: u32 },
    /// More than [`MAX_STATES`] states or [`MAX_PROPERTIES`] properties.
    NodeBounds { id: u32 },
    /// More than [`MAX_NODES`] nodes.
    TooManyNodes,
    /// More than [`MAX_TREE_PROPERTIES`] properties in the whole tree.
    TooManyProperties,
    /// `root` is not a record, is a child, or is `0` beside records.
    Root { root: u32 },
    /// A child id that names no node.
    DanglingChild { parent: u32, child: u32 },
    /// A node listed as a child other than exactly once (twice, or never
    /// while not the root).
    Parentage { id: u32 },
    /// A node the root does not reach: a cycle, cut off from the tree.
    Unreachable { id: u32 },
    /// The delta's base is not the version the reader holds.
    BaseVersion { held: u32, base: u32 },
    /// `base_version` is `0`, `version` is below it, or equal with ops.
    VersionOrder,
    /// An op kind this format does not define. Never skipped: skipping a
    /// structural op is exactly a mis-application.
    UnknownOp(u32),
    /// Ops not in canonical order (kind, then strictly ascending key).
    OpOrder,
    /// A splice whose parent is not a node of the base tree, whose range
    /// runs past the list, or that changes nothing.
    BadSplice { parent: u32 },
    /// A remove whose target is not present, or is still some present
    /// node's child.
    BadRemove { id: u32 },
    /// An insert whose id is a node of the base tree. Ids are never
    /// reused: not even for a node this same delta removes.
    IdReuse { id: u32 },
    /// A patch whose target is not present, was inserted by this delta,
    /// changes nothing, sets and unsets one property, or unsets one the
    /// node does not have.
    BadPatch { id: u32 },
}

impl std::fmt::Display for TreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "malformed semantic tree payload: {self:?}")
    }
}

impl std::error::Error for TreeError {}

// --- reading -----------------------------------------------------------------

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], TreeError> {
        let end = self.at.checked_add(n).ok_or(TreeError::Truncated)?;
        let out = self.bytes.get(self.at..end).ok_or(TreeError::Truncated)?;
        self.at = end;
        Ok(out)
    }

    fn u32(&mut self) -> Result<u32, TreeError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Result<i32, TreeError> {
        Ok(self.u32()? as i32)
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.at
    }

    /// A count of `u32`s about to be read, checked against the bytes left so
    /// that a forged count cannot make the reader allocate for it.
    fn count(&mut self) -> Result<usize, TreeError> {
        let n = self.u32()? as usize;
        if n > self.remaining() / 4 {
            return Err(TreeError::Truncated);
        }
        Ok(n)
    }
}

fn check_size(bytes: &[u8]) -> Result<(), TreeError> {
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(TreeError::TooLarge(bytes.len()));
    }
    Ok(())
}

fn check_role(id: u32, role: u32) -> Result<(), TreeError> {
    NodeRole::from_wire(role)
        .map(|_| ())
        .map_err(|_| TreeError::BadRole { id, role })
}

fn check_states(id: u32, states: &[u32]) -> Result<(), TreeError> {
    if states.len() > MAX_STATES {
        return Err(TreeError::NodeBounds { id });
    }
    let ascending = states.windows(2).all(|w| w[0] < w[1]);
    if !ascending || states.iter().any(|&s| NodeState::from_wire(s).is_err()) {
        return Err(TreeError::BadStates { id });
    }
    Ok(())
}

/// A known property's value rule; an unknown id has none (it is skipped).
fn check_property(id: u32, property: u32, value: &[u8]) -> Result<(), TreeError> {
    let ok = match NodeProperty::from_wire(property) {
        Ok(NodeProperty::Name | NodeProperty::Description | NodeProperty::Value) => {
            value.len() <= MAX_STRING_BYTES
                && !value.contains(&0)
                && std::str::from_utf8(value).is_ok()
        }
        Ok(NodeProperty::PositionInSet | NodeProperty::SizeOfSet | NodeProperty::RowCount) => {
            value.len() == 4
        }
        // A node that leaves nothing out has no such property.
        Ok(NodeProperty::ChildrenOmitted) => value.len() == 4 && value != [0; 4],
        Ok(NodeProperty::Confidence) => value.len() == 1,
        Ok(NodeProperty::SourceKey) => (1..=MAX_SOURCE_KEY_BYTES).contains(&value.len()),
        Err(_) => true,
    };
    if ok {
        Ok(())
    } else {
        Err(TreeError::BadProperties { id })
    }
}

fn read_bounds(r: &mut Reader<'_>, id: u32) -> Result<Option<Bounds>, TreeError> {
    let flags = r.u32()?;
    let (x, y, width, height) = (r.i32()?, r.i32()?, r.u32()?, r.u32()?);
    match flags {
        HAS_BOUNDS => Ok(Some(Bounds {
            x,
            y,
            width,
            height,
        })),
        0 if (x, y, width, height) == (0, 0, 0, 0) => Ok(None),
        _ => Err(TreeError::RecordFlags { id }),
    }
}

fn read_u32s(r: &mut Reader<'_>) -> Result<Vec<u32>, TreeError> {
    let n = r.count()?;
    (0..n).map(|_| r.u32()).collect()
}

fn read_states(r: &mut Reader<'_>, id: u32) -> Result<Vec<u32>, TreeError> {
    let states = read_u32s(r)?;
    check_states(id, &states)?;
    Ok(states)
}

/// `count` × (`id`, `len`, `len` bytes), strictly ascending ids.
fn read_properties(r: &mut Reader<'_>, id: u32) -> Result<BTreeMap<u32, Vec<u8>>, TreeError> {
    let n = r.u32()? as usize;
    if n > MAX_PROPERTIES {
        return Err(TreeError::NodeBounds { id });
    }
    let mut out = BTreeMap::new();
    let mut last = None;
    for _ in 0..n {
        let property = r.u32()?;
        let len = r.u32()? as usize;
        let value = r.take(len)?;
        if last.is_some_and(|l| property <= l) {
            return Err(TreeError::BadProperties { id });
        }
        last = Some(property);
        check_property(id, property, value)?;
        out.insert(property, value.to_vec());
    }
    Ok(out)
}

/// The body of a node record after its id: role through properties.
fn read_node_body(r: &mut Reader<'_>, id: u32) -> Result<Node, TreeError> {
    let role = r.u32()?;
    check_role(id, role)?;
    let bounds = read_bounds(r, id)?;
    let states = read_states(r, id)?;
    let children = read_u32s(r)?;
    let properties = read_properties(r, id)?;
    Ok(Node {
        role,
        bounds,
        states,
        children,
        properties,
    })
}

// --- writing -----------------------------------------------------------------

fn put(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_bounds(out: &mut Vec<u8>, bounds: Option<Bounds>) {
    match bounds {
        Some(b) => {
            put(out, HAS_BOUNDS);
            put(out, b.x as u32);
            put(out, b.y as u32);
            put(out, b.width);
            put(out, b.height);
        }
        None => out.extend_from_slice(&[0; 20]),
    }
}

fn put_u32s(out: &mut Vec<u8>, values: &[u32]) {
    put(out, values.len() as u32);
    for &v in values {
        put(out, v);
    }
}

fn put_properties(out: &mut Vec<u8>, properties: &BTreeMap<u32, Vec<u8>>) {
    put(out, properties.len() as u32);
    for (&id, value) in properties {
        put(out, id);
        put(out, value.len() as u32);
        out.extend_from_slice(value);
    }
}

fn put_node_body(out: &mut Vec<u8>, node: &Node) {
    put(out, node.role);
    put_bounds(out, node.bounds);
    put_u32s(out, &node.states);
    put_u32s(out, &node.children);
    put_properties(out, &node.properties);
}

/// Writes `len`, then whatever `body` writes, patching `len` to its size.
fn put_framed(out: &mut Vec<u8>, body: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    put(out, 0);
    body(out);
    let len = (out.len() - at - 4) as u32;
    out[at..at + 4].copy_from_slice(&len.to_le_bytes());
}

// --- full trees ----------------------------------------------------------------

impl Tree {
    /// The empty tree.
    pub fn empty() -> Self {
        Self::default()
    }

    /// The rules a full payload's header holds on its own, checked on the
    /// payload's first bytes before any record is read: the size bound, the
    /// magic, the format and the node bound, in [`Tree::decode`]'s order and
    /// with its errors, because `decode` runs exactly this first. `len` is the
    /// whole payload's length and `header` its start -- at least
    /// [`FULL_HEADER_BYTES`] of it, or as much as there is.
    ///
    /// For a reader whose payload is still in a file, so that one these rules
    /// refuse is refused without being copied in: a payload's length is the
    /// sender's to choose up to the bound, and a header that claims more nodes
    /// than any payload may hold is a refusal that should cost a 16-byte read,
    /// not a 16 MiB one. It returns the node count, which `decode` then holds
    /// the records to.
    pub fn check_header(header: &[u8], len: usize) -> Result<usize, TreeError> {
        if len > MAX_PAYLOAD_BYTES {
            return Err(TreeError::TooLarge(len));
        }
        let mut r = Reader::new(&header[..header.len().min(len)]);
        if r.take(4)? != FULL_MAGIC {
            return Err(TreeError::BadMagic);
        }
        let format = r.u32()?;
        if format != FORMAT_CANONICAL_V1 {
            return Err(TreeError::BadFormat(format));
        }
        let node_count = r.u32()? as usize;
        if node_count > MAX_NODES {
            return Err(TreeError::TooManyNodes);
        }
        Ok(node_count)
    }

    /// Reads a full `canonical_v1` payload, rejecting it unless every rule
    /// of the page holds.
    pub fn decode(bytes: &[u8]) -> Result<Self, TreeError> {
        let node_count = Self::check_header(bytes, bytes.len())?;
        let mut r = Reader::new(bytes);
        r.at = 12;
        let root = r.u32()?;
        let mut nodes = BTreeMap::new();
        let mut last = 0;
        let mut properties = 0;
        for _ in 0..node_count {
            let record_len = r.u32()? as usize;
            let start = r.at;
            let id = r.u32()?;
            if id <= last {
                return Err(TreeError::IdOrder { id });
            }
            last = id;
            let node = read_node_body(&mut r, id)?;
            if r.at - start != record_len {
                return Err(TreeError::LengthMismatch { id });
            }
            properties += node.properties.len();
            if properties > MAX_TREE_PROPERTIES {
                return Err(TreeError::TooManyProperties);
            }
            nodes.insert(id, node);
        }
        if r.remaining() != 0 {
            return Err(TreeError::TrailingBytes);
        }
        let tree = Tree { root, nodes };
        tree.check_shape()?;
        Ok(tree)
    }

    /// The canonical encoding: one tree has exactly one.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(FULL_HEADER_BYTES + 64 * self.nodes.len());
        out.extend_from_slice(&FULL_MAGIC);
        put(&mut out, FORMAT_CANONICAL_V1);
        put(&mut out, self.nodes.len() as u32);
        put(&mut out, self.root);
        for (&id, node) in &self.nodes {
            put_framed(&mut out, |out| {
                put(out, id);
                put_node_body(out, node);
            });
        }
        out
    }

    /// Every rule a full tree must pass: each node's own rules, and the
    /// shape rules (one root, every other node a child exactly once, all of
    /// it reachable). What [`Tree::decode`] checks, for a tree built in
    /// memory.
    pub fn validate(&self) -> Result<(), TreeError> {
        for (&id, node) in &self.nodes {
            if id == 0 {
                return Err(TreeError::IdOrder { id });
            }
            check_node(id, node)?;
        }
        self.check_shape()
    }

    /// Rules 3 and 4 of the page, and the bounds on the whole tree.
    fn check_shape(&self) -> Result<(), TreeError> {
        if self.nodes.len() > MAX_NODES {
            return Err(TreeError::TooManyNodes);
        }
        let properties: usize = self.nodes.values().map(|n| n.properties.len()).sum();
        if properties > MAX_TREE_PROPERTIES {
            return Err(TreeError::TooManyProperties);
        }
        if self.nodes.is_empty() {
            return if self.root == 0 {
                Ok(())
            } else {
                Err(TreeError::Root { root: self.root })
            };
        }
        if !self.nodes.contains_key(&self.root) {
            return Err(TreeError::Root { root: self.root });
        }
        let mut parents: HashMap<u32, u32> = HashMap::with_capacity(self.nodes.len());
        for (&parent, node) in &self.nodes {
            for &child in &node.children {
                if !self.nodes.contains_key(&child) {
                    return Err(TreeError::DanglingChild { parent, child });
                }
                if child == self.root {
                    return Err(TreeError::Root { root: self.root });
                }
                if parents.insert(child, parent).is_some() {
                    return Err(TreeError::Parentage { id: child });
                }
            }
        }
        if let Some((&id, _)) = self
            .nodes
            .iter()
            .find(|(id, _)| **id != self.root && !parents.contains_key(id))
        {
            return Err(TreeError::Parentage { id });
        }
        // Every node but the root has exactly one parent, so the only way to
        // miss one from the root is a cycle cut off from it.
        let mut seen = 0usize;
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            seen += 1;
            stack.extend_from_slice(&self.nodes[&id].children);
        }
        if seen != self.nodes.len() {
            let reached = self.reachable();
            let id = *self
                .nodes
                .keys()
                .find(|id| !reached.contains(id))
                .expect("a node was missed");
            return Err(TreeError::Unreachable { id });
        }
        Ok(())
    }

    fn reachable(&self) -> BTreeSet<u32> {
        let mut seen = BTreeSet::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                if let Some(node) = self.nodes.get(&id) {
                    stack.extend_from_slice(&node.children);
                }
            }
        }
        seen
    }
}

fn check_node(id: u32, node: &Node) -> Result<(), TreeError> {
    check_role(id, node.role)?;
    check_states(id, &node.states)?;
    if node.properties.len() > MAX_PROPERTIES {
        return Err(TreeError::NodeBounds { id });
    }
    for (&property, value) in &node.properties {
        check_property(id, property, value)?;
    }
    Ok(())
}

// --- deltas ----------------------------------------------------------------------

impl Delta {
    /// Reads a delta payload. Checks everything that is a property of the
    /// bytes alone: the header, op order, op lengths and kinds, and each
    /// op's own rules. What depends on the base tree is [`Delta::apply`]'s.
    pub fn decode(bytes: &[u8]) -> Result<Self, TreeError> {
        check_size(bytes)?;
        let mut r = Reader::new(bytes);
        if r.take(4)? != DELTA_MAGIC {
            return Err(TreeError::BadMagic);
        }
        let format = r.u32()?;
        if format != FORMAT_CANONICAL_V1 {
            return Err(TreeError::BadFormat(format));
        }
        let base_version = r.u32()?;
        let version = r.u32()?;
        let root = r.u32()?;
        let op_count = r.u32()?;
        let mut ops = Vec::new();
        for _ in 0..op_count {
            let op_len = r.u32()? as usize;
            let start = r.at;
            let kind = r.u32()?;
            let op = match kind {
                OP_SPLICE => {
                    let parent = r.u32()?;
                    let index = r.u32()?;
                    let delete = r.u32()?;
                    let insert = read_u32s(&mut r)?;
                    Op::Splice {
                        parent,
                        index,
                        delete,
                        insert,
                    }
                }
                OP_REMOVE => Op::Remove { id: r.u32()? },
                OP_INSERT => {
                    let id = r.u32()?;
                    let node = read_node_body(&mut r, id)?;
                    Op::Insert { id, node }
                }
                OP_PATCH => {
                    let id = r.u32()?;
                    let patch = read_patch(&mut r, id)?;
                    Op::Patch { id, patch }
                }
                other => return Err(TreeError::UnknownOp(other)),
            };
            if r.at - start != op_len {
                return Err(TreeError::LengthMismatch { id: op.key() });
            }
            ops.push(op);
        }
        if r.remaining() != 0 {
            return Err(TreeError::TrailingBytes);
        }
        let delta = Delta {
            base_version,
            version,
            root,
            ops,
        };
        delta.check_syntax()?;
        Ok(delta)
    }

    /// The canonical encoding. The ops are written in the order they are
    /// held; [`Delta::check_syntax`] is what says that order is canonical.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&DELTA_MAGIC);
        put(&mut out, FORMAT_CANONICAL_V1);
        put(&mut out, self.base_version);
        put(&mut out, self.version);
        put(&mut out, self.root);
        put(&mut out, self.ops.len() as u32);
        for op in &self.ops {
            put_framed(&mut out, |out| {
                put(out, op.kind());
                match op {
                    Op::Splice {
                        parent,
                        index,
                        delete,
                        insert,
                    } => {
                        put(out, *parent);
                        put(out, *index);
                        put(out, *delete);
                        put_u32s(out, insert);
                    }
                    Op::Remove { id } => put(out, *id),
                    Op::Insert { id, node } => {
                        put(out, *id);
                        put_node_body(out, node);
                    }
                    Op::Patch { id, patch } => {
                        put(out, *id);
                        put_patch(out, patch);
                    }
                }
            });
        }
        out
    }

    /// The rules that hold of a delta whatever its base: versions, op
    /// order, and each op on its own. [`Delta::decode`] runs it; so does
    /// [`Delta::apply`], for a delta built in memory.
    pub fn check_syntax(&self) -> Result<(), TreeError> {
        if self.base_version == 0
            || self.version < self.base_version
            || (self.version == self.base_version && !self.ops.is_empty())
        {
            return Err(TreeError::VersionOrder);
        }
        let mut last: Option<(u32, u32)> = None;
        for op in &self.ops {
            let at = (op.kind(), op.key());
            if at.1 == 0 || last.is_some_and(|l| at <= l) {
                return Err(TreeError::OpOrder);
            }
            last = Some(at);
            match op {
                Op::Splice {
                    parent,
                    delete,
                    insert,
                    ..
                } => {
                    if *delete == 0 && insert.is_empty() || insert.contains(&0) {
                        return Err(TreeError::BadSplice { parent: *parent });
                    }
                }
                Op::Remove { .. } => {}
                Op::Insert { id, node } => check_node(*id, node)?,
                Op::Patch { id, patch } => check_patch(*id, patch)?,
            }
        }
        Ok(())
    }

    /// Applies the delta to `base`, the tree the reader holds at
    /// `held_version`. Returns the result only if every op's rule held and
    /// the result passes every rule a full tree must pass; `base` is never
    /// touched.
    pub fn apply(&self, base: &Tree, held_version: u32) -> Result<Tree, TreeError> {
        if self.base_version != held_version {
            return Err(TreeError::BaseVersion {
                held: held_version,
                base: self.base_version,
            });
        }
        self.check_syntax()?;
        let mut nodes = base.nodes.clone();
        let mut ops = self.ops.iter().peekable();

        // 1. Splices, on child lists of the base tree's nodes. Nothing about
        //    the ids they insert is checked yet: those may be nodes this
        //    delta inserts later, and the final shape check is what catches
        //    a list naming a node that ends up absent or twice.
        while let Some(Op::Splice {
            parent,
            index,
            delete,
            insert,
        }) = ops.peek()
        {
            let node = nodes
                .get_mut(parent)
                .ok_or(TreeError::BadSplice { parent: *parent })?;
            let (index, delete) = (*index as usize, *delete as usize);
            if index
                .checked_add(delete)
                .is_none_or(|end| end > node.children.len())
            {
                return Err(TreeError::BadSplice { parent: *parent });
            }
            node.children
                .splice(index..index + delete, insert.iter().copied());
            ops.next();
        }

        // 2. Removes. A target must be present and no present node's child:
        //    detached, by a splice above or by being the old root. Its whole
        //    subtree goes with it, following the lists as the splices left
        //    them, so a node reparented out of it first survives.
        let mut references: HashMap<u32, u32> = HashMap::new();
        for node in nodes.values() {
            for &child in &node.children {
                *references.entry(child).or_default() += 1;
            }
        }
        while let Some(Op::Remove { id }) = ops.peek() {
            let referenced = references.get(id).is_some_and(|&n| n > 0);
            if !nodes.contains_key(id) || referenced {
                return Err(TreeError::BadRemove { id: *id });
            }
            let mut stack = vec![*id];
            while let Some(gone) = stack.pop() {
                if let Some(node) = nodes.remove(&gone) {
                    for &child in &node.children {
                        if let Some(n) = references.get_mut(&child) {
                            *n -= 1;
                        }
                        stack.push(child);
                    }
                }
            }
            ops.next();
        }

        // 3. Inserts: ids the base tree never had. Not "has no longer":
        //    an id this delta removed is still the base tree's, and giving
        //    it to a new node is the id reuse that turns a stale reference
        //    into a silent mis-binding.
        let mut inserted = BTreeSet::new();
        while let Some(Op::Insert { id, node }) = ops.peek() {
            if base.nodes.contains_key(id) {
                return Err(TreeError::IdReuse { id: *id });
            }
            nodes.insert(*id, node.clone());
            inserted.insert(*id);
            ops.next();
        }

        // 4. Patches, on base nodes still present.
        for op in ops {
            let Op::Patch { id, patch } = op else {
                unreachable!("check_syntax admits only canonical order");
            };
            if inserted.contains(id) {
                return Err(TreeError::BadPatch { id: *id });
            }
            let node = nodes.get_mut(id).ok_or(TreeError::BadPatch { id: *id })?;
            apply_patch(*id, node, patch)?;
        }

        let tree = Tree {
            root: self.root,
            nodes,
        };
        tree.validate()?;
        Ok(tree)
    }
}

fn check_patch(id: u32, patch: &Patch) -> Result<(), TreeError> {
    if patch.is_empty() || patch.set.keys().any(|p| patch.unset.contains(p)) {
        return Err(TreeError::BadPatch { id });
    }
    if let Some(role) = patch.role {
        check_role(id, role)?;
    }
    if let Some(states) = &patch.states {
        check_states(id, states)?;
    }
    if patch.set.len() > MAX_PROPERTIES || patch.unset.len() > MAX_PROPERTIES {
        return Err(TreeError::NodeBounds { id });
    }
    for (&property, value) in &patch.set {
        check_property(id, property, value)?;
    }
    Ok(())
}

fn apply_patch(id: u32, node: &mut Node, patch: &Patch) -> Result<(), TreeError> {
    if let Some(role) = patch.role {
        node.role = role;
    }
    if let Some(bounds) = patch.bounds {
        node.bounds = bounds;
    }
    if let Some(states) = &patch.states {
        node.states.clone_from(states);
    }
    for property in &patch.unset {
        if node.properties.remove(property).is_none() {
            return Err(TreeError::BadPatch { id });
        }
    }
    for (&property, value) in &patch.set {
        node.properties.insert(property, value.clone());
    }
    Ok(())
}

fn read_patch(r: &mut Reader<'_>, id: u32) -> Result<Patch, TreeError> {
    let fields = r.u32()?;
    if fields & !PATCH_FIELDS != 0 {
        return Err(TreeError::BadPatch { id });
    }
    let role = if fields & PATCH_ROLE != 0 {
        Some(r.u32()?)
    } else {
        None
    };
    let bounds = if fields & PATCH_BOUNDS != 0 {
        Some(read_bounds(r, id)?)
    } else {
        None
    };
    let states = if fields & PATCH_STATES != 0 {
        Some(read_u32s(r)?)
    } else {
        None
    };
    let set = read_properties(r, id)?;
    let unset = read_u32s(r)?;
    if unset.windows(2).any(|w| w[0] >= w[1]) {
        return Err(TreeError::BadPatch { id });
    }
    Ok(Patch {
        role,
        bounds,
        states,
        set,
        unset: unset.into_iter().collect(),
    })
}

fn put_patch(out: &mut Vec<u8>, patch: &Patch) {
    let mut fields = 0;
    if patch.role.is_some() {
        fields |= PATCH_ROLE;
    }
    if patch.bounds.is_some() {
        fields |= PATCH_BOUNDS;
    }
    if patch.states.is_some() {
        fields |= PATCH_STATES;
    }
    put(out, fields);
    if let Some(role) = patch.role {
        put(out, role);
    }
    if let Some(bounds) = patch.bounds {
        put_bounds(out, bounds);
    }
    if let Some(states) = &patch.states {
        put_u32s(out, states);
    }
    put_properties(out, &patch.set);
    put(out, patch.unset.len() as u32);
    for &property in &patch.unset {
        put(out, property);
    }
}

// --- the reference differ ------------------------------------------------------

/// The one splice that turns child list `from` into `to`: the common prefix
/// and suffix are kept and the middle replaced. Not minimal for scattered
/// edits, and not meant to be: deterministic, linear, and one op per parent.
fn splice_between(parent: u32, from: &[u32], to: &[u32]) -> Option<Op> {
    if from == to {
        return None;
    }
    let prefix = from.iter().zip(to).take_while(|(a, b)| a == b).count();
    let max_suffix = from.len().min(to.len()) - prefix;
    let suffix = from
        .iter()
        .rev()
        .zip(to.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    Some(Op::Splice {
        parent,
        index: prefix as u32,
        delete: (from.len() - prefix - suffix) as u32,
        insert: to[prefix..to.len() - suffix].to_vec(),
    })
}

fn patch_between(old: &Node, new: &Node) -> Patch {
    let mut patch = Patch {
        role: (old.role != new.role).then_some(new.role),
        bounds: (old.bounds != new.bounds).then_some(new.bounds),
        states: (old.states != new.states).then(|| new.states.clone()),
        ..Patch::default()
    };
    for (&property, value) in &new.properties {
        if old.properties.get(&property) != Some(value) {
            patch.set.insert(property, value.clone());
        }
    }
    for &property in old.properties.keys() {
        if !new.properties.contains_key(&property) {
            patch.unset.insert(property);
        }
    }
    patch
}

/// The reference differ: the canonical delta that turns `old` (held at
/// `base_version`) into `new` (current at `version`). Both trees must be
/// valid and their ids must be the core's stable identities: a node with the
/// same id in both IS the same node.
///
/// - Every node of `old` whose child list must change gets one splice: a
///   surviving node to its list in `new`, a removed node to its list less
///   the nodes that survive elsewhere, so that removing it cannot take them.
/// - The removed nodes that are then detached are removed; the rest of what
///   was removed goes with them.
/// - The nodes `new` adds are inserted whole.
/// - Every surviving node whose own fields changed is patched.
pub fn diff(old: &Tree, new: &Tree, base_version: u32, version: u32) -> Delta {
    let mut ops = Vec::new();
    let mut lists_after_splice: Vec<&[u32]> = Vec::new();
    let mut kept_after_splice: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (&id, node) in &old.nodes {
        let target: Vec<u32> = match new.nodes.get(&id) {
            Some(now) => now.children.clone(),
            None => node
                .children
                .iter()
                .copied()
                .filter(|c| !new.nodes.contains_key(c))
                .collect(),
        };
        if let Some(op) = splice_between(id, &node.children, &target) {
            ops.push(op);
        }
        if new.nodes.contains_key(&id) {
            lists_after_splice.push(&new.nodes[&id].children);
        } else {
            kept_after_splice.insert(id, target);
        }
    }
    let mut attached: BTreeSet<u32> = lists_after_splice
        .iter()
        .flat_map(|l| l.iter().copied())
        .collect();
    attached.extend(kept_after_splice.values().flatten().copied());
    for &id in old.nodes.keys() {
        if !new.nodes.contains_key(&id) && !attached.contains(&id) {
            ops.push(Op::Remove { id });
        }
    }
    for (&id, node) in &new.nodes {
        if !old.nodes.contains_key(&id) {
            ops.push(Op::Insert {
                id,
                node: node.clone(),
            });
        }
    }
    for (&id, now) in &new.nodes {
        if let Some(was) = old.nodes.get(&id) {
            let patch = patch_between(was, now);
            if !patch.is_empty() {
                ops.push(Op::Patch { id, patch });
            }
        }
    }
    Delta {
        base_version,
        version,
        root: new.root,
        ops,
    }
}

/// The one resync trigger that is a property of the bytes (the page's
/// trigger 4): a delta with at least one op is sent only when its encoding
/// is smaller than the full tree's. An empty delta is always worth sending,
/// whatever the tree's size: it is the answer "nothing changed".
pub fn delta_is_worth_sending(delta_bytes: usize, full_bytes: usize, op_count: usize) -> bool {
    op_count == 0 || delta_bytes < full_bytes
}
