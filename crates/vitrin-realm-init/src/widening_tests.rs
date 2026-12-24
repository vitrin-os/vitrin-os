// SPDX-License-Identifier: MPL-2.0
//! The mechanical half of `widening.rs`: a policy that got looser with no row
//! naming it fails here (P2.6.12, issue #336).
//!
//! In the binary half of the crate because `landlock.rs` is; the seccomp table
//! is read through the library.

use std::path::PathBuf;

use vitrin_realm_init::seccomp::{compile, EscapeClass, Insn, Predicate, Row, ROWS};
use vitrin_realm_init::widening::{Loosens, Widening, WIDENINGS, WIDENING_COUNT};
use vitrin_realm_init::{Config, LandlockRequest, TmpfsCaps, LANDLOCK_BUILD_MAX_RUNG};

use crate::landlock;

/// The seccomp deny-list as P2.6.4 shipped it: each row's name, its syscall
/// number, and the values of argument 0 it lets through (none: denied for
/// every argument).
///
/// **Literals on purpose.** Built from `ROWS` this would agree with any edit.
/// It moves only when a policy gets *tighter*, in the commit that tightens it.
const SECCOMP_BEFORE: &[(&str, libc::c_long, &[u32])] = &[
    ("keyctl", libc::SYS_keyctl, &[]),
    ("add_key", libc::SYS_add_key, &[]),
    ("request_key", libc::SYS_request_key, &[]),
    ("io_uring_setup", libc::SYS_io_uring_setup, &[]),
    // AF_UNSPEC, AF_UNIX, AF_INET, AF_INET6, AF_NETLINK.
    ("socket_family", libc::SYS_socket, &[0, 1, 2, 10, 16]),
    ("ptrace", libc::SYS_ptrace, &[]),
    ("perf_event_open", libc::SYS_perf_event_open, &[]),
    ("bpf", libc::SYS_bpf, &[]),
    ("userfaultfd", libc::SYS_userfaultfd, &[]),
    // PER_LINUX and the query form.
    ("personality", libc::SYS_personality, &[0, 0xffff_ffff]),
    ("mbind", libc::SYS_mbind, &[]),
    ("set_mempolicy", libc::SYS_set_mempolicy, &[]),
    ("move_pages", libc::SYS_move_pages, &[]),
];

/// The three `binds`-shaped inputs of [`every_branch_config`].
const APP_DIR: &str = "/nonexistent/app";
const BIND_FILE: &str = "/nonexistent/file";
/// A directory on every Linux host, because `bind_is_file` asks the disk.
const BIND_DIR: &str = "/var";

/// The Landlock grants as P2.6.3 shipped them, for [`every_branch_config`]:
/// path and `LANDLOCK_ACCESS_FS_*` bits. Literals, as above: `0xd` is
/// read, list and execute; `0x177be` is the whole writable set.
const LANDLOCK_BEFORE: &[(&str, u64)] = &[
    ("/usr", 0xd),
    ("/bin", 0xd),
    ("/sbin", 0xd),
    ("/lib", 0xd),
    ("/lib64", 0xd),
    ("/lib32", 0xd),
    ("/libx32", 0xd),
    ("/vitrin/vitrin-shim", 0x5),
    (APP_DIR, 0xd),
    (BIND_FILE, 0x5),
    (BIND_DIR, 0xd),
    ("/etc", 0xc),
    ("/sys", 0xc),
    ("/run/vitrin", 0x177be),
    ("/vitrin/home", 0x177be),
    ("/tmp", 0x177bf),
    ("/dev/shm", 0x177be),
    ("/proc", 0xe),
    ("/dev", 0xe),
    ("/dev/pts", 0x800e),
    ("/dev/dri/renderD128", 0x8006),
];

/// A realm that takes every branch of `landlock::grants`.
fn every_branch_config() -> Config {
    Config {
        schema_version: "test".to_string(),
        realm_id: "realm-0".to_string(),
        inner_uid: 1000,
        inner_gid: 1000,
        runtime_dir: PathBuf::from("/nonexistent/run"),
        storage_dir: PathBuf::from("/nonexistent/storage"),
        shim_source: PathBuf::from("/nonexistent/shim"),
        app_dir: Some(PathBuf::from(APP_DIR)),
        render_nodes: vec![PathBuf::from("/dev/dri/renderD128")],
        binds: vec![PathBuf::from(BIND_FILE), PathBuf::from(BIND_DIR)],
        argv: vec!["/nonexistent/shim".into()],
        caps: TmpfsCaps::DEFAULT,
        landlock: LandlockRequest::Highest,
        egress_port: std::num::NonZeroU16::new(1080),
    }
}

/// The rules a realm at `rung` hands the kernel.
fn shipped_rules(rung: u32) -> Vec<(String, u64)> {
    landlock::rules_for_test(&every_branch_config(), rung)
        .expect("the rules are composed, not enforced")
        .into_iter()
        .map(|(path, rights)| (path.into_string().expect("a UTF-8 path"), rights))
        .collect()
}

fn baseline_grants() -> Vec<(String, u64)> {
    LANDLOCK_BEFORE
        .iter()
        .map(|&(path, rights)| (path.to_string(), rights))
        .collect()
}

/// What the kernel would answer one call with: the shipped program, run by the
/// few classic-BPF instructions `compile` emits.
fn answer(program: &[Insn], arch: u32, nr: u32, arg0: u64) -> u32 {
    let mut at = 0;
    let mut loaded = 0;
    loop {
        let insn = program[at];
        at += 1;
        match insn.code {
            // `struct seccomp_data`: nr, arch, instruction pointer, arguments.
            0x20 => {
                loaded = match insn.k {
                    0 => nr,
                    4 => arch,
                    16 => arg0 as u32,
                    20 => (arg0 >> 32) as u32,
                    k => panic!("the program reads offset {k}, which no row judges"),
                }
            }
            0x15 => at += usize::from(if loaded == insn.k { insn.jt } else { insn.jf }),
            0x35 => at += usize::from(if loaded >= insn.k { insn.jt } else { insn.jf }),
            0x05 => at += insn.k as usize,
            0x06 => return insn.k,
            code => panic!("an instruction `compile` never emitted: {code:#x}"),
        }
    }
}

/// Everything wrong with `rows` and `grants`, given the widenings that were
/// declared. Empty means: exactly the policies above, plus exactly the
/// declared differences.
///
/// A policy that got *tighter* is reported too. Left alone, the copy above
/// would be looser than what ships, and undoing the tightening later would
/// pass in silence.
fn complaints(rows: &[Row], grants: &[(String, u64)], widenings: &[Widening]) -> Vec<String> {
    let mut out = Vec::new();
    let mut used = vec![false; widenings.len()];
    let mut declared = |is: &dyn Fn(Loosens) -> bool| {
        let at = widenings.iter().position(|w| is(w.loosens));
        if let Some(i) = at {
            used[i] = true;
        }
        at.is_some()
    };

    for &(name, nr, before) in SECCOMP_BEFORE {
        // By number and not by name: a renamed row denies what it denied.
        let Some(row) = rows.iter().find(|row| row.nr == nr) else {
            if !declared(&|l| l == Loosens::SyscallRow(name)) {
                out.push(format!(
                    "{name} is no longer denied and no widening names it"
                ));
            }
            continue;
        };
        let now: &[u32] = match row.predicate {
            Predicate::Always => &[],
            Predicate::ArgNotIn { arg: 0, allowed } => allowed,
            Predicate::ArgNotIn { arg, .. } => {
                out.push(format!(
                    "{name} is judged by argument {arg}; it was judged by argument 0"
                ));
                continue;
            }
        };
        for &value in now.iter().filter(|value| !before.contains(value)) {
            if !declared(&|l| l == Loosens::SyscallArgument { row: name, value }) {
                out.push(format!(
                    "{name} lets argument value {value:#x} through and no widening names it"
                ));
            }
        }
        if before.iter().any(|value| !now.contains(value)) {
            out.push(format!("{name} got tighter: move SECCOMP_BEFORE with it"));
        }
    }
    for row in rows {
        if !SECCOMP_BEFORE.iter().any(|&(_, nr, _)| nr == row.nr) {
            out.push(format!(
                "{} is a new row: add it to SECCOMP_BEFORE",
                row.name
            ));
        }
    }

    // A multiset difference, so a second row on a path that already has one is
    // seen, and a changed mask is one row missing and one row extra.
    let mut before = baseline_grants();
    for (path, rights) in grants {
        if let Some(i) = before.iter().position(|b| b == &(path.clone(), *rights)) {
            before.remove(i);
            continue;
        }
        let named = declared(
            &|l| matches!(l, Loosens::PathRights { path: p, rights: r } if p == path && r == *rights),
        );
        if !named {
            out.push(format!(
                "{path} is granted {rights:#x} and no widening names it"
            ));
        }
    }
    for (path, rights) in before {
        out.push(format!(
            "{path} is no longer granted {rights:#x}. A widening adds a row and leaves this one \
             alone; a tightening moves LANDLOCK_BEFORE with it"
        ));
    }

    for (widening, used) in widenings.iter().zip(used) {
        if !used {
            out.push(format!(
                "{} names a widening neither policy has",
                widening.name
            ));
        }
        if widening.why.len() <= 200 {
            out.push(format!("{} does not argue for itself", widening.name));
        }
    }
    out
}

const WHY: &str = "A synthetic argument, long enough to pass for one: the measurement ran a \
                   real app in a realm with the accessibility stack live, the app reached for \
                   this and stopped working without it, and what the realm can now reach is \
                   written here so that a reader can judge the price.";

fn widening(loosens: Loosens) -> Widening {
    Widening {
        name: "synthetic",
        loosens,
        reopens: EscapeClass::CompromisedShim,
        why: WHY,
    }
}

/// **The check.** Red means a policy changed. If it got looser, the way to
/// green is a row in `widening.rs`, never an edit to the copies above.
#[test]
fn neither_policy_is_looser_than_it_was_without_a_named_row() {
    let found = complaints(ROWS, &shipped_rules(LANDLOCK_BUILD_MAX_RUNG), WIDENINGS);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The table is one step before the filter. The program compiled from it
/// answers what the table says, for every syscall number and beyond, and kills
/// a call made through another ABI, whose numbers the table does not know.
#[test]
fn the_compiled_filter_is_no_looser_than_the_table() {
    const KILL: u32 = 0x8000_0000;
    const ALLOW: u32 = 0x7fff_0000;
    const ERRNO: u32 = 0x0005_0000;
    const X86_64: u32 = 0xc000_003e;
    const AARCH64: u32 = 0xc000_00b7;
    const I386: u32 = 0x4000_0003;
    const ARM: u32 = 0x4000_0028;
    let native = if cfg!(target_arch = "x86_64") {
        X86_64
    } else {
        AARCH64
    };
    let program = compile(ROWS).expect("the shipped table compiles");

    let mut args: Vec<u64> = vec![0, 40, u64::MAX];
    for row in ROWS {
        if let Predicate::ArgNotIn { allowed, .. } = row.predicate {
            // Each value let through, and the same value with a high word.
            args.extend(allowed.iter().map(|&v| u64::from(v)));
            args.extend(allowed.iter().map(|&v| u64::from(v) | 1 << 32));
        }
    }
    for nr in 0..1024u32 {
        let row = ROWS.iter().find(|row| row.nr == libc::c_long::from(nr));
        for &arg in &args {
            let want = match row.map(|row| (row.errno as u32, row.predicate)) {
                None => ALLOW,
                Some((errno, Predicate::Always)) => ERRNO | errno,
                Some((errno, Predicate::ArgNotIn { allowed, .. })) => {
                    if allowed.iter().any(|&v| u64::from(v) == arg) {
                        ALLOW
                    } else {
                        ERRNO | errno
                    }
                }
            };
            let got = answer(&program, native, nr, arg);
            assert_eq!(got, want, "syscall {nr}, argument {arg:#x}");
        }
        for arch in [X86_64, AARCH64, I386, ARM] {
            if arch != native {
                let got = answer(&program, arch, nr, 0);
                assert_eq!(got, KILL, "syscall {nr} through ABI {arch:#x}");
            }
        }
        if cfg!(target_arch = "x86_64") {
            // x32: the native ABI's word, and a bit in the number.
            let got = answer(&program, native, nr | 0x4000_0000, 0);
            assert_eq!(got, KILL, "x32 syscall {nr}");
        }
    }
}

/// A lower rung hands over the same rules, less the rights it does not know,
/// and the ruleset it asks for is the pinned masks and nothing beside them.
#[test]
fn no_rung_hands_the_kernel_a_looser_ruleset() {
    let top = shipped_rules(LANDLOCK_BUILD_MAX_RUNG);
    for rung in 1..=LANDLOCK_BUILD_MAX_RUNG {
        // Held as literals by `the_rung_masks_pin_a_measured_table`.
        let handled = landlock::handled_access_fs_for_test(rung);
        let scoped = if rung >= 6 { 0x3 } else { 0 };
        assert_eq!(
            landlock::ruleset_attr_for_test(rung),
            (handled, 0, scoped),
            "rung {rung}"
        );
        let masked: Vec<_> = top.iter().map(|(p, r)| (p.clone(), r & handled)).collect();
        assert_eq!(shipped_rules(rung), masked, "rung {rung}");
    }
}

#[test]
fn the_published_widening_count_is_the_tables_own() {
    assert_eq!(WIDENING_COUNT, WIDENINGS.len());
    for (i, widening) in WIDENINGS.iter().enumerate() {
        assert!(
            WIDENINGS[..i].iter().all(|w| w.name != widening.name),
            "two widenings are called {}",
            widening.name
        );
    }
}

/// Every deny-list row, taken out one at a time, is noticed; and a row naming
/// it is accepted, so the table is a way through and not a wall.
#[test]
fn a_denied_syscall_that_becomes_reachable_needs_its_row() {
    for &(name, nr, _) in SECCOMP_BEFORE {
        let rows: Vec<Row> = ROWS.iter().copied().filter(|row| row.nr != nr).collect();
        let found = complaints(&rows, &baseline_grants(), &[]);
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        assert!(found[0].starts_with(name), "{found:?}");
        let named = [widening(Loosens::SyscallRow(name))];
        assert_eq!(complaints(&rows, &baseline_grants(), &named), [""; 0]);
    }
}

/// The same for one more argument value, on a row that has a predicate and on
/// one that had none.
#[test]
fn an_argument_let_through_needs_its_row() {
    const AF_VSOCK: u32 = 40;
    for (name, allowed) in [
        (
            "socket_family",
            &[0, 1, 2, 10, 16, AF_VSOCK] as &'static [u32],
        ),
        ("ptrace", &[AF_VSOCK]),
    ] {
        let mut rows = ROWS.to_vec();
        let row = rows.iter_mut().find(|row| row.name == name).unwrap();
        row.predicate = Predicate::ArgNotIn { arg: 0, allowed };
        let found = complaints(&rows, &baseline_grants(), &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("0x28"), "{found:?}");
        let named = [widening(Loosens::SyscallArgument {
            row: name,
            value: AF_VSOCK,
        })];
        assert_eq!(complaints(&rows, &baseline_grants(), &named), [""; 0]);
    }

    // Judging another argument is a different predicate. No row covers it.
    let mut rows = ROWS.to_vec();
    let row = rows
        .iter_mut()
        .find(|row| row.name == "personality")
        .unwrap();
    row.predicate = Predicate::ArgNotIn {
        arg: 1,
        allowed: &[0, 0xffff_ffff],
    };
    assert_eq!(complaints(&rows, &baseline_grants(), &[]).len(), 1);
}

/// **A Landlock widening is a row, never a mask edit.** Each grant in turn
/// gains `EXECUTE` or, where it has that, `TRUNCATE`. Editing its mask is
/// refused even with a widening that names the result; the same right as a row
/// of its own is refused without a widening and accepted with one.
#[test]
fn a_right_added_to_a_grant_needs_a_row_of_its_own() {
    const EXECUTE: u64 = 1;
    const TRUNCATE: u64 = 1 << 14;
    for (i, &(path, rights)) in LANDLOCK_BEFORE.iter().enumerate() {
        let Some(bit) = [EXECUTE, TRUNCATE]
            .into_iter()
            .find(|bit| rights & bit == 0)
        else {
            assert_eq!(path, "/tmp", "only /tmp holds both rights");
            continue;
        };
        let mut edited = baseline_grants();
        edited[i].1 |= bit;
        assert_eq!(complaints(ROWS, &edited, &[]).len(), 2, "{path}");
        let excused = [widening(Loosens::PathRights {
            path,
            rights: rights | bit,
        })];
        let found = complaints(ROWS, &edited, &excused);
        assert_eq!(found.len(), 1, "{path}: {found:?}");
        assert!(found[0].contains("no longer granted"), "{found:?}");

        let mut added = baseline_grants();
        added.push((path.to_string(), bit));
        assert_eq!(complaints(ROWS, &added, &[]).len(), 1, "{path}");
        let named = [widening(Loosens::PathRights { path, rights: bit })];
        assert_eq!(complaints(ROWS, &added, &named), [""; 0]);
    }
}

#[test]
fn a_path_nobody_granted_needs_its_row() {
    let mut grants = baseline_grants();
    grants.push(("/".to_string(), 0xc));
    assert_eq!(complaints(ROWS, &grants, &[]).len(), 1);
    let named = [widening(Loosens::PathRights {
        path: "/",
        rights: 0xc,
    })];
    assert_eq!(complaints(ROWS, &grants, &named), [""; 0]);
    // The same path with more than the row says is not what the row says.
    grants.last_mut().unwrap().1 = 0xe;
    assert_eq!(complaints(ROWS, &grants, &named).len(), 2);
}

/// A row for a loosening that is not there (undone, or never landed) and a row
/// that argues for nothing are both refused.
#[test]
fn a_row_that_names_nothing_or_argues_nothing_is_refused() {
    let stale = [widening(Loosens::SyscallRow("bpf"))];
    assert_eq!(complaints(ROWS, &baseline_grants(), &stale).len(), 1);

    let rows: Vec<Row> = ROWS.iter().copied().filter(|r| r.name != "bpf").collect();
    let bare = [Widening {
        why: "needed",
        ..widening(Loosens::SyscallRow("bpf"))
    }];
    assert_eq!(complaints(&rows, &baseline_grants(), &bare).len(), 1);
}

/// A tightening is reported, so the copies above cannot fall behind it.
#[test]
fn a_policy_that_got_tighter_moves_the_copy_with_it() {
    let mut grants = baseline_grants();
    grants.retain(|(path, _)| path != "/sys");
    assert_eq!(complaints(ROWS, &grants, &[]).len(), 1);

    let mut rows = ROWS.to_vec();
    let row = rows
        .iter_mut()
        .find(|row| row.name == "personality")
        .unwrap();
    row.predicate = Predicate::Always;
    assert_eq!(complaints(&rows, &baseline_grants(), &[]).len(), 1);

    let mut rows = ROWS.to_vec();
    rows.push(Row {
        name: "mount",
        nr: libc::SYS_mount,
        ..ROWS[0]
    });
    assert_eq!(complaints(&rows, &baseline_grants(), &[]).len(), 1);
}
