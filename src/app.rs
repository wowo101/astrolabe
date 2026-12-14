// SPDX-License-Identifier: MPL-2.0
//! Root component: the horizontal stack of Miller columns plus the command
//! surface, preview and treemap panes around it.
//!
//! `NavState` (one directory per column + the focused index) is the single
//! source of truth for "where am I"; the column widgets are kept in sync with
//! it. Selecting an entry truncates the path to that column and, for a
//! directory, appends a new one.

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

    /// Deepest directory currently shown, or the root.
    fn deepest_dir(&self) -> PathBuf {
        self.path.last().cloned().unwrap_or_else(|| self.root().to_path_buf())
    }

    /// Deepest directory currently shown — the working directory for console
    /// commands, and the treemap's subject.
    #[cfg(any(feature = "console", feature = "treemap"))]
    fn deepest(&self) -> Option<PathBuf> {
        self.path.last().cloned()
    }
}

/// A tab's saved location (see tabs.rs): what the live browser state is rebuilt
/// from when the tab becomes active again. The active tab's entry is refreshed
/// only as it is left; until then the live fields are its truth.
#[derive(Clone, Debug)]
struct TabState {
    /// The deepest folder shown.
    dir: PathBuf,
    /// The single file selected in that folder, if any.
    select: Option<PathBuf>,
    /// Back/forward history and its cursor.
    #[cfg(feature = "console")]
    history: Vec<PathBuf>,
    #[cfg(feature = "console")]
    cursor: usize,
    /// The columns' horizontal scroll; `None` = scrolled to the deepest column,
    /// where every navigation lands.
    scroll: Option<f64>,
}

impl TabState {
    /// A fresh tab at `dir`, its history starting there.
    fn at(dir: &Path) -> Self {
        TabState {
            dir: dir.to_path_buf(),
            select: None,
            #[cfg(feature = "console")]
            history: vec![dir.to_path_buf()],
            #[cfg(feature = "console")]
            cursor: 0,
            scroll: None,
        }
    }
}

/// A tab's title: the folder's name, or "/" for the root (as the window title).
fn tab_title(dir: &Path) -> String {
    match dir.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => "/".to_string(),
    }
}

pub struct App {
    columns: FactoryVecDeque<Column>,
    preview: Controller<Preview>,
    /// The toplevel window, kept so the title can track the current location
    /// ("Astrolabe · <folder>").
    window: adw::ApplicationWindow,
    nav: NavState,
    /// This window's tabs; the active one's location is `nav` and the history
    /// fields, the others' are saved here.
    tabs: crate::tabs::TabList<TabState>,
    /// The strip above the content showing the tabs (hidden with one).
    tab_strip: crate::tabs::TabStrip,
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
    /// The indexed search in flight or last shown.
    #[cfg(feature = "console")]
    search: Option<ActiveSearch>,
    /// Bumped per indexed search, so a superseded one's late answers are dropped.
    #[cfg(feature = "console")]
    search_gen: Cell<u64>,
    /// The folder a search being typed covers, fixed when the line becomes an
    /// `s <words>` (so following a result doesn't move the search) and cleared
    /// when it stops being one or is submitted.
    #[cfg(feature = "console")]
    typing_scope: Option<PathBuf>,
    /// The run id current when the results pane's list was last claimed: a
    /// console search with an older id finishing later leaves the list alone.
    #[cfg(feature = "console")]
    results_claim: Cell<u64>,
    /// Commands still running, by run id — so a stop button can kill one.
    #[cfg(feature = "console")]
    running: RefCell<std::collections::HashMap<u64, gio::Subprocess>>,
    /// The next run id handed out by `RunCommand`.
    #[cfg(feature = "console")]
    next_run: Cell<u64>,
    /// The background count behind a multi-selection's summary.
    sizing: SelectionSizing,
    /// Targets of copies/moves still running: the planner treats them as taken, so
    /// two quick pastes can't pick the same name or overwrite each other.
    #[cfg(feature = "console")]
    inflight: RefCell<std::collections::HashSet<PathBuf>>,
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
    /// The content Copy/Cut put on the system clipboard, while it is still there
    /// (compared with `Clipboard::content()` to tell our claim from another's).
    #[cfg(feature = "console")]
    clip_provider: RefCell<Option<gtk::gdk::ContentProvider>>,
    /// When the held set was read from another app's clipboard (a paste), the
    /// mode and URIs read — so a re-announced clipboard can be compared with it,
    /// and a cut can clear that app's clipboard once the move succeeds.
    #[cfg(feature = "console")]
    clip_foreign: RefCell<Option<(ClipMode, Vec<String>)>>,
    /// Whether the system clipboard (not ours) offers files, which enables Paste
    /// with nothing held.
    #[cfg(feature = "console")]
    clip_offers_files: Cell<bool>,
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
    /// GIO's volume monitor, the source of the rail's device section (kept alive
    /// for its change signals).
    #[cfg(feature = "console")]
    volume_monitor: gio::VolumeMonitor,
    /// Handlers this window connected on process-wide objects (the volume monitor,
    /// the display clipboard), disconnected when the window closes (`shutdown`).
    #[cfg(feature = "console")]
    global_handlers: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
    /// Pending rail rebuild after device changes.
    #[cfg(feature = "console")]
    devices_debounce: Rc<RefCell<Option<glib::SourceId>>>,
    /// The left rail's button container, rebuilt when the set changes.
    #[cfg(feature = "console")]
    favourites_bar: Option<gtk::Box>,
    /// Each favourite's path and its rail button, so the one matching the current
    /// location can be highlighted (without rebuilding the rail on every nav).
    #[cfg(feature = "console")]
    favourite_buttons: RefCell<Vec<(PathBuf, gtk::Button)>>,
    /// Move-pastes of a held cut still running; while any is, other actions
    /// don't end the cut, so a failed move still keeps the set.
    #[cfg(feature = "console")]
    cut_pastes: Cell<u32>,
    /// The rail's "+" at its foot, where the icon picker opens.
    #[cfg(feature = "console")]
    favourite_add: RefCell<Option<gtk::Button>>,
    /// Watches the favourites file, which every window shares; `None` if it can't.
    #[cfg(feature = "console")]
    favourites_watch: Option<gio::FileMonitor>,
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
    /// The path the powerline last showed, so a selection that doesn't change the
    /// location (arrowing through files) skips its rebuild and git probes.
    last_crumb: RefCell<Vec<PathBuf>>,
    /// The columns scroller (the find popover's anchor). `None` until laid out.
    columns_scroller: Option<gtk::ScrolledWindow>,
    /// The preview's column, rightmost in the stack (see [`preview_column`]); shown
    /// while a file or a multi-selection is selected.
    preview_column: Option<gtk::Box>,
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
    /// Shared with every column: whether Paste has something to paste – a held set,
    /// or files on the system clipboard (the context menu shows Paste only then).
    clipboard_held: Rc<Cell<bool>>,
    /// Treemap "insight" view: a third, co-visible pane below the browser.
    #[cfg(feature = "treemap")]
    treemap: crate::treemap::Treemap,
    #[cfg(feature = "treemap")]
    treemap_visible: Cell<bool>,
    /// Resizable split holding the columns (top) and the bottom pane.
    #[cfg(feature = "treemap")]
    split: Option<gtk::Paned>,
    /// The map's expand/collapse toggle in the always-visible seam bar (its arrow
    /// tracks open/closed).
    #[cfg(feature = "treemap")]
    map_toggle: Option<gtk::Button>,
    /// The split divider position to restore when the map is re-expanded (0 = none
    /// yet, fall back to a balanced 50%).
    #[cfg(feature = "treemap")]
    map_expanded_pos: Cell<i32>,
    /// The in-flight expand/collapse animation of the split divider (kept alive
    /// while it plays; replaced on each toggle).
    #[cfg(feature = "treemap")]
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
}

/// An indexed search (`s <words>` typed or submitted in the console): its query,
/// the sources still answering, and the merged list shown in the results pane.
/// Kept after it finishes so "Search all of Home" and Enter can reuse it.
#[cfg(feature = "console")]
struct ActiveSearch {
    gen: u64,
    query: crate::search::Query,
    /// Started by typing `s <words>` (live, not yet submitted).
    from_typing: bool,
    /// Set when it's stopped or superseded: its file comparisons give up.
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The subprocesses answering it, stopped if it's superseded.
    procs: Vec<gio::Subprocess>,
    /// Sources yet to answer.
    pending: usize,
    /// Stopped before every source answered.
    stopped: bool,
    merged: crate::search::Merged,
    /// The `search` verb's transcript entry, which gets the summary.
    run: Option<u64>,
    /// Whether the index was asked (`tinysparql` installed), and whether it failed
    /// to answer (LocalSearch not running).
    index_asked: bool,
    index_failed: bool,
}

#[cfg(feature = "console")]
impl ActiveSearch {
    /// The results title: counts, the query and its folder, and what's missing.
    fn title(&self) -> String {
        use crate::results::plural;
        let names = self.merged.names();
        let mut title = format!("{names} name{}", plural(names));
        if self.index_asked && !self.index_failed {
            title.push_str(&format!(" · {} in contents", self.merged.contents()));
        }
        title.push_str(&format!(
            " — “{}” in {}",
            self.query.text,
            crate::search::scope_label(&self.query.scope)
        ));
        if !self.index_asked {
            title.push_str(" · names only: LocalSearch isn't installed");
        } else if self.index_failed {
            title.push_str(" · names only: LocalSearch didn't answer");
        }
        if self.stopped {
            title.push_str(" · stopped");
        } else if self.pending > 0 {
            title.push_str(" · searching…");
        }
        title
    }

    /// The `search` verb's one-line summary for the transcript.
    fn summary(&self) -> String {
        let n = self.merged.files();
        format!("{n} result{}", crate::results::plural(n))
    }
}

/// Spawn one source of indexed search `gen`; its answer comes back as a
/// `SearchPart`. Returns the process so a superseded search can stop it; a
/// failed spawn reports an empty, failed part at once.
#[cfg(feature = "console")]
fn spawn_search_job(
    gen: u64,
    job: crate::search::Job,
    query: &crate::search::Query,
    sender: &ComponentSender<App>,
) -> Option<gio::Subprocess> {
    let source = job.source;
    let launcher = gio::SubprocessLauncher::new(
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    );
    own_process_group(&launcher);
    let argv: Vec<&std::ffi::OsStr> = job.argv.iter().map(|a| a.as_os_str()).collect();
    let Ok(proc) = launcher.spawn(&argv) else {
        sender.input(AppMsg::SearchPart { gen, source, rows: Vec::new(), ok: false });
        return None;
    };
    let input = sender.input_sender().clone();
    let q = query.clone();
    let child = proc.clone();
    glib::spawn_future_local(async move {
        let (mut out, truncated) = read_stream_capped(child.stdout_pipe(), MAX_SEARCH_BYTES).await;
        if truncated {
            if let Some(nl) = out.rfind('\n') {
                out.truncate(nl + 1);
            }
        }
        // A walk that met unreadable folders exits non-zero with its hits
        // intact; only the index's exit status says whether it answered.
        let ok = child.wait_check_future().await.is_ok() || !source.is_index();
        let rows = gio::spawn_blocking(move || crate::search::parse(source, &out, &q))
            .await
            .unwrap_or_default();
        let _ = input.send(AppMsg::SearchPart { gen, source, rows, ok });
    });
    Some(proc)
}

/// Keyboard navigation directions (arrows or vim hjkl).
#[derive(Debug)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
}

/// The background count behind a multi-selection's summary: its generation, which
/// a newer selection, a single file or a hidden preview supersedes, and the running
/// count's cancel flag.
#[derive(Default)]
struct SelectionSizing {
    gen: Cell<u64>,
    cancel: RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
}

impl SelectionSizing {
    /// Stop the running count, if any, and start a new generation.
    fn supersede(&self) -> u64 {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.gen.set(self.gen.get() + 1);
        self.gen.get()
    }
}

/// How a context-menu script runs, as GNOME Files runs it: in the folder it was
/// chosen in, with the variables Files sets for its scripts.
#[cfg(feature = "console")]
#[derive(Debug)]
pub struct ScriptRun {
    cwd: PathBuf,
    env: Vec<(&'static str, String)>,
}

#[derive(Debug)]
pub enum AppMsg {
    /// An entry was selected in the column at `index`.
    ColumnSelected {
        index: usize,
        file: gio::File,
        is_dir: bool,
        /// Size from the column's listing (so selecting needn't stat the file).
        size: u64,
    },
    /// Several entries selected in the column at `index` — a set to act on.
    ColumnMultiSelected {
        index: usize,
        count: usize,
        paths: Vec<PathBuf>,
    },
    /// Progress of a multi-selection's background count (`gen` from
    /// [`SelectionSizing`]): its total as shown, and what it leaves out.
    SelectionSize { gen: u64, count: usize, total: String, note: Option<String> },
    /// The pointer is hovering an entry (path) — cross-modal highlight.
    Hover(Option<PathBuf>),
    /// Keyboard navigation within/between columns.
    Nav(Nav),
    /// Jump to a directory (breadcrumb click).
    NavigateTo(PathBuf),
    /// Open another window at this window's current folder (Ctrl+N).
    NewWindow,
    /// Open a tab at the current folder and switch to it (Ctrl+T, the strip's +).
    NewTab,
    /// Open a tab at this folder behind the current one (middle-click, menu).
    OpenInNewTab(PathBuf),
    /// Close this tab, or the active one (`None`, Ctrl+W); the last tab closes
    /// the window.
    CloseTab(Option<usize>),
    /// Switch to the tab at this index.
    SelectTab(usize),
    /// Switch to the tab this many places along, wrapping (Ctrl+Tab, Ctrl+PgDn).
    StepTab(i32),
    /// A tab was dragged from `from` to `to` in the strip.
    MoveTab { from: usize, to: usize },
    /// Show the properties dialog for these paths (one or many). Sent by the context
    /// menu's Properties; the entry point for any other trigger (a shortcut, D-Bus).
    // Only the console build's context menu sends it so far.
    #[cfg_attr(not(feature = "console"), allow(dead_code))]
    ShowProperties(Vec<PathBuf>),
    /// The properties dialog's Apply: run the permission change as a recorded,
    /// reversible `chmod` (elevated when the user doesn't own a target).
    #[cfg(feature = "console")]
    ApplyPermissions(crate::properties::PermissionChange),
    /// Toggle whether hidden files are shown.
    SetShowHidden(bool),
    /// Change the sort mode (re-sorts every column). The switch is in the console
    /// build's action bar.
    #[cfg(feature = "console")]
    SetSort(SortMode),
    /// Action bar: step back/forward through navigation history.
    #[cfg(feature = "console")]
    NavBack,
    #[cfg(feature = "console")]
    NavForward,
    /// Action bar: move the current selection to the trash (no confirmation).
    #[cfg(feature = "console")]
    ActionTrash,
    /// Restore the selection from the Trash (inside the Trash folder).
    #[cfg(feature = "console")]
    ActionRestore,
    /// Empty the Trash, after a confirmation.
    #[cfg(feature = "console")]
    ActionEmptyTrash,
    /// The user confirmed emptying the Trash.
    #[cfg(feature = "console")]
    EmptyTrashConfirmed,
    /// Shift+Delete: delete the selection permanently, after a confirmation.
    #[cfg(feature = "console")]
    ActionDeletePermanently,
    /// The user confirmed a permanent delete of these paths.
    #[cfg(feature = "console")]
    DeleteConfirmed(Vec<PathBuf>),
    /// Alt+Enter: the properties dialog for the selection.
    #[cfg(feature = "console")]
    PropertiesOfSelection,
    /// Ctrl+A: select everything in the focused column.
    SelectAll,
    /// Select every entry in the column showing this directory (context menu).
    #[cfg(feature = "console")]
    SelectAllIn(PathBuf),
    /// '/': open the find entry for the focused column.
    FindOpen,
    /// Jump this many pages through the previewed PDF (`ö` `ä`).
    #[cfg(feature = "pdf")]
    PreviewPage(i32),
    /// The find entry's text changed (`next` = step to the following match).
    FindText { text: String, next: bool },
    /// Ctrl+L: put `cd ` in the console input and focus it (the location entry).
    #[cfg(feature = "console")]
    FocusLocation,
    /// Alt+↑: go to the parent of the current folder.
    NavUp,
    /// Give keyboard focus to the column at this index.
    FocusColumn(usize),
    /// F5 / Ctrl+R: re-check every column against the disk.
    Reload,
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
    /// Copy `template` into `dir` as a new document (context menu → New Document),
    /// then rename it inline.
    #[cfg(feature = "console")]
    ActionNewDocument { dir: PathBuf, template: PathBuf },
    /// Zip the selection into an archive next to it (context menu).
    #[cfg(feature = "console")]
    ActionCompress,
    /// Extract an archive into a new folder next to it (context menu).
    #[cfg(feature = "console")]
    ActionExtract(PathBuf),
    /// Run `script` on the selection, in `dir` (context menu → Scripts).
    #[cfg(feature = "console")]
    ActionRunScript { dir: PathBuf, script: PathBuf },
    /// An inline rename was committed in a column — run the `mv`.
    #[cfg(feature = "console")]
    ColumnRenamed { old_path: PathBuf, new_name: String },
    /// Files (as URIs) were drag-and-dropped onto a directory — copy or move them
    /// (`copy` is the action the drop settled on; see `clipboard::settle_drop_action`).
    #[cfg(feature = "console")]
    ColumnDropped {
        uris: Vec<String>,
        dest: PathBuf,
        copy: bool,
    },
    /// A right-click set the action target (without navigating into it): the
    /// clicked row, or the multi-selection containing it.
    #[cfg(feature = "console")]
    ColumnContextTarget { index: usize, paths: Vec<PathBuf> },
    /// Run a command. `reveal` marks a typed command, recorded for autosuggestion;
    /// actions pass `false`. Either way the history opens only once the command
    /// produces output (see `CommandOutput`). `commit`, if set, records the command
    /// on the undo/redo stacks once it succeeds. `release_clipboard` clears the held
    /// copy/move set once the command succeeds (a move-paste; a failed move keeps
    /// the set). `script` runs a context-menu script (see [`ScriptRun`]).
    #[cfg(feature = "console")]
    RunCommand {
        cmd: String,
        reveal: bool,
        commit: Option<UndoCommit>,
        release_clipboard: bool,
        script: Option<ScriptRun>,
    },
    /// Stop running command `run` (its stop button in the transcript).
    #[cfg(feature = "console")]
    StopCommand(u64),
    /// A long copy/move's progress: `done` of `total` bytes so far.
    #[cfg(feature = "console")]
    Progress { run: u64, done: u64, total: u64 },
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
    /// Add `dir` to the favourites rail — opens the icon picker first.
    #[cfg(feature = "console")]
    AddFavourite(PathBuf),
    /// The rail's "+" — favourite the current directory.
    #[cfg(feature = "console")]
    AddCurrentFavourite,
    /// The icon picker chose `icon` for the pending favourite `path` — commit it.
    #[cfg(feature = "console")]
    FavouriteChosen { path: PathBuf, icon: String },
    /// A drive, volume or mount appeared, changed or went away (debounced).
    #[cfg(feature = "console")]
    DevicesChanged,
    /// Rebuild the favourites rail (favourites and devices).
    #[cfg(feature = "console")]
    RebuildRail,
    /// Mount the volume with this key (a click on an unmounted device), then go there.
    #[cfg(feature = "console")]
    MountVolume(String),
    /// Eject (or unmount) the mount whose root is this path.
    #[cfg(feature = "console")]
    EjectMount(PathBuf),
    /// A mount is about to go away: leave it if this window is inside it.
    #[cfg(feature = "console")]
    LeaveMount(PathBuf),
    /// A device operation failed; show why in the log.
    #[cfg(feature = "console")]
    DeviceError(String),
    /// Remove the favourite for `path` from the rail (its right-click menu).
    #[cfg(feature = "console")]
    RemoveFavourite(PathBuf),
    /// The favourites file changed (another window, or by hand) — re-read it and
    /// rebuild the rail if it differs.
    #[cfg(feature = "console")]
    ReloadFavourites,
    /// Cancel a held copy/move set (Escape) — clears it, the cut dimming and our claim
    /// on the system clipboard.
    #[cfg(feature = "console")]
    ClipboardCancel,
    /// The system clipboard changed owner or content (its `changed` signal).
    #[cfg(feature = "console")]
    ClipboardChanged,
    /// Another app's clipboard was read for a paste into `dest`: its mode and
    /// URIs, or why it couldn't be read.
    #[cfg(feature = "console")]
    ClipboardRead {
        dest: PathBuf,
        files: Result<(ClipMode, Vec<String>), String>,
    },
    /// A re-announced clipboard no longer holds the set read from it earlier
    /// (`uris`), so that mirrored set is dropped.
    #[cfg(feature = "console")]
    ClipboardMirrorStale(Vec<String>),
    /// A column's empty space was clicked — deselect it and collapse its children.
    ColumnDeselected { index: usize },
    /// A chunk of run `run`'s output (streamed live).
    #[cfg(feature = "console")]
    CommandOutput { run: u64, output: String },
    /// Run `run` finished; `success` is its exit status (0 = ok). `commit`, if
    /// set, records the result on the undo/redo stacks.
    #[cfg(feature = "console")]
    CommandDone {
        run: u64,
        cwd: PathBuf,
        success: bool,
        commit: Option<UndoCommit>,
        release_clipboard: bool,
        /// A file action from the app: its success ends a pending cut.
        ends_cut: bool,
    },
    /// Search run `run` finished. `stdout` is parsed into the results pane (titled
    /// `query`, paths resolved against `base`); `stderr` (errors) goes to the
    /// transcript. `truncated` is set when stdout hit the byte cap
    /// (`MAX_SEARCH_BYTES`) — the read stopped and closed the pipe, so the results
    /// are a prefix of the matches.
    #[cfg(feature = "console")]
    SearchDone {
        run: u64,
        query: String,
        base: PathBuf,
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
    /// Ctrl+F: put `s ` in the console input and focus it.
    #[cfg(feature = "console")]
    FocusSearch,
    /// The console line settled after typing: an `s <words>` line searches live.
    #[cfg(feature = "console")]
    ConsoleLine(String),
    /// "Search all of Home": run the current search again over the home folder.
    #[cfg(feature = "console")]
    SearchWiden,
    /// One source answered indexed search `gen`; `ok` is false when it failed
    /// (LocalSearch not running, `fd` missing).
    #[cfg(feature = "console")]
    SearchPart {
        gen: u64,
        source: crate::search::Source,
        rows: Vec<crate::search::Hit>,
        ok: bool,
    },
    /// Two listed files of indexed search `gen` hold the same bytes.
    #[cfg(feature = "console")]
    SearchSame { gen: u64, a: PathBuf, b: PathBuf },
    /// Expand/collapse the map area (the seam-bar toggle) — flips the current state.
    #[cfg(feature = "treemap")]
    ToggleMap,
    /// Set the map area expanded (`true`) or collapsed (`false`).
    #[cfg(feature = "treemap")]
    ToggleTreemap(bool),
    /// An entry was clicked in the treemap.
    #[cfg(feature = "treemap")]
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

/// The browser's keyboard shortcuts (active while focus is in the columns): the
/// message to send, and whether the key is consumed. GNOME Files' keys where they
/// exist (Ctrl+C/X/V, F2, Delete, Shift+Delete, Ctrl+A, Ctrl+Shift+N), plus vim
/// movement (hjkl), '/' to find, Space to quick-look, Ctrl+Backspace to trash.
fn browser_shortcut(keyval: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> Option<(AppMsg, bool)> {
    use gtk::gdk::ModifierType as M;
    let ctrl = state.contains(M::CONTROL_MASK);
    let shift = state.contains(M::SHIFT_MASK);
    let alt = state.contains(M::ALT_MASK);
    #[cfg(feature = "console")]
    {
        use gtk::gdk::Key;
        let msg = match keyval {
            // Escape cancels a held copy/move set; it isn't consumed (an open
            // popover or rename entry may want it too).
            Key::Escape => return Some((AppMsg::ClipboardCancel, false)),
            Key::BackSpace if ctrl => AppMsg::ActionTrash,
            Key::Delete | Key::KP_Delete if shift => AppMsg::ActionDeletePermanently,
            Key::Delete | Key::KP_Delete => AppMsg::ActionTrash,
            Key::space if !ctrl => AppMsg::QuickLook,
            Key::z | Key::Z if ctrl && shift => AppMsg::ActionRedo,
            Key::z | Key::Z if ctrl => AppMsg::ActionUndo,
            Key::c | Key::C if ctrl && !shift => AppMsg::ActionCopy,
            Key::x | Key::X if ctrl => AppMsg::ActionCut,
            Key::v | Key::V if ctrl => AppMsg::ActionPaste(None),
            Key::N | Key::n if ctrl && shift => AppMsg::ActionNewFolder(None),
            Key::Return | Key::KP_Enter if alt => AppMsg::PropertiesOfSelection,
            Key::F2 => AppMsg::ActionRename,
            _ => return browser_nav_shortcut(keyval, ctrl, alt),
        };
        Some((msg, true))
    }
    #[cfg(not(feature = "console"))]
    {
        let _ = shift;
        browser_nav_shortcut(keyval, ctrl, alt)
    }
}

/// The browser shortcuts that exist in every build: movement, select-all, find,
/// and `ö` `ä` to page through a previewed PDF (German-layout keys, which German
/// keymaps commonly use in place of `[` `]`).
fn browser_nav_shortcut(keyval: gtk::gdk::Key, ctrl: bool, alt: bool) -> Option<(AppMsg, bool)> {
    use gtk::gdk::Key;
    if alt {
        return None;
    }
    let msg = match keyval {
        Key::a | Key::A if ctrl => AppMsg::SelectAll,
        _ if ctrl => return None,
        Key::slash | Key::KP_Divide => AppMsg::FindOpen,
        #[cfg(feature = "pdf")]
        Key::odiaeresis => AppMsg::PreviewPage(-1),
        #[cfg(feature = "pdf")]
        Key::adiaeresis => AppMsg::PreviewPage(1),
        Key::Down | Key::j => AppMsg::Nav(Nav::Down),
        Key::Up | Key::k => AppMsg::Nav(Nav::Up),
        Key::Right | Key::l => AppMsg::Nav(Nav::Right),
        Key::Left | Key::h => AppMsg::Nav(Nav::Left),
        _ => return None,
    };
    Some((msg, true))
}

/// Window-wide shortcuts, taken before any focused widget sees them: Alt+←/→
/// back/forward, Alt+↑ parent, Alt+Home home, Ctrl+L location, Ctrl+F search,
/// Ctrl+H hidden files, F5/Ctrl+R reload, Ctrl+T new tab, Ctrl+Tab/Ctrl+PgDn and
/// Ctrl+Shift+Tab/Ctrl+PgUp next/previous tab. Ctrl+Tab is how GTK moves focus out
/// of a text view; here it switches tabs even from the console input.
fn window_shortcut(
    keyval: gtk::gdk::Key,
    state: gtk::gdk::ModifierType,
    hidden_shown: bool,
) -> Option<AppMsg> {
    use gtk::gdk::{Key, ModifierType as M};
    let ctrl = state.contains(M::CONTROL_MASK);
    let alt = state.contains(M::ALT_MASK);
    match keyval {
        #[cfg(feature = "console")]
        Key::Left if alt => Some(AppMsg::NavBack),
        #[cfg(feature = "console")]
        Key::Right if alt => Some(AppMsg::NavForward),
        Key::Up if alt => Some(AppMsg::NavUp),
        Key::Home if alt => Some(AppMsg::NavigateTo(glib::home_dir())),
        #[cfg(feature = "console")]
        Key::l | Key::L if ctrl => Some(AppMsg::FocusLocation),
        #[cfg(feature = "console")]
        Key::f | Key::F if ctrl => Some(AppMsg::FocusSearch),
        Key::h | Key::H if ctrl => Some(AppMsg::SetShowHidden(!hidden_shown)),
        Key::F5 => Some(AppMsg::Reload),
        Key::r | Key::R if ctrl => Some(AppMsg::Reload),
        Key::t | Key::T if ctrl => Some(AppMsg::NewTab),
        Key::Tab | Key::Page_Down if ctrl => Some(AppMsg::StepTab(1)),
        Key::ISO_Left_Tab | Key::Page_Up if ctrl => Some(AppMsg::StepTab(-1)),
        _ => None,
    }
}

/// While run `run` copies or moves `pairs`, report the targets' size against the
/// sources', starting after a second (so quick transfers show no bar and cost no
/// walk). Sizes are walked off the main thread, one walk at a time, pausing at least
/// a second and four times the last walk's duration between them. Stops when the
/// process exits.
#[cfg(feature = "console")]
fn watch_progress(
    run: u64,
    pairs: Vec<(PathBuf, PathBuf)>,
    proc: gio::Subprocess,
    input: relm4::Sender<AppMsg>,
) {
    let (srcs, targets): (Vec<PathBuf>, Vec<PathBuf>) = pairs.into_iter().unzip();
    glib::spawn_future_local(async move {
        let size_of = |paths: Vec<PathBuf>| {
            gio::spawn_blocking(move || paths.iter().map(|p| tree_size(p)).sum::<u64>())
        };
        // Wait first: most transfers (any same-filesystem move) are done by then,
        // and walking their sources would only race them.
        glib::timeout_future(std::time::Duration::from_secs(1)).await;
        if proc.has_exited() {
            return;
        }
        let total = size_of(srcs).await.unwrap_or(0);
        loop {
            if proc.has_exited() {
                break;
            }
            let started = std::time::Instant::now();
            let done = size_of(targets.clone()).await.unwrap_or(0);
            if proc.has_exited() {
                break;
            }
            let _ = input.send(AppMsg::Progress { run, done, total });
            // Back off on big trees: wait at least a second, and at least four times
            // as long as the walk took, so measuring never competes much with copying.
            let pause = std::time::Duration::from_secs(1).max(started.elapsed() * 4);
            glib::timeout_future(pause).await;
        }
    });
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
    fn go_to(&mut self, target: &Path) {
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

        self.truncate_to(common);
        for dir in &chain[common..] {
            self.push_column(dir);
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

        self.rebuild_breadcrumb(false);

        // Navigation always lands on a directory: no file preview; the map frames it.
        self.hide_preview();
        #[cfg(feature = "treemap")]
        self.show_map_pane();
    }

    /// Steer to `path`: a directory is navigated to; a file is selected in its
    /// folder's column and previewed (scrolled to `line` for a grep hit). Shown even
    /// when it is hidden (show-hidden switches on).
    fn reveal_entry(&mut self, path: &Path, line: Option<u32>) {
        if path.is_dir() {
            self.go_to(path);
        } else if let Some(parent) = path.parent() {
            self.reveal_hidden_in_path(path);
            self.go_to(parent);
            let last = self.columns.len().saturating_sub(1);
            self.columns.send(last, ColumnInput::SelectChild(path.to_path_buf()));
            self.show_file(path, last, line, None);
        }
    }

    /// Drop every column past `depth` and truncate `nav.path` with them, keeping the
    /// P2 invariant `columns.len() == nav.path.len()`. The single truncation path,
    /// so the hover bookkeeping can't point at a column that no longer exists.
    fn truncate_to(&mut self, depth: usize) {
        {
            let mut guard = self.columns.guard();
            while guard.len() > depth {
                guard.pop_back();
            }
        }
        self.nav.path.truncate(depth);
        if self.last_hover_col.get().is_some_and(|c| c >= depth) {
            self.last_hover_col.set(None);
        }
    }

    /// Append a column for `dir` (and its `nav.path` entry).
    fn push_column(&mut self, dir: &Path) {
        self.columns.guard().push_back(ColumnInit {
            dir: gio::File::for_path(dir),
            show_hidden: self.show_hidden.clone(),
            clipboard_held: self.clipboard_held.clone(),
            search: self.search_hits.clone(),
            sort_mode: self.sort_mode.clone(),
            width: self.default_col_width,
        });
        self.nav.path.push(dir.to_path_buf());
    }

    /// Show `path` (a file in column `col`) as the selection: the action target,
    /// the preview column (scrolled to `line` for a grep hit), the file's cell
    /// highlighted on the map and the seam header. The one "select a file" path,
    /// shared by column clicks, search results and map clicks, so all three leave
    /// the same state behind.
    fn show_file(&mut self, path: &Path, col: usize, line: Option<u32>, size: Option<u64>) {
        self.sizing.supersede();
        self.nav.focused = col.min(self.nav.path.len().saturating_sub(1));
        #[cfg(feature = "console")]
        {
            *self.selection.borrow_mut() = vec![path.to_path_buf()];
            self.update_action_bar();
        }
        #[cfg(feature = "treemap")]
        {
            // Picking a file in a shallower column cut the columns back to its
            // folder; frame that folder before highlighting the file in it.
            let folder = self.nav.deepest();
            if folder.is_some() && self.treemap.framed() != folder {
                self.show_map_pane();
            }
            self.treemap.set_selection(vec![path.to_path_buf()]);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let size = size.unwrap_or_else(|| {
                std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
            });
            self.treemap.set_header_file(&name, size);
        }
        #[cfg(not(feature = "treemap"))]
        let _ = size;
        self.show_preview_column();
        let file = gio::File::for_path(path);
        #[cfg(feature = "console")]
        if let Some(n) = line {
            self.preview.emit(PreviewMsg::ShowAt { file, line: n });
            return;
        }
        #[cfg(not(feature = "console"))]
        let _ = line;
        self.preview.emit(PreviewMsg::Show(file));
    }

    /// Open the '/' find entry: a small popover over the columns whose text selects
    /// the first matching name in the focused column as you type. Enter or Escape
    /// closes it (the selection stays); ↓ or Ctrl+G steps to the next match.
    fn open_find(&self, sender: &ComponentSender<Self>) {
        let Some(anchor) = &self.columns_scroller else {
            return;
        };
        let pop = gtk::Popover::new();
        pop.set_has_arrow(false);
        pop.set_position(gtk::PositionType::Top);
        pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(12, anchor.height() - 4, 1, 1)));
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some("Find in this folder"));
        entry.set_width_chars(24);
        {
            let input = sender.input_sender().clone();
            entry.connect_search_changed(move |e| {
                let _ = input.send(AppMsg::FindText {
                    text: e.text().to_string(),
                    next: false,
                });
            });
        }
        {
            let input = sender.input_sender().clone();
            entry.connect_next_match(move |e| {
                let _ = input.send(AppMsg::FindText {
                    text: e.text().to_string(),
                    next: true,
                });
            });
        }
        let keys = gtk::EventControllerKey::new();
        {
            let input = sender.input_sender().clone();
            let entry = entry.clone();
            keys.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gtk::gdk::Key::Down {
                    let _ = input.send(AppMsg::FindText {
                        text: entry.text().to_string(),
                        next: true,
                    });
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        entry.add_controller(keys);
        {
            let pop = pop.downgrade();
            entry.connect_activate(move |_| {
                if let Some(p) = pop.upgrade() {
                    p.popdown();
                }
            });
        }
        {
            let pop = pop.downgrade();
            entry.connect_stop_search(move |_| {
                if let Some(p) = pop.upgrade() {
                    p.popdown();
                }
            });
        }
        pop.set_child(Some(&entry));
        // Hand focus back to the focused column so arrows and shortcuts continue
        // from the match.
        let focused = self.nav.focused;
        let input = sender.input_sender().clone();
        pop.connect_closed(move |p| {
            p.unparent();
            let _ = input.send(AppMsg::FocusColumn(focused));
        });
        pop.set_parent(anchor);
        pop.popup();
        entry.grab_focus();
    }

    /// Explicitly scroll the columns so the deepest (rightmost) column is visible —
    /// the place just navigated to, with its near-context filling leftward (a path
    /// that fits is fully shown). Called on *navigation* (drill-in, jump,
    /// back/forward, …) and when the preview column opens, so collapsing/deselecting
    /// leaves the scroll where it was.
    fn reveal_deepest_column(&self) {
        if let Some(adj) = &self.columns_hadj {
            crate::util::scroll_to_end(adj);
        }
    }

    /// Show the preview column (rightmost, beside the selection's column) and
    /// scroll it into view once it's laid out (see `util::scroll_to_end`).
    /// (`GtkViewport::scroll_to` on the just-shown column measured it before its
    /// first allocation and scrolled to the start instead.)
    fn show_preview_column(&self) {
        if let Some(column) = &self.preview_column {
            column.set_visible(true);
            self.reveal_deepest_column();
        }
    }

    /// Hide the preview column and drop any in-flight render.
    fn hide_preview(&self) {
        self.sizing.supersede();
        self.preview.emit(PreviewMsg::Hide);
        if let Some(column) = &self.preview_column {
            column.set_visible(false);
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
    /// point the focus at the new deepest, hide the preview, and refresh the map +
    /// breadcrumb. A *collapse*, not a navigation — the horizontal scroll is left where
    /// the user had it. Callers do their own selection bookkeeping around this. Shared
    /// by the empty-space deselect and the delete-prune.
    fn collapse_to(&mut self, keep: usize) {
        self.truncate_to(keep);
        self.nav.focused = keep.saturating_sub(1);

        self.hide_preview();
        self.rebuild_breadcrumb(false);
        #[cfg(feature = "treemap")]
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
    fn prune_missing(&mut self) {
        // First path member that has genuinely vanished → everything from there down is
        // invalid (a child of a deleted directory can't exist). `path_vanished` treats
        // only ENOENT as gone (see its doc), so a permission/IO blip on a shallow
        // ancestor can't collapse us to root. Root (`/`) never vanishes, so `keep` ≥ 1.
        let keep = self
            .nav
            .path
            .iter()
            .position(|d| crate::util::path_vanished(d))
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
        self.selection.borrow_mut().retain(|p| !crate::util::path_vanished(p));
        self.update_action_bar();

        self.collapse_to(keep);
    }

    /// After a command, drop the members of a multi-selection that are gone from
    /// disk. A column reports its lone selected entry vanishing itself, but a set
    /// shrinking leaves its selection without a change signal, so the summary (preview
    /// column, map, seam) and the action target are refreshed here: collapsed when
    /// nothing is left, the survivor shown when one is, re-summarised otherwise.
    #[cfg(feature = "console")]
    fn prune_selection_set(&mut self, sender: &ComponentSender<Self>) {
        let before = self.selection.borrow().clone();
        if before.len() < 2 {
            return;
        }
        let left: Vec<PathBuf> =
            before.iter().filter(|p| !crate::util::path_vanished(p)).cloned().collect();
        if left.len() == before.len() {
            return;
        }
        let Some(col) = before[0].parent().and_then(|d| self.column_of(d)) else {
            return;
        };
        match left.as_slice() {
            [] => {
                self.selection.borrow_mut().clear();
                self.columns.send(col, ColumnInput::Deselect);
                self.collapse_to(col + 1);
                self.update_action_bar();
            }
            [one] => self.show_file(one, col, None, None),
            _ => {
                let count = left.len();
                *self.selection.borrow_mut() = left.clone();
                self.update_action_bar();
                #[cfg(feature = "treemap")]
                self.treemap.set_selection(left.clone());
                self.summarise_selection(count, left, sender);
            }
        }
    }

    /// Summarise a multi-selection of `count` items in the preview column and the
    /// map header, counting its space on disk – folders included, by the rule in
    /// `du` – on a worker thread. Both update as the count runs, a few times a
    /// second, until it finishes or a newer subject supersedes it.
    fn summarise_selection(&self, count: usize, paths: Vec<PathBuf>, sender: &ComponentSender<Self>) {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let gen = self.sizing.supersede();
        let cancel = Arc::new(AtomicBool::new(false));
        *self.sizing.cancel.borrow_mut() = Some(cancel.clone());
        self.show_selection_size(count, "…".into(), None);
        let tally = Arc::new(crate::du::Tally::default());
        {
            let (tally, cancel) = (tally.clone(), cancel.clone());
            let spawned = std::thread::Builder::new()
                .name("selection-size".into())
                .spawn(move || {
                    crate::du::walk(&paths, &tally, &cancel);
                    tally.done.store(true, Ordering::Relaxed);
                });
            if spawned.is_err() {
                self.show_selection_size(count, "—".into(), None);
                return;
            }
        }
        let input = sender.input_sender().clone();
        let mut shown = String::new();
        glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
            if cancel.load(Ordering::Relaxed) {
                return glib::ControlFlow::Break;
            }
            let done = tally.done.load(Ordering::Relaxed);
            let left_out = tally.left_out();
            let total = crate::du::total_text(tally.disk.load(Ordering::Relaxed), left_out, !done);
            if total != shown || done {
                shown = total.clone();
                let note = left_out.describe();
                let _ = input.send(AppMsg::SelectionSize { gen, count, total, note });
            }
            if done {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    /// Show a multi-selection's count and total in the preview column and the map
    /// header.
    fn show_selection_size(&self, count: usize, total: String, note: Option<String>) {
        #[cfg(feature = "treemap")]
        self.treemap.set_header_summary(count, &total);
        self.preview.emit(PreviewMsg::Summary { count, total, note });
    }

    /// The index of the column showing `dir`, if it's open.
    fn column_of(&self, dir: &Path) -> Option<usize> {
        self.nav.path.iter().position(|d| d == dir)
    }

    /// Smoothly animate the split divider to `target` (eased ~200ms) — so the map
    /// area, and the seam bar (with its toggle) riding above it, slide rather than
    /// jump. `set_position` clamps each frame, so an over-target collapse settles at
    /// the seam floor.
    #[cfg(feature = "treemap")]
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
    #[cfg(feature = "treemap")]
    fn refresh_treemap(&self) {
        if let Some(dir) = self.nav.deepest() {
            if self.treemap_visible.get() {
                self.treemap.show(&dir);
            } else {
                self.treemap.frame_label(&dir);
            }
        }
    }

    /// Make the framed directory the map's subject again: clear any highlighted
    /// selection, release the seam header to track the directory, and re-frame.
    #[cfg(feature = "treemap")]
    fn show_map_pane(&self) {
        self.treemap.set_selection(Vec::new());
        // A multi-selection re-pins the header right after, with its count·size.
        self.treemap.unpin_header();
        self.refresh_treemap();
    }

    /// Set the window title to the **current folder name alone** — the "active
    /// content". By the GTK/Wayland convention the title is just the document/
    /// location; the *app name* comes from the app-id, and shells compose the two
    /// (e.g. DMS shows "Astrolabe · <folder>"). Putting "Astrolabe" in the
    /// title too would double it. The filesystem root has no name, so show "/".
    /// The active tab carries the same title, with the full path as its tooltip.
    fn update_window_title(&self) {
        let dir = self.nav.deepest_dir();
        let title = tab_title(&dir);
        self.window.set_title(Some(&title));
        self.tab_strip
            .set_title(self.tabs.active(), &title, &dir.to_string_lossy());
    }

    /// The live location as a tab to come back to.
    fn capture_tab(&self) -> TabState {
        let dir = self.nav.deepest_dir();
        // A selected folder is the deepest column itself; only a file in it is
        // a selection to restore. A multi-selection isn't kept.
        #[cfg(feature = "console")]
        let select = {
            let sel = self.selection.borrow();
            match sel.as_slice() {
                [one] if one.parent() == Some(dir.as_path()) => Some(one.clone()),
                _ => None,
            }
        };
        #[cfg(not(feature = "console"))]
        let select = None;
        let scroll = self.columns_hadj.as_ref().and_then(|adj| {
            let at_end = adj.value() >= adj.upper() - adj.page_size() - 1.0;
            (!at_end).then(|| adj.value())
        });
        TabState {
            dir,
            select,
            #[cfg(feature = "console")]
            history: self.nav_history.borrow().clone(),
            #[cfg(feature = "console")]
            cursor: self.nav_cursor.get(),
            scroll,
        }
    }

    /// Rebuild the browser from the tab at `index` (already the active one): its
    /// history, then its folder and selected file, then its scroll. A folder that
    /// has gone since opens at its nearest existing ancestor.
    fn restore_tab(&mut self, index: usize) {
        let Some(state) = self.tabs.get(index).cloned() else { return };
        #[cfg(feature = "console")]
        {
            *self.nav_history.borrow_mut() = state.history;
            self.nav_cursor.set(state.cursor);
            self.nav_history_lock.set(true);
        }
        let select = state.select.filter(|f| f.symlink_metadata().is_ok() && state.dir.is_dir());
        match select {
            Some(file) => self.reveal_entry(&file, None),
            None => {
                let dir = state.dir.ancestors().find(|d| d.is_dir()).unwrap_or(Path::new("/"));
                self.go_to(dir);
            }
        }
        // The switch may have removed the focused column; keep the keys working.
        if gtk::prelude::GtkWindowExt::focus(&self.window).is_none() {
            let last = self.columns.len().saturating_sub(1);
            self.columns.send(last, ColumnInput::GrabFocus);
        }
        #[cfg(feature = "console")]
        {
            self.nav_history_lock.set(false);
            // Record the fallback when the folder had gone (a no-op otherwise).
            self.record_nav(&self.nav.deepest_dir(), false);
            self.update_action_bar();
        }
        if let (Some(adj), Some(value)) = (&self.columns_hadj, state.scroll) {
            crate::util::scroll_to(adj, value);
        }
    }

    /// Make the tab at `index` the active one, saving the one being left.
    fn activate_tab(&mut self, index: usize) {
        if index == self.tabs.active() || self.tabs.get(index).is_none() {
            return;
        }
        self.tabs.set(self.tabs.active(), self.capture_tab());
        self.tabs.set_active(index);
        self.tab_strip.set_active(index);
        self.restore_tab(index);
    }

    /// Add a tab at `dir` at the end of the strip; returns its index.
    fn add_tab(&mut self, dir: &Path) -> usize {
        self.tab_strip.push(&tab_title(dir), &dir.to_string_lossy());
        self.tabs.push(TabState::at(dir))
    }

    /// Refresh everything that tracks the location after `nav.path` changed: the
    /// powerline (path + git + runtimes + clock; skipped when the path is unchanged,
    /// as when arrowing through files), the window title, the console's
    /// per-directory transcript, and the back/forward history. `stepping` says the
    /// move came from stepping through a column (arrow keys / clicks), which
    /// coalesces sibling visits in the history.
    fn rebuild_breadcrumb(&self, stepping: bool) {
        #[cfg(not(feature = "console"))]
        let _ = stepping;
        if *self.last_crumb.borrow() != self.nav.path {
            self.powerline.update(&self.nav.path);
            *self.last_crumb.borrow_mut() = self.nav.path.clone();
        }
        self.update_window_title();
        // The console shows the current directory's history — navigating switches
        // contexts (per-directory transcript).
        #[cfg(feature = "console")]
        if let Some(dir) = self.nav.deepest() {
            self.console.set_dir(&dir);
            self.record_nav(&dir, stepping);
            self.update_action_bar();
        }
        // Light up the favourite that contains the current location.
        #[cfg(feature = "console")]
        self.refresh_favourites_active();
    }

    /// Record a visit to `dir` in the back/forward history, unless we're moving
    /// within it (a back/forward step) or already sitting on it. A new visit
    /// truncates any forward entries (the classic browser model). While `stepping`
    /// through a column, a visit to a *sibling* of the current entry replaces it, so
    /// arrowing down a list of folders doesn't make Back replay every one. The
    /// history keeps the newest `MAX_NAV_HISTORY` entries.
    #[cfg(feature = "console")]
    fn record_nav(&self, dir: &Path, stepping: bool) {
        const MAX_NAV_HISTORY: usize = 500;
        if self.nav_history_lock.get() {
            return;
        }
        let mut history = self.nav_history.borrow_mut();
        let cursor = self.nav_cursor.get();
        let current = history.get(cursor).cloned();
        if current.as_deref() == Some(dir) {
            return; // already here
        }
        history.truncate(cursor + 1);
        let sibling = current.is_some_and(|c| c.parent().is_some() && c.parent() == dir.parent());
        if stepping && sibling && !history.is_empty() {
            history.pop();
        }
        history.push(dir.to_path_buf());
        if history.len() > MAX_NAV_HISTORY {
            let excess = history.len() - MAX_NAV_HISTORY;
            history.drain(..excess);
        }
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
        let held = self.clipboard.borrow().len();
        // Paste works on a held set, or on files another app put on the clipboard.
        let can_paste = held > 0 || self.clip_offers_files.get();
        self.clipboard_held.set(can_paste); // gates the context menu's Paste item
    }

    /// Whether the selection is trashed items (direct children of the Trash), where
    /// trash gestures delete permanently and Restore applies.
    #[cfg(feature = "console")]
    fn selection_trashed(&self) -> bool {
        let sel = self.selection.borrow();
        !sel.is_empty() && sel.iter().all(|p| is_trashed_item(p))
    }

    /// Refuse an action on paths inside the Trash (it would orphan their
    /// `.trashinfo` records), saying what to use instead. True when refused.
    #[cfg(feature = "console")]
    fn refuse_in_trash(&self, what: &str, paths: &[PathBuf]) -> bool {
        if paths.iter().any(|p| in_trash_tree(p)) {
            self.refuse(&format!("{what}: not inside the Trash — use Restore or Delete Permanently"));
            return true;
        }
        false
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

    /// Start an indexed search, superseding any in flight. `run` is the `search`
    /// verb's transcript entry, if it came from the console. Each source answers
    /// in its own `SearchPart`; the pane opens at once and fills as they do.
    #[cfg(feature = "console")]
    fn start_search(
        &mut self,
        query: crate::search::Query,
        from_typing: bool,
        run: Option<u64>,
        sender: &ComponentSender<Self>,
    ) {
        self.cancel_search();
        let gen = self.search_gen.get() + 1;
        self.search_gen.set(gen);
        self.claim_results();
        let jobs = crate::search::jobs(&query);
        let index_asked = jobs.iter().any(|j| j.source.is_index());
        let pending = jobs.len();
        let procs = jobs
            .into_iter()
            .filter_map(|job| spawn_search_job(gen, job, &query, sender))
            .collect();
        let home = glib::home_dir();
        let widen = query.scope != home && query.scope.starts_with(&home);
        let search = ActiveSearch {
            gen,
            query,
            from_typing,
            cancel: Default::default(),
            procs,
            pending,
            stopped: false,
            merged: crate::search::Merged::default(),
            run,
            index_asked,
            index_failed: false,
        };
        self.results.start(&search.query.scope, &search.title(), widen);
        self.search = Some(search);
        self.clear_search_index();
        self.refresh_search_marks();
        self.open_results();
        if run.is_some() {
            self.command_started();
        }
    }

    /// Stop the indexed search's sources still answering (their late answers
    /// are dropped by generation), keeping what it has listed. A `search` verb
    /// still running is logged as stopped.
    #[cfg(feature = "console")]
    fn stop_search(&mut self) {
        let Some(search) = self.search.as_mut() else {
            return;
        };
        // Comparisons may still be running after every source has answered.
        search.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        if search.pending == 0 {
            return;
        }
        for proc in search.procs.drain(..) {
            if !proc.has_exited() {
                stop_process_group(&proc);
            }
        }
        search.pending = 0;
        search.stopped = true;
        let run = search.run.take();
        self.results.set_title(&search.title());
        if let Some(run) = run {
            self.finish_run(run, "stopped");
        }
    }

    /// Stop the indexed search and forget it (another list replaces it).
    #[cfg(feature = "console")]
    fn cancel_search(&mut self) {
        self.stop_search();
        self.search = None;
    }

    /// Log `summary` as the result of console run `run` and end it.
    #[cfg(feature = "console")]
    fn finish_run(&self, run: u64, summary: &str) {
        self.console.stream_output(run, summary);
        self.console.finish_output(run);
        self.command_finished();
    }

    /// Take the results pane for a search starting now: a console search that
    /// started earlier and finishes later must not replace it (`SearchDone`).
    #[cfg(feature = "console")]
    fn claim_results(&self) {
        self.results_claim.set(self.next_run.get());
    }

    /// Hide the results pane and the browser's search marks.
    #[cfg(feature = "console")]
    fn close_results(&self) {
        self.results.clear();
        self.results.widget.set_visible(false);
        // Badges live with the results pane — clear them when it closes.
        self.clear_search_index();
        self.refresh_search_marks();
    }

    /// Build the routed-into-the-browser search index from the hits: the matched
    /// files, and a count of matches under each ancestor directory (so a column can
    /// badge directories that lead to hits). `rows` is already capped at
    /// `results::MAX_ROWS`, which bounds the ancestor walk.
    #[cfg(feature = "console")]
    fn build_search_index(&self, rows: &[crate::results::ResultRow]) {
        let mut hits = self.search_hits.borrow_mut();
        hits.matches.clear();
        hits.subtree.clear();
        for path in rows.iter().flat_map(|r| std::iter::once(&r.path).chain(&r.copies)) {
            hits.matches.insert(path.clone());
            let mut anc = path.parent();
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

    /// The display's system clipboard (shared with every other app).
    #[cfg(feature = "console")]
    fn system_clipboard(&self) -> gtk::gdk::Clipboard {
        self.console.widget.clipboard()
    }

    /// Hold a set for copy/move (Copy/Cut) and publish it on the system clipboard
    /// in the formats other file managers read, so it can be pasted there too.
    #[cfg(feature = "console")]
    fn hold_clipboard(&self, paths: Vec<PathBuf>, mode: ClipMode) {
        let provider = crate::clipboard::clipboard_content(&paths, mode);
        match self.system_clipboard().set_content(Some(&provider)) {
            Ok(()) => *self.clip_provider.borrow_mut() = Some(provider),
            Err(e) => tracing::warn!("couldn't put the set on the clipboard: {e}"),
        }
        *self.clip_foreign.borrow_mut() = None;
        self.set_held(paths, mode);
    }

    /// Hold a set read from another app's clipboard (`uris`, in `mode`) for the
    /// paste it was read for, without claiming the clipboard.
    #[cfg(feature = "console")]
    fn mirror_clipboard(&self, paths: Vec<PathBuf>, mode: ClipMode, uris: Vec<String>) {
        *self.clip_foreign.borrow_mut() = Some((mode, uris));
        self.set_held(paths, mode);
    }

    /// The single place the held set is stored, so the derived `clipboard_held`
    /// flag and the cut dimming can't drift. A cut dims its rows until paste or
    /// cancel; a copy leaves them as is.
    #[cfg(feature = "console")]
    fn set_held(&self, paths: Vec<PathBuf>, mode: ClipMode) {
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

    /// Forget the held set without touching the system clipboard.
    #[cfg(feature = "console")]
    fn drop_held(&self) {
        self.clipboard.borrow_mut().clear();
        *self.clip_foreign.borrow_mut() = None;
        self.broadcast_cut(Vec::new());
        self.update_action_bar();
    }

    /// End a pending cut; a held copy stays, to be pasted again.
    #[cfg(feature = "console")]
    fn cancel_cut(&self) {
        if self.clip_mode.get() == ClipMode::Move && !self.clipboard.borrow().is_empty() {
            self.clear_clipboard(false);
        }
    }

    /// Release the held set (paste-success or cancel) — the single clear path. Our
    /// own claim on the system clipboard goes with it, so a cancelled cut is no
    /// longer offered as a cut. `moved` (a cut's move succeeded) also empties
    /// another app's clipboard the set was read from, if it still holds that set:
    /// the files have left the places it names.
    #[cfg(feature = "console")]
    fn clear_clipboard(&self, moved: bool) {
        let cb = self.system_clipboard();
        let ours = self.clip_provider.borrow_mut().take();
        if ours.is_some() && cb.content() == ours {
            let _ = cb.set_content(None::<&gtk::gdk::ContentProvider>);
        }
        let foreign = self.clip_foreign.borrow().clone();
        if let (true, Some(read)) = (moved, foreign) {
            glib::spawn_future_local(async move {
                if matches!(crate::clipboard::read_files(&cb).await, Ok(now) if now == read) {
                    let _ = cb.set_content(None::<&gtk::gdk::ContentProvider>);
                }
            });
        }
        self.drop_held();
    }

    /// The system clipboard changed: track whether it offers files to paste, and
    /// drop a held set it no longer carries — ours once another app (or window)
    /// takes the clipboard, or one read from another app once its content differs
    /// (Wayland re-announces an unchanged clipboard on focus, so that is checked by
    /// reading it again).
    #[cfg(feature = "console")]
    fn clipboard_changed(&self, sender: &ComponentSender<Self>) {
        let cb = self.system_clipboard();
        let content = cb.content();
        let ours = content.is_some() && *self.clip_provider.borrow() == content;
        let offers = !ours && crate::clipboard::offers_files(&cb.formats().mime_types());
        self.clip_offers_files.set(offers);
        if !ours {
            let published = self.clip_provider.borrow_mut().take();
            let foreign = self.clip_foreign.borrow().clone();
            if published.is_some() || (foreign.is_some() && !offers) {
                self.drop_held();
            } else if let Some(read) = foreign {
                let input = sender.input_sender().clone();
                glib::spawn_future_local(async move {
                    let now = crate::clipboard::read_files(&cb).await;
                    if !matches!(now, Ok(now) if now == read) {
                        let _ = input.send(AppMsg::ClipboardMirrorStale(read.1));
                    }
                });
            }
        }
        self.update_action_bar();
    }

    /// Paste another app's files: read the clipboard asynchronously, then paste
    /// what it holds into `dest` (`ClipboardRead`).
    #[cfg(feature = "console")]
    fn paste_from_system(&self, dest: PathBuf, sender: &ComponentSender<Self>) {
        let cb = self.system_clipboard();
        let input = sender.input_sender().clone();
        glib::spawn_future_local(async move {
            let files = crate::clipboard::read_files(&cb).await;
            let _ = input.send(AppMsg::ClipboardRead { dest, files });
        });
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
                // Unparent on close, or each right-click leaves a popover behind.
                pop.connect_closed(|p| p.unparent());
                if let Some(b) = btn_weak.upgrade() {
                    pop.set_parent(&b);
                    pop.popup();
                }
            });
            btn.add_controller(rc);
            bar.append(&btn);
        }

        // Devices: removable drives, phones and network mounts, below the favourites.
        let devices = crate::devices::list(&self.volume_monitor);
        if !devices.is_empty() {
            let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
            sep.add_css_class("favourites-sep");
            bar.append(&sep);
        }
        for device in devices {
            let btn = gtk::Button::new();
            btn.set_child(Some(&gtk::Image::from_gicon(device.icon())));
            btn.add_css_class("flat");
            btn.add_css_class("favourite");
            btn.set_cursor_from_name(Some("pointer"));
            let input = sender.input_sender().clone();
            match device {
                crate::devices::Device::Mounted { name, root, mount, .. } => {
                    btn.set_tooltip_text(Some(&format!("{name} — right-click to eject")));
                    self.favourite_buttons.borrow_mut().push((root.clone(), btn.clone()));
                    {
                        let input = input.clone();
                        let root = root.clone();
                        btn.connect_clicked(move |_| {
                            let _ = input.send(AppMsg::NavigateTo(root.clone()));
                        });
                    }
                    let label = if mount.can_eject() { "Eject" } else { "Unmount" };
                    let rc = gtk::GestureClick::new();
                    rc.set_button(gtk::gdk::BUTTON_SECONDARY);
                    let btn_weak = btn.downgrade();
                    rc.connect_pressed(move |_, _, _, _| {
                        let pop = gtk::Popover::new();
                        pop.add_css_class("menu");
                        let item = gtk::Button::with_label(label);
                        item.add_css_class("flat");
                        let input = input.clone();
                        let root = root.clone();
                        let pop_weak = pop.downgrade();
                        item.connect_clicked(move |_| {
                            let _ = input.send(AppMsg::EjectMount(root.clone()));
                            if let Some(p) = pop_weak.upgrade() {
                                p.popdown();
                            }
                        });
                        pop.set_child(Some(&item));
                        pop.connect_closed(|p| p.unparent());
                        if let Some(b) = btn_weak.upgrade() {
                            pop.set_parent(&b);
                            pop.popup();
                        }
                    });
                    btn.add_controller(rc);
                }
                crate::devices::Device::Unmounted { name, key, .. } => {
                    btn.set_tooltip_text(Some(&format!("{name} — click to mount")));
                    btn.add_css_class("unmounted");
                    btn.connect_clicked(move |_| {
                        let _ = input.send(AppMsg::MountVolume(key.clone()));
                    });
                }
            }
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
        *self.favourite_add.borrow_mut() = Some(add);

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
    /// symbolic icons; choosing one commits the favourite (`FavouriteChosen`). It
    /// opens to the right of the rail's "+", where the new favourite will appear. A
    /// popover beside its anchor may slide up to stay on screen; one below or above
    /// may only flip (GTK's anchor hints), so pointing below the full-height rail
    /// put it off-screen.
    #[cfg(feature = "console")]
    fn open_icon_picker(&self, path: PathBuf, sender: &ComponentSender<Self>) {
        let Some(add) = self.favourite_add.borrow().clone() else {
            return;
        };
        let pop = gtk::Popover::new();
        pop.set_position(gtk::PositionType::Right);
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
        pop.connect_closed(|p| p.unparent());
        pop.set_parent(&add);
        pop.popup();
    }

    /// Pop the top of the undo stack and run its inverse (elevated if needed). On
    /// success it moves to the redo stack; on failure, back to undo (handled in
    /// `CommandDone`). An inverse with nothing left to restore (its trashed items are
    /// gone) is dropped with a note, so it can't pin older entries. Callers do the
    /// overwrite re-check first.
    #[cfg(feature = "console")]
    fn undo_top(&self, sender: &ComponentSender<Self>) {
        let Some(r) = self.undo_stack.borrow_mut().pop() else {
            return;
        };
        match r.inverse.resolve() {
            Ok((inverse, missing)) => {
                if !missing.is_empty() {
                    let names: Vec<String> =
                        missing.iter().map(|p| p.display().to_string()).collect();
                    self.refuse(&format!(
                        "undo: not in your Trash any more, skipped: {}",
                        names.join(", ")
                    ));
                }
                let cmd = r.elevate(inverse);
                sender.input(AppMsg::RunCommand {
                    cmd,
                    reveal: false,
                    commit: Some(UndoCommit::Undo(r)),
                    release_clipboard: false,
                    script: None,
                });
            }
            Err(why) => self.refuse(&format!("{why} (dropped from undo)")),
        }
        self.update_action_bar();
    }

    /// Pop the top of the redo stack and re-run its forward command (elevated if
    /// needed). On success it returns to the undo stack; on failure, back to redo
    /// (handled in `CommandDone`).
    #[cfg(feature = "console")]
    fn redo_top(&self, sender: &ComponentSender<Self>) {
        let Some(mut r) = self.redo_stack.borrow_mut().pop() else {
            return;
        };
        r.before_forward();
        let cmd = r.elevate(r.forward.clone());
        sender.input(AppMsg::RunCommand {
            cmd,
            reveal: false,
            commit: Some(UndoCommit::Redo(r)),
            release_clipboard: false,
            script: None,
        });
        self.update_action_bar();
    }

    /// Run a reversible action: execute its forward command (elevated when it needs
    /// rights the user lacks — see `Reversible::elevate`) and, on success, record it as undoable.
    #[cfg(feature = "console")]
    fn run_reversible(&self, mut r: Reversible, release_clipboard: bool, sender: &ComponentSender<Self>) {
        r.before_forward();
        let cmd = r.elevate(r.forward.clone());
        sender.input(AppMsg::RunCommand {
            cmd,
            reveal: false,
            commit: Some(UndoCommit::Action(r)),
            release_clipboard,
            script: None,
        });
    }

    /// Show a refusal (an invalid rename, a name already taken) in the log.
    #[cfg(feature = "console")]
    fn refuse(&self, why: &str) {
        self.reveal_history();
        self.console.append_output(why);
    }

    /// `mkdir` a free folder name in `dir`, then enter inline rename on it once its
    /// row appears (in the column showing `dir`, if any).
    #[cfg(feature = "console")]
    fn create_folder_in(&self, dir: &Path, sender: &ComponentSender<Self>) {
        let new_path = unique_path(dir, "untitled folder", "");
        let quoted = shell_quote(&new_path.to_string_lossy());
        // Forward: mkdir; inverse: rmdir (safe — fails rather than recursing if the
        // user has since put something in it). Both write the parent, `dir`.
        // mkdir errors (doesn't clobber) if the name exists; rmdir only removes an
        // empty dir. Neither overwrites.
        self.run_reversible(
            Reversible::new(
                format!("mkdir -- {quoted}"),
                Inverse::cmd(format!("rmdir -- {quoted}")),
                vec![dir.to_path_buf()],
                OverwriteCheck::Skip,
                OverwriteCheck::Skip,
            ),
            false,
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

    /// Copy or move `srcs` into `dest` as real `cp -r`/`mv` commands (P8) — the one
    /// path behind paste and drag-and-drop. Unless `confirmed`, landing on existing
    /// items first asks Replace/Cancel (`proceed` is the message that re-runs this
    /// with `confirmed`); Replace trashes the existing items first, so undo can bring
    /// them back. A move-paste (`proceed` is `PasteConfirmed`) clears the held set
    /// once it succeeds; a copy keeps it, so it can be pasted into several places.
    #[cfg(feature = "console")]
    fn transfer(
        &self,
        srcs: &[PathBuf],
        dest: &Path,
        mode: ClipMode,
        confirmed: bool,
        proceed: AppMsg,
        sender: &ComponentSender<Self>,
    ) {
        let release_clipboard =
            mode == ClipMode::Move && matches!(proceed, AppMsg::PasteConfirmed(_));
        if let Some(p) = srcs.iter().find(|p| p.to_str().is_none()) {
            self.refuse(&format!("{}: names that aren't valid UTF-8 aren't supported by actions yet; use the console", p.display()));
            return;
        }
        if self.refuse_in_trash("paste", std::slice::from_ref(&dest.to_path_buf()))
            || (mode == ClipMode::Move && self.refuse_in_trash("move", srcs))
        {
            return;
        }
        let plan = plan_transfer(srcs, dest, mode, &self.inflight.borrow());
        if let Some(clash) = plan.clashes.first() {
            let name = clash.file_name().unwrap_or_default().to_string_lossy();
            self.refuse(&format!("two of these items are named “{name}”; they can't land in one folder"));
            return;
        }
        if !confirmed && !plan.conflicts.is_empty() {
            self.confirm_overwrite(&plan.conflicts, proceed, sender);
            return;
        }
        if let Some(r) = plan.reversible(mode, dest, confirmed) {
            self.inflight
                .borrow_mut()
                .extend(plan.pairs.iter().map(|(_, t)| t.clone()));
            self.run_reversible(r, release_clipboard, sender);
        }
    }

    /// Paste the held set into `dest`.
    #[cfg(feature = "console")]
    fn paste_into(&self, dest: &Path, confirmed: bool, sender: &ComponentSender<Self>) {
        let held = self.clipboard.borrow().clone();
        if held.is_empty() {
            if confirmed {
                self.refuse("paste: the clipboard changed meanwhile; nothing was pasted");
            }
            return;
        }
        let mode = self.clip_mode.get();
        self.transfer(
            &held,
            dest,
            mode,
            confirmed,
            AppMsg::PasteConfirmed(dest.to_path_buf()),
            sender,
        );
    }
}

#[relm4::component(pub)]
impl SimpleComponent for App {
    type Init = crate::launch::OpenTarget;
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
                    add_css_class: "main-header",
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
        target: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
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
                    size,
                } => AppMsg::ColumnSelected {
                    index,
                    file,
                    is_dir,
                    size,
                },
                ColumnOutput::MultiSelected { index, count, paths } => {
                    AppMsg::ColumnMultiSelected { index, count, paths }
                }
                ColumnOutput::Hovered(path) => AppMsg::Hover(path),
                ColumnOutput::Deselected { index } => AppMsg::ColumnDeselected { index },
                ColumnOutput::OpenInTab(dir) => AppMsg::OpenInNewTab(dir),
                #[cfg(feature = "console")]
                ColumnOutput::Renamed { old_path, new_name } => {
                    AppMsg::ColumnRenamed { old_path, new_name }
                }
                #[cfg(feature = "console")]
                ColumnOutput::Dropped { uris, dest, copy } => {
                    AppMsg::ColumnDropped { uris, dest, copy }
                }
                #[cfg(feature = "console")]
                ColumnOutput::ContextTarget { index, paths } => {
                    AppMsg::ColumnContextTarget { index, paths }
                }
                #[cfg(feature = "console")]
                ColumnOutput::ShowProperties(paths) => AppMsg::ShowProperties(paths),
                #[cfg(feature = "console")]
                ColumnOutput::Menu { action, dir } => {
                    use crate::column::MenuAction::*;
                    match action {
                        Copy => AppMsg::ActionCopy,
                        Cut => AppMsg::ActionCut,
                        Rename => AppMsg::ActionRename,
                        Trash => AppMsg::ActionTrash,
                        Compress => AppMsg::ActionCompress,
                        // `dir` here is the clicked archive.
                        Extract => AppMsg::ActionExtract(dir),
                        Restore => AppMsg::ActionRestore,
                        DeletePermanently => AppMsg::ActionDeletePermanently,
                        EmptyTrash => AppMsg::ActionEmptyTrash,
                        // Dir-scoped: act on the right-clicked column's directory…
                        Paste => AppMsg::ActionPaste(Some(dir)),
                        NewFolder => AppMsg::ActionNewFolder(Some(dir)),
                        NewDocument(template) => AppMsg::ActionNewDocument { dir, template },
                        SelectAll => AppMsg::SelectAllIn(dir),
                        // …or on the clicked folder.
                        PasteInto => AppMsg::ActionPaste(Some(dir)),
                        // `dir` here is the clicked folder (not the column's).
                        AddFavourite => AppMsg::AddFavourite(dir),
                        RunScript(script) => AppMsg::ActionRunScript { dir, script },
                        // `dir` here is the folder to show.
                        GoTo => AppMsg::NavigateTo(dir),
                    }
                }
            });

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
            let line_input = sender.input_sender().clone();
            crate::console::Console::new(&powerline.widget, move |cmd| {
                // A typed command isn't auto-undoable (the user drives the shell
                // directly; they can type the inverse themselves).
                let _ = input.send(AppMsg::RunCommand {
                    cmd,
                    reveal: true,
                    commit: None,
                    release_clipboard: false,
                    script: None,
                });
            }, {
                let input = sender.input_sender().clone();
                move |run| {
                    let _ = input.send(AppMsg::StopCommand(run));
                }
            }, move |line| {
                let _ = line_input.send(AppMsg::ConsoleLine(line));
            })
        };

        #[cfg(feature = "console")]
        let results = {
            let select = sender.input_sender().clone();
            let close = sender.input_sender().clone();
            let widen = sender.input_sender().clone();
            crate::results::Results::new(
                move |path, line| {
                    let _ = select.send(AppMsg::ResultSelected { path, line });
                },
                move || {
                    let _ = close.send(AppMsg::CloseResults);
                },
                move || {
                    let _ = widen.send(AppMsg::SearchWiden);
                },
            )
        };

        #[cfg(feature = "treemap")]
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

        let tab_strip = {
            let input = sender.input_sender().clone();
            crate::tabs::TabStrip::new(move |event| {
                use crate::tabs::TabEvent;
                let _ = input.send(match event {
                    TabEvent::Select(i) => AppMsg::SelectTab(i),
                    TabEvent::Close(i) => AppMsg::CloseTab(Some(i)),
                    TabEvent::New => AppMsg::NewTab,
                    TabEvent::Move { from, to } => AppMsg::MoveTab { from, to },
                });
            })
        };
        tab_strip.push("", "");
        tab_strip.set_active(0);

        let mut model = App {
            tabs: crate::tabs::TabList::new(TabState::at(&target.dir)),
            tab_strip,
            columns,
            preview,
            sizing: SelectionSizing::default(),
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
            search_gen: Cell::new(0),
            #[cfg(feature = "console")]
            typing_scope: None,
            #[cfg(feature = "console")]
            results_claim: Cell::new(0),
            #[cfg(feature = "console")]
            running: RefCell::new(std::collections::HashMap::new()),
            #[cfg(feature = "console")]
            next_run: Cell::new(1),
            #[cfg(feature = "console")]
            inflight: RefCell::new(std::collections::HashSet::new()),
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
            clip_provider: RefCell::new(None),
            #[cfg(feature = "console")]
            clip_foreign: RefCell::new(None),
            #[cfg(feature = "console")]
            clip_offers_files: Cell::new(false),
            #[cfg(feature = "console")]
            #[cfg(feature = "console")]
            undo_stack: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            redo_stack: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            buttons: ActionButtons::default(),
            #[cfg(feature = "console")]
            favourites: RefCell::new(crate::favourites::load()),
            #[cfg(feature = "console")]
            volume_monitor: gio::VolumeMonitor::get(),
            #[cfg(feature = "console")]
            devices_debounce: Rc::new(RefCell::new(None)),
            #[cfg(feature = "console")]
            global_handlers: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            favourites_bar: None,
            #[cfg(feature = "console")]
            favourite_buttons: RefCell::new(Vec::new()),
            #[cfg(feature = "console")]
            favourite_add: RefCell::new(None),
            #[cfg(feature = "console")]
            cut_pastes: Cell::new(0),
            #[cfg(feature = "console")]
            favourites_watch: None,
            columns_hadj: None,
            default_col_width: crate::column::default_width(),
            last_hover_col: Cell::new(None),
            last_crumb: RefCell::new(Vec::new()),
            columns_scroller: None,
            preview_column: None,
            search_hits: Rc::new(RefCell::new(crate::column::SearchHits::default())),
            // Hidden files are off by default (the Finder/Nautilus norm); the eye
            // toggle reveals them, and `reveal_hidden_in_path` still switches it on
            // automatically when a navigation target lives under a dot-directory.
            show_hidden: Rc::new(Cell::new(false)),
            show_hidden_toggle: None,
            sort_mode: Rc::new(Cell::new(SortMode::default())),
            clipboard_held: Rc::new(Cell::new(false)),
            #[cfg(feature = "treemap")]
            treemap,
            #[cfg(feature = "treemap")]
            treemap_visible: Cell::new(true),
            #[cfg(feature = "treemap")]
            split: None,
            #[cfg(feature = "treemap")]
            map_toggle: None,
            #[cfg(feature = "treemap")]
            map_expanded_pos: Cell::new(0),
            #[cfg(feature = "treemap")]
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
        // appears as a column just after the selected file's column (or a
        // multi-selection's) and scrolls with it; hidden while a directory is the
        // selection. It opens at one and a half times a column's width and resizes like one.
        let column = preview_column(model.preview.widget(), model.default_col_width);
        widgets.stack_box.append(&column);
        model.preview_column = Some(column);

        // Keep the columns scroller's horizontal adjustment so navigation can
        // explicitly reveal the deepest column on descent (see
        // `reveal_deepest_column`) — rather than the old `notify::upper` hack that
        // snapped to the right edge on *every* width change (including collapse).
        model.columns_hadj = Some(widgets.columns_scroller.hadjustment());

        // Without the console, the powerline sits below the columns.
        #[cfg(not(feature = "console"))]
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
            // everything below it: `< >` step through navigation history, undo/redo
            // through action history, and the view options shape every column. The
            // history buttons start disabled (nothing to step yet).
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

            let sort_button = sort_menu_button(sender.input_sender().clone(), model.sort_mode.get());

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

            // Order: navigation history, undo history, then the view options (sort,
            // show-hidden). File actions live on their keys and in the context menu.
            let sep = || gtk::Separator::new(gtk::Orientation::Vertical);
            action_bar.append(&back);
            action_bar.append(&forward);
            action_bar.append(&sep());
            action_bar.append(&undo);
            action_bar.append(&redo);
            action_bar.append(&sep());
            action_bar.append(&sort_button);
            action_bar.append(&show_hidden);

            widgets.header_bar.pack_start(&action_bar);

            model.show_hidden_toggle = Some(show_hidden);
            model.buttons = ActionButtons {
                back: Some(back),
                forward: Some(forward),
                undo: Some(undo),
                redo: Some(redo),
            };
        }

        // Follow the system clipboard: Paste is enabled while it offers files,
        // and a held set it no longer carries is dropped. Read once now for the
        // clipboard as it stands at startup.
        #[cfg(feature = "console")]
        {
            let input = sender.input_sender().clone();
            let clipboard = model.system_clipboard();
            let id = clipboard.connect_changed(move |_| {
                let _ = input.send(AppMsg::ClipboardChanged);
            });
            model.global_handlers.borrow_mut().push((clipboard.upcast(), id));
            sender.input(AppMsg::ClipboardChanged);
        }

        // Treemap insight view: a third, co-visible pane below the browser in a
        // resizable split (so columns + map are seen *together*). Hidden until
        // toggled.
        #[cfg(feature = "treemap")]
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

            // Bottom pane: the map. It expands to fill the bottom region and can
            // shrink to 0 (min-height 0), so collapsing slides the divider down to the
            // seam (the seam, not vexpanding, keeps its natural height — the split's
            // floor with `shrink_end_child(false)` — so it's never clipped).
            area.set_vexpand(true);
            area.set_size_request(-1, 0);

            // The split's end child is [seam (always) | map (collapsible)].
            let bottom_region = gtk::Box::new(gtk::Orientation::Vertical, 0);
            bottom_region.append(&seam);
            bottom_region.append(&area);
            split.set_end_child(Some(&bottom_region));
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
            split.add_css_class("split");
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
            let input = sender.input_sender().clone();
            let mut ids = crate::devices::watch(&model.volume_monitor, move || {
                let _ = input.send(AppMsg::DevicesChanged);
            });
            let input = sender.input_sender().clone();
            ids.push(crate::devices::watch_unmounts(&model.volume_monitor, move |root| {
                let _ = input.send(AppMsg::LeaveMount(root));
            }));
            let monitor: glib::Object = model.volume_monitor.clone().upcast();
            model
                .global_handlers
                .borrow_mut()
                .extend(ids.into_iter().map(|id| (monitor.clone(), id)));

            // Favourites are shared by every window through their file: follow it,
            // so another window's change (or a hand edit) shows here too.
            let input = sender.input_sender().clone();
            model.favourites_watch = crate::favourites::watch(move || {
                let _ = input.send(AppMsg::ReloadFavourites);
            });
        }

        // The tab strip runs the full width under the title bar, above the rail
        // and the content (inserted after the rail took everything below the header).
        widgets
            .outer
            .insert_child_after(&model.tab_strip.widget, Some(&widgets.header_bar));

        // Keyboard shortcuts for the browser, scoped to the columns area so they
        // never intercept typing in the console input (which lives outside it).
        // Capture phase, so they win over the list's own bindings.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let input = sender.input_sender().clone();
            let focus_host = widgets.columns_scroller.clone();
            keys.connect_key_pressed(move |_, keyval, _, state| {
                // While a text field is focused (the inline rename entry), don't steal
                // keys: arrows/Backspace/Ctrl+Z belong to the editor, not browser nav.
                if focus_host
                    .root()
                    .and_then(|r| r.focus())
                    .is_some_and(|w| w.is::<gtk::Text>())
                {
                    return glib::Propagation::Proceed;
                }
                match browser_shortcut(keyval, state) {
                    Some((msg, stop)) => {
                        let _ = input.send(msg);
                        if stop {
                            glib::Propagation::Stop
                        } else {
                            glib::Propagation::Proceed
                        }
                    }
                    None => glib::Propagation::Proceed,
                }
            });
        }
        widgets.columns_scroller.add_controller(keys);
        model.columns_scroller = Some(widgets.columns_scroller.clone());

        // Window-wide shortcuts: navigation and view keys that no text field uses,
        // so they work wherever focus is.
        let win_keys = gtk::EventControllerKey::new();
        win_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let input = sender.input_sender().clone();
            let show_hidden = model.show_hidden.clone();
            win_keys.connect_key_pressed(move |_, keyval, _, state| {
                match window_shortcut(keyval, state, show_hidden.get()) {
                    Some(msg) => {
                        let _ = input.send(msg);
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                }
            });
        }
        root.add_controller(win_keys);

        // In console mode the input takes focus (blinking caret, ready to type);
        // otherwise focus the first column so keyboard nav works without a click.
        #[cfg(feature = "console")]
        model.console.input.grab_focus();
        #[cfg(not(feature = "console"))]
        model.columns.send(0, ColumnInput::GrabFocus);

        // Expand from `/` down to the starting directory (builds the intermediate
        // columns, selects the trail, refreshes the breadcrumb, and records the
        // first history entry) — and, when the window was opened for an entry in
        // it, select that entry. When the start dir *is* `/` this is a no-op chain.
        match &target.select {
            Some(entry) => model.reveal_entry(entry, None),
            None => model.go_to(&target.dir),
        }

        ComponentParts { model, widgets }
    }

    /// The window is closing: drop this window's handlers on process-wide objects,
    /// which would otherwise outlive it (the process runs on for other windows).
    fn shutdown(&mut self, _widgets: &mut Self::Widgets, _output: relm4::Sender<()>) {
        #[cfg(feature = "console")]
        for (obj, id) in self.global_handlers.borrow_mut().drain(..) {
            obj.disconnect(id);
        }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        #[cfg(not(feature = "console"))]
        let _ = &sender;
        match msg {
            AppMsg::ColumnSelected {
                index,
                file,
                is_dir,
                size,
            } => {
                let Some(path) = file.path() else {
                    return; // not a local path; nothing to navigate to
                };
                self.nav.focused = index;
                // The action bar acts on the selection — here, the selected entry.
                #[cfg(feature = "console")]
                {
                    *self.selection.borrow_mut() = vec![path.clone()];
                }
                // Re-selecting the directory that's *already* the next column (e.g.
                // clicking the current dir's row in its parent to collapse back to
                // it) must not tear that column down and reload it — that throws away
                // a loaded list and churns the horizontal scroll. Keep it, clear its
                // selection, and just collapse anything deeper.
                let already_open = is_dir && self.nav.path.get(index + 1) == Some(&path);
                // Depth to keep — the clicked column plus, if its child stays open,
                // that child.
                self.truncate_to(if already_open { index + 2 } else { index + 1 });

                if already_open {
                    self.columns.send(index + 1, ColumnInput::Deselect);
                } else if is_dir {
                    self.push_column(&path);
                    // A new column appeared to the right — reveal it. (A collapse
                    // doesn't, so the scroll stays put; a file's preview column
                    // reveals itself in `show_file`.)
                    self.reveal_deepest_column();
                }
                self.rebuild_breadcrumb(true);

                // A directory opens as the next column and the map frames it; a file
                // opens the preview column and is highlighted on the map.
                if is_dir {
                    self.hide_preview();
                    #[cfg(feature = "treemap")]
                    self.show_map_pane();
                } else {
                    self.show_file(&path, index, None, Some(size));
                }
            }

            AppMsg::SelectionSize { gen, count, total, note } => {
                if gen == self.sizing.gen.get() {
                    self.show_selection_size(count, total, note);
                }
            }

            AppMsg::ColumnMultiSelected { index, count, paths } => {
                self.nav.focused = index;
                // The action bar acts on the selection — here, the whole set.
                #[cfg(feature = "console")]
                {
                    *self.selection.borrow_mut() = paths.clone();
                }
                // A multi-selection is terminal (P6): collapse everything to the
                // right of the set.
                self.truncate_to(index + 1);
                self.rebuild_breadcrumb(true);

                // The preview column summarises the set; the map highlights it and the
                // seam header names it, collapsed or not (P6, P7).
                self.show_preview_column();
                #[cfg(feature = "treemap")]
                {
                    self.show_map_pane(); // frames the set's dir; clears prior selection
                    self.treemap.set_selection(paths.clone());
                }
                self.summarise_selection(count, paths, &sender);
            }

            AppMsg::Hover(path) => {
                #[cfg(feature = "treemap")]
                self.treemap.set_hover(path.clone());
                // A hovered entry is a row in the column whose directory is its
                // parent. Highlight only that column (and clear the previously-
                // highlighted one) instead of walking every column's rows.
                let target = path
                    .as_deref()
                    .and_then(|p| p.parent())
                    .and_then(|parent| self.column_of(parent));
                let prev = self.last_hover_col.replace(target);
                if prev != target {
                    if let Some(prev) = prev.filter(|&p| p < self.columns.len()) {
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
                self.go_to(&path);
            }

            // Open the current folder in a new window — through the application's
            // `open`, the same path a second launch takes (see launch.rs).
            AppMsg::NewWindow => {
                if let (Some(app), Some(dir)) = (self.window.application(), self.nav.path.last()) {
                    app.open(&[gio::File::for_path(dir)], "");
                }
            }

            AppMsg::NewTab => {
                let index = self.add_tab(&self.nav.deepest_dir());
                self.activate_tab(index);
            }
            AppMsg::OpenInNewTab(dir) => {
                self.add_tab(&dir);
            }
            AppMsg::SelectTab(index) => self.activate_tab(index),
            AppMsg::StepTab(delta) => self.activate_tab(self.tabs.step(delta)),
            AppMsg::MoveTab { from, to } => {
                self.tabs.move_tab(from, to);
                self.tab_strip.move_tab(from, to);
            }
            AppMsg::CloseTab(index) => {
                let index = index.unwrap_or(self.tabs.active());
                if self.tabs.len() <= 1 {
                    // Closed outside this update: closing drops this component.
                    let window = self.window.clone();
                    glib::idle_add_local_once(move || window.close());
                } else if let Some((_, was_active)) = self.tabs.remove(index) {
                    self.tab_strip.remove(index);
                    self.tab_strip.set_active(self.tabs.active());
                    if was_active {
                        self.restore_tab(self.tabs.active());
                    }
                }
            }

            #[cfg(feature = "console")]
            AppMsg::PropertiesOfSelection => {
                let sel = self.selection.borrow().clone();
                if !sel.is_empty() {
                    sender.input(AppMsg::ShowProperties(sel));
                }
            }

            AppMsg::ShowProperties(paths) => {
                let navigate = sender.input_sender().clone();
                #[cfg(feature = "console")]
                let apply: Option<Box<dyn Fn(crate::properties::PermissionChange)>> = {
                    let input = sender.input_sender().clone();
                    Some(Box::new(move |change| {
                        let _ = input.send(AppMsg::ApplyPermissions(change));
                    }))
                };
                #[cfg(not(feature = "console"))]
                let apply = None;
                let hooks = crate::properties::Hooks {
                    navigate: Box::new(move |dir| {
                        let _ = navigate.send(AppMsg::NavigateTo(dir));
                    }),
                    apply,
                };
                crate::properties::present(self.columns.widget(), paths, hooks);
            }

            #[cfg(feature = "console")]
            AppMsg::ApplyPermissions(change) => {
                if let Some(r) = crate::properties::chmod_reversible(&change) {
                    self.run_reversible(r, false, &sender);
                }
            }

            AppMsg::SetShowHidden(show) => {
                if self.show_hidden.replace(show) != show {
                    self.broadcast(ColumnInput::RefreshFilter);
                    // Keep the eye toggle in step when a shortcut flipped it (its
                    // own toggled signal re-sends this message, now a no-op).
                    if let Some(t) = &self.show_hidden_toggle {
                        t.set_active(show);
                    }
                }
            }

            AppMsg::SelectAll => {
                self.columns.send(self.nav.focused, ColumnInput::SelectAll);
            }

            #[cfg(feature = "console")]
            AppMsg::SelectAllIn(dir) => {
                if let Some(col) = self.column_of(&dir) {
                    self.nav.focused = col;
                    self.columns.send(col, ColumnInput::SelectAll);
                }
            }

            AppMsg::FindOpen => self.open_find(&sender),
            #[cfg(feature = "pdf")]
            AppMsg::PreviewPage(delta) => self.preview.emit(PreviewMsg::Page(delta)),

            AppMsg::FindText { text, next } => {
                self.columns
                    .send(self.nav.focused, ColumnInput::Find { text, next });
            }

            #[cfg(feature = "console")]
            AppMsg::FocusLocation => self.console.prefill("cd "),

            AppMsg::NavUp => {
                let here = self
                    .nav
                    .path
                    .get(self.nav.focused)
                    .cloned()
                    .unwrap_or_else(|| self.nav.deepest_dir());
                if let Some(parent) = here.parent().map(Path::to_path_buf) {
                    self.go_to(&parent);
                }
            }

            AppMsg::Reload => self.broadcast(ColumnInput::Reload),

            AppMsg::FocusColumn(i) => {
                if i < self.columns.len() {
                    self.columns.send(i, ColumnInput::GrabFocus);
                }
            }

            #[cfg(feature = "console")]
            AppMsg::ActionRestore => {
                let items = self.selection.borrow().clone();
                if !self.selection_trashed() {
                    return;
                }
                match restore_from_trash(&items) {
                    Ok(r) => self.run_reversible(r, false, &sender),
                    Err(why) => self.refuse(&why),
                }
            }

            #[cfg(feature = "console")]
            AppMsg::ActionEmptyTrash => {
                use adw::prelude::{AdwDialogExt, AlertDialogExt};
                let dialog = adw::AlertDialog::new(Some("Empty the Trash?"), None);
                dialog.set_body("Everything in the Trash is deleted permanently.");
                dialog.add_response("cancel", "Cancel");
                dialog.add_response("empty", "Empty Trash");
                dialog.set_response_appearance("empty", adw::ResponseAppearance::Destructive);
                dialog.set_default_response(Some("cancel"));
                dialog.set_close_response("cancel");
                let input = sender.input_sender().clone();
                dialog.connect_response(None, move |_, resp| {
                    if resp == "empty" {
                        let _ = input.send(AppMsg::EmptyTrashConfirmed);
                    }
                });
                dialog.present(Some(&self.window));
            }

            #[cfg(feature = "console")]
            AppMsg::EmptyTrashConfirmed => {
                sender.input(AppMsg::RunCommand {
                    cmd: "gio trash --empty".into(),
                    reveal: false,
                    commit: None,
                    release_clipboard: false,
                    script: None,
                });
            }

            // Permanent delete skips the trash, so it can't be undone: confirm
            // first, naming what goes. It still runs as a recorded command.
            #[cfg(feature = "console")]
            AppMsg::ActionDeletePermanently => {
                let targets = self.selection.borrow().clone();
                if targets.is_empty() {
                    return;
                }
                use adw::prelude::{AdwDialogExt, AlertDialogExt};
                let title = if targets.len() == 1 {
                    let name = targets[0].file_name().unwrap_or_default().to_string_lossy();
                    format!("Permanently delete “{name}”?")
                } else {
                    format!("Permanently delete {} items?", targets.len())
                };
                let dialog = adw::AlertDialog::new(Some(&title), None);
                dialog.set_body("Deleted items skip the Trash and can't be restored.");
                dialog.add_response("cancel", "Cancel");
                dialog.add_response("delete", "Delete");
                dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
                dialog.set_default_response(Some("cancel"));
                dialog.set_close_response("cancel");
                let input = sender.input_sender().clone();
                dialog.connect_response(None, move |_, resp| {
                    if resp == "delete" {
                        let _ = input.send(AppMsg::DeleteConfirmed(targets.clone()));
                    }
                });
                dialog.present(Some(&self.window));
            }

            #[cfg(feature = "console")]
            AppMsg::DeleteConfirmed(targets) => {
                if targets.iter().any(|p| p.to_str().is_none()) {
                    self.refuse("delete: names that aren't valid UTF-8 aren't supported by actions yet; use the console");
                    return;
                }
                // Trashed items go through gvfs so their `.trashinfo` goes too;
                // anything else inside the Trash is refused; elsewhere `rm` stays on
                // each item's filesystem, so a mount inside a folder is never emptied.
                let (trashed, rest): (Vec<PathBuf>, Vec<PathBuf>) =
                    targets.into_iter().partition(|p| is_trashed_item(p));
                if self.refuse_in_trash("delete", &rest) {
                    return;
                }
                let mut parts = Vec::new();
                if !trashed.is_empty() {
                    parts.push(remove_from_trash_command(&trashed));
                }
                if !rest.is_empty() {
                    parts.push(elevate_for_writes(
                        format!("rm -rf --one-file-system -- {}", quote_paths(&rest)),
                        &parent_dirs(&rest),
                    ));
                }
                let cmd = parts.join(" && ");
                sender.input(AppMsg::RunCommand {
                    cmd,
                    reveal: false,
                    commit: None,
                    release_clipboard: false,
                    script: None,
                });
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
                    self.go_to(&target);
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
                    self.go_to(&target);
                    self.nav_history_lock.set(false);
                }
            }

            // Undo: run the top reversible's inverse. If undoing would now overwrite
            // (an `mv` back onto a path that something else has taken since), refuse
            // and say what is in the way; the entry stays on the stack. There is no
            // Replace here: the user is reversing a mistake, and overwriting at that
            // moment is the last thing they'd expect.
            #[cfg(feature = "console")]
            AppMsg::ActionUndo => {
                let top = self.undo_stack.borrow().last().cloned();
                if let Some(r) = top {
                    match r.undo_check.conflicts().first() {
                        Some(c) => self.refuse(&format!(
                            "can't undo yet: “{}” exists now; move it away first",
                            c.display()
                        )),
                        None => self.undo_top(&sender),
                    }
                }
            }

            // Redo: re-run the top of the redo stack, refusing the same way when its
            // targets have been taken since.
            #[cfg(feature = "console")]
            AppMsg::ActionRedo => {
                let top = self.redo_stack.borrow().last().cloned();
                if let Some(r) = top {
                    match r.redo_check.conflicts().first() {
                        Some(c) => self.refuse(&format!(
                            "can't redo yet: “{}” exists now; move it away first",
                            c.display()
                        )),
                        None => self.redo_top(&sender),
                    }
                }
            }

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
                    // Read-modify-write: another window may have saved since we read.
                    let mut favs = self.favourites.borrow_mut();
                    *favs = crate::favourites::load();
                    if !favs.iter().any(|f| f.path == path) {
                        favs.push(crate::favourites::Favourite { path, icon, label });
                        crate::favourites::save(&favs);
                    }
                }
                self.rebuild_favourites(&sender);
            }

            #[cfg(feature = "console")]
            // Plugging a device in fires a burst of changes while udisks settles;
            // rebuild once it's quiet (a rebuild also closes any open rail menu).
            AppMsg::DevicesChanged => {
                if let Some(id) = self.devices_debounce.borrow_mut().take() {
                    id.remove();
                }
                let input = sender.input_sender().clone();
                let slot = self.devices_debounce.clone();
                let id = glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                    slot.borrow_mut().take();
                    let _ = input.send(AppMsg::RebuildRail);
                });
                *self.devices_debounce.borrow_mut() = Some(id);
            }

            #[cfg(feature = "console")]
            AppMsg::RebuildRail => self.rebuild_favourites(&sender),

            #[cfg(feature = "console")]
            AppMsg::MountVolume(key) => {
                let Some(volume) = crate::devices::find_volume(&self.volume_monitor, &key) else {
                    return;
                };
                let input = sender.input_sender().clone();
                crate::devices::mount(&volume, &self.window, move |res| {
                    let _ = input.send(match res {
                        Ok(root) => AppMsg::NavigateTo(root),
                        Err(e) => AppMsg::DeviceError(format!("mount: {e}")),
                    });
                });
            }

            // Leave the device first: open columns watch their folders, and a watched
            // folder keeps the filesystem busy, so the unmount would fail.
            #[cfg(feature = "console")]
            AppMsg::EjectMount(root) => {
                let Some(mount) = crate::devices::find_mount(&self.volume_monitor, &root) else {
                    return;
                };
                if self.nav.path.iter().any(|d| d.starts_with(&root)) {
                    self.go_to(&glib::home_dir());
                }
                let input = sender.input_sender().clone();
                let window = self.window.clone();
                glib::idle_add_local_once(move || {
                    crate::devices::eject(&mount, &window, move |res| {
                        if let Err(e) = res {
                            let _ = input.send(AppMsg::DeviceError(format!("eject: {e}")));
                        }
                    });
                });
            }

            #[cfg(feature = "console")]
            AppMsg::LeaveMount(root) => {
                if self.nav.path.iter().any(|d| d.starts_with(&root)) {
                    self.go_to(&glib::home_dir());
                }
            }

            #[cfg(feature = "console")]
            AppMsg::DeviceError(why) => self.refuse(&why),

            #[cfg(feature = "console")]
            AppMsg::RemoveFavourite(path) => {
                {
                    let mut favs = self.favourites.borrow_mut();
                    *favs = crate::favourites::load();
                    favs.retain(|f| f.path != path);
                    crate::favourites::save(&favs);
                }
                self.rebuild_favourites(&sender);
            }

            #[cfg(feature = "console")]
            AppMsg::ReloadFavourites => {
                let fresh = crate::favourites::load();
                if *self.favourites.borrow() != fresh {
                    tracing::debug!(count = fresh.len(), "favourites changed on disk; rebuilding the rail");
                    *self.favourites.borrow_mut() = fresh;
                    self.rebuild_favourites(&sender);
                }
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
            AppMsg::ActionTrash if self.selection_trashed() => {
                sender.input(AppMsg::ActionDeletePermanently);
            }
            #[cfg(feature = "console")]
            AppMsg::ActionTrash => {
                let targets = self.selection.borrow().clone();
                if self.refuse_in_trash("trash", &targets) {
                    return;
                }
                if targets.iter().any(|p| p.to_str().is_none()) {
                    self.refuse("trash: names that aren't valid UTF-8 aren't supported by actions yet; use the console");
                } else if !targets.is_empty() {
                    // Forward: trash (removes the entries from their parent dirs).
                    // Inverse: restore exactly the trash entries this run made (see
                    // `Inverse::resolve`). Both touch the parents → elevate on those.
                    // Trashing routes name-collisions to numbered entries; restore
                    // won't overwrite an occupied original. Neither direction clobbers.
                    self.run_reversible(
                        Reversible::new(
                            format!("gio trash -- {}", quote_paths(&targets)),
                            Inverse::restore(targets.clone()),
                            parent_dirs(&targets),
                            OverwriteCheck::Skip,
                            OverwriteCheck::Skip,
                        ),
                        false,
                        &sender,
                    );
                }
            }

            // Mark the selection for a copy/move (the "mark" half of mark-then-
            // paste). The actual filesystem change happens on paste.
            #[cfg(feature = "console")]
            AppMsg::ActionCopy | AppMsg::ActionCut => {
                let sel = self.selection.borrow().clone();
                if matches!(msg, AppMsg::ActionCut) && self.refuse_in_trash("cut", &sel) {
                    return;
                }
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
            AppMsg::ColumnContextTarget { index, paths } => {
                self.nav.focused = index;
                *self.selection.borrow_mut() = paths;
                self.update_action_bar();
            }

            // Begin an inline rename: the focused column flips the selected row to
            // an entry; it emits ColumnRenamed on commit.
            #[cfg(feature = "console")]
            AppMsg::ActionRename => {
                let sel = self.selection.borrow().clone();
                if self.refuse_in_trash("rename", &sel) {
                    return;
                }
                if sel.len() == 1 {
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
                if self.refuse_in_trash("new folder", std::slice::from_ref(&dir)) {
                    return;
                }
                self.create_folder_in(&dir, &sender);
            }

            // Copy a template into the folder under the template's own name (made
            // unique), then rename it inline — Files' New Document. Undo trashes the
            // copy; redo re-copies, guarded against something now at that path.
            #[cfg(feature = "console")]
            AppMsg::ActionNewDocument { dir, template } => {
                if self.refuse_in_trash("new document", std::slice::from_ref(&dir)) {
                    return;
                }
                if template.to_str().is_none() || dir.to_str().is_none() {
                    self.refuse("new document: names that aren't valid UTF-8 aren't supported by actions yet; use the console");
                    return;
                }
                let Some(stem) = template.file_stem().and_then(|s| s.to_str()) else {
                    return;
                };
                let ext = template
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{e}"))
                    .unwrap_or_default();
                let new_path = unique_path(&dir, stem, &ext);
                let quoted = shell_quote(&new_path.to_string_lossy());
                self.run_reversible(
                    Reversible::new(
                        format!("cp -- {} {quoted}", shell_quote(&template.to_string_lossy())),
                        Inverse::cmd(format!("gio trash -- {quoted}")),
                        vec![dir.clone()],
                        OverwriteCheck::Targets(vec![new_path.clone()]),
                        OverwriteCheck::Skip,
                    ),
                    false,
                    &sender,
                );
                if let Some(col) = self.column_of(&dir) {
                    self.columns.send(col, ColumnInput::RenamePath(new_path));
                }
            }

            // Zip the selection into an archive in its own directory, then enter
            // rename on the new archive. The items must share a parent (one
            // column's selection always does); zip runs there (via a subshell `cd`,
            // which `RunCommand` won't intercept as a navigation the way a leading
            // `cd` would) with basenames.
            #[cfg(feature = "console")]
            AppMsg::ActionCompress => {
                let sel = self.selection.borrow().clone();
                let Some(parent) = sel.first().and_then(|p| p.parent()).map(Path::to_path_buf)
                else {
                    return;
                };
                if sel.iter().any(|p| p.to_str().is_none()) {
                    self.refuse("compress: names that aren't valid UTF-8 aren't supported by actions yet; use the console");
                    return;
                }
                if sel.iter().any(|p| p.parent() != Some(parent.as_path())) {
                    self.refuse("compress: the items must be in one folder");
                    return;
                }
                let items: Vec<String> = sel
                    .iter()
                    .filter_map(|p| p.file_name())
                    .map(|n| shell_quote(&n.to_string_lossy()))
                    .collect();
                let archive_path = unique_path(&parent, "archive", ".zip");
                let name = archive_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                // `bsdtar` (libarchive) is a reliable, always-present external
                // compressor on Arch; `-a` infers the zip format from the .zip
                // suffix and it recurses directories. Inverse: trash the archive we
                // just created. Both write `parent`. Redo recreates the archive —
                // guard the (chosen-unique) path in case something now occupies it.
                self.run_reversible(
                    Reversible::new(
                        format!(
                            "(cd -- {} && bsdtar -a -c -f {} -- {})",
                            shell_quote(&parent.to_string_lossy()),
                            shell_quote(&name),
                            items.join(" ")
                        ),
                        Inverse::cmd(format!(
                            "gio trash -- {}",
                            shell_quote(&archive_path.to_string_lossy())
                        )),
                        vec![parent.clone()],
                        OverwriteCheck::Targets(vec![archive_path.clone()]),
                        OverwriteCheck::Skip,
                    ),
                    false,
                    &sender,
                );
                if let Some(col) = self.column_of(&parent) {
                    self.columns.send(col, ColumnInput::RenamePath(archive_path));
                }
            }

            // Run a context-menu script on the selection, as a logged command.
            #[cfg(feature = "console")]
            AppMsg::ActionRunScript { dir, script } => {
                let selection = self.selection.borrow().clone();
                match script_invocation(&script, &dir, &selection) {
                    Ok((cmd, run)) => sender.input(AppMsg::RunCommand {
                        cmd,
                        reveal: false,
                        commit: None,
                        release_clipboard: false,
                        script: Some(run),
                    }),
                    Err(why) => self.refuse(why),
                }
            }

            // Extract an archive into a new folder beside it, named after it ("x.tar.gz"
            // → "x/", or "x 2/" if taken), with bsdtar (libarchive: zip, tar.*, 7z, rar,
            // iso, cpio …). Undo trashes the folder; then drop into rename on it.
            #[cfg(feature = "console")]
            AppMsg::ActionExtract(archive) => {
                let (Some(parent), Some(name)) = (archive.parent(), archive.file_name()) else {
                    return;
                };
                let Some(stem) = archive_stem(&name.to_string_lossy()).map(str::to_string) else {
                    return;
                };
                if archive.to_str().is_none() {
                    self.refuse("extract: names that aren't valid UTF-8 aren't supported by actions yet; use the console");
                    return;
                }
                let parent = parent.to_path_buf();
                let dest = unique_path(&parent, &stem, "");
                self.run_reversible(
                    Reversible::new(
                        extract_command(&archive, &dest),
                        Inverse::cmd(format!(
                            "gio trash -- {}",
                            shell_quote(&dest.to_string_lossy())
                        )),
                        vec![parent.clone()],
                        OverwriteCheck::Targets(vec![dest.clone()]),
                        OverwriteCheck::Skip,
                    ),
                    false,
                    &sender,
                );
                if let Some(col) = self.column_of(&parent) {
                    self.columns.send(col, ColumnInput::RenamePath(dest));
                }
            }

            // A rename was committed → run a real `mv` (same directory, new name).
            // The name must be a plain file name, and an existing entry is never
            // replaced by a rename (as in Files): the user picks another name.
            #[cfg(feature = "console")]
            AppMsg::ColumnRenamed { old_path, new_name } => {
                if self.refuse_in_trash("rename", std::slice::from_ref(&old_path)) {
                    return;
                }
                let Some(parent) = old_path.parent().map(Path::to_path_buf) else {
                    return;
                };
                if let Some(why) = invalid_name(&new_name) {
                    self.refuse(&format!("rename: {why}"));
                    return;
                }
                let dest = parent.join(&new_name);
                if dest == old_path {
                    return;
                }
                if old_path.to_str().is_none() {
                    self.refuse("rename: names that aren't valid UTF-8 aren't supported by actions yet; use the console");
                    return;
                }
                if let Ok(existing) = std::fs::symlink_metadata(&dest) {
                    // On a case-insensitive filesystem, "Foo.txt" for "foo.txt" finds
                    // the file itself: same inode, so it's a case-only rename.
                    use std::os::unix::fs::MetadataExt;
                    let same = std::fs::symlink_metadata(&old_path)
                        .is_ok_and(|m| m.dev() == existing.dev() && m.ino() == existing.ino());
                    if !same {
                        self.refuse(&format!("rename: “{new_name}” already exists here"));
                        return;
                    }
                }
                let old_q = shell_quote(&old_path.to_string_lossy());
                let new_q = shell_quote(&dest.to_string_lossy());
                // Renaming rewrites an entry in the parent dir; the inverse renames
                // back. Both write the parent → elevate on it. `-T` so a directory
                // that appears at the target is never moved *into*. Redo writes the
                // new name, undo the old — each re-checks for a clobber.
                self.run_reversible(
                    Reversible::new(
                        format!("mv -T -- {old_q} {new_q}"),
                        Inverse::cmd(format!("mv -T -- {new_q} {old_q}")),
                        vec![parent.clone()],
                        OverwriteCheck::Targets(vec![dest.clone()]),
                        OverwriteCheck::Targets(vec![old_path.clone()]),
                    ),
                    false,
                    &sender,
                );
                // Keep the file selected across the rename. The `mv` removes the old
                // name and adds the new one (async, via the monitor); without this the
                // selection would drop and the row could scroll off. Point the
                // containing column's `desired` at the new name so the monitor-driven
                // re-apply re-selects and scrolls to it. Also retarget the action
                // selection so the bar keeps acting on the renamed file.
                if let Some(i) = self.column_of(&parent) {
                    self.columns.send(i, ColumnInput::SelectChild(dest.clone()));
                }
                *self.selection.borrow_mut() = vec![dest];
            }

            // A drag-and-drop → copy or move the dropped files into the destination
            // directory (`transfer` skips no-op moves into the same dir). Only local
            // files: a remote or virtual URI refuses the whole drop.
            #[cfg(feature = "console")]
            AppMsg::ColumnDropped { uris, dest, copy } => {
                match crate::clipboard::local_paths(&uris) {
                    Ok(srcs) => {
                        let mode = if copy { ClipMode::Copy } else { ClipMode::Move };
                        let proceed = AppMsg::DropConfirmed {
                            srcs: srcs.clone(),
                            dest: dest.clone(),
                            copy,
                        };
                        self.transfer(&srcs, &dest, mode, false, proceed, &sender);
                    }
                    Err(why) => self.refuse(&format!("drop: {why}")),
                }
            }

            // Cancel a held set (Escape): clear it, the cut dimming and our claim on
            // the system clipboard (a set read from another app leaves its clipboard be).
            #[cfg(feature = "console")]
            AppMsg::ClipboardCancel => {
                if !self.clipboard.borrow().is_empty() {
                    self.clear_clipboard(false);
                }
            }

            #[cfg(feature = "console")]
            AppMsg::ClipboardChanged => self.clipboard_changed(&sender),

            // Another app's clipboard was read for a paste: hold what it named (so
            // the overwrite dialog, undo and the release-on-move rule work as for
            // our own set) and paste it. A Copy/Cut made while reading wins.
            #[cfg(feature = "console")]
            AppMsg::ClipboardRead { dest, files } => {
                if self.clipboard.borrow().is_empty() {
                    let read = files.and_then(|(mode, uris)| {
                        crate::clipboard::local_paths(&uris).map(|paths| (mode, uris, paths))
                    });
                    match read {
                        Ok((_, _, paths)) if paths.is_empty() => {
                            self.refuse("paste: the clipboard holds no files")
                        }
                        Ok((mode, uris, paths)) => {
                            self.mirror_clipboard(paths, mode, uris);
                            self.paste_into(&dest, false, &sender);
                        }
                        Err(why) => self.refuse(&format!("paste: {why}")),
                    }
                }
            }

            #[cfg(feature = "console")]
            AppMsg::ClipboardMirrorStale(uris) => {
                let stale = self
                    .clip_foreign
                    .borrow()
                    .as_ref()
                    .is_some_and(|(_, read)| *read == uris);
                if stale {
                    self.drop_held();
                }
            }

            // A column's empty space was clicked: drop everything to its right and
            // clear the action target (the column itself stays, with no selection).
            AppMsg::ColumnDeselected { index } => {
                #[cfg(feature = "console")]
                self.selection.borrow_mut().clear();
                self.collapse_to(index + 1);
            }

            // Drop the held set into a directory (the given one, or the current/
            // deepest), as a real `cp -r`/`mv` (P8). With nothing held, files another
            // app put on the system clipboard are read and pasted instead. A move
            // empties the clipboard *on success* (deferred to CommandDone, so a failed
            // move keeps the held set); a copy keeps it, so the set can be pasted into
            // several places.
            #[cfg(feature = "console")]
            AppMsg::ActionPaste(target) => {
                let dest = target.or_else(|| self.nav.deepest());
                if let Some(dest) = dest {
                    if self.clipboard.borrow().is_empty() && self.clip_offers_files.get() {
                        self.paste_from_system(dest, &sender);
                    } else {
                        self.paste_into(&dest, false, &sender);
                    }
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
                let mode = if copy { ClipMode::Copy } else { ClipMode::Move };
                let proceed = AppMsg::DropConfirmed {
                    srcs: srcs.clone(),
                    dest: dest.clone(),
                    copy,
                };
                self.transfer(&srcs, &dest, mode, true, proceed, &sender);
            }

            #[cfg(feature = "console")]
            AppMsg::RunCommand {
                cmd,
                reveal,
                commit,
                release_clipboard,
                script,
            } => {
                // Only typed commands feed autosuggestion (not action-issued
                // gio trash / cp / mv …).
                if reveal {
                    self.console.record_history(&cmd);
                }
                // A file action from the app (rename, trash, new folder, a drop,
                // undo …) ends a pending cut once it succeeds (see `CommandDone`).
                // The paste of the cut releases it itself; typed commands and
                // scripts leave it.
                let ends_cut = !reveal && !release_clipboard && script.is_none();
                // A cwd that vanished underneath us (deleted from outside) would make
                // the spawn fail; collapse to what still exists first.
                if self.nav.deepest().is_some_and(|d| !d.is_dir()) {
                    self.prune_missing();
                }
                let is_script = script.is_some();
                let (cwd, script_env) = match script {
                    Some(ScriptRun { cwd, env }) => (cwd, env),
                    None => (
                        self.nav.deepest().unwrap_or_else(|| self.nav.root().to_path_buf()),
                        Vec::new(),
                    ),
                };

                // `cd` is app-owned: intercept it and navigate the browser
                // instead of spawning a shell (the columns *are* the cwd).
                if let Some(target) = parse_cd(&cmd, &cwd) {
                    self.console.append_command(&cmd, None, false);
                    if target.is_dir() {
                        self.go_to(&target);
                    } else {
                        self.refuse(&format!("cd: no such directory: {}", target.display()));
                    }
                    return;
                }

                // `s <words>` is app-owned too: the indexed search below this
                // folder, with its result count logged here. Submitting the line
                // that's been searching live adopts that search (no re-run).
                if let Some(words) = crate::search::parse_verb(&cmd) {
                    let run_id = self.next_run.get();
                    self.next_run.set(run_id + 1);
                    self.console.append_command(&cmd, Some(run_id), true);
                    let scope = self.typing_scope.take().unwrap_or_else(|| cwd.clone());
                    let Some(query) =
                        crate::search::Query::new(words, scope, self.show_hidden.get())
                    else {
                        return;
                    };
                    let live = self
                        .search
                        .as_mut()
                        .filter(|s| s.from_typing && s.query.same_as(&query));
                    // The adopted search's summary if it has already finished.
                    let adopted = live.map(|search| {
                        search.from_typing = false;
                        if search.pending > 0 {
                            search.run = Some(run_id);
                            None
                        } else {
                            Some(search.summary())
                        }
                    });
                    match adopted {
                        Some(done) => {
                            self.command_started();
                            if let Some(summary) = done {
                                self.finish_run(run_id, &summary);
                            }
                        }
                        None => self.start_search(query, false, Some(run_id), &sender),
                    }
                    return;
                }

                // Env mutations fold into the directory's context (each command is
                // its own `sh -c`, so they wouldn't otherwise persist). Values are
                // expanded against the effective env, so `export PATH=$PATH:/x`
                // works. Recorded in the transcript (it's a state change), not run.
                if self.contexts.fold(&cwd, &cmd) {
                    self.console.append_command(&cmd, None, false);
                    return;
                }

                let run_id = self.next_run.get();
                self.next_run.set(run_id + 1);
                if release_clipboard {
                    self.cut_pastes.set(self.cut_pastes.get() + 1);
                }
                // An elevated command's processes run as root, out of our reach, so it
                // gets no stop button.
                let stoppable = !cmd.starts_with("pkexec ");
                self.console.append_command(&cmd, Some(run_id), stoppable);

                // A recognised search (grep/rg/find/fd/glob) routes its output to
                // the results pane, not the transcript. Neither pane opens eagerly:
                // the log opens only when output appears (CommandOutput), and the
                // results pane only once the search finishes (SearchDone).
                let search_cmd = search_command(&cmd);
                let is_search = search_cmd.is_some();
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
                own_process_group(&launcher);
                for (key, value) in &script_env {
                    launcher.setenv(key, value, true);
                }

                // Build the argv. With mise, run via `mise exec` so the command
                // gets *this directory's* declared env (like a real terminal here);
                // our session overrides go on top via `env` so they still win.
                // Without mise, apply overrides to the launcher and run sh directly.
                // A script runs as Files runs it, in the app's own environment: a
                // folder's toolchain or untrusted `mise.toml` mustn't change or
                // break it.
                let overrides = if is_script { Vec::new() } else { self.contexts.overrides_for(&cwd) };
                let mut argv: Vec<std::ffi::OsString> = Vec::new();
                if self.mise_env && !is_script {
                    argv.extend(["mise".into(), "exec".into(), "--".into()]);
                    if !overrides.is_empty() {
                        argv.push("env".into());
                        // GNU `env` stops reading options at the first NAME=VALUE,
                        // so every `-u NAME` must come before the assignments.
                        for (key, value) in &overrides {
                            if value.is_none() {
                                argv.push("-u".into());
                                argv.push((*key).into());
                            }
                        }
                        for (key, value) in &overrides {
                            if let Some(v) = value {
                                argv.push(format!("{key}={v}").into());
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
                self.command_started();
                let proc = match launcher.spawn(&argv) {
                    Ok(proc) => proc,
                    Err(e) => {
                        // A spawn failure is output worth seeing; reporting it as a
                        // failed run also puts a popped undo/redo entry back.
                        sender.input(AppMsg::CommandOutput {
                            run: run_id,
                            output: format!("error: {e}"),
                        });
                        sender.input(AppMsg::CommandDone {
                            run: run_id,
                            cwd,
                            success: false,
                            commit,
                            release_clipboard,
                            ends_cut,
                        });
                        return;
                    }
                };
                self.running.borrow_mut().insert(run_id, proc.clone());
                if let Some(UndoCommit::Action(r) | UndoCommit::Redo(r)) = &commit {
                    if !r.progress.is_empty() {
                        watch_progress(run_id, r.progress.clone(), proc.clone(), sender.input_sender().clone());
                    }
                }
                let input = sender.input_sender().clone();
                if is_search {
                    // Read stdout (→ results) and stderr (→ transcript) at the same
                    // time: reading one to the end first would deadlock once the
                    // other fills its pipe (`find /` writes a lot of "Permission
                    // denied"). Searches show on completion, not streamed.
                    let base = cwd.clone();
                    glib::spawn_future_local(async move {
                        let stderr_read = glib::spawn_future_local(read_stream_capped(
                            proc.stderr_pipe(),
                            MAX_SEARCH_BYTES,
                        ));
                        let (mut stdout, truncated) =
                            read_stream_capped(proc.stdout_pipe(), MAX_SEARCH_BYTES).await;
                        let (stderr, _) = stderr_read.await.unwrap_or_default();
                        // A capped read can stop mid-line; drop the partial tail so
                        // the parser never sees a half-formed final hit.
                        if truncated {
                            if let Some(nl) = stdout.rfind('\n') {
                                stdout.truncate(nl + 1);
                            }
                        }
                        let _ = proc.wait_future().await;
                        let _ = input.send(AppMsg::SearchDone {
                            run: run_id,
                            query: cmd,
                            base,
                            stdout,
                            stderr,
                            truncated,
                        });
                    });
                } else {
                    // Non-search: stream stdout (stderr merged in) live to the
                    // transcript. `STDOUT_PIPE` is always requested, so the pipe exists.
                    let stdout = proc.stdout_pipe();
                    glib::spawn_future_local(async move {
                        let mut carry = Utf8Carry::default();
                        while let Some(stdout) = &stdout {
                            match stdout.read_bytes_future(16 * 1024, glib::Priority::DEFAULT).await {
                                Ok(bytes) if !bytes.is_empty() => {
                                    let output = carry.push(&bytes);
                                    if !output.is_empty() {
                                        let _ = input.send(AppMsg::CommandOutput { run: run_id, output });
                                    }
                                }
                                _ => break, // EOF or read error
                            }
                        }
                        let output = carry.finish();
                        if !output.is_empty() {
                            let _ = input.send(AppMsg::CommandOutput { run: run_id, output });
                        }
                        // stdout EOF ≠ process exit; await the status for success.
                        let success = proc.wait_check_future().await.is_ok();
                        // Carry the undo/redo commit with the result — applied (gated
                        // on success) per-command, so a failed / polkit-cancelled
                        // action changes no stack and rapid actions can't mis-associate.
                        let _ = input.send(AppMsg::CommandDone {
                            run: run_id,
                            cwd,
                            success,
                            commit,
                            release_clipboard,
                            ends_cut,
                        });
                    });
                }
            }

            #[cfg(feature = "console")]
            AppMsg::StopCommand(run) => {
                if let Some(proc) = self.running.borrow().get(&run) {
                    stop_process_group(proc);
                }
                if self.search.as_ref().is_some_and(|s| s.run == Some(run)) {
                    self.stop_search();
                }
            }

            #[cfg(feature = "console")]
            AppMsg::Progress { run, done, total } => {
                if self.running.borrow().contains_key(&run)
                    && self.console.set_progress(run, done, total)
                {
                    // The bar just appeared: show the log once (the user may close
                    // it again; later ticks don't reopen it).
                    self.reveal_history();
                }
            }

            #[cfg(feature = "console")]
            AppMsg::CommandOutput { run, output } => {
                // Output worth seeing (often an error from an action) reveals the
                // history if it was closed — idempotent if already open.
                if !output.trim().is_empty() {
                    self.reveal_history();
                }
                self.console.stream_output(run, &output);
            }

            #[cfg(feature = "console")]
            AppMsg::CommandDone {
                run,
                cwd,
                success,
                commit,
                release_clipboard,
                ends_cut,
            } => {
                self.running.borrow_mut().remove(&run);
                self.command_finished();
                self.console.finish_output(run);
                // A command may have committed, switched branch or installed a tool.
                self.powerline.refresh();
                // The map's cached sizes for what the command wrote are stale: an
                // action's write dirs, or (a typed command) the directory it ran in.
                #[cfg(feature = "treemap")]
                {
                    let dirs = match &commit {
                        Some(UndoCommit::Action(r) | UndoCommit::Undo(r) | UndoCommit::Redo(r)) => {
                            r.write_dirs.clone()
                        }
                        None => vec![cwd.clone()],
                    };
                    if self.treemap.invalidate(&dirs) {
                        self.refresh_treemap();
                    }
                }
                // If a command removed a directory we were inside (trash, `rm`, a
                // move), drop the now-dangling columns and cwd (items the monitor
                // can't fix on its own — `nav.path` has no monitor). Runs for typed
                // commands too (they carry no `commit`), so `rm somedir` reconciles,
                // and after a failure too (a vanished cwd is why a spawn fails).
                self.prune_missing();
                self.prune_selection_set(&sender);
                // A move-paste releases its held set only once the move succeeded.
                // Another file action that succeeded ends a pending cut, unless a
                // paste of it is still moving (a failed move keeps the set).
                if release_clipboard {
                    self.cut_pastes.set(self.cut_pastes.get().saturating_sub(1));
                }
                if release_clipboard && success {
                    self.clear_clipboard(true);
                } else if ends_cut && success && self.cut_pastes.get() == 0 {
                    self.cancel_cut();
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
                    if let UndoCommit::Action(r) | UndoCommit::Redo(r) = &commit {
                        if let OverwriteCheck::Targets(targets) = &r.redo_check {
                            let mut inflight = self.inflight.borrow_mut();
                            for t in targets {
                                inflight.remove(t);
                            }
                        }
                    }
                    match commit {
                        UndoCommit::Action(r) => {
                            if success {
                                self.undo_stack.borrow_mut().push(r);
                                self.redo_stack.borrow_mut().clear();
                            } else if !r.inverse.restore.is_empty() {
                                // A Replace whose transfer failed after the trash step:
                                // keep a way back for the replaced items.
                                self.refuse(
                                    "the items being replaced are in the Trash; Undo restores them once their names are free",
                                );
                                self.undo_stack.borrow_mut().push(Reversible::new(
                                    format!("gio trash -f -- {}", quote_paths(&r.inverse.restore)),
                                    Inverse {
                                        cmd: None,
                                        ..r.inverse
                                    },
                                    r.write_dirs,
                                    OverwriteCheck::Skip,
                                    OverwriteCheck::Targets(Vec::new()),
                                ));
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

            // Search finished — stdout becomes the results list (hits are shown even
            // if some paths errored); stderr (errors, e.g. unreadable directories)
            // goes to the transcript. A search that printed only errors leaves the
            // results pane as it was.
            #[cfg(feature = "console")]
            AppMsg::SearchDone {
                run,
                query,
                base,
                stdout,
                stderr,
                truncated,
            } => {
                self.running.borrow_mut().remove(&run);
                self.command_finished();
                let errors = stderr.trim();
                if !errors.is_empty() {
                    self.console.stream_output(run, errors);
                    self.console.stream_output(run, "\n");
                }
                if errors.is_empty() || !stdout.trim().is_empty() {
                    // Show the list (even if empty) and record a one-line summary in
                    // the log (a result, not output), so the command + its outcome
                    // build history without opening it. A search started since owns
                    // the pane; this one only logs its count.
                    let (rows, total) = crate::results::parse(&stdout, &base);
                    let n = rows.len();
                    if run >= self.results_claim.get() {
                        self.results_claim.set(run);
                        // This list replaces an indexed search's.
                        self.cancel_search();
                        // Route the hits into the browser (directory badges +
                        // matched-file highlight) before handing rows to the list.
                        self.build_search_index(&rows);
                        self.results.set_rows(&query, &base, rows, total, truncated);
                        self.open_results();
                        self.refresh_search_marks();
                    }
                    let summary = if truncated {
                        format!("{n}+ results (output truncated)")
                    } else {
                        format!("{total} result{}", crate::results::plural(total))
                    };
                    self.console.stream_output(run, &summary);
                }
                if !errors.is_empty() {
                    self.reveal_history();
                }
                self.console.finish_output(run);
            }

            // A results row was activated → steer the browser to that path (and, for
            // a grep hit, scroll the preview to the matched line).
            #[cfg(feature = "console")]
            AppMsg::ResultSelected { path, line } => self.reveal_entry(&path, line),

            #[cfg(feature = "console")]
            AppMsg::CloseResults => {
                self.cancel_search();
                self.close_results();
                // Closing the pane ends a search being typed too.
                self.typing_scope = None;
                if crate::search::parse_verb(&self.console.line()).is_some() {
                    self.console.clear_line();
                }
            }

            #[cfg(feature = "console")]
            AppMsg::FocusSearch => self.console.prefill("s "),

            // A line typed as `s <words>` searches live, below the folder you were in
            // when it became one – following a result moves you, not the search.
            #[cfg(feature = "console")]
            AppMsg::ConsoleLine(line) => {
                let scope = self
                    .typing_scope
                    .clone()
                    .or_else(|| self.nav.deepest())
                    .unwrap_or_else(|| self.nav.root().to_path_buf());
                let query = crate::search::parse_verb(&line).and_then(|words| {
                    crate::search::Query::new(words, scope.clone(), self.show_hidden.get())
                });
                match query {
                    Some(query) => {
                        self.typing_scope = Some(scope);
                        // Already showing (typed, or submitted and recalled with ↑).
                        let same = self
                            .search
                            .as_ref()
                            .is_some_and(|s| !s.stopped && s.query.same_as(&query));
                        if !same {
                            self.start_search(query, true, None, &sender);
                        }
                    }
                    None => {
                        // No longer a search: end the typed one and close what it
                        // showed (not a submitted or console search).
                        self.typing_scope = None;
                        if self.search.as_ref().is_some_and(|s| s.from_typing) {
                            self.cancel_search();
                            self.close_results();
                        }
                    }
                }
            }

            #[cfg(feature = "console")]
            AppMsg::SearchWiden => {
                if let Some(search) = self.search.as_mut() {
                    let home = glib::home_dir();
                    let query = search.query.with_scope(home.clone());
                    let from_typing = search.from_typing;
                    if from_typing {
                        self.typing_scope = Some(home);
                    }
                    // A `search` verb still running carries on over Home: its
                    // transcript entry moves to the widened search (and its
                    // spinner count with it, as `start_search` takes one again).
                    let run = search.run.take();
                    if run.is_some() {
                        self.command_finished();
                    }
                    self.start_search(query, from_typing, run, &sender);
                }
            }

            #[cfg(feature = "console")]
            AppMsg::SearchPart { gen, source, rows, ok } => {
                let Some(search) = self.search.as_mut().filter(|s| s.gen == gen && s.pending > 0)
                else {
                    return; // superseded or stopped
                };
                search.pending -= 1;
                if source.is_index() && !ok {
                    search.index_failed = true;
                }
                // Ranked content hits come bare; ask for the first ones' snippets.
                if source == crate::search::Source::IndexContents && ok {
                    if let Some(job) = crate::search::snippets_job(&search.query, &rows) {
                        search.pending += 1;
                        if let Some(proc) = spawn_search_job(gen, job, &search.query, &sender) {
                            search.procs.push(proc);
                        }
                    }
                }
                let added = search.merged.add(source, rows);
                for splice in added.splices {
                    self.results.splice(splice.pos, splice.remove, splice.add);
                }
                // Listed files of equal size: compare them off the main thread.
                for (a, b) in added.compare {
                    let input = sender.input_sender().clone();
                    let cancel = search.cancel.clone();
                    glib::spawn_future_local(async move {
                        let (pa, pb) = (a.clone(), b.clone());
                        let same = gio::spawn_blocking(move || {
                            crate::search::files_identical(&pa, &pb, &cancel)
                        })
                        .await
                        .unwrap_or(false);
                        if same {
                            let _ = input.send(AppMsg::SearchSame { gen, a, b });
                        }
                    });
                }
                self.results.set_title(&search.title());
                let finished = (search.pending == 0).then(|| {
                    search.procs.clear();
                    (search.run.take(), search.summary())
                });
                let all: Vec<crate::results::ResultRow> = search.merged.rows().cloned().collect();
                self.build_search_index(&all);
                self.refresh_search_marks();
                if let Some((Some(run), summary)) = finished {
                    self.finish_run(run, &summary);
                }
            }

            #[cfg(feature = "console")]
            AppMsg::SearchSame { gen, a, b } => {
                let Some(search) = self.search.as_mut().filter(|s| s.gen == gen) else {
                    return; // superseded
                };
                for splice in search.merged.merge_copy(&a, &b) {
                    self.results.splice(splice.pos, splice.remove, splice.add);
                }
                self.results.set_title(&search.title());
            }

            // Flip the map's expanded/collapsed state from the seam-bar toggle.
            #[cfg(feature = "treemap")]
            AppMsg::ToggleMap => {
                sender.input(AppMsg::ToggleTreemap(!self.treemap_visible.get()));
            }

            #[cfg(feature = "treemap")]
            AppMsg::ToggleTreemap(show) => {
                self.treemap_visible.set(show);
                // The seam bar (toggle + dir name/size) stays; only the area below it
                // collapses, so the toggle is always reachable.
                if let Some(b) = &self.map_toggle {
                    b.set_icon_name(if show { "pan-down-symbolic" } else { "pan-end-symbolic" });
                    b.set_tooltip_text(Some(if show { "Collapse the map" } else { "Expand the map" }));
                }
                // Slide the divider (the map stays in the tree, shrinking to 0 — so it
                // squeezes smoothly rather than vanishing).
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

            #[cfg(feature = "treemap")]
            AppMsg::TreemapActivate(path, is_dir) => {
                if self.nav.deepest().as_deref() == Some(path.as_path()) {
                    // Clicked the frame (the current dir) → go up a level, unless
                    // we're already at the navigator root.
                    if path.as_path() != self.nav.root() {
                        if let Some(parent) = path.parent() {
                            self.go_to(parent);
                        }
                    }
                } else if is_dir {
                    // A child directory → drill in (the map zooms).
                    self.go_to(&path);
                } else {
                    // A file cell → select it exactly as a click in the browser
                    // would: row highlighted, preview shown, and the action bar
                    // targeting it.
                    let last = self.columns.len().saturating_sub(1);
                    self.columns.send(last, ColumnInput::SelectChild(path.clone()));
                    self.show_file(&path, last, None, None);
                }
            }
        }
    }
}

/// The preview's column in the stack: the preview beside a resize handle, opening
/// at one and a half times a column's `col_width`. Hidden until a file is
/// selected; it keeps a width the user drags (or double-click resets) for the
/// window's lifetime.
fn preview_column(preview: &gtk::Box, col_width: i32) -> gtk::Box {
    let opening = col_width * 3 / 2;
    let column = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    column.add_css_class("column");
    column.set_width_request(opening);
    column.set_hexpand(false);
    preview.set_hexpand(true);
    column.append(preview);
    let handle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    handle.add_css_class("column-resize");
    column.append(&handle);
    crate::column::wire_resize_handle(&column, &handle, col_width, 4 * col_width, move |_| {
        Some(opening)
    });
    column.set_visible(false);
    column
}

/// The command line and run settings that run `script` on `selection` from `dir`, as
/// GNOME Files runs its scripts. The arguments are the selected names, relative to
/// `dir` where they are inside it. Each of the newline-ended path and URI lists
/// holds the whole selection, and the current URI names `dir`.
#[cfg(feature = "console")]
fn script_invocation(
    script: &Path,
    dir: &Path,
    selection: &[PathBuf],
) -> Result<(String, ScriptRun), &'static str> {
    let utf8 = |p: &Path| p.to_str().map(str::to_string);
    let not_utf8 = "scripts: names that aren't valid UTF-8 aren't supported by actions yet; use the console";
    // Under the home folder the script is written `~/'…'`, which the shell still
    // expands, so the logged line stays short.
    let mut cmd = match script.strip_prefix(glib::home_dir()) {
        Ok(rest) => format!("~/{}", shell_quote(&utf8(rest).ok_or(not_utf8)?)),
        Err(_) => shell_quote(&utf8(script).ok_or(not_utf8)?),
    };
    let (mut paths, mut uris) = (String::new(), String::new());
    for path in selection {
        let full = utf8(path).ok_or(not_utf8)?;
        let arg = path.strip_prefix(dir).ok().and_then(utf8).filter(|a| !a.is_empty()).unwrap_or_else(|| full.clone());
        cmd.push(' ');
        cmd.push_str(&shell_quote(&arg));
        paths.push_str(&full);
        paths.push('\n');
        uris.push_str(&gio::File::for_path(path).uri());
        uris.push('\n');
    }
    let env = vec![
        ("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS", paths),
        ("NAUTILUS_SCRIPT_SELECTED_URIS", uris),
        ("NAUTILUS_SCRIPT_CURRENT_URI", gio::File::for_path(dir).uri().to_string()),
    ];
    Ok((cmd, ScriptRun { cwd: dir.to_path_buf(), env }))
}

/// The sort switch in the action bar: a menu button whose popover lists the keys
/// (radios) above a linked pair of direction buttons labelled for the chosen key
/// (A–Z / Z–A, Oldest / Newest first, Smallest / Largest first). Choosing a key
/// starts it in its natural direction; either change re-sorts every column, and
/// the popover stays open so key and direction can be set in one visit. The
/// popover keeps one size whichever key is chosen: each direction button is sized
/// for its widest label, and the pair spans the popover's full width. The button
/// itself shows the current key and direction.
#[cfg(feature = "console")]
fn sort_menu_button(input: relm4::Sender<AppMsg>, initial: SortMode) -> gtk::MenuButton {
    use crate::column::SortKey;
    let button = gtk::MenuButton::new();
    button.add_css_class("flat");
    button.set_cursor_from_name(Some("pointer"));
    button.set_tooltip_text(Some("Sort order"));
    // The button names the order: the sort icon, the key, and an arrow for the
    // direction (↑ ascending, ↓ descending).
    let face = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    face.append(&gtk::Image::from_icon_name("view-sort-descending-symbolic"));
    let face_label = gtk::Label::new(None);
    face.append(&face_label);
    button.set_child(Some(&face));

    // The popover's own copy of the order: choosing a key sets the direction pair,
    // whose toggle handler then runs at once — before the app has applied the key —
    // so it must read the new key from here, not from the app's cell.
    let mode = Rc::new(Cell::new(initial));
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);

    // The direction pair; its labels follow the key. Each face is a stack of every
    // label that side can show, so it measures as the widest of them and the
    // popover doesn't resize when the key changes.
    let ascending = gtk::ToggleButton::new();
    let descending = gtk::ToggleButton::new();
    descending.set_group(Some(&ascending));
    let faces: [gtk::Stack; 2] = std::array::from_fn(|side| {
        let face = gtk::Stack::new();
        for key in SortKey::ALL {
            let (up, down) = key.direction_labels();
            let text = if side == 0 { up } else { down };
            if face.child_by_name(text).is_none() {
                face.add_named(&gtk::Label::new(Some(text)), Some(text));
            }
        }
        face
    });
    ascending.set_child(Some(&faces[0]));
    descending.set_child(Some(&faces[1]));
    let directions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    directions.add_css_class("linked");
    directions.add_css_class("sort-direction");
    directions.set_homogeneous(true);
    directions.set_margin_top(4);
    directions.append(&ascending);
    directions.append(&descending);
    let show_direction = {
        let (ascending, descending) = (ascending.clone(), descending.clone());
        move |m: SortMode| {
            let (up, down) = m.key.direction_labels();
            faces[0].set_visible_child_name(up);
            faces[1].set_visible_child_name(down);
            // A custom child gives the toggle no text of its own to be read out.
            ascending.update_property(&[gtk::accessible::Property::Label(up)]);
            descending.update_property(&[gtk::accessible::Property::Label(down)]);
            descending.set_active(m.descending);
            ascending.set_active(!m.descending);
        }
    };
    show_direction(initial);

    // Every change of order goes through here: the popover's copy, the button's
    // face, then the app.
    let apply = {
        let mode = mode.clone();
        move |m: SortMode, send: bool| {
            mode.set(m);
            face_label.set_label(&format!(
                "{} {}",
                m.key.short_label(),
                if m.descending { "↓" } else { "↑" }
            ));
            if send {
                let _ = input.send(AppMsg::SetSort(m));
            }
        }
    };
    apply(initial, false);

    let mut group: Option<gtk::CheckButton> = None;
    for key in SortKey::ALL {
        let item = gtk::CheckButton::with_label(key.label());
        if let Some(g) = &group {
            item.set_group(Some(g));
        }
        item.set_active(key == initial.key);
        let (apply, mode, show_direction) = (apply.clone(), mode.clone(), show_direction.clone());
        item.connect_toggled(move |b| {
            // Radios fire twice (old off, new on) — act on the new one.
            if b.is_active() && mode.get().key != key {
                let m = SortMode::natural(key);
                apply(m, true);
                show_direction(m);
            }
        });
        list.append(&item);
        group.get_or_insert(item);
    }
    list.append(&directions);

    for (toggle, desc) in [(ascending, false), (descending, true)] {
        let (apply, mode) = (apply.clone(), mode.clone());
        toggle.connect_toggled(move |b| {
            let m = mode.get();
            if b.is_active() && m.descending != desc {
                apply(SortMode { descending: desc, ..m }, true);
            }
        });
    }

    let popover = gtk::Popover::new();
    popover.set_child(Some(&list));
    button.set_popover(Some(&popover));
    button
}

#[cfg(test)]
mod tests {
    use super::dir_chain;
    use std::path::{Path, PathBuf};

    #[cfg(feature = "console")]
    #[test]
    fn scripts_get_what_files_passes() {
        let dir = Path::new("/home/u/My Docs");
        let selection = [dir.join("a b.pdf"), dir.join("-x"), Path::new("/elsewhere/c#1").to_path_buf()];
        let (cmd, run) = super::script_invocation(Path::new("/s/Archive this…"), dir, &selection).unwrap();
        // Names go as Files passes them, a leading `-` included.
        assert_eq!(cmd, "'/s/Archive this…' 'a b.pdf' '-x' '/elsewhere/c#1'");
        assert_eq!(run.cwd, dir);
        let get = |k: &str| run.env.iter().find(|(key, _)| *key == k).map(|(_, v)| v.as_str()).unwrap();
        assert_eq!(
            get("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS"),
            "/home/u/My Docs/a b.pdf\n/home/u/My Docs/-x\n/elsewhere/c#1\n"
        );
        assert_eq!(
            get("NAUTILUS_SCRIPT_SELECTED_URIS"),
            "file:///home/u/My%20Docs/a%20b.pdf\nfile:///home/u/My%20Docs/-x\nfile:///elsewhere/c%231\n"
        );
        assert_eq!(get("NAUTILUS_SCRIPT_CURRENT_URI"), "file:///home/u/My%20Docs");
        let home_script = relm4::gtk::glib::home_dir().join(".local/share/nautilus/scripts/It's");
        let (cmd, _) = super::script_invocation(&home_script, dir, &[]).unwrap();
        assert_eq!(cmd, "~/'.local/share/nautilus/scripts/It'\\''s'");
    }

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

