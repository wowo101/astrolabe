// SPDX-License-Identifier: MPL-2.0
//! Live autocompletion UI for the console input (the `console` feature).
//!
//! As you type, suggestions appear: this directory's **history** lines that extend
//! the input, then completions for the token under the cursor. **One match** shows
//! as **ghost text** (dimmed, inline) accepted with Tab; **several** show in a
//! **dropdown** at the token, navigated with ↑/↓ and accepted with Enter/Tab or a
//! click. Accepting inserts the shell-quoted replacement from `complete.rs` (which
//! holds the token and candidate logic); this owns the GTK widgets, the in-buffer
//! ghost text, and the buffer edits.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use relm4::gtk::{self, gdk, gio, pango, prelude::*};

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
    /// Byte offset in the line where `replacement` starts (the token's start; 0 for
    /// a history line).
    start: usize,
    /// Replaces the line from `start` to the cursor on accept (already shell-quoted).
    replacement: String,
    /// Add a trailing space on accept (a finished item, not a directory).
    finish: bool,
    /// Re-run completion after accepting (a directory → its contents).
    chain: bool,
}

impl Candidate {
    /// What accepting adds at the cursor when the typed text (`line[start..cursor]`)
    /// is a prefix of the replacement — the ghost text. `None` when the typed text is
    /// quoted differently, so accepting rewrites the token instead.
    fn remainder<'a>(&'a self, line: &str, cursor: usize) -> Option<&'a str> {
        let typed = line.get(self.start..cursor)?;
        self.replacement.strip_prefix(typed)
    }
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
    /// Command names on PATH (plus mise's tool bins), rescanned when a dir changes.
    commands: RefCell<complete::CommandCache>,
    /// Recent directory listings for path completion, re-read when a dir changes.
    dirs: RefCell<complete::DirCache>,
    /// `mise bin-paths` per directory (the tools a command run there would see),
    /// fetched asynchronously the first time a directory is completed in; unused
    /// when mise isn't on PATH.
    mise_bins: Rc<RefCell<HashMap<PathBuf, Vec<PathBuf>>>>,
    mise: bool,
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
            commands: RefCell::new(complete::CommandCache::default()),
            dirs: RefCell::new(complete::DirCache::default()),
            mise_bins: Rc::new(RefCell::new(HashMap::new())),
            mise: crate::actions::mise_on_path(),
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
            // `flush` may have run the refresh already (a Tab before the idle).
            if this.pending.replace(false) {
                this.refresh();
            }
        });
    }

    /// Run a scheduled refresh now, so an accept acts on suggestions for the text
    /// actually in the buffer (a fast Tab can beat the idle refresh).
    fn flush(self: &Rc<Self>) {
        if self.pending.replace(false) {
            self.refresh();
        }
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
        if token.command_position {
            self.fetch_mise_bins(&cwd);
        }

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
                            start: 0,
                            replacement: line.clone(),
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
        // A search's words aren't paths (its live results are the suggestions),
        // so a search line gets only history.
        let search_words =
            !token.command_position && token.command.as_deref().is_some_and(crate::search::is_verb);
        let cmds = if token.command_position {
            let mut dirs = complete::path_dirs();
            if let Some(bins) = self.mise_bins.borrow().get(&cwd) {
                dirs.extend(bins.iter().cloned());
            }
            self.commands.borrow_mut().commands(&dirs)
        } else {
            Rc::default()
        };
        let dirs_only = !token.command_position
            && complete::wants_directory(token.command.as_deref().unwrap_or(""));
        let found = if search_words {
            Vec::new()
        } else {
            complete::candidates(&token, &cwd, &cmds, dirs_only, &mut self.dirs.borrow_mut())
        };
        for c in found.into_iter().take(TOKEN_MAX) {
            cands.push(Candidate {
                display: c.display,
                start: token.start,
                replacement: c.replacement,
                finish: !c.is_dir,
                chain: c.is_dir,
            });
        }

        // A lone candidate the typed text is a prefix of shows as ghost text; one
        // that rewrites the token (different quoting) goes in the dropdown.
        let ghost = match cands.as_slice() {
            [only] => only.remainder(&text, cursor_byte).map(str::to_owned),
            _ => None,
        };
        match (cands.len(), ghost) {
            (0, _) => {}
            (1, Some(remainder)) => {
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
        self.flush();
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
        self.flush();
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

    /// Accept candidate `idx`: append its remainder at the cursor, or — when the
    /// typed token is quoted differently — rewrite the token with the replacement.
    /// A directory chains into completing its contents.
    fn apply(self: &Rc<Self>, idx: usize) {
        let cand = match self.cands.borrow().get(idx) {
            Some(c) => c.clone(),
            None => return,
        };
        self.applying.set(true);
        self.clear_ghost();
        let buffer = self.view.buffer();
        let (s, e) = buffer.bounds();
        let text = buffer.text(&s, &e, false).to_string();
        let cursor = buffer.cursor_position();
        let cursor_byte = char_to_byte(&text, cursor as usize);
        let space = if cand.finish { " " } else { "" };
        // Never insert an empty string — the source highlight engine asserts on a
        // zero-length insert (start_offset < end_offset).
        match cand.remainder(&text, cursor_byte) {
            Some(rest) => {
                let ins = format!("{rest}{space}");
                if !ins.is_empty() {
                    let mut at = buffer.iter_at_offset(cursor);
                    buffer.insert(&mut at, &ins);
                }
            }
            None if text.is_char_boundary(cand.start) && cand.start <= cursor_byte => {
                let mut from = buffer.iter_at_offset(byte_to_char(&text, cand.start) as i32);
                let mut to = buffer.iter_at_offset(cursor);
                buffer.delete(&mut from, &mut to);
                buffer.insert(&mut from, &format!("{}{space}", cand.replacement));
            }
            None => {}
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
        let marks = insert_ghost(&buffer, remainder);
        buffer.apply_tag(
            &self.ghost_tag,
            &buffer.iter_at_mark(&marks.0),
            &buffer.iter_at_mark(&marks.1),
        );
        *self.ghost.borrow_mut() = Some(marks);
    }

    fn clear_ghost(&self) {
        if let Some(marks) = self.ghost.borrow_mut().take() {
            remove_ghost(&self.view.buffer(), marks);
        }
    }

    /// Ask mise (once per directory, asynchronously) which tool `bin` directories a
    /// command run in `dir` would see — commands run through `mise exec`, so its
    /// tools belong in command completion. A later refresh picks them up.
    fn fetch_mise_bins(&self, dir: &std::path::Path) {
        if !self.mise || self.mise_bins.borrow().contains_key(dir) {
            return;
        }
        // Mark as fetched (empty) now so keystrokes don't spawn duplicates.
        self.mise_bins.borrow_mut().insert(dir.to_path_buf(), Vec::new());
        let launcher = gio::SubprocessLauncher::new(
            gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
        );
        launcher.set_cwd(dir);
        let argv = [std::ffi::OsStr::new("mise"), std::ffi::OsStr::new("bin-paths")];
        let Ok(proc) = launcher.spawn(&argv) else {
            return;
        };
        let bins = self.mise_bins.clone();
        let dir = dir.to_path_buf();
        proc.communicate_utf8_async(None, gio::Cancellable::NONE, move |res| {
            if let Ok((Some(out), _)) = res {
                let paths = out.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect();
                bins.borrow_mut().insert(dir, paths);
            }
        });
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

/// Insert `remainder` as ghost text at the cursor and return the marks bounding
/// it, leaving the cursor in front of it. The start mark has *right* gravity, so
/// text typed at the cursor (the ghost's start) lands in front of the mark —
/// outside the ghost range, and so not deleted with it by [`remove_ghost`].
fn insert_ghost(buffer: &gtk::TextBuffer, remainder: &str) -> (gtk::TextMark, gtk::TextMark) {
    let offset = buffer.cursor_position();
    let mut at = buffer.iter_at_offset(offset);
    buffer.insert(&mut at, remainder); // `at` is now past the ghost
    let end = buffer.create_mark(None, &at, false);
    // Created after the insert: a right-gravity mark placed first would have moved
    // past the ghost text itself.
    let start = buffer.create_mark(None, &buffer.iter_at_offset(offset), false);
    buffer.place_cursor(&buffer.iter_at_mark(&start)); // cursor before the ghost
    (start, end)
}

/// Delete the ghost text between `marks`, and the marks themselves.
fn remove_ghost(buffer: &gtk::TextBuffer, (start, end): (gtk::TextMark, gtk::TextMark)) {
    let mut s = buffer.iter_at_mark(&start);
    let mut e = buffer.iter_at_mark(&end);
    buffer.delete(&mut s, &mut e);
    buffer.delete_mark(&start);
    buffer.delete_mark(&end);
}

fn char_to_byte(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map(|(b, _)| b).unwrap_or(s.len())
}

fn byte_to_char(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text typed at the cursor while ghost text shows must survive the ghost being
    /// cleared. Needs a display (GTK init), so it's opt-in, on Broadway:
    /// `gtk4-broadwayd :9 &` then `env GDK_BACKEND=broadway BROADWAY_DISPLAY=:9
    /// cargo test --features console -- --ignored typing_before_ghost`.
    #[test]
    #[ignore = "needs a Broadway display"]
    fn typing_before_ghost_survives_clearing_it() {
        assert_eq!(std::env::var("GDK_BACKEND").as_deref(), Ok("broadway"), "stay off the desktop");
        gtk::init().expect("display");
        let buffer = gtk::TextBuffer::new(None);
        buffer.set_text("ls sr");
        buffer.place_cursor(&buffer.end_iter());
        let marks = insert_ghost(&buffer, "c/");
        let (s, e) = buffer.bounds();
        assert_eq!(buffer.text(&s, &e, false), "ls src/");
        // The user types "x" at the cursor, just in front of the ghost.
        buffer.insert_at_cursor("x");
        remove_ghost(&buffer, marks);
        let (s, e) = buffer.bounds();
        assert_eq!(buffer.text(&s, &e, false), "ls srx");
    }
}
