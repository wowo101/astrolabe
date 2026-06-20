//! space-explorer — Phase 0 spike.
//!
//! Goal of this spike: validate the GTK4 + relm4 stack for a Miller-column file
//! navigator, and in particular confirm that **native kinetic scroll feel on
//! Wayland** is good (the thing that set GPUI aside). The optional `terminal`
//! feature embeds a VTE pane to prove terminal embedding works in the same window.

mod app;
mod column;
#[cfg(feature = "console")]
mod console;
mod powerline;
mod preview;
#[cfg(all(feature = "treemap", not(feature = "terminal")))]
mod treemap;
mod util;
#[cfg(feature = "terminal")]
mod ghostty;
#[cfg(feature = "terminal")]
mod terminal;

use relm4::RelmApp;
use tracing_subscriber::EnvFilter;

use app::App;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    // First CLI arg is the starting directory; default to the current directory.
    let start = std::env::args().nth(1).unwrap_or_else(|| ".".to_string());
    let path = std::fs::canonicalize(&start).unwrap_or_else(|_| std::path::PathBuf::from("/"));

    let app = RelmApp::new("dev.wopperer.SpaceExplorer").with_args(vec![]);
    relm4::set_global_css(include_str!("styles.css"));
    app.run::<App>(path);
}
