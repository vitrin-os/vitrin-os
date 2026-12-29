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
//!
//! `VITRIN_A11Y_NOTES=PATH` puts the text of the file at PATH in "Notes",
//! focuses it, and shows each later change of the file: P2.2.9's long texts
//! (tests/integration/test_real_long_text.py). The text is exported the way a GPUI editor
//! exports its own, one AccessKit `TextRun` a line, which is what makes
//! AccessKit's adapter serve it over AT-SPI's Text interface. Unset, "Notes"
//! has the plain value it always had.
//!
//! `VITRIN_A11Y_ROWS=N`, beside `VITRIN_A11Y_NOTES`, adds what an agent reads
//! and acts on off screen (P2.3.10), as a11y_gtk4_app.py says in full: two
//! lists of N rows ("Messages", all of whose rows are elements in every frame,
//! and "Contacts", a `uniform_list`, which makes the rows near the view), "Go
//! to line", and the app's two receipts. "Notes" then takes what is typed at
//! its caret, and draws the caret's line.

use std::ops::Range;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    A11ySubtreeBuilder, App, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, Role,
    SharedString, Stateful, Toggled, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb,
    size, text, uniform_list,
};

/// The window's title, as every column's app names it.
const TITLE: &str = "Vitrin form";

struct Form {
    heading: SharedString,
    /// The text of `VITRIN_A11Y_NOTES`'s file, and the handle that focuses it.
    notes: Option<(SharedString, FocusHandle)>,
    /// `VITRIN_A11Y_ROWS`'s part of the window.
    far: Option<Far>,
}

/// The two lists, "Go to line", and what the app says happened to them.
struct Far {
    rows: usize,
    pressed: SharedString,
    /// What is typed in "Go to line" so far, and the handle that focuses it.
    line: String,
    line_focus: FocusHandle,
    /// Where in "Notes" the caret is, in bytes.
    caret: usize,
}

impl Form {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let notes = std::env::var("VITRIN_A11Y_NOTES").ok().map(|path| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut on_disk = std::fs::read_to_string(&path).unwrap_or_default();
            let text = on_disk.clone().into();
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    let Ok(text) = std::fs::read_to_string(&path) else { continue };
                    if text == on_disk {
                        continue;
                    }
                    on_disk.clone_from(&text);
                    let updated = this.update(cx, |form, cx| {
                        if let Some((held, _)) = &mut form.notes {
                            *held = text.into();
                            cx.notify();
                        }
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            })
            .detach();
            (text, focus)
        });
        let rows = std::env::var("VITRIN_A11Y_ROWS").ok().and_then(|v| v.parse().ok());
        let far = rows.filter(|&rows| rows > 0).map(|rows| Far {
            rows,
            pressed: "pressed: nothing".into(),
            line: String::new(),
            line_focus: cx.focus_handle(),
            caret: 0,
        });
        Self { heading: "Sign in".into(), notes, far }
    }

    /// A key in "Go to line": Enter puts the caret at the end of the line whose
    /// number is there, and gives "Notes" the focus.
    fn key_in_line(&mut self, key: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(far), Some((text, focus))) = (&mut self.far, &self.notes) else { return };
        match typed(key) {
            Some("\n") => {
                let line = std::mem::take(&mut far.line).parse().unwrap_or(1);
                let before: usize = text.split_inclusive('\n').take(line).map(str::len).sum();
                far.caret = before - usize::from(text[..before].ends_with('\n'));
                window.focus(focus, cx);
            }
            Some(typed) => far.line.push_str(typed),
            None => return,
        }
        cx.notify();
    }

    /// A key in "Notes": what it types goes in at the caret.
    fn key_in_notes(&mut self, key: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(far), Some((text, _)), Some(typed)) =
            (&mut self.far, &mut self.notes, typed(key))
        else {
            return;
        };
        let mut edited = text.to_string();
        edited.insert_str(far.caret, typed);
        far.caret += typed.len();
        *text = edited.into();
        cx.notify();
    }

    /// The two lists beside the form, with the app's word on what was clicked.
    /// "Messages" is as high as the window and stands in its middle. AccessKit's
    /// adapter gives a scroll view the role of a plain panel, so the tree does
    /// not say what cuts a row off: an agent's SDK turns the wheel in the middle
    /// of the window, and takes a row that is under the edge of a lower list for
    /// one in view (docs/book/src/limits.md).
    fn lists(far: &Far, cx: &mut Context<Self>) -> gpui::Div {
        let rows = far.rows;
        let messages: Vec<_> = (0..rows).map(|i| list_row("Message", i, cx)).collect();
        let contacts = cx.processor(move |_, range: Range<usize>, _, cx| {
            range.map(|i| list_row("Contact", i, cx).aria_position_in_set(i)).collect::<Vec<_>>()
        });
        div()
            .flex()
            .gap_2()
            .flex_1()
            .child(
                div()
                    .id("messages-view")
                    .role(Role::ScrollView)
                    .h_full()
                    .flex_1()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .id("messages")
                            .role(Role::List)
                            .aria_label("Messages")
                            .flex()
                            .flex_col()
                            .children(messages),
                    ),
            )
            .child(
                div()
                    .id("contacts")
                    .role(Role::List)
                    .aria_label("Contacts")
                    // AccessKit takes the total from the list, not from a row.
                    .aria_size_of_set(rows)
                    .h_full()
                    .flex_1()
                    .child(uniform_list("contacts-rows", rows, contacts).h_full()),
            )
    }
}

/// What a key types, or nothing.
fn typed(key: &KeyDownEvent) -> Option<&str> {
    match key.keystroke.key.as_str() {
        "enter" => Some("\n"),
        _ => key.keystroke.key_char.as_deref(),
    }
}

/// The line of `text` that `caret` is in, with its number, counted from 1.
fn line_at(text: &str, caret: usize) -> (usize, &str) {
    let start = text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let end = text[caret..].find('\n').map_or(text.len(), |at| caret + at);
    (text[..start].matches('\n').count() + 1, &text[start..end])
}

/// Row `i` of a list. Clicked, it says so.
fn list_row(what: &str, i: usize, cx: &mut Context<Form>) -> Stateful<gpui::Div> {
    let name = SharedString::from(format!("{what} {}", i + 1));
    let said = name.clone();
    div()
        .id(name.clone())
        .role(Role::ListItem)
        .aria_label(name.clone())
        .h(px(20.))
        .flex_none()
        .on_click(cx.listener(move |form, _, _, cx| {
            if let Some(far) = &mut form.far {
                far.pressed = format!("pressed: {said}").into();
                cx.notify();
            }
        }))
        .child(name)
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

/// `text` as an editor's node carries it: one `TextRun` child a line, its line
/// break at its end.
fn text_runs(text: &str, notes: &mut A11ySubtreeBuilder) {
    /// GPUI names no `accesskit::Node`, but it hands one out.
    fn blank<T: Default>(_like: &T) -> T {
        T::default()
    }
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let mut run = blank(notes.parent_node());
        run.set_role(Role::TextRun);
        run.set_value(line);
        run.set_character_lengths(line.chars().map(|c| c.len_utf8() as u8).collect::<Vec<_>>());
        let id = notes.synthetic_node_id(i);
        notes.push_child(id, run);
    }
}

impl Render for Form {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let caret = self.far.as_ref().map_or(0, |far| far.caret);
        let (line, line_text) =
            self.notes.as_ref().map_or((1, ""), |(text, _)| line_at(text, caret));
        let line_text = line_text.to_owned();
        let notes = control("notes", Role::MultilineTextInput, "Notes");
        let notes = match self.notes.clone() {
            None => notes.aria_value("a\nb").child("a b"),
            Some((text, focus)) => notes
                .track_focus(&focus)
                .on_key_down(cx.listener(Self::key_in_notes))
                .when(self.far.is_some(), |notes| notes.max_w(px(400.)).truncate())
                .child(line_text.clone())
                .a11y_synthetic_children(move |notes| text_runs(&text, notes)),
        };
        let go_to_line = self.far.as_ref().map(|far| {
            let field = control("go-to-line", Role::TextInput, "Go to line")
                .track_focus(&far.line_focus)
                .on_key_down(cx.listener(Self::key_in_line))
                .aria_value(far.line.clone())
                .child(format!("{} ", far.line));
            let says = SharedString::from(format!("line {line}: {line_text}"));
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(row("Go to line", field))
                .child(text!(id = "line", says))
                .child(text!(id = "pressed", far.pressed.clone()))
        });
        let lists = self.far.as_ref().map(|far| Self::lists(far, cx));
        let form = div()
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
                    .child(row("Notes", notes))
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
            .children(go_to_line);
        match lists {
            None => form.into_any_element(),
            Some(lists) => div()
                .size_full()
                .flex()
                .bg(rgb(0xffffff))
                .child(form.w(px(480.)))
                .child(lists.text_color(rgb(0x000000)))
                .into_any_element(),
        }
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
            |window, cx| cx.new(|cx| Form::new(window, cx)),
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
