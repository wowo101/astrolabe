//! space-explorer — Phase 0 spike.
//!
//! Goal of this spike: validate the GTK4 + relm4 stack for a Miller-column file
//! navigator, and in particular confirm that **native kinetic scroll feel on
//! Wayland** is good (the thing that set GPUI aside). The optional `terminal`
//! feature embeds a VTE pane to prove terminal embedding works in the same window.

mod app;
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
mod results;
mod powerline;
mod preview;
#[cfg(all(feature = "treemap", not(feature = "terminal")))]
mod treemap;
mod util;
#[cfg(feature = "terminal")]
mod ghostty;
#[cfg(feature = "terminal")]
mod terminal;

use relm4::gtk::{self, gio};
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

    // `RelmApp::new` initialises GTK for us; building the app ourselves (below)
    // does not, so do it explicitly — `set_global_css` needs a display.
    gtk::init().expect("failed to initialize GTK");

    // NON_UNIQUE: every launch is its own process. Without this, GApplication's
    // single-instance negotiation makes a second `mise run` hand off to an
    // already-running instance and exit — so freshly-built code silently never
    // runs (you keep interacting with the stale process). A real footgun during
    // iterative development; defaulting to independent instances avoids it.
    let gtk_app = gtk::Application::builder()
        .application_id("dev.wopperer.SpaceExplorer")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let app = RelmApp::from_app(gtk_app).with_args(vec![]);
    relm4::set_global_css(include_str!("styles.css"));
    app.run::<App>(path);
}
