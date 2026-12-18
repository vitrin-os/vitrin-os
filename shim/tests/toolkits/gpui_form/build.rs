// SPDX-License-Identifier: MPL-2.0
//
// Bakes the versions Cargo.lock resolved into the binary, so `--version`
// answers with what was built rather than with what Cargo.toml asked for.
// a11y_toolkits.py compares that answer with toolkits.pin. fetch.sh builds
// with --locked, so the lockfile read here is the one cargo used.
use std::fs;

fn main() {
    println!("cargo:rerun-if-changed=Cargo.lock");
    let lock = fs::read_to_string("Cargo.lock").expect("Cargo.lock beside Cargo.toml");
    let mut found = Vec::new();
    for want in ["gpui", "gpui_platform_linux", "accesskit", "accesskit_unix"] {
        let mut versions: Vec<&str> = Vec::new();
        for pkg in lock.split("[[package]]") {
            let field = |key: &str| {
                pkg.lines()
                    .find_map(|l| l.strip_prefix(key)?.strip_prefix(" = \"")?.strip_suffix('"'))
            };
            if field("name") == Some(want) {
                versions.extend(field("version"));
            }
        }
        // One version each, or the pin would name a crate the binary has
        // twice and say nothing about which one exports the tree.
        assert!(versions.len() == 1, "Cargo.lock holds {want} {versions:?}");
        found.push(format!("{want} {}", versions[0]));
    }
    println!("cargo:rustc-env=VITRIN_GPUI_LOCKED={}", found.join(", "));
}
