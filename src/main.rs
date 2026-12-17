// SPDX-License-Identifier: MPL-2.0
//! astrolabe — a Miller-column file navigator for Linux/Wayland.
//!
//! GTK4 + relm4 + libadwaita. The shipping build enables `console,syntax,treemap,pdf`:
//! columns, a command surface, a disk-usage treemap and rich previews.

#[cfg(feature = "console")]
mod actions;
mod app;
#[cfg(feature = "console")]
mod clipboard;
mod column;
#[cfg(feature = "console")]
mod complete;
#[cfg(feature = "console")]
mod completion;
#[cfg(feature = "console")]
mod console;
#[cfg(feature = "console")]
mod context;
#[cfg(feature = "console")]
mod devices;
mod du;
#[cfg(feature = "console")]
mod favourites;
mod launch;
#[cfg(feature = "console")]
mod results;
#[cfg(feature = "console")]
mod search;
#[cfg(feature = "pdf")]
mod pdf;
mod powerline;
mod preview;
mod properties;
mod tabs;
mod theme;
mod thumbnails;
#[cfg(feature = "treemap")]
mod treemap;
mod util;
mod video;

use tracing_subscriber::EnvFilter;

fn main() -> relm4::gtk::glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    // The application, its windows, start arguments and D-Bus service: see launch.rs.
    launch::run()
}
