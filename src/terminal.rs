//! Embedded terminal pane (behind the `terminal` feature) — the first concrete
//! stand-in for a future `TerminalBackend` abstraction: VTE4 now, Ghostty later.
//!
//! Requires the `vte4` system library (Arch: `pacman -S vte4`).
//!
//! Look matches the user's Ghostty (font, colors, padding, opacity — see
//! `ghostty.rs`). Sync is bidirectional:
//! - navigator → terminal: [`TerminalPane::set_directory`] feeds `cd <path>`;
//! - terminal → navigator: the shell reports cwd via OSC 7 (fish emits this by
//!   default), surfaced through the `on_dir_change` callback.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use relm4::gtk::{gdk, gio, glib, pango, prelude::*};
use vte4::prelude::*;
use vte4::Terminal;

use crate::ghostty::GhosttyLook;

pub struct TerminalPane {
    pub widget: Terminal,
    /// Last directory we asked the shell to cd into, so we don't echo our own
    /// cd back through the OSC 7 notification.
    last_dir: RefCell<Option<PathBuf>>,
}

impl TerminalPane {
    /// Create a terminal running the user's shell in `initial_dir`, styled like
    /// their Ghostty. `on_dir_change` fires when the shell reports a new cwd via
    /// OSC 7. Starting in `initial_dir` keeps the navigator and shell aligned so
    /// the shell's startup cwd doesn't yank the navigator elsewhere.
    pub fn new(initial_dir: &Path, on_dir_change: impl Fn(PathBuf) + 'static) -> Self {
        let look = crate::ghostty::load();

        let widget = Terminal::new();
        widget.add_css_class("terminal-pane");
        widget.set_vexpand(false);
        apply_look(&widget, &look);
        spawn_shell(&widget, initial_dir);

        widget.connect_notify_local(Some("current-directory-uri"), move |term, _| {
            if let Some(uri) = term.current_directory_uri() {
                let uri = uri.to_string();
                if let Ok((path, _host)) = glib::filename_from_uri(&uri) {
                    on_dir_change(path);
                }
            }
        });

        TerminalPane {
            widget,
            last_dir: RefCell::new(None),
        }
    }

    /// Ask the running shell to `cd` into `path`. Idempotent against the last cd
    /// we sent, so navigator-driven changes don't bounce back via OSC 7.
    pub fn set_directory(&self, path: &Path) {
        if self.last_dir.borrow().as_deref() == Some(path) {
            return;
        }
        *self.last_dir.borrow_mut() = Some(path.to_path_buf());
        let cmd = format!("cd {}\n", quote(path));
        self.widget.feed_child(cmd.as_bytes());
    }
}

fn apply_look(term: &Terminal, look: &GhosttyLook) {
    term.set_font(Some(&pango::FontDescription::from_string(&look.font)));
    term.set_cell_height_scale(look.cell_height_scale);

    let foreground = rgba(&look.foreground, 1.0);
    let background = rgba(&look.background, look.background_opacity as f32);
    let palette: Vec<gdk::RGBA> = look.palette.iter().map(|h| rgba(h, 1.0)).collect();
    let palette_refs: Vec<&gdk::RGBA> = palette.iter().collect();
    term.set_colors(Some(&foreground), Some(&background), &palette_refs);
    // Paint the (alpha) background ourselves so the window behind can show through.
    term.set_clear_background(true);
    term.set_color_cursor(Some(&rgba(&look.cursor, 1.0)));
    term.set_color_highlight(Some(&rgba(&look.selection_background, 1.0)));
    term.set_color_highlight_foreground(Some(&rgba(&look.selection_foreground, 1.0)));
}

fn spawn_shell(term: &Terminal, initial_dir: &Path) {
    // Match Ghostty: use the login shell (fish here), with the CachyOS fastfetch
    // greeting blanked so we start at a clean prompt.
    let fish = ["/usr/bin/fish", "/bin/fish"]
        .into_iter()
        .find(|p| Path::new(p).exists());

    let argv_owned: Vec<String> = match fish {
        Some(f) => vec![
            f.to_string(),
            "-C".into(),
            "function fish_greeting; end".into(),
        ],
        None => vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())],
    };
    let argv: Vec<&str> = argv_owned.iter().map(String::as_str).collect();

    term.spawn_async(
        vte4::PtyFlags::DEFAULT,
        initial_dir.to_str(),
        &argv,
        &[],
        glib::SpawnFlags::DEFAULT,
        || {},
        -1,
        gio::Cancellable::NONE,
        |_result: Result<glib::Pid, glib::Error>| {},
    );
}

/// Parse a `#rrggbb` hex color, applying `alpha`.
fn rgba(hex: &str, alpha: f32) -> gdk::RGBA {
    match gdk::RGBA::parse(hex) {
        Ok(c) => gdk::RGBA::new(c.red(), c.green(), c.blue(), alpha),
        Err(_) => gdk::RGBA::new(0.0, 0.0, 0.0, alpha),
    }
}

/// Minimal POSIX single-quote shell quoting.
fn quote(path: &Path) -> String {
    let s = path.to_string_lossy();
    format!("'{}'", s.replace('\'', r"'\''"))
}
