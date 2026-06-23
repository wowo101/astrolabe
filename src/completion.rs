//! Live autocompletion UI for the console input (the `console` feature).
//!
//! As you type, suggestions appear for the token under the cursor: **one match**
//! shows as **ghost text** (dimmed, inline) accepted with Tab; **several** show
//! in a **dropdown** at the token, navigated with ↑/↓ and accepted with Enter/Tab
//! or a click. The candidate logic is pure in `complete.rs`; this owns the GTK
//! widgets, the in-buffer ghost text, and the buffer edits. (History suggestions
//! will reuse this same surface.)

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use relm4::gtk::{self, gdk, pango, prelude::*};

use crate::complete;

/// Per-directory command history (raw typed lines), shared with the Console.
pub type History = Rc<RefCell<HashMap<PathBuf, Vec<String>>>>;

/// How many history matches / token completions to offer at most.
const HISTORY_MAX: usize = 8;
const TOKEN_MAX: usize = 30;
/// Fixed dropdown width — so it can be left-aligned with the token (see `point_at`:
/// the pointing-to rect is made this wide so GtkPopover's centring leaves the
/// dropdown's left edge at the token rather than clamping it to the line start).
const POPOVER_WIDTH: i32 = 260;

#[derive(Clone)]
struct Candidate {
    /// Shown in the dropdown (the basename / command / history line).
    display: String,
    /// Text inserted at the cursor to accept (the remainder past what's typed).
    insert: String,
    /// Add a trailing space on accept (a finished item, not a directory).
    finish: bool,
    /// Re-run completion after accepting (a directory → its contents).
    chain: bool,
}

pub struct Completer {
    view: gtk::TextView,
    popover: gtk::Popover,
    list: gtk::ListBox,
    ghost_tag: gtk::TextTag,
    /// Marks bounding the current ghost text in the buffer, if shown.
    ghost: RefCell<Option<(gtk::TextMark, gtk::TextMark)>>,
    cands: RefCell<Vec<Candidate>>,
    /// The current directory, for relative-path completion (shared with Console).
    current: Rc<RefCell<Option<PathBuf>>>,
    /// Per-directory typed-command history (shared with Console).
    history: History,
    /// PATH command names, scanned once.
    commands: RefCell<Option<Rc<Vec<String>>>>,
    /// Guards re-entrancy: our own buffer edits also emit `changed`.
    applying: Cell<bool>,
    /// A refresh is already scheduled (coalesces rapid keystrokes).
    pending: Cell<bool>,
}

impl Completer {
    pub fn new(
        view: &gtk::TextView,
        current: Rc<RefCell<Option<PathBuf>>>,
        history: History,
    ) -> Rc<Self> {
        let buffer = view.buffer();
        let ghost_tag = buffer
            .create_tag(Some("ghost"), &[("foreground", &"#888a85")])
            .expect("ghost tag");

        let list = gtk::ListBox::new();
        list.add_css_class("completion-list");
        let scroll = gtk::ScrolledWindow::builder()
            .max_content_height(240)
            .propagate_natural_height(true)
            .width_request(POPOVER_WIDTH) // fixed width → deterministic left-align
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        let popover = gtk::Popover::builder()
            .autohide(false)
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .child(&scroll)
            .build();
        popover.add_css_class("completion-popover");
        popover.set_parent(view);

        let completer = Rc::new(Completer {
            view: view.clone(),
            popover,
            list: list.clone(),
            ghost_tag,
            ghost: RefCell::new(None),
            cands: RefCell::new(Vec::new()),
            current,
            history,
            commands: RefCell::new(None),
            applying: Cell::new(false),
            pending: Cell::new(false),
        });

        // Click a candidate → accept it, keep focus in the input.
        {
            let c = completer.clone();
            list.connect_row_activated(move |_, row| {
                c.apply(row.index() as usize);
                c.view.grab_focus();
            });
        }
        completer
    }

    /// Whether a suggestion surface is currently shown.
    pub fn active(&self) -> bool {
        self.popover.is_visible() || self.ghost.borrow().is_some()
    }

    /// Called on every buffer change. Defers the recompute to idle so we never
    /// edit the buffer *inside* the `changed` emission — doing so re-enters the
    /// GtkSourceView highlight engine and invalidates its iterators. Coalesced.
    pub fn on_changed(self: &Rc<Self>) {
        if self.applying.get() || self.pending.get() {
            return;
        }
        self.pending.set(true);
        let this = self.clone();
        gtk::glib::idle_add_local_once(move || {
            this.pending.set(false);
            this.refresh();
        });
    }

    /// Recompute suggestions for the current input.
    pub fn refresh(self: &Rc<Self>) {
        if self.applying.get() {
            return;
        }
        self.applying.set(true);
        self.clear_ghost();
        self.popover.popdown();
        self.cands.borrow_mut().clear();

        let buffer = self.view.buffer();
        let cursor = buffer.cursor_position();
        // Only suggest at the end of the line (where appending makes sense).
        let at_end = cursor == buffer.end_iter().offset();
        let (s, e) = buffer.bounds();
        let text = buffer.text(&s, &e, false).to_string();
        if !at_end || text.trim().is_empty() {
            self.applying.set(false);
            return;
        }

        let cursor_byte = char_to_byte(&text, cursor as usize);
        let token = complete::token_at(&text, cursor_byte);
        let cwd = self
            .current
            .borrow()
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));

        let mut cands: Vec<Candidate> = Vec::new();

        // History first: this directory's past typed commands that extend the
        // whole line (most recent first, deduped) — the daily-driver win.
        {
            let history = self.history.borrow();
            if let Some(lines) = history.get(&cwd) {
                let mut seen = HashSet::new();
                for line in lines.iter().rev() {
                    if line.len() > text.len()
                        && line.starts_with(text.as_str())
                        && seen.insert(line.as_str())
                    {
                        cands.push(Candidate {
                            display: line.clone(),
                            insert: line[text.len()..].to_string(),
                            finish: false,
                            chain: false,
                        });
                        if cands.len() >= HISTORY_MAX {
                            break;
                        }
                    }
                }
            }
        }

        // Then token completion: command names (command position) or paths. A
        // directory-only command (cd, …) restricts path matches to directories.
        let cmds = self
            .commands
            .borrow_mut()
            .get_or_insert_with(|| Rc::new(complete::path_commands()))
            .clone();
        let dirs_only = !token.command_position
            && complete::wants_directory(text.split_whitespace().next().unwrap_or(""));
        for c in complete::candidates(&token, &cwd, &cmds, dirs_only)
            .into_iter()
            .take(TOKEN_MAX)
        {
            let is_dir = c.ends_with('/');
            cands.push(Candidate {
                display: display_name(&c).to_string(),
                insert: c[token.text.len()..].to_string(),
                finish: !is_dir,
                chain: is_dir,
            });
        }

        match cands.len() {
            0 => {}
            1 => {
                let remainder = cands[0].insert.clone();
                *self.cands.borrow_mut() = cands;
                self.show_ghost(&remainder);
            }
            _ => {
                // Anchor the dropdown under the fragment being completed — the
                // basename (after the last `/`), not the whole token.
                let anchor = token
                    .text
                    .rfind('/')
                    .map(|i| token.start + i + 1)
                    .unwrap_or(token.start);
                self.show_dropdown(&cands, anchor, &text);
                *self.cands.borrow_mut() = cands;
            }
        }
        self.applying.set(false);
    }

    /// Accept a suggestion via **Tab**: the ghost, or the dropdown's selected row
    /// (or its first if none selected). Returns whether anything was accepted.
    pub fn accept(self: &Rc<Self>) -> bool {
        if self.popover.is_visible() {
            let idx = self
                .list
                .selected_row()
                .map(|r| r.index() as usize)
                .unwrap_or(0);
            self.apply(idx);
            true
        } else if self.ghost.borrow().is_some() {
            self.apply(0);
            true
        } else {
            false
        }
    }

    /// Accept via **Enter**: only an *explicitly selected* dropdown row (so Enter
    /// otherwise submits the line). A lone ghost is Tab-only.
    pub fn accept_selected(self: &Rc<Self>) -> bool {
        if self.popover.is_visible() {
            if let Some(row) = self.list.selected_row() {
                self.apply(row.index() as usize);
                return true;
            }
        }
        false
    }

    /// Move the dropdown selection (↑/↓), wrapping; the first ↓/↑ starts it.
    pub fn move_selection(&self, delta: i32) -> bool {
        if !self.popover.is_visible() {
            return false;
        }
        let n = self.cands.borrow().len() as i32;
        if n == 0 {
            return false;
        }
        let next = match self.list.selected_row() {
            Some(r) => (r.index() + delta).rem_euclid(n),
            None if delta > 0 => 0,
            None => n - 1,
        };
        if let Some(row) = self.list.row_at_index(next) {
            self.list.select_row(Some(&row));
        }
        true
    }

    /// Replace the whole input line *without* triggering completion — used for
    /// history recall (↑/↓), where a popped dropdown would hijack the next arrow
    /// key. The `applying` guard makes `on_changed` skip the resulting `changed`.
    pub fn set_line(&self, text: &str) {
        self.applying.set(true);
        self.clear_ghost();
        self.popover.popdown();
        self.cands.borrow_mut().clear();
        let buffer = self.view.buffer();
        buffer.set_text(text);
        buffer.place_cursor(&buffer.end_iter());
        self.applying.set(false);
    }

    /// Dismiss any suggestion (Escape, and before submit so ghost text isn't run).
    pub fn dismiss(&self) -> bool {
        let had = self.active();
        self.applying.set(true);
        self.clear_ghost();
        self.popover.popdown();
        self.cands.borrow_mut().clear();
        self.applying.set(false);
        had
    }

    /// Insert candidate `idx` at the cursor; chain into a directory's contents.
    fn apply(self: &Rc<Self>, idx: usize) {
        let cand = match self.cands.borrow().get(idx) {
            Some(c) => c.clone(),
            None => return,
        };
        self.applying.set(true);
        self.clear_ghost();
        let buffer = self.view.buffer();
        let mut ins = cand.insert;
        if cand.finish && !ins.ends_with('/') {
            ins.push(' ');
        }
        // Never insert an empty string — the source highlight engine asserts on a
        // zero-length insert (start_offset < end_offset).
        if !ins.is_empty() {
            let mut at = buffer.iter_at_offset(buffer.cursor_position());
            buffer.insert(&mut at, &ins);
        }
        self.popover.popdown();
        self.cands.borrow_mut().clear();
        self.applying.set(false);
        // A directory keeps completing (its contents); files/commands/history stop.
        if cand.chain {
            self.refresh();
        }
    }

    fn show_ghost(&self, remainder: &str) {
        if remainder.is_empty() {
            return;
        }
        let buffer = self.view.buffer();
        // Keep the ghost dim *over* any syntax highlighting (which adds its own
        // tags) by making ours the highest priority.
        self.ghost_tag
            .set_priority((buffer.tag_table().size() - 1).max(0));
        let mut at = buffer.iter_at_offset(buffer.cursor_position());
        let start = buffer.create_mark(None, &at, true); // left gravity: stays at start
        buffer.insert(&mut at, remainder); // `at` is now past the ghost
        let end = buffer.create_mark(None, &at, false);
        buffer.apply_tag(
            &self.ghost_tag,
            &buffer.iter_at_mark(&start),
            &buffer.iter_at_mark(&end),
        );
        buffer.place_cursor(&buffer.iter_at_mark(&start)); // cursor before the ghost
        *self.ghost.borrow_mut() = Some((start, end));
    }

    fn clear_ghost(&self) {
        if let Some((start, end)) = self.ghost.borrow_mut().take() {
            let buffer = self.view.buffer();
            let mut s = buffer.iter_at_mark(&start);
            let mut e = buffer.iter_at_mark(&end);
            buffer.delete(&mut s, &mut e);
            buffer.delete_mark(&start);
            buffer.delete_mark(&end);
        }
    }

    fn show_dropdown(&self, cands: &[Candidate], anchor_byte: usize, text: &str) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        for cand in cands {
            let label = gtk::Label::builder()
                .label(&cand.display)
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::Middle)
                .css_classes(["monospace"])
                .build();
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&label));
            self.list.append(&row);
        }
        // No pre-selection: Enter submits the line until the user arrows into a
        // choice; ↓/↑ start the selection; Tab takes the first.
        self.list.select_row(gtk::ListBoxRow::NONE);
        self.point_at(anchor_byte, text);
        self.popover.popup();
    }

    /// Anchor the dropdown at `anchor_byte`, so it lines up with the completed text.
    fn point_at(&self, anchor_byte: usize, text: &str) {
        let start_char = byte_to_char(text, anchor_byte) as i32;
        let iter = self.view.buffer().iter_at_offset(start_char);
        let (strong, _) = self.view.cursor_locations(Some(&iter));
        let (x, y) =
            self.view
                .buffer_to_window_coords(gtk::TextWindowType::Widget, strong.x(), strong.y());
        // GtkPopover *centres* on the pointing-to rect, so a narrow rect at the
        // token centres the (wider) dropdown over it — which clamps to the line
        // start for tokens near the left. Make the rect as wide as the (fixed-width)
        // dropdown so its centre sits half a width right of the token, leaving the
        // dropdown's *left edge* aligned with the token.
        self.popover.set_pointing_to(Some(&gdk::Rectangle::new(
            x,
            y,
            POPOVER_WIDTH,
            strong.height(),
        )));
    }
}

fn char_to_byte(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map(|(b, _)| b).unwrap_or(s.len())
}

fn byte_to_char(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].chars().count()
}

/// Show just the basename of a candidate in the dropdown (keeping a trailing `/`).
fn display_name(cand: &str) -> &str {
    let trimmed = cand.strip_suffix('/').unwrap_or(cand);
    match trimmed.rfind('/') {
        Some(i) => &cand[i + 1..],
        None => cand,
    }
}
