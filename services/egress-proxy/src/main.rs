// SPDX-License-Identifier: MPL-2.0
//! `vitrin-egress-proxy`: makes the outbound connections Vitrin OS grants
//! designate (P2.7.3, issue #197).
//!
//! Started by whoever starts `vitrind`, beside it and never by it:
//!
//! ```text
//! vitrin-egress-proxy --listen "$XDG_RUNTIME_DIR/vitrin-egress.sock"
//! vitrind --egress-proxy "$XDG_RUNTIME_DIR/vitrin-egress.sock" ...
//! ```
//!
//! It runs with the user's own network access and outside every realm. What
//! confines a realm does not confine this process, so what it may be asked to
//! do is decided by the core, for every connection, and never here.

use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use rustix::process::{geteuid, getrlimit, setrlimit, Resource, Rlimit};

mod dial;
mod front;
mod link;
mod relay;
#[cfg(test)]
mod tests;

const USAGE: &str = "\
Usage: vitrin-egress-proxy --listen SOCKET

Makes the outbound connections that vitrind's grants designate. Start it beside
vitrind, and give vitrind the same path with --egress-proxy.

  --listen SOCKET   the Unix socket vitrind connects to
  --version         print the version and exit
  --help            print this and exit
";

fn main() -> ExitCode {
    match arguments(std::env::args_os().skip(1)) {
        Ok(Action::Print(text)) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Ok(Action::Listen(path)) => match listen(&path) {
            Ok(never) => match never {},
            Err(e) => {
                eprintln!("vitrin-egress-proxy: {}: {e}", path.display());
                ExitCode::FAILURE
            }
        },
        Err(what) => {
            eprint!("vitrin-egress-proxy: {what}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Print(String),
    Listen(PathBuf),
}

fn arguments(args: impl Iterator<Item = std::ffi::OsString>) -> Result<Action, String> {
    let args: Vec<_> = args.collect();
    match &args[..] {
        [flag] if flag == "--help" => Ok(Action::Print(USAGE.into())),
        [flag] if flag == "--version" => Ok(Action::Print(
            concat!("vitrin-egress-proxy ", env!("CARGO_PKG_VERSION"), "\n").into(),
        )),
        [flag, path] if flag == "--listen" => Ok(Action::Listen(path.into())),
        [] => Err("--listen SOCKET is required".into()),
        _ => Err("the arguments are not understood".into()),
    }
}

/// Serve every core that connects, each on its own.
fn listen(path: &std::path::Path) -> std::io::Result<std::convert::Infallible> {
    raise_descriptor_limit();
    let listener = vitrin_ipc::Listener::bind(path)?;
    println!("vitrin-egress-proxy: listening on {}", path.display());
    loop {
        let core = match listener.accept() {
            Ok(core) => core,
            Err(e) => {
                eprintln!("vitrin-egress-proxy: accept: {e}");
                thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        // The socket's directory already keeps other users out. A core of
        // this user's is all this process can serve.
        if core.peer_cred().uid != geteuid().as_raw() {
            eprintln!("vitrin-egress-proxy: refused a connection from another user");
            continue;
        }
        let served =
            thread::Builder::new()
                .name("core".into())
                .spawn(move || match link::serve(core) {
                    Ok(()) => eprintln!("vitrin-egress-proxy: the core has gone"),
                    Err(e) => eprintln!("vitrin-egress-proxy: the link to the core ended: {e}"),
                });
        if let Err(e) = served {
            eprintln!("vitrin-egress-proxy: cannot serve a core: {e}");
        }
    }
}

/// A connection takes up to four descriptors, and the usual soft limit of
/// 1024 is there for programs that use `select`.
fn raise_descriptor_limit() {
    let limit = getrlimit(Resource::Nofile);
    let _ = setrlimit(
        Resource::Nofile,
        Rlimit {
            current: limit.maximum,
            maximum: limit.maximum,
        },
    );
}
