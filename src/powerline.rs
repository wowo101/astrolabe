//! Powerline status bar (the seam bar between the command surface / columns).
//!
//! Left: the clickable **path** breadcrumb. Right: a powerline group carrying
//! **runtime** versions (detected from the current dir), **git** (branch +
//! dirty), and the **clock**. Nerd Font glyphs (JetBrainsMono Nerd Font, set in
//! CSS); the angled cap (`\u{e0b2}`) matches the group background for the
//! powerline look. Potentially-slow probes (git status, `<tool> --version`) run
//! async via `gio::Subprocess`; versions are cached per tool.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use relm4::gtk::{self, gio, glib, prelude::*};

const CAP: &str = "\u{e0b2}"; //
const THIN: &str = "\u{e0b3}"; //
const BRANCH: &str = "\u{e0a0}"; //
const CLOCK: &str = "\u{f017}"; //

struct Runtime {
    marker: &'static str,
    tool: &'static str,
    cmd: &'static str,
    args: &'static [&'static str],
    icon: &'static str,
    color: &'static str,
}

const RUNTIMES: &[Runtime] = &[
    Runtime { marker: "Cargo.toml", tool: "rust", cmd: "rustc", args: &["--version"], icon: "\u{e7a8}", color: "#dea584" },
    Runtime { marker: "package.json", tool: "node", cmd: "node", args: &["--version"], icon: "\u{e718}", color: "#8cc84b" },
    Runtime { marker: "go.mod", tool: "go", cmd: "go", args: &["version"], icon: "\u{e627}", color: "#79d4fd" },
    Runtime { marker: "pyproject.toml", tool: "python", cmd: "python3", args: &["--version"], icon: "\u{e606}", color: "#ffd43b" },
    Runtime { marker: "requirements.txt", tool: "python", cmd: "python3", args: &["--version"], icon: "\u{e606}", color: "#ffd43b" },
];

pub struct Powerline {
    pub widget: gtk::Box,
    path_box: gtk::Box,
    /// Horizontal scroller around the breadcrumb (collapse with "…" first, scroll
    /// only as fallback).
    path_scroller: gtk::ScrolledWindow,
    /// The current navigation path — kept so the breadcrumb can be re-elided on
    /// resize without a new `update`.
    path: Rc<RefCell<Vec<PathBuf>>>,
    info: gtk::Label,
    on_navigate: Rc<dyn Fn(PathBuf)>,
    on_hover: Rc<dyn Fn(Option<PathBuf>)>,
    git: Rc<RefCell<String>>,
    runtimes: Rc<RefCell<String>>,
    versions: Rc<RefCell<HashMap<String, String>>>,
    /// Unix time of the repo's last commit (the "last change"), if in a repo.
    git_time: Rc<RefCell<Option<i64>>>,
}

impl Powerline {
    pub fn new(
        on_navigate: impl Fn(PathBuf) + 'static,
        on_hover: impl Fn(Option<PathBuf>) + 'static,
    ) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.add_css_class("breadcrumb");
        widget.add_css_class("powerline");

        let on_navigate: Rc<dyn Fn(PathBuf)> = Rc::new(on_navigate);
        let on_hover: Rc<dyn Fn(Option<PathBuf>)> = Rc::new(on_hover);
        let path: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));

        // The breadcrumb collapses from the left (after root) with a "…" as it
        // gets too wide for the pane; the scroller is the fallback when even
        // root/…/current overflows (auto-scrolled to the current dir). hexpand
        // fills the middle, pushing the right-hand status group to the edge.
        let path_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let path_scroller = gtk::ScrolledWindow::new();
        path_scroller.set_child(Some(&path_box));
        path_scroller.set_hscrollbar_policy(gtk::PolicyType::External);
        path_scroller.set_vscrollbar_policy(gtk::PolicyType::Never);
        path_scroller.set_propagate_natural_width(false);
        path_scroller.set_hexpand(true);
        path_scroller.hadjustment().connect_notify_local(Some("upper"), |adj, _| {
            let adj = adj.clone();
            glib::idle_add_local_once(move || adj.set_value(adj.upper()));
        });
        // Re-elide when the available width changes (page-size = viewport width).
        {
            let path_box = path_box.clone();
            let scroller = path_scroller.clone();
            let path = path.clone();
            let on_navigate = on_navigate.clone();
            let on_hover = on_hover.clone();
            path_scroller
                .hadjustment()
                .connect_notify_local(Some("page-size"), move |_, _| {
                    rebuild_breadcrumb(&path_box, &scroller, &path.borrow(), &on_navigate, &on_hover);
                });
        }
        widget.append(&path_scroller);

        let cap = gtk::Label::new(Some(CAP));
        cap.add_css_class("pl-cap");
        widget.append(&cap);

        let info = gtk::Label::new(None);
        info.add_css_class("pl-group");
        widget.append(&info);

        let git: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        let runtimes: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        let git_time: Rc<RefCell<Option<i64>>> = Rc::new(RefCell::new(None));

        // Recompose once a second so the clock / "time since last change" ticks.
        {
            let info = info.clone();
            let git = git.clone();
            let runtimes = runtimes.clone();
            let git_time = git_time.clone();
            glib::timeout_add_seconds_local(1, move || {
                recompose(&info, &runtimes.borrow(), &git.borrow(), *git_time.borrow());
                glib::ControlFlow::Continue
            });
        }
        recompose(&info, &runtimes.borrow(), &git.borrow(), *git_time.borrow());

        Powerline {
            widget,
            path_box,
            path_scroller,
            path,
            info,
            on_navigate,
            on_hover,
            git,
            runtimes,
            versions: Rc::new(RefCell::new(HashMap::new())),
            git_time,
        }
    }

    /// Rebuild for the current navigation path (deepest = the active directory).
    pub fn update(&self, path: &[PathBuf]) {
        *self.path.borrow_mut() = path.to_vec();
        rebuild_breadcrumb(
            &self.path_box,
            &self.path_scroller,
            path,
            &self.on_navigate,
            &self.on_hover,
        );

        let Some(deepest) = path.last() else {
            return;
        };

        // Git: branch synchronously (cheap); dirty + last-commit-time async.
        match git_branch(deepest) {
            Some((repo, branch)) => {
                *self.git.borrow_mut() = git_frag(&branch, false);
                {
                    let git = self.git.clone();
                    let runtimes = self.runtimes.clone();
                    let info = self.info.clone();
                    let git_time = self.git_time.clone();
                    let branch = branch.clone();
                    let repo2 = repo.clone();
                    run(&["git", "status", "--porcelain"], Some(&repo2), move |out| {
                        *git.borrow_mut() = git_frag(&branch, !out.trim().is_empty());
                        recompose(&info, &runtimes.borrow(), &git.borrow(), *git_time.borrow());
                    });
                }
                {
                    let git = self.git.clone();
                    let runtimes = self.runtimes.clone();
                    let info = self.info.clone();
                    let git_time = self.git_time.clone();
                    run(&["git", "log", "-1", "--format=%ct"], Some(&repo), move |out| {
                        *git_time.borrow_mut() = out.trim().parse::<i64>().ok();
                        recompose(&info, &runtimes.borrow(), &git.borrow(), *git_time.borrow());
                    });
                }
            }
            None => {
                self.git.borrow_mut().clear();
                *self.git_time.borrow_mut() = None;
            }
        }

        // Runtimes: detect by marker; show cached versions now, fetch the rest.
        let detected = detect_runtimes(deepest);
        *self.runtimes.borrow_mut() = runtime_frag(&detected, &self.versions.borrow());
        for rt in &detected {
            if self.versions.borrow().contains_key(rt.tool) {
                continue;
            }
            let tool = rt.tool;
            let detected = detected.clone();
            let versions = self.versions.clone();
            let runtimes = self.runtimes.clone();
            let git = self.git.clone();
            let info = self.info.clone();
            let git_time = self.git_time.clone();
            let mut argv = vec![rt.cmd];
            argv.extend_from_slice(rt.args);
            run(&argv, None, move |out| {
                versions
                    .borrow_mut()
                    .insert(tool.to_string(), parse_version(&out));
                *runtimes.borrow_mut() = runtime_frag(&detected, &versions.borrow());
                recompose(&info, &runtimes.borrow(), &git.borrow(), *git_time.borrow());
            });
        }

        recompose(
            &self.info,
            &self.runtimes.borrow(),
            &self.git.borrow(),
            *self.git_time.borrow(),
        );
    }
}

/// One clickable breadcrumb segment, with hover wired to the cross-modal highlight.
fn make_segment(
    dir: &Path,
    on_navigate: &Rc<dyn Fn(PathBuf)>,
    on_hover: &Rc<dyn Fn(Option<PathBuf>)>,
) -> gtk::Button {
    let name = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.to_string_lossy().into_owned());
    let button = gtk::Button::builder().label(name).build();
    button.add_css_class("flat");
    button.add_css_class("breadcrumb-segment");
    // The full path on hover, plus a hint at the copy gesture.
    button.set_tooltip_text(Some(&format!(
        "{}\nRight-click to copy",
        dir.to_string_lossy()
    )));
    {
        let on_navigate = on_navigate.clone();
        let p = dir.to_path_buf();
        button.connect_clicked(move |_| on_navigate(p.clone()));
    }
    {
        let motion = gtk::EventControllerMotion::new();
        {
            let on_hover = on_hover.clone();
            let p = dir.to_path_buf();
            motion.connect_enter(move |_, _, _| on_hover(Some(p.clone())));
        }
        {
            let on_hover = on_hover.clone();
            motion.connect_leave(move |_| on_hover(None));
        }
        button.add_controller(motion);
    }
    // Right-click → copy this segment's absolute path straight to the clipboard
    // (no intermediate menu). Generic over depth: the deepest segment is the
    // current directory, so this is also "copy the path I'm looking at" without a
    // dedicated current-path-only control.
    {
        let p = dir.to_path_buf();
        let click = gtk::GestureClick::new();
        click.set_button(gtk::gdk::BUTTON_SECONDARY);
        click.connect_pressed(move |gesture, _, x, y| {
            let Some(button) = gesture.widget().and_downcast::<gtk::Button>() else {
                return;
            };
            copy_path(&button, &p, x, y);
        });
        button.add_controller(click);
    }
    button
}

/// Copy a segment's path and flash a tooltip-styled "Copied" confirmation that
/// fades on its own.
fn copy_path(anchor: &gtk::Button, path: &Path, x: f64, y: f64) {
    // Strip control characters before putting the path on the clipboard. A
    // directory name may legally contain a newline (any byte but NUL and '/'); if
    // such a path were pasted into a terminal, the embedded newline would execute
    // the trailing segment as a command. These chars never belong in real paths, so
    // dropping them makes the clipboard content safe to paste anywhere.
    let text: String = path
        .to_string_lossy()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    anchor.clipboard().set_text(&text);

    let toast = gtk::Popover::new();
    toast.add_css_class("copied-toast");
    // A passive confirmation, not a menu: don't grab input or dismiss on click —
    // it just appears at the pointer and pops down after a moment.
    toast.set_autohide(false);
    toast.set_has_arrow(false);
    toast.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    toast.set_child(Some(&gtk::Label::new(Some("Copied"))));
    toast.set_parent(anchor);
    // The segment is rebuilt on navigation/resize, so unparent once it closes.
    toast.connect_closed(|t| t.unparent());
    toast.popup();
    let toast = toast.clone();
    glib::timeout_add_local_once(Duration::from_millis(900), move || toast.popdown());
}

fn breadcrumb_sep() -> gtk::Label {
    let sep = gtk::Label::new(Some("›"));
    sep.add_css_class("breadcrumb-sep");
    sep
}

/// Rebuild the breadcrumb, collapsing from the left (after root) with a "…" when
/// the segments don't fit the pane; the scroller scrolls only when even
/// root/…/current overflows. Re-run on path change and on resize.
fn rebuild_breadcrumb(
    path_box: &gtk::Box,
    scroller: &gtk::ScrolledWindow,
    path: &[PathBuf],
    on_navigate: &Rc<dyn Fn(PathBuf)>,
    on_hover: &Rc<dyn Fn(Option<PathBuf>)>,
) {
    while let Some(child) = path_box.first_child() {
        path_box.remove(&child);
    }
    let n = path.len();
    if n == 0 {
        return;
    }

    // Build + show the full breadcrumb first (so widths measure with CSS applied).
    let buttons: Vec<gtk::Button> = path
        .iter()
        .map(|dir| make_segment(dir, on_navigate, on_hover))
        .collect();
    for (i, b) in buttons.iter().enumerate() {
        if i > 0 {
            path_box.append(&breadcrumb_sep());
        }
        path_box.append(b);
    }

    let avail = scroller.width();
    let total = path_box.measure(gtk::Orientation::Horizontal, -1).1;
    // Fits (or not laid out yet, or too short to elide) → leave the full bar.
    if avail <= 0 || total <= avail || n <= 2 {
        return;
    }

    let widths: Vec<i32> = buttons
        .iter()
        .map(|b| b.measure(gtk::Orientation::Horizontal, -1).1)
        .collect();
    let seg_sum: i32 = widths.iter().sum();
    // Average separator width derived from the measured total (box spacing is 0).
    let sep_w = ((total - seg_sum).max(0)) / (n as i32 - 1);
    let ell_w = sep_w * 2; // "…" ≈ a couple of separators; the scroller covers slack.

    // Always keep root + current; add tail segments (right→left) while they fit.
    let mut used = widths[0] + sep_w + ell_w;
    let mut tail: Vec<usize> = Vec::new();
    let mut i = n - 1;
    loop {
        let add = sep_w + widths[i];
        if tail.is_empty() || used + add <= avail {
            used += add;
            tail.push(i);
            if i == 1 {
                break;
            }
            i -= 1;
        } else {
            break;
        }
    }
    // Everything after root fits → nothing actually elided; keep the full bar.
    if tail.len() >= n - 1 {
        return;
    }
    tail.reverse();

    // Rebuild: root … tail.
    while let Some(child) = path_box.first_child() {
        path_box.remove(&child);
    }
    path_box.append(&make_segment(&path[0], on_navigate, on_hover));
    path_box.append(&breadcrumb_sep());
    let ellipsis = gtk::Label::new(Some("…"));
    ellipsis.add_css_class("breadcrumb-sep");
    path_box.append(&ellipsis);
    for &idx in &tail {
        path_box.append(&breadcrumb_sep());
        path_box.append(&make_segment(&path[idx], on_navigate, on_hover));
    }
}

/// Compose the right group markup: runtimes · git · clock, joined by thin seps.
/// The clock shows time since the last commit when in a repo, else the wall clock.
fn recompose(info: &gtk::Label, runtimes: &str, git: &str, git_time: Option<i64>) {
    let clock = match git_time {
        Some(ts) => {
            let now = glib::DateTime::now_utc().map(|d| d.to_unix()).unwrap_or(ts);
            format!("<span foreground='#9aa0a6'>{CLOCK} {}</span>", relative(now - ts))
        }
        None => {
            let now = glib::DateTime::now_local()
                .and_then(|dt| dt.format("%H:%M"))
                .map(|s| s.to_string())
                .unwrap_or_default();
            format!("<span foreground='#9aa0a6'>{CLOCK} {now}</span>")
        }
    };

    let sep = format!("<span foreground='#5a5a5a'> {THIN} </span>");
    let mut parts: Vec<&str> = Vec::new();
    if !runtimes.is_empty() {
        parts.push(runtimes);
    }
    if !git.is_empty() {
        parts.push(git);
    }
    let mut markup = parts.join(&sep);
    if !markup.is_empty() {
        markup.push_str(&sep);
    }
    markup.push_str(&clock);
    info.set_markup(&markup);
}

/// Coarse relative time ("now", "5m", "3h", "2d", "1w").
fn relative(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        "now".to_string()
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h", s / 3600)
    } else if s < 604_800 {
        format!("{}d", s / 86_400)
    } else {
        format!("{}w", s / 604_800)
    }
}

fn git_frag(branch: &str, dirty: bool) -> String {
    let color = if dirty { "#ebcb8b" } else { "#a3be8c" };
    let mark = if dirty { "*" } else { "" };
    format!(
        "<span foreground='{color}'>{BRANCH} {}{mark}</span>",
        glib::markup_escape_text(branch)
    )
}

fn runtime_frag(detected: &[&'static Runtime], versions: &HashMap<String, String>) -> String {
    detected
        .iter()
        .filter_map(|rt| {
            versions.get(rt.tool).map(|v| {
                format!(
                    "<span foreground='{}'>{} {}</span>",
                    rt.color,
                    rt.icon,
                    glib::markup_escape_text(v)
                )
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Walk up from `dir` to a `.git` directory; return (repo root, branch name).
fn git_branch(dir: &Path) -> Option<(PathBuf, String)> {
    let mut cur = Some(dir);
    while let Some(d) = cur {
        let head = d.join(".git").join("HEAD");
        if let Ok(contents) = std::fs::read_to_string(&head) {
            let head = contents.trim();
            let branch = head
                .strip_prefix("ref: refs/heads/")
                .map(|s| s.to_string())
                .unwrap_or_else(|| head.chars().take(7).collect());
            return Some((d.to_path_buf(), branch));
        }
        cur = d.parent();
    }
    None
}

fn detect_runtimes(dir: &Path) -> Vec<&'static Runtime> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for rt in RUNTIMES {
        if seen.contains(rt.tool) {
            continue;
        }
        if dir.join(rt.marker).exists() {
            out.push(rt);
            seen.insert(rt.tool);
        }
    }
    out
}

/// Extract a `1.2.3`-style version from a `--version` line.
fn parse_version(s: &str) -> String {
    for token in s.split_whitespace() {
        let t = token.trim_start_matches(|c: char| !c.is_ascii_digit());
        if t.contains('.') && t.starts_with(|c: char| c.is_ascii_digit()) {
            return t
                .trim_end_matches(|c: char| !(c.is_ascii_digit() || c == '.'))
                .to_string();
        }
    }
    String::new()
}

/// Run a command async; deliver stdout to `cb` on the main loop.
fn run(argv: &[&str], cwd: Option<&Path>, cb: impl FnOnce(String) + 'static) {
    let launcher = gio::SubprocessLauncher::new(
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    );
    if let Some(cwd) = cwd {
        launcher.set_cwd(cwd);
    }
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(|s| std::ffi::OsStr::new(*s)).collect();
    if let Ok(proc) = launcher.spawn(&argv) {
        proc.communicate_utf8_async(None, gio::Cancellable::NONE, move |res| {
            let out = res
                .ok()
                .and_then(|(stdout, _)| stdout)
                .map(|g| g.to_string())
                .unwrap_or_default();
            cb(out);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::parse_version;

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("rustc 1.96.0 (abc 2026)"), "1.96.0");
        assert_eq!(parse_version("v20.11.0"), "20.11.0");
        assert_eq!(parse_version("go version go1.22.1 linux/amd64"), "1.22.1");
        assert_eq!(parse_version("Python 3.12.1"), "3.12.1");
    }
}
