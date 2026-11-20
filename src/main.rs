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
#[cfg(feature = "console")]
mod favourites;
#[cfg(feature = "console")]
mod results;
mod powerline;
mod preview;
#[cfg(feature = "treemap")]
mod treemap;
mod util;

use relm4::adw;
use relm4::gtk::gio;
use relm4::RelmApp;
use tracing_subscriber::EnvFilter;

use app::App;

/// Where to open for the CLI argument `arg` (default `.`): the directory itself;
/// for a file, its folder (the file is then selected by the user); else the nearest
/// existing ancestor, falling back to `/`. Non-directories are logged.
fn start_dir(arg: &std::path::Path) -> std::path::PathBuf {
    let resolved = std::fs::canonicalize(arg);
    if let Ok(p) = &resolved {
        if p.is_dir() {
            return p.clone();
        }
    }
    let mut candidate = resolved.unwrap_or_else(|_| std::path::absolute(arg).unwrap_or_default());
    while !candidate.is_dir() {
        if !candidate.pop() {
            candidate = std::path::PathBuf::from("/");
            break;
        }
    }
    tracing::warn!(?arg, opened = ?candidate, "start argument is not a directory");
    candidate
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let start = std::env::args_os().nth(1).unwrap_or_else(|| ".".into());
    let path = start_dir(std::path::Path::new(&start));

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
