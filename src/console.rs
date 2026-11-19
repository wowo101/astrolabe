//! Chat-style command surface (the `console` feature).
//!
//! Top to bottom: the current directory's history transcript (one per directory,
//! revealed and hidden by the prompt button; entries bottom-anchored, chat-style),
//! the seam bar carrying the powerline (`powerline.rs`: path breadcrumb, runtimes,
//! git, clock) and a spinner while a command runs, and a growable multi-line input
//! pinned at the bottom (the seam with the browser). Enter submits; Shift+Enter
//! inserts a newline. Submitted commands and their output are appended to the
//! transcript.

use std::cell::{Cell, RefCell};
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
    /// The prompt button, which toggles the log (its icon tracks open/closed).
    log_toggle: gtk::Button,
    /// Shows the current directory's transcript (its child swaps on navigation).
    scroller: gtk::ScrolledWindow,
    /// Per-directory transcripts — navigating switches which one is shown.
    transcripts: RefCell<HashMap<PathBuf, Transcript>>,
    /// Least-recently-shown directory order (front = LRU), to cap memory.
    order: RefCell<Vec<PathBuf>>,
    /// The directory whose transcript is currently shown. Shared (Rc) so the
    /// input's completion handler can resolve relative paths against it.
    current: Rc<RefCell<Option<PathBuf>>>,
    /// Per-directory typed-command history, the source for autosuggestion (shared
    /// with the completer). Distinct from the transcript widgets.
    history: crate::completion::History,
    /// The input's live completer — dismissed when the directory changes so a
    /// suggestion (esp. a path ghost resolved against the old dir) doesn't linger.
    completer: std::rc::Rc<crate::completion::Completer>,
    /// Position in the current directory's history while recalling with ↑/↓
    /// (`None` = at the live draft). Reset on a directory change.
    recall_idx: Rc<Cell<Option<usize>>>,
    /// Re-run a command (the transcript's per-command repeat button) — same path
    /// as typing it and pressing Enter.
    on_submit: Rc<dyn Fn(String)>,
    /// Busy spinner in the seam bar, shown while a command is running.
    spinner: gtk::Spinner,
}

/// Cap on retained typed commands per directory (for autosuggestion).
const HISTORY_PER_DIR: usize = 200;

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
        // its child swaps on navigation (per-directory history). The pane grows
        // with its content up to TRANSCRIPT_HEIGHT, then caps and scrolls
        // (propagate-natural-height + max-content-height).
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(TRANSCRIPT_HEIGHT)
            .build();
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

        // Seam bar carrying the powerline (path, runtimes, git, clock),
        // plus a spinner shown while a command runs (feedback for slow searches).
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bar.add_css_class("console-bar");
        bar.append(breadcrumb);
        let spinner = gtk::Spinner::new();
        spinner.add_css_class("console-spinner");
        spinner.set_visible(false);
        bar.append(&spinner);
        widget.append(&bar);

        // Growable multi-line input pinned at the bottom, with a `❯` prompt that
        // lines up with the transcript's command carets.
        // With `syntax`, the input is a GtkSourceView highlighting shell command
        // structure; otherwise a plain TextView. Either way we work through the
        // `gtk::TextView` base below.
        #[cfg(feature = "syntax")]
        let input: gtk::TextView = {
            use sourceview5::prelude::*;
            let view = sourceview5::View::with_buffer(&sh_buffer());
            view.set_wrap_mode(gtk::WrapMode::WordChar);
            view.set_accepts_tab(false);
            view.set_cursor_visible(true);
            view.upcast::<gtk::TextView>()
        };
        #[cfg(not(feature = "syntax"))]
        let input = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .cursor_visible(true)
            .build();
        input.set_hexpand(true);
        input.add_css_class("monospace");

        // Current directory (relative-path completion) + per-directory typed
        // history (autosuggestion), shared with the completer.
        let current: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        let history: crate::completion::History = Rc::new(RefCell::new(HashMap::new()));
        // Shared so the transcript's repeat buttons can re-run a command.
        let on_submit: Rc<dyn Fn(String)> = Rc::new(on_submit);

        // Live autocompletion: ghost text for one match, a dropdown for several.
        let completer =
            crate::completion::Completer::new(&input, current.clone(), history.clone());
        let recall_idx: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
        {
            let completer = completer.clone();
            input.buffer().connect_changed(move |_| completer.on_changed());
        }

        // Key handling (capture phase, before the TextView acts):
        //   Enter   — accept the dropdown selection, else submit the line;
        //   Tab     — accept the suggestion (ghost or selected dropdown row);
        //   ↑/↓     — move the dropdown selection;
        //   Escape  — dismiss the suggestion.
        // Shift+Enter falls through to insert a newline.
        // History recall (↑/↓ when the completion dropdown isn't showing): bring back
        // the current directory's previous typed commands, newest first, ready to
        // submit. `Down` past the newest restores the (empty) draft. Setting the
        // line goes through `completer.set_line` so it doesn't pop a dropdown that
        // would hijack the next arrow key.
        let recall = {
            let history = history.clone();
            let current = current.clone();
            let completer = completer.clone();
            let recall_idx = recall_idx.clone();
            move |delta: i32| -> bool {
                let Some(dir) = current.borrow().clone() else {
                    return false;
                };
                let lines = match history.borrow().get(&dir) {
                    Some(l) if !l.is_empty() => l.clone(),
                    _ => return false,
                };
                // Drop a stale index (e.g. carried from another directory).
                let cur = recall_idx.get().filter(|&i| i < lines.len());
                match recall_step(delta < 0, cur, lines.len()) {
                    RecallStep::Stay => false,
                    RecallStep::Go(idx) => {
                        recall_idx.set(idx);
                        let text = idx.and_then(|i| lines.get(i).cloned()).unwrap_or_default();
                        completer.set_line(&text);
                        true
                    }
                }
            }
        };

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let buffer = input.buffer();
            let completer = completer.clone();
            let on_submit = on_submit.clone();
            let recall_idx = recall_idx.clone();
            keys.connect_key_pressed(move |_, keyval, _, state| match keyval {
                gdk::Key::Return | gdk::Key::KP_Enter
                    if !state.contains(gdk::ModifierType::SHIFT_MASK) =>
                {
                    // Enter accepts only a row you've explicitly arrowed to;
                    // otherwise it submits (dismissing any ghost/dropdown first).
                    if completer.accept_selected() {
                        return glib::Propagation::Stop;
                    }
                    completer.dismiss();
                    let (start, end) = buffer.bounds();
                    let text = buffer.text(&start, &end, false).trim().to_string();
                    buffer.set_text("");
                    recall_idx.set(None);
                    if !text.is_empty() {
                        on_submit(text);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab if completer.accept() => {
                    glib::Propagation::Stop
                }
                // ↑/↓ drive the dropdown if it's open, otherwise recall history.
                gdk::Key::Down if completer.move_selection(1) => glib::Propagation::Stop,
                gdk::Key::Up if completer.move_selection(-1) => glib::Propagation::Stop,
                gdk::Key::Up if recall(-1) => glib::Propagation::Stop,
                gdk::Key::Down if recall(1) => glib::Propagation::Stop,
                gdk::Key::Escape if completer.dismiss() => glib::Propagation::Stop,
                _ => {
                    // Any other key is editing → leave the recall chain.
                    recall_idx.set(None);
                    glib::Propagation::Proceed
                }
            });
        }
        input.add_controller(keys);

        let input_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        input_row.add_css_class("console-input");
        // The prompt doubles as the log's expand/collapse toggle: ▸ when the log is
        // collapsed, ▲ (pointing up, toward the log it reveals above) when open.
        let log_toggle = gtk::Button::from_icon_name("pan-end-symbolic");
        log_toggle.add_css_class("console-prompt");
        log_toggle.add_css_class("flat");
        log_toggle.set_tooltip_text(Some("Show command log"));
        log_toggle.set_cursor_from_name(Some("pointer"));
        // Top-align so it stays put as the input grows to multiple lines.
        log_toggle.set_valign(gtk::Align::Start);
        {
            let revealer = revealer.clone();
            let btn = log_toggle.clone();
            log_toggle.connect_clicked(move |_| {
                let show = !revealer.reveals_child();
                revealer.set_reveal_child(show);
                btn.set_icon_name(if show { "pan-up-symbolic" } else { "pan-end-symbolic" });
            });
        }
        input_row.append(&log_toggle);
        input_row.append(&input);
        widget.append(&input_row);

        Console {
            widget,
            input,
            revealer,
            log_toggle,
            scroller,
            transcripts: RefCell::new(HashMap::new()),
            order: RefCell::new(Vec::new()),
            current,
            history,
            completer,
            recall_idx,
            on_submit,
            spinner,
        }
    }

    /// Show/spin (or hide/stop) the busy spinner while a command runs.
    pub fn set_busy(&self, busy: bool) {
        self.spinner.set_visible(busy);
        if busy {
            self.spinner.start();
        } else {
            self.spinner.stop();
        }
    }

    /// Record a typed command in the current directory's history (for
    /// autosuggestion). Consecutive duplicates are coalesced.
    pub fn record_history(&self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        let Some(dir) = self.current.borrow().clone() else {
            return;
        };
        let mut history = self.history.borrow_mut();
        let lines = history.entry(dir).or_default();
        if lines.last().map(String::as_str) == Some(cmd) {
            return;
        }
        lines.push(cmd.to_string());
        if lines.len() > HISTORY_PER_DIR {
            lines.remove(0);
        }
    }

    /// Show `dir`'s transcript (creating an empty one — with the "no history yet"
    /// hint — on first visit). Navigating between directories is switching here.
    pub fn set_dir(&self, dir: &Path) {
        if self.current.borrow().as_deref() == Some(dir) {
            return;
        }
        // The directory changed: drop any in-flight suggestion (a path ghost was
        // resolved against the old directory) and reset the history-recall position.
        self.completer.dismiss();
        self.recall_idx.set(None);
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
    /// transcript — syntax-highlighted, matching the input, with a repeat button.
    pub fn append_command(&self, command: &str) {
        let on_submit = self.on_submit.clone();
        self.with_current(|t| {
            t.drop_hint();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("command-row");
            // `❯` prompt as its own label (kept out of the highlighted buffer),
            // aligned with the input's prompt.
            let prompt = gtk::Label::new(Some("❯"));
            prompt.add_css_class("console-prompt");
            prompt.add_css_class("monospace");
            prompt.set_valign(gtk::Align::Start);
            row.append(&prompt);
            let entry = command_entry(command);
            entry.set_hexpand(true);
            row.append(&entry);
            // Re-run on click — same path as typing the command and pressing Enter.
            let repeat = gtk::Button::from_icon_name("view-refresh-symbolic");
            repeat.add_css_class("flat");
            repeat.add_css_class("command-repeat");
            repeat.set_tooltip_text(Some("Run again"));
            repeat.set_valign(gtk::Align::Start);
            let cmd = command.to_string();
            repeat.connect_clicked(move |_| on_submit(cmd.clone()));
            row.append(&repeat);
            t.container.append(&row);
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
        // Keep the prompt toggle's arrow in sync (e.g. reveal-on-output).
        self.log_toggle
            .set_icon_name(if show { "pan-up-symbolic" } else { "pan-end-symbolic" });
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
    // Horizontal inset so entry `❯` carets line up with the input prompt. Entries
    // are top-anchored and the pane grows down with them (see the scroller).
    container.add_css_class("console-transcript");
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

/// A `GtkSourceView` buffer set up for shell highlighting (language + the app's
/// dark scheme). Shared by the input and the transcript command entries.
#[cfg(feature = "syntax")]
fn sh_buffer() -> sourceview5::Buffer {
    use sourceview5::prelude::*;
    let buffer = sourceview5::Buffer::new(None);
    if let Some(lang) = sourceview5::LanguageManager::default().language("sh") {
        buffer.set_language(Some(&lang));
    }
    if let Some(scheme) = crate::preview::pick_scheme() {
        buffer.set_style_scheme(Some(&scheme));
    }
    buffer.set_highlight_syntax(true);
    buffer
}

/// A transcript command entry — *just the command*, syntax-highlighted (the `❯`
/// prompt is a separate label in `append_command`; putting it in the buffer threw
/// off the shell lexer so nothing highlighted). With `syntax`, a read-only
/// GtkSourceView matching the input; otherwise a plain label.
#[cfg(feature = "syntax")]
fn command_entry(command: &str) -> gtk::Widget {
    use sourceview5::prelude::*;
    let buffer = sh_buffer();
    buffer.set_text(command);
    let view = sourceview5::View::with_buffer(&buffer);
    view.set_editable(false);
    view.set_cursor_visible(false);
    view.set_monospace(true);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_left_margin(0);
    view.set_right_margin(0);
    view.set_top_margin(0);
    view.set_bottom_margin(0);
    // The scheme paints its own background; we want the transcript's, with only
    // the token colours kept (see `.command-view` in the CSS).
    view.add_css_class("command-view");
    view.add_css_class("console-cmd");
    view.upcast()
}

#[cfg(not(feature = "syntax"))]
fn command_entry(command: &str) -> gtk::Widget {
    let label = entry_label(command);
    label.add_css_class("console-cmd");
    label.upcast()
}

/// The outcome of an ↑/↓ history-recall keystroke.
#[derive(Debug, PartialEq)]
enum RecallStep {
    /// Do nothing (↓ already at the live draft, or empty history).
    Stay,
    /// Show this position — `None` is the live draft (empty line), `Some(i)` is
    /// `history[i]` (oldest = 0, newest = `len - 1`).
    Go(Option<usize>),
}

/// Where ↑/↓ moves in history. `older` = ↑ (toward older); `cur` is the current
/// position (`None` = at the live draft); `len` is the history length.
fn recall_step(older: bool, cur: Option<usize>, len: usize) -> RecallStep {
    if len == 0 {
        return RecallStep::Stay;
    }
    match (older, cur) {
        (true, None) => RecallStep::Go(Some(len - 1)),        // ↑ from draft → newest
        (true, Some(i)) => RecallStep::Go(Some(i.saturating_sub(1))), // ↑ → older (clamp at 0)
        (false, Some(i)) if i + 1 < len => RecallStep::Go(Some(i + 1)), // ↓ → newer
        (false, Some(_)) => RecallStep::Go(None),             // ↓ past newest → draft
        (false, None) => RecallStep::Stay,                    // ↓ at draft → nothing
    }
}

/// Strip ANSI/VT escape sequences and apply carriage returns, so a whole captured
/// output reads as plain text (a `\r`-redrawn progress line keeps its last state).
/// For output arriving in chunks, keep one [`AnsiStripper`] per stream and feed its
/// output through [`append_with_cr`], so sequences and `\r\n` split across chunks
/// are handled too.
pub fn strip_ansi(s: &str) -> String {
    let mut stripper = AnsiStripper::default();
    let mut text = stripper.push(s);
    text.push_str(&stripper.finish());
    let mut out = String::with_capacity(text.len());
    append_with_cr(&mut out, &text);
    out
}

/// Append stripped output to `acc`, applying each lone `\r` (as emitted by
/// [`AnsiStripper`]) as "back to the start of the line": the current line so far
/// is dropped, so the text after it replaces it.
pub fn append_with_cr(acc: &mut String, text: &str) {
    for (i, part) in text.split('\r').enumerate() {
        if i > 0 {
            acc.truncate(acc.rfind('\n').map_or(0, |n| n + 1));
        }
        acc.push_str(part);
    }
}

/// Where [`AnsiStripper`] is within an escape sequence.
#[derive(Default, Clone, Copy, PartialEq)]
enum Esc {
    #[default]
    Ground,
    /// After ESC.
    Escape,
    /// ESC followed by intermediate bytes (e.g. `ESC ( B`), awaiting the final byte.
    Intermediate,
    /// CSI: `ESC [` params … final byte 0x40–0x7E.
    Csi,
    /// OSC / DCS / SOS / PM / APC string, ended by BEL or ST (`ESC \`).
    Str,
    /// ESC inside a string — `\` completes the ST.
    StrEscape,
}

/// Streaming ANSI/VT escape stripper: state carries across [`push`](Self::push)
/// calls, so a sequence split between two chunks is still removed. Drops C0
/// controls other than `\t`/`\n`; turns `\r\n` into `\n` (also when split across
/// chunks) and passes a lone `\r` through for [`append_with_cr`].
#[derive(Default)]
pub struct AnsiStripper {
    state: Esc,
    /// A `\r` ended the previous chunk; whether it is a lone CR depends on the
    /// next char.
    cr: bool,
}

impl AnsiStripper {
    pub fn push(&mut self, chunk: &str) -> String {
        let mut out = String::with_capacity(chunk.len());
        for c in chunk.chars() {
            self.step(c, &mut out);
        }
        out
    }

    /// End of stream: a pending `\r` with nothing after it changes nothing.
    pub fn finish(&mut self) -> String {
        self.cr = false;
        self.state = Esc::Ground;
        String::new()
    }

    fn step(&mut self, c: char, out: &mut String) {
        match self.state {
            Esc::Ground => {
                if std::mem::take(&mut self.cr) {
                    if c == '\n' {
                        out.push('\n');
                        return;
                    }
                    out.push('\r');
                }
                match c {
                    '\u{1b}' => self.state = Esc::Escape,
                    '\r' => self.cr = true,
                    '\n' | '\t' => out.push(c),
                    c if c.is_control() => {} // BEL, backspace, C1, DEL…
                    c => out.push(c),
                }
            }
            Esc::Escape => {
                self.state = match c {
                    '[' => Esc::Csi,
                    ']' | 'P' | 'X' | '^' | '_' => Esc::Str,
                    '\u{20}'..='\u{2f}' => Esc::Intermediate,
                    '\u{1b}' => Esc::Escape,
                    _ => Esc::Ground, // a two-byte escape: drop its final char
                }
            }
            Esc::Intermediate => {
                if !('\u{20}'..='\u{2f}').contains(&c) {
                    self.state = Esc::Ground;
                }
            }
            Esc::Csi => {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    self.state = Esc::Ground;
                }
            }
            Esc::Str => match c {
                '\u{7}' => self.state = Esc::Ground,
                '\u{1b}' => self.state = Esc::StrEscape,
                _ => {}
            },
            Esc::StrEscape => {
                if c == '\\' {
                    self.state = Esc::Ground;
                } else {
                    // Not an ST: the ESC began a new sequence.
                    self.state = Esc::Escape;
                    self.step(c, out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{append_with_cr, recall_step, strip_ansi, AnsiStripper, RecallStep};

    #[test]
    fn strips_csi_color_codes() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m text"), "red text");
    }

    #[test]
    fn strips_osc_with_st_terminator() {
        assert_eq!(strip_ansi("\u{1b}]0;title\u{1b}\\text"), "text");
    }

    #[test]
    fn strips_charset_designation() {
        assert_eq!(strip_ansi("\u{1b}(Bplain"), "plain");
    }

    #[test]
    fn carriage_return_rewrites_the_line() {
        assert_eq!(strip_ansi("50%\r100%\ndone\r\n"), "100%\ndone\n");
        assert_eq!(strip_ansi("progress\r"), "progress");
    }

    #[test]
    fn strips_dcs_and_drops_stray_controls() {
        assert_eq!(strip_ansi("a\u{1b}P1$r0m\u{1b}\\b\u{7}c\u{8}"), "abc");
        // An ESC inside a string that isn't ST starts a new sequence.
        assert_eq!(strip_ansi("\u{1b}]0;t\u{1b}[31mx"), "x");
        assert_eq!(strip_ansi("\u{1b}]0;t\u{7}\u{1b}[1mx\u{1b}[0m"), "x");
    }

    #[test]
    fn sequences_split_across_chunks() {
        let whole = "\u{1b}[31mred\u{1b}[0m \u{1b}]0;title\u{1b}\\ok\r\nnext 1%\r2%\n";
        let expected = strip_ansi(whole);
        assert_eq!(expected, "red ok\n2%\n"); // the CR drops the line so far
        let chars: Vec<char> = whole.chars().collect();
        for cut in 0..=chars.len() {
            let (a, b): (String, String) =
                (chars[..cut].iter().collect(), chars[cut..].iter().collect());
            let mut s = AnsiStripper::default();
            let mut acc = String::new();
            append_with_cr(&mut acc, &s.push(&a));
            append_with_cr(&mut acc, &s.push(&b));
            append_with_cr(&mut acc, &s.finish());
            assert_eq!(acc, expected, "cut at {cut}");
        }
    }

    #[test]
    fn leaves_plain_text_untouched() {
        assert_eq!(strip_ansi("plain\nlines\there"), "plain\nlines\there");
    }

    #[test]
    fn recall_walks_history_newest_first() {
        // 3 commands: index 2 is newest. ↑ from draft → newest, then older, clamping at 0.
        assert_eq!(recall_step(true, None, 3), RecallStep::Go(Some(2)));
        assert_eq!(recall_step(true, Some(2), 3), RecallStep::Go(Some(1)));
        assert_eq!(recall_step(true, Some(1), 3), RecallStep::Go(Some(0)));
        assert_eq!(recall_step(true, Some(0), 3), RecallStep::Go(Some(0))); // clamp at oldest
    }

    #[test]
    fn recall_down_returns_to_draft() {
        assert_eq!(recall_step(false, Some(0), 3), RecallStep::Go(Some(1)));
        assert_eq!(recall_step(false, Some(2), 3), RecallStep::Go(None)); // newest → draft
        assert_eq!(recall_step(false, None, 3), RecallStep::Stay); // already at draft
    }

    #[test]
    fn recall_empty_history_does_nothing() {
        assert_eq!(recall_step(true, None, 0), RecallStep::Stay);
        assert_eq!(recall_step(false, None, 0), RecallStep::Stay);
    }
}
