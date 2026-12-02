// SPDX-License-Identifier: MPL-2.0
//! Powerline status bar (the seam bar between the command surface / columns).
//!
//! Left: the clickable **path** breadcrumb. Right: a powerline group carrying
//! **runtime** versions (detected from the current dir), **git** (branch +
//! dirty), and the **clock**. Nerd Font glyphs (JetBrainsMono Nerd Font, set in
//! CSS); the angled cap (`\u{e0b2}`) matches the group background for the
//! powerline look.
//!
//! Work happens only when the path changes (or on [`Powerline::refresh`]): the
//! branch is read synchronously from `HEAD` (cheap), while the slow probes —
//! `git status` (with `--no-optional-locks`, so it never takes `index.lock` under
//! a concurrent git command), the last-commit time and `<tool> --version` — run
//! as subprocesses after a short debounce, and a result is dropped if the path has
//! moved on since. Versions are probed in, and cached per, the project directory,
//! so a per-project toolchain (`rust-toolchain.toml`, mise) shows its own version.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use relm4::gtk::{self, gio, glib, prelude::*};

const CAP: &str = "\u{e0b2}"; //
const THIN: &str = "\u{e0b3}"; //
const BRANCH: &str = "\u{e0a0}"; //
const CLOCK: &str = "\u{f017}"; //

/// Delay before the subprocess probes run, so arrowing through directories
/// spawns them once, for where you stop.
const PROBE_DEBOUNCE: Duration = Duration::from_millis(150);

struct Runtime {
    marker: &'static str,
    tool: &'static str,
    cmd: &'static str,
    args: &'static [&'static str],
    icon: &'static str,
    /// The language's colour, for dark and for light backgrounds.
    color: (&'static str, &'static str),
}

const RUNTIMES: &[Runtime] = &[
    Runtime { marker: "Cargo.toml", tool: "rust", cmd: "rustc", args: &["--version"], icon: "\u{e7a8}", color: ("#dea584", "#a33a0d") },
    Runtime { marker: "package.json", tool: "node", cmd: "node", args: &["--version"], icon: "\u{e718}", color: ("#8cc84b", "#2f6a1e") },
    Runtime { marker: "go.mod", tool: "go", cmd: "go", args: &["version"], icon: "\u{e627}", color: ("#79d4fd", "#00687d") },
    Runtime { marker: "pyproject.toml", tool: "python", cmd: "python3", args: &["--version"], icon: "\u{e606}", color: ("#ffd43b", "#2c5e8f") },
    Runtime { marker: "requirements.txt", tool: "python", cmd: "python3", args: &["--version"], icon: "\u{e606}", color: ("#ffd43b", "#2c5e8f") },
];

/// The breadcrumb: its widgets, the path it shows, and what it was last built for
/// (so a resize that doesn't change the width doesn't rebuild it).
struct Crumbs {
    path_box: gtk::Box,
    /// Horizontal scroller around the breadcrumb (collapse with "…" first, scroll
    /// only as fallback).
    scroller: gtk::ScrolledWindow,
    path: RefCell<Vec<PathBuf>>,
    built_width: Cell<Option<i32>>,
    /// A width-change rebuild is queued (coalesces a resize drag to one per frame).
    queued: Cell<bool>,
    on_navigate: Rc<dyn Fn(PathBuf)>,
    on_hover: Rc<dyn Fn(Option<PathBuf>)>,
}

impl Crumbs {
    fn rebuild(&self) {
        let width = self.scroller.width();
        rebuild_breadcrumb(
            &self.path_box,
            &self.scroller,
            &self.path.borrow(),
            &self.on_navigate,
            &self.on_hover,
        );
        self.built_width.set(Some(width));
    }

    /// Re-elide after the viewport width changed — once per idle, and only if the
    /// width differs from the last build.
    fn queue_resize(self: &Rc<Self>) {
        if self.queued.replace(true) {
            return;
        }
        let this = self.clone();
        glib::idle_add_local_once(move || {
            this.queued.set(false);
            if this.built_width.get() != Some(this.scroller.width()) {
                this.rebuild();
            }
        });
    }
}

/// The right-hand group's state: fragments composed into `info`'s markup.
#[derive(Default)]
struct Status {
    /// The current repo's branch, if in a repo.
    branch: RefCell<Option<String>>,
    /// Detected runtimes with a known version, for the current directory.
    runtimes: RefCell<Vec<(&'static Runtime, String)>>,
    /// Unix time of the repo's last commit (the "last change"), if in a repo.
    git_time: Cell<Option<i64>>,
    /// The repo the git fragment describes, and its last known dirty state (kept
    /// while a re-probe of the same repo runs, so the mark doesn't flicker).
    repo: RefCell<Option<PathBuf>>,
    dirty: Cell<bool>,
    /// Probed versions by (tool, project directory).
    versions: RefCell<HashMap<(&'static str, PathBuf), String>>,
    /// Bumped per probe; a subprocess result from an older probe is dropped.
    generation: Cell<u64>,
    /// The markup last set — the per-second tick only touches the label when the
    /// text (or, after a light/dark switch, its colours) actually changed.
    shown: RefCell<String>,
}

impl Status {
    fn recompose(&self, info: &gtk::Label) {
        let branch = self.branch.borrow();
        let git = branch.as_deref().map(|b| (b, self.dirty.get()));
        let markup = compose(&self.runtimes.borrow(), git, self.git_time.get(), crate::theme::is_dark());
        if *self.shown.borrow() != markup {
            info.set_markup(&markup);
            *self.shown.borrow_mut() = markup;
        }
    }
}

pub struct Powerline {
    pub widget: gtk::Box,
    crumbs: Rc<Crumbs>,
    info: gtk::Label,
    status: Rc<Status>,
}

impl Powerline {
    pub fn new(
        on_navigate: impl Fn(PathBuf) + 'static,
        on_hover: impl Fn(Option<PathBuf>) + 'static,
    ) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.add_css_class("breadcrumb");
        widget.add_css_class("powerline");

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
        let crumbs = Rc::new(Crumbs {
            path_box,
            scroller: path_scroller.clone(),
            path: RefCell::new(Vec::new()),
            built_width: Cell::new(None),
            queued: Cell::new(false),
            on_navigate: Rc::new(on_navigate),
            on_hover: Rc::new(on_hover),
        });
        // Re-elide when the available width changes (page-size = viewport width).
        {
            let crumbs = crumbs.clone();
            path_scroller
                .hadjustment()
                .connect_notify_local(Some("page-size"), move |_, _| crumbs.queue_resize());
        }
        widget.append(&path_scroller);

        let cap = gtk::Label::new(Some(CAP));
        cap.add_css_class("pl-cap");
        widget.append(&cap);

        let info = gtk::Label::new(None);
        info.add_css_class("pl-group");
        widget.append(&info);

        let status = Rc::new(Status::default());
        // Recompose once a second so the clock / "time since last change" ticks
        // (the label is only touched when the text changes).
        // Weak refs: once the window's powerline is gone, the tick stops itself.
        {
            let info = info.downgrade();
            let status = Rc::downgrade(&status);
            glib::timeout_add_seconds_local(1, move || {
                match (info.upgrade(), status.upgrade()) {
                    (Some(info), Some(status)) => {
                        status.recompose(&info);
                        glib::ControlFlow::Continue
                    }
                    _ => glib::ControlFlow::Break,
                }
            });
        }
        status.recompose(&info);

        Powerline {
            widget,
            crumbs,
            info,
            status,
        }
    }

    /// Show the current navigation path (deepest = the active directory). A no-op
    /// when the path is unchanged, so selecting files within a directory costs
    /// nothing.
    pub fn update(&self, path: &[PathBuf]) {
        if *self.crumbs.path.borrow() == path {
            return;
        }
        *self.crumbs.path.borrow_mut() = path.to_vec();
        self.crumbs.rebuild();
        self.probe();
    }

    /// Re-read git and runtimes for the current directory — after a command that
    /// may have changed them (a commit, a checkout, an install).
    #[cfg_attr(not(feature = "console"), allow(dead_code))] // only commands call it
    pub fn refresh(&self) {
        self.probe();
    }

    fn probe(&self) {
        let status = &self.status;
        let generation = status.generation.get() + 1;
        status.generation.set(generation);
        let Some(dir) = self.crumbs.path.borrow().last().cloned() else {
            return;
        };

        // Git: the branch now (a cheap HEAD read); dirty + last-commit time later.
        let repo = match git_branch(&dir) {
            Some((repo, branch)) => {
                if status.repo.borrow().as_ref() != Some(&repo) {
                    status.dirty.set(false);
                    status.git_time.set(None);
                }
                *status.branch.borrow_mut() = Some(branch);
                *status.repo.borrow_mut() = Some(repo.clone());
                Some(repo)
            }
            None => {
                *status.branch.borrow_mut() = None;
                status.git_time.set(None);
                *status.repo.borrow_mut() = None;
                None
            }
        };

        // Runtimes: detect by marker; show cached versions now, fetch the rest.
        let detected = detect_runtimes(&dir);
        *status.runtimes.borrow_mut() = known_versions(&detected, &status.versions.borrow(), &dir);
        status.recompose(&self.info);

        let status = status.clone();
        let info = self.info.clone();
        glib::timeout_add_local_once(PROBE_DEBOUNCE, move || {
            if status.generation.get() != generation {
                return; // the path moved on during the debounce
            }
            let current = {
                let status = status.clone();
                move || status.generation.get() == generation
            };
            if let Some(repo) = repo {
                {
                    let (status, info, current) = (status.clone(), info.clone(), current.clone());
                    let argv = ["git", "--no-optional-locks", "status", "--porcelain"];
                    run(&argv, &repo, move |out| {
                        if current() {
                            let dirty = !out.trim().is_empty();
                            status.dirty.set(dirty);
                            status.recompose(&info);
                        }
                    });
                }
                {
                    let (status, info, current) = (status.clone(), info.clone(), current.clone());
                    run(&["git", "log", "-1", "--format=%ct"], &repo, move |out| {
                        if current() {
                            status.git_time.set(out.trim().parse::<i64>().ok());
                            status.recompose(&info);
                        }
                    });
                }
            }
            for rt in &detected {
                if status.versions.borrow().contains_key(&(rt.tool, dir.clone())) {
                    continue;
                }
                let (status, info, current) = (status.clone(), info.clone(), current.clone());
                let (detected, dir) = (detected.clone(), dir.clone());
                let tool = rt.tool;
                let mut argv = vec![rt.cmd];
                argv.extend_from_slice(rt.args);
                run(&argv, &dir.clone(), move |out| {
                    // Cache even if superseded — it's true of that directory.
                    status.versions.borrow_mut().insert((tool, dir.clone()), parse_version(&out));
                    if current() {
                        *status.runtimes.borrow_mut() =
                            known_versions(&detected, &status.versions.borrow(), &dir);
                        status.recompose(&info);
                    }
                });
            }
        });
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

/// Compose the right group markup: runtimes · git · clock, joined by thin seps,
/// in the light or dark palette. `git` is the branch and whether the tree is dirty.
/// The clock shows time since the last commit when in a repo, else the wall clock.
fn compose(
    runtimes: &[(&'static Runtime, String)],
    git: Option<(&str, bool)>,
    git_time: Option<i64>,
    dark: bool,
) -> String {
    let ink = crate::theme::ink(dark);
    let muted = ink.muted;
    let clock = match git_time {
        Some(ts) => {
            let now = glib::DateTime::now_utc().map(|d| d.to_unix()).unwrap_or(ts);
            format!("<span foreground='{muted}'>{CLOCK} {}</span>", relative(now - ts))
        }
        None => {
            let now = glib::DateTime::now_local()
                .and_then(|dt| dt.format("%H:%M"))
                .map(|s| s.to_string())
                .unwrap_or_default();
            format!("<span foreground='{muted}'>{CLOCK} {now}</span>")
        }
    };

    let sep = format!("<span foreground='{}'> {THIN} </span>", ink.faint);
    let mut parts: Vec<String> = Vec::new();
    if !runtimes.is_empty() {
        parts.push(runtime_frag(runtimes, dark));
    }
    if let Some((branch, dirty)) = git {
        parts.push(git_frag(branch, dirty, ink));
    }
    let mut markup = parts.join(&sep);
    if !markup.is_empty() {
        markup.push_str(&sep);
    }
    markup.push_str(&clock);
    markup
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

fn git_frag(branch: &str, dirty: bool, ink: &crate::theme::Ink) -> String {
    let color = if dirty { ink.dirty } else { ink.clean };
    let mark = if dirty { "*" } else { "" };
    format!(
        "<span foreground='{color}'>{BRANCH} {}{mark}</span>",
        glib::markup_escape_text(branch)
    )
}

fn runtime_frag(runtimes: &[(&'static Runtime, String)], dark: bool) -> String {
    runtimes
        .iter()
        .map(|(rt, v)| {
            let color = if dark { rt.color.0 } else { rt.color.1 };
            format!(
                "<span foreground='{color}'>{} {}</span>",
                rt.icon,
                glib::markup_escape_text(v)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The detected runtimes whose version for `dir` is already known, in order.
fn known_versions(
    detected: &[&'static Runtime],
    versions: &HashMap<(&'static str, PathBuf), String>,
    dir: &Path,
) -> Vec<(&'static Runtime, String)> {
    detected
        .iter()
        .filter_map(|rt| versions.get(&(rt.tool, dir.to_path_buf())).map(|v| (*rt, v.clone())))
        .collect()
}

/// Walk up from `dir` to a repository; return (work-tree root, branch name — or
/// the short commit id when HEAD is detached). `.git` is a directory in a plain
/// clone and a `gitdir: <path>` file in a linked worktree or submodule, whose
/// `HEAD` lives in that git dir.
fn git_branch(dir: &Path) -> Option<(PathBuf, String)> {
    let mut cur = Some(dir);
    while let Some(d) = cur {
        let dot_git = d.join(".git");
        let git_dir = if dot_git.is_file() {
            std::fs::read_to_string(&dot_git)
                .ok()
                .and_then(|s| s.trim().strip_prefix("gitdir:").map(|p| d.join(p.trim())))
        } else {
            Some(dot_git)
        };
        if let Some(contents) = git_dir.and_then(|g| std::fs::read_to_string(g.join("HEAD")).ok()) {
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

/// Run a command in `cwd` async; deliver stdout to `cb` on the main loop.
fn run(argv: &[&str], cwd: &Path, cb: impl FnOnce(String) + 'static) {
    let launcher = gio::SubprocessLauncher::new(
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    );
    launcher.set_cwd(cwd);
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
    use super::{git_branch, parse_version};
    use std::path::PathBuf;

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("rustc 1.96.0 (abc 2026)"), "1.96.0");
        assert_eq!(parse_version("v20.11.0"), "20.11.0");
        assert_eq!(parse_version("go version go1.22.1 linux/amd64"), "1.22.1");
        assert_eq!(parse_version("Python 3.12.1"), "3.12.1");
    }

    #[test]
    fn branch_from_git_dir_and_gitdir_file() {
        let root = std::env::temp_dir().join(format!("se_git_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // A plain clone: .git/HEAD.
        let main = root.join("main");
        std::fs::create_dir_all(main.join(".git/worktrees/wt")).unwrap();
        std::fs::create_dir_all(main.join("src")).unwrap();
        std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(git_branch(&main.join("src")), Some((main.clone(), "main".into())));
        // A linked worktree: .git is a file pointing at its git dir.
        let wt = root.join("wt");
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        std::fs::write(main.join(".git/worktrees/wt/HEAD"), "ref: refs/heads/feature\n").unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();
        assert_eq!(git_branch(&wt.join("sub")), Some((wt.clone(), "feature".into())));
        // Detached HEAD → short commit id.
        std::fs::write(main.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git_branch(&main), Some((main.clone(), "0123456".into())));
        assert_eq!(git_branch(&PathBuf::from("/")), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
