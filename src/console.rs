//! Chat-style command surface (the `console` feature) — the planned replacement
//! for the embedded VTE terminal.
//!
//! A fixed-height region: a scrolling history transcript on top (entries
//! bottom-anchored, chat-style), the path/git/time bar (placeholder for now),
//! and a growable multi-line input pinned at the bottom (the seam with the
//! browser). Enter submits; Shift+Enter inserts a newline. Submitted commands
//! and their output are appended to the transcript.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::gtk::{self, gdk, glib, prelude::*};

/// Height of the (revealable) transcript area; the command line sits below it.
const TRANSCRIPT_HEIGHT: i32 = 280;

/// One directory's transcript: its widget, the "no history yet" hint, and the
/// running command's live output block (label + raw accumulated text — trailing
/// newlines are held back so the transcript only ever grows).
struct Transcript {
    container: gtk::Box,
    hint: gtk::Label,
    current_output: Option<(gtk::Label, String)>,
}

pub struct Console {
    pub widget: gtk::Box,
    pub input: gtk::TextView,
    /// Wraps the scroller so opening/closing the history animates (slide).
    revealer: gtk::Revealer,
    /// Shows the current directory's transcript (its child swaps on navigation).
    scroller: gtk::ScrolledWindow,
    /// Per-directory transcripts — navigating switches which one is shown.
    transcripts: RefCell<HashMap<PathBuf, Transcript>>,
    /// Least-recently-shown directory order (front = LRU), to cap memory.
    order: RefCell<Vec<PathBuf>>,
    /// The directory whose transcript is currently shown. Shared (Rc) so the
    /// input's completion handler can resolve relative paths against it.
    current: Rc<RefCell<Option<PathBuf>>>,
}

/// Cap on retained per-directory transcripts (the least-recently-shown beyond
/// this are dropped — their scrollback is forgotten, memory stays bounded).
const MAX_TRANSCRIPTS: usize = 128;

impl Console {
    /// `breadcrumb` is the app's path bar, embedded as the seam bar between the
    /// transcript and the input. `on_submit` fires with the (trimmed, non-empty)
    /// command on Enter.
    pub fn new(breadcrumb: &gtk::Box, on_submit: impl Fn(String) + 'static) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("console");
        // Height is driven by the revealer (transcript) + the command line, so the
        // history opening/closing animates rather than snapping.
        widget.set_vexpand(false);

        // History transcript — the current directory's transcript is shown here;
        // its child swaps on navigation (per-directory history). Entries are
        // bottom-anchored via a vexpanding spacer (chat-style).
        let scroller = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        scroller.set_height_request(TRANSCRIPT_HEIGHT);
        // The revealer animates the transcript in/out (the command line stays).
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            // A gentle slide (rather than a snap) so an action revealing the
            // history to surface output doesn't startle.
            .transition_duration(350)
            .reveal_child(false)
            .child(&scroller)
            .build();
        widget.append(&revealer);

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

        // Shared with the completion handler: the current dir (for relative-path
        // completion) and a lazy cache of PATH command names.
        let current: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        let commands: Rc<RefCell<Option<Rc<Vec<String>>>>> = Rc::new(RefCell::new(None));

        // Tab-completion popup: a list of candidates below the cursor. Non-autohide
        // so it doesn't steal focus — you can keep typing to narrow it.
        let cand_store: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let cand_list = gtk::ListBox::new();
        cand_list.add_css_class("completion-list");
        let cand_scroll = gtk::ScrolledWindow::builder()
            .max_content_height(220)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&cand_list)
            .build();
        let popover = gtk::Popover::builder()
            .autohide(false)
            .has_arrow(false)
            .child(&cand_scroll)
            .build();
        popover.add_css_class("menu");
        popover.set_parent(&input);

        // Click a candidate → substitute it into the current token and refocus.
        {
            let buffer = input.buffer();
            let store = cand_store.clone();
            let popover = popover.clone();
            let input = input.clone();
            cand_list.connect_row_activated(move |_, row| {
                if let Some(cand) = store.borrow().get(row.index() as usize).cloned() {
                    apply_completion(&buffer, &cand, true);
                }
                popover.popdown();
                input.grab_focus();
            });
        }

        // Enter submits; Shift+Enter falls through to insert a newline; Tab
        // completes; Escape dismisses the popup. Capture phase so we intercept
        // before the TextView acts.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let buffer = input.buffer();
            let view = input.clone();
            let current = current.clone();
            let commands = commands.clone();
            let cand_store = cand_store.clone();
            let cand_list = cand_list.clone();
            let popover = popover.clone();
            keys.connect_key_pressed(move |_, keyval, _, state| {
                match keyval {
                    gdk::Key::Return | gdk::Key::KP_Enter
                        if !state.contains(gdk::ModifierType::SHIFT_MASK) =>
                    {
                        popover.popdown();
                        let (start, end) = buffer.bounds();
                        let text = buffer.text(&start, &end, false).trim().to_string();
                        buffer.set_text("");
                        if !text.is_empty() {
                            on_submit(text);
                        }
                        glib::Propagation::Stop
                    }
                    gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
                        run_completion(
                            &buffer,
                            &view,
                            &current,
                            &commands,
                            &popover,
                            &cand_list,
                            &cand_store,
                        );
                        glib::Propagation::Stop
                    }
                    gdk::Key::Escape if popover.is_visible() => {
                        popover.popdown();
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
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
            revealer,
            scroller,
            transcripts: RefCell::new(HashMap::new()),
            order: RefCell::new(Vec::new()),
            current,
        }
    }

    /// Show `dir`'s transcript (creating an empty one — with the "no history yet"
    /// hint — on first visit). Navigating between directories is switching here.
    pub fn set_dir(&self, dir: &Path) {
        if self.current.borrow().as_deref() == Some(dir) {
            return;
        }
        {
            let mut transcripts = self.transcripts.borrow_mut();
            transcripts
                .entry(dir.to_path_buf())
                .or_insert_with(make_transcript);
            let container = transcripts[dir].container.clone();
            self.scroller.set_child(Some(&container));

            // LRU bookkeeping: this dir is now most-recently-shown (back); evict
            // the least-recently-shown beyond the cap. The current dir is at the
            // back, so it's never the one dropped.
            let mut order = self.order.borrow_mut();
            order.retain(|p| p != dir);
            order.push(dir.to_path_buf());
            while order.len() > MAX_TRANSCRIPTS {
                let evicted = order.remove(0);
                transcripts.remove(&evicted);
            }
        }
        *self.current.borrow_mut() = Some(dir.to_path_buf());
    }

    /// Run `f` on the current directory's transcript, if any.
    fn with_current<R>(&self, f: impl FnOnce(&mut Transcript) -> R) -> Option<R> {
        let dir = self.current.borrow().clone()?;
        let mut transcripts = self.transcripts.borrow_mut();
        transcripts.get_mut(&dir).map(f)
    }

    /// Append the submitted command line (the `❯ …` echo) to the current dir's
    /// transcript.
    pub fn append_command(&self, command: &str) {
        self.with_current(|t| {
            t.drop_hint();
            let label = entry_label(&format!("❯ {command}"));
            label.add_css_class("console-cmd");
            t.container.append(&label);
        });
    }

    /// Append one-shot output text (e.g. an error line); live command output uses
    /// `stream_output`/`finish_output`.
    pub fn append_output(&self, text: &str) {
        let text = text.trim_end();
        if text.is_empty() {
            return;
        }
        self.with_current(|t| {
            t.drop_hint();
            let label = entry_label(text);
            label.add_css_class("console-out");
            t.container.append(&label);
        });
    }

    /// Append a chunk of the running command's output, live. The first chunk
    /// creates the output block; later chunks accumulate into it. Trailing
    /// newlines are held back from the display so a final `\n` never flashes an
    /// empty line that a later trim would remove — the transcript only grows.
    pub fn stream_output(&self, chunk: &str) {
        let chunk = strip_ansi(chunk);
        self.with_current(|t| {
            if t.current_output.is_none() {
                t.drop_hint();
                let label = entry_label("");
                label.add_css_class("console-out");
                t.container.append(&label);
                t.current_output = Some((label, String::new()));
            }
            // Labels are fine for typical command output; very large streams could
            // move to a TextView buffer later.
            let (label, acc) = t.current_output.as_mut().expect("just set");
            acc.push_str(&chunk);
            label.set_text(acc.trim_end_matches(['\n', '\r']));
        });
    }

    /// The running command finished: drop the block if it produced nothing,
    /// readying the next command. The visible text is already correct (trailing
    /// newlines were never rendered), so nothing is modified here.
    pub fn finish_output(&self) {
        self.with_current(|t| {
            if let Some((label, acc)) = t.current_output.take() {
                if acc.trim().is_empty() {
                    t.container.remove(&label);
                }
            }
        });
    }

    /// Show/hide the history transcript (animated). The command line (path bar +
    /// input) stays; only the scrollback slides in/out.
    pub fn set_history_visible(&self, show: bool) {
        self.revealer.set_reveal_child(show);
    }
}

impl Transcript {
    /// Remove the "no history yet" hint once the first entry is added.
    fn drop_hint(&self) {
        if self.hint.parent().is_some() {
            self.container.remove(&self.hint);
        }
    }
}

/// Build an empty transcript: a vexpanding spacer bottom-anchors entries
/// (chat-style), with a faint hint shown until the first command runs.
fn make_transcript() -> Transcript {
    let container = gtk::Box::new(gtk::Orientation::Vertical, 2);
    container.set_vexpand(true);
    // Horizontal inset so entry `❯` carets line up with the input prompt.
    container.add_css_class("console-transcript");
    let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    spacer.set_vexpand(true);
    container.append(&spacer);
    let hint = gtk::Label::builder()
        .label("No history in this directory yet.")
        .halign(gtk::Align::Start)
        .build();
    hint.add_css_class("console-hint");
    container.append(&hint);
    Transcript {
        container,
        hint,
        current_output: None,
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

/// Tab-completion: replace the token under the cursor (single match), fill the
/// common prefix and list the rest (several), or do nothing (none).
#[allow(clippy::too_many_arguments)]
fn run_completion(
    buffer: &gtk::TextBuffer,
    view: &gtk::TextView,
    current: &Rc<RefCell<Option<PathBuf>>>,
    commands: &Rc<RefCell<Option<Rc<Vec<String>>>>>,
    popover: &gtk::Popover,
    list: &gtk::ListBox,
    store: &Rc<RefCell<Vec<String>>>,
) {
    let (s, e) = buffer.bounds();
    let text = buffer.text(&s, &e, false).to_string();
    let cursor_byte = char_to_byte(&text, buffer.cursor_position() as usize);
    let token = crate::complete::token_at(&text, cursor_byte);
    let cwd = current
        .borrow()
        .clone()
        .unwrap_or_else(|| PathBuf::from("."));
    let cmds = commands
        .borrow_mut()
        .get_or_insert_with(|| Rc::new(crate::complete::path_commands()))
        .clone();
    let cands = crate::complete::candidates(&token, &cwd, &cmds);

    if cands.is_empty() {
        popover.popdown();
        return;
    }
    if cands.len() == 1 {
        apply_completion(buffer, &cands[0], true);
        popover.popdown();
        return;
    }
    // Several: fill the common prefix, then show the list to pick from.
    let prefix = crate::complete::common_prefix(&cands);
    if prefix.len() > token.text.len() {
        apply_completion(buffer, &prefix, false);
    }
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    for cand in &cands {
        let label = gtk::Label::builder()
            .label(display_name(cand))
            .xalign(0.0)
            .css_classes(["monospace"])
            .build();
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&label));
        list.append(&row);
    }
    *store.borrow_mut() = cands;
    point_popover_at_cursor(popover, view, buffer);
    popover.popup();
}

/// Replace the token under the cursor with `replacement`. A finished item gets a
/// trailing space (not a directory, which keeps the `/`, nor a partial prefix).
fn apply_completion(buffer: &gtk::TextBuffer, replacement: &str, finish: bool) {
    let (s, e) = buffer.bounds();
    let text = buffer.text(&s, &e, false).to_string();
    let cursor_char = buffer.cursor_position();
    let cursor_byte = char_to_byte(&text, cursor_char as usize);
    let token = crate::complete::token_at(&text, cursor_byte);
    let start_char = byte_to_char(&text, token.start) as i32;

    let mut a = buffer.iter_at_offset(start_char);
    let mut b = buffer.iter_at_offset(cursor_char);
    buffer.delete(&mut a, &mut b);

    let mut ins = replacement.to_string();
    if finish && !ins.ends_with('/') {
        ins.push(' ');
    }
    let mut at = buffer.iter_at_offset(start_char);
    buffer.insert(&mut at, &ins);
}

/// Point the completion popover just below the text cursor.
fn point_popover_at_cursor(popover: &gtk::Popover, view: &gtk::TextView, buffer: &gtk::TextBuffer) {
    let iter = buffer.iter_at_offset(buffer.cursor_position());
    let (strong, _) = view.cursor_locations(Some(&iter));
    let (x, y) =
        view.buffer_to_window_coords(gtk::TextWindowType::Widget, strong.x(), strong.y());
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x, y, 1, strong.height())));
}

fn char_to_byte(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map(|(b, _)| b).unwrap_or(s.len())
}

fn byte_to_char(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].chars().count()
}

/// Show just the basename of a candidate in the list (keeping a trailing `/`).
fn display_name(cand: &str) -> &str {
    let trimmed = cand.strip_suffix('/').unwrap_or(cand);
    match trimmed.rfind('/') {
        Some(i) => &cand[i + 1..],
        None => cand,
    }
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
