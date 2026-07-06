//! Root component: the horizontal stack of Miller columns, optionally synced
//! with an embedded terminal.
//!
//! `NavState` (one directory per column + the focused index) is the single
//! source of truth for "where am I"; the column widgets are kept in sync with
//! it. Selecting an entry truncates the path to that column and, for a
//! directory, appends a new one.
//!
//! With the `terminal` feature the deepest directory is kept in sync with the
//! shell in both directions, and terminal-driven moves mutate only the columns
//! that differ (no full rebuild — see `navigate_to`).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::adw;
use relm4::factory::FactoryVecDeque;
use relm4::gtk::{self, gio, glib, prelude::*};
use relm4::prelude::*;

#[cfg(feature = "console")]
use crate::actions::*;
use crate::column::{Column, ColumnInit, ColumnInput, ColumnOutput, SortMode};
use crate::preview::{Preview, PreviewMsg};

/// The navigator's location and the single source of truth for "where am I":
/// one directory per visible column (`path[0]` is the root), plus which column
/// the keyboard acts on. The column widgets are kept in sync with this.
struct NavState {
    path: Vec<PathBuf>,
    focused: usize,
}

impl NavState {
    fn root(&self) -> &Path {
        &self.path[0]
    }

    /// Deepest directory currently shown — the sync anchor for the terminal, the
    /// working directory for console commands, and the treemap's subject.
    #[cfg(any(feature = "terminal", feature = "console", feature = "treemap"))]
    fn deepest(&self) -> Option<PathBuf> {
        self.path.last().cloned()
    }
}

pub struct App {
    columns: FactoryVecDeque<Column>,
    preview: Controller<Preview>,
    /// The toplevel window, kept so the title can track the current location
    /// ("Astrolabe · <folder>").
    window: adw::ApplicationWindow,
    nav: NavState,
    /// Powerline status bar (path + git + runtimes + clock) at the seam.
    powerline: crate::powerline::Powerline,
    /// Chat-style command surface (WIP) shown above the browser.
    #[cfg(feature = "console")]
    console: crate::console::Console,
    /// Per-directory contexts (env overrides today; history later).
    #[cfg(feature = "console")]
    contexts: crate::context::Contexts,
    /// Search results pane (between the console and the browser).
    #[cfg(feature = "console")]
    results: crate::results::Results,
    /// Vertical split holding the results pane (top) over the browser (bottom),
    /// so the pane is resizable; `None` until laid out.
    #[cfg(feature = "console")]
    results_split: Option<gtk::Paned>,
    /// The in-flight search, if any (its output routes to the results pane).
    #[cfg(feature = "console")]
    search: Option<Search>,
    /// Number of commands currently running — drives the console busy spinner.
    #[cfg(feature = "console")]
    commands_running: std::cell::Cell<u32>,
    /// Whether `mise` is on PATH — if so, commands run through `mise exec` to pick
    /// up each directory's declared env (matching a real terminal there).
    #[cfg(feature = "console")]
    mise_env: bool,
    /// Back/forward navigation history (the deepest dir of each visited location)
    /// with a cursor for the current position. `nav_history_lock` suppresses
    /// pushes while moving *within* history (back/forward must not record).
    #[cfg(feature = "console")]
    nav_history: RefCell<Vec<PathBuf>>,
    #[cfg(feature = "console")]
    nav_cursor: Cell<usize>,
    #[cfg(feature = "console")]
    nav_history_lock: Cell<bool>,
    /// The current action target — what the action bar acts on (the selection).
    #[cfg(feature = "console")]
    selection: RefCell<Vec<PathBuf>>,
    /// The held set for a copy/move (mark, then paste into a directory). Empty =
    /// nothing held; `clip_mode` says whether a paste copies or moves.
    #[cfg(feature = "console")]
    clipboard: RefCell<Vec<PathBuf>>,
    #[cfg(feature = "console")]
    clip_mode: Cell<ClipMode>,
    /// Set when a *move*-paste is dispatched: the held set is cleared only when
    /// that command finishes successfully (a failed move keeps it).
    #[cfg(feature = "console")]
    clear_clipboard_on_success: Cell<bool>,
    /// Reversible actions performed this session (newest last); `ActionUndo` pops the
    /// top, runs its inverse, and moves it to `redo_stack`. Global, not per-directory:
    /// undo is "reverse my last action, wherever I am" (a *temporal* axis), unlike the
    /// per-directory transcript ("what ran *here*", a *spatial* one). Actions also
    /// cross directories (move/drag), so no single directory owns an entry.
    #[cfg(feature = "console")]
    undo_stack: RefCell<Vec<Reversible>>,
    /// Actions just undone (newest last); `ActionRedo` re-runs the top's forward. A
    /// fresh action clears this (a new branch).
    #[cfg(feature = "console")]
    redo_stack: RefCell<Vec<Reversible>>,
    /// Action-bar widgets, populated once the header is built; their sensitivity
    /// tracks history position and selection.
    #[cfg(feature = "console")]
    buttons: ActionButtons,
    /// Folder shortcuts shown in the left rail; persisted across sessions.
    #[cfg(feature = "console")]
    favourites: RefCell<Vec<crate::favourites::Favourite>>,
    /// The left rail's button container, rebuilt when the set changes.
    #[cfg(feature = "console")]
    favourites_bar: Option<gtk::Box>,
    /// Each favourite's path and its rail button, so the one matching the current
    /// location can be highlighted (without rebuilding the rail on every nav).
    #[cfg(feature = "console")]
    favourite_buttons: RefCell<Vec<(PathBuf, gtk::Button)>>,
    /// The columns scroller's horizontal adjustment, so navigation can explicitly
    /// reveal the deepest column (rather than auto-snapping to the right edge on any
    /// width change). `None` until laid out.
    columns_hadj: Option<gtk::Adjustment>,
    /// The width every new column opens at — a quarter of a half-screen window
    /// (≈ monitor width / 8), computed once at startup. Columns keep it: adding or
    /// removing columns, and resizing the window, never rescale them; only a manual
    /// drag (or double-click-to-fit) on a column's handle changes its width.
    default_col_width: i32,
    /// The column currently showing a cross-modal hover highlight, so a hover can
    /// be sent to just the owning column (and the previous one cleared) instead of
    /// broadcast to every column.
    last_hover_col: Cell<Option<usize>>,
    /// Shared with every column: search hits routed into the browser (directory
    /// badges + matched-file highlight). Filled while the results pane is open,
    /// cleared when it closes. Empty in builds without the console/search.
    search_hits: crate::column::SharedSearch,
    /// Shared with every column's hidden-files filter.
    show_hidden: Rc<Cell<bool>>,
    /// The show-hidden eye toggle, so a navigation into a hidden path can switch it
    /// on (and keep the button in sync). `None` until the header is built.
    show_hidden_toggle: Option<gtk::ToggleButton>,
    /// Shared with every column's sorter — one switch re-sorts them all.
    sort_mode: Rc<Cell<SortMode>>,
    /// Shared with every column: whether a copy/move set is held (the context
    /// menu shows Paste only when it is).
    clipboard_held: Rc<Cell<bool>>,
    #[cfg(feature = "terminal")]
    terminal: Box<dyn crate::terminal::TerminalBackend>,
    /// Treemap "insight" view: a third, co-visible pane below the browser.
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    treemap: crate::treemap::Treemap,
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    treemap_visible: Cell<bool>,
    /// Resizable split holding the columns (top) and the bottom pane.
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    split: Option<gtk::Paned>,
    /// Bottom pane: a stack switching between the map (a directory's contents)
    /// and the file preview (a file's contents). Same pane, two views of "what's
    /// in the selection" — so the columns stay free of file-preview chrome.
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    bottom_stack: Option<gtk::Stack>,
    /// The map's expand/collapse toggle in the always-visible seam bar (its arrow
    /// tracks open/closed).
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    map_toggle: Option<gtk::Button>,
    /// The split divider position to restore when the map is re-expanded (0 = none
    /// yet, fall back to a balanced 50%).
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    map_expanded_pos: Cell<i32>,
    /// The in-flight expand/collapse animation of the split divider (kept alive
    /// while it plays; replaced on each toggle).
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    map_anim: RefCell<Option<adw::TimedAnimation>>,
}

/// The action-bar widgets, filled in once the header is built (`None` until then).
/// Grouped rather than scattered across a dozen `App` fields because they're
/// created and refreshed as a unit — `update_action_bar` walks them together,
/// tying each one's sensitivity to history position and selection.
#[cfg(feature = "console")]
#[derive(Default)]
struct ActionButtons {
    back: Option<gtk::Button>,
    forward: Option<gtk::Button>,
    undo: Option<gtk::Button>,
    redo: Option<gtk::Button>,
    trash: Option<gtk::Button>,
    compress: Option<gtk::Button>,
    copy: Option<gtk::Button>,
    cut: Option<gtk::Button>,
    paste: Option<gtk::Button>,
    /// Dim label showing the held set ("Copy 3" / "Move 1"), hidden when empty.
    clip_label: Option<gtk::Label>,
}

/// An in-flight search: the typed query (for the pane title) and the directory it
/// runs in (results resolve relative to it).
#[cfg(feature = "console")]
struct Search {
    query: String,
    base: PathBuf,
}

/// Keyboard navigation directions (arrows or vim hjkl).
#[derive(Debug)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug)]
pub enum AppMsg {
    /// An entry was selected in the column at `index`.
    ColumnSelected {
        index: usize,
        file: gio::File,
        is_dir: bool,
    },
    /// Several entries selected in the column at `index` — a set to act on.
    ColumnMultiSelected {
        index: usize,
        count: usize,
        total_size: u64,
        paths: Vec<PathBuf>,
    },
    /// The pointer is hovering an entry (path) — cross-modal highlight.
    Hover(Option<PathBuf>),
    /// Keyboard navigation within/between columns.
    Nav(Nav),
    /// Jump to a directory (breadcrumb click).
    NavigateTo(PathBuf),
    /// Toggle whether hidden files are shown.
    SetShowHidden(bool),
    /// Change the sort mode (re-sorts every column). The switch is in the console
    /// build's action bar.
    #[cfg(feature = "console")]
    SetSort(SortMode),
    /// The shell reported a new working directory (terminal → navigator).
    #[cfg(feature = "terminal")]
    TerminalCd(PathBuf),
    /// Force the terminal to the current folder (discard input + cd).
    #[cfg(feature = "terminal")]
    CatchUp,
    /// Action bar: step back/forward through navigation history.
    #[cfg(feature = "console")]
    NavBack,
    #[cfg(feature = "console")]
    NavForward,
    /// Action bar: move the current selection to the trash (no confirmation).
    #[cfg(feature = "console")]
    ActionTrash,
    /// Space: quick-look the selected file in a floating window (GNOME Sushi).
    #[cfg(feature = "console")]
    QuickLook,
    /// Action bar: hold the current selection for a copy / move (mark step).
    #[cfg(feature = "console")]
    ActionCopy,
    #[cfg(feature = "console")]
    ActionCut,
    /// Action bar / menu: drop the held set into a directory (the paste step).
    /// `None` = the current (deepest) dir; `Some` = a specific column's dir.
    #[cfg(feature = "console")]
    ActionPaste(Option<PathBuf>),
    /// Action bar: begin an inline rename of the selected item.
    #[cfg(feature = "console")]
    ActionRename,
    /// Action bar / menu: create a new folder and rename it. `None` = the current
    /// (deepest) dir; `Some` = a specific column's dir (from a right-click).
    #[cfg(feature = "console")]
    ActionNewFolder(Option<PathBuf>),
    /// Action bar: zip the selection into an archive in the current directory.
    #[cfg(feature = "console")]
    ActionCompress,
    /// An inline rename was committed in a column — run the `mv`.
    #[cfg(feature = "console")]
    ColumnRenamed { old_path: PathBuf, new_name: String },
    /// Paths were drag-and-dropped onto a directory — move (or copy, with Ctrl).
    #[cfg(feature = "console")]
    ColumnDropped {
        srcs: Vec<PathBuf>,
        dest: PathBuf,
        copy: bool,
    },
    /// A right-click set the action target (without navigating into it).
    #[cfg(feature = "console")]
    ColumnContextTarget { index: usize, path: PathBuf },
    /// Run a command. `reveal` opens the history immediately (typed commands);
    /// actions pass `false` so they don't barge the history open — it reveals
    /// itself only if the command produces output (see `CommandOutput`). `commit`, if
    /// set, records the command on the undo/redo stacks once it succeeds.
    #[cfg(feature = "console")]
    RunCommand {
        cmd: String,
        reveal: bool,
        commit: Option<UndoCommit>,
    },
    /// Undo the last reversible action (action bar / Ctrl+Z in the browser): pop the
    /// undo stack and run its inverse.
    #[cfg(feature = "console")]
    ActionUndo,
    /// Redo the last undone action (action bar / Ctrl+Shift+Z): pop the redo stack
    /// and re-run its forward command.
    #[cfg(feature = "console")]
    ActionRedo,
    /// Paste into `dest` after the user confirmed overwriting existing items (skips
    /// the conflict check that `ActionPaste` runs first).
    #[cfg(feature = "console")]
    PasteConfirmed(PathBuf),
    /// Drop after the user confirmed overwriting (`srcs` already filtered to the
    /// movable set; skips the conflict check `ColumnDropped` runs first).
    #[cfg(feature = "console")]
    DropConfirmed {
        srcs: Vec<PathBuf>,
        dest: PathBuf,
        copy: bool,
    },
    /// Undo after the user confirmed overwriting — pop the undo stack and run it.
    #[cfg(feature = "console")]
    UndoConfirmed,
    /// Redo after the user confirmed overwriting — pop the redo stack and run it.
    #[cfg(feature = "console")]
    RedoConfirmed,
    /// Add `dir` to the favourites rail — opens the icon picker first.
    #[cfg(feature = "console")]
    AddFavourite(PathBuf),
    /// The rail's "+" — favourite the current directory.
    #[cfg(feature = "console")]
    AddCurrentFavourite,
    /// The icon picker chose `icon` for the pending favourite `path` — commit it.
    #[cfg(feature = "console")]
    FavouriteChosen { path: PathBuf, icon: String },
    /// Remove the favourite for `path` from the rail (its right-click menu).
    #[cfg(feature = "console")]
    RemoveFavourite(PathBuf),
    /// Cancel a held copy/move set (Escape) — clears the clipboard + cut dimming.
    #[cfg(feature = "console")]
    ClipboardCancel,
    /// A column's empty space was clicked — deselect it and collapse its children.
    ColumnDeselected { index: usize },
    /// A chunk of the running command's output (streamed live).
    #[cfg(feature = "console")]
    CommandOutput { output: String },
    /// The running command finished; `success` is its exit status (0 = ok).
    /// `commit`, if set, records the result on the undo/redo stacks.
    #[cfg(feature = "console")]
    CommandDone {
        success: bool,
        commit: Option<UndoCommit>,
    },
    /// A search command finished. `stdout` is parsed into the results pane;
    /// `stderr` (errors) goes to the transcript, leaving the list to real hits.
    /// `truncated` is set when stdout hit the byte cap (`MAX_SEARCH_BYTES`) — the
    /// read stopped and closed the pipe, so the results are a prefix of the matches.
    #[cfg(feature = "console")]
    SearchDone {
        stdout: String,
        stderr: String,
        truncated: bool,
    },
    /// A results row was activated — steer the browser to that path (and, for a
    /// grep hit, scroll the preview to the matched line).
    #[cfg(feature = "console")]
    ResultSelected { path: PathBuf, line: Option<u32> },
    /// Close the results pane.
    #[cfg(feature = "console")]
    CloseResults,
    /// Expand/collapse the map area (the seam-bar toggle) — flips the current state.
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    ToggleMap,
    /// Set the map area expanded (`true`) or collapsed (`false`).
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    ToggleTreemap(bool),
    /// An entry was clicked in the treemap.
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    TreemapActivate(PathBuf, bool),
}

/// GNOME Sushi's floating previewer, addressed over the session bus.
#[cfg(feature = "console")]
const SUSHI_BUS: &str = "org.gnome.NautilusPreviewer";
#[cfg(feature = "console")]
const SUSHI_PATH: &str = "/org/gnome/NautilusPreviewer";
#[cfg(feature = "console")]
const SUSHI_IFACE: &str = "org.gnome.NautilusPreviewer2";

/// Quick-look `path` in GNOME Sushi's floating window (`ShowFile`), called natively
/// over the session bus (no `gdbus` subprocess), fire-and-forget. A no-op if Sushi
/// isn't installed (the call just fails). `windowHandle` is left empty → an
/// unparented floating window (we don't export our Wayland surface);
/// `closeIfAlreadyShown = true` makes Space toggle the same file.
#[cfg(feature = "console")]
fn quick_look(path: &Path) {
    let uri = gio::File::for_path(path).uri();
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return;
    };
    // ShowFile(s uri, s windowHandle, b closeIfAlreadyShown, s activationToken) → (ssbs).
    let args = (uri.as_str(), "", true, "").to_variant();
    conn.call(
        Some(SUSHI_BUS),
        SUSHI_PATH,
        SUSHI_IFACE,
        "ShowFile",
        Some(&args),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
        |_| {},
    );
}

/// Whether `p` has genuinely vanished from the filesystem — its entry is gone — as
/// opposed to merely unreadable. Uses `symlink_metadata` (lstat), so a *present* entry
/// (including a dangling symlink whose target was deleted) counts as existing; only
/// `NotFound` says it's gone. Any other error (permission, I/O, too many symlinks) is
/// treated as "still there", so a transient stat failure on a path member can't
/// collapse the whole navigation to root (the `prune_missing` over-collapse hazard).
#[cfg(feature = "console")]
fn path_vanished(p: &Path) -> bool {
    match std::fs::symlink_metadata(p) {
        Ok(_) => false,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The chain of directories from `root` down to `target` (or just `[target]`
/// if it's outside the root). Pure, so it's unit-testable.
fn dir_chain(root: &Path, target: &Path) -> Vec<PathBuf> {
    match target.strip_prefix(root) {
        Ok(rel) => {
            let mut acc = root.to_path_buf();
            let mut chain = vec![acc.clone()];
            for component in rel.components() {
                acc = acc.join(component);
                chain.push(acc.clone());
            }
            chain
        }
        Err(_) => vec![target.to_path_buf()],
    }
}

impl App {
    /// If `target`'s path passes through a hidden directory (a dot-name), turn on
    /// show-hidden — otherwise that ancestor is filtered out of its parent column and
    /// the chain looks broken (e.g. Trash lives under `.local`). General: every
    /// navigation calls this, so favourites, breadcrumb, *and* search-result jumps
    /// all reveal the path they land on.
    fn reveal_hidden_in_path(&self, target: &Path) {
        if self.show_hidden.get() {
            return;
        }
        let has_hidden = target.components().any(|c| {
            matches!(c, std::path::Component::Normal(s)
                if s.to_string_lossy().starts_with('.'))
        });
        if !has_hidden {
            return;
        }
        self.show_hidden.set(true);
        self.broadcast(ColumnInput::RefreshFilter);
        // Keep the eye toggle in sync (its handler re-applies SetShowHidden, which is
        // idempotent with what we just did).
        if let Some(t) = &self.show_hidden_toggle {
            t.set_active(true);
        }
    }

    /// Move the column stack to `target`, mutating only the columns that differ from
    /// what's already shown — shared left columns stay put (no flicker) — refresh the
    /// breadcrumb, and scroll the **deepest** column into view (the place you
    /// navigated to, with its near-context filling leftward).
    fn go_to(&mut self, target: &Path, sender: &ComponentSender<Self>) {
        // Show hidden ancestors first, so a hidden dir in the path can be selected
        // in its parent column (built below) rather than filtered out.
        self.reveal_hidden_in_path(target);
        let chain = dir_chain(self.nav.root(), target);
        let common = self
            .nav
            .path
            .iter()
            .zip(chain.iter())
            .take_while(|(a, b)| a == b)
            .count();

        {
            let mut guard = self.columns.guard();
            while guard.len() > common {
                guard.pop_back();
            }
            self.nav.path.truncate(common);
            for dir in &chain[common..] {
                guard.push_back(ColumnInit {
                    dir: gio::File::for_path(dir),
                    show_hidden: self.show_hidden.clone(),
                    clipboard_held: self.clipboard_held.clone(),
                    search: self.search_hits.clone(),
                    sort_mode: self.sort_mode.clone(),
                    width: self.default_col_width,
                });
                self.nav.path.push(dir.clone());
            }
        }

        self.nav.focused = self.nav.path.len().saturating_sub(1);

        // Highlight the trail: select each child in its parent column.
        for i in 0..self.nav.path.len().saturating_sub(1) {
            self.columns
                .send(i, ColumnInput::SelectChild(self.nav.path[i + 1].clone()));
        }
        // Clear any selection in the column we land on (the deepest). The trail
        // loop only ever *sets* selections in parent columns, so navigating *up*
        // (e.g. to root) would otherwise leave the old child highlighted there.
        let deepest = self.nav.path.len().saturating_sub(1);
        self.columns.send(deepest, ColumnInput::Deselect);

        self.reveal_deepest_column();

        // Landing on a directory selects nothing in its (new, deepest) column, so
        // the action bar has no target until the user picks one.
        #[cfg(feature = "console")]
        self.selection.borrow_mut().clear();

        self.rebuild_breadcrumb(sender);

        // Navigation always lands on a directory → show the map.
        #[cfg(all(feature = "treemap", not(feature = "terminal")))]
        self.show_map_pane();
    }

    /// Explicitly scroll the columns so the deepest (rightmost) column is visible —
    /// the place just navigated to, with its near-context filling leftward (a path
    /// that fits is fully shown). Called only on *navigation* (drill-in, jump,
    /// back/forward, …), so collapsing/deselecting leaves the scroll where it was.
    fn reveal_deepest_column(&self) {
        if let Some(adj) = &self.columns_hadj {
            crate::util::scroll_to_end(adj);
        }
    }

    /// Send the same input to every column — for a view-option change that touches
    /// them all (hidden-files filter, sort, search marks, cut dimming). Conditional
    /// per-column sends (e.g. the stale reconcile) don't use this.
    fn broadcast(&self, input: ColumnInput) {
        for i in 0..self.columns.len() {
            self.columns.send(i, input.clone());
        }
    }

    /// After a mutating action, ask any *visible* column whose directory was written
    /// to re-read itself if the file monitor missed the change — the safety net for
    /// the occasional dropped inotify event (a no-op when the monitor worked).
    #[cfg(feature = "console")]
    fn reconcile_columns(&self, write_dirs: &[PathBuf]) {
        for i in 0..self.columns.len() {
            if self.nav.path.get(i).is_some_and(|d| write_dirs.contains(d)) {
                self.columns.send(i, ColumnInput::ReconcileIfStale);
            }
        }
    }

    /// Collapse the browser to `keep` columns: drop any columns to the right, truncate
    /// `nav.path` to match (the P2 invariant `columns.len() == nav.path.len()` holds),
    /// point the focus at the new deepest, and refresh the bottom pane (map/preview) +
    /// breadcrumb. A *collapse*, not a navigation — the horizontal scroll is left where
    /// the user had it. Callers do their own selection bookkeeping around this. Shared
    /// by the empty-space deselect and the delete-prune.
    fn collapse_to(&mut self, keep: usize, sender: &ComponentSender<Self>) {
        {
            let mut guard = self.columns.guard();
            while guard.len() > keep {
                guard.pop_back();
            }
        }
        self.nav.path.truncate(keep);
        self.nav.focused = keep.saturating_sub(1);

        #[cfg(not(all(feature = "treemap", not(feature = "terminal"))))]
        self.preview.emit(PreviewMsg::Hide);
        self.rebuild_breadcrumb(sender);
        #[cfg(all(feature = "treemap", not(feature = "terminal")))]
        self.show_map_pane();
    }

    /// After a mutation, prune the navigation path if a directory *in it* was
    /// removed (e.g. trashing the folder you're inside). The columns are
    /// monitor-backed, but `nav.path` (P2) has no monitor of its own — so a deleted
    /// path member would otherwise leave stale columns showing a folder that no
    /// longer exists, and console commands running with a vanished `cwd`
    /// (`nav.deepest()`), which fail with "doesn't exist". Cheap: a handful of
    /// `exists()` checks (bounded by path depth), run on every successful command.
    #[cfg(feature = "console")]
    fn prune_missing(&mut self, sender: &ComponentSender<Self>) {
        // First path member that has genuinely vanished → everything from there down is
        // invalid (a child of a deleted directory can't exist). `path_vanished` treats
        // only ENOENT as gone (see its doc), so a permission/IO blip on a shallow
        // ancestor can't collapse us to root. Root (`/`) never vanishes, so `keep` ≥ 1.
        let keep = self
            .nav
            .path
            .iter()
            .position(|d| path_vanished(d))
            .unwrap_or(self.nav.path.len())
            .max(1);
        if keep >= self.nav.path.len() {
            return; // nothing vanished
        }

        // Diagnostic (self-diagnosing the "all columns disappeared" report): record what
        // triggered the collapse and why. Collapsing to the root (keep == 1) while the
        // path was deeper means a *shallow* ancestor reported gone — the symptom to
        // catch — so surface that at `warn` (visible at the default log level) with the
        // lstat error kind; ordinary sub-tree prunes stay at `debug`.
        let vanished = self.nav.path[keep].clone();
        let reason = std::fs::symlink_metadata(&vanished).err().map(|e| e.kind());
        if keep <= 1 {
            tracing::warn!(
                ?vanished, keep, depth = self.nav.path.len(), ?reason, path = ?self.nav.path,
                "prune_missing collapsed to root — a shallow path member reported vanished",
            );
        } else {
            tracing::debug!(
                ?vanished, keep, depth = self.nav.path.len(), ?reason,
                "prune_missing collapsing a vanished subtree",
            );
        }

        // The deepest surviving column had the vanished child selected — clear its
        // highlight and `desired` so a live refresh doesn't try to re-apply it (sent
        // before the collapse drops the columns beyond `keep`, so it still exists).
        self.columns.send(keep - 1, ColumnInput::Deselect);
        // The acted-on selection pointed into the vanished subtree — drop what's gone.
        self.selection.borrow_mut().retain(|p| !path_vanished(p));
        self.update_action_bar();

        self.collapse_to(keep, sender);
    }

    /// Smoothly animate the split divider to `target` (eased ~200ms) — so the map
    /// area, and the seam bar (with its toggle) riding above it, slide rather than
    /// jump. `set_position` clamps each frame, so an over-target collapse settles at
    /// the seam floor.
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    fn animate_split_to(&self, target: i32) {
        use adw::prelude::AnimationExt;
        let Some(split) = &self.split else {
            return;
        };
        let cb = adw::CallbackAnimationTarget::new({
            let split = split.clone();
            move |v| split.set_position(v as i32)
        });
        let anim = adw::TimedAnimation::new(split, split.position() as f64, target as f64, 200, cb);
        anim.set_easing(adw::Easing::EaseOutCubic);
        anim.play();
        *self.map_anim.borrow_mut() = Some(anim);
    }

    /// Frame the current directory in the treemap (one level, zoomable). When the
    /// map is collapsed, still update the seam header's name/size (cheap) so the
    /// chrome tracks the current directory — but skip the area layout/`du` work.
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    fn refresh_treemap(&self) {
        if let Some(dir) = self.nav.deepest() {
            if self.treemap_visible.get() {
                self.treemap.show(&dir);
            } else {
                self.treemap.frame_label(&dir);
            }
        }
    }

    /// Show the map (a directory's contents) in the bottom pane and sync it.
    /// Clears any multi-selection highlight (the caller re-sets it if needed).
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    fn show_map_pane(&self) {
        if let Some(stack) = &self.bottom_stack {
            stack.set_visible_child_name("map");
        }
        self.treemap.set_selection(Vec::new(), None);
        // The map (a directory) is the subject again — release the seam header from any
        // pinned file/selection subject so it tracks the framed dir. (A multi-selection
        // re-pins it right after, with its count·size summary.)
        self.treemap.unpin_header();
        self.refresh_treemap();
    }

    /// Show the file preview (a file's contents) in the bottom pane. The preview
    /// content is set by the caller via `PreviewMsg::Show`/`Summary`.
    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
    fn show_preview_pane(&self) {
        if let Some(stack) = &self.bottom_stack {
            stack.set_visible_child_name("preview");
        }
        self.treemap.set_selection(Vec::new(), None);
    }

    /// Set the window title to the **current folder name alone** — the "active
    /// content". By the GTK/Wayland convention the title is just the document/
    /// location; the *app name* comes from the app-id, and shells compose the two
    /// (e.g. DMS shows "Astrolabe · <folder>"). Putting "Astrolabe" in the
    /// title too would double it. The filesystem root has no name, so show "/".
    fn update_window_title(&self) {
        let title = self
            .nav
            .path
            .last()
            .map(|p| match p.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => "/".to_string(),
            })
            .unwrap_or_else(|| "/".to_string());
        self.window.set_title(Some(&title));
    }

    /// Refresh the powerline (path + git + runtimes + clock) from `nav.path`.
    /// Path-segment clicks are wired to `NavigateTo` at construction.
    fn rebuild_breadcrumb(&self, _sender: &ComponentSender<Self>) {
        self.powerline.update(&self.nav.path);
        self.update_window_title();
        // The console shows the current directory's history — navigating switches
        // contexts (per-directory transcript).
        #[cfg(feature = "console")]
        if let Some(dir) = self.nav.deepest() {
            self.console.set_dir(&dir);
            self.record_nav(&dir);
            self.update_action_bar();
        }
        // Light up the favourite that contains the current location.
        #[cfg(feature = "console")]
        self.refresh_favourites_active();
    }

    /// Record a visit to `dir` in the back/forward history, unless we're moving
    /// within it (a back/forward step) or already sitting on it. A new visit
    /// truncates any forward entries (the classic browser model).
    #[cfg(feature = "console")]
    fn record_nav(&self, dir: &Path) {
        if self.nav_history_lock.get() {
            return;
        }
        let mut history = self.nav_history.borrow_mut();
        let cursor = self.nav_cursor.get();
        if history.get(cursor).map(PathBuf::as_path) == Some(dir) {
            return; // already here
        }
        history.truncate(cursor + 1);
        history.push(dir.to_path_buf());
        self.nav_cursor.set(history.len() - 1);
    }

    /// Enable/disable the action-bar buttons from the current history position
    /// and selection.
    #[cfg(feature = "console")]
    fn update_action_bar(&self) {
        let cursor = self.nav_cursor.get();
        let len = self.nav_history.borrow().len();
        if let Some(b) = &self.buttons.back {
            b.set_sensitive(cursor > 0);
        }
        if let Some(b) = &self.buttons.forward {
            b.set_sensitive(cursor + 1 < len);
        }
        if let Some(b) = &self.buttons.undo {
            b.set_sensitive(!self.undo_stack.borrow().is_empty());
        }
        if let Some(b) = &self.buttons.redo {
            b.set_sensitive(!self.redo_stack.borrow().is_empty());
        }
        let selection_len = self.selection.borrow().len();
        let has_selection = selection_len > 0;
        if let Some(b) = &self.buttons.trash {
            b.set_sensitive(has_selection);
        }
        if let Some(b) = &self.buttons.compress {
            b.set_sensitive(has_selection);
        }
        if let Some(b) = &self.buttons.copy {
            b.set_sensitive(has_selection);
        }
        if let Some(b) = &self.buttons.cut {
            b.set_sensitive(has_selection);
        }
        let held = self.clipboard.borrow().len();
        self.clipboard_held.set(held > 0); // gates the context menu's Paste item
        if let Some(b) = &self.buttons.paste {
            b.set_sensitive(held > 0);
        }
        if let Some(l) = &self.buttons.clip_label {
            if held > 0 {
                let verb = match self.clip_mode.get() {
                    ClipMode::Copy => "Copy",
                    ClipMode::Move => "Move",
                };
                l.set_text(&format!("{verb} {held}"));
                l.set_visible(true);
            } else {
                l.set_visible(false);
            }
        }
    }

    /// Bump the running-command count and show the busy spinner.
    #[cfg(feature = "console")]
    fn command_started(&self) {
        self.commands_running.set(self.commands_running.get() + 1);
        self.console.set_busy(true);
    }

    /// One command finished — hide the spinner once none are left running.
    #[cfg(feature = "console")]
    fn command_finished(&self) {
        let n = self.commands_running.get().saturating_sub(1);
        self.commands_running.set(n);
        self.console.set_busy(n > 0);
    }

    /// Reveal the results pane, giving it a reasonable height the first time.
    #[cfg(feature = "console")]
    fn open_results(&self) {
        self.results.widget.set_visible(true);
        if let Some(split) = &self.results_split {
            if split.position() < 80 {
                split.set_position(220);
            }
        }
    }

    /// Build the routed-into-the-browser search index from the hits: the matched
    /// files, and a count of matches under each ancestor directory (so a column can
    /// badge directories that lead to hits). Skipped past a sane size — beyond that
    /// the badges aren't useful guidance and the ancestor walk isn't worth it.
    #[cfg(feature = "console")]
    fn build_search_index(&self, rows: &[crate::results::ResultRow]) {
        const MAX_INDEX: usize = 200_000;
        let mut hits = self.search_hits.borrow_mut();
        hits.matches.clear();
        hits.subtree.clear();
        if rows.len() > MAX_INDEX {
            return;
        }
        for r in rows {
            hits.matches.insert(r.path.clone());
            let mut anc = r.path.parent();
            while let Some(dir) = anc {
                *hits.subtree.entry(dir.to_path_buf()).or_default() += 1;
                anc = dir.parent();
            }
        }
    }

    /// Clear the routed search index (the results pane closed).
    #[cfg(feature = "console")]
    fn clear_search_index(&self) {
        let mut hits = self.search_hits.borrow_mut();
        hits.matches.clear();
        hits.subtree.clear();
    }

    /// Re-apply search badges/highlight to every column's realized rows.
    #[cfg(feature = "console")]
    fn refresh_search_marks(&self) {
        self.broadcast(ColumnInput::RefreshSearch);
    }

    /// Open the log layer (idempotent). `set_history_visible` also flips the prompt
    /// toggle's arrow to point up.
    #[cfg(feature = "console")]
    fn reveal_history(&self) {
        self.console.set_history_visible(true);
    }

    /// Tell every column which paths are "cut" (held for a move) so they dim until
    /// pasted or cancelled. An empty set clears the dimming.
    #[cfg(feature = "console")]
    fn broadcast_cut(&self, paths: Vec<PathBuf>) {
        self.broadcast(ColumnInput::SetCut(paths));
    }

    /// Hold a set for copy/move — the single place clipboard state is set, so the
    /// derived `clipboard_held` flag and the cut dimming can't drift. A cut dims
    /// its rows until paste/cancel; a copy leaves them as is.
    #[cfg(feature = "console")]
    fn hold_clipboard(&self, paths: Vec<PathBuf>, mode: ClipMode) {
        self.clip_mode.set(mode);
        let dim = if mode == ClipMode::Move {
            paths.clone()
        } else {
            Vec::new()
        };
        *self.clipboard.borrow_mut() = paths;
        self.broadcast_cut(dim);
        self.update_action_bar();
    }

    /// Release the held set (paste-success or cancel) — the single clear path.
    #[cfg(feature = "console")]
    fn clear_clipboard(&self) {
        self.clipboard.borrow_mut().clear();
        self.broadcast_cut(Vec::new());
        self.update_action_bar();
    }

    /// Ask before overwriting: a modal Replace/Cancel dialog listing the conflicts.
    /// On **Replace** it sends `proceed` (a `*Confirmed` message that re-runs the
    /// operation without re-checking); **Cancel** does nothing. So an overwrite is
    /// never silent — the gap undo can't close (a clobbered original isn't in the
    /// trash) is closed at the front instead.
    #[cfg(feature = "console")]
    fn confirm_overwrite(
        &self,
        conflicts: &[PathBuf],
        proceed: AppMsg,
        sender: &ComponentSender<Self>,
    ) {
        use adw::prelude::{AdwDialogExt, AlertDialogExt};
        let dialog = adw::AlertDialog::new(Some("Replace existing items?"), None);
        dialog.set_body(&overwrite_body(conflicts));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("replace", "Replace");
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let input = sender.input_sender().clone();
        let proceed = RefCell::new(Some(proceed));
        dialog.connect_response(None, move |_, resp| {
            if resp == "replace" {
                if let Some(msg) = proceed.borrow_mut().take() {
                    let _ = input.send(msg);
                }
            }
        });
        dialog.present(Some(&self.console.widget));
    }

    /// Rebuild the favourites rail from the current set: one flat icon button per
    /// favourite (click → jump there, right-click → remove), then a spacer and a "+"
    /// that favourites the current directory. Called on startup and when the set
    /// changes.
    #[cfg(feature = "console")]
    fn rebuild_favourites(&self, sender: &ComponentSender<Self>) {
        let Some(bar) = &self.favourites_bar else {
            return;
        };
        while let Some(child) = bar.first_child() {
            bar.remove(&child);
        }
        self.favourite_buttons.borrow_mut().clear();
        for fav in self.favourites.borrow().iter() {
            let btn = gtk::Button::from_icon_name(&fav.icon);
            btn.add_css_class("flat");
            btn.add_css_class("favourite");
            btn.set_tooltip_text(Some(&fav.label));
            btn.set_cursor_from_name(Some("pointer"));
            self.favourite_buttons
                .borrow_mut()
                .push((fav.path.clone(), btn.clone()));
            {
                let input = sender.input_sender().clone();
                let path = fav.path.clone();
                btn.connect_clicked(move |_| {
                    let _ = input.send(AppMsg::NavigateTo(path.clone()));
                });
            }
            // Right-click → a one-item "Remove from Favourites" popover.
            let rc = gtk::GestureClick::new();
            rc.set_button(gtk::gdk::BUTTON_SECONDARY);
            let input = sender.input_sender().clone();
            let path = fav.path.clone();
            let btn_weak = btn.downgrade();
            rc.connect_pressed(move |_, _, _, _| {
                let pop = gtk::Popover::new();
                pop.add_css_class("menu");
                let item = gtk::Button::with_label("Remove from Favourites");
                item.add_css_class("flat");
                let input = input.clone();
                let path = path.clone();
                let pop_weak = pop.downgrade();
                item.connect_clicked(move |_| {
                    let _ = input.send(AppMsg::RemoveFavourite(path.clone()));
                    if let Some(p) = pop_weak.upgrade() {
                        p.popdown();
                    }
                });
                pop.set_child(Some(&item));
                if let Some(b) = btn_weak.upgrade() {
                    pop.set_parent(&b);
                    pop.popup();
                }
            });
            btn.add_controller(rc);
            bar.append(&btn);
        }

        // A spacer pushes the "+" (favourite the current directory) to the bottom.
        let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        bar.append(&spacer);
        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.add_css_class("flat");
        add.set_tooltip_text(Some("Add the current folder to favourites"));
        add.set_cursor_from_name(Some("pointer"));
        {
            let input = sender.input_sender().clone();
            add.connect_clicked(move |_| {
                let _ = input.send(AppMsg::AddCurrentFavourite);
            });
        }
        bar.append(&add);

        self.refresh_favourites_active();
    }

    /// Highlight the rail button for the favourite whose directory *is* the current
    /// location (exact match, not an ancestor) — so it lights up only when you're
    /// actually in that folder. Cheap; called on every navigation.
    #[cfg(feature = "console")]
    fn refresh_favourites_active(&self) {
        let here = self.nav.deepest().unwrap_or_else(|| self.nav.root().to_path_buf());
        for (path, btn) in self.favourite_buttons.borrow().iter() {
            if *path == here {
                btn.add_css_class("active");
            } else {
                btn.remove_css_class("active");
            }
        }
    }

    /// Open the icon picker for a pending favourite at `path`: a popover grid of our
    /// symbolic icons; choosing one commits the favourite (`FavouriteChosen`).
    #[cfg(feature = "console")]
    fn open_icon_picker(&self, path: PathBuf, sender: &ComponentSender<Self>) {
        let Some(bar) = &self.favourites_bar else {
            return;
        };
        let pop = gtk::Popover::new();
        pop.add_css_class("icon-picker");
        let grid = gtk::FlowBox::new();
        grid.set_selection_mode(gtk::SelectionMode::None);
        grid.set_min_children_per_line(6);
        grid.set_max_children_per_line(6);
        for icon in crate::favourites::ICON_CHOICES {
            let b = gtk::Button::from_icon_name(icon);
            b.add_css_class("flat");
            b.set_cursor_from_name(Some("pointer"));
            let input = sender.input_sender().clone();
            let path = path.clone();
            let icon = (*icon).to_string();
            let pop_weak = pop.downgrade();
            b.connect_clicked(move |_| {
                let _ = input.send(AppMsg::FavouriteChosen {
                    path: path.clone(),
                    icon: icon.clone(),
                });
                if let Some(p) = pop_weak.upgrade() {
                    p.popdown();
                }
            });
            grid.append(&b);
        }
        pop.set_child(Some(&grid));
        pop.set_parent(bar);
        pop.popup();
    }

    /// Pop the top of the undo stack and run its inverse (elevated if needed). On
    /// success it moves to the redo stack; on failure, back to undo (handled in
    /// `CommandDone`). Callers do any overwrite re-check first.
    #[cfg(feature = "console")]
    fn undo_top(&self, sender: &ComponentSender<Self>) {
        let entry = self.undo_stack.borrow_mut().pop();
        if let Some(r) = entry {
            let cmd = elevate_if_needed(r.inverse.clone(), &r.write_dirs);
            sender.input(AppMsg::RunCommand {
                cmd,
                reveal: false,
                commit: Some(UndoCommit::Undo(r)),
            });
        }
        self.update_action_bar();
    }

    /// Pop the top of the redo stack and re-run its forward command (elevated if
    /// needed). On success it returns to the undo stack; on failure, back to redo
    /// (handled in `CommandDone`). Callers do any overwrite re-check first.
    #[cfg(feature = "console")]
    fn redo_top(&self, sender: &ComponentSender<Self>) {
        let entry = self.redo_stack.borrow_mut().pop();
        if let Some(r) = entry {
            let cmd = elevate_if_needed(r.forward.clone(), &r.write_dirs);
            sender.input(AppMsg::RunCommand {
                cmd,
                reveal: false,
                commit: Some(UndoCommit::Redo(r)),
            });
        }
        self.update_action_bar();
    }

    /// Run a reversible action: execute its forward command (elevated if its write
    /// target isn't user-writable) and, on success, record it as undoable.
    #[cfg(feature = "console")]
    fn run_reversible(&self, r: Reversible, sender: &ComponentSender<Self>) {
        let cmd = elevate_if_needed(r.forward.clone(), &r.write_dirs);
        sender.input(AppMsg::RunCommand {
            cmd,
            reveal: false,
            commit: Some(UndoCommit::Action(r)),
        });
    }

    /// `mkdir` a free folder name in `dir`, then enter inline rename on it once its
    /// row appears (in the column showing `dir`, if any).
    #[cfg(feature = "console")]
    fn create_folder_in(&self, dir: &Path, sender: &ComponentSender<Self>) {
        let new_path = unique_path(dir, "untitled folder", "");
        let quoted = shell_quote(&new_path.to_string_lossy());
        // Forward: mkdir; inverse: rmdir (safe — fails rather than recursing if the
        // user has since put something in it). Both write the parent, `dir`.
        self.run_reversible(
            Reversible {
                forward: format!("mkdir -- {quoted}"),
                inverse: format!("rmdir -- {quoted}"),
                write_dirs: vec![dir.to_path_buf()],
                // mkdir errors (doesn't clobber) if the name exists; rmdir only
                // removes an empty dir. Neither overwrites.
                redo_check: OverwriteCheck::Skip,
                undo_check: OverwriteCheck::Skip,
            },
            sender,
        );
        let col = self
            .nav
            .path
            .iter()
            .position(|p| p == dir)
            .or_else(|| self.columns.len().checked_sub(1));
        if let Some(col) = col {
            self.columns.send(col, ColumnInput::RenamePath(new_path));
        }
    }

    /// Paste the held set into `dest` as a real `cp -r`/`mv` (P8). A move clears the
    /// clipboard only on success (deferred to `CommandDone`). Unless `confirmed`,
    /// pasting over existing items first asks Replace/Cancel.
    #[cfg(feature = "console")]
    fn paste_into(&self, dest: &Path, confirmed: bool, sender: &ComponentSender<Self>) {
        let held = self.clipboard.borrow().clone();
        if held.is_empty() {
            return;
        }
        if !confirmed {
            let conflicts = overwrite_conflicts(&held, dest);
            if !conflicts.is_empty() {
                self.confirm_overwrite(
                    &conflicts,
                    AppMsg::PasteConfirmed(dest.to_path_buf()),
                    sender,
                );
                return;
            }
        }
        let mode = self.clip_mode.get();
        let verb = if mode == ClipMode::Move { "mv" } else { "cp -r" };
        // `--` so a held path that starts with `-` is an operand, not an option.
        let forward = format!(
            "{verb} -- {} {}",
            quote_paths(&held),
            shell_quote(&dest.to_string_lossy())
        );
        // Both modes write into `dest`; a move *also* removes from each source's
        // parent (and its inverse moves back there) → those must be writable too.
        // Inverse: a move goes back to the sources' parents; a copy trashes the
        // copies dropped in `dest`.
        // A move's inverse moves the items *back* to their original paths, so undo
        // re-checks those; a copy's inverse just trashes the copies (no clobber).
        let (inverse, write_dirs, undo_check) = if mode == ClipMode::Move {
            self.clear_clipboard_on_success.set(true);
            let mut dirs = parent_dirs(&held);
            dirs.push(dest.to_path_buf());
            (
                undo_move_into(&held, dest),
                dirs,
                OverwriteCheck::Targets(held.clone()),
            )
        } else {
            (
                undo_copy_into(&held, dest),
                vec![dest.to_path_buf()],
                OverwriteCheck::Skip,
            )
        };
        self.run_reversible(
            Reversible {
                forward,
                inverse,
                write_dirs,
                // Redo re-checks the destination so it can't silently clobber a
                // same-named file that appeared there after the original paste.
                redo_check: OverwriteCheck::Targets(dest_targets(&held, dest)),
                undo_check,
            },
            sender,
        );
    }

    /// Move (or copy, with `copy`) the already-filtered `movable` set into `dest` as
    /// a reversible `mv`/`cp -r` (P8). The conflict check happens at the call sites
    /// (so a confirmed drop can skip it).
    #[cfg(feature = "console")]
    fn run_drop(
        &self,
        movable: Vec<PathBuf>,
        dest: &Path,
        copy: bool,
        sender: &ComponentSender<Self>,
    ) {
        if movable.is_empty() {
            return;
        }
        let verb = if copy { "cp -r" } else { "mv" };
        let forward = format!(
            "{verb} -- {} {}",
            quote_paths(&movable),
            shell_quote(&dest.to_string_lossy())
        );
        // Inverse: a move goes back to the sources' original paths (undo re-checks
        // those); a copy trashes the copies dropped in `dest` (no clobber).
        let (inverse, write_dirs, undo_check) = if copy {
            (
                undo_copy_into(&movable, dest),
                vec![dest.to_path_buf()],
                OverwriteCheck::Skip,
            )
        } else {
            let mut dirs = parent_dirs(&movable);
            dirs.push(dest.to_path_buf());
            (
                undo_move_into(&movable, dest),
                dirs,
                OverwriteCheck::Targets(movable.clone()),
            )
        };
        self.run_reversible(
            Reversible {
                forward,
                inverse,
                write_dirs,
                // Redo re-checks the destination (see `paste_into`).
                redo_check: OverwriteCheck::Targets(dest_targets(&movable, dest)),
                undo_check,
            },
            sender,
        );
    }
}

#[relm4::component(pub)]
impl SimpleComponent for App {
    type Init = PathBuf;
    type Input = AppMsg;
    type Output = ();

    view! {
        adw::ApplicationWindow {
            set_title: Some("Astrolabe"),
            set_default_width: 1100,
            set_default_height: 700,

            #[name = "outer"]
            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,

                #[name = "header_bar"]
                adw::HeaderBar {
                    // Linked toggle buttons are the conventional header-bar pattern
                    // for a few related view options (GNOME HIG). Ordered to mirror
                    // the window top→bottom (console, treemap) then the content
                    // option (show hidden). State is the standard pushed-in/
                    // popped-out — no custom styling. Populated at runtime so the
                    // toggles can be feature-gated.
                    #[name = "view_controls"]
                    pack_end = &gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_valign: gtk::Align::Center,
                        add_css_class: "linked",
                        add_css_class: "view-toggles",
                    },
                },

                #[name = "columns_scroller"]
                gtk::ScrolledWindow {
                    add_css_class: "columns-pane",
                    set_vexpand: true,
                    set_hexpand: true,
                    set_hscrollbar_policy: gtk::PolicyType::Automatic,
                    set_vscrollbar_policy: gtk::PolicyType::Never,
                    // Don't let the open columns' total width drive the window's
                    // preferred width (the WM would grow the window to fit); the
                    // pane scrolls horizontally instead.
                    set_propagate_natural_width: false,

                    #[name = "stack_box"]
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 0,

                        #[local_ref]
                        columns_box -> gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 0,
                            add_css_class: "columns",
                        },
                    },
                },
            }
        }
    }

    fn init(
        root_path: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        // The terminal is always Ghostty-dark, so force the whole app dark for a
        // cohesive surface (and to avoid dark-theme text on our dark panes under
        // a light system theme).
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);

        // Slightly translucent window. Backdrop *blur* needs a compositor protocol
        // GTK/niri don't expose, so we keep it nearly opaque (95%) instead, which
        // is the agreed fallback — just a hint of the desktop behind.
        root.set_opacity(0.95);

        let columns = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |output| match output {
                ColumnOutput::Selected {
                    index,
                    file,
                    is_dir,
                } => AppMsg::ColumnSelected {
                    index,
                    file,
                    is_dir,
                },
                ColumnOutput::MultiSelected {
                    index,
                    count,
                    total_size,
                    paths,
                } => AppMsg::ColumnMultiSelected {
                    index,
                    count,
                    total_size,
                    paths,
                },
                ColumnOutput::Hovered(path) => AppMsg::Hover(path),
                ColumnOutput::Deselected { index } => AppMsg::ColumnDeselected { index },
                #[cfg(feature = "console")]
                ColumnOutput::Renamed { old_path, new_name } => {
                    AppMsg::ColumnRenamed { old_path, new_name }
                }
                #[cfg(feature = "console")]
                ColumnOutput::Dropped { srcs, dest, copy } => {
                    AppMsg::ColumnDropped { srcs, dest, copy }
                }
                #[cfg(feature = "console")]
                ColumnOutput::ContextTarget { index, path } => {
                    AppMsg::ColumnContextTarget { index, path }
                }
                #[cfg(feature = "console")]
                ColumnOutput::Menu { action, dir } => {
                    use crate::column::MenuAction::*;
                    match action {
                        Copy => AppMsg::ActionCopy,
                        Cut => AppMsg::ActionCut,
                        Rename => AppMsg::ActionRename,
                        Trash => AppMsg::ActionTrash,
                        Compress => AppMsg::ActionCompress,
                        // Dir-scoped: act on the right-clicked column's directory.
                        Paste => AppMsg::ActionPaste(Some(dir)),
                        NewFolder => AppMsg::ActionNewFolder(Some(dir)),
                        // `dir` here is the clicked folder (not the column's).
                        AddFavourite => AppMsg::AddFavourite(dir),
                    }
                }
            });

        #[cfg(feature = "terminal")]
        let look = crate::ghostty::load();
        #[cfg(feature = "terminal")]
        let terminal = {
            let input = sender.input_sender().clone();
            crate::terminal::backend(&root_path, &look, move |path| {
                let _ = input.send(AppMsg::TerminalCd(path));
            })
        };

        let preview = Preview::builder().launch(()).detach();

        let powerline = {
            let input = sender.input_sender().clone();
            let hover_input = sender.input_sender().clone();
            crate::powerline::Powerline::new(
                move |path| {
                    let _ = input.send(AppMsg::NavigateTo(path));
                },
                // Hovering a breadcrumb segment highlights that dir in the browser/map.
                move |path| {
                    let _ = hover_input.send(AppMsg::Hover(path));
                },
            )
        };

        #[cfg(feature = "console")]
        let console = {
            let input = sender.input_sender().clone();
            crate::console::Console::new(&powerline.widget, move |cmd| {
                // A typed command isn't auto-undoable (the user drives the shell
                // directly; they can type the inverse themselves).
                let _ = input.send(AppMsg::RunCommand {
                    cmd,
                    reveal: true,
                    commit: None,
                });
            })
        };

        #[cfg(feature = "console")]
        let results = {
            let select = sender.input_sender().clone();
            let close = sender.input_sender().clone();
            crate::results::Results::new(
                move |path, line| {
                    let _ = select.send(AppMsg::ResultSelected { path, line });
                },
                move || {
                    let _ = close.send(AppMsg::CloseResults);
                },
            )
        };

        #[cfg(all(feature = "treemap", not(feature = "terminal")))]
        let treemap = {
            let input = sender.input_sender().clone();
            let hinput = sender.input_sender().clone();
            crate::treemap::Treemap::new(
                move |path, is_dir| {
                    let _ = input.send(AppMsg::TreemapActivate(path, is_dir));
                },
                move |path| {
                    let _ = hinput.send(AppMsg::Hover(path));
                },
            )
        };

        let mut model = App {
            columns,
            preview,
            window: root.clone(),
            // The browser root is always the system root `/`; the start directory is
            // reached by navigating there (below). So every location — including a
            // favourite — is the same single tree, just shown from a different point;
            // there's no per-session "root" that navigation is confined under.
            nav: NavState {
                path: vec![PathBuf::from("/")],
                focused: 0,
            },
            powerline,
            #[cfg(feature = "console")]
            console,
            #[cfg(feature = "console")]
            contexts: crate::context::Contexts::new(),
            #[cfg(feature = "console")]
            results,
            #[cfg(feature = "console")]
            results_split: None,
            #[cfg(feature = "console")]
            search: None,
            #[cfg(feature = "console")]
            commands_running: std::cell::Cell::new(0),
            #[cfg(feature = "console")]
            mise_env: mise_on_path(),
            #[cfg(feature = "console")]
            nav_history: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            nav_cursor: Cell::new(0),
            #[cfg(feature = "console")]
            nav_history_lock: Cell::new(false),
            #[cfg(feature = "console")]
            selection: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            clipboard: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            clip_mode: Cell::new(ClipMode::Copy),
            #[cfg(feature = "console")]
            clear_clipboard_on_success: Cell::new(false),
            #[cfg(feature = "console")]
            undo_stack: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            redo_stack: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            buttons: ActionButtons::default(),
            #[cfg(feature = "console")]
            favourites: RefCell::new(crate::favourites::load()),
            #[cfg(feature = "console")]
            favourites_bar: None,
            #[cfg(feature = "console")]
            favourite_buttons: RefCell::new(Vec::new()),
            columns_hadj: None,
            default_col_width: crate::column::default_width(),
            last_hover_col: Cell::new(None),
            search_hits: Rc::new(RefCell::new(crate::column::SearchHits::default())),
            // Hidden files are off by default (the Finder/Nautilus norm); the eye
            // toggle reveals them, and `reveal_hidden_in_path` still switches it on
            // automatically when a navigation target lives under a dot-directory.
            show_hidden: Rc::new(Cell::new(false)),
            show_hidden_toggle: None,
            sort_mode: Rc::new(Cell::new(SortMode::default())),
            clipboard_held: Rc::new(Cell::new(false)),
            #[cfg(feature = "terminal")]
            terminal,
            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            treemap,
            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            treemap_visible: Cell::new(true),
            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            split: None,
            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            bottom_stack: None,
            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            map_toggle: None,
            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            map_expanded_pos: Cell::new(0),
            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            map_anim: RefCell::new(None),
        };

        let columns_box = model.columns.widget();
        let widgets = view_output!();

        // The leftmost column is always the system root `/`; `go_to` (at the end of
        // init) expands the chain down to the starting directory.
        let show_hidden = model.show_hidden.clone();
        model.columns.guard().push_back(ColumnInit {
            dir: gio::File::for_path("/"),
            show_hidden,
            clipboard_held: model.clipboard_held.clone(),
            search: model.search_hits.clone(),
            sort_mode: model.sort_mode.clone(),
            width: model.default_col_width,
        });

        // The preview is the rightmost element of the scrolling stack, so it
        // appears just after the selected file's column and scrolls with it
        // (hidden until a file is selected). In the treemap build it instead
        // lives in the bottom pane (set up below), so the columns stay free of
        // file-preview chrome.
        #[cfg(not(all(feature = "treemap", not(feature = "terminal"))))]
        widgets.stack_box.append(model.preview.widget());

        // Keep the columns scroller's horizontal adjustment so navigation can
        // explicitly reveal the deepest column on descent (see
        // `reveal_deepest_column`) — rather than the old `notify::upper` hack that
        // snapped to the right edge on *every* width change (including collapse).
        model.columns_hadj = Some(widgets.columns_scroller.hadjustment());

        // Without a terminal/console, the powerline sits below the columns.
        #[cfg(all(not(feature = "terminal"), not(feature = "console")))]
        widgets.outer.append(&model.powerline.widget);

        // The console command surface sits above the browser (fixed height), and
        // is a toggleable layer — a header button shows/hides it.
        #[cfg(feature = "console")]
        {
            widgets
                .outer
                .insert_child_after(&model.console.widget, Some(&widgets.header_bar));

            // The log's show/hide toggle lives on the console's prompt (the ❯ is now
            // an expand/collapse arrow), not the header. History closed by default —
            // the command line stays, scrollback hidden.
            model.console.set_history_visible(false);

            // Action bar — the leftmost group of the header bar, so it lives on the
            // standard window chrome, continuous with the title bar. It governs
            // everything below it, beginning with navigation: `< >` step through
            // history; the rest act on the current selection. Buttons start
            // disabled (no history to step, nothing selected).
            let action_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            action_bar.add_css_class("action-bar");
            action_bar.set_valign(gtk::Align::Center);

            let make_btn = |icon: &str, tip: &str| {
                let b = gtk::Button::from_icon_name(icon);
                b.add_css_class("flat");
                b.set_tooltip_text(Some(tip));
                b.set_sensitive(false);
                // A hand cursor signals "clickable" (GTK doesn't do this for
                // buttons by default, and CSS has no `cursor`); the hover *highlight*
                // is in styles.css.
                b.set_cursor_from_name(Some("pointer"));
                b
            };
            let wire = |b: &gtk::Button, msg_for: fn() -> AppMsg| {
                let input = sender.input_sender().clone();
                b.connect_clicked(move |_| {
                    let _ = input.send(msg_for());
                });
            };

            let back = make_btn("go-previous-symbolic", "Back");
            wire(&back, || AppMsg::NavBack);
            let forward = make_btn("go-next-symbolic", "Forward");
            wire(&forward, || AppMsg::NavForward);
            let undo = make_btn("edit-undo-symbolic", "Undo last action (Ctrl+Z)");
            wire(&undo, || AppMsg::ActionUndo);
            let redo = make_btn("edit-redo-symbolic", "Redo (Ctrl+Shift+Z)");
            wire(&redo, || AppMsg::ActionRedo);
            let new_folder = make_btn("folder-new-symbolic", "New folder here");
            new_folder.set_sensitive(true); // acts on the current dir, not a selection
            wire(&new_folder, || AppMsg::ActionNewFolder(None));
            let trash = make_btn("user-trash-symbolic", "Move selection to Trash (Ctrl+Backspace)");
            wire(&trash, || AppMsg::ActionTrash);
            let copy = make_btn("edit-copy-symbolic", "Copy selection (paste into a folder)");
            wire(&copy, || AppMsg::ActionCopy);
            let cut = make_btn("edit-cut-symbolic", "Cut selection (move on paste)");
            wire(&cut, || AppMsg::ActionCut);
            let paste = make_btn("edit-paste-symbolic", "Paste into this folder");
            wire(&paste, || AppMsg::ActionPaste(None));
            let compress = make_btn("package-x-generic-symbolic", "Compress selection to a .zip");
            wire(&compress, || AppMsg::ActionCompress);

            let clip_label = gtk::Label::new(None);
            clip_label.add_css_class("action-clip");
            clip_label.set_visible(false);

            // Sort switch — a menu button (radio popover) in the view section, next to
            // show-hidden: name (default) / type / date / size, re-sorting every column.
            let sort_button = gtk::MenuButton::new();
            sort_button.set_icon_name("view-sort-descending-symbolic");
            sort_button.add_css_class("flat");
            sort_button.set_cursor_from_name(Some("pointer"));
            sort_button.set_tooltip_text(Some("Sort order"));
            {
                let popover = gtk::Popover::new();
                let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
                let mut group: Option<gtk::CheckButton> = None;
                for (label, mode) in [
                    ("Name", SortMode::Name),
                    ("Type", SortMode::Type),
                    ("Date modified", SortMode::Date),
                    ("Size", SortMode::Size),
                ] {
                    let item = gtk::CheckButton::with_label(label);
                    if let Some(g) = &group {
                        item.set_group(Some(g));
                    }
                    item.set_active(mode == SortMode::default());
                    {
                        let input = sender.input_sender().clone();
                        let popover = popover.clone();
                        item.connect_toggled(move |b| {
                            // Radios fire twice (old off, new on) — act on the new one.
                            if b.is_active() {
                                let _ = input.send(AppMsg::SetSort(mode));
                                popover.popdown();
                            }
                        });
                    }
                    list.append(&item);
                    if group.is_none() {
                        group = Some(item);
                    }
                }
                popover.set_child(Some(&list));
                sort_button.set_popover(Some(&popover));
            }

            // Show-hidden lives at the end of the action bar (after a separator) —
            // it's a content option that acts on everything below, like the rest.
            let show_hidden = gtk::ToggleButton::new();
            show_hidden.set_icon_name("view-reveal-symbolic");
            show_hidden.add_css_class("flat");
            show_hidden.set_cursor_from_name(Some("pointer"));
            show_hidden.set_tooltip_text(Some("Show hidden files"));
            show_hidden.set_active(false);
            {
                let input = sender.input_sender().clone();
                show_hidden.connect_toggled(move |b| {
                    let _ = input.send(AppMsg::SetShowHidden(b.is_active()));
                });
            }

            // Object actions are mostly the ones that act on a *set*; rename (single
            // item) lives in the context menu, but new-folder (acts on the current dir)
            // leads the object group. Order: nav, history, then create + destructive/
            // transform (new-folder, trash, compress) and clipboard (copy, cut, paste);
            // the view toggle trails at the end.
            let sep = || gtk::Separator::new(gtk::Orientation::Vertical);
            action_bar.append(&back);
            action_bar.append(&forward);
            action_bar.append(&sep());
            action_bar.append(&undo);
            action_bar.append(&redo);
            action_bar.append(&sep());
            action_bar.append(&new_folder);
            action_bar.append(&trash);
            action_bar.append(&compress);
            action_bar.append(&sep());
            action_bar.append(&copy);
            action_bar.append(&cut);
            action_bar.append(&paste);
            action_bar.append(&sep());
            action_bar.append(&sort_button);
            action_bar.append(&show_hidden);
            action_bar.append(&clip_label);

            widgets.header_bar.pack_start(&action_bar);
            model.show_hidden_toggle = Some(show_hidden);
            model.buttons = ActionButtons {
                back: Some(back),
                forward: Some(forward),
                undo: Some(undo),
                redo: Some(redo),
                trash: Some(trash),
                compress: Some(compress),
                copy: Some(copy),
                cut: Some(cut),
                paste: Some(paste),
                clip_label: Some(clip_label),
            };
        }

        // Treemap insight view: a third, co-visible pane below the browser in a
        // resizable split (so columns + map are seen *together*). Hidden until
        // toggled. Not wired into the terminal layout (columns live in a Paned).
        #[cfg(all(feature = "treemap", not(feature = "terminal")))]
        {
            widgets.outer.remove(&widgets.columns_scroller);
            let split = gtk::Paned::new(gtk::Orientation::Vertical);
            split.add_css_class("split");
            split.set_vexpand(true);
            split.set_wide_handle(false);
            split.set_resize_start_child(true);
            split.set_resize_end_child(true);
            split.set_shrink_start_child(false);
            split.set_shrink_end_child(false);
            split.set_start_child(Some(&widgets.columns_scroller));

            // Take the treemap's header (dir name + size) and area apart, so the
            // header can live in an always-visible seam bar (with the collapse
            // toggle) while the area collapses below it.
            let (header, area) = model.treemap.take_parts();
            header.set_hexpand(true);

            // The seam bar: the collapse toggle (▼ open / ▸ collapsed) + the framed
            // dir's name & size. Always visible, so the toggle is always reachable —
            // it's the "dividing chrome" above the map.
            let map_toggle = gtk::Button::from_icon_name("pan-down-symbolic");
            map_toggle.add_css_class("flat");
            map_toggle.add_css_class("map-toggle");
            map_toggle.set_cursor_from_name(Some("pointer"));
            map_toggle.set_tooltip_text(Some("Collapse the map"));
            {
                let input = sender.input_sender().clone();
                map_toggle.connect_clicked(move |_| {
                    let _ = input.send(AppMsg::ToggleMap);
                });
            }
            let seam = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            seam.add_css_class("treemap-seam");
            seam.append(&map_toggle);
            seam.append(&header);

            // Bottom pane: a stack of the map area (directory contents) and the file
            // preview. The selection decides which is shown — both answer "what's
            // in the selection", so they share the pane.
            let bottom = gtk::Stack::new();
            bottom.add_named(&area, Some("map"));
            // The preview is built as a fixed-width column (its other home); in
            // the bottom pane it must fill the available space instead. Force it
            // visible: the stack owns which page shows (via the page switch), and
            // GtkStack won't switch its visible-child to an *invisible* widget —
            // which silently dropped the first file selection's switch-to-preview
            // (the preview starts visible=false until its first Show).
            let preview_widget = model.preview.widget();
            preview_widget.set_width_request(-1);
            preview_widget.set_hexpand(true);
            preview_widget.set_vexpand(true);
            preview_widget.set_visible(true);
            bottom.add_named(preview_widget, Some("preview"));
            bottom.set_visible_child_name("map");
            // The stack carries the height: it expands to fill the bottom region and
            // can shrink to 0 (min-height 0), so collapsing slides the divider down to
            // the seam (the seam, not vexpanding, keeps its natural height — the split's
            // floor with `shrink_end_child(false)` — so it's never clipped).
            bottom.set_vexpand(true);
            bottom.set_size_request(-1, 0);

            // The split's end child is [seam (always) | bottom stack (collapsible)].
            let bottom_region = gtk::Box::new(gtk::Orientation::Vertical, 0);
            bottom_region.append(&seam);
            bottom_region.append(&bottom);
            split.set_end_child(Some(&bottom_region));
            model.bottom_stack = Some(bottom);
            model.map_toggle = Some(map_toggle);

            widgets.outer.append(&split);
            model.split = Some(split);

            // Map on by default — balance the split at ~half on its first real
            // allocation. A one-shot idle can fire *before* the window is allocated
            // (height 0), leaving the divider at the Paned's default — and since the map
            // area requests almost no height, that default collapses the bottom pane
            // ("collapsed by default"). A tick callback retries each frame until the
            // split has a height, sets the 50% split once, then stops.
            if let Some(split) = &model.split {
                split.add_tick_callback(|split, _| {
                    let h = split.height();
                    if h > 0 {
                        split.set_position((h as f64 * 0.5) as i32);
                        relm4::gtk::glib::ControlFlow::Break
                    } else {
                        relm4::gtk::glib::ControlFlow::Continue
                    }
                });
            }
        }

        // Resizable vertical split: columns on top, terminal below.
        #[cfg(feature = "terminal")]
        {
            // The explorer + preview panes share the terminal's background.
            relm4::set_global_css(&format!(
                ".columns-pane, .column, .column listview, .preview {{ background-color: {}; color: {}; }}",
                look.background, look.foreground
            ));

            widgets.outer.remove(&widgets.columns_scroller);
            let paned = gtk::Paned::new(gtk::Orientation::Vertical);
            paned.add_css_class("split");
            paned.set_vexpand(true);
            paned.set_wide_handle(false);
            paned.set_resize_start_child(true);
            paned.set_resize_end_child(false);
            paned.set_shrink_end_child(false);
            paned.set_start_child(Some(&widgets.columns_scroller));

            // Terminal pane = powerline (the seam) on top of the terminal.
            let term_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
            term_pane.append(&model.powerline.widget);
            term_pane.append(&model.terminal.widget());
            paned.set_end_child(Some(&term_pane));

            // A button to force-sync the terminal to the current folder, even
            // when smart-cd is holding back because the user is mid-typing.
            let catch_up = gtk::Button::from_icon_name("go-jump-symbolic");
            catch_up.set_tooltip_text(Some("Sync terminal to this folder"));
            let input = sender.input_sender().clone();
            catch_up.connect_clicked(move |_| {
                let _ = input.send(AppMsg::CatchUp);
            });
            // Catch-up is an action, not a view toggle — keep it out of the
            // toggle group (so the active/inactive dimming doesn't apply to it).
            widgets.header_bar.pack_end(&catch_up);
            paned.set_position(440);
            widgets.outer.append(&paned);
        }

        // Show-hidden eye toggle. In console builds it lives at the end of the action
        // bar (above); without the console there's no action bar, so it sits in the
        // header's view-controls instead.
        #[cfg(not(feature = "console"))]
        {
            let toggle = gtk::ToggleButton::new();
            toggle.set_icon_name("view-reveal-symbolic");
            toggle.set_cursor_from_name(Some("pointer"));
            toggle.set_tooltip_text(Some("Show hidden files"));
            toggle.set_active(false);
            let input = sender.input_sender().clone();
            toggle.connect_toggled(move |b| {
                let _ = input.send(AppMsg::SetShowHidden(b.is_active()));
            });
            widgets.view_controls.append(&toggle);
            model.show_hidden_toggle = Some(toggle);
        }

        // Results pane (search hits) above the browser, in a resizable vertical
        // split; hidden until a search runs. Wraps whatever the main area is
        // (the columns/treemap split, or the bare columns scroller).
        #[cfg(feature = "console")]
        if let Some(main) = widgets.outer.last_child() {
            widgets.outer.remove(&main);
            let split = gtk::Paned::new(gtk::Orientation::Vertical);
            split.set_vexpand(true);
            split.set_wide_handle(false);
            split.set_resize_start_child(false);
            split.set_shrink_start_child(false);
            split.set_resize_end_child(true);
            split.set_shrink_end_child(false);
            model.results.widget.set_visible(false);
            split.set_start_child(Some(&model.results.widget));
            split.set_end_child(Some(&main));
            widgets.outer.append(&split);
            model.results_split = Some(split);
        }

        // Favourites rail: a slim icon-only strip down the *full height* of the
        // content area (left of the console + browser, below the header) — so it
        // reads as a sidebar rather than a half-height strip beside the browser.
        // Click a favourite to jump there; right-click to remove; the bottom "+"
        // and a directory's "Add to Favourites" both add via the icon picker.
        #[cfg(feature = "console")]
        {
            let bar = gtk::Box::new(gtk::Orientation::Vertical, 2);
            bar.add_css_class("favourites-bar");
            model.favourites_bar = Some(bar.clone());
            // Move everything below the header into a content column, then put the
            // rail to its left.
            let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
            content.set_hexpand(true);
            content.set_vexpand(true);
            let mut child = widgets.header_bar.next_sibling();
            while let Some(w) = child {
                child = w.next_sibling();
                widgets.outer.remove(&w);
                content.append(&w);
            }
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.set_vexpand(true);
            row.append(&bar);
            row.append(&content);
            widgets.outer.append(&row);
            model.rebuild_favourites(&sender);
        }

        // Keyboard navigation, scoped to the columns area so it never intercepts
        // typing in the terminal pane (which lives outside `main_area`).
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let input = sender.input_sender().clone();
            let focus_host = widgets.columns_scroller.clone();
            keys.connect_key_pressed(move |_, keyval, _, state| {
                use gtk::gdk::Key;
                // While a text field is focused (the inline rename entry), don't steal
                // keys: arrows/Backspace/Ctrl+Z belong to the editor, not browser nav.
                // This controller is in the *capture* phase above the columns, so it
                // would otherwise eat them before the entry sees them.
                if focus_host
                    .root()
                    .and_then(|r| r.focus())
                    .is_some_and(|w| w.is::<gtk::Text>())
                {
                    return glib::Propagation::Proceed;
                }
                // `state` (modifiers) is only consulted by the console-only shortcuts.
                #[cfg(not(feature = "console"))]
                let _ = &state;
                // Escape cancels a held copy/move set (clears the cut dimming).
                #[cfg(feature = "console")]
                if keyval == Key::Escape {
                    let _ = input.send(AppMsg::ClipboardCancel);
                }
                // Ctrl+Backspace moves the current selection to Trash — a deliberate
                // two-key combo, so a stray Backspace can't delete anything.
                #[cfg(feature = "console")]
                if keyval == Key::BackSpace
                    && state.contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    let _ = input.send(AppMsg::ActionTrash);
                    return glib::Propagation::Stop;
                }
                // Space quick-looks the selected file in a floating window (Sushi) —
                // Finder's space-to-preview. Eaten so it doesn't also toggle the row.
                #[cfg(feature = "console")]
                if keyval == Key::space
                    && !state.contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    let _ = input.send(AppMsg::QuickLook);
                    return glib::Propagation::Stop;
                }
                // Ctrl+Z undoes, Ctrl+Shift+Z redoes. Scoped to the browser (this
                // controller is on the columns scroller), so they don't shadow text
                // undo/redo in the console input.
                #[cfg(feature = "console")]
                if matches!(keyval, Key::z | Key::Z)
                    && state.contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    let shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
                    let _ = input.send(if shift {
                        AppMsg::ActionRedo
                    } else {
                        AppMsg::ActionUndo
                    });
                    return glib::Propagation::Stop;
                }
                let nav = match keyval {
                    Key::Down | Key::j => Some(Nav::Down),
                    Key::Up | Key::k => Some(Nav::Up),
                    Key::Right | Key::l => Some(Nav::Right),
                    Key::Left | Key::h => Some(Nav::Left),
                    _ => None,
                };
                match nav {
                    Some(direction) => {
                        let _ = input.send(AppMsg::Nav(direction));
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                }
            });
        }
        widgets.columns_scroller.add_controller(keys);

        // In console mode the input takes focus (blinking caret, ready to type);
        // otherwise focus the first column so keyboard nav works without a click.
        #[cfg(feature = "console")]
        model.console.input.grab_focus();
        #[cfg(not(feature = "console"))]
        model.columns.send(0, ColumnInput::GrabFocus);

        // Expand from `/` down to the starting directory (builds the intermediate
        // columns, selects the trail, refreshes the breadcrumb, and records the
        // first history entry). When the start dir *is* `/` this is a no-op chain.
        model.go_to(&root_path, &sender);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            AppMsg::ColumnSelected {
                index,
                file,
                is_dir,
            } => {
                self.nav.focused = index;
                // The action bar acts on the selection — here, the selected entry.
                #[cfg(feature = "console")]
                {
                    *self.selection.borrow_mut() = file.path().into_iter().collect();
                }
                // Re-selecting the directory that's *already* the next column (e.g.
                // clicking the current dir's row in its parent to collapse back to
                // it) must not tear that column down and reload it — that throws away
                // a loaded list and churns the horizontal scroll. Keep it, clear its
                // selection, and just collapse anything deeper.
                let child = if is_dir { file.path() } else { None };
                let already_open = child.is_some() && self.nav.path.get(index + 1) == child.as_ref();
                // Depth to keep — the clicked column plus, if its child stays open,
                // that child. The column list and `nav.path` truncate to the same
                // depth, so derive it once.
                let depth = if already_open { index + 2 } else { index + 1 };

                {
                    let mut guard = self.columns.guard();
                    while guard.len() > depth {
                        guard.pop_back();
                    }
                    if is_dir && !already_open {
                        guard.push_back(ColumnInit {
                            dir: file.clone(),
                            show_hidden: self.show_hidden.clone(),
                            clipboard_held: self.clipboard_held.clone(),
                            search: self.search_hits.clone(),
                            sort_mode: self.sort_mode.clone(),
                            width: self.default_col_width,
                        });
                    }
                }
                self.nav.path.truncate(depth);

                // A directory opens a new column (or keeps the open one), a file
                // keeps its parent column as deepest.
                if already_open {
                    self.columns.send(index + 1, ColumnInput::Deselect);
                } else if is_dir {
                    if let Some(path) = child {
                        self.nav.path.push(path);
                    }
                    // A new column appeared to the right — reveal it. (Collapse and
                    // file-select don't, so the scroll stays put.)
                    self.reveal_deepest_column();
                }

                // A file shows its preview; a directory opens a new column. In
                // non-treemap builds the preview is a column that hides on a
                // directory; in the treemap build it's the bottom pane (so we
                // never hide it — the bottom stack just switches to the map).
                if is_dir {
                    #[cfg(not(all(feature = "treemap", not(feature = "terminal"))))]
                    self.preview.emit(PreviewMsg::Hide);
                } else {
                    self.preview.emit(PreviewMsg::Show(file.clone()));
                }

                // The deepest shown directory is the terminal's sync anchor.
                #[cfg(feature = "terminal")]
                if let Some(dir) = self.nav.deepest() {
                    self.terminal.set_directory(&dir);
                }

                self.rebuild_breadcrumb(&sender);

                // Bottom pane follows the selection: map for a directory, file
                // preview for a file.
                #[cfg(all(feature = "treemap", not(feature = "terminal")))]
                if is_dir {
                    self.show_map_pane();
                } else {
                    self.show_preview_pane();
                    // The seam header becomes the preview's header — the file's name +
                    // size — so it reads as a status line when the pane is collapsed.
                    let name = file
                        .basename()
                        .map(|b| b.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let size = file
                        .query_info(
                            "standard::size",
                            gio::FileQueryInfoFlags::NONE,
                            gio::Cancellable::NONE,
                        )
                        .map(|i| i.size().max(0) as u64)
                        .unwrap_or(0);
                    self.treemap.set_header_file(&name, size);
                }
            }

            AppMsg::ColumnMultiSelected {
                index,
                count,
                total_size,
                paths,
            } => {
                self.nav.focused = index;
                // The action bar acts on the selection — here, the whole set.
                #[cfg(feature = "console")]
                {
                    *self.selection.borrow_mut() = paths.clone();
                }
                // A multi-selection is terminal (P6): collapse everything to the
                // right of the set.
                {
                    let mut guard = self.columns.guard();
                    while guard.len() > index + 1 {
                        guard.pop_back();
                    }
                }
                self.nav.path.truncate(index + 1);
                self.rebuild_breadcrumb(&sender);

                // In the treemap build the set becomes spatial: the map highlights
                // it (rest dimmed) with a count·size overlay (P7). Elsewhere it's a
                // summary in the preview pane.
                #[cfg(all(feature = "treemap", not(feature = "terminal")))]
                {
                    self.show_map_pane(); // frames the set's dir; clears prior selection
                    let summary = format!("{count} items · {}", crate::util::format_size(total_size));
                    self.treemap.set_selection(paths, Some(summary));
                    // The seam header becomes the set's summary (count + total size) — so
                    // the always-visible bar headers the selection, collapsed or not.
                    self.treemap.set_header_summary(count, total_size);
                }
                #[cfg(not(all(feature = "treemap", not(feature = "terminal"))))]
                {
                    let _ = &paths;
                    self.preview.emit(PreviewMsg::Summary { count, total_size });
                }
            }

            AppMsg::Hover(path) => {
                #[cfg(all(feature = "treemap", not(feature = "terminal")))]
                self.treemap.set_hover(path.clone());
                // A hovered entry is a row in the column whose directory is its
                // parent. Highlight only that column (and clear the previously-
                // highlighted one) instead of walking every column's rows.
                let target = path
                    .as_deref()
                    .and_then(|p| p.parent())
                    .and_then(|parent| self.nav.path.iter().position(|d| d == parent));
                let prev = self.last_hover_col.replace(target);
                if prev != target {
                    if let Some(prev) = prev {
                        self.columns.send(prev, ColumnInput::SetHover(None));
                    }
                }
                if let Some(target) = target {
                    self.columns.send(target, ColumnInput::SetHover(path.clone()));
                }
            }

            AppMsg::NavigateTo(path) => {
                // A jump (favourite / breadcrumb segment) reveals the destination
                // (deepest), with its near-context filling leftward — so you land
                // *seeing* the place you jumped to. Deliberately *don't* focus the
                // deepest column: focusing it makes the scroller auto-scroll to it on
                // its own, which raced the reveal (the unreliable "works once, not
                // twice"). A mouse jump leaves focus where it is.
                self.go_to(&path, &sender);
                self.preview.emit(PreviewMsg::Hide);
                #[cfg(feature = "terminal")]
                self.terminal.set_directory(&path);
            }

            AppMsg::SetShowHidden(show) => {
                self.show_hidden.set(show);
                self.broadcast(ColumnInput::RefreshFilter);
            }

            #[cfg(feature = "console")]
            AppMsg::SetSort(mode) => {
                if self.sort_mode.replace(mode) != mode {
                    self.broadcast(ColumnInput::Resort);
                }
            }

            AppMsg::Nav(direction) => {
                let n_cols = self.nav.path.len();
                match direction {
                    Nav::Down => {
                        self.columns
                            .send(self.nav.focused, ColumnInput::MoveSelection(1));
                    }
                    Nav::Up => {
                        self.columns
                            .send(self.nav.focused, ColumnInput::MoveSelection(-1));
                    }
                    Nav::Right => {
                        if self.nav.focused + 1 < n_cols {
                            self.nav.focused += 1;
                            self.columns.send(self.nav.focused, ColumnInput::SelectFirst);
                            self.columns.send(self.nav.focused, ColumnInput::GrabFocus);
                        }
                    }
                    Nav::Left => {
                        if self.nav.focused > 0 {
                            self.nav.focused -= 1;
                            self.columns.send(self.nav.focused, ColumnInput::GrabFocus);
                        }
                    }
                }
            }

            #[cfg(feature = "terminal")]
            AppMsg::CatchUp => {
                if let Some(dir) = self.nav.deepest() {
                    self.terminal.catch_up(&dir);
                }
            }

            #[cfg(feature = "terminal")]
            AppMsg::TerminalCd(path) => {
                // Ignore the echo of a cd we initiated; otherwise follow the shell
                // (incrementally — navigate_to is a no-op when nothing changed).
                if Some(&path) != self.nav.deepest().as_ref() {
                    self.go_to(&path, &sender);
                }
            }


            // Step within navigation history. We move the cursor, then navigate
            // under the lock so the trip doesn't record a new entry; `go_to`'s
            // `rebuild_breadcrumb` refreshes the button sensitivity.
            #[cfg(feature = "console")]
            AppMsg::NavBack => {
                let cursor = self.nav_cursor.get();
                if cursor > 0 {
                    let target = self.nav_history.borrow()[cursor - 1].clone();
                    self.nav_cursor.set(cursor - 1);
                    self.nav_history_lock.set(true);
                    self.go_to(&target, &sender);
                    self.nav_history_lock.set(false);
                }
            }
            #[cfg(feature = "console")]
            AppMsg::NavForward => {
                let cursor = self.nav_cursor.get();
                if cursor + 1 < self.nav_history.borrow().len() {
                    let target = self.nav_history.borrow()[cursor + 1].clone();
                    self.nav_cursor.set(cursor + 1);
                    self.nav_history_lock.set(true);
                    self.go_to(&target, &sender);
                    self.nav_history_lock.set(false);
                }
            }

            // Undo: re-run the top reversible's inverse. Peek first — if undoing
            // would now overwrite (an `mv` back onto a path that reappeared), confirm:
            // Replace runs it (UndoConfirmed pops + runs), Cancel leaves it on the
            // stack. Otherwise run straight away. The inverse runs as a normal command.
            #[cfg(feature = "console")]
            AppMsg::ActionUndo => {
                let top = self.undo_stack.borrow().last().cloned();
                if let Some(r) = top {
                    let conflicts = r.undo_check.conflicts();
                    if !conflicts.is_empty() {
                        self.confirm_overwrite(&conflicts, AppMsg::UndoConfirmed, &sender);
                        return;
                    }
                    self.undo_top(&sender);
                }
            }

            // The user confirmed overwriting on undo → pop and run the top.
            #[cfg(feature = "console")]
            AppMsg::UndoConfirmed => self.undo_top(&sender),

            // Redo: re-run the top of the redo stack. Peek first — if redoing would
            // now overwrite, confirm (RedoConfirmed pops + runs; Cancel leaves it on
            // the stack). Otherwise run straight away.
            #[cfg(feature = "console")]
            AppMsg::ActionRedo => {
                let top = self.redo_stack.borrow().last().cloned();
                if let Some(r) = top {
                    let conflicts = r.redo_check.conflicts();
                    if !conflicts.is_empty() {
                        self.confirm_overwrite(&conflicts, AppMsg::RedoConfirmed, &sender);
                        return;
                    }
                    self.redo_top(&sender);
                }
            }

            // The user confirmed overwriting on redo → pop and run the top.
            #[cfg(feature = "console")]
            AppMsg::RedoConfirmed => self.redo_top(&sender),

            // Add a folder to the favourites rail — pick an icon first.
            #[cfg(feature = "console")]
            AppMsg::AddFavourite(dir) => self.open_icon_picker(dir, &sender),

            // The rail "+" — favourite the current directory.
            #[cfg(feature = "console")]
            AppMsg::AddCurrentFavourite => {
                if let Some(dir) = self.nav.deepest() {
                    self.open_icon_picker(dir, &sender);
                }
            }

            // Icon chosen → commit the favourite (skip if already present), persist,
            // rebuild the rail.
            #[cfg(feature = "console")]
            AppMsg::FavouriteChosen { path, icon } => {
                let label = crate::favourites::label_for(&path);
                {
                    let mut favs = self.favourites.borrow_mut();
                    if !favs.iter().any(|f| f.path == path) {
                        favs.push(crate::favourites::Favourite { path, icon, label });
                        crate::favourites::save(&favs);
                    }
                }
                self.rebuild_favourites(&sender);
            }

            #[cfg(feature = "console")]
            AppMsg::RemoveFavourite(path) => {
                {
                    let mut favs = self.favourites.borrow_mut();
                    favs.retain(|f| f.path != path);
                    crate::favourites::save(&favs);
                }
                self.rebuild_favourites(&sender);
            }

            // Space quick-look: pop the selected file in GNOME Sushi's floating
            // previewer — a leaf launch, like Open, not a filesystem action. Only a
            // single selected *file* (Sushi previews files; a dir would just show an
            // empty window).
            #[cfg(feature = "console")]
            AppMsg::QuickLook => {
                if let [path] = &self.selection.borrow()[..] {
                    if path.is_file() {
                        quick_look(path);
                    }
                }
            }

            // Trash the selection by routing a real `gio trash` command through the
            // normal execution path — so it streams, is recorded in the directory's
            // history, and honours its context, exactly like a typed command (P3).
            #[cfg(feature = "console")]
            AppMsg::ActionTrash => {
                let targets = self.selection.borrow().clone();
                if !targets.is_empty() {
                    // Forward: trash (removes the entries from their parent dirs).
                    // Inverse: restore each from the trash to its original location
                    // (looked up by original path — see `undo_trash`). Both touch the
                    // parents → elevate on those.
                    self.run_reversible(
                        Reversible {
                            forward: format!("gio trash -- {}", quote_paths(&targets)),
                            inverse: undo_trash(&targets),
                            write_dirs: parent_dirs(&targets),
                            // Trashing routes name-collisions to numbered entries;
                            // restore won't overwrite an occupied original. Neither
                            // direction clobbers.
                            redo_check: OverwriteCheck::Skip,
                            undo_check: OverwriteCheck::Skip,
                        },
                        &sender,
                    );
                }
            }

            // Mark the selection for a copy/move (the "mark" half of mark-then-
            // paste). The actual filesystem change happens on paste.
            #[cfg(feature = "console")]
            AppMsg::ActionCopy | AppMsg::ActionCut => {
                let sel = self.selection.borrow().clone();
                if !sel.is_empty() {
                    let mode = if matches!(msg, AppMsg::ActionCut) {
                        ClipMode::Move
                    } else {
                        ClipMode::Copy
                    };
                    self.hold_clipboard(sel, mode);
                }
            }

            // A right-click set the action target without navigating into it.
            #[cfg(feature = "console")]
            AppMsg::ColumnContextTarget { index, path } => {
                self.nav.focused = index;
                *self.selection.borrow_mut() = vec![path];
                self.update_action_bar();
            }

            // Begin an inline rename: the focused column flips the selected row to
            // an entry; it emits ColumnRenamed on commit.
            #[cfg(feature = "console")]
            AppMsg::ActionRename => {
                if self.selection.borrow().len() == 1 {
                    self.columns
                        .send(self.nav.focused, ColumnInput::RenameSelected);
                }
            }

            // Create a folder (a real `mkdir`), then enter an inline rename on it as
            // soon as its row appears (via the monitor). Target dir is the given one
            // (a right-clicked column) or the current/deepest directory.
            #[cfg(feature = "console")]
            AppMsg::ActionNewFolder(target) => {
                let dir = target.unwrap_or_else(|| {
                    self.nav
                        .deepest()
                        .unwrap_or_else(|| self.nav.root().to_path_buf())
                });
                self.create_folder_in(&dir, &sender);
            }

            // Zip the selection into an archive in its own directory (the column
            // it lives in), then enter rename on the new archive. The selection
            // shares a parent — the focused column's directory — so we run zip
            // there (via a subshell `cd`, which `RunCommand` won't intercept as a
            // navigation the way a leading `cd` would) with basenames.
            #[cfg(feature = "console")]
            AppMsg::ActionCompress => {
                let sel = self.selection.borrow().clone();
                let items: Vec<String> = sel
                    .iter()
                    .filter_map(|p| p.file_name())
                    .map(|n| shell_quote(&n.to_string_lossy()))
                    .collect();
                let parent = self.nav.path.get(self.nav.focused).cloned();
                if let (false, Some(parent)) = (items.is_empty(), parent) {
                    let archive_path = unique_path(&parent, "archive", ".zip");
                    let name = archive_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    // `bsdtar` (libarchive) is a reliable, always-present external
                    // compressor on Arch; `-a` infers the zip format from the .zip
                    // suffix and it recurses directories. Inverse: trash the archive
                    // we just created. Both write `parent`.
                    self.run_reversible(
                        Reversible {
                            forward: format!(
                                "(cd -- {} && bsdtar -a -c -f {} -- {})",
                                shell_quote(&parent.to_string_lossy()),
                                shell_quote(&name),
                                items.join(" ")
                            ),
                            inverse: format!(
                                "gio trash -- {}",
                                shell_quote(&archive_path.to_string_lossy())
                            ),
                            write_dirs: vec![parent.clone()],
                            // Redo recreates the archive — guard the (chosen-unique)
                            // path in case something now occupies it; undo trashes it.
                            redo_check: OverwriteCheck::Targets(vec![archive_path.clone()]),
                            undo_check: OverwriteCheck::Skip,
                        },
                        &sender,
                    );
                    self.columns
                        .send(self.nav.focused, ColumnInput::RenamePath(archive_path));
                }
            }

            // A rename was committed → run a real `mv` (same directory, new name).
            #[cfg(feature = "console")]
            AppMsg::ColumnRenamed { old_path, new_name } => {
                if let Some(parent) = old_path.parent() {
                    let dest = parent.join(&new_name);
                    let old_q = shell_quote(&old_path.to_string_lossy());
                    let new_q = shell_quote(&dest.to_string_lossy());
                    // Renaming rewrites an entry in the parent dir; inverse renames
                    // back. Both write the parent → elevate on it.
                    self.run_reversible(
                        Reversible {
                            forward: format!("mv -- {old_q} {new_q}"),
                            inverse: format!("mv -- {new_q} {old_q}"),
                            write_dirs: vec![parent.to_path_buf()],
                            // A rename is a move: redo writes the new name, undo the
                            // old — each could clobber a file that took that name.
                            redo_check: OverwriteCheck::Targets(vec![dest.clone()]),
                            undo_check: OverwriteCheck::Targets(vec![old_path.clone()]),
                        },
                        &sender,
                    );
                    // Keep the file selected across the rename. The `mv` removes the
                    // old name and adds the new one (async, via the monitor); without
                    // this the selection would drop and the row could scroll off. Point
                    // the containing column's `desired` at the new name so the
                    // monitor-driven re-apply re-selects and scrolls to it. Also retarget
                    // the action selection so the bar keeps acting on the renamed file.
                    if let Some(i) = self.nav.path.iter().position(|d| d == parent) {
                        self.columns.send(i, ColumnInput::SelectChild(dest.clone()));
                    }
                    *self.selection.borrow_mut() = vec![dest];
                }
            }

            // A drag-and-drop → move (or copy, with Ctrl) the sources into the
            // destination directory. Sources already in `dest` are skipped (a
            // copy onto its own dir, or a no-op move, would just error).
            #[cfg(feature = "console")]
            AppMsg::ColumnDropped { srcs, dest, copy } => {
                let movable: Vec<PathBuf> = srcs
                    .into_iter()
                    .filter(|s| s.parent() != Some(dest.as_path()))
                    .collect();
                if movable.is_empty() {
                    return;
                }
                let conflicts = overwrite_conflicts(&movable, &dest);
                if conflicts.is_empty() {
                    self.run_drop(movable, &dest, copy, &sender);
                } else {
                    self.confirm_overwrite(
                        &conflicts,
                        AppMsg::DropConfirmed {
                            srcs: movable,
                            dest,
                            copy,
                        },
                        &sender,
                    );
                }
            }

            // Cancel a held set (Escape): clear the clipboard and the cut dimming.
            #[cfg(feature = "console")]
            AppMsg::ClipboardCancel => {
                if !self.clipboard.borrow().is_empty() {
                    self.clear_clipboard_on_success.set(false);
                    self.clear_clipboard();
                }
            }

            // A column's empty space was clicked: drop everything to its right and
            // clear the action target (the column itself stays, with no selection).
            AppMsg::ColumnDeselected { index } => {
                #[cfg(feature = "console")]
                self.selection.borrow_mut().clear();
                self.collapse_to(index + 1, &sender);
            }

            // Drop the held set into a directory (the given one, or the current/
            // deepest), as a real `cp -r`/`mv` (P8). A move empties the clipboard
            // *on success* (deferred to CommandDone, so a failed move keeps the held
            // set); a copy keeps it, so the set can be pasted into several places.
            #[cfg(feature = "console")]
            AppMsg::ActionPaste(target) => {
                let dest = target.or_else(|| self.nav.deepest());
                if let Some(dest) = dest {
                    self.paste_into(&dest, false, &sender);
                }
            }

            // The user confirmed overwriting → paste without re-checking.
            #[cfg(feature = "console")]
            AppMsg::PasteConfirmed(dest) => {
                self.paste_into(&dest, true, &sender);
            }

            // The user confirmed overwriting a drop → run it without re-checking.
            #[cfg(feature = "console")]
            AppMsg::DropConfirmed { srcs, dest, copy } => {
                self.run_drop(srcs, &dest, copy, &sender);
            }

            #[cfg(feature = "console")]
            AppMsg::RunCommand { cmd, reveal, commit } => {
                // Only typed commands feed autosuggestion (not action-issued
                // gio trash / cp / mv …).
                if reveal {
                    self.console.record_history(&cmd);
                }
                self.console.append_command(&cmd);
                let cwd = self
                    .nav
                    .deepest()
                    .unwrap_or_else(|| self.nav.root().to_path_buf());

                // `cd` is app-owned: intercept it and navigate the browser
                // instead of spawning a shell (the columns *are* the cwd).
                if let Some(target) = parse_cd(&cmd, &cwd) {
                    self.go_to(&target, &sender);
                    return;
                }

                // Env mutations fold into the directory's context (each command is
                // its own `sh -c`, so they wouldn't otherwise persist). The value
                // is expanded against the effective env, so `export PATH=$PATH:/x`
                // works. Recorded in the transcript (it's a state change), not run.
                if let Some(op) = crate::context::parse_env_op(&cmd) {
                    let op = match op {
                        crate::context::EnvOp::Set(k, v) => {
                            let expanded =
                                crate::context::expand(&v, |var| self.contexts.effective(&cwd, var));
                            crate::context::EnvOp::Set(k, expanded)
                        }
                        unset => unset,
                    };
                    self.contexts.apply(&cwd, op);
                    return;
                }

                // A recognised search (grep/rg/find/fd/glob) routes its output to
                // the results pane, not the transcript. Neither pane opens eagerly:
                // the log opens only when output appears (CommandOutput), and the
                // results pane only on a well-formed search (SearchDone) — so a
                // silent command and an errored search don't pop a pane.
                let search_cmd = search_command(&cmd);
                let is_search = search_cmd.is_some();
                if is_search {
                    self.search = Some(Search {
                        query: cmd.clone(),
                        base: cwd.clone(),
                    });
                }
                // The shell command actually run (glob is translated to `find`).
                let run = search_cmd.unwrap_or_else(|| cmd.clone());

                // A search keeps stdout (→ results) and stderr (→ transcript)
                // separate; everything else merges stderr into the streamed output.
                let stderr_flag = if is_search {
                    gio::SubprocessFlags::STDERR_PIPE
                } else {
                    gio::SubprocessFlags::STDERR_MERGE
                };
                let launcher = gio::SubprocessLauncher::new(
                    gio::SubprocessFlags::STDOUT_PIPE | stderr_flag,
                );
                launcher.set_cwd(&cwd);

                // Build the argv. With mise, run via `mise exec` so the command
                // gets *this directory's* declared env (like a real terminal here);
                // our session overrides go on top via `env` so they still win.
                // Without mise, apply overrides to the launcher and run sh directly.
                let overrides = self.contexts.overrides_for(&cwd);
                let mut argv: Vec<std::ffi::OsString> = Vec::new();
                if self.mise_env {
                    argv.extend(["mise".into(), "exec".into(), "--".into()]);
                    if !overrides.is_empty() {
                        argv.push("env".into());
                        for (key, value) in &overrides {
                            match value {
                                Some(v) => argv.push(format!("{key}={v}").into()),
                                None => {
                                    argv.push("-u".into());
                                    argv.push((*key).into());
                                }
                            }
                        }
                    }
                } else {
                    for (key, value) in &overrides {
                        match value {
                            Some(v) => launcher.setenv(
                                std::ffi::OsStr::new(key),
                                std::ffi::OsStr::new(v),
                                true,
                            ),
                            None => launcher.unsetenv(std::ffi::OsStr::new(key)),
                        }
                    }
                }
                argv.extend(["sh".into(), "-c".into(), std::ffi::OsString::from(&run)]);
                let argv: Vec<&std::ffi::OsStr> = argv.iter().map(|s| s.as_os_str()).collect();
                let proc = match launcher.spawn(&argv) {
                    Ok(proc) => proc,
                    Err(e) => {
                        // A spawn failure (e.g. a vanished cwd) is output worth
                        // seeing — reveal the log like any other error, rather than
                        // appending silently into a closed panel.
                        self.reveal_history();
                        self.console.append_output(&format!("error: {e}"));
                        return;
                    }
                };
                self.command_started();
                let input = sender.input_sender().clone();
                if is_search {
                    // Read stdout (→ results) and stderr (→ transcript) to the end,
                    // then report both. (Searches show on completion, not streamed.)
                    glib::spawn_future_local(async move {
                        let (mut stdout, truncated) =
                            read_stream_capped(proc.stdout_pipe(), MAX_SEARCH_BYTES).await;
                        // A capped read can stop mid-line; drop the partial tail so
                        // the parser never sees a half-formed final hit.
                        if truncated {
                            if let Some(nl) = stdout.rfind('\n') {
                                stdout.truncate(nl + 1);
                            }
                        }
                        let (stderr, _) =
                            read_stream_capped(proc.stderr_pipe(), MAX_SEARCH_BYTES).await;
                        let _ = input.send(AppMsg::SearchDone {
                            stdout,
                            stderr,
                            truncated,
                        });
                    });
                } else if let Some(stdout) = proc.stdout_pipe() {
                    // Non-search: stream stdout (stderr merged in) live to the transcript.
                    glib::spawn_future_local(async move {
                        loop {
                            match stdout.read_bytes_future(4096, glib::Priority::DEFAULT).await {
                                Ok(bytes) if !bytes.is_empty() => {
                                    let output = String::from_utf8_lossy(&bytes).into_owned();
                                    let _ = input.send(AppMsg::CommandOutput { output });
                                }
                                _ => break, // EOF or read error
                            }
                        }
                        // stdout EOF ≠ process exit; await the status for success.
                        let success = proc.wait_check_future().await.is_ok();
                        // Carry the undo/redo commit with the result — applied (gated
                        // on success) per-command, so a failed / polkit-cancelled
                        // action changes no stack and rapid actions can't mis-associate.
                        let _ = input.send(AppMsg::CommandDone { success, commit });
                    });
                } else {
                    self.console.finish_output();
                }
            }

            #[cfg(feature = "console")]
            AppMsg::CommandOutput { output } => {
                // Output worth seeing (often an error from an action) reveals the
                // history if it was closed — idempotent if already open.
                self.reveal_history();
                self.console.stream_output(&output);
            }

            #[cfg(feature = "console")]
            AppMsg::CommandDone { success, commit } => {
                self.command_finished();
                self.console.finish_output();
                // If a command removed a directory we were inside (trash, `rm`, a
                // move), drop the now-dangling columns and cwd (items the monitor
                // can't fix on its own — `nav.path` has no monitor). Runs for typed
                // commands too (they carry no `commit`), so `rm somedir` reconciles.
                if success {
                    self.prune_missing(&sender);
                }
                // A move-paste releases its held set only once the move succeeded.
                if self.clear_clipboard_on_success.replace(false) && success {
                    self.clear_clipboard();
                }
                // Record the result on the undo/redo stacks. An entry moves between
                // stacks only when its command succeeded; on failure it returns to the
                // stack it came from (the world didn't change), so undo/redo stay
                // truthful even when a step errors or its polkit prompt is cancelled.
                if let Some(commit) = commit {
                    // The directories this action wrote to — used below to reconcile
                    // any column that a file monitor failed to update.
                    let write_dirs = match &commit {
                        UndoCommit::Action(r) | UndoCommit::Undo(r) | UndoCommit::Redo(r) => {
                            r.write_dirs.clone()
                        }
                    };
                    match commit {
                        UndoCommit::Action(r) => {
                            if success {
                                self.undo_stack.borrow_mut().push(r);
                                self.redo_stack.borrow_mut().clear();
                            }
                        }
                        UndoCommit::Undo(r) => {
                            let stack = if success { &self.redo_stack } else { &self.undo_stack };
                            stack.borrow_mut().push(r);
                        }
                        UndoCommit::Redo(r) => {
                            let stack = if success { &self.undo_stack } else { &self.redo_stack };
                            stack.borrow_mut().push(r);
                        }
                    }
                    if success {
                        self.reconcile_columns(&write_dirs);
                    }
                    self.update_action_bar();
                }
            }

            // Search finished — stdout becomes the results list; stderr (errors,
            // e.g. grep run in a bad directory) goes to the transcript so the list
            // stays clean (empty on no matches).
            #[cfg(feature = "console")]
            AppMsg::SearchDone {
                stdout,
                stderr,
                truncated,
            } => {
                self.command_finished();
                let search = self.search.take();
                if stderr.trim().is_empty() {
                    // A well-formed search → show the list (even if empty) and
                    // record a one-line summary in the log (a result, not output),
                    // so the command + its outcome build history without opening it.
                    if let Some(search) = search {
                        let (rows, total) = crate::results::parse(&stdout, &search.base);
                        let n = rows.len();
                        // Route the hits into the browser (directory badges +
                        // matched-file highlight) before handing rows to the list.
                        self.build_search_index(&rows);
                        self.results
                            .set_rows(&search.query, &search.base, rows, total, truncated);
                        self.open_results();
                        self.refresh_search_marks();
                        let summary = if truncated {
                            format!("{n}+ results (output truncated)")
                        } else {
                            format!("{total} result{}", if total == 1 { "" } else { "s" })
                        };
                        self.console.stream_output(&summary);
                    }
                    self.console.finish_output();
                } else {
                    // An error → the log, not the results pane (which stays put).
                    self.console.stream_output(&stderr);
                    self.console.finish_output();
                    self.reveal_history();
                }
            }

            // A results row was activated → steer the browser to that path (and, for
            // a grep hit, scroll the preview to the matched line).
            #[cfg(feature = "console")]
            AppMsg::ResultSelected { path, line } => {
                if path.is_dir() {
                    self.go_to(&path, &sender);
                } else if let Some(parent) = path.parent() {
                    self.go_to(parent, &sender);
                    if let Some(last) = self.columns.len().checked_sub(1) {
                        self.columns
                            .send(last, ColumnInput::SelectChild(path.clone()));
                    }
                    *self.selection.borrow_mut() = vec![path.clone()];
                    self.update_action_bar();
                    // Show the preview pane *before* rendering, so the view is on
                    // screen when it scrolls to the line (go_to switched to the map).
                    #[cfg(all(feature = "treemap", not(feature = "terminal")))]
                    self.show_preview_pane();
                    let file = gio::File::for_path(&path);
                    match line {
                        Some(n) => self.preview.emit(PreviewMsg::ShowAt { file, line: n }),
                        None => self.preview.emit(PreviewMsg::Show(file)),
                    }
                }
            }

            #[cfg(feature = "console")]
            AppMsg::CloseResults => {
                self.search = None;
                self.results.clear();
                self.results.widget.set_visible(false);
                // Badges live with the results pane — clear them when it closes.
                self.clear_search_index();
                self.refresh_search_marks();
            }

            // Flip the map's expanded/collapsed state from the seam-bar toggle.
            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            AppMsg::ToggleMap => {
                sender.input(AppMsg::ToggleTreemap(!self.treemap_visible.get()));
            }

            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            AppMsg::ToggleTreemap(show) => {
                self.treemap_visible.set(show);
                // The seam bar (toggle + dir name/size) stays; only the area below it
                // collapses, so the toggle is always reachable.
                if let Some(b) = &self.map_toggle {
                    b.set_icon_name(if show { "pan-down-symbolic" } else { "pan-end-symbolic" });
                    b.set_tooltip_text(Some(if show { "Collapse the map" } else { "Expand the map" }));
                }
                // Slide the divider (the stack stays in the tree, shrinking to 0 — so
                // the area squeezes smoothly rather than vanishing).
                if let Some(split) = &self.split {
                    let h = split.height();
                    if show {
                        let pos = self.map_expanded_pos.get();
                        self.animate_split_to(if pos > 0 { pos } else { (h as f64 * 0.5) as i32 });
                    } else {
                        // Remember the divider, then slide it to the seam floor (the
                        // Paned clamps the over-target to the collapsed min).
                        self.map_expanded_pos.set(split.position());
                        self.animate_split_to(h);
                    }
                }
                // Keep the seam's dir label current either way (cheap when collapsed).
                self.refresh_treemap();
            }

            #[cfg(all(feature = "treemap", not(feature = "terminal")))]
            AppMsg::TreemapActivate(path, is_dir) => {
                if self.nav.deepest().as_deref() == Some(path.as_path()) {
                    // Clicked the frame (the current dir) → go up a level, unless
                    // we're already at the navigator root.
                    if path.as_path() != self.nav.root() {
                        if let Some(parent) = path.parent() {
                            self.go_to(parent, &sender);
                        }
                    }
                } else if is_dir {
                    // A child directory → drill in (the map zooms).
                    self.go_to(&path, &sender);
                } else {
                    // A file cell → preview it (mirrors selecting it in the
                    // browser): show the preview pane and highlight the row in the
                    // current dir's column so the map and browser stay in sync.
                    self.preview.emit(PreviewMsg::Show(gio::File::for_path(&path)));
                    self.show_preview_pane();
                    let last = self.columns.len().saturating_sub(1);
                    self.columns.send(last, ColumnInput::SelectChild(path.clone()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::dir_chain;
    use std::path::{Path, PathBuf};

    #[test]
    fn chain_under_root() {
        assert_eq!(
            dir_chain(Path::new("/a"), Path::new("/a/b/c")),
            vec![
                PathBuf::from("/a"),
                PathBuf::from("/a/b"),
                PathBuf::from("/a/b/c"),
            ]
        );
    }

    #[test]
    fn chain_at_root() {
        assert_eq!(
            dir_chain(Path::new("/a"), Path::new("/a")),
            vec![PathBuf::from("/a")]
        );
    }

    #[test]
    fn chain_outside_root_is_just_target() {
        assert_eq!(
            dir_chain(Path::new("/a"), Path::new("/x/y")),
            vec![PathBuf::from("/x/y")]
        );
    }
}

