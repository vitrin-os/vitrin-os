// SPDX-License-Identifier: Apache-2.0
//! `cargo xtask semantic-map --check` -- the P2.1.1 mapping-table lint and the
//! AccessKit pin-drift check.
//!
//! # What it holds
//!
//! The semantic node schema is AccessKit's node model, pinned to one exact
//! crate version (`docs/protocol/12-semantic-nodes.md`). The checked-in table
//! `protocol/accesskit-map.txt` maps every role and every state of that version
//! to exactly one `vitrin_view.node_role` / `vitrin_view.node_state` entry, or
//! names it on an `unmapped` line with a reason. This gate fails when:
//!
//! * an AccessKit entry of the pinned version is in neither set (the issue's
//!   acceptance criterion: no entry may be silently absent from both), or in
//!   both, or twice;
//! * a line names an AccessKit entry the pinned version does not have -- the
//!   table describes a version it is not pinned to;
//! * a mapping target is not an entry of the IDL enum it names, or targets
//!   the Vitrin extension namespace (values 0x8000 and up), which is by
//!   definition what AccessKit does not carry;
//! * an IDL entry in the AccessKit-derived range (below 0x8000) is the target
//!   of no line -- a Vitrin value no AccessKit entry produces belongs in the
//!   extension namespace, not in the derived range;
//! * the pin disagrees between the table, `crates/xtask/Cargo.toml` and
//!   `Cargo.lock`.
//!
//! # The pin is checked against the crate, not against a copy of it
//!
//! xtask depends on `accesskit` at exactly the pinned version, so `Cargo.lock`
//! pins it by checksum and Cargo fetches the real source. This module asks
//! `cargo metadata` where that source is and reads the enums out of the crate's
//! own `src/lib.rs`. Nothing here restates AccessKit's vocabulary, so a pin
//! bump that adds a role turns this gate red until the table and the IDL grow
//! with it.
//!
//! # What counts as an AccessKit "state"
//!
//! AccessKit has no state enum. Its states are spread over five places, and
//! this module reads each from the source: every variant of the private
//! `Flag` enum (the boolean node flags); every variant of `Toggled` and of
//! `Invalid` (the two state-valued properties); both values of every property
//! declared through `bool_property_methods!` (the `Option<bool>` states,
//! `Expanded` and `Selected` in 0.25.2); and `TreeUpdate::focus`, which is
//! where AccessKit keeps focus. A new place AccessKit grows states in is a
//! change this parser has to learn, and the page says so.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Context, Result};

/// The mapping table, relative to the workspace root.
const MAP_PATH: &str = "protocol/accesskit-map.txt";
/// The IDL, relative to the workspace root.
const XML_PATH: &str = "protocol/vitrin-v0.xml";
/// xtask's manifest, which carries the exact-version dependency.
const XTASK_MANIFEST: &str = "crates/xtask/Cargo.toml";
/// The interface that owns the two schema enums.
const INTERFACE: &str = "vitrin_view";
/// The first value of the Vitrin extension namespace.
const EXTENSION_BASE: u32 = 0x8000;

/// The parsed mapping table.
#[derive(Debug, Default)]
pub struct Map {
    pub pin: Option<String>,
    /// AccessKit role variant -> node_role entry, with the line it came from.
    pub roles: Vec<(String, String, usize)>,
    /// State source key -> node_state entry, with the line it came from.
    pub states: Vec<(String, String, usize)>,
    /// Unmapped source key (a `role:` key for a role), with the line.
    pub unmapped: Vec<(String, usize)>,
}

/// Parses `protocol/accesskit-map.txt`.
pub fn parse_map(text: &str) -> Result<Map> {
    let mut map = Map::default();
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let kind = words.next().unwrap_or_default();
        match kind {
            "pin" => {
                let (Some("accesskit"), Some(v), None) = (words.next(), words.next(), words.next())
                else {
                    bail!("{MAP_PATH}:{n}: expected `pin accesskit <exact version>`");
                };
                if map.pin.replace(v.to_string()).is_some() {
                    bail!("{MAP_PATH}:{n}: a second `pin` line");
                }
            }
            "role" | "state" => {
                let (Some(src), Some(dst), None) = (words.next(), words.next(), words.next())
                else {
                    bail!("{MAP_PATH}:{n}: expected `{kind} <source> <entry>`");
                };
                let row = (src.to_string(), dst.to_string(), n);
                if kind == "role" {
                    map.roles.push(row);
                } else {
                    map.states.push(row);
                }
            }
            "unmapped" => {
                let Some(src) = words.next() else {
                    bail!("{MAP_PATH}:{n}: expected `unmapped <source> <reason>`");
                };
                if words.next().is_none() {
                    bail!(
                        "{MAP_PATH}:{n}: `unmapped {src}` gives no reason; an unmapped entry \
                         is a decision, and the table is where it is explained"
                    );
                }
                map.unmapped.push((src.to_string(), n));
            }
            other => bail!("{MAP_PATH}:{n}: unknown line kind `{other}`"),
        }
    }
    Ok(map)
}

/// The vocabulary of one AccessKit version, read from its `src/lib.rs`.
#[derive(Debug, Default)]
pub struct AccessKit {
    pub roles: Vec<String>,
    /// State source keys, as the table spells them.
    pub states: Vec<String>,
}

/// Returns the body between the braces of the first item that `start` opens.
fn braced<'a>(src: &'a str, start: &str) -> Result<&'a str> {
    let at = src
        .find(start)
        .ok_or_else(|| anyhow!("the AccessKit source has no `{start}`"))?;
    let open = at
        + src[at..]
            .find('{')
            .ok_or_else(|| anyhow!("no `{{` after `{start}`"))?;
    let mut depth = 0usize;
    for (k, c) in src[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(&src[open + 1..open + k]);
                }
            }
            _ => {}
        }
    }
    bail!("unbalanced braces after `{start}`")
}

/// The variant names of an enum body: comments and attributes skipped.
fn variants(body: &str) -> Vec<String> {
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with('#'))
        .filter_map(|l| {
            let name: String = l
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            name.starts_with(|c: char| c.is_ascii_uppercase())
                .then_some(name)
        })
        .collect()
}

/// Reads the roles and states out of an AccessKit `src/lib.rs`.
pub fn read_accesskit(src: &str) -> Result<AccessKit> {
    let roles = variants(braced(src, "pub enum Role {")?);
    let mut states = Vec::new();
    for flag in variants(braced(src, "\nenum Flag {")?) {
        states.push(format!("flag:{flag}"));
    }
    for v in variants(braced(src, "pub enum Toggled {")?) {
        states.push(format!("toggled:{v}"));
    }
    for v in variants(braced(src, "pub enum Invalid {")?) {
        states.push(format!("invalid:{v}"));
    }
    // The invocation, not the `macro_rules!` definition: it opens a line.
    let bools = braced(src, "\nbool_property_methods! {")?;
    for line in bools.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix('(') {
            let prop: String = rest
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            states.push(format!("bool:{prop}:false"));
            states.push(format!("bool:{prop}:true"));
        }
    }
    let tree_update = braced(src, "pub struct TreeUpdate {")?;
    if !tree_update.contains("pub focus: NodeId") {
        bail!("AccessKit's TreeUpdate no longer has `pub focus: NodeId`; `tree:focus` moved");
    }
    states.push("tree:focus".to_string());
    if roles.is_empty() || states.len() < 4 {
        bail!("the AccessKit source parsed to almost nothing; the parser is out of date");
    }
    Ok(AccessKit { roles, states })
}

/// Checks a parsed table against an AccessKit vocabulary and the IDL's two
/// enums (entry name -> value). Returns every failure, not the first.
pub fn check_map(
    map: &Map,
    ak: &AccessKit,
    node_role: &BTreeMap<String, u32>,
    node_state: &BTreeMap<String, u32>,
) -> Vec<String> {
    let mut failures = Vec::new();

    // Every AccessKit entry exactly once across mapped and unmapped.
    let mut seen: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (src, _, n) in &map.roles {
        seen.entry(format!("role:{src}")).or_default().push(*n);
    }
    for (src, _, n) in &map.states {
        seen.entry(src.clone()).or_default().push(*n);
    }
    for (src, n) in &map.unmapped {
        seen.entry(src.clone()).or_default().push(*n);
    }
    let known: BTreeSet<String> = ak
        .roles
        .iter()
        .map(|r| format!("role:{r}"))
        .chain(ak.states.iter().cloned())
        .collect();
    for key in &known {
        match seen.get(key).map(Vec::len) {
            None => failures.push(format!(
                "{MAP_PATH}: AccessKit's `{key}` is neither mapped nor unmapped"
            )),
            Some(1) => {}
            Some(_) => failures.push(format!(
                "{MAP_PATH}: AccessKit's `{key}` appears on lines {:?}; it must appear once",
                seen[key]
            )),
        }
    }
    for (key, lines) in &seen {
        if !known.contains(key) {
            failures.push(format!(
                "{MAP_PATH}:{}: `{key}` is not an entry of the pinned AccessKit version",
                lines[0]
            ));
        }
    }

    // Targets exist, sit in the derived range, and cover it.
    for (rows, idl, which) in [
        (&map.roles, node_role, "node_role"),
        (&map.states, node_state, "node_state"),
    ] {
        let mut targeted = BTreeSet::new();
        for (src, dst, n) in rows {
            match idl.get(dst) {
                None => failures.push(format!(
                    "{MAP_PATH}:{n}: `{src}` maps to `{dst}`, which is not an entry of \
                     {INTERFACE}.{which} in {XML_PATH}"
                )),
                Some(v) if *v >= EXTENSION_BASE => failures.push(format!(
                    "{MAP_PATH}:{n}: `{src}` maps to `{dst}` ({v:#x}), in the Vitrin extension \
                     namespace, which holds only what AccessKit does not carry"
                )),
                Some(_) => {
                    targeted.insert(dst.as_str());
                }
            }
        }
        for (name, v) in idl {
            if *v < EXTENSION_BASE && !targeted.contains(name.as_str()) {
                failures.push(format!(
                    "{XML_PATH}: {INTERFACE}.{which}.{name} ({v}) is in the AccessKit-derived \
                     range and no line of {MAP_PATH} maps to it; a value AccessKit does not \
                     produce belongs at {EXTENSION_BASE:#x} or above"
                ));
            }
        }
    }
    failures
}

/// The exact-version requirement on `accesskit` in xtask's manifest.
fn manifest_pin(manifest: &str) -> Option<String> {
    let line = manifest
        .lines()
        .find(|l| l.trim_start().starts_with("accesskit ="))?;
    let at = line.find("\"=")? + 2;
    let end = at + line[at..].find('"')?;
    Some(line[at..end].to_string())
}

/// The locked version of `accesskit` in `Cargo.lock`.
fn lock_version(lock: &str) -> Option<String> {
    let needle = "\nname = \"accesskit\"\nversion = \"";
    let at = lock.find(needle)? + needle.len();
    let end = at + lock[at..].find('"')?;
    Some(lock[at..end].to_string())
}

/// Where Cargo keeps the pinned crate's source, from `cargo metadata`.
fn accesskit_lib(root: &Path, pin: &str) -> Result<PathBuf> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(root)
        .output()
        .context("running `cargo metadata`")?;
    if !out.status.success() {
        bail!(
            "`cargo metadata --locked` failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let json = String::from_utf8(out.stdout).context("cargo metadata is not UTF-8")?;
    let needle = format!("\"name\":\"accesskit\",\"version\":\"{pin}\"");
    let at = json
        .find(&needle)
        .ok_or_else(|| anyhow!("`cargo metadata` lists no accesskit {pin}"))?;
    let key = "\"manifest_path\":\"";
    let mp = at
        + json[at..]
            .find(key)
            .ok_or_else(|| anyhow!("no manifest_path"))?
        + key.len();
    let end = mp
        + json[mp..]
            .find('"')
            .ok_or_else(|| anyhow!("unterminated manifest_path"))?;
    let manifest = PathBuf::from(&json[mp..end]);
    let lib = manifest
        .parent()
        .ok_or_else(|| anyhow!("manifest_path has no parent"))?
        .join("src/lib.rs");
    Ok(lib)
}

/// The names and values of one enum on [`INTERFACE`].
fn idl_enum(protocol: &vitrin_scanner::ir::Protocol, name: &str) -> Result<BTreeMap<String, u32>> {
    let iface = protocol
        .interfaces
        .iter()
        .find(|i| i.name == INTERFACE)
        .ok_or_else(|| anyhow!("{XML_PATH} has no interface `{INTERFACE}`"))?;
    let def = iface
        .enum_def(name)
        .ok_or_else(|| anyhow!("{XML_PATH}: `{INTERFACE}` has no enum `{name}`"))?;
    Ok(def
        .entries
        .iter()
        .map(|e| (e.name.clone(), e.value))
        .collect())
}

/// `cargo xtask semantic-map --check`.
pub fn check(root: &Path) -> Result<String> {
    let map_text = std::fs::read_to_string(root.join(MAP_PATH))
        .with_context(|| format!("reading {MAP_PATH}"))?;
    let map = parse_map(&map_text)?;
    let pin = map
        .pin
        .clone()
        .ok_or_else(|| anyhow!("{MAP_PATH} has no `pin accesskit <version>` line"))?;

    let mut failures = Vec::new();
    let manifest = std::fs::read_to_string(root.join(XTASK_MANIFEST))?;
    match manifest_pin(&manifest) {
        Some(v) if v == pin => {}
        other => failures.push(format!(
            "{XTASK_MANIFEST}: accesskit is required as {other:?}, but {MAP_PATH} pins {pin}; \
             the dependency must be `\"={pin}\"`"
        )),
    }
    let lock = std::fs::read_to_string(root.join("Cargo.lock"))?;
    match lock_version(&lock) {
        Some(v) if v == pin => {}
        other => failures.push(format!(
            "Cargo.lock: accesskit is locked at {other:?}, but {MAP_PATH} pins {pin}"
        )),
    }
    if !failures.is_empty() {
        bail!(
            "semantic-map: the pin disagrees:\n  {}",
            failures.join("\n  ")
        );
    }

    let lib = accesskit_lib(root, &pin)?;
    let src =
        std::fs::read_to_string(&lib).with_context(|| format!("reading {}", lib.display()))?;
    let ak = read_accesskit(&src)?;

    let xml = std::fs::read_to_string(root.join(XML_PATH))?;
    let protocol = vitrin_scanner::parse::parse(&xml).context("parsing the IDL")?;
    let node_role = idl_enum(&protocol, "node_role")?;
    let node_state = idl_enum(&protocol, "node_state")?;

    let failures = check_map(&map, &ak, &node_role, &node_state);
    if !failures.is_empty() {
        bail!(
            "semantic-map: {} failure(s):\n  {}",
            failures.len(),
            failures.join("\n  ")
        );
    }
    let mut report = String::new();
    let _ = write!(
        report,
        "semantic-map: accesskit {pin}: {} roles and {} states, {} mapped and {} unmapped; \
         {} node_role and {} node_state entries",
        ak.roles.len(),
        ak.states.len(),
        map.roles.len() + map.states.len(),
        map.unmapped.len(),
        node_role.len(),
        node_state.len(),
    );
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"
pub enum Role {
    #[default]
    Unknown,
    /// a doc line
    Button,
}
#[repr(u8)]
enum Flag {
    Hidden,
    Italic,
}
pub enum Toggled {
    False,
    True,
}
pub enum Invalid {
    True,
}
macro_rules! bool_property_methods {
    ($($(#[$doc:meta])* ($id:ident, $getter:ident)),+) => {}
}
bool_property_methods! {
    /// doc
    (Expanded, is_expanded, set_expanded, clear_expanded)
}
pub struct TreeUpdate {
    pub nodes: Vec<(NodeId, Node)>,
    pub focus: NodeId,
}
"#;

    fn idl(pairs: &[(&str, u32)]) -> BTreeMap<String, u32> {
        pairs.iter().map(|(n, v)| (n.to_string(), *v)).collect()
    }

    fn fixture() -> (AccessKit, BTreeMap<String, u32>, BTreeMap<String, u32>) {
        let ak = read_accesskit(SRC).expect("parses");
        let roles = idl(&[("unknown", 0), ("button", 1)]);
        let states = idl(&[
            ("focused", 0),
            ("hidden", 1),
            ("checkable", 2),
            ("checked", 3),
            ("invalid", 4),
            ("expandable", 5),
            ("expanded", 6),
            ("in_transition", 0x8000),
        ]);
        (ak, roles, states)
    }

    const GOOD: &str = "pin accesskit 9.9.9
role Unknown unknown
role Button button
state flag:Hidden hidden
unmapped flag:Italic text style
state toggled:False checkable
state toggled:True checked
state invalid:True invalid
state bool:Expanded:false expandable
state bool:Expanded:true expanded
state tree:focus focused
";

    #[test]
    fn reads_every_place_accesskit_keeps_a_state() {
        let ak = read_accesskit(SRC).expect("parses");
        assert_eq!(ak.roles, ["Unknown", "Button"]);
        assert_eq!(
            ak.states,
            [
                "flag:Hidden",
                "flag:Italic",
                "toggled:False",
                "toggled:True",
                "invalid:True",
                "bool:Expanded:false",
                "bool:Expanded:true",
                "tree:focus"
            ]
        );
    }

    #[test]
    fn a_complete_table_is_green() {
        let (ak, r, s) = fixture();
        let map = parse_map(GOOD).expect("parses");
        assert_eq!(check_map(&map, &ak, &r, &s), Vec::<String>::new());
    }

    #[test]
    fn an_entry_in_neither_set_is_red() {
        let (ak, r, s) = fixture();
        let map = parse_map(&GOOD.replace("unmapped flag:Italic text style\n", "")).unwrap();
        let f = check_map(&map, &ak, &r, &s);
        assert!(
            f.iter()
                .any(|m| m.contains("`flag:Italic` is neither mapped nor unmapped")),
            "{f:?}"
        );
    }

    #[test]
    fn an_entry_in_both_sets_is_red() {
        let (ak, r, s) = fixture();
        let map = parse_map(&format!("{GOOD}unmapped flag:Hidden no\n")).unwrap();
        let f = check_map(&map, &ak, &r, &s);
        assert!(
            f.iter()
                .any(|m| m.contains("`flag:Hidden` appears on lines")),
            "{f:?}"
        );
    }

    #[test]
    fn a_line_for_an_entry_the_pin_lacks_is_red() {
        let (ak, r, s) = fixture();
        let map = parse_map(&format!("{GOOD}role Slider button\n")).unwrap();
        let f = check_map(&map, &ak, &r, &s);
        assert!(
            f.iter()
                .any(|m| m.contains("`role:Slider` is not an entry")),
            "{f:?}"
        );
    }

    #[test]
    fn a_target_outside_the_idl_or_in_the_extension_range_is_red() {
        let (ak, r, s) = fixture();
        let map =
            parse_map(&GOOD.replace("state flag:Hidden hidden", "state flag:Hidden gone")).unwrap();
        let f = check_map(&map, &ak, &r, &s);
        assert!(
            f.iter().any(|m| m.contains("which is not an entry")),
            "{f:?}"
        );
        let map = parse_map(&GOOD.replace(
            "state flag:Hidden hidden",
            "state flag:Hidden in_transition",
        ))
        .unwrap();
        let f = check_map(&map, &ak, &r, &s);
        assert!(f.iter().any(|m| m.contains("extension namespace")), "{f:?}");
    }

    #[test]
    fn a_derived_value_nothing_maps_to_is_red() {
        let (ak, r, mut s) = fixture();
        s.insert("orphan".to_string(), 7);
        let map = parse_map(GOOD).unwrap();
        let f = check_map(&map, &ak, &r, &s);
        assert!(
            f.iter().any(|m| m.contains("node_state.orphan (7)")),
            "{f:?}"
        );
    }

    #[test]
    fn an_unmapped_line_needs_a_reason() {
        assert!(parse_map("unmapped flag:Italic\n").is_err());
    }

    #[test]
    fn the_pin_is_read_from_the_manifest_and_the_lock() {
        let manifest =
            "[dependencies]\naccesskit = { version = \"=0.25.2\", default-features = false }\n";
        assert_eq!(manifest_pin(manifest).as_deref(), Some("0.25.2"));
        let lock = "[[package]]\nname = \"accesskit\"\nversion = \"0.25.2\"\nsource = \"x\"\n";
        assert_eq!(lock_version(lock).as_deref(), Some("0.25.2"));
    }

    /// The checked-in table, against the real pinned crate and the real IDL.
    #[test]
    fn the_checked_in_table_holds() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        check(&root).expect("semantic-map --check");
    }
}
