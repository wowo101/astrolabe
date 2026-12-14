// SPDX-License-Identifier: MPL-2.0 AND MIT
//! One Miller column: a header (folder/file/size summary) over a `GtkListView`
//! of a single directory, backed by a `GtkDirectoryList` (async enumeration +
//! live file-monitor updates for free).
//!
//! Patterns here are adapted from euclio/fm (MIT) — notably retrieving the
//! `gio::File` for a row via the synthetic `"standard::file"` attribute that
//! `GtkDirectoryList` attaches to each `GFileInfo`.
//!
//! Selection is made robust against the async/live model: the user's chosen
//! path is remembered in `desired` and re-applied whenever the list changes, so
//! a refresh (or a click that lands mid-load) doesn't drop the highlight or the
//! preview.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use relm4::factory::{DynamicIndex, FactoryComponent, FactorySender};
use relm4::gtk::{self, gio, pango, prelude::*};

/// Static fallback column width used by the view template before the app's
/// per-display default ([`default_width`]) is applied in `init_widgets`. Columns
/// hold their width (no shrink-to-fit): horizontal auto-scroll keeps the active
/// edge visible instead, avoiding the Miller-columns "deep nesting → unreadably
/// narrow columns" failure mode.
const WIDTH: i32 = 240;
/// Bounds for a column width (the drag/double-click floor and ceiling).
const MIN_WIDTH: i32 = 140;
const MAX_WIDTH: i32 = 900;

/// How long `ReconcileIfStale` waits before deciding a count mismatch is a *dropped*
/// monitor event rather than one still in flight. inotify delivery is typically a
/// few ms; this leaves ample room so an in-flight add/remove lands first (and the
/// eager re-enumeration that would double-add or scroll-to-top never fires).
const RECONCILE_DELAY_MS: u64 = 250;

/// Spring-loaded folders: how long a drag must hover a directory row before it opens
/// as the next column, so you can drag *into* it to reach a deeper drop target. The
/// row blinks (`.spring-pending`) during the wait to announce the pending open. Long
/// enough that merely passing over a folder on the way elsewhere doesn't trip it.
#[cfg(feature = "console")]
const SPRING_OPEN_DELAY: Duration = Duration::from_millis(900);

/// The width a column opens at on this display: roughly a quarter of a half-screen
/// window (≈ the first monitor's width / 8), so a typical half-screen tile shows
/// about four columns at a comfortable reading width. Computed once at startup and held —
/// opening/closing columns and resizing the window never rescale a column; only a
/// manual drag (or double-click-to-fit) on its handle does. Clamped to the drag
/// bounds, with a 1920px fallback when the monitor can't be queried.
pub(crate) fn default_width() -> i32 {
    let monitor_px = gtk::gdk::Display::default()
        .and_then(|d| d.monitors().item(0))
        .and_downcast::<gtk::gdk::Monitor>()
        .map(|m| m.geometry().width())
        .filter(|w| *w > 0)
        .unwrap_or(1920);
    (monitor_px / 8).clamp(MIN_WIDTH, MAX_WIDTH)
}

/// Search hits routed into the browser: which files matched, and how many matches
/// live under each ancestor directory — so a column can badge directories with a
/// count ("matches inside") and highlight matching files. Lives as long as the
/// results pane: cleared when it closes. Empty = no active search.
#[derive(Default, Debug)]
pub struct SearchHits {
    pub matches: HashSet<PathBuf>,
    pub subtree: HashMap<PathBuf, usize>,
}

/// Shared between the app (which fills it from results) and every column (which
/// reads it when binding/refreshing rows).
pub type SharedSearch = Rc<RefCell<SearchHits>>;

/// What rows are ordered by within a column. Folders always sort before files
/// (whatever the key and direction); the key decides the order among peers.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
// The switch that picks a non-default order is console-only; other builds always
// sort by name, so the other variants read as dead there.
#[cfg_attr(not(feature = "console"), allow(dead_code))]
pub enum SortKey {
    /// Case-insensitive name (the default).
    #[default]
    Name,
    /// By extension (then name) — groups like file types together.
    Type,
    /// By modification time.
    Modified,
    /// By creation (birth) time; a file whose filesystem doesn't record one sorts
    /// by its modification time instead.
    Created,
    /// By size.
    Size,
}

#[cfg_attr(not(feature = "console"), allow(dead_code))]
impl SortKey {
    pub const ALL: [SortKey; 5] = [
        SortKey::Name,
        SortKey::Type,
        SortKey::Modified,
        SortKey::Created,
        SortKey::Size,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Name",
            SortKey::Type => "Type",
            SortKey::Modified => "Date modified",
            SortKey::Created => "Date created",
            SortKey::Size => "Size",
        }
    }

    /// The key's name on the sort button, where space is short.
    pub fn short_label(self) -> &'static str {
        match self {
            SortKey::Modified => "Modified",
            SortKey::Created => "Created",
            key => key.label(),
        }
    }

    /// The direction a key starts in when chosen: names and types A→Z, dates
    /// newest first, sizes largest first.
    pub fn natural_descending(self) -> bool {
        matches!(self, SortKey::Modified | SortKey::Created | SortKey::Size)
    }

    /// The labels of the (ascending, descending) choices for this key.
    pub fn direction_labels(self) -> (&'static str, &'static str) {
        match self {
            SortKey::Name | SortKey::Type => ("A–Z", "Z–A"),
            SortKey::Modified | SortKey::Created => ("Oldest first", "Newest first"),
            SortKey::Size => ("Smallest first", "Largest first"),
        }
    }
}

/// How rows are ordered within a column: a key and a direction. Shared across all
/// columns via an `Rc<Cell>` (like the show-hidden flag), so one switch re-sorts
/// them all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SortMode {
    pub key: SortKey,
    pub descending: bool,
}

impl Default for SortMode {
    fn default() -> Self {
        SortMode::natural(SortKey::default())
    }
}

#[cfg_attr(not(feature = "console"), allow(dead_code))]
impl SortMode {
    /// `key` in its natural direction (see [`SortKey::natural_descending`]).
    pub fn natural(key: SortKey) -> Self {
        SortMode {
            key,
            descending: key.natural_descending(),
        }
    }
}

/// What a column needs to display a directory: the directory itself and the
/// shared "show hidden files" flag (so the filter reacts to the global toggle).
pub struct ColumnInit {
    pub dir: gio::File,
    pub show_hidden: Rc<Cell<bool>>,
    /// Shared with the app: whether Paste has something to paste – a held set, or
    /// files on the system clipboard (gates the context menu's Paste item).
    pub clipboard_held: Rc<Cell<bool>>,
    /// Shared search hits (badges + match highlight); empty when no search.
    pub search: SharedSearch,
    /// Shared sort mode — the column sorts by it, and a `Resort` re-sorts by its new value.
    pub sort_mode: Rc<Cell<SortMode>>,
    /// The width this column opens at (see `App::default_col_width`). Sticky: only
    /// a manual drag/double-click on the handle changes it afterward.
    pub width: i32,
}

/// How the current `desired` selection was chosen. User selections emit a
/// navigation; programmatic ones (breadcrumb, map, `cd`) are silent so they
/// don't loop back as a user action.
#[derive(Clone, Copy, PartialEq, Debug)]
enum SelectionCause {
    User,
    Programmatic,
}

#[derive(Debug)]
pub struct Column {
    selection: gtk::MultiSelection,
    filter: gtk::CustomFilter,
    /// The sorted model (under the selection); a `Resort` gives it a fresh
    /// [`file_sorter`] for the shared `sort_mode`, re-sorting the column in place.
    /// (The switch is console-only; other builds always sort by name.)
    #[cfg_attr(not(feature = "console"), allow(dead_code))]
    sort_model: gtk::SortListModel,
    #[cfg_attr(not(feature = "console"), allow(dead_code))]
    sort_mode: Rc<Cell<SortMode>>,
    /// The hidden-files filter's output (under the sort) — the header tallies it.
    filter_model: gtk::FilterListModel,
    /// The backing directory model (under the filter/sort/selection chain), kept so
    /// a stale-reconcile can force it to re-enumerate when a file monitor misses a
    /// change (see `ReconcileIfStale`).
    directory_list: gtk::DirectoryList,
    /// This column's own directory monitor, kept alive for the column's lifetime.
    /// `GtkDirectoryList` has a built-in monitor, but it silently drops files written
    /// via the create-then-rename ("atomic write") pattern that sync tools (Syncthing,
    /// rsync) and many editors use: the create and the rename coalesce within one
    /// monitor cycle and the new name never lands in the model. This monitor is only a
    /// *trigger* — when an entry is added, removed or renamed it schedules a
    /// `ReconcileIfStale`, whose on-disk-vs-model count check re-enumerates whatever
    /// the built-in monitor missed. `None` if the directory couldn't be monitored
    /// (the built-in monitor alone applies then). Cancelled in `shutdown`.
    _dir_monitor: Option<gio::FileMonitor>,
    /// This column's directory (drop target when a drag lands on empty space; also
    /// the path the stale-reconcile re-enumerates).
    dir: PathBuf,
    index: DynamicIndex,
    list_view: Option<gtk::ListView>,
    /// The path we want selected, re-applied as the (async/live) model changes
    /// so a refresh or a mid-load click doesn't drop the highlight/preview.
    desired: Rc<RefCell<Option<PathBuf>>>,
    /// How `desired` was chosen — decides whether re-applying it emits.
    cause: Rc<Cell<SelectionCause>>,
    /// Currently-bound rows with their paths and listing entries (see
    /// [`RowRegistry`]). Holds the child box we own, never the GTK-managed row node.
    rows: SharedRows,
    /// Path highlighted by an external (map) hover, if any.
    hover: Rc<RefCell<Option<PathBuf>>>,
    /// Paths "cut" (held for a move) — dimmed until pasted or cancelled.
    cut: Rc<RefCell<HashSet<PathBuf>>>,
    /// A path to start renaming as soon as its row binds — set after creating a
    /// folder (the row appears asynchronously via the file monitor).
    pending_rename: Rc<RefCell<Option<PathBuf>>>,
    /// Shared flag: whether Paste has something to paste (gates the menu's Paste).
    #[cfg_attr(not(feature = "console"), allow(dead_code))]
    clipboard_held: Rc<Cell<bool>>,
    /// Pending "single-click on a selected file → rename" timer, cancelled if a
    /// double-click (open) arrives first.
    rename_timer: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    /// The row a right-click selected without opening it. A left click on it then
    /// opens it (preview / descend) instead of counting as a click on an
    /// already-open selection (which would start a rename).
    context_only: Rc<RefCell<Option<PathBuf>>>,
    /// Debounce for `ReconcileIfStale`: the staleness re-check is deferred so an
    /// in-flight monitor event can land before we treat a count gap as a dropped
    /// one. One pending check per column (coalesced).
    reconcile_timer: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    /// Pending spring-load timer: a drag hovering a directory row arms it, and on fire
    /// the folder opens as the next column. Cancelled when the drag leaves the row or a
    /// drop lands. One per column (only one row is hovered at a time).
    #[cfg_attr(not(feature = "console"), allow(dead_code))]
    spring_timer: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    /// Shared search hits — badges (matches inside a directory) + matched-file
    /// highlight; read in `bind` and on `RefreshSearch`.
    search: SharedSearch,
    /// True while the list is actively scrolling (debounced off shortly after the
    /// last scroll step). Hover sync is a *pointer-intent* signal, but scrolling
    /// drags rows under a still pointer and synthesizes a storm of enter/leave
    /// crossings — emitting `Hovered` for each janks the scroll (map redraw + every
    /// column's CSS churn per crossing), so we suppress them while this is set.
    scrolling: Rc<Cell<bool>>,
    /// The width this column opens at (from `ColumnInit::width`); applied to the
    /// root in `init_widgets`, then sticky until a manual drag/double-click.
    width: i32,
}

#[derive(Debug, Clone)]
pub enum ColumnInput {
    /// Move the selection by a delta (keyboard up/down); emits a selection.
    MoveSelection(i32),
    /// Select the first entry if nothing is selected (entering a column).
    SelectFirst,
    /// Select every entry (Ctrl+A) — a multi-selection, like Ctrl/Shift-clicks.
    SelectAll,
    /// Re-read the directory from disk (F5), whatever the monitor reported.
    Reload,
    /// Select the first entry whose name matches `text` (the '/' find): a
    /// case-insensitive prefix match first, then a substring match. With `next`,
    /// the search starts after the current selection and wraps.
    Find { text: String, next: bool },
    /// Give the list keyboard focus.
    GrabFocus,
    /// Re-evaluate the hidden-files filter (the global toggle changed).
    RefreshFilter,
    /// Re-sort the column (the shared `SortMode` changed). The switch is console-only.
    #[cfg(feature = "console")]
    Resort,
    /// Re-enumerate *if* the on-disk entry count no longer matches the model — i.e. a
    /// file monitor missed a change (a mutating action, or an external write the
    /// built-in monitor coalesced away, e.g. a sync tool's create-then-rename). A
    /// no-op (no flicker) when the monitor already updated. Fired by the column's own
    /// `_dir_monitor` when an entry is added, removed or renamed, and by the app after
    /// its own actions.
    ReconcileIfStale,
    /// Highlight the row for this child path *without* emitting (used when
    /// navigation is driven from outside the column — a console `cd` or a
    /// breadcrumb click — so it doesn't loop back as a user navigation).
    SelectChild(PathBuf),
    /// Clear this column's selection without emitting (used when re-selecting an
    /// already-open directory collapses back to it — deselect in place rather than
    /// tearing the column down and reloading it).
    Deselect,
    /// Re-apply search badges/highlight to the realized rows (the shared `SearchHits`
    /// changed — a search ran or the results pane closed). Search is console-only.
    #[cfg(feature = "console")]
    RefreshSearch,
    /// Highlight the row for this path on external (map) hover, or clear it.
    SetHover(Option<PathBuf>),
    /// The set of paths "cut" for a move — dim these rows (empty clears it).
    #[cfg(feature = "console")]
    SetCut(Vec<PathBuf>),
    /// Begin an inline rename of the selected row (flips its name to an entry).
    #[cfg(feature = "console")]
    RenameSelected,
    /// Begin renaming a specific path once its row exists (just-created folder).
    #[cfg(feature = "console")]
    RenamePath(PathBuf),
}

/// A context-menu choice (each maps to an app action). The `dir` of the `Menu`
/// output is the right-clicked column's directory unless a variant says otherwise.
#[cfg(feature = "console")]
#[derive(Debug, Clone)]
pub enum MenuAction {
    Copy,
    Cut,
    Rename,
    Trash,
    DeletePermanently,
    Compress,
    /// Extract the clicked archive (`dir` carries the archive's path).
    Extract,
    /// Restore the selection from the Trash (offered inside the Trash folder).
    Restore,
    Paste,
    /// Paste into the clicked folder (`dir` carries that folder).
    PasteInto,
    SelectAll,
    EmptyTrash,
    NewFolder,
    /// Copy this template into `dir` as a new document.
    NewDocument(PathBuf),
    /// Add the clicked directory to the favourites rail (`dir` carries it).
    AddFavourite,
    /// Run this script on the selection, in the column's directory.
    RunScript(PathBuf),
    /// Show `dir` in the browser (Open Scripts Folder).
    GoTo,
}

/// Emitted when this column's selection changes.
#[derive(Debug)]
pub enum ColumnOutput {
    /// Exactly one entry is selected — descend into it / preview it.
    Selected {
        index: usize,
        file: gio::File,
        is_dir: bool,
        /// The entry's size from its listing entry (bytes; following a working
        /// symlink), so a consumer needn't query the file again.
        size: u64,
    },
    /// More than one entry is selected (Ctrl/Shift) — a set to act on, not to
    /// descend into (DESIGN.md P6). Carries the count and paths; the app counts
    /// the set's size for its summary.
    MultiSelected {
        index: usize,
        count: usize,
        /// The selected paths (for highlighting the set in the map).
        paths: Vec<PathBuf>,
    },
    /// The pointer entered/left a row — its path (for cross-modal hover).
    Hovered(Option<PathBuf>),
    /// The column's empty space was clicked — deselect and collapse its children.
    Deselected { index: usize },
    /// Open this folder in a new tab (middle-click, or the menu's Open in New Tab).
    OpenInTab(PathBuf),
    /// An inline rename was committed: rename `old_path` to `new_name` (same dir).
    #[cfg(feature = "console")]
    Renamed { old_path: PathBuf, new_name: String },
    /// Files (their URIs) were dropped onto `dest` (a directory); `copy` is the
    /// action the drop settled on (else move).
    #[cfg(feature = "console")]
    Dropped {
        uris: Vec<String>,
        dest: PathBuf,
        copy: bool,
    },
    /// A context-menu item was chosen — the app runs the corresponding action.
    /// `dir` is this column's directory, so the dir-scoped items (New Folder /
    /// Paste) act on the right-clicked column rather than the deepest one.
    #[cfg(feature = "console")]
    Menu { action: MenuAction, dir: PathBuf },
    /// A right-click targeted these rows for the menu – the clicked row, or the
    /// multi-selection containing it. Set them as the action target (without
    /// navigating, the way a left-click selection would).
    #[cfg(feature = "console")]
    ContextTarget { index: usize, paths: Vec<PathBuf> },
    /// The menu's Properties was chosen: show the properties of these paths (the
    /// right-clicked selection, or the column's own directory from empty space).
    #[cfg(feature = "console")]
    ShowProperties(Vec<PathBuf>),
}

#[relm4::factory(pub)]
impl FactoryComponent for Column {
    type Init = ColumnInit;
    type Input = ColumnInput;
    type Output = ColumnOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;
    type Widgets = ColumnWidgets;

    view! {
        // Horizontal: the column content fills the width, with a thin drag handle on
        // the right edge for resizing (double-click it to fit the content). The
        // width_request — the column's resizable width — lives on this root box.
        gtk::Box {
            set_orientation: gtk::Orientation::Horizontal,
            set_width_request: WIDTH,
            // *Explicitly* non-expanding: the content box below sets `hexpand: true`
            // (to fill the column beside the handle), and that flag would otherwise
            // propagate *up* to this root — making every column hexpand and so share
            // the viewport width (shrinking as more open) instead of holding its
            // width and letting the stack scroll. The explicit value stops the
            // propagation; a manual resize still sets this root's `width_request`.
            set_hexpand: false,
            add_css_class: "column",

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_hexpand: true,

                #[name = "header"]
                gtk::Label {
                    add_css_class: "column-header",
                    set_xalign: 0.0,
                    set_single_line_mode: true,
                    set_ellipsize: pango::EllipsizeMode::End,
                },

                #[name = "scroller"]
                gtk::ScrolledWindow {
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    set_vexpand: true,

                    #[name = "list_view"]
                    gtk::ListView {
                        set_single_click_activate: false,
                    }
                },
            },

            #[name = "resize_handle"]
            gtk::Box {
                add_css_class: "column-resize",
            },
        }
    }

    fn init_model(init: Self::Init, index: &DynamicIndex, sender: FactorySender<Self>) -> Self {
        let directory_list =
            gtk::DirectoryList::new(Some(crate::util::DIR_ATTRS), Some(&init.dir));

        // Our own directory monitor, purely as a staleness *trigger*. `GtkDirectoryList`
        // already has a built-in monitor, but it drops files written via create-then-
        // rename (the atomic-write pattern Syncthing/rsync/editors use): the create and
        // rename coalesce within one monitor cycle and the new name never enters the
        // model. On an event that can change the entry count we schedule a
        // `ReconcileIfStale`, whose on-disk-vs-model count check re-enumerates whatever
        // the built-in monitor missed. WATCH_MOVES so a rename-into-place fires too.
        // Content and attribute changes are ignored: they can't change the count, and
        // a file being appended to (a log) would otherwise keep a check running every
        // `RECONCILE_DELAY_MS`. Best-effort — `None` if monitoring fails (then the
        // built-in monitor alone applies).
        let dir_monitor = init
            .dir
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .ok();
        if let Some(monitor) = &dir_monitor {
            let sender = sender.clone();
            monitor.connect_changed(move |_, _, _, event| {
                use gio::FileMonitorEvent as E;
                if matches!(event, E::Created | E::Deleted | E::MovedIn | E::MovedOut | E::Renamed) {
                    sender.input(ColumnInput::ReconcileIfStale);
                }
            });
        }

        let show_hidden = init.show_hidden.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            obj.downcast_ref::<gio::FileInfo>()
                .map(|info| show_hidden.get() || !info.is_hidden())
                .unwrap_or(true)
        });
        let filter_model =
            gtk::FilterListModel::new(Some(directory_list.clone()), Some(filter.clone()));
        let sort_model = gtk::SortListModel::new(
            Some(filter_model.clone()),
            Some(file_sorter(init.sort_mode.get())),
        );
        // Multi-selection so Ctrl/Shift-click can build a set; a plain click
        // still selects one (unselecting the rest) — see the selection handler.
        let selection = gtk::MultiSelection::new(Some(sort_model.clone()));

        Column {
            selection,
            filter,
            sort_model,
            sort_mode: init.sort_mode,
            filter_model,
            directory_list,
            _dir_monitor: dir_monitor,
            dir: init.dir.path().unwrap_or_default(),
            index: index.clone(),
            list_view: None,
            desired: Rc::new(RefCell::new(None)),
            cause: Rc::new(Cell::new(SelectionCause::User)),
            rows: SharedRows::default(),
            hover: Rc::new(RefCell::new(None)),
            cut: Rc::new(RefCell::new(HashSet::new())),
            pending_rename: Rc::new(RefCell::new(None)),
            clipboard_held: init.clipboard_held,
            search: init.search,
            rename_timer: Rc::new(RefCell::new(None)),
            context_only: Rc::new(RefCell::new(None)),
            reconcile_timer: Rc::new(RefCell::new(None)),
            spring_timer: Rc::new(RefCell::new(None)),
            scrolling: Rc::new(Cell::new(false)),
            width: init.width,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &gtk::Widget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let factory = gtk::SignalListItemFactory::new();

        let setup_rows = self.rows.clone();
        let setup_sender = sender.clone();
        let setup_scrolling = self.scrolling.clone();
        let setup_selection = self.selection.clone();
        let setup_index = self.index.clone();
        let setup_cause = self.cause.clone();
        #[cfg(feature = "console")]
        let setup_dir = self.dir.clone();
        #[cfg(feature = "console")]
        let setup_timer = self.rename_timer.clone();
        let setup_context_only = self.context_only.clone();
        #[cfg(feature = "console")]
        let setup_spring = self.spring_timer.clone();
        factory.connect_setup(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            // Line-height lives in CSS as *padding* on this box (`.row-body`), not as
            // a margin here: padding is inside the box's background, so every
            // row-state highlight (hover/cut/drop/search), which paints this same
            // box, fills the full row height automatically — the line-height and the
            // highlight can't drift apart because there's only one number, in one
            // place. (Padding on the GTK-managed row node breaks virtualisation;
            // this box is ours, so its padding is safe.)
            row.add_css_class("row-body");
            let icon = gtk::Image::new();
            let label = gtk::Label::builder()
                .ellipsize(pango::EllipsizeMode::Middle)
                .xalign(0.0)
                .hexpand(true)
                .build();
            // The name slot is a stack so a rename can flip the label to an inline
            // entry without changing the row's child structure (the recycler and
            // `bind` navigate children by position, so that must stay stable).
            let entry = gtk::Entry::builder().hexpand(true).build();
            entry.add_css_class("rename-entry");
            let name_stack = gtk::Stack::new();
            name_stack.set_hexpand(true);
            // Sized by the visible child only: a homogeneous stack would always count
            // the hidden entry's natural width, flooring double-click-to-fit at ~250px.
            name_stack.set_hhomogeneous(false);
            name_stack.set_transition_type(gtk::StackTransitionType::None);
            name_stack.add_named(&label, Some("view"));
            name_stack.add_named(&entry, Some("edit"));
            name_stack.set_visible_child_name("view");
            // Lock badge for items the current user can't write (needs sudo).
            let lock = gtk::Image::builder()
                .tooltip_text("Read-only — modifying this needs elevated permissions (sudo)")
                .build();
            lock.add_css_class("dim-label");
            // Search badge: count of matches under this directory (hidden unless a
            // search routes hits here). Sits between the lock and the drill arrow.
            let badge = gtk::Label::builder()
                .css_classes(["match-badge"])
                .visible(false)
                .build();
            let arrow = gtk::Image::builder().halign(gtk::Align::End).build();
            row.append(&icon);
            row.append(&name_stack);
            row.append(&lock);
            row.append(&badge);
            row.append(&arrow);
            item.set_child(Some(&row));

            // Inline rename: Enter commits (emit a rename, the app runs `mv`),
            // Escape or focus-out cancels (flip back to the label). The edit entry
            // is only ever shown via `RenameSelected` (the action button).
            #[cfg(feature = "console")]
            {
                // Widget captures are weak throughout `setup`: each closure lives on a
                // controller or signal of the row (or a descendant), so a strong
                // capture would be a row → closure → row cycle that keeps every row of
                // a closed column alive.
                let rows = setup_rows.clone();
                let sender = setup_sender.clone();
                let stack = name_stack.downgrade();
                let row_ref = row.downgrade();
                entry.connect_activate(move |entry_ref| {
                    let (Some(stack), Some(row_ref)) = (stack.upgrade(), row_ref.upgrade()) else {
                        return;
                    };
                    let typed = entry_ref.text();
                    // The edit started from the row's display name (`begin_edit`), so
                    // that is what "unchanged" is measured against.
                    let original = stack
                        .child_by_name("view")
                        .and_downcast::<gtk::Label>()
                        .map(|l| l.label())
                        .unwrap_or_default();
                    stack.set_visible_child_name("view");
                    // The old path is the *edited row's* path — not the selection
                    // (a just-created folder is edited without being selected).
                    let old = rows.borrow().path_of(&row_ref);
                    if let (Some(old), Some(new_name)) = (old, rename_target(&original, &typed)) {
                        let _ = sender.output(ColumnOutput::Renamed {
                            old_path: old,
                            new_name,
                        });
                    }
                });
                let stack_esc = name_stack.downgrade();
                let key = gtk::EventControllerKey::new();
                key.connect_key_pressed(move |_, keyval, _, _| {
                    if keyval == gtk::gdk::Key::Escape {
                        if let Some(stack) = stack_esc.upgrade() {
                            stack.set_visible_child_name("view");
                        }
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                });
                entry.add_controller(key);
                let stack_focus = name_stack.downgrade();
                let focus = gtk::EventControllerFocus::new();
                focus.connect_leave(move |_| {
                    if let Some(stack) = stack_focus.upgrade() {
                        stack.set_visible_child_name("view");
                    }
                });
                entry.add_controller(focus);
            }

            // Hovering a row reports its path (for cross-modal highlight in the map).
            let motion = gtk::EventControllerMotion::new();
            {
                let rows = setup_rows.clone();
                let sender = setup_sender.clone();
                let scrolling = setup_scrolling.clone();
                let row = row.downgrade();
                motion.connect_enter(move |_, _, _| {
                    // Ignore crossings synthesized by rows sliding under the pointer
                    // during a scroll — they're not pointer intent.
                    if scrolling.get() {
                        return;
                    }
                    let Some(row) = row.upgrade() else { return };
                    let path = rows.borrow().path_of(&row);
                    let _ = sender.output(ColumnOutput::Hovered(path));
                });
            }
            {
                let sender = setup_sender.clone();
                let scrolling = setup_scrolling.clone();
                motion.connect_leave(move |_| {
                    if scrolling.get() {
                        return;
                    }
                    let _ = sender.output(ColumnOutput::Hovered(None));
                });
            }
            row.add_controller(motion);

            // Click an already-selected directory row → "go up" to it: make it
            // the deepest framed dir (drops the columns to its right), which the
            // map mirrors as a single-level zoom-out. The MultiSelection won't
            // re-emit on a re-click, so we detect it here. Capture phase + an
            // explicit Denied (when it's *not* a collapse) means normal selection
            // still flows to the ListView untouched.
            {
                let rows = setup_rows.clone();
                let sender = setup_sender.clone();
                let selection = setup_selection.clone();
                let index = setup_index.clone();
                let cause = setup_cause.clone();
                #[cfg(feature = "console")]
                let timer = setup_timer.clone();
                let context_only = setup_context_only.clone();
                let row_ref = row.downgrade();
                let click = gtk::GestureClick::new();
                click.set_button(gtk::gdk::BUTTON_PRIMARY);
                click.set_propagation_phase(gtk::PropagationPhase::Capture);
                click.connect_pressed(move |gesture, _, _, _| {
                    let Some(row_ref) = row_ref.upgrade() else { return };
                    // A real pointer press is unambiguously a *user* selection — assert
                    // it at the source. Otherwise, if any programmatic path (a coalesced
                    // reselect, a map/result-driven select) left `cause` on
                    // `Programmatic`, the ensuing selection-changed would mistake this
                    // genuine click for an echo and swallow it — the row highlights but
                    // the preview never opens (the intermittent "first click does
                    // nothing"). Resetting here closes that whole class.
                    cause.set(SelectionCause::User);
                    let pass = || gesture.set_state(gtk::EventSequenceState::Denied);
                    // Modifiers build/extend a set (P6) — never collapse.
                    let mods = gesture.current_event_state();
                    if mods.contains(gtk::gdk::ModifierType::CONTROL_MASK)
                        || mods.contains(gtk::gdk::ModifierType::SHIFT_MASK)
                    {
                        pass();
                        return;
                    }
                    // Only when this row is *already* the sole selection (a fresh
                    // click changes the selection → handled by selection-changed).
                    let clicked = rows.borrow().path_of(&row_ref);
                    let already = selection.selection().size() == 1
                        && selected_path(&selection).as_deref()
                            == clicked.as_deref();
                    if !already {
                        pass();
                        return;
                    }
                    let set = selection.selection();
                    let Some(info) =
                        selection.item(set.nth(0)).and_downcast::<gio::FileInfo>()
                    else {
                        pass();
                        return;
                    };
                    // Collapsing only makes sense onto a directory. An
                    // already-selected *file*, single-clicked, enters inline rename
                    // — but only after a short delay so a double-click (open) wins.
                    // We don't claim the event, so the ListView still sees the
                    // double-click and emits `activate`.
                    // Selected by a right-click but never opened: this click opens it.
                    let opening = context_only.borrow_mut().take().is_some_and(|p| Some(p) == clicked);
                    if !crate::util::is_dir(&info) && !opening {
                        // The timer is cancelled by a selection change (arrowing
                        // away) or a drag starting; on fire it still checks that
                        // the clicked row is the sole selection, so it can only ever
                        // rename the file that was clicked.
                        #[cfg(feature = "console")]
                        {
                            if let Some(id) = timer.borrow_mut().take() {
                                id.remove();
                            }
                            let timer2 = timer.clone();
                            let sender2 = sender.clone();
                            let selection = selection.clone();
                            // Wait out the system double-click time, so a double-
                            // click (open) always cancels it first.
                            let delay = gtk::Settings::default()
                                .map_or(400, |s| s.gtk_double_click_time().max(1) as u64);
                            let id = gtk::glib::timeout_add_local_once(
                                Duration::from_millis(delay),
                                move || {
                                    timer2.borrow_mut().take();
                                    if selection.selection().size() == 1
                                        && selected_path(&selection) == clicked
                                    {
                                        sender2.input(ColumnInput::RenameSelected);
                                    }
                                },
                            );
                            *timer.borrow_mut() = Some(id);
                        }
                        pass();
                        return;
                    }
                    let Some(file) = crate::util::file_of(&info) else {
                        pass();
                        return;
                    };
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let _ = sender.output(ColumnOutput::Selected {
                        index: index.current_index(),
                        file,
                        is_dir: crate::util::is_dir(&info),
                        size: info.size().max(0) as u64,
                    });
                });
                row.add_controller(click);
            }

            // Drag & drop: drag a row (or the whole selection it belongs to) out as
            // a file list (other apps get `text/uri-list`); accept dropped files
            // into this row when it's a directory, else into the column's
            // directory. The action follows `clipboard::preferred_drop_action`.
            #[cfg(feature = "console")]
            {
                let drag = gtk::DragSource::new();
                drag.set_actions(gtk::gdk::DragAction::MOVE | gtk::gdk::DragAction::COPY);
                let rows = setup_rows.clone();
                let selection = setup_selection.clone();
                let row_src = row.downgrade();
                drag.connect_prepare(move |_, _, _| {
                    let row_src = row_src.upgrade()?;
                    let path = rows.borrow().path_of(&row_src)?;
                    // If the dragged row is part of a multi-selection, drag the set.
                    let sel = selected_paths(&selection);
                    let paths = if sel.len() > 1 && sel.contains(&path) {
                        sel
                    } else {
                        vec![path]
                    };
                    Some(crate::clipboard::drag_content(&paths))
                });
                // A drag is not a slow click: drop any pending click-to-rename.
                let drag_timer = setup_timer.clone();
                drag.connect_drag_begin(move |_, _| {
                    if let Some(id) = drag_timer.borrow_mut().take() {
                        id.remove();
                    }
                });
                row.add_controller(drag);

                let drop = file_drop_target();
                // Into the row if it's a directory, else into the column's dir.
                let row_dest = {
                    let rows = setup_rows.clone();
                    let row = row.downgrade();
                    let col_dir = setup_dir.clone();
                    Rc::new(move || {
                        row.upgrade()
                            .and_then(|row| {
                                rows.borrow()
                                    .of_row(&row)
                                    .filter(|r| r.is_dir())
                                    .map(|r| r.path.clone())
                            })
                            .unwrap_or_else(|| col_dir.clone())
                    })
                };
                let same_fs = SameFsCache::default();
                let row_dst = row.downgrade();
                let sender = setup_sender.clone();
                let spring_drop = setup_spring.clone();
                let (drop_dest, drop_fs) = (row_dest.clone(), same_fs.clone());
                drop.connect_drop(move |target, value, _, _| {
                    let Some(row_dst) = row_dst.upgrade() else {
                        return false;
                    };
                    // A drop landed here — cancel any pending spring-open (no point
                    // descending into the folder we just dropped onto).
                    if let Some(id) = spring_drop.borrow_mut().take() {
                        id.remove();
                    }
                    row_dst.remove_css_class("spring-pending");
                    let Some(out) = dropped_files(target, value, drop_dest(), &drop_fs) else {
                        return false;
                    };
                    let _ = sender.output(out);
                    true
                });
                // The hovered action drives the cursor (a "+" for copy).
                let (motion_dest, motion_fs) = (row_dest.clone(), same_fs.clone());
                drop.connect_motion(move |target, _, _| {
                    hover_action(target, &motion_dest(), &motion_fs)
                });
                // While a drag hovers a directory row: highlight it as a drop target,
                // and spring-load it — after a short blink (`.spring-pending`), open it
                // as the next column so the drag can descend into it toward a deeper
                // target (macOS Finder's spring-loaded folders). Skip the folder that's
                // already the open child: re-selecting it would collapse its column
                // mid-drag.
                let rows_hl = setup_rows.clone();
                let row_hl = row.downgrade();
                let spring_arm = setup_spring.clone();
                let spring_sel = setup_selection.clone();
                let spring_cause = setup_cause.clone();
                let (enter_dest, enter_fs) = (row_dest, same_fs.clone());
                drop.connect_enter(move |target, _, _| {
                    let action = hover_action(target, &enter_dest(), &enter_fs);
                    let Some(row_hl) = row_hl.upgrade() else {
                        return action;
                    };
                    let dir_path = rows_hl
                        .borrow()
                        .of_row(&row_hl)
                        .filter(|r| r.is_dir())
                        .map(|r| r.path.clone());
                    if let Some(path) = dir_path {
                        row_hl.add_css_class("drop-target");
                        if !selected_paths(&spring_sel).contains(&path) {
                            row_hl.add_css_class("spring-pending");
                            if let Some(id) = spring_arm.borrow_mut().take() {
                                id.remove();
                            }
                            let arm = spring_arm.clone();
                            let sel = spring_sel.clone();
                            let cause = spring_cause.clone();
                            let row_open = row_hl.clone();
                            let id = gtk::glib::timeout_add_local_once(
                                SPRING_OPEN_DELAY,
                                move || {
                                    arm.borrow_mut().take();
                                    row_open.remove_css_class("spring-pending");
                                    // Drive the real selection: the normal selection
                                    // path opens the column and highlights the row,
                                    // exactly as a click would (no duplicate open path).
                                    cause.set(SelectionCause::User);
                                    select_path(&sel, &path);
                                },
                            );
                            *spring_arm.borrow_mut() = Some(id);
                        }
                    }
                    action
                });
                let row_hl2 = row.downgrade();
                let spring_leave = setup_spring.clone();
                drop.connect_leave(move |_| {
                    same_fs.take();
                    if let Some(row) = row_hl2.upgrade() {
                        row.remove_css_class("drop-target");
                        row.remove_css_class("spring-pending");
                    }
                    if let Some(id) = spring_leave.borrow_mut().take() {
                        id.remove();
                    }
                });
                row.add_controller(drop);
            }
        });

        let bind_rows = self.rows.clone();
        let bind_hover = self.hover.clone();
        let bind_cut = self.cut.clone();
        let bind_pending = self.pending_rename.clone();
        let bind_search = self.search.clone();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let info = item.item().and_downcast::<gio::FileInfo>().unwrap();
            let row = item.child().and_downcast::<gtk::Box>().unwrap();
            let RowWidgets {
                icon,
                name_stack,
                lock,
                badge,
                arrow,
            } = row_widgets(&row).unwrap();
            let label = name_stack
                .child_by_name("view")
                .and_downcast::<gtk::Label>()
                .unwrap();

            // Always set (the icon has a fallback) so a recycled row can't keep the
            // previously-bound item's icon or thumbnail. A cached thumbnail shows at
            // once; a missing one is requested off-thread and replaces the icon when
            // it arrives, unless the row is unbound first (its ticket, held in the
            // registry below, withdraws the request).
            let thumb = crate::thumbnails::show(&icon, &info);
            label.set_label(&info.display_name());
            // A padlock when the current user can't write it (operations need sudo).
            let writable =
                !info.has_attribute("access::can-write") || info.boolean("access::can-write");
            if writable {
                lock.set_icon_name(None);
            } else {
                lock.set_icon_name(Some("changes-prevent-symbolic"));
            }
            if crate::util::is_dir(&info) {
                arrow.set_icon_name(Some("go-next-symbolic"));
                icon.add_css_class("folder-icon");
            } else {
                arrow.set_icon_name(None);
                icon.remove_css_class("folder-icon");
            }
            // Symlinks: italicise the name (`.symlink`) and show the target in a
            // tooltip; a link whose type resolves to `symbolic-link` is broken
            // (target unreachable) → dim it (`.broken-symlink`). (Reset on recycle.)
            if info.is_symlink() {
                row.add_css_class("symlink");
                let target = info
                    .symlink_target()
                    .map(|t| t.display().to_string())
                    .unwrap_or_default();
                let broken = crate::util::is_broken_link(&info);
                if broken {
                    row.add_css_class("broken-symlink");
                } else {
                    row.remove_css_class("broken-symlink");
                }
                let suffix = if broken { "  (broken)" } else { "" };
                row.set_tooltip_text(Some(&format!("→ {target}{suffix}")));
            } else {
                row.remove_css_class("symlink");
                row.remove_css_class("broken-symlink");
                row.set_tooltip_text(None);
            }
            // Dim hidden files.
            if info.is_hidden() {
                row.add_css_class("hidden");
            } else {
                row.remove_css_class("hidden");
            }
            // Register this row by path; reflect any active external hover.
            if let Some(path) = crate::util::file_of(&info).and_then(|f| f.path()) {
                bind_rows.borrow_mut().bind(path.clone(), info.clone(), &row, thumb);
                if bind_hover.borrow().as_deref() == Some(path.as_path()) {
                    row.add_css_class("hover-hl");
                } else {
                    row.remove_css_class("hover-hl");
                }
                // Dim if this path is held for a move (cut).
                if bind_cut.borrow().contains(&path) {
                    row.add_css_class("cut");
                } else {
                    row.remove_css_class("cut");
                }
                // A just-created folder we're meant to rename: start once it binds
                // (deferred so the row is mapped before we focus its entry).
                if bind_pending.borrow().as_deref() == Some(path.as_path()) {
                    bind_pending.borrow_mut().take();
                    let row = row.clone();
                    gtk::glib::idle_add_local_once(move || begin_edit(&row));
                }
                // Search badge / match highlight for this row.
                apply_search_marks(&row, &badge, Some(&path), &bind_search.borrow());
            } else {
                apply_search_marks(&row, &badge, None, &bind_search.borrow());
            }
        });

        let unbind_rows = self.rows.clone();
        factory.connect_unbind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            if let Some(row) = item.child().and_downcast::<gtk::Box>() {
                unbind_rows.borrow_mut().unbind(&row);
                row.remove_css_class("hover-hl");
                // A row leaving its item drops any inline edit in progress, so a
                // recycled row can never carry an open entry over to another file
                // (whose Enter would then rename the wrong one).
                if let Some(stack) = name_stack(&row) {
                    stack.set_visible_child_name("view");
                }
            }
        });

        let widgets = view_output!();
        // Open at the app's calibrated default (overriding the macro's static
        // fallback). Sticky from here: only the resize handle below changes it.
        root.set_width_request(self.width);
        widgets.list_view.set_factory(Some(&factory));
        widgets.list_view.set_model(Some(&self.selection));
        self.list_view = Some(widgets.list_view.clone());

        // Suppress the per-row hover sync while the list scrolls (see `scrolling`):
        // a scroll drags rows under the pointer, synthesizing an enter/leave storm
        // that isn't pointer intent. Any scroll step (the vertical adjustment
        // changing — kinetic momentum included) sets the flag and clears any stale
        // highlight once.
        //
        // We do NOT clear the flag on a timer: on Wayland, libinput delivers scroll
        // events with gaps, and a timer short enough to feel responsive expires
        // inside those gaps — re-arming the highlighter mid-scroll, whose redraw
        // stalls the next frames, so scrolling stutters and stalls. Instead, hover
        // resumes only on *genuine pointer movement*: a motion controller on the
        // ScrolledWindow (whose local coordinates change when the pointer moves but
        // NOT when content scrolls under it) clears the flag. A row sliding under a
        // still pointer is never intent, however long the scroll pauses.
        //
        // The crossing storm only happens when the scroll is *under the pointer*, so
        // we gate suppression on the pointer being inside the scroller. That way a
        // programmatic scroll (keyboard nav, breadcrumb/terminal/map-driven
        // selection) with the pointer elsewhere doesn't suppress hover or clear the
        // cross-modal highlight — the adjustment moves, but it isn't a user scroll.
        let pointer_inside = Rc::new(Cell::new(false));
        if let Some(vadj) = widgets.list_view.vadjustment() {
            let scrolling = self.scrolling.clone();
            let sender = sender.clone();
            let inside = pointer_inside.clone();
            vadj.connect_value_changed(move |_| {
                if !inside.get() {
                    return;
                }
                if !scrolling.replace(true) {
                    let _ = sender.output(ColumnOutput::Hovered(None));
                }
            });
        }
        {
            let scrolling = self.scrolling.clone();
            let last: Cell<Option<(f64, f64)>> = Cell::new(None);
            let motion = gtk::EventControllerMotion::new();
            {
                let inside = pointer_inside.clone();
                motion.connect_enter(move |_, _, _| inside.set(true));
            }
            {
                let inside = pointer_inside.clone();
                motion.connect_leave(move |_| inside.set(false));
            }
            motion.connect_motion(move |_, x, y| {
                // The first event, or a move of ≥0.5px, is genuine pointer movement
                // and ends scroll suppression; sub-pixel jitter doesn't.
                let moved = match last.get() {
                    Some((lx, ly)) => (x - lx).abs() >= 0.5 || (y - ly).abs() >= 0.5,
                    None => true,
                };
                if moved {
                    last.set(Some((x, y)));
                    scrolling.set(false);
                }
            });
            widgets.scroller.add_controller(motion);
        }

        // Double-click / Enter on a file → open it with the default handler. Also
        // cancels a pending single-click rename (this turned out to be a double-click).
        {
            let selection = self.selection.clone();
            let timer = self.rename_timer.clone();
            widgets.list_view.connect_activate(move |_, pos| {
                if let Some(id) = timer.borrow_mut().take() {
                    id.remove();
                }
                if let Some(info) = selection.item(pos).and_downcast::<gio::FileInfo>() {
                    if !crate::util::is_dir(&info) {
                        if let Some(file) = crate::util::file_of(&info) {
                            let _ = gio::AppInfo::launch_default_for_uri(
                                &file.uri(),
                                gio::AppLaunchContext::NONE,
                            );
                        }
                    }
                }
            });
        }

        // Click the empty space below the rows → deselect this column (and let the
        // app collapse its children). A click that lands on a row is left untouched.
        {
            let selection = self.selection.clone();
            let desired = self.desired.clone();
            let cause = self.cause.clone();
            let rows = self.rows.clone();
            let sender = sender.clone();
            let index = self.index.clone();
            let click = gtk::GestureClick::new();
            click.set_button(gtk::gdk::BUTTON_PRIMARY);
            click.connect_pressed(move |gesture, _, x, y| {
                let Some(list_view) = gesture.widget() else { return };
                // Did the click land on a row? Pick the widget under it and see if
                // any of our row boxes is it (or an ancestor of it).
                let on_row = list_view
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|w| rows.borrow().under(&w).is_some());
                if on_row {
                    return;
                }
                // Empty space: cancel any in-progress inline rename (a click here
                // doesn't move focus, so the entry's focus-out cancel won't fire).
                for r in rows.borrow().iter() {
                    if let Some(stack) = name_stack(&r.row) {
                        stack.set_visible_child_name("view");
                    }
                }
                // Clear this column's selection (and the desired re-apply), then
                // have the app collapse the columns to its right. The unselect is
                // marked programmatic so the selection handler doesn't emit a
                // second `Deselected` for it.
                *desired.borrow_mut() = None;
                cause.set(SelectionCause::Programmatic);
                selection.unselect_all();
                cause.set(SelectionCause::User);
                let _ = sender.output(ColumnOutput::Deselected {
                    index: index.current_index(),
                });
            });
            widgets.list_view.add_controller(click);
        }

        // Middle-click a folder → open it in a new tab, behind this one.
        {
            let rows = self.rows.clone();
            let sender = sender.clone();
            let click = gtk::GestureClick::new();
            click.set_button(gtk::gdk::BUTTON_MIDDLE);
            click.connect_released(move |gesture, _, x, y| {
                let Some(list_view) = gesture.widget() else { return };
                let dir = list_view
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .and_then(|w| rows.borrow().under(&w).filter(|r| r.is_dir()).map(|r| r.path.clone()));
                if let Some(dir) = dir {
                    let _ = sender.output(ColumnOutput::OpenInTab(dir));
                }
            });
            widgets.list_view.add_controller(click);
        }

        // Files dropped onto the empty list area land in this column's directory.
        #[cfg(feature = "console")]
        {
            let drop = file_drop_target();
            let same_fs = SameFsCache::default();
            let sender = sender.clone();
            let col_dir = self.dir.clone();
            let (drop_dir, drop_fs) = (col_dir.clone(), same_fs.clone());
            drop.connect_drop(move |target, value, _, _| {
                let Some(out) = dropped_files(target, value, drop_dir.clone(), &drop_fs) else {
                    return false;
                };
                let _ = sender.output(out);
                true
            });
            let (motion_dir, motion_fs) = (col_dir.clone(), same_fs.clone());
            drop.connect_motion(move |target, _, _| hover_action(target, &motion_dir, &motion_fs));
            let enter_fs = same_fs.clone();
            drop.connect_enter(move |target, _, _| hover_action(target, &col_dir, &enter_fs));
            drop.connect_leave(move |_| {
                same_fs.take();
            });
            widgets.list_view.add_controller(drop);
        }

        // Right-click → context menu. If it lands on a row, select that row first
        // (so the menu's selection-actions target it), then pop up the menu with
        // the applicable items (object actions only on a row; Paste only if held).
        #[cfg(feature = "console")]
        {
            let rows = self.rows.clone();
            let selection = self.selection.clone();
            let cause = self.cause.clone();
            let desired = self.desired.clone();
            let held = self.clipboard_held.clone();
            let index = self.index.clone();
            let col_dir = self.dir.clone();
            let context_only = self.context_only.clone();
            let sender = sender.clone();
            let click = gtk::GestureClick::new();
            click.set_button(gtk::gdk::BUTTON_SECONDARY);
            click.connect_pressed(move |gesture, _, x, y| {
                let Some(list_view) = gesture.widget() else { return };
                // The clicked row's path and kind come from the bound listing entry —
                // no filesystem query on the right-click.
                let on_row = list_view.pick(x, y, gtk::PickFlags::DEFAULT).and_then(|w| {
                    rows.borrow().under(&w).map(|r| MenuRow {
                        path: r.path.clone(),
                        is_dir: r.is_dir(),
                        is_file: r.is_regular(),
                        content_type: r
                            .info
                            .attribute_string("standard::fast-content-type")
                            .map(|s| s.to_string()),
                    })
                });
                // What Properties describes: the menu's target set (below), or the
                // column's own directory when the click landed on empty space.
                let mut properties = vec![col_dir.clone()];
                // Target the right-clicked row for the menu. If it's already part
                // of a multi-selection, act on the whole set; otherwise make it the
                // single target — highlighting it *programmatically* so it doesn't
                // navigate (a left-click selection would descend into a directory).
                if let Some(row) = &on_row {
                    let path = &row.path;
                    let set = if selection.selection().size() > 1 {
                        selected_paths(&selection)
                    } else {
                        Vec::new()
                    };
                    let already_in_set = set.contains(path);
                    properties = if already_in_set { set } else { vec![path.clone()] };
                    if !already_in_set {
                        // Exclusive select, even over a multi-selection
                        // (`apply_desired` leaves a set alone): the highlight must
                        // show exactly what the menu's actions will act on.
                        *desired.borrow_mut() = Some(path.clone());
                        cause.set(SelectionCause::Programmatic);
                        select_path(&selection, path);
                        cause.set(SelectionCause::User);
                        *context_only.borrow_mut() = Some(path.clone());
                    }
                    // Always tell the app, a set included: its target may still be
                    // an earlier right-click in another column.
                    let _ = sender.output(ColumnOutput::ContextTarget {
                        index: index.current_index(),
                        paths: properties.clone(),
                    });
                }
                let menu = build_context_menu(on_row, held.get(), &col_dir, properties, &sender);
                menu.set_parent(&list_view);
                menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                menu.popup();
            });
            widgets.list_view.add_controller(click);
        }

        // Selecting an entry drives navigation. We swallow the echo of our own
        // programmatic selection so it doesn't loop back; everything
        // else is treated as the user's intent.
        {
            let sender = sender.clone();
            let index = self.index.clone();
            let desired = self.desired.clone();
            let cause = self.cause.clone();
            let rename_timer = self.rename_timer.clone();
            let context_only = self.context_only.clone();
            self.selection
                .connect_selection_changed(move |selection, _, _| {
                    // The selection moved on: a pending slow-click rename is void.
                    if let Some(id) = rename_timer.borrow_mut().take() {
                        id.remove();
                    }
                    // …and so is a right-click-only selection, once the user moves it.
                    if cause.get() == SelectionCause::User {
                        context_only.borrow_mut().take();
                    }
                    let set = selection.selection();
                    let count = set.size();
                    if count == 0 {
                        // The user emptied the selection (Ctrl-click on the only
                        // selected row): forget `desired`, or the next live refresh
                        // re-selects it, and have the app collapse the columns to
                        // the right — the same as clicking empty space.
                        if cause.get() == SelectionCause::User {
                            *desired.borrow_mut() = None;
                            let _ = sender.output(ColumnOutput::Deselected {
                                index: index.current_index(),
                            });
                        }
                        return;
                    }
                    if count > 1 {
                        // A set to act on (P6) — don't descend, just summarise +
                        // carry the selected paths (so the map can highlight them).
                        let mut paths = Vec::with_capacity(count as usize);
                        for i in 0..count as u32 {
                            if let Some(info) =
                                selection.item(set.nth(i)).and_downcast::<gio::FileInfo>()
                            {
                                if let Some(p) =
                                    crate::util::file_of(&info).and_then(|f| f.path())
                                {
                                    paths.push(p);
                                }
                            }
                        }
                        cause.set(SelectionCause::User);
                        let _ = sender.output(ColumnOutput::MultiSelected {
                            index: index.current_index(),
                            count: count as usize,
                            paths,
                        });
                        return;
                    }

                    let Some(info) = selection.item(set.nth(0)).and_downcast::<gio::FileInfo>()
                    else {
                        return;
                    };
                    let file = crate::util::file_of(&info)
                        .expect("GtkDirectoryList sets the standard::file attribute");
                    let path = file.path();

                    let echo = {
                        let want = desired.borrow();
                        cause.get() == SelectionCause::Programmatic
                            && path.as_deref() == want.as_deref()
                    };
                    if echo {
                        tracing::debug!(?path, "selection echo swallowed (no preview)");
                        return;
                    }

                    *desired.borrow_mut() = path;
                    cause.set(SelectionCause::User);
                    let is_dir = crate::util::is_dir(&info);
                    let _ = sender.output(ColumnOutput::Selected {
                        index: index.current_index(),
                        file,
                        is_dir,
                        size: info.size().max(0) as u64,
                    });
                });
        }

        // The list loads asynchronously and updates live (file monitor), firing
        // items-changed in bursts. Two reactions, each kept O(of the change):
        //
        // - The **header** counts are maintained incrementally on the *filter* model,
        //   below the sort. There a load batch is a pure append (removed == 0), so it
        //   adds its items' contributions in O(added); the full O(n) recount runs
        //   only on a *removal* (a filter toggle or a deletion — rare). Above the
        //   sort, a batch reads as a re-sorted range (removed > 0), which would force
        //   a full recount per batch.
        // - The **reselect** scan is O(n) worst case, so it stays coalesced into a
        //   single idle pass guarded by a flag: a burst schedules it once and the
        //   idle (lower priority than the load I/O) runs after the burst settles.
        // A column opened while search results are showing scrolls its first hit
        // into view once its listing has loaded (one-shot: later reloads don't
        // jump). Nothing is selected in a newly opened column.
        #[cfg(feature = "console")]
        {
            let list_view = widgets.list_view.downgrade();
            let search = self.search.clone();
            let handler = Rc::new(RefCell::new(None));
            let once = handler.clone();
            let settled = move |l: &gtk::DirectoryList| {
                if l.is_loading() {
                    return false;
                }
                let (list_view, search) = (list_view.clone(), search.clone());
                gtk::glib::idle_add_local_once(move || {
                    if let Some(list_view) = list_view.upgrade() {
                        scroll_to_first_hit(&list_view, &search.borrow());
                    }
                });
                true
            };
            if !settled(&self.directory_list) {
                let h = self.directory_list.connect_loading_notify(move |l| {
                    if settled(l) {
                        if let Some(id) = once.borrow_mut().take() {
                            l.disconnect(id);
                        }
                    }
                });
                *handler.borrow_mut() = Some(h);
            }
        }

        let seed = recount_header(&self.filter_model);
        widgets.header.set_text(&header_text(seed));
        {
            let header = widgets.header.clone();
            let counts = Cell::new(seed);
            self.filter_model
                .connect_items_changed(move |model, pos, removed, added| {
                    let mut c = counts.get();
                    if removed > 0 {
                        c = recount_header(model);
                    } else {
                        for i in pos..pos + added {
                            if let Some(info) = model.item(i).and_downcast::<gio::FileInfo>() {
                                add_to_header(&mut c, &info);
                            }
                        }
                    }
                    counts.set(c);
                    header.set_text(&header_text(c));
                });
        }
        {
            let desired = self.desired.clone();
            let cause = self.cause.clone();
            let sender = sender.clone();
            let index = self.index.clone();
            // Weak: the list view holds the selection as its model, so a strong
            // capture here (a handler *on* the selection) would be a cycle.
            let list_view = widgets.list_view.downgrade();
            let pending = Rc::new(Cell::new(false));
            self.selection
                .connect_items_changed(move |model, _, _, _| {
                    if pending.replace(true) {
                        return;
                    }
                    let desired = desired.clone();
                    let cause = cause.clone();
                    let Ok(selection) = model.clone().downcast::<gtk::MultiSelection>() else {
                        return;
                    };
                    let list_view = list_view.clone();
                    let pending = pending.clone();
                    let sender = sender.clone();
                    let index = index.clone();
                    gtk::glib::idle_add_local_once(move || {
                        pending.set(false);
                        // A live re-apply (async load / file monitor) is
                        // programmatic, not a user navigation — swallow its echo,
                        // then revert so the next real click emits.
                        cause.set(SelectionCause::Programmatic);
                        let changed = apply_desired(&selection, &desired);
                        cause.set(SelectionCause::User);
                        // If the re-apply actually (re)selected a row — e.g. a renamed
                        // file reappearing under its new name after the `mv` — scroll
                        // it back into view. A steady-state persistence re-apply
                        // doesn't change the selection, so this won't fire (and won't
                        // fight the user's scroll during an async load).
                        if let (true, Some(list_view)) = (changed, list_view.upgrade()) {
                            scroll_to_selected(&list_view, &selection);
                        }
                        // The selected entry was deleted (here or by another app):
                        // removing a selected item empties the selection without a
                        // selection-changed, so nothing else would tell the app, and
                        // its preview and the columns opened from it would stay. Only
                        // a path gone from disk counts: during a load or re-enumerate
                        // the entry is merely not listed yet, and a rename has already
                        // pointed `desired` at the new name.
                        let gone = selection.selection().size() == 0
                            && desired.borrow().as_deref().is_some_and(crate::util::path_vanished);
                        if gone {
                            *desired.borrow_mut() = None;
                            let _ = sender.output(ColumnOutput::Deselected {
                                index: index.current_index(),
                            });
                        }
                    });
                });
        }

        // Resize handle (right edge): drag to set this column's width; double-click
        // to fit the widest *realised* row: the list's natural width (a label's
        // natural width is its full text even while it ellipsizes), plus the column's
        // own chrome beside the list (the handle and its rule).
        {
            let list_view = widgets.list_view.downgrade();
            wire_resize_handle(&root, &widgets.resize_handle, MIN_WIDTH, MAX_WIDTH, move |root| {
                let list_view = list_view.upgrade()?;
                let natural = list_view.measure(gtk::Orientation::Horizontal, -1).1;
                let chrome = (root.width() - list_view.width()).max(0);
                Some(natural + chrome)
            });
        }

        widgets
    }

    fn update(&mut self, msg: Self::Input, _sender: FactorySender<Self>) {
        match msg {
            ColumnInput::MoveSelection(delta) => {
                let n = self.selection.n_items();
                if n == 0 {
                    return;
                }
                // Move relative to the first selected row; collapse back to a
                // single selection (keyboard nav is single-select).
                let set = self.selection.selection();
                let current = if set.size() == 0 {
                    gtk::INVALID_LIST_POSITION
                } else {
                    set.nth(0)
                };
                let new = if current == gtk::INVALID_LIST_POSITION {
                    0
                } else {
                    (current as i64 + delta as i64).clamp(0, n as i64 - 1) as u32
                };
                self.cause.set(SelectionCause::User);
                self.selection.select_item(new, true);
                if let Some(list_view) = &self.list_view {
                    list_view.scroll_to(new, gtk::ListScrollFlags::empty(), None);
                }
            }
            ColumnInput::Reload => {
                if self.directory_list.file().is_some() {
                    let vadj = self.list_view.as_ref().and_then(|lv| lv.vadjustment());
                    reenumerate(&self.directory_list, &self.dir, vadj);
                }
            }
            ColumnInput::SelectAll => {
                if self.selection.n_items() > 0 {
                    self.cause.set(SelectionCause::User);
                    self.selection.select_all();
                }
            }
            ColumnInput::Find { text, next } => {
                let names: Vec<String> = (0..self.selection.n_items())
                    .map(|i| {
                        self.selection
                            .item(i)
                            .and_downcast::<gio::FileInfo>()
                            .map(|info| info.display_name().to_string())
                            .unwrap_or_default()
                    })
                    .collect();
                let set = self.selection.selection();
                let current = (set.size() > 0).then(|| set.nth(0) as usize);
                // A fresh search starts from the top; "next" from after the match.
                let start = match (next, current) {
                    (true, Some(c)) => c + 1,
                    _ => 0,
                };
                if let Some(pos) = find_match(&names, &text, start) {
                    self.cause.set(SelectionCause::User);
                    self.selection.select_item(pos as u32, true);
                    if let Some(list_view) = &self.list_view {
                        list_view.scroll_to(pos as u32, gtk::ListScrollFlags::empty(), None);
                    }
                }
            }
            ColumnInput::SelectFirst => {
                if self.selection.n_items() > 0 && self.selection.selection().size() == 0 {
                    self.cause.set(SelectionCause::User);
                    self.selection.select_item(0, true);
                }
            }
            ColumnInput::GrabFocus => {
                if let Some(list_view) = &self.list_view {
                    list_view.grab_focus();
                }
            }
            ColumnInput::RefreshFilter => {
                self.filter.changed(gtk::FilterChange::Different);
            }
            #[cfg(feature = "console")]
            ColumnInput::Resort => {
                self.sort_model
                    .set_sorter(Some(&file_sorter(self.sort_mode.get())));
            }
            // Belt-and-suspenders for a *missed* file-monitor event: if the entry
            // count on disk differs from the model's, the monitor may have dropped a
            // change (add or remove). But an event can also arrive a beat *after* the
            // action completes — so checking immediately mistakes that in-flight gap
            // for a drop and re-enumerates needlessly, which (a) double-adds a
            // just-moved file (the queued monitor event then fires against the fresh
            // model) and (b) resets the scroll to top. So *defer* the check: let the
            // event land, and only a genuine miss survives the delay. The count is one
            // `read_dir` (a `getdents`, no per-entry `stat`) on a worker thread,
            // once per column (coalesced), and a no-op when the monitor worked (the
            // common case). The raw `directory_list` count is comparable to
            // `read_dir` (both list all entries; the hidden-files filter sits above).
            // While the model is still loading its count is partial, so the check
            // re-arms instead of comparing — otherwise a big or slow directory under
            // churn would be re-enumerated before it ever finished loading.
            ColumnInput::ReconcileIfStale => {
                if self.reconcile_timer.borrow().is_some() {
                    return; // a check is already pending
                }
                let dir = self.dir.clone();
                let list = self.directory_list.downgrade();
                let vadj = self.list_view.as_ref().and_then(|lv| lv.vadjustment());
                let timer = self.reconcile_timer.clone();
                let sender = _sender.clone();
                let id = gtk::glib::timeout_add_local_once(
                    Duration::from_millis(RECONCILE_DELAY_MS),
                    move || {
                        timer.borrow_mut().take();
                        gtk::glib::spawn_future_local(reconcile_if_stale(dir, list, vadj, sender));
                    },
                );
                *self.reconcile_timer.borrow_mut() = Some(id);
            }
            ColumnInput::SelectChild(path) => {
                *self.desired.borrow_mut() = Some(path);
                // `Programmatic` is a one-shot covering only the synchronous
                // re-selection below (select_item fires selection-changed inline,
                // which the handler swallows). Revert to `User` afterwards so a
                // later genuine click on the same item still emits a navigation —
                // otherwise the flag stuck on `Programmatic` and ate user clicks
                // ("row highlights but no preview").
                self.cause.set(SelectionCause::Programmatic);
                apply_desired(&self.selection, &self.desired);
                self.cause.set(SelectionCause::User);
                // Scroll the selected row into view (e.g. when the selection was
                // driven from the map and the row is below the fold).
                if let Some(list_view) = &self.list_view {
                    scroll_to_selected(list_view, &self.selection);
                }
            }
            ColumnInput::Deselect => {
                // Clear the desired re-apply first so a live refresh doesn't put it
                // back, then unselect. Programmatic so the empty selection isn't
                // echoed as a navigation.
                *self.desired.borrow_mut() = None;
                self.cause.set(SelectionCause::Programmatic);
                self.selection.unselect_all();
                self.cause.set(SelectionCause::User);
            }
            #[cfg(feature = "console")]
            ColumnInput::RefreshSearch => {
                // The shared hits changed — re-apply badges/highlight to realized
                // rows (newly-bound rows already read the hits in `bind`).
                let hits = self.search.borrow();
                for r in self.rows.borrow().iter() {
                    if let Some(badge) = row_badge(&r.row) {
                        apply_search_marks(&r.row, &badge, Some(&r.path), &hits);
                    }
                }
                if let Some(list_view) = &self.list_view {
                    scroll_to_first_hit(list_view, &hits);
                }
            }
            ColumnInput::SetHover(path) => {
                *self.hover.borrow_mut() = path.clone();
                for r in self.rows.borrow().iter() {
                    if Some(r.path.as_path()) == path.as_deref() {
                        r.row.add_css_class("hover-hl");
                    } else {
                        r.row.remove_css_class("hover-hl");
                    }
                }
            }
            #[cfg(feature = "console")]
            ColumnInput::SetCut(paths) => {
                let set: HashSet<PathBuf> = paths.into_iter().collect();
                // Update the currently-realized rows; future binds read `self.cut`.
                for r in self.rows.borrow().iter() {
                    if set.contains(&r.path) {
                        r.row.add_css_class("cut");
                    } else {
                        r.row.remove_css_class("cut");
                    }
                }
                *self.cut.borrow_mut() = set;
            }
            #[cfg(feature = "console")]
            ColumnInput::RenameSelected => {
                let Some(path) = selected_path(&self.selection) else {
                    return;
                };
                // Bring it into view, then flip its name slot to the edit entry.
                if let Some(list_view) = &self.list_view {
                    scroll_to_selected(list_view, &self.selection);
                }
                let row = self.rows.borrow().row_for(&path);
                if let Some(row) = row {
                    begin_edit(&row);
                }
            }
            #[cfg(feature = "console")]
            ColumnInput::RenamePath(path) => {
                // The row may not exist yet (a just-created folder arrives via the
                // monitor) — start now if it's here, else let `bind` start it.
                let row = self.rows.borrow().row_for(&path);
                if let Some(row) = row {
                    begin_edit(&row);
                } else {
                    *self.pending_rename.borrow_mut() = Some(path);
                }
            }
        }
    }

    /// The column is closing (popped off the stack): stop everything that would
    /// outlive it. The directory model stops monitoring and enumerating, our own
    /// monitor is cancelled, pending timers are removed, the list view drops its
    /// model and factory, and the row registry is cleared. In debug builds a
    /// tripwire then checks, a moment later, that the model and list view were
    /// actually freed — a capture cycle that keeps either alive shows up as a
    /// warning.
    fn shutdown(&mut self, widgets: &mut Self::Widgets, _output: relm4::Sender<Self::Output>) {
        #[cfg(debug_assertions)]
        let tripwire = LeakTripwire::arm(self, widgets);

        for timer in [&self.rename_timer, &self.reconcile_timer, &self.spring_timer] {
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
        }
        if let Some(monitor) = self._dir_monitor.take() {
            monitor.cancel();
        }
        self.directory_list.set_monitored(false);
        self.directory_list.set_file(None::<&gio::File>);
        // A context menu still open (or closed but not yet unparented) is a child of
        // the list view; detach it now, while the list view exists.
        let mut child = widgets.list_view.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.is::<gtk::Popover>() {
                widget.unparent();
            }
        }
        widgets.list_view.set_model(None::<&gtk::SelectionModel>);
        widgets.list_view.set_factory(None::<&gtk::ListItemFactory>);
        self.rows.borrow_mut().clear();
        self.list_view = None;

        #[cfg(debug_assertions)]
        tripwire.check_later();
    }
}

/// Debug-only check that a closed column is really freed: weak references to its
/// directory model and list view, upgraded a second after `shutdown`. A survivor
/// means a strong capture cycle somewhere in the column's closures (the list view
/// owns the selection chain, the rows' factory and the column's controllers).
#[cfg(debug_assertions)]
struct LeakTripwire {
    dir: PathBuf,
    model: gtk::glib::WeakRef<gtk::DirectoryList>,
    list_view: gtk::glib::WeakRef<gtk::ListView>,
}

#[cfg(debug_assertions)]
impl LeakTripwire {
    fn arm(column: &Column, widgets: &ColumnWidgets) -> Self {
        LeakTripwire {
            dir: column.dir.clone(),
            model: column.directory_list.downgrade(),
            list_view: widgets.list_view.downgrade(),
        }
    }

    fn check_later(self) {
        gtk::glib::timeout_add_local_once(Duration::from_secs(1), move || {
            let model = self.model.upgrade().is_some();
            let list_view = self.list_view.upgrade().is_some();
            if model || list_view {
                tracing::warn!(dir = ?self.dir, model, list_view, "closed column leaked");
            } else {
                tracing::debug!(dir = ?self.dir, "closed column freed");
            }
        });
    }
}

/// One realised row: its widget, the listing entry it is bound to, and its pending
/// thumbnail request (dropped — withdrawn — when the row is unbound).
#[derive(Debug)]
struct BoundRow {
    path: PathBuf,
    // Read by the console-only drop target, context menu and thumbnail toggle.
    #[cfg_attr(not(feature = "console"), allow(dead_code))]
    info: gio::FileInfo,
    row: gtk::Box,
    // Never read: held for its `Drop`, which withdraws the request (the thumbnail
    // toggle replaces it).
    _thumb: Option<crate::thumbnails::Ticket>,
}

#[cfg_attr(not(feature = "console"), allow(dead_code))]
impl BoundRow {
    /// A directory, or a working symlink to one (see `util::is_dir`).
    fn is_dir(&self) -> bool {
        crate::util::is_dir(&self.info)
    }

    /// A regular file (following a working symlink) — what Open/Open With act on.
    fn is_regular(&self) -> bool {
        self.info.file_type() == gio::FileType::Regular
    }
}

/// The currently-bound rows, kept in step by the factory's bind/unbind. Closures
/// that start from a row widget (or a widget picked under the pointer) look up its
/// file here, and per-path updates (hover, cut, search marks) walk it — only the
/// realised rows, never the whole model.
#[derive(Debug, Default)]
struct RowRegistry(Vec<BoundRow>);

/// Shared between the column and its row/controller closures.
type SharedRows = Rc<RefCell<RowRegistry>>;

impl RowRegistry {
    fn bind(
        &mut self,
        path: PathBuf,
        info: gio::FileInfo,
        row: &gtk::Box,
        thumb: Option<crate::thumbnails::Ticket>,
    ) {
        self.unbind(row);
        self.0.push(BoundRow {
            path,
            info,
            row: row.clone(),
            _thumb: thumb,
        });
    }

    fn unbind(&mut self, row: &gtk::Box) {
        self.0.retain(|r| r.row != *row);
    }

    fn clear(&mut self) {
        self.0.clear();
    }

    fn iter(&self) -> impl Iterator<Item = &BoundRow> {
        self.0.iter()
    }

    fn of_row(&self, row: &gtk::Box) -> Option<&BoundRow> {
        self.0.iter().find(|r| r.row == *row)
    }

    fn path_of(&self, row: &gtk::Box) -> Option<PathBuf> {
        self.of_row(row).map(|r| r.path.clone())
    }

    #[cfg_attr(not(feature = "console"), allow(dead_code))]
    fn row_for(&self, path: &Path) -> Option<gtk::Box> {
        self.0.iter().find(|r| r.path == path).map(|r| r.row.clone())
    }

    /// The row a picked widget belongs to (the row itself or a descendant).
    fn under(&self, picked: &gtk::Widget) -> Option<&BoundRow> {
        self.0
            .iter()
            .find(|r| r.row.upcast_ref::<gtk::Widget>() == picked || picked.is_ancestor(&r.row))
    }
}

/// The deferred body of `ReconcileIfStale`: count the directory's entries on a
/// worker thread, and re-enumerate the model only if it has finished loading and
/// its count still disagrees. A model still loading re-arms the check (via
/// `sender`) rather than being judged on a partial count. A closed column (its
/// model gone, or detached by `shutdown`) is left alone.
async fn reconcile_if_stale(
    dir: PathBuf,
    list: gtk::glib::WeakRef<gtk::DirectoryList>,
    vadj: Option<gtk::Adjustment>,
    sender: FactorySender<Column>,
) {
    match list.upgrade().filter(|l| l.file().is_some()) {
        None => return,
        Some(l) if l.is_loading() => {
            sender.input(ColumnInput::ReconcileIfStale);
            return;
        }
        Some(_) => {}
    }
    let count_dir = dir.clone();
    let on_disk = gio::spawn_blocking(move || std::fs::read_dir(&count_dir).map(|it| it.count()).ok())
        .await
        .ok()
        .flatten();
    let Some(list) = list.upgrade().filter(|l| l.file().is_some()) else {
        return;
    };
    if list.is_loading() {
        sender.input(ColumnInput::ReconcileIfStale);
        return;
    }
    let in_model = list.n_items() as usize;
    tracing::debug!(?dir, ?on_disk, in_model, "reconcile check");
    if on_disk.is_none_or(|n| n == in_model) {
        return; // the monitor caught up — no genuine miss (or the dir is unreadable)
    }
    // A genuine miss: re-enumerate.
    reenumerate(&list, &dir, vadj);
}

/// Re-read `dir` into `list` from scratch, keeping the vertical scroll: it is
/// restored once the async reload settles (a one-shot on `loading`). The selection
/// comes back through `desired`, as after any refresh.
fn reenumerate(list: &gtk::DirectoryList, dir: &Path, vadj: Option<gtk::Adjustment>) {
    if let Some(vadj) = vadj {
        let keep = vadj.value();
        let handler = Rc::new(RefCell::new(None));
        let handler2 = handler.clone();
        let h = list.connect_loading_notify(move |l| {
            if l.is_loading() {
                return;
            }
            // Defer the restore to idle: when `loading` flips false the ListView may
            // not have re-laid-out yet, so `vadj.upper()` can still be stale and the
            // clamp would undershoot. One idle tick later the extent is settled.
            let vadj = vadj.clone();
            gtk::glib::idle_add_local_once(move || {
                let max = (vadj.upper() - vadj.page_size()).max(0.0);
                vadj.set_value(keep.min(max));
            });
            if let Some(id) = handler2.borrow_mut().take() {
                l.disconnect(id);
            }
        });
        *handler.borrow_mut() = Some(h);
    }
    let file = gio::File::for_path(dir);
    list.set_file(None::<&gio::File>);
    list.set_file(Some(&file));
}

/// Make `handle` (a thin box on `root`'s right edge) resize `root`: a drag sets
/// `root`'s width request to the pointer's distance from its left edge, and a
/// double-click sets the width `fit` returns. Both clamp to `[min, max]`. Shared by
/// the columns and the preview column, so both resize alike.
///
/// The drag reads the pointer in the root's frame, whose left edge doesn't move.
/// Reading it in the *handle's* own frame (as a raw drag offset does) is unstable:
/// the handle travels right as the column widens, so the offset feeds back — width
/// tracks only half the pointer motion (the "rubber-band" feel) and the columns to
/// the right vibrate. Root and handle are captured weakly: the controllers live on
/// the handle inside the root, so strong captures would keep a closed column alive.
///
/// Two guards keep a double-click's fit from being undone by the drag that every
/// press also starts. Resizing begins only once the pointer has moved past the drag
/// threshold, measured in the root's frame: when the fit moves the handle out from
/// under a still pointer, GTK reports a motion whose handle-relative offset is the
/// whole jump (660 px in one log). And the press that fits disarms the drag until
/// its release: the columns pane may scroll to keep the widened column in view,
/// which moves the root too.
pub(crate) fn wire_resize_handle(
    root: &gtk::Box,
    handle: &gtk::Box,
    min: i32,
    max: i32,
    fit: impl Fn(&gtk::Box) -> Option<i32> + 'static,
) {
    handle.set_cursor_from_name(Some("col-resize"));
    let pointer_x = |g: &gtk::GestureDrag, root: &gtk::Box, x: f64| {
        let handle = g.widget()?;
        let p = gtk::graphene::Point::new(x as f32, 0.0);
        handle.compute_point(root, &p).map(|p| f64::from(p.x()))
    };
    // Pointer x in the root's frame at the press; `None` while disarmed.
    let start = Rc::new(Cell::new(None::<f64>));
    let dragging = Rc::new(Cell::new(false));
    let fitted = Rc::new(Cell::new(false));
    let drag = gtk::GestureDrag::new();
    {
        let (root, start, dragging) = (root.downgrade(), start.clone(), dragging.clone());
        drag.connect_drag_begin(move |g, x, _| {
            dragging.set(false);
            start.set(root.upgrade().and_then(|root| pointer_x(g, &root, x)));
        });
    }
    {
        let fitted = fitted.clone();
        drag.connect_drag_end(move |_, _, _| fitted.set(false));
    }
    {
        let fitted = fitted.clone();
        drag.connect_cancel(move |_, _| fitted.set(false));
    }
    {
        let (root, fitted) = (root.downgrade(), fitted.clone());
        drag.connect_drag_update(move |g, _, dy| {
            let Some(root) = root.upgrade() else {
                return;
            };
            let (Some(from), Some((x, _))) = (start.get(), g.point(None)) else {
                return;
            };
            let Some(x) = pointer_x(g, &root, x) else {
                return;
            };
            if fitted.get() {
                return;
            }
            if !dragging.get() {
                let threshold = root.settings().gtk_dnd_drag_threshold().max(1) as f64;
                if (x - from).hypot(dy) < threshold {
                    return;
                }
                dragging.set(true);
                tracing::debug!(moved = x - from, dy, threshold, "column resize: drag started");
            }
            root.set_width_request((x as i32).clamp(min, max));
        });
    }
    handle.add_controller(drag);

    let click = gtk::GestureClick::new();
    let root = root.downgrade();
    click.connect_pressed(move |_, n, _, _| {
        let Some(root) = root.upgrade() else {
            return;
        };
        if n == 2 {
            if let Some(width) = fit(&root) {
                fitted.set(true);
                let width = width.clamp(min, max);
                tracing::debug!(from = root.width(), to = width, "column resize: fit");
                root.set_width_request(width);
            }
        }
    });
    handle.add_controller(click);
}

/// What the context menu knows about the right-clicked row, read from its listing
/// entry (no filesystem query on the right-click).
#[cfg(feature = "console")]
struct MenuRow {
    path: PathBuf,
    is_dir: bool,
    is_file: bool,
    /// The cheap, name-based `fast-content-type`, for Open With's app list.
    content_type: Option<String>,
}

/// A menu label with GTK's mnemonic underscores escaped, for text we don't control
/// (app and template names).
#[cfg(feature = "console")]
fn menu_label(text: &str) -> String {
    text.replace('_', "__")
}

/// Build the right-click menu as a native `GtkPopoverMenu`, laid out in GNOME
/// Files' sections and order, with each item's shortcut shown. On a row (or a
/// multi-selection containing it): open (Extract, Open With, Scripts ▸) → cut/copy
/// → file actions → folder extras → Properties. On empty space: create (New Folder,
/// New Document ▸, Open in Terminal) → Paste, Select All → Empty Trash… (in the
/// Trash) → Properties.
///
/// `properties` is what Properties describes (the target set, or the column's
/// directory). The only I/O is listing the templates folder for New Document and
/// the scripts folder for Scripts, the MIME database lookup for Open With, and —
/// for a file whose name gives no type — sniffing that one file.
#[cfg(feature = "console")]
fn build_context_menu(
    row: Option<MenuRow>,
    can_paste: bool,
    dir: &Path,
    properties: Vec<PathBuf>,
    sender: &relm4::factory::FactorySender<Column>,
) -> gtk::PopoverMenu {
    use gio::prelude::AppInfoExt;
    let group = gio::SimpleActionGroup::new();
    // An action that emits a `Menu` output with `target` as its `dir`.
    let add_output = |name: &str, action: MenuAction, target: PathBuf| {
        let a = gio::SimpleAction::new(name, None);
        let s = sender.clone();
        a.connect_activate(move |_, _| {
            let _ = s.output(ColumnOutput::Menu {
                action: action.clone(),
                dir: target.clone(),
            });
        });
        group.add_action(&a);
    };
    let add_fn = |name: &str, f: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| f());
        group.add_action(&a);
    };
    let item = |section: &gio::Menu, label: &str, action: &str, accel: Option<&str>| {
        let it = gio::MenuItem::new(Some(label), Some(&format!("ctx.{action}")));
        if let Some(accel) = accel {
            it.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        section.append_item(&it);
    };
    // In the Trash, ordinary file actions would orphan items from their
    // `.trashinfo` (the app refuses them), so the menu leaves them out: at its top
    // level the file actions become Restore and Delete From Trash; inside a trashed
    // folder there are none.
    let trash_top = dir == crate::actions::home_trash_files().as_path();
    let trash_tree = crate::actions::in_trash_tree(dir);
    let here = dir.to_path_buf();
    let menu = gio::Menu::new();

    if let Some(row) = row {
        // A multi-selection containing the row: the set is the target, and the
        // single-item entries (open, rename, folder extras) drop out.
        let single = properties.len() <= 1;

        let open = gio::Menu::new();
        let archive = row.is_file
            && row
                .path
                .file_name()
                .is_some_and(|n| crate::actions::archive_stem(&n.to_string_lossy()).is_some());
        if single && archive {
            add_output("extract", MenuAction::Extract, row.path.clone());
            item(&open, "Extract", "extract", None);
        }
        if single && row.is_dir {
            let s = sender.clone();
            let dir = row.path.clone();
            add_fn(
                "open-in-tab",
                Box::new(move || {
                    let _ = s.output(ColumnOutput::OpenInTab(dir.clone()));
                }),
            );
            item(&open, "Open in New Tab", "open-in-tab", None);
        }
        if single && row.is_file {
            let gfile = gio::File::for_path(&row.path);
            // The name-based type, unless the name says nothing (no or an unknown
            // extension): then sniff this one file, so a script or an extensionless
            // text file still lists its apps.
            let ct = row
                .content_type
                .clone()
                .filter(|ct| ct != "application/octet-stream")
                .or_else(|| {
                    gfile
                        .query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                        .ok()
                        .and_then(|i| i.content_type())
                        .map(|s| s.to_string())
                })
                .unwrap_or_else(|| "application/octet-stream".into());
            let default = gio::AppInfo::default_for_type(&ct, false);
            {
                let uri = gfile.uri();
                add_fn(
                    "open",
                    Box::new(move || {
                        let _ = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE);
                    }),
                );
            }
            let open_label = match &default {
                Some(app) => format!("Open With {}", menu_label(&app.display_name())),
                None => "Open".to_string(),
            };
            item(&open, &open_label, "open", Some("Return"));
            let apps = gio::AppInfo::all_for_type(&ct);
            if !apps.is_empty() {
                let launch = gio::SimpleAction::new("open-with", Some(gtk::glib::VariantTy::UINT32));
                let list = apps.clone();
                launch.connect_activate(move |_, param| {
                    let Some(app) = param.and_then(|p| p.get::<u32>()).and_then(|i| list.get(i as usize)) else {
                        return;
                    };
                    let _ = app.launch(std::slice::from_ref(&gfile), gio::AppLaunchContext::NONE);
                });
                group.add_action(&launch);
                let sub = gio::Menu::new();
                for (i, app) in apps.iter().enumerate() {
                    let it = gio::MenuItem::new(Some(&menu_label(&app.display_name())), None);
                    it.set_action_and_target_value(Some("ctx.open-with"), Some(&(i as u32).to_variant()));
                    sub.append_item(&it);
                }
                open.append_submenu(Some("Open With"), &sub);
            }
        }
        if !trash_tree {
            if let Some(scripts) = scripts_menu(&group, sender, dir) {
                open.append_submenu(Some("Scripts"), &scripts);
            }
        }
        if open.n_items() > 0 {
            menu.append_section(None, &open);
        }

        let move_copy = gio::Menu::new();
        if !trash_tree {
            add_output("cut", MenuAction::Cut, here.clone());
            item(&move_copy, "Cut", "cut", Some("<Control>x"));
        }
        add_output("copy", MenuAction::Copy, here.clone());
        item(&move_copy, "Copy", "copy", Some("<Control>c"));
        menu.append_section(None, &move_copy);

        let actions = gio::Menu::new();
        add_output("trash", MenuAction::Trash, here.clone());
        if trash_top {
            add_output("restore", MenuAction::Restore, here.clone());
            item(&actions, "Restore From Trash", "restore", None);
            item(&actions, "Delete From Trash…", "trash", Some("Delete"));
        } else if !trash_tree {
            if single {
                add_output("rename", MenuAction::Rename, here.clone());
                item(&actions, "Rename…", "rename", Some("F2"));
            }
            if single && row.is_dir && can_paste {
                add_output("paste-into", MenuAction::PasteInto, row.path.clone());
                item(&actions, "Paste Into Folder", "paste-into", None);
            }
            add_output("compress", MenuAction::Compress, here.clone());
            item(&actions, "Compress", "compress", None);
            item(&actions, "Move to Trash", "trash", Some("Delete"));
            add_output("delete-permanently", MenuAction::DeletePermanently, here.clone());
            item(&actions, "Delete Permanently…", "delete-permanently", Some("<Shift>Delete"));
        }
        if actions.n_items() > 0 {
            menu.append_section(None, &actions);
        }

        if single && row.is_dir {
            let extras = gio::Menu::new();
            let target = row.path.clone();
            add_fn("open-terminal", Box::new(move || open_terminal_in(&target)));
            item(&extras, "Open in Terminal", "open-terminal", None);
            if !trash_tree {
                add_output("add-favourite", MenuAction::AddFavourite, row.path.clone());
                item(&extras, "Add to Favourites", "add-favourite", None);
            }
            menu.append_section(None, &extras);
        }
    } else {
        let create = gio::Menu::new();
        if !trash_tree {
            add_output("new-folder", MenuAction::NewFolder, here.clone());
            item(&create, "New Folder…", "new-folder", Some("<Control><Shift>n"));
            if let Some(templates) = templates_menu(&group, sender, dir) {
                create.append_submenu(Some("New Document"), &templates);
            }
        }
        {
            let target = here.clone();
            add_fn("open-terminal", Box::new(move || open_terminal_in(&target)));
        }
        item(&create, "Open in Terminal", "open-terminal", None);
        menu.append_section(None, &create);

        let edit = gio::Menu::new();
        if can_paste && !trash_tree {
            add_output("paste", MenuAction::Paste, here.clone());
            item(&edit, "Paste", "paste", Some("<Control>v"));
        }
        add_output("select-all", MenuAction::SelectAll, here.clone());
        item(&edit, "Select All", "select-all", Some("<Control>a"));
        menu.append_section(None, &edit);

        if trash_top {
            let trash = gio::Menu::new();
            add_output("empty-trash", MenuAction::EmptyTrash, here.clone());
            item(&trash, "Empty Trash…", "empty-trash", None);
            menu.append_section(None, &trash);
        }
    }

    let props = gio::Menu::new();
    {
        let s = sender.clone();
        add_fn(
            "properties",
            Box::new(move || {
                let _ = s.output(ColumnOutput::ShowProperties(properties.clone()));
            }),
        );
    }
    item(&props, "Properties", "properties", Some("<Alt>Return"));
    menu.append_section(None, &props);

    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.insert_action_group("ctx", Some(&group));
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    // Unparent once closed, so menus built per right-click don't pile up as hidden
    // children of the list view. Deferred: `closed` fires inside the activated
    // item's handler, which shouldn't have its popover torn down underneath it.
    popover.connect_closed(|pop| {
        let pop = pop.clone();
        gtk::glib::idle_add_local_once(move || pop.unparent());
    });
    // A popover is re-sized only when its parent calls `present` from its own
    // allocation, which `GtkListView` doesn't. The menu's content measures taller
    // once shown than at popup (198 px against 172 px allocated, on Broadway), which
    // left the last item clipped behind a scrollbar. For its first half second open
    // (the growth comes after popup), re-present it whenever its content is short
    // of its natural height; then stop, as on close.
    let frames = std::cell::Cell::new(0u32);
    popover.add_tick_callback(move |pop, _| {
        let Some(content) = pop.child().filter(|_| pop.is_visible()) else {
            return gtk::glib::ControlFlow::Break;
        };
        frames.set(frames.get() + 1);
        let natural = content.measure(gtk::Orientation::Vertical, content.width()).1;
        if content.height() < natural {
            pop.present();
        } else if frames.get() > 30 {
            return gtk::glib::ControlFlow::Break;
        }
        gtk::glib::ControlFlow::Continue
    });
    popover
}

/// Open the user's terminal in `dir` — a leaf launch like Open, so it spawns here
/// instead of routing through the action path.
#[cfg(feature = "console")]
fn open_terminal_in(dir: &Path) {
    if let Err(e) = crate::util::open_terminal(dir) {
        tracing::warn!(?dir, "open terminal: {e}");
    }
}

/// New Document's submenu: the files in the user's templates folder
/// (`XDG_TEMPLATES_DIR`), labelled without their extension, with sub-folders as
/// submenus, as GNOME Files lists them. Each item copies its template into `dir`.
/// `None` – no New Document item, as in Files – when the folder is unset, is the
/// home folder, or holds no templates.
#[cfg(feature = "console")]
fn templates_menu(
    group: &gio::SimpleActionGroup,
    sender: &relm4::factory::FactorySender<Column>,
    dir: &Path,
) -> Option<gio::Menu> {
    let root = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Templates)?;
    if root == gtk::glib::home_dir() {
        return None;
    }
    let templates = crate::util::list_templates(&root, 3);
    if templates.is_empty() {
        return None;
    }
    add_path_action(group, sender, dir, "new-document", MenuAction::NewDocument);
    let menu = gio::Menu::new();
    fill_file_menu(&menu, &templates, "ctx.new-document");
    Some(menu)
}

/// Scripts' submenu: the executable files in Files' scripts folder, with
/// sub-folders as submenus, then Open Scripts Folder, as GNOME Files lists them.
/// Each item runs its script on the selection in `dir`. `None` – no Scripts item,
/// as in Files – when the folder holds no scripts.
#[cfg(feature = "console")]
fn scripts_menu(
    group: &gio::SimpleActionGroup,
    sender: &relm4::factory::FactorySender<Column>,
    dir: &Path,
) -> Option<gio::Menu> {
    let root = crate::util::scripts_dir();
    let scripts = crate::util::list_scripts(&root, 3);
    if scripts.is_empty() {
        return None;
    }
    add_path_action(group, sender, dir, "run-script", MenuAction::RunScript);
    let list = gio::Menu::new();
    fill_file_menu(&list, &scripts, "ctx.run-script");
    let folder = gio::Menu::new();
    {
        let action = gio::SimpleAction::new("open-scripts-folder", None);
        let s = sender.clone();
        action.connect_activate(move |_, _| {
            let _ = s.output(ColumnOutput::Menu { action: MenuAction::GoTo, dir: root.clone() });
        });
        group.add_action(&action);
    }
    folder.append(Some("Open Scripts Folder"), Some("ctx.open-scripts-folder"));
    let menu = gio::Menu::new();
    menu.append_section(None, &list);
    menu.append_section(None, &folder);
    Some(menu)
}

/// Add action `name` to `group`, taking a file path as its target and emitting
/// `make(path)` as a menu action on `dir`.
#[cfg(feature = "console")]
fn add_path_action(
    group: &gio::SimpleActionGroup,
    sender: &relm4::factory::FactorySender<Column>,
    dir: &Path,
    name: &str,
    make: fn(PathBuf) -> MenuAction,
) {
    use std::os::unix::ffi::OsStringExt;
    // The path travels as bytes, so a name that isn't valid UTF-8 survives.
    let action = gio::SimpleAction::new(name, Some(gtk::glib::VariantTy::BYTE_STRING));
    let (s, dir) = (sender.clone(), dir.to_path_buf());
    action.connect_activate(move |_, param| {
        if let Some(bytes) = param.and_then(|p| p.get::<Vec<u8>>()) {
            let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
            let _ = s.output(ColumnOutput::Menu { action: make(path), dir: dir.clone() });
        }
    });
    group.add_action(&action);
}

/// Mirror a folder listing into `menu`: each file an item activating `action`
/// with its path, each sub-folder a submenu.
#[cfg(feature = "console")]
fn fill_file_menu(menu: &gio::Menu, entries: &[crate::util::MenuFile], action: &str) {
    for entry in entries {
        match entry {
            crate::util::MenuFile::File { label, path } => {
                let it = gio::MenuItem::new(Some(&menu_label(label)), None);
                use std::os::unix::ffi::OsStrExt;
                let bytes = path.as_os_str().as_bytes().to_variant();
                it.set_action_and_target_value(Some(action), Some(&bytes));
                menu.append_item(&it);
            }
            crate::util::MenuFile::Folder { label, entries } => {
                let sub = gio::Menu::new();
                fill_file_menu(&sub, entries, action);
                menu.append_submenu(Some(&menu_label(label)), &sub);
            }
        }
    }
}

/// A bound row's child widgets, in the layout order `setup` builds them: icon ·
/// name stack (label↔entry) · lock · badge · arrow. The positional sibling-walk
/// lives **here only** — `bind`, `name_stack`, and `row_badge` all read the row
/// back through this, so reordering a row child is a one-line change here instead
/// of three silent breakages elsewhere.
struct RowWidgets {
    icon: gtk::Image,
    name_stack: gtk::Stack,
    lock: gtk::Image,
    badge: gtk::Label,
    arrow: gtk::Image,
}

fn row_widgets(row: &gtk::Box) -> Option<RowWidgets> {
    let icon = row.first_child().and_downcast::<gtk::Image>()?;
    let name_stack = icon.next_sibling().and_downcast::<gtk::Stack>()?;
    let lock = name_stack.next_sibling().and_downcast::<gtk::Image>()?;
    let badge = lock.next_sibling().and_downcast::<gtk::Label>()?;
    let arrow = badge.next_sibling().and_downcast::<gtk::Image>()?;
    Some(RowWidgets {
        icon,
        name_stack,
        lock,
        badge,
        arrow,
    })
}

/// The name slot (label↔entry stack) of a row. Reads through [`row_widgets`] so the
/// layout assumption stays in one place.
fn name_stack(row: &gtk::Box) -> Option<gtk::Stack> {
    row_widgets(row).map(|w| w.name_stack)
}

/// The name an inline rename commits, or `None` when there is nothing to do.
/// `original` is the text the edit started from — the row's *display* name — so
/// pressing Enter on an untouched entry is a no-op even for a name with
/// surrounding spaces, or one that isn't valid UTF-8 (whose display name differs
/// from its on-disk bytes). An edited name is trimmed, and must stay a single
/// path component: not empty, `.` or `..`, and free of `/` and NUL.
#[cfg(feature = "console")]
fn rename_target(original: &str, typed: &str) -> Option<String> {
    if typed == original {
        return None;
    }
    let name = typed.trim();
    let invalid = name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']);
    (!invalid && name != original).then(|| name.to_string())
}

/// Flip a row's name slot to its edit entry, focused, with the name stem
/// pre-selected (so a quick retype replaces the name but keeps the extension).
fn begin_edit(row: &gtk::Box) {
    let Some(stack) = name_stack(row) else {
        return;
    };
    let (Some(label), Some(entry)) = (
        stack.child_by_name("view").and_downcast::<gtk::Label>(),
        stack.child_by_name("edit").and_downcast::<gtk::Entry>(),
    ) else {
        return;
    };
    let name = label.label().to_string();
    entry.set_text(&name);
    stack.set_visible_child_name("edit");
    entry.grab_focus();
    // Select the stem (everything before the last dot), keeping the extension. NB
    // `select_region` counts *characters*, but `rfind` returns a *byte* index — so
    // convert, or a non-ASCII char before the dot overruns the selection into the
    // suffix.
    let stem_end = match name.rfind('.').filter(|&i| i > 0) {
        Some(byte) => name[..byte].chars().count(),
        None => name.chars().count(),
    };
    entry.select_region(0, stem_end as i32);
}

/// The position of the first name matching `text` at or after `start` (wrapping):
/// a case-insensitive prefix match wins over a substring match anywhere.
fn find_match(names: &[String], text: &str, start: usize) -> Option<usize> {
    let needle = text.to_lowercase();
    if needle.is_empty() || names.is_empty() {
        return None;
    }
    let order = || (0..names.len()).map(|i| (start + i) % names.len());
    let lower: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
    order()
        .find(|&i| lower[i].starts_with(&needle))
        .or_else(|| order().find(|&i| lower[i].contains(&needle)))
}

/// Re-select the desired path if the model no longer has it selected. The
/// selection-changed handler decides whether that re-selection emits (user
/// `desired`) or is swallowed (programmatic `desired`), based on `cause`.
/// Returns whether it *changed* the selection (selected a row that wasn't
/// selected) — so a caller can scroll the newly-selected row into view without
/// firing on a no-op steady-state re-apply.
fn apply_desired(selection: &gtk::MultiSelection, desired: &Rc<RefCell<Option<PathBuf>>>) -> bool {
    // Don't clobber an active multi-selection on a live refresh.
    if selection.selection().size() > 1 {
        return false;
    }
    let Some(want) = desired.borrow().clone() else {
        return false;
    };
    if selected_path(selection).as_deref() == Some(want.as_path()) {
        return false;
    }
    select_path(selection, &want)
}

/// Exclusively select the row whose path is `want` (unselecting the rest), returning
/// whether a matching row was found. An O(n) scan over the model, so it's for the cold
/// path only — a desired re-apply or a spring-load open, never per-frame.
fn select_path(selection: &gtk::MultiSelection, want: &Path) -> bool {
    for i in 0..selection.n_items() {
        if path_at(selection, i).as_deref() == Some(want) {
            selection.select_item(i, true);
            return true;
        }
    }
    false
}

/// The path of the model row at `pos`.
fn path_at(selection: &gtk::MultiSelection, pos: u32) -> Option<PathBuf> {
    selection
        .item(pos)
        .and_downcast::<gio::FileInfo>()
        .and_then(|info| crate::util::file_of(&info))
        .and_then(|file| file.path())
}

fn selected_path(selection: &gtk::MultiSelection) -> Option<PathBuf> {
    let set = selection.selection();
    if set.size() == 0 {
        return None;
    }
    path_at(selection, set.nth(0))
}

/// Scroll the first selected row into view, if there is one — a no-op on an empty or
/// invalid selection. Used wherever a programmatic (re)selection needs its row on
/// screen (map/result-driven select, a renamed file reappearing, rename-in-place).
fn scroll_to_selected(list_view: &gtk::ListView, selection: &gtk::MultiSelection) {
    let set = selection.selection();
    if set.size() == 0 {
        return;
    }
    let pos = set.nth(0);
    if pos != gtk::INVALID_LIST_POSITION {
        list_view.scroll_to(pos, gtk::ListScrollFlags::empty(), None);
    }
}

/// Scroll the column's first search hit – a matching file or a folder holding
/// matches – into view, in list order. Only when nothing in the column is
/// selected: a selection is the column's place in the path and stays on screen.
/// `scroll_to` moves the least it can, so a hit already visible stays put.
#[cfg(feature = "console")]
fn scroll_to_first_hit(list_view: &gtk::ListView, hits: &SearchHits) {
    if hits.matches.is_empty() {
        return;
    }
    let Some(selection) = list_view.model().and_downcast::<gtk::MultiSelection>() else {
        return;
    };
    if selection.selection().size() > 0 {
        return;
    }
    let first = (0..selection.n_items()).find(|&i| {
        path_at(&selection, i).is_some_and(|p| hits.matches.contains(&p) || hits.subtree.contains_key(&p))
    });
    if let Some(pos) = first {
        list_view.scroll_to(pos, gtk::ListScrollFlags::empty(), None);
    }
}

/// A drop target for dragged-in files. It accepts only a `gdk::FileList`
/// (`text/uri-list` or a portal file transfer), so dragged text – even text that
/// names paths – is never taken for files. It preloads the list while hovering, so
/// the offered action can depend on where the files live.
#[cfg(feature = "console")]
fn file_drop_target() -> gtk::DropTarget {
    let drop = gtk::DropTarget::new(
        gtk::gdk::FileList::static_type(),
        gtk::gdk::DragAction::MOVE | gtk::gdk::DragAction::COPY,
    );
    drop.set_preload(true);
    drop
}

/// Whether the hovering drag's files share a filesystem with a drop destination,
/// remembered for the hover (motion fires on every pointer move) and keyed by the
/// destination, since a recycled row can change what it names.
#[cfg(feature = "console")]
type SameFsCache = Rc<RefCell<Option<(PathBuf, bool)>>>;

/// Whether the dragged files share `dest`'s filesystem; `None` until the file list
/// has loaded. A drag from this app is read straight from its content, so the
/// first hover already knows; another app's list arrives via the preload. A list
/// naming anything non-local counts as another filesystem.
#[cfg(feature = "console")]
fn drag_same_fs(target: &gtk::DropTarget, dest: &Path, cache: &SameFsCache) -> Option<bool> {
    if let Some((cached, same)) = &*cache.borrow() {
        if cached == dest {
            return Some(*same);
        }
    }
    let list_type = gtk::gdk::FileList::static_type();
    let value = target.value().or_else(|| {
        let drag = target.current_drop()?.drag()?;
        drag.content().value(list_type).ok()
    })?;
    let list = value.get::<gtk::gdk::FileList>().ok()?;
    let uris = crate::clipboard::file_list_uris(&list);
    let same = crate::clipboard::local_paths(&uris)
        .is_ok_and(|srcs| crate::clipboard::same_filesystem(&srcs, dest));
    *cache.borrow_mut() = Some((dest.to_path_buf(), same));
    Some(same)
}

/// The action a drag hovering `dest` prefers (`clipboard::preferred_drop_action`),
/// returned from enter/motion so the cursor shows it. Ctrl/Shift are read from the
/// live keyboard state for a drag started in this app (`Drop::drag()` is set only
/// for those; a DnD motion event's `current_event()` doesn't reliably carry the
/// modifier). For a drag from another app the compositor applies the modifiers
/// while negotiating, and `dropped_files` honours the negotiated action.
#[cfg(feature = "console")]
fn hover_action(target: &gtk::DropTarget, dest: &Path, cache: &SameFsCache) -> gtk::gdk::DragAction {
    let internal = target.current_drop().is_some_and(|d| d.drag().is_some());
    let (ctrl, shift) = if internal {
        modifiers_held()
    } else {
        (false, false)
    };
    crate::clipboard::preferred_drop_action(ctrl, shift, drag_same_fs(target, dest, cache))
}

/// The output for files dropped on `dest`: their URIs and whether the drop settled
/// on copy (`clipboard::settle_drop_action` – the preferred action unless the drag
/// negotiated another, so a source that offers only copy is never moved from).
#[cfg(feature = "console")]
fn dropped_files(
    target: &gtk::DropTarget,
    value: &gtk::glib::Value,
    dest: PathBuf,
    cache: &SameFsCache,
) -> Option<ColumnOutput> {
    let list = value.get::<gtk::gdk::FileList>().ok()?;
    let preferred = hover_action(target, &dest, cache);
    let negotiated = target
        .current_drop()
        .map(|d| d.actions())
        .unwrap_or_else(gtk::gdk::DragAction::empty);
    let action = crate::clipboard::settle_drop_action(negotiated, preferred);
    Some(ColumnOutput::Dropped {
        uris: crate::clipboard::file_list_uris(&list),
        dest,
        copy: action == gtk::gdk::DragAction::COPY,
    })
}

/// Whether **Ctrl** and **Shift** are held, from the live keyboard state (the
/// seat). Ctrl is GDK's copy modifier (the "+" cursor), Shift its move modifier.
#[cfg(feature = "console")]
fn modifiers_held() -> (bool, bool) {
    let state = gtk::gdk::Display::default()
        .and_then(|d| d.default_seat())
        .and_then(|s| s.keyboard())
        .map(|kb| kb.modifier_state())
        .unwrap_or_else(gtk::gdk::ModifierType::empty);
    (
        state.contains(gtk::gdk::ModifierType::CONTROL_MASK),
        state.contains(gtk::gdk::ModifierType::SHIFT_MASK),
    )
}

/// All currently-selected paths (for a multi-item drag).
#[cfg(feature = "console")]
fn selected_paths(selection: &gtk::MultiSelection) -> Vec<PathBuf> {
    let set = selection.selection();
    (0..set.size())
        .filter_map(|i| path_at(selection, set.nth(i as u32)))
        .collect()
}

/// The search badge label of a row — the child after the lock image (see `setup`).
/// Only the (console-only) `RefreshSearch` path looks it up after binding.
#[cfg(feature = "console")]
fn row_badge(row: &gtk::Box) -> Option<gtk::Label> {
    row_widgets(row).map(|w| w.badge)
}

/// Reflect the search hits on a row: a badge with the count of matches under a
/// directory, and a `.search-hit` class on a matched file. Both reset when there
/// are no hits for the path (so closing the results pane clears them on refresh).
fn apply_search_marks(row: &gtk::Box, badge: &gtk::Label, path: Option<&Path>, hits: &SearchHits) {
    let (count, is_match) = match path {
        Some(p) => (
            hits.subtree.get(p).copied().unwrap_or(0),
            hits.matches.contains(p),
        ),
        None => (0, false),
    };
    if count > 0 {
        badge.set_label(&count.to_string());
        badge.set_visible(true);
    } else {
        badge.set_visible(false);
    }
    if is_match {
        row.add_css_class("search-hit");
    } else {
        row.remove_css_class("search-hit");
    }
}

/// The column header's running tally: folders, files, and the files' space on disk
/// (the files directly in the folder; the map and Properties count subfolders).
#[derive(Clone, Copy, Default)]
struct HeaderCounts {
    dirs: u32,
    files: u32,
    size: u64,
}

/// Fold one entry into the tally (used both for the full recount and the
/// incremental per-burst add, so they can't disagree).
fn add_to_header(c: &mut HeaderCounts, info: &gio::FileInfo) {
    if crate::util::is_dir(info) {
        c.dirs += 1;
    } else {
        c.files += 1;
        c.size += info.attribute_uint64("standard::allocated-size");
    }
}

/// Full O(n) tally of the model — the seed, and the fallback on any removal.
fn recount_header(model: &impl IsA<gio::ListModel>) -> HeaderCounts {
    let mut c = HeaderCounts::default();
    let model = model.as_ref();
    for i in 0..model.n_items() {
        if let Some(info) = model.item(i).and_downcast::<gio::FileInfo>() {
            add_to_header(&mut c, &info);
        }
    }
    c
}

fn header_text(c: HeaderCounts) -> String {
    format!(
        "{} folders · {} files ({})",
        c.dirs,
        c.files,
        crate::util::format_size(c.size)
    )
}

/// The lowercased extension of a filename (empty when there's none) — the key for
/// `SortMode::Type`.
fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
}

/// The column's row order: folders before files in every mode, then the `mode`'s
/// key in its direction, then the case-insensitive name as tiebreaker (A→Z, except
/// under Name Z–A, where the name *is* the key). Built from GTK's key-based
/// sorters, so each row's keys (folder flag, casefolded name, extension,
/// timestamp, size) are computed once per item and compared without calling back
/// into Rust. A mode change installs a fresh sorter (`Resort`).
fn file_sorter(mode: SortMode) -> gtk::MultiSorter {
    let order = if mode.descending {
        gtk::SortType::Descending
    } else {
        gtk::SortType::Ascending
    };
    let sorter = gtk::MultiSorter::new();
    // Folders first (`true` sorts above `false` descending), in either direction.
    sorter.append(numeric_sorter(crate::util::is_dir, gtk::SortType::Descending));
    let mut name_order = gtk::SortType::Ascending;
    match mode.key {
        SortKey::Name => name_order = order,
        SortKey::Type => sorter.append(in_order(
            string_sorter(|info| ext_of(&info.display_name())),
            mode.descending,
        )),
        SortKey::Modified => sorter.append(numeric_sorter(
            |info| info.attribute_uint64("time::modified"),
            order,
        )),
        SortKey::Created => sorter.append(numeric_sorter(created_or_modified, order)),
        SortKey::Size => sorter.append(numeric_sorter(|info| info.size(), order)),
    }
    // The name: the key for `Name`, the tiebreaker for the others. Casefolded and
    // compared bytewise (no locale collation), matching a lowercase comparison.
    sorter.append(in_order(
        string_sorter(|info| info.display_name().to_string()),
        name_order == gtk::SortType::Descending,
    ));
    sorter
}

/// `sorter` as is, or reversed when `descending`. `GtkStringSorter` has no sort
/// order of its own, so a descending one compares through a `CustomSorter` with
/// the arguments swapped. That forgoes GTK's precomputed sort keys, roughly
/// doubling that sorter's cost (the type sort measured 13.2 ms key-based and
/// 26.8 ms through a closure on 5,135 entries); only Z–A orders pay it.
fn in_order(sorter: gtk::StringSorter, descending: bool) -> gtk::Sorter {
    if !descending {
        return sorter.upcast();
    }
    gtk::CustomSorter::new(move |a, b| sorter.compare(b, a)).upcast()
}

/// A listing row's creation time in seconds, or its modification time when the
/// filesystem records no birth time (GIO then leaves `time::created` unset, which
/// reads as 0 and would lump every such file at one end).
fn created_or_modified(info: &gio::FileInfo) -> u64 {
    if info.has_attribute("time::created") {
        info.attribute_uint64("time::created")
    } else {
        info.attribute_uint64("time::modified")
    }
}

/// An expression evaluating `f` on a listing row's `FileInfo`.
fn info_expression<T: gtk::glib::value::ValueType>(
    f: impl Fn(&gio::FileInfo) -> T + 'static,
) -> gtk::ClosureExpression {
    gtk::ClosureExpression::with_callback(gtk::Expression::NONE, move |args| {
        let info = args[0]
            .get::<gio::FileInfo>()
            .expect("sorted items are FileInfos");
        f(&info)
    })
}

/// A case-insensitive, non-collating string sorter over `key`.
fn string_sorter(key: impl Fn(&gio::FileInfo) -> String + 'static) -> gtk::StringSorter {
    let sorter = gtk::StringSorter::new(Some(info_expression(key)));
    sorter.set_ignore_case(true);
    sorter.set_collation(gtk::Collation::None);
    sorter
}

/// A numeric sorter over `key` in `order`.
fn numeric_sorter<T: gtk::glib::value::ValueType>(
    key: impl Fn(&gio::FileInfo) -> T + 'static,
    order: gtk::SortType,
) -> gtk::NumericSorter {
    let sorter = gtk::NumericSorter::new(Some(info_expression(key)));
    sorter.set_sort_order(order);
    sorter
}

#[cfg(test)]
mod tests {
    /// Every sort key in both directions over a fixture of listing rows: folders
    /// first, the key's order, the name as tiebreaker, and Date created falling back
    /// to the modification time where no birth time is recorded. GTK sorters need
    /// an initialised GTK, so this needs a display — Broadway keeps it off the
    /// desktop: `env GDK_BACKEND=broadway BROADWAY_DISPLAY=:9 cargo test
    /// --features console -- --ignored sort_orders`.
    #[test]
    #[ignore = "needs a Broadway display"]
    fn sort_orders() {
        use super::{file_sorter, SortKey, SortMode};
        use relm4::gtk::{self, gio, prelude::*};
        assert_eq!(std::env::var("GDK_BACKEND").as_deref(), Ok("broadway"));
        gtk::init().unwrap();
        // (name, is_dir, size, modified, created — None: no birth time recorded)
        let rows: [(&str, bool, i64, u64, Option<u64>); 7] = [
            ("zeta.txt", false, 500, 400, Some(10)),
            ("alpha.md", false, 9000, 300, Some(20)),
            ("Beta.rs", false, 3000, 700, Some(30)),
            ("gamma.json", false, 20000, 100, None), // created falls back to 100
            ("picture.png", false, 1270, 600, Some(50)),
            ("folder-b", true, 0, 1, Some(1)),
            ("Alpha-folder", true, 0, 2, Some(2)),
        ];
        let store = gio::ListStore::new::<gio::FileInfo>();
        for (name, dir, size, modified, created) in rows {
            let info = gio::FileInfo::new();
            info.set_name(name);
            info.set_display_name(name);
            info.set_file_type(if dir { gio::FileType::Directory } else { gio::FileType::Regular });
            info.set_size(size);
            info.set_attribute_uint64("time::modified", modified);
            if let Some(c) = created {
                info.set_attribute_uint64("time::created", c);
            }
            store.append(&info);
        }
        let order = |key, descending| -> Vec<String> {
            let model = gtk::SortListModel::new(
                Some(store.clone()),
                Some(file_sorter(SortMode { key, descending })),
            );
            (0..model.n_items())
                .map(|i| {
                    let info = model.item(i).and_downcast::<gio::FileInfo>().unwrap();
                    info.display_name().to_string()
                })
                .collect()
        };
        let dirs = ["Alpha-folder", "folder-b"];
        let dirs_rev = ["folder-b", "Alpha-folder"];
        let check = |key, descending, dirs: [&str; 2], files: [&str; 5]| {
            let want: Vec<String> = dirs.iter().chain(files.iter()).map(|s| s.to_string()).collect();
            assert_eq!(order(key, descending), want, "{key:?} descending={descending}");
        };
        let names = ["alpha.md", "Beta.rs", "gamma.json", "picture.png", "zeta.txt"];
        check(SortKey::Name, false, dirs, names);
        let mut rev = names;
        rev.reverse();
        check(SortKey::Name, true, dirs_rev, rev);
        // Type: extensions json < md < png < rs < txt; folders (no extension) by name.
        check(SortKey::Type, false, dirs, ["gamma.json", "alpha.md", "picture.png", "Beta.rs", "zeta.txt"]);
        check(SortKey::Type, true, dirs, ["zeta.txt", "Beta.rs", "picture.png", "alpha.md", "gamma.json"]);
        check(SortKey::Modified, true, dirs, ["Beta.rs", "picture.png", "zeta.txt", "alpha.md", "gamma.json"]);
        check(SortKey::Modified, false, dirs_rev, ["gamma.json", "alpha.md", "zeta.txt", "picture.png", "Beta.rs"]);
        check(SortKey::Created, true, dirs, ["gamma.json", "picture.png", "Beta.rs", "alpha.md", "zeta.txt"]);
        check(SortKey::Created, false, dirs_rev, ["zeta.txt", "alpha.md", "Beta.rs", "picture.png", "gamma.json"]);
        // Folders are all size 0 here, so they tie and fall back to the name.
        check(SortKey::Size, true, dirs, ["gamma.json", "alpha.md", "Beta.rs", "picture.png", "zeta.txt"]);
        check(SortKey::Size, false, dirs, ["zeta.txt", "picture.png", "Beta.rs", "alpha.md", "gamma.json"]);
        // Every key starts in its natural direction.
        for key in SortKey::ALL {
            let natural = SortMode::natural(key);
            assert_eq!(natural.descending, matches!(key, SortKey::Modified | SortKey::Created | SortKey::Size));
        }
    }

    #[test]
    fn find_prefers_prefix_then_substring_and_wraps() {
        let names: Vec<String> = ["alpha", "Beta", "gamma-beta", "beta2"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(super::find_match(&names, "be", 0), Some(1));
        assert_eq!(super::find_match(&names, "be", 2), Some(3)); // next prefix match
        assert_eq!(super::find_match(&names, "a-b", 0), Some(2)); // substring fallback
        assert_eq!(super::find_match(&names, "zz", 0), None);
        assert_eq!(super::find_match(&names, "alp", 3), Some(0)); // wraps
    }

    #[cfg(feature = "console")]
    use super::rename_target;

    #[cfg(feature = "console")]
    #[test]
    fn unedited_rename_is_a_no_op() {
        // Surrounding spaces are part of the name; Enter on the untouched entry
        // must not strip them.
        assert_eq!(rename_target(" foo", " foo"), None);
        assert_eq!(rename_target("foo ", "foo "), None);
        // A non-UTF-8 name's display form (with a replacement char) is what the
        // entry starts from — unchanged, it must not rename to that lossy form.
        assert_eq!(rename_target("caf\u{fffd}", "caf\u{fffd}"), None);
    }

    #[cfg(feature = "console")]
    #[test]
    fn edited_rename_is_trimmed_and_validated() {
        assert_eq!(rename_target("a.txt", "b.txt"), Some("b.txt".into()));
        assert_eq!(rename_target("a.txt", "  b.txt "), Some("b.txt".into()));
        // Trimming back to the original is no change.
        assert_eq!(rename_target("a.txt", "a.txt "), None);
        for bad in ["", "   ", ".", "..", "x/y", "../up", "nul\0byte"] {
            assert_eq!(rename_target("a.txt", bad), None, "{bad:?}");
        }
    }
}
