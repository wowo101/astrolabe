// SPDX-License-Identifier: MPL-2.0
//! How windows come to exist: the single application instance, its windows, the
//! start arguments, and the `org.freedesktop.FileManager1` D-Bus service.
//!
//! **One process, many windows.** Installed (release) builds are a unique
//! GApplication with `HANDLES_OPEN`: a second launch — `astrolabe DIR`, a launcher
//! click, `xdg-open DIR`, a `file://` URI — hands its arguments to the running
//! instance, which opens a *new window* there. Debug builds are `NON_UNIQUE` (see
//! [`unique_instance`]). Every window is its own [`App`] component (own navigation
//! state); what is persisted on disk (favourites) is shared because it is read from
//! and written to the same files.
//!
//! relm4's `RelmApp` hosts exactly one root component, built at `startup`, so the
//! application is wired here instead: each window is `App::builder().launch(..)`,
//! its `Controller` kept in [`Windows`] until the window is closed (dropping it
//! shuts the component down, which tears its columns down). One consequence: relm4's
//! `ComponentBuilder::transient_for` hook only fires under `RelmApp::run`, so set a
//! dialog's parent with `set_transient_for` / `adw::Dialog::present(Some(&window))`.
//!
//! **"Show in folder".** Other apps call `org.freedesktop.FileManager1` on the
//! session bus. Astrolabe serves it only while it is the default handler for
//! `inode/directory` (followed while running), so until then those calls keep
//! reaching the file manager that is.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::adw;
use relm4::gtk::{self, gio, glib, glib::translate::ToGlibPtr, prelude::*};
use relm4::{Component, ComponentController, Controller};

use crate::app::{App, AppMsg};

/// The GApplication id; also the desktop-file basename.
pub const APP_ID: &str = "dev.wopperer.Astrolabe";
/// The desktop-file id that must be the `inode/directory` default for Astrolabe to
/// serve `org.freedesktop.FileManager1`.
pub const DESKTOP_ID: &str = "dev.wopperer.Astrolabe.desktop";
const FM1_NAME: &str = "org.freedesktop.FileManager1";
const FM1_PATH: &str = "/org/freedesktop/FileManager1";
const FM1_XML: &str = r#"<node>
  <interface name="org.freedesktop.FileManager1">
    <method name="ShowFolders">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
    <method name="ShowItems">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
    <method name="ShowItemProperties">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
  </interface>
</node>"#;

/// What a new window opens on: a folder, optionally with one entry in it selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTarget {
    pub dir: PathBuf,
    pub select: Option<PathBuf>,
}

impl OpenTarget {
    /// Where to open for `arg`: a directory opens there (symlinks resolved, as the
    /// column chain is built from `/`); anything else that exists — a file, a dangling
    /// symlink — opens its folder with it selected (the entry itself is kept, not its
    /// link target); a path that doesn't exist opens its nearest existing ancestor,
    /// falling back to `/`.
    pub fn for_path(arg: &Path) -> OpenTarget {
        let abs = std::path::absolute(arg).unwrap_or_else(|_| arg.to_path_buf());
        if abs.is_dir() {
            if let Ok(dir) = std::fs::canonicalize(&abs) {
                return OpenTarget { dir, select: None };
            }
        }
        if abs.symlink_metadata().is_ok() {
            if let (Some(parent), Some(name)) = (abs.parent(), abs.file_name()) {
                if let Ok(dir) = std::fs::canonicalize(parent) {
                    let select = Some(dir.join(name));
                    return OpenTarget { dir, select };
                }
            }
        }
        let mut dir = abs;
        while !dir.is_dir() {
            if !dir.pop() {
                dir = PathBuf::from("/");
                break;
            }
        }
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        tracing::warn!(?arg, opened = ?dir, "start argument does not exist");
        OpenTarget { dir, select: None }
    }
}

/// The windows to open for a set of paths: one per distinct folder, in order. Two
/// items in the same folder share its window, which selects the first (a column
/// holds one selection).
pub fn targets_for(paths: &[PathBuf]) -> Vec<OpenTarget> {
    let mut out: Vec<OpenTarget> = Vec::new();
    for p in paths {
        let t = OpenTarget::for_path(p);
        if !out.iter().any(|o| o.dir == t.dir) {
            out.push(t);
        }
    }
    out
}

/// The local path for a FileManager1 argument: a URI (`file://…`, or another scheme
/// gio can map to a local path, e.g. through the gvfs FUSE mount), or — leniently,
/// since some callers send them — an absolute path. `None` for anything else.
pub fn local_path(arg: &str) -> Option<PathBuf> {
    if arg.starts_with('/') {
        return Some(PathBuf::from(arg));
    }
    glib::Uri::peek_scheme(arg)?;
    gio::File::for_uri(arg).path()
}

/// Whether the `inode/directory` default handler (its desktop-file id) is Astrolabe.
pub fn is_default_handler(default_id: Option<&str>) -> bool {
    default_id == Some(DESKTOP_ID)
}

/// Whether this process should be the single instance. Release builds are; debug
/// builds are `NON_UNIQUE`, so a fresh `cargo run` never hands its arguments to an
/// already-running (stale) instance and exits. `ASTROLABE_UNIQUE=1` makes a debug
/// build unique too, to exercise the handoff and the FileManager1 service.
pub fn unique_instance() -> bool {
    !cfg!(debug_assertions) || std::env::var_os("ASTROLABE_UNIQUE").is_some_and(|v| v == "1")
}

/// Astrolabe's own command-line flag: show MIME icons instead of content
/// thumbnails, and no still in a video's or audio file's preview, for this process
/// (see thumbnails.rs). A launch that hands off to an already-running instance can't
/// change that instance's setting.
pub const NO_THUMBNAILS: &str = "no-thumbnails";

/// The command line GApplication should parse: with no path at all (nothing but
/// our own flags), the current directory — resolved by the launching process, so a
/// hand-off to a running instance still opens where it was launched.
/// GApplication's own options (`--gapplication-service`, `--help`) pass through
/// untouched.
pub fn command_line(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let flag = format!("--{NO_THUMBNAILS}");
    if args.iter().skip(1).all(|a| *a == *flag) {
        args.push(".".into());
    }
    args
}

/// The live windows' components. Dropping a `Controller` shuts its `App` down, so
/// each is held here from launch until its window leaves the application.
#[derive(Clone, Default)]
struct Windows(Rc<RefCell<Vec<Controller<App>>>>);

impl Windows {
    /// Open a new window on `target`, presented with the activation token
    /// `startup_id` when the caller passed one. Returns its controller's sender.
    fn open(
        &self,
        app: &adw::Application,
        target: OpenTarget,
        startup_id: Option<&str>,
    ) -> relm4::Sender<AppMsg> {
        tracing::debug!(?target, ?startup_id, "opening a window");
        let controller = App::builder().launch(target).detach();
        let window = controller.widget().clone();
        window.set_application(Some(app));
        if let Some(id) = startup_id.filter(|s| !s.is_empty()) {
            window.set_startup_id(id);
        }
        let sender = controller.sender().clone();
        self.0.borrow_mut().push(controller);
        window.present();
        sender
    }

    /// Drop the component of `window`, which has left the application (it was
    /// closed). Its `App` holds the window, so the window's own `destroy` would never
    /// come while the controller lives; removal from the application is the signal.
    fn forget(&self, window: &gtk::Window) {
        // Take the controller out before dropping it, so no borrow is held while the
        // component shuts down.
        let gone = {
            let mut live = self.0.borrow_mut();
            live.iter()
                .position(|c| c.widget().upcast_ref::<gtk::Window>() == window)
                .map(|i| live.swap_remove(i))
        };
        drop(gone);
        tracing::debug!(open = self.0.borrow().len(), "window closed");
    }

    /// The sender of the component behind `app`'s active window.
    fn active(&self, app: &adw::Application) -> Option<relm4::Sender<AppMsg>> {
        let active = app.active_window()?;
        self.0
            .borrow()
            .iter()
            .find(|c| c.widget().upcast_ref::<gtk::Window>() == &active)
            .map(|c| c.sender().clone())
    }
}

/// Build the application and run it; returns the process exit code.
pub fn run() -> glib::ExitCode {
    // relm4's global application, so `relm4::main_application()` is this one. An
    // `adw::Application`: its `StyleManager` follows the desktop's light/dark
    // preference live (see theme.rs) and lets the system accent colour flow into
    // `@accent_color`.
    let app = relm4::main_adw_application();
    app.set_application_id(Some(APP_ID));
    let mut flags = gio::ApplicationFlags::HANDLES_OPEN;
    if !unique_instance() {
        flags |= gio::ApplicationFlags::NON_UNIQUE;
    }
    app.set_flags(flags);
    app.add_main_option(
        NO_THUMBNAILS,
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Show file-type icons instead of content thumbnails and media stills",
        None,
    );
    // Local options are parsed in the launching process, before it registers; the
    // flag takes effect only if this process becomes the instance that opens windows.
    app.connect_handle_local_options(|_, options| {
        if options.contains(NO_THUMBNAILS) {
            crate::thumbnails::disable();
        }
        -1 // carry on with the default handling
    });

    let windows = Windows::default();

    // `startup` runs once, in the primary instance only, after GTK and libadwaita
    // are initialised (the `adw::Application` does that, loading Adwaita's base
    // stylesheet and named colours that styles.css uses).
    {
        let windows = windows.clone();
        app.connect_startup(move |app| {
            relm4::set_global_css(include_str!("styles.css"));
            install_actions(app, &windows);
            if unique_instance() {
                // Serve FileManager1 exactly while Astrolabe is the default: checked
                // now, and again whenever the default changes (set-default /
                // unset-default while running), so "Show in folder" follows at once.
                let served: Served = Rc::new(RefCell::new(None));
                sync_file_manager1(app, &windows, &served);
                let monitor = gio::AppInfoMonitor::get();
                let (app, windows) = (app.clone(), windows.clone());
                monitor.connect_changed(move |_| sync_file_manager1(&app, &windows, &served));
                // The monitor only reports changes while someone holds it.
                APP_INFO_MONITOR.with(|m| m.replace(Some(monitor)));
            }
        });
    }

    {
        let windows = windows.clone();
        app.connect_window_removed(move |_, window| windows.forget(window));
    }

    // Bare activation (D-Bus `Activate`, e.g. after `--gapplication-service`): a
    // window at home. A command line always carries a path (see `command_line`).
    {
        let windows = windows.clone();
        app.connect_activate(move |app| {
            windows.open(app, OpenTarget::for_path(&glib::home_dir()), None);
        });
    }

    // Paths and URIs from the command line or a remote launch: a window per folder.
    {
        let windows = windows.clone();
        app.connect_open(move |app, files, _hint| {
            let paths: Vec<PathBuf> = files
                .iter()
                .filter_map(|f| {
                    let path = f.path();
                    if path.is_none() {
                        tracing::warn!(uri = %f.uri(), "not a local path; ignored");
                    }
                    path
                })
                .collect();
            let targets = targets_for(&paths);
            if targets.is_empty() {
                // Nothing openable (only remote URIs): open home rather than nothing
                // at all — a first launch would otherwise exit without a window.
                tracing::warn!("nothing local to open; opening home");
                windows.open(app, OpenTarget::for_path(&glib::home_dir()), None);
            }
            for target in targets {
                windows.open(app, target, None);
            }
        });
    }

    run_with_os_args(app.upcast_ref(), command_line(std::env::args_os().collect()))
}

/// `g_application_run` with the arguments as raw bytes. gio-rs's `run_with_args`
/// takes `&str`, which would mangle a path that isn't valid UTF-8; GApplication
/// itself turns each argument into a `GFile` from its bytes.
fn run_with_os_args(app: &gio::Application, args: Vec<std::ffi::OsString>) -> glib::ExitCode {
    use std::os::unix::ffi::OsStringExt;
    let owned: Vec<std::ffi::CString> = args
        .into_iter()
        // A NUL can't occur in a Unix argument, so this keeps every one.
        .filter_map(|a| std::ffi::CString::new(a.into_vec()).ok())
        .collect();
    let mut argv: Vec<*mut std::ffi::c_char> =
        owned.iter().map(|a| a.as_ptr() as *mut _).collect();
    argv.push(std::ptr::null_mut());
    // SAFETY: `argv` is a NULL-terminated array of NUL-terminated strings that
    // outlive the call (`owned`); GApplication only reads them.
    let code = unsafe {
        gio::ffi::g_application_run(app.to_glib_none().0, owned.len() as i32, argv.as_mut_ptr())
    };
    glib::ExitCode::from(code)
}

/// Application actions and their accelerators: a new window at the active window's
/// folder, close the active tab (or window), quit (every window). Closing the last window
/// quits by itself — a GtkApplication runs while it has windows.
fn install_actions(app: &adw::Application, windows: &Windows) {
    let new_window = {
        let windows = windows.clone();
        gio::ActionEntry::builder("new-window")
            .activate(move |app: &adw::Application, _, _| match windows.active(app) {
                Some(sender) => sender.emit(AppMsg::NewWindow),
                None => {
                    windows.open(app, OpenTarget::for_path(&glib::home_dir()), None);
                }
            })
            .build()
    };
    // Ctrl+W closes the active tab; the window's last tab closes the window. A
    // window that isn't one of ours (a dialog) just closes.
    let close_tab = {
        let windows = windows.clone();
        gio::ActionEntry::builder("close-tab")
            .activate(move |app: &adw::Application, _, _| match windows.active(app) {
                Some(sender) => sender.emit(AppMsg::CloseTab(None)),
                None => {
                    if let Some(w) = app.active_window() {
                        w.close();
                    }
                }
            })
            .build()
    };
    let quit = gio::ActionEntry::builder("quit")
        .activate(|app: &adw::Application, _, _| app.quit())
        .build();
    app.add_action_entries([new_window, close_tab, quit]);
    app.set_accels_for_action("app.new-window", &["<Control>n"]);
    app.set_accels_for_action("app.close-tab", &["<Control>w"]);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
}

/// The exported FileManager1 object and the owned bus name, while served.
type Served = Rc<RefCell<Option<(gio::RegistrationId, gio::OwnerId)>>>;

thread_local! {
    /// Held so its `changed` signal keeps firing (see `run`).
    static APP_INFO_MONITOR: RefCell<Option<gio::AppInfoMonitor>> = const { RefCell::new(None) };
}

/// Serve `org.freedesktop.FileManager1` exactly while Astrolabe is the
/// `inode/directory` default — so "Show in folder" keeps going to the default file
/// manager until Astrolabe is it — starting or stopping as that changes.
fn sync_file_manager1(app: &adw::Application, windows: &Windows, served: &Served) {
    let default = gio::AppInfo::default_for_type("inode/directory", false);
    let default_id = default.as_ref().and_then(|a| a.id());
    let want = is_default_handler(default_id.as_deref());
    let serving = served.borrow().is_some();
    if want == serving {
        return;
    }
    if !want {
        if let (Some((reg, owner)), Some(conn)) = (served.borrow_mut().take(), app.dbus_connection()) {
            let _ = conn.unregister_object(reg);
            gio::bus_unown_name(owner);
            tracing::info!(default = ?default_id, "no longer the default; stopped serving {FM1_NAME}");
        }
        return;
    }
    *served.borrow_mut() = serve_file_manager1(app, windows);
}

/// Export `org.freedesktop.FileManager1` and claim its name; `None` if that failed.
fn serve_file_manager1(
    app: &adw::Application,
    windows: &Windows,
) -> Option<(gio::RegistrationId, gio::OwnerId)> {
    let Some(conn) = app.dbus_connection() else {
        tracing::warn!("no session bus connection; not serving {FM1_NAME}");
        return None;
    };
    let iface = gio::DBusNodeInfo::for_xml(FM1_XML)
        .ok()
        .and_then(|node| node.lookup_interface(FM1_NAME))
        .expect("FileManager1 introspection XML is valid");

    let registered = {
        let app = app.clone();
        let windows = windows.clone();
        conn.register_object(FM1_PATH, &iface)
            .method_call(move |_, _, _, _, method, params, invocation| {
                let Some((uris, startup_id)) = params.get::<(Vec<String>, String)>() else {
                    invocation.return_error(gio::DBusError::InvalidArgs, "expected (as, s)");
                    return;
                };
                let paths: Vec<PathBuf> = uris
                    .iter()
                    .filter_map(|u| {
                        let p = local_path(u);
                        if p.is_none() {
                            tracing::warn!(uri = %u, "{method}: not a local path; ignored");
                        }
                        p
                    })
                    .collect();
                if paths.is_empty() {
                    invocation.return_error(gio::DBusError::InvalidArgs, "no local file:// URIs");
                    return;
                }
                match method {
                    "ShowFolders" | "ShowItems" | "ShowItemProperties" => {
                        for target in targets_for(&paths) {
                            // The item the properties are for: the selected entry, or
                            // the folder itself.
                            let item = target.select.clone().unwrap_or_else(|| target.dir.clone());
                            let window = windows.open(&app, target, Some(&startup_id));
                            if method == "ShowItemProperties" {
                                window.emit(AppMsg::ShowProperties(vec![item]));
                            }
                        }
                        invocation.return_value(None);
                    }
                    _ => invocation.return_error(gio::DBusError::UnknownMethod, method),
                }
            })
            .build()
    };
    let registered = match registered {
        Ok(id) => id,
        Err(e) => {
            tracing::warn!(%e, "could not export {FM1_PATH}");
            return None;
        }
    };
    // Queue behind a current owner that doesn't allow replacement; take over one that
    // does. The name stays owned until `sync_file_manager1` unowns it.
    let owner = gio::bus_own_name_on_connection(
        &conn,
        FM1_NAME,
        gio::BusNameOwnerFlags::REPLACE,
        |_, name| tracing::info!("serving {name}"),
        |_, name| tracing::info!("{name} is owned elsewhere; waiting in the queue"),
    );
    Some((registered, owner))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("astrolabe_launch_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(&dir).unwrap()
    }

    #[test]
    fn directory_opens_there() {
        let d = scratch("dir");
        std::fs::create_dir(d.join("sub")).unwrap();
        assert_eq!(
            OpenTarget::for_path(&d.join("sub")),
            OpenTarget { dir: d.join("sub"), select: None }
        );
        // `..` and trailing components are resolved.
        assert_eq!(
            OpenTarget::for_path(&d.join("sub/..")),
            OpenTarget { dir: d.clone(), select: None }
        );
        assert_eq!(OpenTarget::for_path(Path::new("/")), OpenTarget { dir: "/".into(), select: None });
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn file_opens_its_folder_selected() {
        let d = scratch("file");
        std::fs::write(d.join("a.txt"), "x").unwrap();
        std::fs::write(d.join(".hidden"), "x").unwrap();
        assert_eq!(
            OpenTarget::for_path(&d.join("a.txt")),
            OpenTarget { dir: d.clone(), select: Some(d.join("a.txt")) }
        );
        assert_eq!(OpenTarget::for_path(&d.join(".hidden")).select, Some(d.join(".hidden")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn symlinks_keep_the_entry_but_resolve_its_folder() {
        let d = scratch("link");
        std::fs::create_dir(d.join("real")).unwrap();
        std::fs::write(d.join("real/f"), "x").unwrap();
        std::os::unix::fs::symlink(d.join("real"), d.join("alias")).unwrap();
        std::os::unix::fs::symlink(d.join("real/f"), d.join("flink")).unwrap();
        std::os::unix::fs::symlink(d.join("missing"), d.join("dangling")).unwrap();
        // A symlinked directory opens its target (the chain is built from `/`).
        assert_eq!(OpenTarget::for_path(&d.join("alias")).dir, d.join("real"));
        // A file reached through a symlinked folder: the folder resolves, the name stays.
        assert_eq!(
            OpenTarget::for_path(&d.join("alias/f")),
            OpenTarget { dir: d.join("real"), select: Some(d.join("real/f")) }
        );
        // A symlinked file is selected as the link, not its target.
        assert_eq!(OpenTarget::for_path(&d.join("flink")).select, Some(d.join("flink")));
        // A dangling symlink exists as an entry, so it is selected too.
        assert_eq!(OpenTarget::for_path(&d.join("dangling")).select, Some(d.join("dangling")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn missing_path_opens_nearest_ancestor() {
        let d = scratch("missing");
        assert_eq!(
            OpenTarget::for_path(&d.join("no/such/thing")),
            OpenTarget { dir: d.clone(), select: None }
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn targets_dedupe_by_folder() {
        let d = scratch("targets");
        std::fs::create_dir(d.join("sub")).unwrap();
        for f in ["a", "b", "sub/c"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let t = targets_for(&[d.join("a"), d.join("b"), d.join("sub/c"), d.join("sub")]);
        assert_eq!(
            t,
            vec![
                OpenTarget { dir: d.clone(), select: Some(d.join("a")) },
                OpenTarget { dir: d.join("sub"), select: Some(d.join("sub/c")) },
            ]
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn local_paths_from_uris() {
        assert_eq!(local_path("file:///home/x/a%20b.txt"), Some("/home/x/a b.txt".into()));
        assert_eq!(local_path("/abs/path"), Some("/abs/path".into()));
        assert_eq!(local_path("relative/path"), None);
        assert_eq!(local_path(""), None);
    }

    #[test]
    fn default_handler_check() {
        assert!(is_default_handler(Some("dev.wopperer.Astrolabe.desktop")));
        assert!(!is_default_handler(Some("org.gnome.Nautilus.desktop")));
        assert!(!is_default_handler(Some("dev.wopperer.Astrolabe")));
        assert!(!is_default_handler(None));
    }

    #[test]
    fn bare_launch_opens_the_current_directory() {
        let args = |v: &[&str]| v.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(command_line(args(&["astrolabe"])), args(&["astrolabe", "."]));
        assert_eq!(command_line(args(&["astrolabe", "/x"])), args(&["astrolabe", "/x"]));
        assert_eq!(
            command_line(args(&["astrolabe", "--gapplication-service"])),
            args(&["astrolabe", "--gapplication-service"])
        );
        assert_eq!(
            command_line(args(&["astrolabe", "--no-thumbnails"])),
            args(&["astrolabe", "--no-thumbnails", "."])
        );
        assert_eq!(
            command_line(args(&["astrolabe", "--no-thumbnails", "/x"])),
            args(&["astrolabe", "--no-thumbnails", "/x"])
        );
    }
}
