//! Chat-style command surface (the `console` feature) — the planned replacement
//! for the embedded VTE terminal.
//!
//! A fixed-height region: a scrolling history transcript on top (entries
//! bottom-anchored, chat-style), the path/git/time bar (placeholder for now),
//! and a growable multi-line input pinned at the bottom (the seam with the
//! browser). Enter submits; Shift+Enter inserts a newline. Submitted commands
//! and their output are appended to the transcript.

use std::cell::RefCell;

use relm4::gtk::{self, gdk, glib, prelude::*};

/// Fixed height of the command region (we may A/B this vs. growing later).
const HEIGHT: i32 = 320;

pub struct Console {
    pub widget: gtk::Box,
    pub input: gtk::TextView,
    history: gtk::ScrolledWindow,
    transcript: gtk::Box,
    hint: gtk::Label,
    /// The running command's output block — its label plus the raw accumulated
    /// text. The label shows the text with trailing newlines held back, so the
    /// transcript only ever grows (no post-hoc trim that would shift content).
    current_output: RefCell<Option<(gtk::Label, String)>>,
}

impl Console {
    /// `breadcrumb` is the app's path bar, embedded as the seam bar between the
    /// transcript and the input. `on_submit` fires with the (trimmed, non-empty)
    /// command on Enter.
    pub fn new(breadcrumb: &gtk::Box, on_submit: impl Fn(String) + 'static) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("console");
        widget.set_height_request(HEIGHT);
        // Fixed height: don't let the transcript's vexpand bubble up and grow it.
        widget.set_vexpand(false);

        // History transcript — entries are bottom-anchored via a vexpanding
        // spacer, so they sit just above the bar and grow upward (chat-style).
        let scroller = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let transcript = gtk::Box::new(gtk::Orientation::Vertical, 2);
        transcript.set_vexpand(true);
        // Horizontal inset so entry `❯` carets line up with the input prompt.
        transcript.add_css_class("console-transcript");
        let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        transcript.append(&spacer);
        let hint = gtk::Label::builder()
            .label("Run a command — output appears here, files update below.")
            .halign(gtk::Align::Start)
            .build();
        hint.add_css_class("console-hint");
        transcript.append(&hint);
        scroller.set_child(Some(&transcript));
        widget.append(&scroller);

        // Stick to the bottom whenever the content grows. Hooking the "upper"
        // notify (and deferring to idle) lands the scroll *after* layout — doing
        // it at append time races the allocation and leaves it stuck at the top.
        scroller
            .vadjustment()
            .connect_notify_local(Some("upper"), |adj, _| {
                let adj = adj.clone();
                glib::idle_add_local_once(move || adj.set_value(adj.upper()));
            });

        // Seam bar carrying the path (and later git/time) — the app's breadcrumb.
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bar.add_css_class("console-bar");
        bar.append(breadcrumb);
        widget.append(&bar);

        // Growable multi-line input pinned at the bottom, with a `❯` prompt that
        // lines up with the transcript's command carets.
        let input = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .cursor_visible(true)
            .build();
        input.set_hexpand(true);
        input.add_css_class("monospace");

        // Enter submits; Shift+Enter falls through to insert a newline. Capture
        // phase so we intercept Return before the TextView inserts it.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let buffer = input.buffer();
            keys.connect_key_pressed(move |_, keyval, _, state| {
                let submit = matches!(keyval, gdk::Key::Return | gdk::Key::KP_Enter)
                    && !state.contains(gdk::ModifierType::SHIFT_MASK);
                if submit {
                    let (start, end) = buffer.bounds();
                    let text = buffer.text(&start, &end, false).trim().to_string();
                    buffer.set_text("");
                    if !text.is_empty() {
                        on_submit(text);
                    }
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        input.add_controller(keys);

        let input_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        input_row.add_css_class("console-input");
        let prompt = gtk::Label::new(Some("❯"));
        prompt.add_css_class("console-prompt");
        prompt.add_css_class("monospace");
        // Top-align so the caret stays put as the input grows to multiple lines.
        prompt.set_valign(gtk::Align::Start);
        input_row.append(&prompt);
        input_row.append(&input);
        widget.append(&input_row);

        Console {
            widget,
            input,
            history: scroller,
            transcript,
            hint,
            current_output: RefCell::new(None),
        }
    }

    /// Append the submitted command line (the `❯ …` echo).
    pub fn append_command(&self, command: &str) {
        let label = entry_label(&format!("❯ {command}"));
        label.add_css_class("console-cmd");
        self.push(&label);
    }

    /// Append a command's output (skipped if empty). For one-shot text (e.g. an
    /// error line); live command output uses `stream_output`/`finish_output`.
    pub fn append_output(&self, text: &str) {
        let text = text.trim_end();
        if text.is_empty() {
            return;
        }
        let label = entry_label(text);
        label.add_css_class("console-out");
        self.push(&label);
    }

    /// Append a chunk of the running command's output, live. The first chunk
    /// creates the output block; later chunks accumulate into it. Trailing
    /// newlines are held back from the display so a final `\n` never flashes an
    /// empty line that a later trim would remove — the transcript only grows.
    pub fn stream_output(&self, chunk: &str) {
        let chunk = strip_ansi(chunk);
        let mut current = self.current_output.borrow_mut();
        let (label, acc) = current.get_or_insert_with(|| {
            let label = entry_label("");
            label.add_css_class("console-out");
            self.push(&label);
            (label, String::new())
        });
        // Labels are fine for typical command output; very large streams could
        // move to a TextView buffer later.
        acc.push_str(&chunk);
        label.set_text(acc.trim_end_matches(['\n', '\r']));
    }

    /// The running command finished: drop the block if it produced nothing,
    /// readying the next command. The visible text is already correct (trailing
    /// newlines were never rendered), so nothing is modified here.
    pub fn finish_output(&self) {
        if let Some((label, acc)) = self.current_output.borrow_mut().take() {
            if acc.trim().is_empty() {
                self.transcript.remove(&label);
            }
        }
    }

    /// Show/hide the history transcript. The command line (path bar + input)
    /// stays; only the scrollback collapses, shrinking the region to the input.
    pub fn set_history_visible(&self, show: bool) {
        self.history.set_visible(show);
        self.widget.set_height_request(if show { HEIGHT } else { -1 });
    }

    fn push(&self, child: &impl IsA<gtk::Widget>) {
        if self.hint.parent().is_some() {
            self.transcript.remove(&self.hint);
        }
        // The "upper" notify handler scrolls to the bottom once layout settles.
        self.transcript.append(child);
    }
}

fn entry_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["console-entry", "monospace"])
        .build()
}

/// Strip ANSI/VT escape sequences so captured output reads as plain text.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                // CSI: ESC [ … <final byte 0x40–0x7E>
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&n) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] … BEL or ESC \
                Some(']') => {
                    chars.next();
                    while let Some(&n) = chars.peek() {
                        chars.next();
                        if n == '\u{7}' {
                            break;
                        }
                    }
                }
                // Other two-byte escapes: drop the next char.
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::strip_ansi;

    #[test]
    fn strips_csi_color_codes() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m text"), "red text");
    }

    #[test]
    fn leaves_plain_text_untouched() {
        assert_eq!(strip_ansi("plain\nlines\there"), "plain\nlines\there");
    }
}
