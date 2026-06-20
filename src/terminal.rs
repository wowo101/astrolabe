//! Embedded terminal pane (behind the `terminal` feature) — the first concrete
//! stand-in for a future `TerminalBackend` abstraction: VTE4 now, Ghostty later.
//!
//! Requires the `vte4` system library (Arch: `pacman -S vte4`).
//!
//! Sync is bidirectional:
//! - navigator → terminal: [`TerminalPane::set_directory`] feeds `cd <path>` to
//!   the running shell;
//! - terminal → navigator: the shell reports its cwd via OSC 7 (fish emits this
//!   by default), surfaced through the `on_dir_change` callback.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use relm4::gtk::{gio, glib, prelude::*};
use vte4::prelude::*;
use vte4::Terminal;

pub struct TerminalPane {
    pub widget: Terminal,
    /// The last directory we asked the shell to cd into, to avoid echoing our
    /// own cd back through the OSC 7 notification.
    last_dir: RefCell<Option<PathBuf>>,
}

impl TerminalPane {
    /// Create a terminal running the user's shell in `$HOME`. `on_dir_change` is
    /// invoked when the shell reports a new working directory via OSC 7.
    pub fn new(on_dir_change: impl Fn(PathBuf) + 'static) -> Self {
        let widget = Terminal::new();
        widget.set_height_request(240);
        widget.set_vexpand(false);

        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
        let home = glib::home_dir();
        widget.spawn_async(
            vte4::PtyFlags::DEFAULT,
            home.to_str(),
            &[shell.as_str()],
            &[],
            glib::SpawnFlags::DEFAULT,
            || {},
            -1,
            gio::Cancellable::NONE,
            |_result: Result<glib::Pid, glib::Error>| {},
        );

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

/// Minimal POSIX single-quote shell quoting.
fn quote(path: &Path) -> String {
    let s = path.to_string_lossy();
    format!("'{}'", s.replace('\'', r"'\''"))
}
