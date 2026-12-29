// SPDX-License-Identifier: Apache-2.0
//! `vitrin-native-demo`: an egui app that describes itself to Vitrin.
//!
//! P2.5.4. A three-field form and a submit button, drawn by egui and shown
//! as a plain Wayland client of its shim: `wl_shm` buffers, one
//! `xdg_toplevel`, a `wl_seat` for input. Beside every buffer it commits,
//! it sets the window's semantic tree through the shim's
//! `vitrin_semantic_manager_v1` global (`protocol/vitrin-semantic-v1.xml`):
//! egui's AccessKit tree for that frame, encoded as the `canonical_v1`
//! payload (`docs/protocol/12-semantic-nodes.md`). It reads no
//! accessibility bus and holds no core socket; the tree reaches the core
//! only as the shim relays it.
//!
//! The tree is set on every commit, unchanged or not: the protocol lets a
//! client do that at no cost upstream (the shim relays a tree only when its
//! bytes change), and it is what a toolkit that rebuilds its tree each frame
//! does.
//!
//! With `--rows N` it shows a list of N rows instead of the form, and draws
//! those in view. It binds version 2 of the manager, so the shim can ask it
//! for rows it has not drawn (P2.5.7, `src/list.rs`). `--mute` makes it an
//! app that never answers such an ask, for the gate that holds the core and
//! the SDK to what they promise of one; it is otherwise as alive as before.
//!
//! Lines on stdout, one fact each, for the launcher and the gates to read:
//!
//! - `TREE frame=N size=S nodes=K digest=HEX16`: a tree whose bytes differ
//!   from the last one set. `digest` is FNV-1a 64, as the shim's ledger
//!   prints it for the same bytes.
//! - `CONTROLS ok=yes|no ...`: the first tree, read back with the strict
//!   `canonical_v1` reader, has the form's four controls, each with a role
//!   and a non-empty name.
//! - `REPAINTS n=N changed=K digest=HEX16`: with `--repaints N`, N more
//!   commits after the first with no content change, and how many of their
//!   trees differed from the first's bytes. Then the app exits.
//! - `SUBMITTED name=... email=... city=...`: the submit button was pressed.
//! - `ROWS first=F count=C sent=K`: the app was asked for C rows from F on and
//!   handed over K; `sent=none` when the ask named no list of the app's, and
//!   `sent=nothing` when it did not answer (`--mute`).

mod list;
mod render;
mod tree;
mod xkb;

use std::fs::File;
use std::io::Write as _;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use egui::{
    Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, TouchPhase, ViewportId,
};
use rustix::fs::{MemfdFlags, SealFlags};
use vitrin_protocol::tree::Tree;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

/// `protocol/vitrin-semantic-v1.xml`, generated at build time by
/// wayland-scanner, so the demo binds exactly the interfaces the XML
/// declares.
#[allow(non_upper_case_globals, clippy::all)]
mod semantic {
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("../../protocol/vitrin-semantic-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("../../protocol/vitrin-semantic-v1.xml");
}
use semantic::vitrin_semantic_manager_v1::VitrinSemanticManagerV1;
use semantic::vitrin_semantic_surface_v1::{self, VitrinSemanticSurfaceV1};

/// The window's size when the shim's first configure leaves it to the app.
const DEFAULT_SIZE: (i32, i32) = (480, 320);
/// At most this many `wl_shm` buffers in flight.
const MAX_BUFFERS: usize = 3;
/// How long a frame waits for the previous one's `wl_surface.frame` before
/// it is drawn anyway. A backstop for a compositor that stops sending them.
const FRAME_BACKSTOP: Duration = Duration::from_millis(250);
/// The one font, vendored in the repository and listed in `NOTICE`
/// (OFL-1.1), so the demo carries no font of its own.
const FONT: &[u8] =
    include_bytes!("../../../crates/vitrin-core/assets/fonts/LiberationSans-Regular.ttf");

struct Options {
    repaints: Option<u32>,
    receipt: Option<String>,
    rows: Option<u32>,
    mute: bool,
}

fn parse_args() -> Result<Options, String> {
    let mut opts = Options {
        repaints: None,
        receipt: None,
        rows: None,
        mute: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--repaints" => {
                let n = args.next().ok_or("--repaints needs a count")?;
                opts.repaints = Some(
                    n.parse()
                        .map_err(|_| format!("--repaints {n}: not a count"))?,
                );
            }
            "--receipt" => opts.receipt = Some(args.next().ok_or("--receipt needs a path")?),
            "--rows" => {
                let n = args.next().ok_or("--rows needs a count")?;
                opts.rows = Some(n.parse().map_err(|_| format!("--rows {n}: not a count"))?);
            }
            "--mute" => opts.mute = true,
            "-h" | "--help" => {
                return Err("usage: vitrin-native-demo [--repaints N] [--receipt PATH] \
                            [--rows N [--mute]]"
                    .into())
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(opts)
}

/// The form itself: three fields and a button.
#[derive(Default)]
struct Form {
    name: String,
    email: String,
    city: String,
    submitted: Option<String>,
}

/// A submission's one-line record: `name=... email=... city=...`, each value
/// with backslash, space and newline escaped so the line splits on spaces.
fn record(name: &str, email: &str, city: &str) -> String {
    let esc = |s: &str| {
        s.replace('\\', "\\\\")
            .replace(' ', "\\s")
            .replace('\n', "\\n")
    };
    format!("name={} email={} city={}", esc(name), esc(email), esc(city))
}

impl Form {
    /// Draws the form; `Some(record)` when Submit was pressed this pass.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let mut pressed = None;
        egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
            ui.heading("Vitrin native demo");
            ui.add_space(8.0);
            egui::Grid::new("form")
                .num_columns(2)
                .spacing([12.0, 10.0])
                .show(ui, |ui| {
                    for (label, value) in [
                        ("Name", &mut self.name),
                        ("Email", &mut self.email),
                        ("City", &mut self.city),
                    ] {
                        let label = ui.label(label);
                        ui.add(egui::TextEdit::singleline(value).desired_width(240.0))
                            .labelled_by(label.id);
                        ui.end_row();
                    }
                });
            ui.add_space(8.0);
            if ui.button("Submit").clicked() {
                let line = record(&self.name, &self.email, &self.city);
                self.submitted = Some(format!("{}, {}, {}", self.name, self.email, self.city));
                pressed = Some(line);
            }
            if let Some(done) = &self.submitted {
                ui.add_space(8.0);
                ui.label(format!("Submitted: {done}"));
            }
        });
        pressed
    }
}

/// What the window shows.
enum Page {
    Form(Form),
    List(list::List),
}

struct Buffer {
    buffer: wl_buffer::WlBuffer,
    file: File,
    width: i32,
    height: i32,
    busy: bool,
}

struct App {
    shm: wl_shm::WlShm,
    surface: wl_surface::WlSurface,
    semantic: Option<VitrinSemanticSurfaceV1>,

    configured: bool,
    pending_size: Option<(i32, i32)>,
    size: (i32, i32),
    buffers: Vec<Buffer>,
    frame_pending: Option<Instant>,

    ctx: egui::Context,
    painter: render::Painter,
    page: Page,
    started: Instant,
    events: Vec<Event>,
    modifiers: Modifiers,
    pointer: Pos2,
    focused: bool,
    keyboard: Option<xkb::Keyboard>,
    wl_pointer: Option<wl_pointer::WlPointer>,
    wl_keyboard: Option<wl_keyboard::WlKeyboard>,

    dirty: bool,
    repaint_at: Option<Instant>,
    closed: bool,

    opts: Options,
    frames: u64,
    last_tree: Option<Vec<u8>>,
    first_tree: Option<Vec<u8>>,
    repaints_done: u32,
    repaints_changed: u32,
}

impl App {
    fn ready(&self) -> bool {
        self.configured
            && match self.frame_pending {
                Some(at) => at.elapsed() >= FRAME_BACKSTOP,
                None => true,
            }
    }

    fn wants_frame(&self) -> bool {
        if self.dirty {
            return true;
        }
        if let Some(n) = self.opts.repaints {
            if self.frames > 0 && self.repaints_done < n {
                return true;
            }
        }
        matches!(self.repaint_at, Some(at) if Instant::now() >= at)
    }

    /// How long the loop may sleep on the socket before something is due.
    fn timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut t: Option<Duration> = None;
        let mut take = |d: Duration| t = Some(t.map_or(d, |x| x.min(d)));
        if !self.configured {
            // Nothing can be drawn before the first configure.
        } else if let Some(at) = self.frame_pending {
            if self.wants_frame() {
                take((at + FRAME_BACKSTOP).saturating_duration_since(now));
            }
        } else if self.wants_frame() {
            take(Duration::ZERO);
        }
        if let Some(at) = self.repaint_at {
            take(at.saturating_duration_since(now));
        }
        t
    }

    fn free_buffer(&mut self, qh: &QueueHandle<App>) -> Option<usize> {
        let (w, h) = self.size;
        self.buffers.retain(|b| {
            let keep = b.busy || (b.width == w && b.height == h);
            if !keep {
                b.buffer.destroy();
            }
            keep
        });
        if let Some(i) = self
            .buffers
            .iter()
            .position(|b| !b.busy && b.width == w && b.height == h)
        {
            return Some(i);
        }
        if self.buffers.len() >= MAX_BUFFERS {
            return None;
        }
        let stride = w * 4;
        let len = (stride * h) as u64;
        let fd = rustix::fs::memfd_create("vitrin-native-demo-buffer", MemfdFlags::CLOEXEC).ok()?;
        let file = File::from(fd);
        file.set_len(len).ok()?;
        let pool = self.shm.create_pool(file.as_fd(), len as i32, qh, ());
        let buffer = pool.create_buffer(0, w, h, stride, wl_shm::Format::Xrgb8888, qh, ());
        pool.destroy();
        self.buffers.push(Buffer {
            buffer,
            file,
            width: w,
            height: h,
            busy: false,
        });
        Some(self.buffers.len() - 1)
    }

    fn draw(&mut self, qh: &QueueHandle<App>) {
        let Some(slot) = self.free_buffer(qh) else {
            return; // every buffer is still the compositor's; a release wakes us
        };
        let (w, h) = self.size;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(w as f32, h as f32),
            )),
            time: Some(self.started.elapsed().as_secs_f64()),
            modifiers: self.modifiers,
            events: std::mem::take(&mut self.events),
            focused: self.focused,
            ..RawInput::default()
        };
        let mut submitted = None;
        let page = &mut self.page;
        let output = self.ctx.run_ui(input, |ui| match page {
            Page::Form(form) => submitted = form.ui(ui),
            Page::List(list) => list.ui(ui),
        });
        if let Some(line) = submitted {
            say(&format!("SUBMITTED {line}"));
            if let Some(path) = &self.opts.receipt {
                if let Err(e) = std::fs::write(path, format!("{line}\n")) {
                    eprintln!("vitrin-native-demo: cannot write the receipt {path}: {e}");
                }
            }
        }

        // Pixels.
        self.painter.set_textures(&output.textures_delta);
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let (wu, hu) = (w as usize, h as usize);
        let bg = self
            .ctx
            .global_style()
            .visuals
            .panel_fill
            .to_array()
            .map(|c| f32::from(c) / 255.0);
        let mut frame = vec![bg; wu * hu];
        self.painter.paint(&mut frame, wu, hu, &primitives);
        self.painter.free(&output.textures_delta);
        let bytes: Vec<u8> = frame
            .iter()
            .flat_map(|px| render::xrgb(*px).to_le_bytes())
            .collect();
        let buf = &mut self.buffers[slot];
        if let Err(e) = buf.file.write_all_at(&bytes, 0) {
            eprintln!("vitrin-native-demo: cannot fill a buffer: {e}");
            return;
        }
        buf.busy = true;

        // The tree for exactly these pixels, staged for the same commit.
        let payload = output
            .platform_output
            .accesskit_update
            .as_ref()
            .and_then(tree::convert)
            .map(|t| t.encode());
        if let (Some(semantic), Some(bytes)) = (&self.semantic, &payload) {
            match sealed_memfd(bytes) {
                Ok(fd) => semantic.set_tree(
                    fd.as_fd(),
                    bytes.len() as u32,
                    vitrin_semantic_surface_v1::Format::CanonicalV1,
                ),
                Err(e) => eprintln!("vitrin-native-demo: cannot seal the tree's memfd: {e}"),
            }
        }

        self.surface.attach(Some(&self.buffers[slot].buffer), 0, 0);
        self.surface.damage_buffer(0, 0, w, h);
        self.surface.frame(qh, ());
        self.surface.commit();
        self.frame_pending = Some(Instant::now());
        self.dirty = false;
        self.frames += 1;

        self.account(payload);

        let delay = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay);
        self.repaint_at = if delay == Duration::ZERO {
            self.dirty = true;
            None
        } else {
            Instant::now().checked_add(delay)
        };
    }

    /// Answers one `rows_requested` from the list's data. No pass runs and
    /// nothing is committed: the window is not touched because it was asked.
    fn hand_over(
        &self,
        semantic: &VitrinSemanticSurfaceV1,
        serial: u32,
        container: &[u8],
        first: u32,
        count: u32,
    ) {
        let ask = format!("ROWS first={first} count={count}");
        if self.opts.mute {
            say(&format!("{ask} sent=nothing"));
            return;
        }
        let tree = match &self.page {
            Page::List(list) => list.answer(container, first, count),
            Page::Form(_) => list::nothing(),
        };
        let bytes = tree.encode();
        match sealed_memfd(&bytes) {
            Ok(fd) => semantic.set_rows(
                serial,
                fd.as_fd(),
                bytes.len() as u32,
                vitrin_semantic_surface_v1::Format::CanonicalV1,
            ),
            Err(e) => {
                eprintln!("vitrin-native-demo: cannot seal the rows' memfd: {e}");
                return;
            }
        }
        match tree.nodes.get(&tree.root) {
            Some(list) => say(&format!("{ask} sent={}", list.children.len())),
            None => say(&format!("{ask} sent=none")),
        }
    }

    /// The stdout lines about the tree this frame set.
    fn account(&mut self, payload: Option<Vec<u8>>) {
        let Some(bytes) = payload else { return };
        let changed = self.last_tree.as_deref() != Some(bytes.as_slice());
        if changed {
            let nodes = u32::from_le_bytes(bytes[8..12].try_into().unwrap_or_default());
            say(&format!(
                "TREE frame={} size={} nodes={} digest={:016x}",
                self.frames,
                bytes.len(),
                nodes,
                tree::digest(&bytes)
            ));
        }
        if self.first_tree.is_none() {
            if matches!(self.page, Page::Form(_)) {
                say(&controls_line(&bytes));
            }
            self.first_tree = Some(bytes.clone());
        } else if self.opts.repaints.is_some_and(|n| self.repaints_done < n) {
            self.repaints_done += 1;
            if self.first_tree.as_deref() != Some(bytes.as_slice()) {
                self.repaints_changed += 1;
            }
            if Some(self.repaints_done) == self.opts.repaints {
                say(&format!(
                    "REPAINTS n={} changed={} digest={:016x}",
                    self.repaints_done,
                    self.repaints_changed,
                    tree::digest(self.first_tree.as_deref().unwrap_or_default())
                ));
                self.closed = true;
            }
        }
        self.last_tree = Some(bytes);
    }
}

/// The `CONTROLS` line: the four controls a form-filling agent needs, read
/// back from the payload with the strict reader every Vitrin client uses.
fn controls_line(bytes: &[u8]) -> String {
    use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole};
    let tree = match Tree::decode(bytes) {
        Ok(t) => t,
        Err(e) => return format!("CONTROLS ok=no error={e}"),
    };
    let name = |n: &vitrin_protocol::tree::Node| {
        n.properties
            .get(&(NodeProperty::Name as u32))
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .unwrap_or_default()
    };
    let want = [
        (NodeRole::TextInput, "Name"),
        (NodeRole::TextInput, "Email"),
        (NodeRole::TextInput, "City"),
        (NodeRole::Button, "Submit"),
    ];
    let mut found = Vec::new();
    for (role, label) in want {
        let hits = tree
            .nodes
            .values()
            .filter(|n| n.role == role as u32 && name(n) == label)
            .count();
        found.push(format!("{role:?}:{label}={hits}"));
    }
    let ok = found.iter().all(|f| f.ends_with("=1"));
    format!(
        "CONTROLS ok={} {}",
        if ok { "yes" } else { "no" },
        found.join(" ")
    )
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// A memfd holding `bytes`, sealed against shrinking, growing and writing,
/// as `set_tree` requires.
fn sealed_memfd(bytes: &[u8]) -> std::io::Result<OwnedFd> {
    let fd = rustix::fs::memfd_create(
        "vitrin-native-demo-tree",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?;
    let mut file = File::from(fd);
    file.write_all(bytes)?;
    let fd = OwnedFd::from(file);
    rustix::fs::fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE)?;
    Ok(fd)
}

fn main() -> ExitCode {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };
    match run(opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("vitrin-native-demo: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(opts: Options) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland display: {e}"))?;
    let (globals, mut queue) =
        registry_queue_init::<App>(&conn).map_err(|e| format!("registry: {e}"))?;
    let qh = queue.handle();

    let compositor: wl_compositor::WlCompositor = globals
        .bind(&qh, 4..=6, ())
        .map_err(|e| format!("wl_compositor: {e}"))?;
    let shm: wl_shm::WlShm = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| format!("wl_shm: {e}"))?;
    let wm_base: xdg_wm_base::XdgWmBase = globals
        .bind(&qh, 1..=6, ())
        .map_err(|e| format!("xdg_wm_base: {e}"))?;
    let _seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=7, ()).ok();
    // Version 2 is the offer to hand rows over; a shim that has only version 1
    // gets the same window and never asks.
    let manager: Option<VitrinSemanticManagerV1> = globals.bind(&qh, 1..=2, ()).ok();
    if manager.is_none() {
        eprintln!(
            "vitrin-native-demo: the compositor does not offer vitrin_semantic_manager_v1; \
             the window will set no tree"
        );
    }

    let surface = compositor.create_surface(&qh, ());
    let semantic = manager
        .as_ref()
        .map(|m| m.get_semantic_surface(&surface, &qh, ()));
    let xdg = wm_base.get_xdg_surface(&surface, &qh, ());
    let toplevel = xdg.get_toplevel(&qh, ());
    toplevel.set_title("Vitrin native demo".into());
    toplevel.set_app_id("org.vitrin.NativeDemo".into());
    surface.commit();

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert(
        "liberation".into(),
        std::sync::Arc::new(egui::FontData::from_static(FONT)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.insert(family, vec!["liberation".into()]);
    }
    ctx.set_fonts(fonts);
    ctx.set_visuals(egui::Visuals::light());
    ctx.all_styles_mut(|style| {
        // A blinking caret repaints for nothing a viewer or a tree can see.
        style.visuals.text_cursor.blink = false;
        style.animation_time = 0.0;
    });

    let mut app = App {
        shm,
        surface,
        semantic,
        configured: false,
        pending_size: None,
        size: DEFAULT_SIZE,
        buffers: Vec::new(),
        frame_pending: None,
        ctx,
        painter: render::Painter::default(),
        page: match opts.rows {
            Some(total) => Page::List(list::List::new(total)),
            None => Page::Form(Form::default()),
        },
        started: Instant::now(),
        events: Vec::new(),
        modifiers: Modifiers::default(),
        pointer: Pos2::ZERO,
        focused: true,
        keyboard: xkb::Keyboard::new(),
        wl_pointer: None,
        wl_keyboard: None,
        dirty: true,
        repaint_at: None,
        closed: false,
        opts,
        frames: 0,
        last_tree: None,
        first_tree: None,
        repaints_done: 0,
        repaints_changed: 0,
    };
    if app.keyboard.is_none() {
        eprintln!("vitrin-native-demo: libxkbcommon.so.0 not found; keys will type nothing");
    }

    while !app.closed {
        queue
            .dispatch_pending(&mut app)
            .map_err(|e| format!("dispatch: {e}"))?;
        if app.closed {
            break;
        }
        if app.ready() && app.wants_frame() {
            app.draw(&qh);
        }
        queue.flush().map_err(|e| format!("flush: {e}"))?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let timeout = app.timeout().map(|d| rustix::time::Timespec {
            tv_sec: d.as_secs().min(i64::MAX as u64) as i64,
            tv_nsec: i64::from(d.subsec_nanos()),
        });
        let fd = guard.connection_fd();
        let mut fds = [rustix::event::PollFd::new(
            &fd,
            rustix::event::PollFlags::IN,
        )];
        match rustix::event::poll(&mut fds, timeout.as_ref()) {
            Ok(n) if n > 0 => {
                guard.read().map_err(|e| format!("read: {e}"))?;
            }
            Ok(_) | Err(rustix::io::Errno::INTR) => drop(guard),
            Err(e) => return Err(format!("poll: {e}")),
        }
    }
    // Every commit reaches the compositor before the app goes.
    queue
        .roundtrip(&mut app)
        .map_err(|e| format!("roundtrip: {e}"))?;
    Ok(())
}

// ---- Wayland events ------------------------------------------------------

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(App: ignore wl_compositor::WlCompositor);
delegate_noop!(App: ignore wl_surface::WlSurface);
delegate_noop!(App: ignore wl_shm::WlShm);
delegate_noop!(App: ignore wl_shm_pool::WlShmPool);
delegate_noop!(App: ignore VitrinSemanticManagerV1);

impl Dispatch<VitrinSemanticSurfaceV1, ()> for App {
    fn event(
        app: &mut Self,
        semantic: &VitrinSemanticSurfaceV1,
        event: vitrin_semantic_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let vitrin_semantic_surface_v1::Event::RowsRequested {
            serial,
            container,
            first,
            count,
        } = event;
        app.hand_over(semantic, serial, &container, first, count);
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for App {
    fn event(
        app: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            if let Some(b) = app.buffers.iter_mut().find(|b| &b.buffer == buffer) {
                b.busy = false;
            }
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for App {
    fn event(
        app: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            app.frame_pending = None;
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for App {
    fn event(
        _: &mut Self,
        base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for App {
    fn event(
        app: &mut Self,
        xdg: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg.ack_configure(serial);
            if let Some((w, h)) = app.pending_size.take() {
                let w = if w > 0 { w } else { DEFAULT_SIZE.0 };
                let h = if h > 0 { h } else { DEFAULT_SIZE.1 };
                app.size = (w, h);
            }
            app.configured = true;
            app.dirty = true;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for App {
    fn event(
        app: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                app.pending_size = Some((width, height));
            }
            xdg_toplevel::Event::Close => app.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for App {
    fn event(
        app: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) && app.wl_pointer.is_none() {
                app.wl_pointer = Some(seat.get_pointer(qh, ()));
            }
            if caps.contains(wl_seat::Capability::Keyboard) && app.wl_keyboard.is_none() {
                app.wl_keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for App {
    fn event(
        app: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            }
            | wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                app.pointer = egui::pos2(surface_x as f32, surface_y as f32);
                app.events.push(Event::PointerMoved(app.pointer));
            }
            wl_pointer::Event::Leave { .. } => app.events.push(Event::PointerGone),
            wl_pointer::Event::Button { button, state, .. } => {
                // evdev BTN_LEFT, BTN_RIGHT, BTN_MIDDLE.
                let button = match button {
                    0x110 => PointerButton::Primary,
                    0x111 => PointerButton::Secondary,
                    0x112 => PointerButton::Middle,
                    _ => return,
                };
                app.events.push(Event::PointerButton {
                    pos: app.pointer,
                    button,
                    pressed: state == WEnum::Value(wl_pointer::ButtonState::Pressed),
                    modifiers: app.modifiers,
                });
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => app.events.push(Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                // Wayland's is the way the view goes, egui's the content's.
                delta: egui::vec2(0.0, -value as f32),
                phase: TouchPhase::Move,
                modifiers: app.modifiers,
            }),
            _ => return,
        }
        app.dirty = true;
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for App {
    fn event(
        app: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                if format == WEnum::Value(wl_keyboard::KeymapFormat::XkbV1) {
                    if let Some(kb) = app.keyboard.as_mut() {
                        if !kb.set_keymap(fd, size) {
                            eprintln!(
                                "vitrin-native-demo: a keymap did not compile; keeping the last"
                            );
                        }
                    }
                }
                return;
            }
            wl_keyboard::Event::Enter { .. } => {
                app.focused = true;
                app.events.push(Event::WindowFocused(true));
            }
            wl_keyboard::Event::Leave { .. } => {
                app.focused = false;
                app.events.push(Event::WindowFocused(false));
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                if let Some(kb) = app.keyboard.as_mut() {
                    kb.set_modifiers(mods_depressed, mods_latched, mods_locked, group);
                }
                return;
            }
            wl_keyboard::Event::Key { key, state, .. } => {
                let pressed = state == WEnum::Value(wl_keyboard::KeyState::Pressed);
                let Some(press) = app.keyboard.as_ref().and_then(|kb| kb.press(key)) else {
                    return;
                };
                if let Some(k) = xkb::egui_key(press.keysym) {
                    app.events.push(Event::Key {
                        key: k,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: app.modifiers,
                    });
                } else if pressed && !press.text.is_empty() {
                    app.events.push(Event::Text(press.text));
                }
            }
            _ => return,
        }
        app.dirty = true;
    }
}
