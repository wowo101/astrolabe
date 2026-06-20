//! File preview pane: a content area (image / syntax-highlighted text / a generic
//! icon for anything else) with a compact, always-visible metadata footer.
//! Hidden when a directory is selected (a column shows instead).

use std::io::Read;

use relm4::gtk::{self, gio, prelude::*};
#[cfg(feature = "syntax")]
use sourceview5::prelude::*;

/// Same width as a regular column, so the preview reads as just another column.
const WIDTH: i32 = 240;
const MAX_TEXT_BYTES: u64 = 256 * 1024;
/// Content inset, matching the columns' list padding.
const PAD: i32 = 8;

pub struct PreviewPane {
    pub widget: gtk::Box,
    stack: gtk::Stack,
    picture: gtk::Picture,
    icon: gtk::Image,
    #[cfg(feature = "syntax")]
    source_buffer: sourceview5::Buffer,
    #[cfg(not(feature = "syntax"))]
    text_buffer: gtk::TextBuffer,
    meta: gtk::Box,
}

impl PreviewPane {
    pub fn new() -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.set_width_request(WIDTH);
        widget.add_css_class("preview");
        widget.set_visible(false);

        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.set_hexpand(true);

        let picture = gtk::Picture::new();
        stack.add_named(&picture, Some("image"));

        let text_scroll = gtk::ScrolledWindow::new();
        #[cfg(feature = "syntax")]
        let source_buffer = {
            let buffer = sourceview5::Buffer::new(None);
            if let Some(scheme) = pick_scheme() {
                buffer.set_style_scheme(Some(&scheme));
            }
            let view = sourceview5::View::with_buffer(&buffer);
            view.set_editable(false);
            view.set_cursor_visible(false);
            view.set_monospace(true);
            view.set_show_line_numbers(true);
            set_text_margins(&view);
            text_scroll.set_child(Some(&view));
            buffer
        };
        #[cfg(not(feature = "syntax"))]
        let text_buffer = {
            let view = gtk::TextView::builder()
                .editable(false)
                .cursor_visible(false)
                .monospace(true)
                .build();
            set_text_margins(&view);
            let buffer = view.buffer();
            text_scroll.set_child(Some(&view));
            buffer
        };
        stack.add_named(&text_scroll, Some("text"));

        // Fallback for files we can't render inline: a big themed icon.
        let icon = gtk::Image::new();
        icon.set_pixel_size(64);
        icon.set_halign(gtk::Align::Center);
        icon.set_valign(gtk::Align::Center);
        icon.add_css_class("dim-label");
        stack.add_named(&icon, Some("none"));

        // Compact metadata footer — always visible, below the content.
        let meta = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        meta.add_css_class("preview-meta");

        widget.append(&stack);
        widget.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        widget.append(&meta);

        PreviewPane {
            widget,
            stack,
            picture,
            icon,
            #[cfg(feature = "syntax")]
            source_buffer,
            #[cfg(not(feature = "syntax"))]
            text_buffer,
            meta,
        }
    }

    pub fn hide(&self) {
        self.widget.set_visible(false);
    }

    pub fn show(&self, file: &gio::File) {
        self.widget.set_visible(true);

        let info = file
            .query_info(
                "standard::content-type,standard::size,standard::display-name,standard::icon,time::modified,time::created",
                gio::FileQueryInfoFlags::NONE,
                gio::Cancellable::NONE,
            )
            .ok();
        let content_type = info
            .as_ref()
            .and_then(|i| i.content_type())
            .map(|s| s.to_string())
            .unwrap_or_default();

        // Metadata footer is always populated.
        self.show_meta(file, info.as_ref());

        // Content area: image, then text, else a generic icon.
        if content_type.starts_with("image/") {
            if let Ok(texture) = gtk::gdk::Texture::from_file(file) {
                self.picture.set_paintable(Some(&texture));
                self.stack.set_visible_child_name("image");
                return;
            }
        }
        if is_textual(&content_type) {
            if let Some(text) = read_text(file) {
                self.set_text(&text, file, &content_type);
                self.stack.set_visible_child_name("text");
                return;
            }
        }
        if let Some(gicon) = info.as_ref().and_then(|i| i.icon()) {
            self.icon.set_from_gicon(&gicon);
        }
        self.stack.set_visible_child_name("none");
    }

    #[cfg(feature = "syntax")]
    fn set_text(&self, text: &str, file: &gio::File, content_type: &str) {
        self.source_buffer.set_text(text);
        let filename = file.basename();
        let filename = filename.as_deref().and_then(|p| p.to_str());
        let language =
            sourceview5::LanguageManager::default().guess_language(filename, Some(content_type));
        self.source_buffer.set_language(language.as_ref());
    }

    #[cfg(not(feature = "syntax"))]
    fn set_text(&self, text: &str, _file: &gio::File, _content_type: &str) {
        self.text_buffer.set_text(text);
    }

    fn show_meta(&self, file: &gio::File, info: Option<&gio::FileInfo>) {
        while let Some(child) = self.meta.first_child() {
            self.meta.remove(&child);
        }

        let name = info
            .map(|i| i.display_name().to_string())
            .or_else(|| file.basename().map(|b| b.to_string_lossy().into_owned()))
            .unwrap_or_default();
        add_meta_row(&self.meta, "Name", &name);

        if let Some(info) = info {
            if let Some(ct) = info.content_type() {
                add_meta_row(&self.meta, "Type", &ct);
            }
            add_meta_row(&self.meta, "Size", &format_size(info.size().max(0) as u64));
            if let Some(dt) = info.creation_date_time() {
                if let Ok(s) = dt.format("%Y-%m-%d %H:%M") {
                    add_meta_row(&self.meta, "Created", &s);
                }
            }
            if let Some(dt) = info.modification_date_time() {
                if let Ok(s) = dt.format("%Y-%m-%d %H:%M") {
                    add_meta_row(&self.meta, "Modified", &s);
                }
            }
        }
    }
}

fn set_text_margins(view: &impl IsA<gtk::TextView>) {
    let view = view.as_ref();
    view.set_top_margin(PAD);
    view.set_bottom_margin(PAD);
    view.set_left_margin(PAD);
    view.set_right_margin(PAD);
}

/// Pick a dark style scheme that matches the rest of the UI, with fallbacks.
#[cfg(feature = "syntax")]
fn pick_scheme() -> Option<sourceview5::StyleScheme> {
    let manager = sourceview5::StyleSchemeManager::default();
    ["Adwaita-dark", "classic-dark", "oblivion", "solarized-dark"]
        .into_iter()
        .find_map(|id| manager.scheme(id))
}

fn is_textual(content_type: &str) -> bool {
    content_type.starts_with("text/")
        || content_type.ends_with("+xml")
        || content_type.ends_with("+json")
        || matches!(
            content_type,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/toml"
                | "application/x-shellscript"
                | "application/x-yaml"
        )
}

fn read_text(file: &gio::File) -> Option<String> {
    let path = file.path()?;
    let handle = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    handle.take(MAX_TEXT_BYTES).read_to_end(&mut buf).ok()?;
    // Strict UTF-8: binary or mid-char truncation falls through to the icon page.
    String::from_utf8(buf).ok()
}

fn add_meta_row(parent: &gtk::Box, key: &str, value: &str) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let key_label = gtk::Label::builder()
        .label(key)
        .xalign(0.0)
        .width_chars(9)
        .build();
    key_label.add_css_class("dim-label");
    let value_label = gtk::Label::builder()
        .label(value)
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build();
    row.append(&key_label);
    row.append(&value_label);
    parent.append(&row);
}

fn format_size(bytes: u64) -> String {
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
