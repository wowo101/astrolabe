//! File preview pane: shows a selected file's contents (image or text), falling
//! back to metadata. Hidden when a directory is selected (a column shows instead).

use std::io::Read;

use relm4::gtk::{self, gio, prelude::*};

/// Roughly double a regular column (240) so previews have room to breathe.
const WIDTH: i32 = 480;
const MAX_TEXT_BYTES: u64 = 256 * 1024;

pub struct PreviewPane {
    pub widget: gtk::Box,
    stack: gtk::Stack,
    picture: gtk::Picture,
    text: gtk::TextView,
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

        let text = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .build();
        text.add_css_class("preview-text");
        let text_scroll = gtk::ScrolledWindow::builder().child(&text).build();
        stack.add_named(&text_scroll, Some("text"));

        let meta = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .valign(gtk::Align::Start)
            .build();
        meta.set_margin_top(12);
        meta.set_margin_start(12);
        meta.set_margin_end(12);
        stack.add_named(&meta, Some("meta"));

        widget.append(&stack);

        PreviewPane {
            widget,
            stack,
            picture,
            text,
            meta,
        }
    }

    pub fn hide(&self) {
        self.widget.set_visible(false);
    }

    pub fn show(&self, file: &gio::File) {
        self.widget.set_visible(true);

        let info = file.query_info(
            "standard::content-type,standard::size,standard::display-name,time::modified",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        );
        let content_type = info
            .as_ref()
            .ok()
            .and_then(|i| i.content_type())
            .map(|s| s.to_string())
            .unwrap_or_default();

        if content_type.starts_with("image/") {
            if let Ok(texture) = gtk::gdk::Texture::from_file(file) {
                self.picture.set_paintable(Some(&texture));
                self.stack.set_visible_child_name("image");
                return;
            }
        }

        if is_textual(&content_type) {
            if let Some(text) = read_text(file) {
                self.text.buffer().set_text(&text);
                self.stack.set_visible_child_name("text");
                return;
            }
        }

        self.show_meta(file, info.ok().as_ref());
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
            if let Some(dt) = info.modification_date_time() {
                if let Ok(s) = dt.format("%Y-%m-%d %H:%M") {
                    add_meta_row(&self.meta, "Modified", &s);
                }
            }
        }

        self.stack.set_visible_child_name("meta");
    }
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
    // Strict UTF-8: binary or mid-char truncation falls through to metadata.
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
