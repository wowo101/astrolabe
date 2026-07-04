//! astrolabe — a Miller-column file navigator for Linux/Wayland.
//!
//! Goal of this spike: validate the GTK4 + relm4 stack for a Miller-column file
//! navigator, and in particular confirm that **native kinetic scroll feel on
//! Wayland** is good (the thing that set GPUI aside). The optional `terminal`
//! feature embeds a VTE pane to prove terminal embedding works in the same window.

#[cfg(feature = "console")]
mod actions;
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
mod favourites;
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

use relm4::adw;
use relm4::gtk::gio;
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

    // Initialise libadwaita (which also initialises GTK). `RelmApp::new` would do
    // this for us, but we build our own application below (for NON_UNIQUE), so we
    // must do it explicitly — and we want the *Adwaita* init specifically, so its
    // base stylesheet and named colours (`@view_bg_color`, `@accent_*`, used in
    // styles.css) are loaded and `StyleManager` works. It also needs to run before
    // `set_global_css` (which needs a display).
    adw::init().expect("failed to initialize libadwaita");

    // An `adw::Application` (not a plain `gtk::Application`) is the proper Adwaita
    // foundation: it wires up the `StyleManager` (we force dark in `App::init` to
    // match Ghostty) and lets the system accent colour flow into `@accent_color`.
    //
    // NON_UNIQUE: every launch is its own process. Without this, GApplication's
    // single-instance negotiation makes a second `mise run` hand off to an
    // already-running instance and exit — so freshly-built code silently never
    // runs (you keep interacting with the stale process). A real footgun during
    // iterative development; defaulting to independent instances avoids it.
    let adw_app = adw::Application::builder()
        .application_id("dev.wopperer.Astrolabe")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let app = RelmApp::from_app(adw_app).with_args(vec![]);
    relm4::set_global_css(include_str!("styles.css"));
    app.run::<App>(path);
}
