// SPDX-License-Identifier: MPL-2.0
//! Favourites: a small persisted list of folder shortcuts shown in a left rail
//! (the `console` feature). Each is a `{icon, label, path}`; clicking one jumps the
//! browser there. The list is stored as escaped tab-separated lines in the user
//! config dir, so it survives across sessions; with no saved file yet it starts
//! from sensible defaults (Home and Trash). A saved empty list stays empty. The file
//! is shared by every window: each re-reads it before changing it and [`watch`]es it.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use relm4::gtk::{gio, glib};

#[derive(Clone, Debug, PartialEq)]
pub struct Favourite {
    pub path: PathBuf,
    /// A symbolic icon name from our set (see [`ICON_CHOICES`]).
    pub icon: String,
    /// Tooltip / accessible name (defaults to the folder's basename).
    pub label: String,
}

/// Symbolic icons offered by the picker — our action/view glyphs plus the common
/// folder icons. (Picking reuses the very icons the app already ships.)
pub const ICON_CHOICES: &[&str] = &[
    "user-home-symbolic",
    "folder-symbolic",
    "user-trash-symbolic",
    "user-bookmarks-symbolic",
    "starred-symbolic",
    "folder-documents-symbolic",
    "folder-download-symbolic",
    "folder-pictures-symbolic",
    "folder-music-symbolic",
    "folder-videos-symbolic",
    "drive-harddisk-symbolic",
    "system-file-manager-symbolic",
    "view-grid-symbolic",
    "utilities-terminal-symbolic",
    "package-x-generic-symbolic",
    "document-edit-symbolic",
];

/// A sensible label for `path` — its basename, or the path itself for `/`.
pub fn label_for(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn config_path() -> PathBuf {
    glib::user_config_dir()
        .join("astrolabe")
        .join("favourites")
}

/// The starting set when nothing is saved yet: Home and the user's Trash.
pub fn defaults() -> Vec<Favourite> {
    vec![
        Favourite {
            path: glib::home_dir(),
            icon: "user-home-symbolic".into(),
            label: "Home".into(),
        },
        Favourite {
            // The freedesktop user trash's files live here (under
            // `$XDG_DATA_HOME`) — a real path, so it navigates like any folder.
            path: glib::user_data_dir().join("Trash/files"),
            icon: "user-trash-symbolic".into(),
            label: "Trash".into(),
        },
    ]
}

/// Load the saved favourites; [`defaults`] only when nothing has been saved (or
/// the file can't be read).
pub fn load() -> Vec<Favourite> {
    from_file(std::fs::read_to_string(config_path()))
}

/// The favourites a read of the saved file yields: its contents, even if empty
/// (the user removed them all), or [`defaults`] when there is no readable file.
fn from_file(read: std::io::Result<String>) -> Vec<Favourite> {
    match read {
        Ok(text) => parse(&text),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("favourites unreadable, using defaults: {e}");
            }
            defaults()
        }
    }
}

/// Persist `favs` (best-effort: a failure is logged, not fatal — favourites are a
/// convenience). Written to a temporary file and renamed into place, so a crash
/// mid-write can't leave a truncated list. A symlinked file (a dotfiles manager's
/// link) is resolved first, so the link survives and its target is updated.
pub fn save(favs: &[Favourite]) {
    let path = config_path();
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let tmp = path.with_extension("tmp");
    let result = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&tmp, serialise(favs)))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = result {
        tracing::warn!(?path, "saving favourites failed: {e}");
    }
}

/// Call `on_change` whenever the saved favourites file changes — another window
/// saved, or it was edited by hand. Watches the resolved file (a dotfiles link's
/// target, which is where [`save`] writes). Keep the monitor alive for as long as
/// the watch should last; `None` if the file can't be watched.
pub fn watch(on_change: impl Fn() + 'static) -> Option<gio::FileMonitor> {
    use relm4::gtk::prelude::{FileExt, FileMonitorExt};
    let path = config_path();
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let monitor = gio::File::for_path(&path)
        .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .inspect_err(|e| tracing::warn!(?path, "can't watch favourites: {e}"))
        .ok()?;
    monitor.connect_changed(move |_, _, _, event| {
        if event != gio::FileMonitorEvent::Changed {
            on_change();
        }
    });
    Some(monitor)
}

/// One `icon<TAB>label<TAB>path` line per favourite, label and path [`escape`]d.
fn serialise(favs: &[Favourite]) -> String {
    favs.iter()
        .map(|f| {
            format!(
                "{}\t{}\t{}\n",
                f.icon,
                escape(f.label.as_bytes()),
                escape(f.path.as_os_str().as_bytes())
            )
        })
        .collect()
}

/// Parse the saved file: one favourite per valid line (see [`parse_line`]).
fn parse(text: &str) -> Vec<Favourite> {
    text.lines().filter_map(parse_line).collect()
}

/// Parse one `icon<TAB>label<TAB>path` line (label may be empty; icon/path not).
/// The path is taken exactly as written — no trimming — after unescaping.
fn parse_line(line: &str) -> Option<Favourite> {
    let mut parts = line.splitn(3, '\t');
    let icon = parts.next()?.trim().to_string();
    let label = String::from_utf8_lossy(&unescape(parts.next()?)).into_owned();
    let path = PathBuf::from(OsString::from_vec(unescape(parts.next()?)));
    if icon.is_empty() || path.as_os_str().is_empty() {
        return None;
    }
    Some(Favourite { icon, label, path })
}

/// Escape a field so it can't break the line format and survives any bytes:
/// backslash, tab, newline and carriage return become `\\`, `\t`, `\n`, `\r`,
/// and bytes that aren't valid UTF-8 (possible in a path) become `\xHH`.
fn escape(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '\t' => out.push_str("\\t"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                c => out.push(c),
            }
        }
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

/// Reverse [`escape`]. A backslash not starting a known escape is kept as is, so
/// an unescaped line reads back verbatim unless it happens to contain one of the
/// escape sequences.
fn unescape(field: &str) -> Vec<u8> {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = match (bytes[i], bytes.get(i + 1)) {
            (b'\\', Some(b'\\')) => Some((b'\\', 2)),
            (b'\\', Some(b't')) => Some((b'\t', 2)),
            (b'\\', Some(b'n')) => Some((b'\n', 2)),
            (b'\\', Some(b'r')) => Some((b'\r', 2)),
            (b'\\', Some(b'x')) => field
                .get(i + 2..i + 4)
                .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .map(|b| (b, 4)),
            _ => None,
        };
        match decoded {
            Some((b, len)) => {
                out.push(b);
                i += len;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fav(icon: &str, label: &str, path: PathBuf) -> Favourite {
        Favourite {
            icon: icon.into(),
            label: label.into(),
            path,
        }
    }

    #[test]
    fn round_trips_awkward_labels_and_paths() {
        let favs = vec![
            fav("folder-symbolic", "tab\there, new\nline, back\\slash", PathBuf::from("/srv/a\tb")),
            fav("folder-symbolic", "spaces", PathBuf::from("/srv/ padded ")),
            fav(
                "folder-symbolic",
                "not utf-8",
                PathBuf::from(OsString::from_vec(b"/srv/caf\xe9".to_vec())),
            ),
            fav("folder-symbolic", "", PathBuf::from("/srv/x\\ty")),
        ];
        let text = serialise(&favs);
        assert_eq!(text.lines().count(), favs.len(), "one line per favourite: {text:?}");
        assert_eq!(parse(&text), favs);
    }

    #[test]
    fn reads_unescaped_lines() {
        let f = parse_line("user-home-symbolic\tHome\t/home/me").unwrap();
        assert_eq!(f, fav("user-home-symbolic", "Home", PathBuf::from("/home/me")));
        // Backslashes outside an escape sequence are literal.
        assert_eq!(unescape(r"a\qb\x+f\xZ\"), br"a\qb\x+f\xZ\".to_vec());
        assert_eq!(unescape(r"\x41\\"), b"A\\".to_vec());
    }

    #[test]
    fn rejects_incomplete_lines() {
        assert!(parse_line("only-icon").is_none());
        assert!(parse_line("\tlabel\t/path").is_none()); // empty icon
        assert!(parse_line("icon\tlabel\t").is_none()); // empty path
    }

    #[test]
    fn an_empty_saved_list_stays_empty() {
        assert_eq!(from_file(Ok(String::new())), Vec::new());
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(from_file(Err(missing)), defaults());
    }
}
