// SPDX-License-Identifier: MPL-2.0
//! Action plumbing for the command surface (the `console` feature): the
//! reversible-action model (undo/redo), the overwrite guard, the `pkexec`
//! elevation wrap, and the small pure helpers that build the shell commands GUI
//! actions run (trash / copy / move / rename / compress) and parse a few inputs
//! (`cd`, search). Kept out of `app.rs` because they're self-contained and pure —
//! the module is gated on `console`, so the per-item `#[cfg]`s aren't repeated.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use relm4::gtk::{gio, glib, prelude::*};

/// Whether the held clipboard set will be copied or moved on paste.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipMode {
    Copy,
    Move,
}

/// A reversible action as a pair — the `forward` command it performs and the
/// `inverse` that reverses it — plus what each direction needs permission for: the
/// directories they write to and the paths whose attributes they change (the same in
/// both directions, since reversing touches the same places), so either direction
/// elevates via `pkexec` when needed. Undo runs the inverse, redo re-runs the
/// forward; an entry moves between the undo and redo stacks rather than being
/// rebuilt. Committed to a stack only once its command *succeeds*, so a failed or
/// polkit-cancelled run changes neither stack.
#[derive(Debug, Clone)]
pub(crate) struct Reversible {
    pub forward: String,
    pub inverse: Inverse,
    pub write_dirs: Vec<PathBuf>,
    /// The overwrite check for **redoing** (the paths `forward` creates), so a redo
    /// re-decides against the *current* filesystem instead of replaying blindly.
    pub redo_check: OverwriteCheck,
    /// Source → target pairs whose growth shows the action's progress while it runs
    /// (copies and moves); empty for actions that finish at once.
    pub progress: Vec<(PathBuf, PathBuf)>,
    /// The overwrite check for **undoing** (the paths `inverse` creates) — the
    /// symmetric guard, so an undo (an `mv` back) can't silently clobber either.
    pub undo_check: OverwriteCheck,
    /// Paths whose attributes the commands change in place (`chmod`). Changing a
    /// mode takes *ownership* of the path — the parent's writability is irrelevant —
    /// so these elevate when the user doesn't own one (see [`Reversible::elevate`]).
    /// Empty for actions that add, remove or rename entries.
    pub attr_targets: Vec<PathBuf>,
}

impl Reversible {
    pub(crate) fn new(
        forward: String,
        inverse: Inverse,
        write_dirs: Vec<PathBuf>,
        redo_check: OverwriteCheck,
        undo_check: OverwriteCheck,
    ) -> Self {
        Reversible {
            forward,
            inverse,
            write_dirs,
            redo_check,
            undo_check,
            progress: Vec::new(),
            attr_targets: Vec::new(),
        }
    }

    /// The same action, also needing ownership of `paths` (an attribute change).
    pub(crate) fn changing_attributes_of(mut self, paths: Vec<PathBuf>) -> Self {
        self.attr_targets = paths;
        self
    }

    /// `cmd` (this action's forward or inverse) wrapped in `pkexec` when running it
    /// needs rights the user lacks — the padlock-state → elevation tie (P8): a write
    /// directory that isn't user-writable, or an attribute target the user doesn't
    /// own. Checked against the filesystem *now*, at each run (forward, undo, redo).
    ///
    /// `pkexec` (not `sudo`) because the app is a Wayland GUI with no controlling TTY:
    /// a polkit agent prompts graphically, whereas `sudo` would block reading a
    /// password from a stdin that isn't there. The wrap is the single uniform form
    /// `pkexec sh -c '<cmd>'`, which also covers the subshell that `compress` builds;
    /// the inner command keeps its `--` and per-path quoting, and the whole command is
    /// one shell-quoted argument, so the path-safety invariant survives the wrap.
    /// Returns `cmd` unchanged when the user already has every right it needs.
    pub(crate) fn elevate(&self, cmd: String) -> String {
        let needs = self.write_dirs.iter().any(|d| !dir_user_writable(d))
            || self.attr_targets.iter().any(|p| !user_owns(p));
        if needs {
            pkexec(&cmd)
        } else {
            cmd
        }
    }

    /// Show progress while this runs, measured as the targets' size against the
    /// sources'.
    pub(crate) fn watching(mut self, pairs: Vec<(PathBuf, PathBuf)>) -> Self {
        self.progress = pairs;
        self
    }

    /// Call right before the forward (or a redo) runs: remember which trash entries
    /// already exist for the paths this action trashes, so undo restores exactly the
    /// entry *this* run created — not an older same-named one.
    pub(crate) fn before_forward(&mut self) {
        if !self.inverse.restore.is_empty() {
            self.inverse.known = trash_entries(&self.inverse.restore)
                .into_iter()
                .map(|e| e.uri)
                .collect();
        }
    }
}

/// How to reverse an action: an optional shell command (move back, trash copies,
/// `rmdir`) run first, then a restore from the trash of every path the forward
/// trashed. Trash URIs aren't known until the forward has run, so the restore is
/// resolved into `gio trash --restore <uri>` commands at undo time (`resolve`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Inverse {
    pub cmd: Option<String>,
    /// Original paths the forward moved to the trash.
    pub restore: Vec<PathBuf>,
    /// Trash URIs for those paths that predate the forward (see `before_forward`).
    pub known: HashSet<String>,
}

impl Inverse {
    pub(crate) fn cmd(cmd: String) -> Self {
        Inverse {
            cmd: Some(cmd),
            ..Default::default()
        }
    }

    pub(crate) fn restore(paths: Vec<PathBuf>) -> Self {
        Inverse {
            restore: paths,
            ..Default::default()
        }
    }

    /// The shell command that reverses the action now, and the trashed paths that
    /// can't be restored because their trash entry is gone (the trash was emptied,
    /// the item restored by hand, or nothing was trashed because a redo found it
    /// already gone). Those are skipped; when nothing at all is left to run, this is
    /// an error message for the log.
    pub(crate) fn resolve(&self) -> Result<(String, Vec<PathBuf>), String> {
        let mut parts: Vec<String> = self.cmd.iter().cloned().collect();
        let mut missing = Vec::new();
        if !self.restore.is_empty() {
            let entries = trash_entries(&self.restore);
            for p in &self.restore {
                let newest = entries
                    .iter()
                    .filter(|e| e.orig == *p && !self.known.contains(&e.uri))
                    .max_by_key(|e| e.deleted);
                match newest {
                    Some(e) => parts.push(format!("gio trash --restore {}", shell_quote(&e.uri))),
                    None => missing.push(p.clone()),
                }
            }
        }
        if parts.is_empty() {
            return Err(match missing.first() {
                Some(p) => format!("can't undo: “{}” is no longer in your Trash", p.display()),
                None => "nothing to undo".into(),
            });
        }
        Ok((parts.join(" && "), missing))
    }
}

/// One item in the trash: its `trash:///` URI, original path and deletion time.
struct TrashEntry {
    uri: String,
    orig: PathBuf,
    deleted: i64,
}

/// The trash entries whose original path is one of `origs`. Enumerates `trash:///`,
/// which spans the home trash and every mounted volume's trash.
fn trash_entries(origs: &[PathBuf]) -> Vec<TrashEntry> {
    let wanted: HashSet<&Path> = origs.iter().map(PathBuf::as_path).collect();
    let trash = gio::File::for_uri("trash:///");
    let Ok(children) = trash.enumerate_children(
        "standard::name,trash::orig-path,trash::deletion-date",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
    ) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    while let Ok(Some(info)) = children.next_file(gio::Cancellable::NONE) {
        let Some(orig) = info
            .attribute_byte_string("trash::orig-path")
            .map(|s| PathBuf::from(s.as_str()))
        else {
            continue;
        };
        if !wanted.contains(orig.as_path()) {
            continue;
        }
        let deleted = info.deletion_date().map(|d| d.to_unix()).unwrap_or(0);
        out.push(TrashEntry {
            uri: trash.child(info.name()).uri().to_string(),
            orig,
            deleted,
        });
    }
    out
}

/// Whether running a command direction could overwrite, and if so which paths to
/// re-check first. `Skip` = it can't clobber (trash / `rmdir` / restore / trashing
/// a copy); `Targets` = the paths this direction *creates*, checked for existence
/// so we ask Replace/Cancel before clobbering anything that appeared since. Symmetric
/// across forward (the dialog at issue time), redo, and undo — the one promise
/// "the app never silently overwrites on copy/move" holds in every direction.
#[derive(Debug, Clone)]
pub(crate) enum OverwriteCheck {
    Skip,
    Targets(Vec<PathBuf>),
}

impl OverwriteCheck {
    /// The subset of the target paths that already exist (an empty result ⇒ run
    /// without prompting).
    pub(crate) fn conflicts(&self) -> Vec<PathBuf> {
        match self {
            OverwriteCheck::Skip => Vec::new(),
            OverwriteCheck::Targets(paths) => {
                paths.iter().filter(|p| p.exists()).cloned().collect()
            }
        }
    }
}

/// What a finished command means for the undo/redo stacks (carried through
/// execution and applied on completion, so the move between stacks is gated on the
/// command actually succeeding).
#[derive(Debug, Clone)]
pub(crate) enum UndoCommit {
    /// A fresh forward action: on success it becomes undoable and starts a new
    /// branch (the redo stack is cleared); on failure, nothing changes.
    Action(Reversible),
    /// An undo just ran: on success the entry becomes redoable; on failure it goes
    /// back onto the undo stack (the world didn't change, so it's still undoable).
    Undo(Reversible),
    /// A redo just ran: success → undoable again; failure → back onto the redo stack.
    Redo(Reversible),
}

/// Single-quote `s` for safe inclusion in a `sh -c` command line, escaping any
/// embedded single quote (`'` → `'\''`). Used to build action commands (trash,
/// etc.) from arbitrary paths.
pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Shell-quote each path and join with spaces — the argument list for an action
/// command (trash / paste / drop).
pub(crate) fn quote_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| shell_quote(&p.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The distinct parent directories of `paths`. Removing, renaming, or trashing an
/// entry modifies its *parent*, so the parent's writability is what an elevation
/// check must look at (not the entry's own).
pub(crate) fn parent_dirs(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = paths
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Whether the current user can create/remove entries in `dir` — GIO
/// `access::can-write`, the same attribute the column padlock surfaces. An absent
/// attribute is treated as writable, so a filesystem that doesn't report it never
/// triggers a gratuitous prompt.
fn dir_user_writable(dir: &Path) -> bool {
    match gio::File::for_path(dir).query_info(
        "access::can-write",
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    ) {
        Ok(info) => !info.has_attribute("access::can-write") || info.boolean("access::can-write"),
        Err(_) => true,
    }
}

/// Whether the current user may change `path`'s mode: they own it (following a
/// symlink, as `chmod` does), or are root. A path that can't be read is treated as
/// owned, so a vanished file fails visibly rather than raising a gratuitous prompt.
pub(crate) fn user_owns(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map_or(true, |m| crate::util::euid_owns(m.uid()))
}

/// `cmd` as one `pkexec sh -c` argument (see `Reversible::elevate`).
fn pkexec(cmd: &str) -> String {
    format!("pkexec sh -c {}", shell_quote(cmd))
}

/// `cmd` elevated when a directory it writes to isn't user-writable — for the one
/// action that isn't reversible (a permanent delete); reversible ones use
/// `Reversible::elevate`.
pub(crate) fn elevate_for_writes(cmd: String, write_dirs: &[PathBuf]) -> String {
    if write_dirs.iter().any(|d| !dir_user_writable(d)) {
        pkexec(&cmd)
    } else {
        cmd
    }
}

/// A planned copy or move of `srcs` into a directory: each source paired with the
/// path it lands at, the existing entries that landing would overwrite, and the
/// targets two sources would both land on (the transfer must be refused: the second
/// would silently overwrite the first). Copying an item into its own directory makes
/// a "name (copy)" duplicate (the gesture behind Ctrl+C, Ctrl+V in one folder);
/// moving it there is a no-op, so it is left out, as is any item that would land
/// inside itself.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Transfer {
    pub pairs: Vec<(PathBuf, PathBuf)>,
    pub conflicts: Vec<PathBuf>,
    pub clashes: Vec<PathBuf>,
}

/// Plan the transfer. `taken` holds targets of transfers still running: they count
/// as existing, so two quick pastes can't pick the same "(copy)" name or overwrite
/// each other.
pub(crate) fn plan_transfer(
    srcs: &[PathBuf],
    dest: &Path,
    mode: ClipMode,
    taken: &HashSet<PathBuf>,
) -> Transfer {
    let exists = |p: &Path| taken.contains(p) || std::fs::symlink_metadata(p).is_ok();
    let mut pairs = Vec::new();
    let mut conflicts = Vec::new();
    let mut clashes = Vec::new();
    let mut planned: HashSet<PathBuf> = HashSet::new();
    for src in srcs {
        let Some(name) = src.file_name() else { continue };
        // Never into itself or below itself (`cp -r a a/b` recurses forever).
        if dest.starts_with(src) {
            continue;
        }
        let target = if src.parent() == Some(dest) {
            if mode == ClipMode::Move {
                continue;
            }
            copy_name(dest, src, |p| exists(p) || planned.contains(p))
        } else {
            let target = dest.join(name);
            if exists(&target) {
                conflicts.push(target.clone());
            }
            target
        };
        if !planned.insert(target.clone()) {
            clashes.push(target);
            continue;
        }
        pairs.push((src.clone(), target));
    }
    Transfer {
        pairs,
        conflicts,
        clashes,
    }
}

/// A free "stem (copy).ext" name for a duplicate of `src` in `dir`, then
/// "stem (copy 2).ext", and so on, skipping names `taken` reports as used.
fn copy_name(dir: &Path, src: &Path, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && !src.is_dir() => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    let mut candidate = dir.join(format!("{stem} (copy){ext}"));
    let mut n = 2;
    while taken(&candidate) {
        candidate = dir.join(format!("{stem} (copy {n}){ext}"));
        n += 1;
    }
    candidate
}

impl Transfer {
    /// The reversible action for this transfer. With `replace`, the conflicting
    /// entries are first moved to the trash (so Replace on a folder swaps it whole
    /// instead of merging into it), and undo restores them. Each item is copied or
    /// moved onto its exact target with `-T`, so an existing directory at the target
    /// is never descended into.
    pub(crate) fn reversible(
        &self,
        mode: ClipMode,
        dest: &Path,
        replace: bool,
    ) -> Option<Reversible> {
        if self.pairs.is_empty() {
            return None;
        }
        let verb = match mode {
            ClipMode::Copy => "cp -r -T",
            ClipMode::Move => "mv -T",
        };
        let trashed = if replace {
            self.conflicts.clone()
        } else {
            Vec::new()
        };
        let mut steps: Vec<String> = Vec::new();
        if !trashed.is_empty() {
            // `-f`: a redo after the user removed a conflict by hand still runs.
            steps.push(format!("gio trash -f -- {}", quote_paths(&trashed)));
        }
        for (src, target) in &self.pairs {
            steps.push(format!(
                "{verb} -- {} {}",
                shell_quote(&src.to_string_lossy()),
                shell_quote(&target.to_string_lossy())
            ));
        }
        let srcs: Vec<PathBuf> = self.pairs.iter().map(|(s, _)| s.clone()).collect();
        let targets: Vec<PathBuf> = self.pairs.iter().map(|(_, t)| t.clone()).collect();
        let (undo_cmd, mut write_dirs, undo_check) = match mode {
            // Undo moves each item back (`&&`-chained, so a botched step stops the
            // rest) and re-checks the original paths before doing so.
            ClipMode::Move => (
                self.pairs
                    .iter()
                    .map(|(src, target)| {
                        format!(
                            "mv -T -- {} {}",
                            shell_quote(&target.to_string_lossy()),
                            shell_quote(&src.to_string_lossy())
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" && "),
                parent_dirs(&srcs),
                OverwriteCheck::Targets(srcs.clone()),
            ),
            // Undo trashes the copies, which can't clobber anything.
            ClipMode::Copy => (
                format!("gio trash -- {}", quote_paths(&targets)),
                Vec::new(),
                OverwriteCheck::Skip,
            ),
        };
        write_dirs.push(dest.to_path_buf());
        write_dirs.sort();
        write_dirs.dedup();
        Some(Reversible::new(
            steps.join(" && "),
            Inverse {
                cmd: Some(undo_cmd),
                restore: trashed,
                known: HashSet::new(),
            },
            write_dirs,
            // Redo re-checks the targets so it can't silently clobber an entry that
            // appeared there after the original run.
            OverwriteCheck::Targets(targets),
            undo_check,
        )
        .watching(self.pairs.clone()))
    }
}

/// The user's home trash folder of trashed items (`$XDG_DATA_HOME/Trash/files`) —
/// where the Trash favourite leads, and where Restore and Empty Trash apply.
pub(crate) fn home_trash_files() -> PathBuf {
    glib::user_data_dir().join("Trash/files")
}

/// Whether `p` lies anywhere in the home trash (`$XDG_DATA_HOME/Trash`, its
/// `files/` and `info/` included) — where ordinary file actions would break the
/// link between an item and its `.trashinfo`.
pub(crate) fn in_trash_tree(p: &Path) -> bool {
    p.starts_with(glib::user_data_dir().join("Trash"))
}

/// Whether `p` is a trashed item itself (a direct child of the trash's `files/`).
pub(crate) fn is_trashed_item(p: &Path) -> bool {
    p.parent() == Some(home_trash_files().as_path())
}

/// The command that permanently deletes trashed items through gvfs (`gio remove
/// trash:///<name>`), which removes each item's `.trashinfo` along with it.
pub(crate) fn remove_from_trash_command(items: &[PathBuf]) -> String {
    let trash = gio::File::for_uri("trash:///");
    items
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| format!("gio remove -- {}", shell_quote(&trash.child(n).uri())))
        .collect::<Vec<_>>()
        .join(" && ")
}

/// The original location of an item in the home trash, from its `.trashinfo`
/// (`Path=` is percent-encoded; absolute for the home trash).
pub(crate) fn trashed_origin(item: &Path) -> Option<PathBuf> {
    let name = item.file_name()?;
    let info = item
        .parent()?
        .parent()?
        .join("info")
        .join(format!("{}.trashinfo", name.to_string_lossy()));
    let text = std::fs::read_to_string(info).ok()?;
    let raw = text.lines().find_map(|l| l.strip_prefix("Path="))?;
    let decoded = percent_decode(raw.trim())?;
    let path = PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(
        decoded,
    ));
    path.is_absolute().then_some(path)
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// The reversible restore of `items` (paths inside the home trash's `files/`):
/// `gio trash --restore` each by its `trash:///` URI; undo trashes them again from
/// where they landed. `None` when an item has no readable origin.
pub(crate) fn restore_from_trash(items: &[PathBuf]) -> Result<Reversible, String> {
    let trash = gio::File::for_uri("trash:///");
    let mut restores = Vec::new();
    let mut origins = Vec::new();
    for item in items {
        let origin = trashed_origin(item).ok_or_else(|| {
            format!("restore: no record of where “{}” came from", item.display())
        })?;
        if std::fs::symlink_metadata(&origin).is_ok() {
            return Err(format!(
                "restore: “{}” exists again; move it away first",
                origin.display()
            ));
        }
        let name = item.file_name().unwrap_or_default();
        restores.push(format!(
            "gio trash --restore {}",
            shell_quote(&trash.child(name).uri())
        ));
        origins.push(origin);
    }
    let mut write_dirs = parent_dirs(&origins);
    write_dirs.push(home_trash_files());
    Ok(Reversible::new(
        restores.join(" && "),
        Inverse::cmd(format!("gio trash -- {}", quote_paths(&origins))),
        write_dirs,
        OverwriteCheck::Targets(origins),
        OverwriteCheck::Skip,
    ))
}

/// The apparent size of `path` and everything under it (symlinks not followed;
/// unreadable entries count as 0). For progress, where it's compared with itself.
pub(crate) fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

/// Archive suffixes bsdtar can extract, longest first so `.tar.gz` wins over `.gz`.
const ARCHIVE_SUFFIXES: &[&str] = &[
    ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz4", ".tar.lzma", ".tar.Z", ".tgz",
    ".tbz", ".tbz2", ".txz", ".tzst", ".tar", ".zip", ".7z", ".rar", ".iso", ".cpio", ".xar",
    ".cab", ".lha", ".lzh", ".deb", ".rpm", ".jar", ".apk", ".epub",
];

/// If `name` is an archive bsdtar can extract, its name without the archive suffix
/// (the folder to extract into): "photos.tar.gz" → "photos". Case-insensitive.
pub(crate) fn archive_stem(name: &str) -> Option<&str> {
    ARCHIVE_SUFFIXES.iter().find_map(|suffix| {
        let cut = name.len().checked_sub(suffix.len()).filter(|&c| c > 0)?;
        (name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(suffix))
            .then(|| &name[..cut])
    })
}

/// The command that extracts `archive` into the new folder `dest`.
pub(crate) fn extract_command(archive: &Path, dest: &Path) -> String {
    let dest_q = shell_quote(&dest.to_string_lossy());
    format!(
        "mkdir -- {dest_q} && bsdtar -x -f {} -C {dest_q}",
        shell_quote(&archive.to_string_lossy())
    )
}

/// Why `name` can't be a file name, if it can't: empty, `.`/`..`, or containing a
/// `/` or NUL (a `/` would move the item elsewhere instead of renaming it).
pub(crate) fn invalid_name(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("a name can't be empty")
    } else if name == "." || name == ".." {
        Some("“.” and “..” are reserved names")
    } else if name.contains('/') {
        Some("a name can't contain “/”")
    } else if name.contains('\0') {
        Some("a name can't contain a NUL byte")
    } else {
        None
    }
}

/// Body text for the overwrite confirmation: names the colliding items (a few,
/// then elided) and warns the replace can't be undone.
pub(crate) fn overwrite_body(conflicts: &[PathBuf]) -> String {
    let names: Vec<String> = conflicts
        .iter()
        .take(5)
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    let mut list = names.join(", ");
    if conflicts.len() > names.len() {
        list.push_str(", …");
    }
    let head = if conflicts.len() == 1 {
        format!("“{list}” already exists here.")
    } else {
        format!("{} items already exist here: {list}.", conflicts.len())
    };
    format!("{head} Replacing moves them to the Trash.")
}

/// Byte cap on a search subprocess's stream. A search is unbounded (`grep . /`,
/// `find /`), and we buffer stdout into one `String` before the row cap applies —
/// so without a cap a match-everything search could OOM at ingestion, before the
/// model's `MAX_ROWS` ever bites. Stop after this many bytes and close the pipe
/// (the producer gets `EPIPE` and exits); the truncation shows in the results title.
pub(crate) const MAX_SEARCH_BYTES: usize = 8 * 1024 * 1024; // 8 MiB

/// Read a subprocess stream to the end (or `max_bytes`, whichever comes first) as
/// a lossy-UTF-8 string. Returns `(text, truncated)`; on truncation the stream is
/// closed so the producer gets `EPIPE` and stops rather than blocking on a full pipe.
/// The bytes are decoded once at the end, so a character split across two reads
/// stays whole; a truncated read is cut back to a character boundary.
pub(crate) async fn read_stream_capped(
    stream: Option<gio::InputStream>,
    max_bytes: usize,
) -> (String, bool) {
    let mut buf: Vec<u8> = Vec::new();
    let mut truncated = false;
    if let Some(stream) = stream {
        loop {
            match stream.read_bytes_future(8192, glib::Priority::DEFAULT).await {
                Ok(bytes) if !bytes.is_empty() => {
                    buf.extend_from_slice(&bytes);
                    if buf.len() >= max_bytes {
                        truncated = true;
                        break;
                    }
                }
                _ => break,
            }
        }
        // Close the pipe so a still-running producer gets EPIPE (rather than
        // blocking once the pipe buffer fills) — this is what bounds the search.
        let _ = stream.close(gio::Cancellable::NONE);
    }
    let mut carry = Utf8Carry::default();
    let mut out = carry.push(&buf);
    if !truncated {
        out.push_str(&carry.finish()); // a genuinely incomplete tail → U+FFFD
    }
    (out, truncated)
}

/// Incremental UTF-8 decoding for a byte stream read in chunks: a character split
/// across two chunks is held back and completed by the next, instead of each half
/// becoming U+FFFD. Invalid bytes still decode to U+FFFD.
#[derive(Default)]
pub(crate) struct Utf8Carry {
    pending: Vec<u8>,
}

impl Utf8Carry {
    /// Decode `bytes` (after any held-back partial character), holding back an
    /// incomplete character at the end.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let (valid, after) = rest.split_at(e.valid_up_to());
                    out.push_str(std::str::from_utf8(valid).expect("validated prefix"));
                    match e.error_len() {
                        // Invalid bytes: replace and carry on.
                        Some(n) => {
                            out.push('\u{fffd}');
                            rest = &after[n..];
                        }
                        // An incomplete character at the end: keep it for later.
                        None => {
                            rest = after;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        out
    }

    /// End of stream: a held-back partial character is invalid → U+FFFD.
    pub(crate) fn finish(&mut self) -> String {
        let out = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        out
    }
}

/// Start the launched child in its own process group, so `stop_process_group`
/// reaches every process the shell starts (`a && b`, pipelines), not just `sh`.
pub(crate) fn own_process_group(launcher: &gio::SubprocessLauncher) {
    launcher.set_child_setup(|| {
        // SAFETY: setpgid is async-signal-safe; this runs in the forked child.
        unsafe {
            libc::setpgid(0, 0);
        }
    });
}

/// SIGTERM the process group of `proc` (started with `own_process_group`).
pub(crate) fn stop_process_group(proc: &gio::Subprocess) {
    let pid = proc.identifier().and_then(|id| id.parse::<i32>().ok());
    if let Some(pid) = pid.filter(|&p| p > 0) {
        // SAFETY: plain kill(2) on the child's own process group.
        unsafe {
            libc::kill(-pid, libc::SIGTERM);
        }
    }
}

/// If `cmd` is a recognised search, return the shell command to run for it
/// (grep/rg/ag/find/fd as typed; `locate`/`plocate` as typed — an *index-backed*
/// filename search over whatever `updatedb` indexed, answered from the plocate DB
/// rather than a live walk; `glob PAT` → `find . -name PAT`). Its output is routed to the results
/// pane rather than the transcript.
pub(crate) fn search_command(cmd: &str) -> Option<String> {
    let trimmed = cmd.trim();
    let tool = trimmed.split_whitespace().next().unwrap_or("");
    match tool {
        "grep" | "rg" | "ag" | "find" | "fd" | "fdfind" | "locate" | "plocate" | "mlocate" => {
            Some(trimmed.to_string())
        }
        "glob" => {
            let pat = trimmed[tool.len()..].trim();
            (!pat.is_empty()).then(|| format!("find . -name {}", shell_quote(pat)))
        }
        _ => None,
    }
}

/// A free path in `dir` for a new item named `stem`+`ext` — `stem.ext`, then
/// `stem 2.ext`, `stem 3.ext`, … skipping anything that already exists.
pub(crate) fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut name = format!("{stem}{ext}");
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("{stem} {n}{ext}");
        n += 1;
    }
    dir.join(name)
}

/// Whether `mise` is on PATH (commands run through `mise exec` for per-directory
/// declared env when it is).
pub(crate) fn mise_on_path() -> bool {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| dir.join("mise").is_file()))
        .unwrap_or(false)
}

/// Recognise a plain `cd` — bare, or with exactly one literal word (unquoted with
/// optional backslash escapes, or wholly '…'/"…" quoted) — and resolve its target
/// against `cwd`, so the console can navigate the browser instead of running a
/// subprocess. Returns `None` for anything else, which then runs in `sh` as typed:
/// a compound line (`cd build && make`), several words, expansions (`$HOME`,
/// globs, `~user`), `cd -` and options.
pub(crate) fn parse_cd(cmd: &str, cwd: &Path) -> Option<PathBuf> {
    let cmd = cmd.trim();
    let rest = cmd.strip_prefix("cd")?;
    if rest.is_empty() {
        return Some(glib::home_dir());
    }
    if !rest.starts_with([' ', '\t']) {
        return None; // `cdrom`, `cd;…`
    }
    let arg = cd_word(rest.trim())?;
    if arg.starts_with('-') || (arg.starts_with('~') && arg != "~" && !arg.starts_with("~/")) {
        return None;
    }
    let arg = arg.as_str();
    let target = if arg == "~" {
        glib::home_dir()
    } else if let Some(rest) = arg.strip_prefix("~/") {
        glib::home_dir().join(rest)
    } else if arg.starts_with('/') {
        PathBuf::from(arg)
    } else {
        cwd.join(arg)
    };
    // canonicalize resolves `..`/symlinks; fall back to the raw join if the path
    // doesn't exist (the browser will just show an empty column).
    Some(target.canonicalize().unwrap_or(target))
}

/// `word` as one literal shell word, or `None` if it is several words or holds
/// anything the shell would expand or treat as syntax. A leading bare `~` is kept
/// for the caller to resolve.
fn cd_word(word: &str) -> Option<String> {
    for q in ['\'', '"'] {
        if let Some(inner) = word.strip_prefix(q) {
            let inner = inner.strip_suffix(q)?;
            let special: &[char] = if q == '"' { &['"', '$', '`', '\\'] } else { &['\''] };
            return (!inner.contains(special)).then(|| inner.to_string());
        }
    }
    let mut out = String::new();
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            ' ' | '\t' | '\n' | '\'' | '"' | '$' | '`' | ';' | '&' | '|' | '<' | '>' | '('
            | ')' | '*' | '?' | '[' | ']' | '{' | '}' | '#' | '!' => return None,
            _ => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn only_cd_is_recognised() {
        assert!(parse_cd("ls -la", Path::new("/tmp")).is_none());
        assert!(parse_cd("grep cd foo", Path::new("/tmp")).is_none());
        assert!(parse_cd("cd", Path::new("/tmp")).is_some());
        assert!(parse_cd("cd ..", Path::new("/tmp")).is_some());
    }

    #[test]
    fn cd_with_more_than_one_word_runs_in_sh() {
        assert_eq!(parse_cd("cd build && make", Path::new("/tmp")), None);
    }

    #[test]
    fn stream_read_keeps_a_char_split_across_reads() {
        // `read_stream_capped` reads 8192 bytes at a time; put a 2-byte `é` across
        // the first boundary.
        let mut data = vec![b'a'; 8191];
        data.extend_from_slice("é".as_bytes());
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
        let (text, truncated) = glib::MainContext::new()
            .block_on(read_stream_capped(Some(stream.upcast()), 1 << 20));
        assert!(!truncated);
        let tail: String = text.chars().rev().take(2).collect();
        assert!(text.ends_with('é') && !text.contains('\u{fffd}'), "tail: {tail:?}");
        assert_eq!(text.len(), 8193);
    }

    #[test]
    fn stream_read_cap_cuts_at_a_char_boundary() {
        let data = "é".repeat(10_000).into_bytes(); // 20 000 bytes
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
        let (text, truncated) =
            glib::MainContext::new().block_on(read_stream_capped(Some(stream.upcast()), 8193));
        assert!(truncated);
        assert!(!text.contains('\u{fffd}'));
        assert!(text.chars().all(|c| c == 'é'));
    }

    #[test]
    fn utf8_carry_joins_split_chars() {
        let bytes = "aé€😀b".as_bytes();
        // Every split point, including mid-char ones, decodes to the same text.
        for cut in 0..=bytes.len() {
            let mut carry = Utf8Carry::default();
            let mut out = carry.push(&bytes[..cut]);
            out.push_str(&carry.push(&bytes[cut..]));
            out.push_str(&carry.finish());
            assert_eq!(out, "aé€😀b", "cut at {cut}");
        }
        // Invalid bytes still become U+FFFD, and a dangling lead byte at the end
        // is flushed by `finish`.
        let mut carry = Utf8Carry::default();
        assert_eq!(carry.push(b"a\xffb\xe2\x82"), "a\u{fffd}b");
        assert_eq!(carry.finish(), "\u{fffd}");
    }

    #[test]
    fn cd_takes_one_plain_word() {
        let cwd = Path::new("/tmp");
        assert_eq!(parse_cd("cd a; ls", cwd), None);
        assert_eq!(parse_cd("cd a b", cwd), None);
        assert_eq!(parse_cd("cd $HOME", cwd), None);
        assert_eq!(parse_cd("cd -", cwd), None);
        assert_eq!(parse_cd("cd ~other", cwd), None);
        assert_eq!(parse_cd("cd \"a\"b", cwd), None);
        assert_eq!(parse_cd("cd\tnope-dir", cwd), Some(PathBuf::from("/tmp/nope-dir")));
        assert_eq!(parse_cd("cd 'my dir'", cwd), Some(PathBuf::from("/tmp/my dir")));
        assert_eq!(parse_cd("cd \"my dir\"", cwd), Some(PathBuf::from("/tmp/my dir")));
        assert_eq!(parse_cd("cd my\\ dir", cwd), Some(PathBuf::from("/tmp/my dir")));
        assert_eq!(parse_cd("cd ~", cwd), Some(glib::home_dir()));
        assert_eq!(parse_cd("cdrom", cwd), None);
    }

    #[test]
    fn cd_resolves_relative_against_cwd() {
        assert_eq!(
            parse_cd("cd does-not-exist", Path::new("/tmp")),
            Some(PathBuf::from("/tmp/does-not-exist"))
        );
    }

    #[test]
    fn search_recognises_tools_and_index_and_glob() {
        // Live-search tools and the index-backed locate pass through verbatim.
        assert_eq!(search_command("rg foo").as_deref(), Some("rg foo"));
        assert_eq!(search_command("locate report.pdf").as_deref(), Some("locate report.pdf"));
        assert_eq!(search_command("plocate -i notes").as_deref(), Some("plocate -i notes"));
        // `glob PAT` is sugar for a name-find; an empty pattern isn't a search.
        assert_eq!(search_command("glob *.rs").as_deref(), Some("find . -name '*.rs'"));
        assert!(search_command("glob").is_none());
        // Ordinary commands aren't searches.
        assert!(search_command("ls -la").is_none());
    }

    #[test]
    fn attribute_changes_elevate_on_ownership_not_writability() {
        let dir = scratch("owned");
        let mine = dir.join("mine");
        std::fs::write(&mine, b"x").unwrap();
        let r = |targets: Vec<PathBuf>| {
            Reversible::new(
                "chmod g+w -- x".into(),
                Inverse::cmd("chmod 00644 -- x".into()),
                Vec::new(),
                OverwriteCheck::Skip,
                OverwriteCheck::Skip,
            )
            .changing_attributes_of(targets)
        };
        assert_eq!(r(vec![mine.clone()]).elevate("chmod g+w -- x".into()), "chmod g+w -- x");
        // A root-owned path (any test run but root's): chmod needs ownership.
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(
                r(vec![mine, PathBuf::from("/")]).elevate("chmod g+w -- x".into()),
                "pkexec sh -c 'chmod g+w -- x'"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `gio trash` refused the scratch file (a tmpfs `/tmp`, as on many desktops,
    /// is a system mount it won't trash on), so a trash test can't run here. CI sets
    /// `ASTROLABE_REQUIRE_TRASH`, which turns the skip into a failure.
    fn skip_without_trash() {
        assert!(
            std::env::var_os("ASTROLABE_REQUIRE_TRASH").is_none(),
            "gio trash failed, and ASTROLABE_REQUIRE_TRASH is set"
        );
        eprintln!("skipped: gio trash can't trash in {}", std::env::temp_dir().display());
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("astrolabe_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn transfer_pairs_targets_and_flags_conflicts() {
        let dir = scratch("transfer");
        std::fs::write(dir.join("here.txt"), b"x").unwrap();
        let srcs = [
            PathBuf::from("/elsewhere/here.txt"),
            PathBuf::from("/elsewhere/new.txt"),
        ];
        let t = plan_transfer(&srcs, &dir, ClipMode::Move, &HashSet::new());
        assert_eq!(t.conflicts, vec![dir.join("here.txt")]);
        assert_eq!(t.pairs[1], (srcs[1].clone(), dir.join("new.txt")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn copy_into_own_dir_duplicates_and_move_is_skipped() {
        let dir = scratch("dup");
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        std::fs::write(dir.join("a (copy).txt"), b"x").unwrap();
        let src = [dir.join("a.txt")];
        let copy = plan_transfer(&src, &dir, ClipMode::Copy, &HashSet::new());
        assert_eq!(copy.pairs, vec![(dir.join("a.txt"), dir.join("a (copy 2).txt"))]);
        assert!(copy.conflicts.is_empty());
        assert!(plan_transfer(&src, &dir, ClipMode::Move, &HashSet::new()).pairs.is_empty());
        // Never into itself.
        assert!(plan_transfer(std::slice::from_ref(&dir), &dir.join("sub"), ClipMode::Copy, &HashSet::new())
            .pairs
            .is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn replace_trashes_conflicts_first_and_undo_restores_them() {
        let dir = scratch("replace");
        std::fs::create_dir(dir.join("docs")).unwrap();
        let src = [PathBuf::from("/elsewhere/docs")];
        let t = plan_transfer(&src, &dir, ClipMode::Copy, &HashSet::new());
        let r = t.reversible(ClipMode::Copy, &dir, true).unwrap();
        let target = shell_quote(&dir.join("docs").to_string_lossy());
        assert_eq!(
            r.forward,
            format!("gio trash -f -- {target} && cp -r -T -- '/elsewhere/docs' {target}")
        );
        assert_eq!(r.inverse.cmd, Some(format!("gio trash -- {target}")));
        assert_eq!(r.inverse.restore, vec![dir.join("docs")]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn move_undo_moves_each_item_back() {
        let t = Transfer {
            pairs: vec![
                (PathBuf::from("/a/x.txt"), PathBuf::from("/dest/x.txt")),
                (PathBuf::from("/b/y.txt"), PathBuf::from("/dest/y.txt")),
            ],
            conflicts: vec![],
            clashes: vec![],
        };
        let r = t.reversible(ClipMode::Move, Path::new("/dest"), false).unwrap();
        assert_eq!(
            r.inverse.cmd.as_deref(),
            Some("mv -T -- '/dest/x.txt' '/a/x.txt' && mv -T -- '/dest/y.txt' '/b/y.txt'")
        );
        assert_eq!(
            r.write_dirs,
            vec![PathBuf::from("/a"), PathBuf::from("/b"), PathBuf::from("/dest")]
        );
    }

    #[test]
    fn same_named_sources_clash_and_running_targets_count_as_taken() {
        let dir = scratch("clash");
        let srcs = [PathBuf::from("/a/README.md"), PathBuf::from("/b/README.md")];
        let t = plan_transfer(&srcs, &dir, ClipMode::Move, &HashSet::new());
        assert_eq!(t.clashes, vec![dir.join("README.md")]);
        // A paste still running owns its "(copy)" name, so the next picks "(copy 2)".
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        let taken: HashSet<PathBuf> = [dir.join("a (copy).txt")].into();
        let t = plan_transfer(&[dir.join("a.txt")], &dir, ClipMode::Copy, &taken);
        assert_eq!(t.pairs[0].1, dir.join("a (copy 2).txt"));
        // …and a running transfer's target is a conflict for the next one.
        let taken: HashSet<PathBuf> = [dir.join("new.txt")].into();
        let t = plan_transfer(&[PathBuf::from("/x/new.txt")], &dir, ClipMode::Copy, &taken);
        assert_eq!(t.conflicts, vec![dir.join("new.txt")]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Stop must end the whole pipeline: killing only `sh` leaves `sleep` running
    /// (and holding the output pipe open).
    #[test]
    fn stop_ends_every_process_the_shell_started() {
        let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE);
        own_process_group(&launcher);
        let proc = launcher
            .spawn(&[
                std::ffi::OsStr::new("sh"),
                std::ffi::OsStr::new("-c"),
                std::ffi::OsStr::new("sleep 30 | cat; echo after"),
            ])
            .unwrap();
        let pgid: i32 = proc.identifier().unwrap().parse().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        stop_process_group(&proc);
        std::thread::sleep(std::time::Duration::from_millis(300));
        // SAFETY: kill with signal 0 only probes whether the group still exists.
        let alive = unsafe { libc::kill(-pgid, 0) } == 0;
        let _ = proc.wait(gio::Cancellable::NONE);
        assert!(!alive, "processes of group {pgid} survived the stop");
    }

    #[test]
    fn trashinfo_origin_is_percent_decoded() {
        let top = scratch("trashinfo");
        std::fs::create_dir_all(top.join("files")).unwrap();
        std::fs::create_dir_all(top.join("info")).unwrap();
        std::fs::write(
            top.join("info/a b.txt.trashinfo"),
            "[Trash Info]\nPath=/home/me/a%20b%C3%A4.txt\nDeletionDate=2026-11-20T10:00:00\n",
        )
        .unwrap();
        assert_eq!(
            trashed_origin(&top.join("files/a b.txt")),
            Some(PathBuf::from("/home/me/a bä.txt"))
        );
        assert_eq!(trashed_origin(&top.join("files/missing")), None);
        std::fs::remove_dir_all(&top).ok();
    }

    #[test]
    fn restore_puts_a_trashed_item_back_and_undo_trashes_it_again() {
        let dir = scratch("restore");
        let f = dir.join("back again.txt");
        std::fs::write(&f, b"x").unwrap();
        let gio_trash = |p: &Path| {
            std::process::Command::new("gio").arg("trash").arg(p).status().is_ok_and(|s| s.success())
        };
        if !gio_trash(&f) {
            std::fs::remove_dir_all(&dir).ok();
            return skip_without_trash();
        }
        let entry = trash_entries(std::slice::from_ref(&f)).pop().expect("trashed entry");
        let name = entry.uri.rsplit('/').next().unwrap().to_string();
        let item = home_trash_files().join(glib::uri_unescape_string(&name, None::<&str>).unwrap().as_str());
        let r = restore_from_trash(std::slice::from_ref(&item)).unwrap();
        let sh = |c: &str| std::process::Command::new("sh").arg("-c").arg(c).status().unwrap().success();
        assert!(sh(&r.forward), "{}", r.forward);
        let restored = f.exists();
        // Undo re-trashes it; clean that entry up too.
        assert!(sh(r.inverse.cmd.as_deref().unwrap()));
        let gone = !f.exists();
        for e in trash_entries(std::slice::from_ref(&f)) {
            let _ = gio::File::for_uri(&e.uri).delete(gio::Cancellable::NONE);
        }
        std::fs::remove_dir_all(&dir).ok();
        assert!(restored && gone);
    }

    #[test]
    fn tree_size_sums_files_below() {
        let dir = scratch("treesize");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/x"), [0u8; 10]).unwrap();
        std::fs::write(dir.join("a/b/y"), [0u8; 5]).unwrap();
        assert_eq!(tree_size(&dir.join("a")), 15);
        assert_eq!(tree_size(&dir.join("a/x")), 10);
        assert_eq!(tree_size(&dir.join("missing")), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn trash_paths_and_removal_go_through_gvfs() {
        let item = home_trash_files().join("a b.txt");
        assert!(is_trashed_item(&item));
        assert!(!is_trashed_item(&item.join("inner")));
        assert!(in_trash_tree(&item.join("inner")));
        assert!(in_trash_tree(&glib::user_data_dir().join("Trash/info/x.trashinfo")));
        assert!(!in_trash_tree(&glib::home_dir()));
        assert_eq!(
            remove_from_trash_command(&[item]),
            "gio remove -- 'trash:///a%20b.txt'"
        );
    }

    #[test]
    fn archive_stems() {
        assert_eq!(archive_stem("photos.tar.gz"), Some("photos"));
        assert_eq!(archive_stem("Data.ZIP"), Some("Data"));
        assert_eq!(archive_stem("a.b.tgz"), Some("a.b"));
        assert_eq!(archive_stem(".zip"), None);
        assert_eq!(archive_stem("notes.txt"), None);
        assert_eq!(archive_stem("İstanbul.zip"), Some("İstanbul"));
    }

    #[test]
    fn extract_command_unpacks_into_the_new_folder() {
        let dir = scratch("extract");
        std::fs::write(dir.join("it's.txt"), b"hi").unwrap();
        let zip = dir.join("my archive.zip");
        let made = std::process::Command::new("bsdtar")
            .current_dir(&dir)
            .args(["-a", "-c", "-f", "my archive.zip", "it's.txt"])
            .status();
        if !made.is_ok_and(|s| s.success()) {
            std::fs::remove_dir_all(&dir).ok();
            return; // no bsdtar here
        }
        let dest = dir.join("my archive");
        let ok = std::process::Command::new("sh")
            .arg("-c")
            .arg(extract_command(&zip, &dest))
            .status()
            .unwrap();
        assert!(ok.success());
        assert_eq!(std::fs::read(dest.join("it's.txt")).unwrap(), b"hi");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rename_names_are_validated() {
        assert!(invalid_name("ok name.txt").is_none());
        for bad in ["", ".", "..", "a/b", "/abs"] {
            assert!(invalid_name(bad).is_some(), "{bad:?}");
        }
    }

    /// Trash two same-named files within the same second and check that undo picks
    /// the entry *this* action created, not the older one.
    #[test]
    fn restore_resolves_the_entry_this_run_created() {
        let dir = scratch("trash");
        let f = dir.join("same.txt");
        std::fs::write(&f, b"old").unwrap();
        let trashed = |p: &Path| {
            std::process::Command::new("gio")
                .arg("trash")
                .arg(p)
                .status()
                .is_ok_and(|s| s.success())
        };
        if !trashed(&f) {
            std::fs::remove_dir_all(&dir).ok();
            return skip_without_trash();
        }
        std::fs::write(&f, b"new").unwrap();
        let mut r = Reversible::new(
            String::new(),
            Inverse::restore(vec![f.clone()]),
            vec![],
            OverwriteCheck::Skip,
            OverwriteCheck::Skip,
        );
        r.before_forward();
        assert!(trashed(&f));
        let (cmd, missing) = r.inverse.resolve().unwrap();
        assert!(missing.is_empty());
        let ok = std::process::Command::new("sh").arg("-c").arg(&cmd).status().unwrap();
        assert!(ok.success());
        let restored = std::fs::read(&f).unwrap();
        // Remove the older entry left in the trash before asserting.
        for e in trash_entries(std::slice::from_ref(&f)) {
            let _ = gio::File::for_uri(&e.uri).delete(gio::Cancellable::NONE);
        }
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(restored, b"new");
    }

    #[test]
    fn overwrite_body_singular_and_plural() {
        let one = overwrite_body(&[PathBuf::from("/a/x.txt")]);
        assert!(one.contains("“x.txt” already exists"));
        assert!(one.contains("moves them to the Trash"));
        let many = overwrite_body(&[PathBuf::from("/a/x"), PathBuf::from("/a/y")]);
        assert!(many.contains("2 items already exist"));
    }
}
