// SPDX-License-Identifier: Apache-2.0
//! `cargo xtask native-demo`: run `examples/native-demo/` under a bare
//! `vitrin-shim` and check what P2.5.4 promises of it.
//!
//! "Bare" means `--no-upstream`: no core, no realm, just the shim and the one
//! app it hosts, so the only account of what the app sent is the shim's own
//! ledger (`--globals-log`). The app is run with `--repaints N`: it commits
//! one frame, then N more with nothing changed, setting its tree beside every
//! buffer, and exits. The check reads two accounts of that run and holds
//! them to each other:
//!
//! - **the app's stdout** (`CONTROLS ok=yes`: its first tree, read back with
//!   the strict `canonical_v1` reader, has the three text inputs and the
//!   button, each with its role and a non-empty name; `REPAINTS n=N
//!   changed=0 digest=D`: the N later trees were byte-identical to the
//!   first, whose FNV-1a 64 is `D`);
//! - **the shim's ledger** (exactly one relayed non-empty tree, with digest
//!   `D`, and `unchanged=N` in the summary: the shim received a well-formed
//!   tree on every one of the N+1 commits, refused none, and relayed only the
//!   first because the rest were the same bytes).
//!
//! The two are independent: the ledger's digest is computed by the shim from
//! the bytes it read off the app's memfd, and it records a tree only after
//! holding it to every rule of `docs/protocol/15-vitrin-semantic-v1.md`. So
//! "well-formed" is the shim's verdict, not the app's.
//!
//! What this does NOT prove is anything about the core: with no upstream,
//! nothing is relayed anywhere. That is ★P2.5.5's gate
//! (`tests/integration/test_real_native_tree.py`), which runs the same binary
//! under the shipped `vitrind`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

/// The view the bare shim gives its one toplevel.
const VIEW: (&str, &str) = ("480", "320");
/// How long the whole run may take before the shim is stopped. The debug
/// build commits 101 frames in about six seconds on a laptop; the backstop
/// is for a run that hangs, not the pace.
const RUN_BACKSTOP: Duration = Duration::from_secs(120);

pub struct Options {
    pub repaints: u32,
    pub build: bool,
}

pub fn run(root: &Path, shim_bin: &Path, wlr_env: &[(&str, &str)], opts: &Options) -> Result<()> {
    let manifest = root.join("examples/native-demo/Cargo.toml");
    if opts.build {
        let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args(["build", "--release", "--locked", "--manifest-path"])
            .arg(&manifest)
            .status()
            .context("running cargo build for examples/native-demo")?;
        if !status.success() {
            bail!("building examples/native-demo failed ({status})");
        }
    }
    let app = std::env::var_os("VITRIN_NATIVE_DEMO_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("examples/native-demo/target/release/vitrin-native-demo"));
    if !app.is_file() {
        bail!(
            "the native demo is not built at {} -- run without --no-build, or point \
             VITRIN_NATIVE_DEMO_BIN at a built one",
            app.display()
        );
    }

    let work = super::make_work_dir().context("creating the run's runtime directory")?;
    let ledger = work.join("ledger.txt");
    let log = work.join("shim.log");
    let mut shim = Command::new(shim_bin);
    shim.args([
        "--no-upstream",
        "--socket",
        "native-demo-0",
        "--globals-log",
    ])
    .arg(&ledger)
    .args(["--width", VIEW.0, "--height", VIEW.1, "--"])
    .arg(&app)
    .args(["--repaints", &opts.repaints.to_string()])
    .env("XDG_RUNTIME_DIR", &work)
    .stdin(Stdio::null())
    .stdout(fs::File::create(&log).context("creating the shim's log")?)
    .stderr(fs::File::options().append(true).open(&log)?);
    for (name, value) in wlr_env {
        shim.env(name, value);
    }
    let mut child = shim
        .spawn()
        .with_context(|| format!("spawning {}", shim_bin.display()))?;
    let deadline = Instant::now() + RUN_BACKSTOP;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            super::terminate(&mut child);
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };

    let log_text = fs::read_to_string(&log).unwrap_or_default();
    let ledger_text = fs::read_to_string(&ledger).unwrap_or_default();
    let verdict = check(&log_text, &ledger_text, opts.repaints);
    match (&verdict, status) {
        (Ok(summary), Some(_)) => {
            println!("native-demo: ok: {summary}");
            println!(
                "native-demo: shim log and ledger kept in {}",
                work.display()
            );
            Ok(())
        }
        (Ok(_), None) => bail!(
            "the shim did not exit within {RUN_BACKSTOP:?} although the check passed; logs in {}",
            work.display()
        ),
        (Err(e), _) => bail!("{e}\n(shim log and ledger kept in {})", work.display()),
    }
}

/// What the run's two accounts must say. Returns a one-line summary.
pub fn check(log: &str, ledger: &str, repaints: u32) -> Result<String> {
    let controls = log
        .lines()
        .find(|l| l.starts_with("CONTROLS "))
        .context("the app printed no CONTROLS line: it set no tree, or never drew")?;
    if !controls.starts_with("CONTROLS ok=yes ") {
        bail!("the app's first tree lacks one of the four controls: {controls}");
    }
    let repaint_line = log
        .lines()
        .find(|l| l.starts_with("REPAINTS "))
        .context("the app printed no REPAINTS line: it did not finish its repaints")?;
    let n = field(repaint_line, "n").context("REPAINTS without n=")?;
    let changed = field(repaint_line, "changed").context("REPAINTS without changed=")?;
    let digest = field(repaint_line, "digest").context("REPAINTS without digest=")?;
    if n != repaints.to_string() {
        bail!("the app repainted {n} times, not {repaints}: {repaint_line}");
    }
    if changed != "0" {
        bail!(
            "{changed} of {repaints} repaints with no content change set a tree whose bytes \
             differed from the first's: node ids are not byte-stable ({repaint_line})"
        );
    }

    let relayed: Vec<&str> = ledger
        .lines()
        .filter(|l| l.starts_with("semantic-tree: ") && field(l, "outcome") == Some("relayed"))
        .filter(|l| field(l, "nodes").is_some_and(|n| n != "0"))
        .collect();
    if relayed.len() != 1 {
        bail!(
            "the shim's ledger shows {} relayed non-empty trees, not 1:\n{}",
            relayed.len(),
            relayed.join("\n")
        );
    }
    if field(relayed[0], "digest") != Some(digest) {
        bail!(
            "the shim relayed a tree whose digest is not the app's {digest}: {}",
            relayed[0]
        );
    }
    let summary = ledger
        .lines()
        .find(|l| l.starts_with("semantic-summary: "))
        .context("the shim's ledger has no semantic-summary line: did the shim finish?")?;
    for (key, want) in [
        ("surfaces", "1".to_string()),
        ("unchanged", repaints.to_string()),
        ("failed", "0".to_string()),
        ("refused", "0".to_string()),
    ] {
        if field(summary, key) != Some(want.as_str()) {
            bail!(
                "the shim's summary has {key}={:?}, not {want}: {summary}",
                field(summary, key)
            );
        }
    }
    Ok(format!(
        "four controls named; {repaints} repaints, tree byte-stable (digest {digest}); \
         shim relayed it once and found it unchanged {repaints} times"
    ))
}

/// The value of `key=` in a space-separated line of `key=value` fields.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace()
        .find_map(|f| f.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "00:00:00.061 [INFO] spawned app\n\
        TREE frame=1 size=1521 nodes=20 digest=f61483aac96b8bbd\n\
        CONTROLS ok=yes TextInput:Name=1 TextInput:Email=1 TextInput:City=1 Button:Submit=1\n\
        REPAINTS n=100 changed=0 digest=f61483aac96b8bbd\n";
    const LEDGER: &str = "semantic-surface: seq=20 surfaces=1\n\
        semantic-tree: seq=21 outcome=held size=1521 nodes=20 digest=f61483aac96b8bbd upstream=none\n\
        semantic-tree: seq=22 outcome=relayed size=1521 nodes=20 digest=f61483aac96b8bbd upstream=none\n\
        semantic-tree: seq=23 outcome=unchanged size=1521 nodes=20 digest=f61483aac96b8bbd upstream=none\n\
        semantic-tree: seq=88 outcome=relayed size=16 nodes=0 digest=5ff022e8c53b0b4f upstream=none\n\
        semantic-summary: surfaces=1 relayed=2 unchanged=100 held=1 failed=0 refused=0 bridge_suppressed=0 suppressed_records=36\n";

    #[test]
    fn a_real_run_passes() {
        // The two accounts of the first run on the workhouse, 2026-12-19.
        check(LOG, LEDGER, 100).unwrap();
    }

    #[test]
    fn each_broken_account_fails_on_its_own_line() {
        let cases = [
            (
                LOG.replace("ok=yes", "ok=no"),
                LEDGER.to_string(),
                "lacks one",
            ),
            (
                LOG.replace("changed=0", "changed=3"),
                LEDGER.to_string(),
                "byte-stable",
            ),
            (
                LOG.replace("n=100", "n=99"),
                LEDGER.to_string(),
                "repainted 99",
            ),
            (
                LOG.to_string(),
                LEDGER.replace("unchanged=100", "unchanged=97"),
                "unchanged",
            ),
            (
                LOG.to_string(),
                LEDGER.replace("refused=0", "refused=1"),
                "refused",
            ),
            (
                LOG.to_string(),
                LEDGER.replace(
                    "seq=22 outcome=relayed size=1521 nodes=20 digest=f6",
                    "seq=22 outcome=relayed size=1521 nodes=20 digest=00",
                ),
                "digest is not",
            ),
            (
                LOG.to_string(),
                LEDGER.replace("outcome=unchanged", "outcome=relayed"),
                "2 relayed",
            ),
            (
                LOG.replace("CONTROLS", "XONTROLS"),
                LEDGER.to_string(),
                "no CONTROLS",
            ),
        ];
        for (log, ledger, want) in cases {
            let err = check(&log, &ledger, 100).unwrap_err().to_string();
            assert!(err.contains(want), "wanted {want:?} in {err:?}");
        }
    }
}
