//! Favourites: a small persisted list of folder shortcuts shown in a left rail
//! (the `console` feature). Each is a `{icon, label, path}`; clicking one jumps the
//! browser there. The list is stored as tab-separated lines in the user config dir,
//! so it survives across sessions; missing/empty falls back to sensible defaults
//! (Home and Trash).

use std::path::{Path, PathBuf};

use relm4::gtk::glib;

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
        .join("space-explorer")
        .join("favourites")
}

/// The starting set when nothing is saved yet: Home and the user's Trash.
pub fn defaults() -> Vec<Favourite> {
    let home = glib::home_dir();
    vec![
        Favourite {
            path: home.clone(),
            icon: "user-home-symbolic".into(),
            label: "Home".into(),
        },
        Favourite {
            // The freedesktop user trash's files live here — a real path under `/`,
            // so it navigates like any folder.
            path: home.join(".local/share/Trash/files"),
            icon: "user-trash-symbolic".into(),
            label: "Trash".into(),
        },
    ]
}

/// Load the saved favourites, or [`defaults`] if the file is missing/empty.
pub fn load() -> Vec<Favourite> {
    let Ok(text) = std::fs::read_to_string(config_path()) else {
        return defaults();
    };
    let favs: Vec<Favourite> = text.lines().filter_map(parse_line).collect();
    if favs.is_empty() {
        defaults()
    } else {
        favs
    }
}

/// Persist `favs` (best-effort; a write failure is silent — favourites are a
/// convenience, not state we can't lose).
pub fn save(favs: &[Favourite]) {
    let path = config_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body: String = favs
        .iter()
        .map(|f| format!("{}\t{}\t{}\n", f.icon, f.label, f.path.display()))
        .collect();
    let _ = std::fs::write(path, body);
}

/// Parse one `icon<TAB>label<TAB>path` line (label may be empty; icon/path not).
fn parse_line(line: &str) -> Option<Favourite> {
    let mut parts = line.splitn(3, '\t');
    let icon = parts.next()?.trim().to_string();
    let label = parts.next()?.to_string();
    let path = parts.next()?.trim();
    if icon.is_empty() || path.is_empty() {
        return None;
    }
    Some(Favourite {
        icon,
        label,
        path: PathBuf::from(path),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_line() {
        let line = "user-home-symbolic\tHome\t/home/me";
        let f = parse_line(line).unwrap();
        assert_eq!(f.icon, "user-home-symbolic");
        assert_eq!(f.label, "Home");
        assert_eq!(f.path, PathBuf::from("/home/me"));
        // serialised form matches what `save` writes (minus the trailing newline).
        assert_eq!(
            format!("{}\t{}\t{}", f.icon, f.label, f.path.display()),
            line
        );
    }

    #[test]
    fn rejects_incomplete_lines() {
        assert!(parse_line("only-icon").is_none());
        assert!(parse_line("\tlabel\t/path").is_none()); // empty icon
        assert!(parse_line("icon\tlabel\t").is_none()); // empty path
    }
}
