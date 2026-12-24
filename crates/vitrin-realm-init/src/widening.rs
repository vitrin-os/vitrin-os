// SPDX-License-Identifier: MPL-2.0
//! Every place the two confinement policies were loosened, by name (P2.6.12,
//! issue #336).
//!
//! The seccomp deny-list ([`crate::seccomp::ROWS`], P2.6.4) and the Landlock
//! grant table (`landlock.rs`'s `grants`, P2.6.3) were both written against a
//! realm with accessibility switched off. P2.6.12 re-measures them against a
//! realm that runs a private `dbus-daemon`, the toolkit's AT-SPI bridge and
//! the dconf backend GSettings loads
//! (`tests/integration/test_real_a11y_confinement.py`). [`WIDENINGS`] is where
//! that measurement, or any later one, records what it had to open up.
//!
//! # The rule, and what enforces it
//!
//! `src/widening_tests.rs` keeps both policies as they were before the
//! re-measurement, spelled as literals, and compares the shipped ones against
//! them: the table and the filter compiled from it, the grants and the rules
//! each rung makes of them. A policy that lets through more than that copy
//! fails the crate's tests unless a row here names exactly the difference. So:
//!
//! - **seccomp**: taking a row out of `ROWS`, or letting one more argument
//!   value through a row's predicate, needs a [`Loosens::SyscallRow`] or a
//!   [`Loosens::SyscallArgument`];
//! - **Landlock**: a new grant needs a [`Loosens::PathRights`], and it lands in
//!   `grants` as **its own row**, also when the path already has one. The
//!   kernel unions the rules on one path, so a second row is always enough,
//!   and changing the rights of an existing row is refused whatever this table
//!   says. That is what "a named row, never a mask edit" means here.
//!
//! The masks a rung *handles* have no entry kind on purpose. Dropping a handled
//! bit loosens every path at once and cannot be tied to one app's need;
//! `the_rung_masks_pin_a_measured_table` in `main.rs` holds them.
//!
//! Nothing at run time reads this table: a realm is confined by `ROWS` and
//! `grants` alone. It is data for the reviewer, the tests and the limits page.

use crate::seccomp::EscapeClass;

/// What one [`Widening`] opened up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loosens {
    /// The row of this name left [`crate::seccomp::ROWS`], so the syscall
    /// reaches the kernel for every argument.
    SyscallRow(&'static str),
    /// The row is still there and lets one more value of its argument through.
    SyscallArgument { row: &'static str, value: u32 },
    /// One more row in `landlock.rs`'s `grants`: these rights beneath this
    /// path, as `LANDLOCK_ACCESS_FS_*` bits before the rung masks them.
    PathRights { path: &'static str, rights: u64 },
}

/// One named loosening of a shipped confinement policy.
#[derive(Debug, Clone, Copy)]
pub struct Widening {
    /// A stable name, lower-case: what the limits page and a review call it.
    pub name: &'static str,
    pub loosens: Loosens,
    /// The PRD Doc 2 §15 actor this gives something back to. Typed, as
    /// [`crate::seccomp::Row::class`] is, so a row cannot name a class §15
    /// does not have.
    pub reopens: EscapeClass,
    /// What was measured to need it, and what the realm can reach because of
    /// it. Held to the length [`crate::seccomp::Row::why`] is held to.
    pub why: &'static str,
}

/// How many rows [`WIDENINGS`] holds, as a literal `cargo xtask limits-check`
/// can read, for the reason [`crate::seccomp::ROW_COUNT`] gives: the limits
/// page says how many widenings there are, and a row added here without that
/// page changing has to be a red build.
pub const WIDENING_COUNT: usize = 0;

/// **The widenings.** Empty: both policies are the ones P2.6.3 and P2.6.4
/// shipped.
pub const WIDENINGS: &[Widening] = &[];
