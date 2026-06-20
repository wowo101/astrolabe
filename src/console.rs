//! Chat-style command surface (the `console` feature) — the planned replacement
//! for the embedded VTE terminal.
//!
//! Stage 1: layout only, no execution yet. A fixed-height region with a scrolling
//! history transcript on top, the path/git/time bar, and a growable multi-line
//! input pinned at the bottom (the seam with the browser). Typing multiple lines
//! grows the input upward, pushing the bar up; the region height stays fixed and
//! history scrolls within it.

use relm4::gtk::{self, prelude::*};

/// Fixed height of the command region (we may A/B this vs. growing later).
const HEIGHT: i32 = 320;

pub struct Console {
    pub widget: gtk::Box,
    pub input: gtk::TextView,
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

impl Console {
    pub fn new() -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("console");
        widget.set_height_request(HEIGHT);
        // Fixed height: don't let the transcript's vexpand bubble up and make the
        // whole region grow (GTK compute-expand). The browser takes the slack.
        widget.set_vexpand(false);

        // History transcript — fills the slack above the bar, bottom-anchored so
        // entries sit just above it. Placeholder hint until execution lands.
        let transcript = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let hint = gtk::Label::builder()
            .label("Run a command — output appears here, files update below.")
            .valign(gtk::Align::End)
            .halign(gtk::Align::Start)
            .vexpand(true)
            .wrap(true)
            .build();
        hint.add_css_class("dim-label");
        hint.add_css_class("console-hint");
        transcript.set_child(Some(&hint));
        widget.append(&transcript);

        // Path/git/time bar — placeholder for now; the real powerline bar comes
        // in a later stage.
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bar.add_css_class("console-bar");
        let bar_label = gtk::Label::builder().label("~").xalign(0.0).build();
        bar.append(&bar_label);
        widget.append(&bar);

        // Growable multi-line input pinned at the bottom (the seam).
        let input = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .cursor_visible(true)
            .build();
        input.add_css_class("console-input");
        input.add_css_class("monospace");
        widget.append(&input);

        Console { widget, input }
    }
}
