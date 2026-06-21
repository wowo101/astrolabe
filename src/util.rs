//! Small shared helpers (pure where possible, so they're unit-testable).

use relm4::gtk::{gio, prelude::*};

/// Attributes requested for directory listings. Kept in one place so the column
/// view and anything reading those items agree on what's available.
pub const DIR_ATTRS: &str = "standard::name,standard::display-name,standard::icon,\
standard::type,standard::is-symlink,standard::is-hidden,standard::content-type,standard::size,\
access::can-write,owner::user";

/// The `gio::File` for a directory-listing item. `GtkDirectoryList` attaches it
/// as the synthetic `"standard::file"` attribute on each `GFileInfo`.
pub fn file_of(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_object("standard::file")
        .and_downcast::<gio::File>()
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
}
