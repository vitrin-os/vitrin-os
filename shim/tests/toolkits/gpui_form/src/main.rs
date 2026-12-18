// SPDX-License-Identifier: MPL-2.0
//! The AccessKit (GPUI) app of the accessibility coverage matrix (P2.1.11,
//! issue #333; the fifth column, added by D-051(3)).
//!
//! The same form as shim/tests/firefox/pages/a11y-form.html, the GTK 4 app
//! and the Qt 6 app, so the matrix's columns name the same things through
//! each toolkit. Nothing in it changes over time, so a walk settles.
//!
//! GPUI has no widget set: an app gives a `div` an id, a role and a label,
//! and GPUI builds an AccessKit tree from those every frame. That is how a
//! real GPUI app (the desktop editor D-051 names) exposes its tree, so the
//! form is built that way, one `div` per control. On Linux, AccessKit's
//! own adapter (accesskit_unix) exports the tree over AT-SPI2. It reads
//! `org.a11y.Status.IsEnabled` from the session bus, where the shim answers
//! true, and then connects to `AT_SPI_BUS_ADDRESS`, the shim's private bus.
//!
//! What GPUI 0.3.0 cannot say, the form leaves out rather than fakes: it has
//! no setter for disabled or required, so "Send" is an ordinary button here,
//! and "User" is not marked required. The matrix measures what the toolkit
//! exports, and that is part of it.
//!
//! `--version` prints the versions Cargo.lock resolved (build.rs) and exits.
//!
//! `VITRIN_A11Y_TICK_MS=N` makes the heading's text `tick <ms since the
//! epoch>` every N ms, as every column's app does under that variable: the
//! coverage matrix (tests/integration/test_semantic_coverage.py) reads the
//! time back out of the tree to measure how long a change takes to reach
//! an agent. Unset, nothing changes and a walk settles.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    App, Bounds, Context, FontWeight, Role, SharedString, Stateful, Toggled, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size, text,
};

/// The window's title, as every column's app names it.
const TITLE: &str = "Vitrin form";

struct Form {
    heading: SharedString,
}

impl Form {
    fn new(cx: &mut Context<Self>) -> Self {
        let tick = std::env::var("VITRIN_A11Y_TICK_MS").ok().and_then(|v| v.parse().ok());
        if let Some(ms) = tick.filter(|&ms: &u64| ms > 0) {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(ms)).await;
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                    let updated = this.update(cx, |form, cx| {
                        form.heading = format!("tick {}", now.as_millis()).into();
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        Self { heading: "Sign in".into() }
    }
}

/// A labelled control: a row holding the visible label and the control, which
/// carries the same text as its accessible name (GPUI has no labelled-by).
fn row(label: &'static str, control: Stateful<gpui::Div>) -> impl IntoElement {
    div()
        .flex()
        .gap_2()
        .items_center()
        .child(text!(id = SharedString::from(format!("{label}-label")), label))
        .child(control)
}

/// A control: an id, a role and an accessible name, which is all GPUI needs to
/// put a node in the tree.
fn control(id: &'static str, role: Role, name: &'static str) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .role(role)
        .aria_label(name)
        .focusable()
        .tab_stop(true)
        .px_2()
        .border_1()
        .border_color(rgb(0x888888))
}

impl Render for Form {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("main")
            .role(Role::Main)
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x000000))
            .child(
                div()
                    .id("heading")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(self.heading.clone())
                    .font_weight(FontWeight::BOLD)
                    .child(self.heading.clone()),
            )
            .child(
                div()
                    .id("intro")
                    .role(Role::Paragraph)
                    .flex()
                    .gap_1()
                    .child(text!(id = "intro-text", "Fill in the form."))
                    .child(div().id("help").role(Role::Link).aria_label("Help").child("Help")),
            )
            .child(
                div()
                    .id("form")
                    .role(Role::Form)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(row(
                        "User",
                        control("user", Role::TextInput, "User").aria_value("ayse").child("ayse"),
                    ))
                    .child(row(
                        "Password",
                        control("password", Role::PasswordInput, "Password").child("******"),
                    ))
                    .child(row(
                        "Search",
                        control("search", Role::SearchInput, "Search")
                            .aria_placeholder("Find")
                            .child("Find"),
                    ))
                    .child(
                        control("remember", Role::CheckBox, "Remember me")
                            .aria_toggled(Toggled::True)
                            .child("[x] Remember me"),
                    )
                    .child(
                        control("some", Role::CheckBox, "Some")
                            .aria_toggled(Toggled::Mixed)
                            .child("[-] Some"),
                    )
                    .child(
                        div()
                            .id("plan")
                            .role(Role::RadioGroup)
                            .aria_label("Plan")
                            .flex()
                            .flex_col()
                            .child(
                                control("free", Role::RadioButton, "Free")
                                    .aria_toggled(Toggled::True)
                                    .aria_position_in_set(1)
                                    .aria_size_of_set(2)
                                    .child("(o) Free"),
                            )
                            .child(
                                control("paid", Role::RadioButton, "Paid")
                                    .aria_toggled(Toggled::False)
                                    .aria_position_in_set(2)
                                    .aria_size_of_set(2)
                                    .child("( ) Paid"),
                            ),
                    )
                    .child(row(
                        "Country",
                        control("country", Role::ComboBox, "Country")
                            .aria_value("DE")
                            .aria_expanded(false)
                            .child("DE"),
                    ))
                    .child(row(
                        "Notes",
                        control("notes", Role::MultilineTextInput, "Notes")
                            .aria_value("a\nb")
                            .child("a b"),
                    ))
                    .child(
                        control("bold", Role::Button, "Bold")
                            .aria_toggled(Toggled::True)
                            .child("Bold"),
                    )
                    .child(control("send", Role::Button, "Send").child("Send")),
            )
            .child(
                div()
                    .id("list")
                    .role(Role::List)
                    .flex()
                    .flex_col()
                    .children(["One", "Two"].into_iter().enumerate().map(|(i, item)| {
                        div()
                            .id(("item", i))
                            .role(Role::ListItem)
                            .aria_label(item)
                            .aria_position_in_set(i + 1)
                            .aria_size_of_set(2)
                            .child(item)
                    })),
            )
            .child(
                div()
                    .id("details")
                    .role(Role::Details)
                    .flex()
                    .flex_col()
                    .child(
                        control("more", Role::DisclosureTriangle, "More")
                            .aria_expanded(true)
                            .child("More"),
                    )
                    .child(text!(id = "details-text", "Details text.")),
            )
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{}", env!("VITRIN_GPUI_LOCKED"));
        return;
    }
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(480.), px(640.)), cx);
        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(TITLE.into()),
                    ..Default::default()
                }),
                app_id: Some("vitrin-gpui-form".into()),
                ..Default::default()
            },
            |_window, cx| cx.new(Form::new),
        );
        // A window that does not open leaves no tree to walk: say why on
        // stderr (the shim's log) and exit, rather than idle until the
        // harness's limit.
        cx.spawn(async move |_| {
            if let Err(e) = window.await {
                eprintln!("vitrin-gpui-form: the window did not open: {e:#}");
                std::process::exit(1);
            }
        })
        .detach();
        cx.activate(true);
    });
}
