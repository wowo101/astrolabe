//! Embedded terminal pane (behind the `terminal` feature) — the first concrete
//! stand-in for a future `TerminalBackend` abstraction: VTE4 now, Ghostty later.
//!
//! Requires the `vte4` system library (Arch: `pacman -S vte4`).
//!
//! Look matches the user's Ghostty (font, colors, padding — see `ghostty.rs`).
//! Sync is bidirectional:
//! - navigator → terminal: [`TerminalPane::set_directory`] feeds `cd <path>`,
//!   but only when the command line is clean (no half-typed input);
//! - terminal → navigator: the shell reports cwd via OSC 7 (fish emits this by
//!   default), surfaced through the `on_dir_change` callback.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::gtk::{self, gdk, gio, glib, pango, prelude::*};
use vte4::prelude::*;
use vte4::Terminal;

use crate::ghostty::GhosttyLook;

/// Abstraction over the embedded terminal so the navigator doesn't depend on a
/// specific implementation — VTE today, a Ghostty backend later.
pub trait TerminalBackend {
    /// The widget to embed.
    fn widget(&self) -> gtk::Widget;
    /// Follow the navigator into `path` — but skip it if the user is mid-typing.
    fn set_directory(&self, path: &Path);
    /// Force a jump to `path`: discard any unsubmitted input, then cd.
    fn catch_up(&self, path: &Path);
}

/// Construct the active terminal backend (currently always VTE).
pub fn backend(
    initial_dir: &Path,
    look: &GhosttyLook,
    on_dir_change: impl Fn(PathBuf) + 'static,
) -> Box<dyn TerminalBackend> {
    Box::new(VteTerminal::new(initial_dir, look, on_dir_change))
}

struct VteTerminal {
    widget: Terminal,
    /// Last directory we asked the shell to cd into, so we don't echo our own
    /// cd back through the OSC 7 notification.
    last_dir: RefCell<Option<PathBuf>>,
    /// Whether the shell's command line currently holds unsubmitted input. We
    /// don't auto-cd while it's dirty, so we never clobber what's being typed.
    dirty: Rc<Cell<bool>>,
}

impl VteTerminal {
    /// Create a terminal running the user's shell in `initial_dir`, styled to
    /// match `look`. `on_dir_change` fires when the shell reports a new cwd via
    /// OSC 7. Starting in `initial_dir` keeps navigator and shell aligned.
    pub fn new(
        initial_dir: &Path,
        look: &GhosttyLook,
        on_dir_change: impl Fn(PathBuf) + 'static,
    ) -> Self {
        let widget = Terminal::new();
        widget.add_css_class("terminal-pane");
        widget.set_vexpand(false);
        apply_look(&widget, look);
        spawn_shell(&widget, initial_dir);

        // Track whether the user has unsubmitted input, via real key presses.
        // (VTE's `commit` signal also fires for terminal query replies — cursor
        // position reports etc. — so it can't be used for this.) Enter / Escape /
        // Ctrl-C/U/D clear the line; anything else marks it dirty. We never
        // auto-cd while dirty, so we don't clobber what's being typed.
        let dirty = Rc::new(Cell::new(false));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let dirty = dirty.clone();
            keys.connect_key_pressed(move |_, keyval, _, state| {
                use gdk::Key;
                let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                let clears = matches!(keyval, Key::Return | Key::KP_Enter | Key::Escape)
                    || (ctrl && matches!(keyval, Key::c | Key::u | Key::d | Key::g));
                dirty.set(!clears);
                glib::Propagation::Proceed
            });
        }
        widget.add_controller(keys);

        widget.connect_notify_local(Some("current-directory-uri"), move |term, _| {
            if let Some(uri) = term.current_directory_uri() {
                let uri = uri.to_string();
                if let Ok((path, _host)) = glib::filename_from_uri(&uri) {
                    on_dir_change(path);
                }
            }
        });

        VteTerminal {
            widget,
            last_dir: RefCell::new(None),
            dirty,
        }
    }
}

impl TerminalBackend for VteTerminal {
    fn widget(&self) -> gtk::Widget {
        self.widget.clone().upcast()
    }

    /// Ask the running shell to `cd` into `path` — unless the user is mid-typing
    /// (don't clobber the line) or we already sent this cd.
    fn set_directory(&self, path: &Path) {
        if self.dirty.get() {
            return;
        }
        if self.last_dir.borrow().as_deref() == Some(path) {
            return;
        }
        *self.last_dir.borrow_mut() = Some(path.to_path_buf());
        let cmd = format!("cd {}\n", quote(path));
        self.widget.feed_child(cmd.as_bytes());
    }

    /// Discard any half-typed line (Ctrl-E to end, Ctrl-U to kill to start),
    /// then cd — the manual override for when `set_directory` is holding back.
    fn catch_up(&self, path: &Path) {
        self.widget.feed_child(b"\x05\x15");
        self.dirty.set(false);
        *self.last_dir.borrow_mut() = Some(path.to_path_buf());
        let cmd = format!("cd {}\n", quote(path));
        self.widget.feed_child(cmd.as_bytes());
    }
}

fn apply_look(term: &Terminal, look: &GhosttyLook) {
    term.set_font(Some(&pango::FontDescription::from_string(&look.font)));
    term.set_cell_height_scale(look.cell_height_scale);

    let foreground = rgba(&look.foreground);
    let background = rgba(&look.background);
    let palette: Vec<gdk::RGBA> = look.palette.iter().map(|h| rgba(h)).collect();
    let palette_refs: Vec<&gdk::RGBA> = palette.iter().collect();
    term.set_colors(Some(&foreground), Some(&background), &palette_refs);
    term.set_clear_background(true);
    term.set_color_cursor(Some(&rgba(&look.cursor)));
    term.set_color_highlight(Some(&rgba(&look.selection_background)));
    term.set_color_highlight_foreground(Some(&rgba(&look.selection_foreground)));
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

/// Parse a `#rrggbb` hex color (opaque).
fn rgba(hex: &str) -> gdk::RGBA {
    gdk::RGBA::parse(hex).unwrap_or(gdk::RGBA::BLACK)
}

/// Minimal POSIX single-quote shell quoting.
fn quote(path: &Path) -> String {
    let s = path.to_string_lossy();
    format!("'{}'", s.replace('\'', r"'\''"))
}
