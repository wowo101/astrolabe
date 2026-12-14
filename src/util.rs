// SPDX-License-Identifier: MPL-2.0
//! Small shared helpers (pure where possible, so they're unit-testable).

use relm4::gtk::{self, gio, prelude::*};

/// Attributes requested for directory listings. Kept in one place so the column
/// view and anything reading those items agree on what's available.
///
/// We deliberately request neither `standard::icon` nor `standard::content-type`:
/// both force GIO to compute the *sniffed* content type for every entry during
/// enumeration, which dominated the load time of large directories (~850 ms for
/// ~4.7k files, vs ~70 ms without — a 12× difference). Instead we ask for the
/// cheap name/extension-based `standard::fast-content-type` and derive the icon
/// from it ourselves at bind time (only for the handful of visible rows).
///
/// `is-symlink`/`symlink-target` mark + describe links; they're cheap (an lstat
/// the enumerator already does, plus a `readlink` for the rare symlink). The type
/// of a working link is its *target's* (so a link to a dir is drillable); a link
/// whose type reports back as `symbolic-link` is **broken** (target unresolvable).
///
/// `time::created` (the statx birth time, for the Date created sort) comes from the
/// same `statx` call; filesystems that keep none (`/proc`, some network mounts)
/// leave it unset, and the sort falls back to the modification time.
pub const DIR_ATTRS: &str = "standard::name,standard::display-name,standard::type,\
standard::is-hidden,standard::fast-content-type,standard::size,standard::allocated-size,time::modified,time::created,access::can-write,\
standard::is-symlink,standard::symlink-target";

/// The `gio::File` for a directory-listing item. `GtkDirectoryList` attaches it
/// as the synthetic `"standard::file"` attribute on each `GFileInfo`.
pub fn file_of(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_object("standard::file")
        .and_downcast::<gio::File>()
}

/// Whether a listing item is a directory — *including a working symlink to one*.
///
/// This is the one place that encodes the **type-follows-the-link** invariant:
/// `GtkDirectoryList` enumerates with follow-symlinks, so a *working* link reports
/// its **target's** `standard::type` (a link to a directory is `Directory`, hence
/// drillable). The drill arrow, every dir/file branch, and the dirs-first sorter
/// all rest on this — they call `is_dir` rather than re-deriving
/// `file_type() == Directory`, so the invariant is checkable here, not folklore
/// scattered across the column code. See also [`is_broken_link`].
pub fn is_dir(info: &gio::FileInfo) -> bool {
    info.file_type() == gio::FileType::Directory
}

/// Whether a listing item is a **broken** symlink. GIO followed the link during
/// enumeration; if the type still comes back `SymbolicLink`, the target couldn't
/// be resolved (a working link would report its target's type — see [`is_dir`]).
pub fn is_broken_link(info: &gio::FileInfo) -> bool {
    info.file_type() == gio::FileType::SymbolicLink
}

/// The themed icon for a listing item, derived from `standard::fast-content-type`
/// (we don't request the expensive `standard::icon` — see `DIR_ATTRS`). A
/// directory's fast type is `inode/directory`, which maps to the folder icon, so
/// this needs no special case. Always returns an icon — a generic fallback when
/// the attribute is somehow absent — so callers can set it unconditionally and a
/// recycled row never keeps the previous item's icon.
fn icon_for(info: &gio::FileInfo) -> gio::Icon {
    info.attribute_string("standard::fast-content-type")
        .map(|ct| gio::content_type_get_icon(&ct))
        .unwrap_or_else(|| gio::ThemedIcon::new("text-x-generic").upcast())
}

/// Fuller icon themes consulted *only for file MIME icons*, in preference order —
/// the first one installed (with real MIME coverage) wins. The app's base theme
/// (Adwaita here) ships only *generic-category* MIME icons, so specific types (PDF,
/// archive, source, …) would otherwise fall back to a generic glyph. We resolve file
/// icons against one of these while leaving folders and all chrome on the base theme,
/// so the app's overall look is unchanged — only file rows gain specific icons.
const RICH_ICON_THEMES: &[&str] = &["Papirus", "Papirus-Dark", "Papirus-Light"];
/// A MIME type Adwaita lacks but a full theme carries — the probe that a candidate
/// theme actually resolved it (rather than falling through to hicolor).
const RICH_ICON_PROBE: &str = "application-pdf";
/// Row icons render at the default 16px (no CSS `-gtk-icon-size` on the list).
const ROW_ICON_PX: i32 = 16;

thread_local! {
    /// Resolved once per thread: a standalone `IconTheme` set to the first installed
    /// rich theme (sharing the base theme's search path), or `None` when none is
    /// present — in which case file icons fall back to the base theme, unchanged. A
    /// separate theme object, so consulting it never disturbs the display's theme
    /// (the chrome).
    static FILE_ICON_THEME: std::cell::OnceCell<Option<gtk::IconTheme>> =
        const { std::cell::OnceCell::new() };
}

fn file_icon_theme() -> Option<gtk::IconTheme> {
    FILE_ICON_THEME.with(|cell| {
        cell.get_or_init(|| {
            let display = gtk::gdk::Display::default()?;
            let base = gtk::IconTheme::for_display(&display);
            let paths = base.search_path();
            let theme = gtk::IconTheme::new();
            theme.set_search_path(&paths.iter().map(|p| p.as_path()).collect::<Vec<_>>());
            RICH_ICON_THEMES.iter().find_map(|name| {
                theme.set_theme_name(Some(name));
                theme.has_icon(RICH_ICON_PROBE).then(|| theme.clone())
            })
        })
        .clone()
    })
}

/// Set a listing row's icon. **Directories** (and everything, when no rich theme is
/// installed) use the app's base icon theme, so the look stays consistent; only
/// **file** MIME icons resolve against the fuller theme (see `RICH_ICON_THEMES`),
/// where the base theme would otherwise show a generic glyph. Called from `bind` for
/// visible rows only, off the cheap `fast-content-type` — so `DIR_ATTRS`'s scale
/// discipline holds (no per-entry content sniffing).
pub fn set_row_icon(image: &gtk::Image, info: &gio::FileInfo) {
    let gicon = icon_for(info);
    // Files → rich theme (if present); dirs and the no-rich-theme case → base theme.
    match (is_dir(info), file_icon_theme()) {
        (false, Some(theme)) => {
            let paintable = theme.lookup_by_gicon(
                &gicon,
                ROW_ICON_PX,
                image.scale_factor().max(1),
                gtk::TextDirection::None,
                gtk::IconLookupFlags::empty(),
            );
            image.set_paintable(Some(&paintable));
        }
        _ => image.set_from_gicon(&gicon),
    }
}

/// Scroll an adjustment to its far end (reveal the rightmost column / the current
/// breadcrumb segment), once the content just added has been laid out.
pub fn scroll_to_end(adj: &gtk::Adjustment) {
    scroll_to(adj, None);
}

/// Scroll an adjustment to `value` (clamped to its range), or its far end for
/// `None`, once the content just added has been laid out. Done from an idle, and
/// again after the next change to the adjustment's range: on a compositor the idle
/// can run before the frame that lays the new content out (frames follow the
/// display's clock), which left a just-opened preview column out of view on Wayland
/// while Broadway, drawing at once, showed it. A range that doesn't change within
/// half a second (the content already fitted) drops the second pass. Called after
/// another `scroll_to` on the same adjustment, it lands last: idles and handlers
/// run in the order they were added.
pub fn scroll_to(adj: &gtk::Adjustment, value: impl Into<Option<f64>>) {
    let value = value.into();
    let handler: std::rc::Rc<std::cell::RefCell<Option<gtk::glib::SignalHandlerId>>> =
        Default::default();
    // A set value that is reached at once (the range already fits it) needs no
    // second pass: drop the handler, so a later collapse or resize doesn't scroll
    // back to it.
    let apply = {
        let handler = handler.clone();
        move |adj: &gtk::Adjustment| {
            let (adj, handler) = (adj.clone(), handler.clone());
            gtk::glib::idle_add_local_once(move || {
                adj.set_value(value.unwrap_or_else(|| adj.upper()));
                if value.is_some_and(|v| (adj.value() - v).abs() < 0.5) {
                    if let Some(id) = handler.borrow_mut().take() {
                        adj.disconnect(id);
                    }
                }
            });
        }
    };
    apply(adj);
    let id = adj.connect_changed({
        let handler = handler.clone();
        let apply = apply.clone();
        move |adj| {
            // The range changes inside the allocation pass; scroll after it.
            apply(adj);
            if let Some(id) = handler.borrow_mut().take() {
                adj.disconnect(id);
            }
        }
    });
    *handler.borrow_mut() = Some(id);
    let adj = adj.clone();
    gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
        if let Some(id) = handler.borrow_mut().take() {
            adj.disconnect(id);
        }
    });
}

/// Terminal emulators `open_terminal` falls back to, in order, when neither
/// `$TERMINAL` nor `xdg-terminal-exec` is available. Each opens its shell in the
/// working directory it was started in.
#[cfg(feature = "console")]
const FALLBACK_TERMINALS: &[&str] = &[
    "kitty",
    "ghostty",
    "foot",
    "alacritty",
    "wezterm",
    "kgx",
    "gnome-terminal",
    "konsole",
    "xterm",
];

/// Open the user's terminal in `dir`: `$TERMINAL` if set (split on whitespace, so
/// it may carry arguments), else `xdg-terminal-exec` (the freedesktop default-
/// terminal launcher), else the first of [`FALLBACK_TERMINALS`] on `PATH`. The
/// terminal starts with `dir` as its working directory and runs the user's own
/// shell. It is spawned as a `GSubprocess`, whose child watch reaps it on exit, so
/// a closed terminal never lingers as a zombie.
#[cfg(feature = "console")]
pub fn open_terminal(dir: &std::path::Path) -> Result<(), String> {
    let from_env = std::env::var("TERMINAL")
        .ok()
        .map(|t| t.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .filter(|argv| !argv.is_empty());
    let argv = from_env
        .into_iter()
        .chain(
            std::iter::once("xdg-terminal-exec")
                .chain(FALLBACK_TERMINALS.iter().copied())
                .map(|t| vec![t.to_owned()]),
        )
        .find(|argv| gtk::glib::find_program_in_path(&argv[0]).is_some())
        .ok_or("no terminal emulator found ($TERMINAL, xdg-terminal-exec or a known one)")?;
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
    launcher.set_cwd(dir);
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    launcher.spawn(&argv).map(drop).map_err(|e| e.to_string())
}

/// Whether a file owned by `uid` is the current user's to change the mode of: they
/// own it, or are root. The one ownership test both the elevation decision and the
/// properties dialog use.
pub fn euid_owns(uid: u32) -> bool {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    euid == 0 || uid == euid
}

/// Human-readable byte size (e.g. `1.5 MB`).
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

/// Whether `p` has genuinely vanished from the filesystem — its entry is gone — as
/// opposed to merely unreadable. Uses `symlink_metadata` (lstat), so a *present* entry
/// (including a dangling symlink whose target was deleted) counts as existing; only
/// `NotFound` says it's gone. Any other error (permission, I/O, too many symlinks) is
/// treated as "still there", so a transient stat failure on a path member can't
/// collapse the whole navigation to root (the `prune_missing` over-collapse hazard).
pub fn path_vanished(p: &std::path::Path) -> bool {
    match std::fs::symlink_metadata(p) {
        Ok(_) => false,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// An entry of a folder that a context submenu mirrors (New Document's templates,
/// Scripts): a file to act on, or a sub-folder shown as a submenu.
#[cfg(feature = "console")]
#[derive(Debug, PartialEq)]
pub enum MenuFile {
    File { label: String, path: std::path::PathBuf },
    Folder { label: String, entries: Vec<MenuFile> },
}

/// The entries under `root` that `label` accepts (it returns the file's menu
/// label), sorted by label case-insensitively, skipping hidden entries, backup
/// files (`~`) and folders left empty, descending at most `depth` folder levels.
/// Symlinks are followed. Unreadable folders count as empty.
#[cfg(feature = "console")]
fn list_menu_files(
    root: &std::path::Path,
    depth: usize,
    label: &dyn Fn(&std::path::Path, &str) -> Option<String>,
) -> Vec<MenuFile> {
    let Ok(read) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<MenuFile> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.ends_with('~') {
                return None;
            }
            let path = entry.path();
            if path.is_dir() {
                let entries = if depth > 0 { list_menu_files(&path, depth - 1, label) } else { Vec::new() };
                (!entries.is_empty()).then_some(MenuFile::Folder { label: name, entries })
            } else if path.is_file() {
                label(&path, &name).map(|label| MenuFile::File { label, path })
            } else {
                None
            }
        })
        .collect();
    let key = |t: &MenuFile| match t {
        MenuFile::File { label, .. } | MenuFile::Folder { label, .. } => label.to_lowercase(),
    };
    out.sort_by_key(key);
    out
}

/// The templates under `root`, as New Document lists them: every file, labelled
/// without its extension.
#[cfg(feature = "console")]
pub fn list_templates(root: &std::path::Path, depth: usize) -> Vec<MenuFile> {
    list_menu_files(root, depth, &|_, name| {
        Some(
            std::path::Path::new(name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.to_string()),
        )
    })
}

/// The scripts under `root`, as Files' Scripts submenu lists them: executable
/// files, labelled with their full name.
#[cfg(feature = "console")]
pub fn list_scripts(root: &std::path::Path, depth: usize) -> Vec<MenuFile> {
    use std::os::unix::fs::PermissionsExt;
    list_menu_files(root, depth, &|path, name| {
        let executable = path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
        executable.then(|| name.to_string())
    })
}

/// Files' scripts folder, which Astrolabe shares so a script works in both.
#[cfg(feature = "console")]
pub fn scripts_dir() -> std::path::PathBuf {
    gtk::glib::user_data_dir().join("nautilus/scripts")
}

#[cfg(test)]
mod tests {
    use super::format_size;

    #[test]
    fn formats_sizes() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(1024 * 1024), "1.0 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[cfg(feature = "console")]
    #[test]
    fn templates_are_listed_like_files_lists_them() {
        use super::{list_templates, MenuFile};
        let root = std::env::temp_dir().join(format!("astrolabe-templates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Office/Empty")).unwrap();
        for f in ["Text File.txt", "markdown_note.md", ".hidden", "old.txt~", "Office/Letter.odt"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        let got = list_templates(&root, 3);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            got,
            vec![
                MenuFile::File { label: "markdown_note".into(), path: root.join("markdown_note.md") },
                // The empty sub-folder is dropped; the extension is not part of the label.
                MenuFile::Folder {
                    label: "Office".into(),
                    entries: vec![MenuFile::File { label: "Letter".into(), path: root.join("Office/Letter.odt") }],
                },
                MenuFile::File { label: "Text File".into(), path: root.join("Text File.txt") },
            ]
        );
    }

    #[cfg(feature = "console")]
    #[test]
    fn scripts_are_the_executable_files() {
        use super::{list_scripts, MenuFile};
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("astrolabe-scripts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Media")).unwrap();
        for (f, mode) in [("Keep.sh", 0o755), ("notes.txt", 0o644), ("Media/Transcribe", 0o700)] {
            std::fs::write(root.join(f), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(root.join(f), std::fs::Permissions::from_mode(mode)).unwrap();
        }
        // A link to an executable counts, as hatch installs them.
        std::os::unix::fs::symlink(root.join("Keep.sh"), root.join("Linked")).unwrap();
        let got = list_scripts(&root, 3);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            got,
            vec![
                // The extension stays part of the label; the plain file is left out.
                MenuFile::File { label: "Keep.sh".into(), path: root.join("Keep.sh") },
                MenuFile::File { label: "Linked".into(), path: root.join("Linked") },
                MenuFile::Folder {
                    label: "Media".into(),
                    entries: vec![MenuFile::File { label: "Transcribe".into(), path: root.join("Media/Transcribe") }],
                },
            ]
        );
    }
}

