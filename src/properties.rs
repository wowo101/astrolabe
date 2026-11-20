//! The properties dialog: what an item is (name, type, size, location, link target,
//! times, owner and group) and its **permissions**, editable as owner / group /
//! others × read / write / execute toggles. For a multi-selection it shows the
//! combined count and size, and a permission change applies to every item.
//!
//! **A permission change is an action, not a setting (P3, P8):** Apply builds a real
//! `chmod` and hands it to the app, which runs it through the one reversible-action
//! path — recorded in the log, undoable (the inverse restores each item's own octal
//! mode), and elevated with `pkexec` when the user doesn't own a target (changing a
//! mode takes ownership, not write access to the parent). The dialog never changes
//! a mode itself; its toggles show what is on disk, re-read whenever an item's
//! attributes change, plus the edits not yet applied.
//!
//! A folder's recursive size is counted on a worker thread (not crossing into other
//! filesystems, hard links counted once) and cancelled when the dialog closes.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use relm4::adw::{self, prelude::*};
use relm4::gtk::{self, gio, glib};

// ---------------------------------------------------------------------------
// The permission model (pure).
// ---------------------------------------------------------------------------

/// The nine permission bits as `[class][perm]`: class owner / group / others,
/// perm read / write / execute.
pub const PERM_BITS: [[u32; 3]; 3] = [
    [0o400, 0o200, 0o100],
    [0o040, 0o020, 0o010],
    [0o004, 0o002, 0o001],
];
const CLASS_LETTERS: [char; 3] = ['u', 'g', 'o'];
const PERM_LETTERS: [char; 3] = ['r', 'w', 'x'];

/// A permission bit across the selected items.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tri {
    Off,
    On,
    /// Set on some items, clear on others.
    Mixed,
}

/// The state of `bit` across `modes` (no items reads as off).
pub fn combined(modes: &[u32], bit: u32) -> Tri {
    let on = modes.iter().filter(|m| *m & bit != 0).count();
    match on {
        0 => Tri::Off,
        n if n == modes.len() => Tri::On,
        _ => Tri::Mixed,
    }
}

/// Permission changes the user has asked for but not applied: bits to set and
/// bits to clear on every item. Every other bit — the special bits included — is
/// left as each item has it.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct PermEdit {
    pub set: u32,
    pub clear: u32,
}

impl PermEdit {
    pub fn is_empty(&self) -> bool {
        self.set == 0 && self.clear == 0
    }

    /// An item's mode once the edit is applied.
    pub fn apply(&self, mode: u32) -> u32 {
        (mode | self.set) & !self.clear
    }

    /// What the toggle for `bit` shows: the requested state, else the items' own.
    pub fn shown(&self, modes: &[u32], bit: u32) -> Tri {
        if self.set & bit != 0 {
            Tri::On
        } else if self.clear & bit != 0 {
            Tri::Off
        } else {
            combined(modes, bit)
        }
    }

    /// Ask for `bit` to be `on` on every item. A request every item already
    /// satisfies is no change, so it is dropped rather than recorded.
    pub fn request(&mut self, modes: &[u32], bit: u32, on: bool) {
        self.set &= !bit;
        self.clear &= !bit;
        let already = combined(modes, bit) == if on { Tri::On } else { Tri::Off };
        if !already {
            if on {
                self.set |= bit;
            } else {
                self.clear |= bit;
            }
        }
    }

    /// Drop the requests the items now satisfy (after their modes were re-read).
    pub fn settle(&mut self, modes: &[u32]) {
        for bit in PERM_BITS.iter().flatten() {
            if self.set & bit != 0 && combined(modes, *bit) == Tri::On {
                self.set &= !bit;
            }
            if self.clear & bit != 0 && combined(modes, *bit) == Tri::Off {
                self.clear &= !bit;
            }
        }
    }

    /// The edit as a `chmod` symbolic mode, one clause per class and direction in
    /// `rwx` order (`u+x,g+w,o-r`). Explicit classes, so the umask never applies.
    pub fn symbolic(&self) -> String {
        let mut clauses = Vec::new();
        for (class, bits) in PERM_BITS.iter().enumerate() {
            for (op, mask) in [('+', self.set), ('-', self.clear)] {
                let perms: String = bits
                    .iter()
                    .zip(PERM_LETTERS)
                    .filter(|(bit, _)| mask & **bit != 0)
                    .map(|(_, letter)| letter)
                    .collect();
                if !perms.is_empty() {
                    clauses.push(format!("{}{op}{perms}", CLASS_LETTERS[class]));
                }
            }
        }
        clauses.join(",")
    }
}

/// A mode as the exact octal `chmod` restores it with: five digits, the leading
/// zero making GNU `chmod` *clear* a directory's set-ID bits when they're zero
/// (with four digits it would keep them). One case no command can undo: Linux
/// silently drops set-group-ID when a non-root owner who isn't in the file's group
/// changes its mode.
pub fn octal(mode: u32) -> String {
    format!("0{:04o}", mode & 0o7777)
}

/// `ls -l`-style permissions: `drwxr-sr-x`, with `s`/`S` and `t`/`T` for the
/// set-ID and sticky bits.
pub fn mode_string(mode: u32, is_dir: bool) -> String {
    let mut s = String::with_capacity(10);
    s.push(if is_dir { 'd' } else { '-' });
    let special = [0o4000, 0o2000, 0o1000];
    for (class, bits) in PERM_BITS.iter().enumerate() {
        for (perm, bit) in bits.iter().enumerate() {
            let set = mode & bit != 0;
            let c = if perm == 2 && mode & special[class] != 0 {
                let mark = if class == 2 { 't' } else { 's' };
                if set {
                    mark
                } else {
                    mark.to_ascii_uppercase()
                }
            } else if set {
                PERM_LETTERS[perm]
            } else {
                '-'
            };
            s.push(c);
        }
    }
    s
}

/// A permission change to apply: each item (its real path, symlinks resolved) with
/// the mode it has now, and the edit.
#[derive(Clone, Debug)]
// Read only by the console build's chmod builder (other builds pass no apply hook).
#[cfg_attr(not(feature = "console"), allow(dead_code))]
pub struct PermissionChange {
    pub items: Vec<(PathBuf, u32)>,
    pub edit: PermEdit,
}

/// The `chmod` pair for a change: the forward command (the symbolic edit over every
/// item it actually changes) and the inverse (each item back to its own octal mode,
/// items sharing a mode in one `chmod`; with several modes every `chmod` runs even if
/// one fails, and the inverse fails if any did). Paths are shell-quoted after a
/// `--`. `None` when nothing would change.
///
/// A forward that fails part-way (a vanished or immutable item) exits non-zero after
/// changing the rest, and a failed action isn't recorded — those changes then have
/// no undo entry.
#[cfg(feature = "console")]
pub fn chmod_commands(change: &PermissionChange) -> Option<(String, String, Vec<PathBuf>)> {
    use crate::actions::quote_paths;
    use std::collections::BTreeMap;
    let changing: Vec<&(PathBuf, u32)> = change
        .items
        .iter()
        .filter(|(_, mode)| change.edit.apply(*mode) != *mode)
        .collect();
    if changing.is_empty() {
        return None;
    }
    let paths: Vec<PathBuf> = changing.iter().map(|(p, _)| p.clone()).collect();
    let forward = format!(
        "chmod {} -- {}",
        change.edit.symbolic(),
        quote_paths(&paths)
    );
    let mut by_mode: BTreeMap<u32, Vec<PathBuf>> = BTreeMap::new();
    for (path, mode) in &changing {
        by_mode.entry(mode & 0o7777).or_default().push(path.clone());
    }
    let groups: Vec<String> = by_mode
        .iter()
        .map(|(mode, paths)| format!("chmod {} -- {}", octal(*mode), quote_paths(paths)))
        .collect();
    let inverse = match groups.as_slice() {
        [one] => one.clone(),
        many => format!(
            "s=0; {}; exit $s",
            many.iter()
                .map(|g| format!("{g} || s=1"))
                .collect::<Vec<_>>()
                .join("; ")
        ),
    };
    Some((forward, inverse, paths))
}

/// The change as a recorded, reversible action. It writes no directory entries; it
/// needs ownership of every path it changes (see `Reversible::elevate`). Neither
/// direction creates a path, so neither needs the overwrite check.
#[cfg(feature = "console")]
pub fn chmod_reversible(change: &PermissionChange) -> Option<crate::actions::Reversible> {
    use crate::actions::{Inverse, OverwriteCheck, Reversible};
    let (forward, inverse, paths) = chmod_commands(change)?;
    Some(
        Reversible::new(
            forward,
            Inverse::cmd(inverse),
            Vec::new(),
            OverwriteCheck::Skip,
            OverwriteCheck::Skip,
        )
        .changing_attributes_of(paths),
    )
}

// ---------------------------------------------------------------------------
// Recursive size (worker thread).
// ---------------------------------------------------------------------------

/// A running count, shared with the walker thread.
#[derive(Default)]
struct Tally {
    bytes: AtomicU64,
    files: AtomicU64,
    dirs: AtomicU64,
    /// Directories that couldn't be read (permission denied, vanished).
    unreadable: AtomicU64,
    /// Directories on other filesystems (mount points, btrfs subvolumes): counted as
    /// folders, not entered.
    other_fs: AtomicU64,
    done: AtomicBool,
}

/// Count everything under `roots`: a root directory's contents (not itself), a root
/// file as one file. Apparent sizes (what the bytes are, not the blocks they take),
/// a hard-linked file once (count and bytes), symlinks not followed, and other
/// filesystems not entered (like `du -x`). Stops early when `cancel` is set.
fn walk(roots: &[PathBuf], tally: &Tally, cancel: &AtomicBool) {
    let mut seen_links: HashSet<(u64, u64)> = HashSet::new();
    let mut count = |meta: &std::fs::Metadata| {
        if meta.nlink() > 1 && !seen_links.insert((meta.dev(), meta.ino())) {
            return;
        }
        tally.files.fetch_add(1, Ordering::Relaxed);
        tally.bytes.fetch_add(meta.len(), Ordering::Relaxed);
    };
    for root in roots {
        let Ok(meta) = std::fs::metadata(root) else {
            continue;
        };
        if !meta.is_dir() {
            count(&meta);
            continue;
        }
        let dev = meta.dev();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                tally.unreadable.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            for entry in entries.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    tally.dirs.fetch_add(1, Ordering::Relaxed);
                    if meta.dev() == dev {
                        stack.push(entry.path());
                    } else {
                        tally.other_fs.fetch_add(1, Ordering::Relaxed);
                    }
                } else {
                    count(&meta);
                }
            }
        }
    }
}

/// "1,234,567" — digits grouped in threes.
pub fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", group_digits(n), if n == 1 { one } else { many })
}

fn tally_text(t: &Tally) -> String {
    let (files, dirs) = (
        t.files.load(Ordering::Relaxed),
        t.dirs.load(Ordering::Relaxed),
    );
    let mut text = format!(
        "{} · {}, {}",
        crate::util::format_size(t.bytes.load(Ordering::Relaxed)),
        plural(files, "file", "files"),
        plural(dirs, "folder", "folders"),
    );
    let unreadable = t.unreadable.load(Ordering::Relaxed);
    if unreadable > 0 {
        text.push_str(&format!(
            " ({} unreadable)",
            plural(unreadable, "folder", "folders")
        ));
    }
    let other_fs = t.other_fs.load(Ordering::Relaxed);
    if other_fs > 0 {
        text.push_str(&format!(
            " ({} on other filesystems not counted)",
            plural(other_fs, "folder", "folders")
        ));
    }
    if !t.done.load(Ordering::Relaxed) {
        text.push_str(" …");
    }
    text
}

// ---------------------------------------------------------------------------
// The dialog.
// ---------------------------------------------------------------------------

/// What the app lets the dialog do: open a location, and (in the console build,
/// which has the action path) apply a permission change. Without `apply` the
/// permissions are shown read-only.
pub struct Hooks {
    pub navigate: Box<dyn Fn(PathBuf)>,
    pub apply: Option<Box<dyn Fn(PermissionChange)>>,
}

/// One item's on-disk facts, read off the main thread (following a symlink, as
/// `chmod` does).
#[derive(Clone, Debug)]
struct ItemMeta {
    /// The path with symlinks resolved — what a permission change names, and whose
    /// folder is watched.
    real: PathBuf,
    mode: u32,
    uid: u32,
    gid: u32,
    is_dir: bool,
    is_regular: bool,
}

fn read_meta(paths: &[PathBuf]) -> Vec<Option<ItemMeta>> {
    paths
        .iter()
        .map(|p| {
            let real = std::fs::canonicalize(p).ok()?;
            std::fs::metadata(&real).ok().map(|m| ItemMeta {
                real,
                mode: m.mode() & 0o7777,
                uid: m.uid(),
                gid: m.gid(),
                is_dir: m.is_dir(),
                is_regular: m.is_file(),
            })
        })
        .collect()
}

/// The single-item attributes GIO resolves for us (sniffed type, names of owner and
/// group, the three times, the link target).
const INFO_ATTRS: &str = "standard::display-name,standard::content-type,standard::size,\
standard::is-symlink,standard::symlink-target,standard::type,owner::user,owner::group,\
time::modified,time::access,time::created";

/// Show the properties of `paths` (one or many) in a dialog over `parent`.
pub fn present(parent: &impl IsA<gtk::Widget>, paths: Vec<PathBuf>, hooks: Hooks) {
    if paths.is_empty() {
        return;
    }
    let dialog = adw::Dialog::new();
    dialog.set_content_width(440);
    dialog.set_title(if paths.len() == 1 {
        "Properties"
    } else {
        "Properties of the Selection"
    });

    let page = adw::PreferencesPage::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));

    let cancel = Arc::new(AtomicBool::new(false));
    let hooks = Rc::new(hooks);

    // Header: icon and name (or the count).
    let header = adw::PreferencesGroup::new();
    let head = gtk::Box::new(gtk::Orientation::Vertical, 6);
    head.set_margin_bottom(6);
    let icon = gtk::Image::new();
    icon.set_pixel_size(64);
    let name = gtk::Label::new(None);
    name.add_css_class("title-2");
    name.set_wrap(true);
    name.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    name.set_justify(gtk::Justification::Center);
    name.set_selectable(false);
    head.append(&icon);
    head.append(&name);
    header.add(&head);
    page.add(&header);

    let info = adw::PreferencesGroup::new();
    page.add(&info);
    let type_row = property_row("Type", "");
    let size_row = property_row("Size", "…");
    info.add(&type_row);
    info.add(&size_row);

    // Location: the shared parent folder; activating it opens that folder.
    let parent_dir = paths[0].parent().map(Path::to_path_buf);
    if let Some(dir) = parent_dir.filter(|d| paths.iter().all(|p| p.parent() == Some(d.as_path())))
    {
        let row = property_row("Location", &dir.display().to_string());
        row.set_activatable(true);
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        row.set_tooltip_text(Some("Open this folder"));
        let hooks = hooks.clone();
        let dialog = dialog.downgrade();
        row.connect_activated(move |_| {
            (hooks.navigate)(dir.clone());
            if let Some(d) = dialog.upgrade() {
                d.close();
            }
        });
        info.add(&row);
    }

    let single = paths.len() == 1;
    if single {
        icon.set_icon_name(Some("text-x-generic"));
        name.set_label(
            &paths[0]
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| paths[0].display().to_string()),
        );
        fill_single(
            &paths[0], &info, &icon, &name, &type_row, &size_row, &cancel,
        );
    } else {
        icon.set_icon_name(Some("edit-select-all-symbolic"));
        name.set_label(&format!("{} items", group_digits(paths.len() as u64)));
        count_size(paths.clone(), &size_row, &cancel);
    }

    let perms = Perms::new(paths.clone(), hooks.clone());
    page.add(&perms.group);
    refresh(&perms, (!single).then(|| type_row.clone()));

    // The dialog owns the permissions model until it closes (every handler holds it
    // weakly); closing stops the size count and the watches and frees the model.
    let owner = RefCell::new(Some(perms));
    dialog.connect_closed(move |_| {
        cancel.store(true, Ordering::Relaxed);
        if let Some(perms) = owner.borrow_mut().take() {
            perms.stop();
        }
    });
    dialog.present(Some(parent));
}

/// An info row: a label over a selectable value. Plain text (file names may hold
/// markup characters).
fn property_row(title: &str, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.add_css_class("property");
    row.set_title(title);
    row.set_subtitle(value);
    row.set_subtitle_selectable(true);
    row
}

/// Fill the header and info rows for one item from GIO, then count a folder's size.
fn fill_single(
    path: &Path,
    info_group: &adw::PreferencesGroup,
    icon: &gtk::Image,
    name: &gtk::Label,
    type_row: &adw::ActionRow,
    size_row: &adw::ActionRow,
    cancel: &Arc<AtomicBool>,
) {
    let file = gio::File::for_path(path);
    let path = path.to_path_buf();
    let (info_group, icon, name, type_row, size_row, cancel) = (
        info_group.clone(),
        icon.clone(),
        name.clone(),
        type_row.clone(),
        size_row.clone(),
        cancel.clone(),
    );
    glib::spawn_future_local(async move {
        let info = match file
            .query_info_future(
                INFO_ATTRS,
                gio::FileQueryInfoFlags::NONE,
                glib::Priority::DEFAULT,
            )
            .await
        {
            Ok(info) => info,
            Err(e) => {
                type_row.set_subtitle(&format!("Can't read this item: {e}"));
                size_row.set_subtitle("—");
                return;
            }
        };
        name.set_label(&info.display_name());
        let content_type = info
            .content_type()
            .map(|c| c.to_string())
            .unwrap_or_default();
        if !content_type.is_empty() {
            icon.set_from_gicon(&gio::content_type_get_icon(&content_type));
            let mime = gio::content_type_get_mime_type(&content_type)
                .map(|m| m.to_string())
                .unwrap_or_else(|| content_type.clone());
            type_row.set_subtitle(&format!(
                "{} ({mime})",
                gio::content_type_get_description(&content_type)
            ));
        }
        let is_dir = info.file_type() == gio::FileType::Directory;
        if is_dir {
            count_size(vec![path.clone()], &size_row, &cancel);
        } else {
            let bytes = u64::try_from(info.size()).unwrap_or(0);
            size_row.set_subtitle(&format!(
                "{} ({})",
                crate::util::format_size(bytes),
                plural(bytes, "byte", "bytes")
            ));
        }
        if info.is_symlink() {
            let target = info
                .symlink_target()
                .map(|t| t.display().to_string())
                .unwrap_or_default();
            let broken = info.file_type() == gio::FileType::SymbolicLink;
            let text = if broken {
                format!("{target} (broken)")
            } else {
                target
            };
            info_group.add(&property_row("Link target", &text));
        }
        for (title, attr) in [
            ("Modified", "time::modified"),
            ("Accessed", "time::access"),
            ("Created", "time::created"),
        ] {
            if let Some(when) = info
                .has_attribute(attr)
                .then(|| glib::DateTime::from_unix_local(info.attribute_uint64(attr) as i64).ok())
                .flatten()
                .and_then(|t| t.format("%-d %B %Y, %H:%M:%S").ok())
            {
                info_group.add(&property_row(title, &when));
            }
        }
    });
}

/// Count `roots` on a worker thread, updating `row` a few times a second until done
/// (or the dialog closes and `cancel` is set).
fn count_size(roots: Vec<PathBuf>, row: &adw::ActionRow, cancel: &Arc<AtomicBool>) {
    let tally = Arc::new(Tally::default());
    {
        let (tally, cancel) = (tally.clone(), cancel.clone());
        let spawned = std::thread::Builder::new()
            .name("properties-size".into())
            .spawn(move || {
                walk(&roots, &tally, &cancel);
                tally.done.store(true, Ordering::Relaxed);
            });
        if spawned.is_err() {
            row.set_subtitle("—");
            return;
        }
    }
    let row = row.downgrade();
    glib::timeout_add_local(Duration::from_millis(150), move || {
        let Some(row) = row.upgrade() else {
            return glib::ControlFlow::Break;
        };
        row.set_subtitle(&tally_text(&tally));
        if tally.done.load(Ordering::Relaxed) {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// The permissions group: owner and group (read-only), the 3×3 toggles, "allow
/// running as a program" for files, and Apply. Shared by its widgets' handlers.
struct Perms {
    group: adw::PreferencesGroup,
    paths: Vec<PathBuf>,
    hooks: Rc<Hooks>,
    /// Each readable item with its facts as last read from disk.
    items: RefCell<Vec<(PathBuf, ItemMeta)>>,
    edit: Cell<PermEdit>,
    /// Apply was pressed: the modes it started from, until a re-read shows them
    /// changed (or [`APPLY_WAIT`] passes — a cancelled prompt changes nothing).
    /// Toggles and Apply are insensitive meanwhile.
    applying: RefCell<Option<Vec<u32>>>,
    /// Counts re-reads, so one that finishes after a later one is dropped.
    generation: Cell<u64>,
    /// Set while the toggles are being updated from the model, so their handlers
    /// don't read that as a user edit.
    syncing: Cell<bool>,
    checks: [[gtk::CheckButton; 3]; 3],
    execute_header: gtk::Label,
    owner_row: adw::ActionRow,
    group_row: adw::ActionRow,
    exec_row: adw::SwitchRow,
    apply_row: adw::ActionRow,
    apply_button: gtk::Button,
    monitors: RefCell<Vec<gio::FileMonitor>>,
    refresh_pending: Cell<bool>,
}

/// After Apply, how long the dialog waits for the change to show on disk (a polkit
/// prompt may be up meanwhile) before re-reading and allowing edits again.
const APPLY_WAIT: Duration = Duration::from_secs(30);
/// At most this many parent folders are watched for attribute changes.
const MAX_WATCHED_DIRS: usize = 16;

impl Perms {
    fn new(paths: Vec<PathBuf>, hooks: Rc<Hooks>) -> Rc<Self> {
        let group = adw::PreferencesGroup::new();
        group.set_title("Permissions");
        let owner_row = property_row("Owner", "…");
        let group_row = property_row("Group", "…");
        group.add(&owner_row);
        group.add(&group_row);

        let grid = gtk::Grid::new();
        grid.set_column_spacing(18);
        grid.set_row_spacing(6);
        grid.set_margin_top(12);
        grid.set_margin_bottom(12);
        grid.set_margin_start(12);
        grid.set_margin_end(12);
        grid.set_column_homogeneous(true);
        let headers = ["Read", "Write", "Execute"].map(|title| {
            let label = gtk::Label::new(Some(title));
            label.add_css_class("dim-label");
            label
        });
        for (col, label) in headers.iter().enumerate() {
            grid.attach(label, col as i32 + 1, 0, 1, 1);
        }
        let checks: [[gtk::CheckButton; 3]; 3] = std::array::from_fn(|class| {
            let label = gtk::Label::new(Some(["Owner", "Group", "Others"][class]));
            label.set_xalign(0.0);
            grid.attach(&label, 0, class as i32 + 1, 1, 1);
            std::array::from_fn(|perm| {
                let check = gtk::CheckButton::new();
                check.set_halign(gtk::Align::Center);
                check.set_tooltip_text(Some(&format!(
                    "{} may {}",
                    ["The owner", "The group", "Others"][class],
                    ["read", "write", "execute (enter, for a folder)"][perm]
                )));
                grid.attach(&check, perm as i32 + 1, class as i32 + 1, 1, 1);
                check
            })
        });
        let grid_row = adw::PreferencesRow::new();
        grid_row.set_activatable(false);
        grid_row.set_child(Some(&grid));
        group.add(&grid_row);

        let exec_row = adw::SwitchRow::new();
        exec_row.set_title("Allow running as a program");
        exec_row.set_visible(false);
        group.add(&exec_row);

        let apply_row = adw::ActionRow::new();
        apply_row.set_use_markup(false);
        apply_row.add_css_class("property");
        let apply_button = gtk::Button::with_label("Apply");
        apply_button.add_css_class("suggested-action");
        apply_button.set_valign(gtk::Align::Center);
        apply_row.add_suffix(&apply_button);
        group.add(&apply_row);

        let [_, _, execute_header] = headers;
        let perms = Rc::new(Perms {
            group,
            paths,
            hooks,
            items: RefCell::new(Vec::new()),
            edit: Cell::new(PermEdit::default()),
            applying: RefCell::new(None),
            generation: Cell::new(0),
            syncing: Cell::new(false),
            checks,
            execute_header,
            owner_row,
            group_row,
            exec_row,
            apply_row,
            apply_button,
            monitors: RefCell::new(Vec::new()),
            refresh_pending: Cell::new(false),
        });
        wire(&perms);
        render(&perms);
        perms
    }

    fn modes(&self) -> Vec<u32> {
        self.items.borrow().iter().map(|(_, m)| m.mode).collect()
    }

    /// Record a user edit and show it.
    fn edit_with(self: &Rc<Self>, change: impl FnOnce(&mut PermEdit, &[u32])) {
        let modes = self.modes();
        let mut edit = self.edit.get();
        change(&mut edit, &modes);
        self.edit.set(edit);
        render(self);
    }

    /// The dialog closed: stop watching.
    fn stop(&self) {
        for monitor in self.monitors.borrow_mut().drain(..) {
            monitor.cancel();
        }
    }
}

/// Connect the toggles, the switch and Apply. Handlers hold the model weakly (the
/// widgets they hang on are owned by it).
fn wire(perms: &Rc<Perms>) {
    for (class, row) in perms.checks.iter().enumerate() {
        for (perm, check) in row.iter().enumerate() {
            let weak = Rc::downgrade(perms);
            check.connect_toggled(move |_| {
                let Some(perms) = weak.upgrade() else { return };
                if perms.syncing.get() {
                    return;
                }
                let bit = PERM_BITS[class][perm];
                // A click flips what is shown; a mixed bit becomes set on all.
                perms.edit_with(|edit, modes| {
                    let on = edit.shown(modes, bit) != Tri::On;
                    edit.request(modes, bit, on);
                });
            });
        }
    }
    {
        let weak = Rc::downgrade(perms);
        perms.exec_row.connect_active_notify(move |row| {
            let Some(perms) = weak.upgrade() else { return };
            if perms.syncing.get() {
                return;
            }
            let on = row.is_active();
            perms.edit_with(|edit, modes| {
                if on {
                    // Like `chmod +x` under the usual umask: the owner, and every
                    // class that may read the file.
                    edit.request(modes, PERM_BITS[0][2], true);
                    for bits in &PERM_BITS[1..] {
                        if edit.shown(modes, bits[0]) == Tri::On {
                            edit.request(modes, bits[2], true);
                        }
                    }
                } else {
                    for bits in &PERM_BITS {
                        edit.request(modes, bits[2], false);
                    }
                }
            });
        });
    }
    {
        let weak = Rc::downgrade(perms);
        perms.apply_button.connect_clicked(move |_| {
            let Some(perms) = weak.upgrade() else { return };
            let Some(apply) = &perms.hooks.apply else {
                return;
            };
            let edit = perms.edit.get();
            if edit.is_empty() {
                return;
            }
            let items = perms
                .items
                .borrow()
                .iter()
                .map(|(_, m)| (m.real.clone(), m.mode))
                .collect();
            apply(PermissionChange { items, edit });
            *perms.applying.borrow_mut() = Some(perms.modes());
            render(&perms);
            let weak = Rc::downgrade(&perms);
            glib::timeout_add_local_once(APPLY_WAIT, move || {
                if let Some(perms) = weak.upgrade() {
                    perms.applying.borrow_mut().take();
                    refresh(&perms, None);
                }
            });
        });
    }
}

/// Re-read the items' facts off the main thread, drop the edits the disk now shows,
/// and show the result. `type_row`, if given, gets the files/folders tally.
fn refresh(perms: &Rc<Perms>, type_row: Option<adw::ActionRow>) {
    let weak = Rc::downgrade(perms);
    let paths = perms.paths.clone();
    let generation = perms.generation.get() + 1;
    perms.generation.set(generation);
    glib::spawn_future_local(async move {
        let Ok(metas) = gio::spawn_blocking(move || read_meta(&paths)).await else {
            return;
        };
        let Some(perms) = weak.upgrade() else { return };
        if perms.generation.get() != generation {
            return; // a later re-read is (or was) on its way
        }
        let items: Vec<(PathBuf, ItemMeta)> = perms
            .paths
            .iter()
            .cloned()
            .zip(metas)
            .filter_map(|(p, m)| m.map(|m| (p, m)))
            .collect();
        if let Some(type_row) = type_row {
            let dirs = items.iter().filter(|(_, m)| m.is_dir).count() as u64;
            let others = items.len() as u64 - dirs;
            type_row.set_subtitle(&format!(
                "{}, {}",
                plural(dirs, "folder", "folders"),
                plural(others, "file", "files")
            ));
        }
        *perms.items.borrow_mut() = items;
        let modes = perms.modes();
        let landed = perms
            .applying
            .borrow()
            .as_ref()
            .is_some_and(|before| *before != modes);
        if landed {
            perms.applying.borrow_mut().take();
        }
        let mut edit = perms.edit.get();
        edit.settle(&modes);
        perms.edit.set(edit);
        if perms.monitors.borrow().is_empty() {
            watch(&perms);
        }
        fill_owners(&perms);
        render(&perms);
    });
}

/// Owner and group names (resolved by GIO from the first item) when every item
/// shares them, else "Various".
fn fill_owners(perms: &Perms) {
    let items = perms.items.borrow();
    let Some((first, meta)) = items.first() else {
        perms.owner_row.set_subtitle("–");
        perms.group_row.set_subtitle("–");
        return;
    };
    let same_uid = items.iter().all(|(_, m)| m.uid == meta.uid);
    let same_gid = items.iter().all(|(_, m)| m.gid == meta.gid);
    let (owner_row, group_row) = (perms.owner_row.clone(), perms.group_row.clone());
    let file = gio::File::for_path(first);
    let (uid, gid) = (meta.uid, meta.gid);
    glib::spawn_future_local(async move {
        let info = file
            .query_info_future(
                "owner::user,owner::group",
                gio::FileQueryInfoFlags::NONE,
                glib::Priority::DEFAULT,
            )
            .await
            .ok();
        let name = |attr: &str, id: u32| {
            info.as_ref()
                .and_then(|i| i.attribute_string(attr))
                .map(|s| s.to_string())
                .unwrap_or_else(|| id.to_string())
        };
        let various = || "Various".to_string();
        owner_row.set_subtitle(&if same_uid {
            name("owner::user", uid)
        } else {
            various()
        });
        group_row.set_subtitle(&if same_gid {
            name("owner::group", gid)
        } else {
            various()
        });
    });
}

/// Watch the folder of each item's real path (a few at most): an attribute change
/// to one of the items re-reads the modes, so the toggles follow the disk — an
/// applied chmod, its undo, or a change from elsewhere. Started after the first
/// read, which resolves the real paths.
fn watch(perms: &Rc<Perms>) {
    let reals: Vec<PathBuf> = perms
        .items
        .borrow()
        .iter()
        .map(|(_, m)| m.real.clone())
        .collect();
    let mut dirs: Vec<PathBuf> = reals
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    dirs.sort();
    dirs.dedup();
    let watched: Rc<HashSet<PathBuf>> = Rc::new(reals.into_iter().collect());
    for dir in dirs.into_iter().take(MAX_WATCHED_DIRS) {
        let Ok(monitor) = gio::File::for_path(&dir)
            .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        else {
            continue;
        };
        let weak = Rc::downgrade(perms);
        let watched = watched.clone();
        monitor.connect_changed(move |_, file, _, event| {
            use gio::FileMonitorEvent as E;
            if !matches!(event, E::AttributeChanged | E::Deleted | E::Created) {
                return;
            }
            if !file.path().is_some_and(|p| watched.contains(&p)) {
                return;
            }
            let Some(perms) = weak.upgrade() else { return };
            // Coalesce a burst (a chmod over many items) into one re-read.
            if perms.refresh_pending.replace(true) {
                return;
            }
            let weak = Rc::downgrade(&perms);
            glib::timeout_add_local_once(Duration::from_millis(100), move || {
                if let Some(perms) = weak.upgrade() {
                    perms.refresh_pending.set(false);
                    refresh(&perms, None);
                }
            });
        });
        perms.monitors.borrow_mut().push(monitor);
    }
}

/// Show the model: each toggle (its requested state, else the items'), the switch,
/// and the Apply row's summary — the current mode, or the `chmod` Apply will run.
fn render(perms: &Perms) {
    let items = perms.items.borrow();
    let modes: Vec<u32> = items.iter().map(|(_, m)| m.mode).collect();
    let edit = perms.edit.get();
    let applying = perms.applying.borrow().is_some();
    let editable = perms.hooks.apply.is_some() && !items.is_empty() && !applying;
    perms.syncing.set(true);
    for (class, row) in perms.checks.iter().enumerate() {
        for (perm, check) in row.iter().enumerate() {
            let tri = edit.shown(&modes, PERM_BITS[class][perm]);
            check.set_active(tri == Tri::On);
            check.set_inconsistent(tri == Tri::Mixed);
            check.set_sensitive(editable);
        }
    }
    let all_files = !items.is_empty() && items.iter().all(|(_, m)| m.is_regular);
    let all_dirs = !items.is_empty() && items.iter().all(|(_, m)| m.is_dir);
    perms.exec_row.set_visible(all_files);
    perms
        .exec_row
        .set_active(edit.shown(&modes, PERM_BITS[0][2]) == Tri::On);
    perms.exec_row.set_sensitive(editable);
    perms.syncing.set(false);
    // On a folder, execute means entering it (and reaching what is inside).
    perms
        .execute_header
        .set_label(if all_dirs { "Enter" } else { "Execute" });

    let mut summary = if applying {
        format!("Applying chmod {} …", edit.symbolic())
    } else if !edit.is_empty() {
        let mut s = format!("chmod {}", edit.symbolic());
        let needs_admin = items
            .iter()
            .any(|(_, m)| edit.apply(m.mode) != m.mode && !crate::util::euid_owns(m.uid));
        if needs_admin {
            s.push_str(" – asks for administrator rights");
        }
        s
    } else if let [(_, m)] = items.as_slice() {
        format!(
            "{} ({})",
            mode_string(m.mode, m.is_dir),
            &octal(m.mode)[1..]
        )
    } else if items.is_empty() {
        "Can't read the permissions".into()
    } else {
        "A change applies to every selected item".into()
    };
    let unreadable = perms.paths.len() - items.len();
    if unreadable > 0 && !items.is_empty() {
        summary.push_str(&format!(
            " ({} can't be read)",
            group_digits(unreadable as u64)
        ));
    }
    perms
        .apply_row
        .set_title(if edit.is_empty() { "Current" } else { "Change" });
    perms.apply_row.set_subtitle(&summary);
    perms.apply_button.set_visible(perms.hooks.apply.is_some());
    perms
        .apply_button
        .set_sensitive(editable && !edit.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;

    const UX: u32 = 0o100;
    const GW: u32 = 0o020;
    const OR: u32 = 0o004;

    #[test]
    fn combined_state_across_items() {
        assert_eq!(combined(&[0o644, 0o644], OR), Tri::On);
        assert_eq!(combined(&[0o644, 0o640], OR), Tri::Mixed);
        assert_eq!(combined(&[0o640], OR), Tri::Off);
        assert_eq!(combined(&[], OR), Tri::Off);
    }

    #[test]
    fn requests_that_change_nothing_are_dropped() {
        let modes = [0o644, 0o640];
        let mut edit = PermEdit::default();
        edit.request(&modes, PERM_BITS[0][0], true); // owner read: already on everywhere
        assert!(edit.is_empty());
        edit.request(&modes, OR, true); // mixed → on
        assert_eq!(edit, PermEdit { set: OR, clear: 0 });
        assert_eq!(edit.shown(&modes, OR), Tri::On);
        edit.request(&modes, OR, false); // flips the request, not stacked
        assert_eq!(edit, PermEdit { set: 0, clear: OR });
        edit.request(&[0o640], OR, false);
        assert!(edit.is_empty(), "already off on every item");
    }

    #[test]
    fn settle_drops_what_the_disk_now_shows() {
        let mut edit = PermEdit {
            set: UX | GW,
            clear: OR,
        };
        edit.settle(&[0o764, 0o760]);
        // u+x done on both; g+w done; o-r still pending on the first.
        assert_eq!(edit, PermEdit { set: 0, clear: OR });
        edit.settle(&[0o760]);
        assert!(edit.is_empty());
    }

    #[test]
    fn edits_apply_bitwise_and_leave_special_bits() {
        let edit = PermEdit {
            set: UX | GW,
            clear: OR,
        };
        assert_eq!(edit.apply(0o644), 0o760);
        assert_eq!(edit.apply(0o2755), 0o2771);
    }

    #[test]
    fn symbolic_mode_names_each_class_explicitly() {
        assert_eq!(
            PermEdit {
                set: UX | GW,
                clear: OR
            }
            .symbolic(),
            "u+x,g+w,o-r"
        );
        assert_eq!(
            PermEdit {
                set: 0o111,
                clear: 0o022
            }
            .symbolic(),
            "u+x,g+x,g-w,o+x,o-w"
        );
        assert_eq!(
            PermEdit {
                set: 0o700,
                clear: 0
            }
            .symbolic(),
            "u+rwx"
        );
        assert_eq!(PermEdit::default().symbolic(), "");
    }

    #[test]
    fn octal_and_ls_strings() {
        assert_eq!(octal(0o644), "00644");
        assert_eq!(octal(0o2755), "02755");
        assert_eq!(octal(0o100644), "00644", "file-type bits are dropped");
        assert_eq!(mode_string(0o755, true), "drwxr-xr-x");
        assert_eq!(mode_string(0o644, false), "-rw-r--r--");
        assert_eq!(mode_string(0o4755, false), "-rwsr-xr-x");
        assert_eq!(mode_string(0o2745, true), "drwxr-Sr-x");
        assert_eq!(mode_string(0o1777, true), "drwxrwxrwt");
    }

    #[test]
    fn digits_are_grouped_in_threes() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1,000");
        assert_eq!(group_digits(1_234_567), "1,234,567");
    }

    #[cfg(feature = "console")]
    #[test]
    fn chmod_pair_quotes_paths_and_restores_each_items_own_mode() {
        let change = PermissionChange {
            items: vec![
                (PathBuf::from("/d/a file"), 0o644),
                (PathBuf::from("/d/it's"), 0o600),
                (PathBuf::from("/d/-dash"), 0o644),
                (PathBuf::from("/d/already"), 0o664),
            ],
            edit: PermEdit { set: GW, clear: 0 },
        };
        let (forward, inverse, paths) = chmod_commands(&change).unwrap();
        // The item that already has g+w is left out of both directions.
        assert_eq!(forward, r"chmod g+w -- '/d/a file' '/d/it'\''s' '/d/-dash'");
        assert_eq!(
            inverse,
            r"s=0; chmod 00600 -- '/d/it'\''s' || s=1; chmod 00644 -- '/d/a file' '/d/-dash' || s=1; exit $s"
        );
        assert_eq!(paths.len(), 3);
        let no_change = PermissionChange {
            items: vec![(PathBuf::from("/d/x"), 0o664)],
            edit: PermEdit { set: GW, clear: 0 },
        };
        assert!(chmod_commands(&no_change).is_none());
    }

    #[cfg(feature = "console")]
    #[test]
    fn chmod_pair_round_trips_on_disk() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("astrolabe_chmod_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a b");
        let b = dir.join("it's");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"x").unwrap();
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o7777;
        let change = PermissionChange {
            items: vec![(a.clone(), 0o644), (b.clone(), 0o600)],
            edit: PermEdit { set: UX, clear: OR },
        };
        let (forward, inverse, _) = chmod_commands(&change).unwrap();
        let sh = |cmd: &str| {
            assert!(std::process::Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .status()
                .unwrap()
                .success())
        };
        sh(&forward);
        assert_eq!((mode(&a), mode(&b)), (0o740, 0o700));
        sh(&inverse);
        assert_eq!((mode(&a), mode(&b)), (0o644, 0o600));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn walk_counts_contents_once_and_stops_on_cancel() {
        let dir = std::env::temp_dir().join(format!("astrolabe_walk_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a"), [0u8; 100]).unwrap();
        std::fs::write(dir.join("sub/b"), [0u8; 50]).unwrap();
        std::fs::hard_link(dir.join("a"), dir.join("sub/a-link")).unwrap();
        std::os::unix::fs::symlink(dir.join("a"), dir.join("link")).unwrap();
        let tally = Tally::default();
        walk(std::slice::from_ref(&dir), &tally, &AtomicBool::new(false));
        // a (with its hard link, once), sub/b and the symlink are files; sub is a
        // folder. The symlink counts its own (short) length.
        assert_eq!(tally.files.load(Ordering::Relaxed), 3);
        assert_eq!(tally.dirs.load(Ordering::Relaxed), 1);
        let link_len = std::fs::symlink_metadata(dir.join("link")).unwrap().len();
        assert_eq!(tally.bytes.load(Ordering::Relaxed), 150 + link_len);
        let cancelled = Tally::default();
        walk(
            std::slice::from_ref(&dir),
            &cancelled,
            &AtomicBool::new(true),
        );
        assert_eq!(cancelled.files.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
