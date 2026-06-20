//! Embedded terminal pane (behind the `terminal` feature).
//!
//! This is the first stand-in for the future `TerminalBackend` abstraction:
//! VTE4 now, a Ghostty backend later. It is SCAFFOLDED, not yet compile-verified
//! — building it requires the `vte4` system library (Arch: `pacman -S vte4`),
//! and the `spawn_async` signature may need a small tweak for the installed
//! vte4 crate version.

use relm4::gtk::{self, gio, glib, prelude::*};
use vte4::prelude::*;
use vte4::Terminal;

/// Build a VTE terminal running the user's shell in their home directory.
pub fn build_terminal() -> gtk::Widget {
    let terminal = Terminal::new();
    terminal.set_height_request(220);
    terminal.set_vexpand(false);

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
    let home = glib::home_dir();

    terminal.spawn_async(
        vte4::PtyFlags::DEFAULT,
        home.to_str(),
        &[std::path::Path::new(&shell)],
        &[],
        glib::SpawnFlags::DEFAULT,
        || {},
        -1,
        gio::Cancellable::NONE,
        |_result| {},
    );

    terminal.upcast()
}
