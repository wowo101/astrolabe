//! The search results pane (the `console` feature): a striped list of grep/find
//! hits shown between the console and the browser. A recognised search command
//! (grep/rg/find/fd/glob) routes its output here instead of the transcript;
//! selecting a row steers the browser to that file; closing hides the pane.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::gtk::{self, pango, prelude::*};

/// Cap on rows materialised into the (non-virtualising) `GtkListBox`. A search can
/// match millions of files; building a widget per row would freeze the UI and
/// exhaust memory. We show the first `MAX_ROWS` and report the true total.
const MAX_ROWS: usize = 5000;

/// One result: a file, an optional line number (grep), and the matched text.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultRow {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub text: String,
}

pub struct Results {
    pub widget: gtk::Box,
    list: gtk::ListBox,
    title: gtk::Label,
    /// Backing data, indexed by row position (for the activation callback).
    rows: Rc<RefCell<Vec<ResultRow>>>,
    /// The directory the results are relative to (for display + resolution).
    base: Rc<RefCell<PathBuf>>,
}

impl Results {
    /// `on_select` fires with a result's absolute path and optional line (grep
    /// hit) when a row is activated; `on_close` fires on the close button.
    pub fn new(
        on_select: impl Fn(PathBuf, Option<u32>) + 'static,
        on_close: impl Fn() + 'static,
    ) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("results-pane");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        header.add_css_class("results-header");
        let title = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_tooltip_text(Some("Close results"));
        close.connect_clicked(move |_| on_close());
        header.append(&title);
        header.append(&close);
        widget.append(&header);

        let list = gtk::ListBox::new();
        list.add_css_class("results-list");
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&list)
            .build();
        widget.append(&scroll);

        let rows: Rc<RefCell<Vec<ResultRow>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let rows = rows.clone();
            list.connect_row_activated(move |_, row| {
                if let Some(r) = rows.borrow().get(row.index() as usize) {
                    on_select(r.path.clone(), r.line);
                }
            });
        }

        Results {
            widget,
            list,
            title,
            rows,
            base: Rc::new(RefCell::new(PathBuf::new())),
        }
    }

    /// Replace the contents with `rows` (paths relative to `base` for display).
    /// At most `MAX_ROWS` are materialised; the title reports the true total.
    pub fn set_rows(&self, query: &str, base: &Path, mut rows: Vec<ResultRow>) {
        self.clear();
        *self.base.borrow_mut() = base.to_path_buf();
        let total = rows.len();
        let shown = total.min(MAX_ROWS);
        let count = if total > shown {
            format!("{shown} of {total} results")
        } else {
            format!("{total} result{}", if total == 1 { "" } else { "s" })
        };
        self.title.set_text(&format!("{count} — {}", query.trim()));
        rows.truncate(shown); // keep the stored rows aligned with the built widgets
        for r in &rows {
            self.list.append(&self.make_row(r, base));
        }
        *self.rows.borrow_mut() = rows;
    }

    fn make_row(&self, r: &ResultRow, base: &Path) -> gtk::ListBoxRow {
        let rel = r
            .path
            .strip_prefix(base)
            .unwrap_or(&r.path)
            .display()
            .to_string();
        let loc = match r.line {
            Some(n) => format!("{rel}:{n}"),
            None => rel,
        };
        let row = gtk::ListBoxRow::new();
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.add_css_class("results-row");
        b.append(
            &gtk::Label::builder()
                .label(&loc)
                .xalign(0.0)
                .css_classes(["monospace", "results-loc"])
                .build(),
        );
        if !r.text.trim().is_empty() {
            b.append(
                &gtk::Label::builder()
                    .label(r.text.trim())
                    .xalign(0.0)
                    .ellipsize(pango::EllipsizeMode::End)
                    .hexpand(true)
                    .css_classes(["monospace", "dim-label"])
                    .build(),
            );
        }
        row.set_child(Some(&b));
        row
    }

    pub fn clear(&self) {
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        self.rows.borrow_mut().clear();
    }
}

/// Parse search-command output into result rows, resolving relative paths against
/// `base`. Recognises grep/rg `path:line:text`; otherwise treats each line as a
/// path (find/fd/glob). Lines that don't resolve to a path are skipped.
pub fn parse(output: &str, base: &Path) -> Vec<ResultRow> {
    let mut rows = Vec::new();
    for line in output.lines() {
        if line.trim().is_empty() {
            continue;
        }
        // grep -n / rg style: `path:line:text`.
        let mut parts = line.splitn(3, ':');
        if let (Some(p), Some(num), Some(text)) = (parts.next(), parts.next(), parts.next()) {
            if let Ok(lineno) = num.parse::<u32>() {
                rows.push(ResultRow {
                    path: resolve(base, p),
                    line: Some(lineno),
                    text: text.to_string(),
                });
                continue;
            }
        }
        // Otherwise a bare path (find/fd/glob).
        rows.push(ResultRow {
            path: resolve(base, line.trim()),
            line: None,
            text: String::new(),
        });
    }
    rows
}

/// Resolve a (possibly `./`-prefixed, possibly relative) path against `base`.
fn resolve(base: &Path, p: &str) -> PathBuf {
    let p = p.strip_prefix("./").unwrap_or(p);
    let path = Path::new(p);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_grep_and_paths() {
        let base = Path::new("/proj");
        let out = "src/app.rs:42:    // TODO: fix\n./README.md\nsrc/lib.rs:7:fn x()\n\n";
        let rows = parse(out, base);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].path, PathBuf::from("/proj/src/app.rs"));
        assert_eq!(rows[0].line, Some(42));
        assert_eq!(rows[0].text, "    // TODO: fix");
        // `./`-prefixed bare path.
        assert_eq!(rows[1].path, PathBuf::from("/proj/README.md"));
        assert_eq!(rows[1].line, None);
        assert_eq!(rows[2].line, Some(7));
    }

    #[test]
    fn non_numeric_middle_is_a_path() {
        // A Windows-y or odd path without a numeric second field → treated as path.
        let rows = parse("weird:notanumber:thing\n", Path::new("/b"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].line, None);
        assert_eq!(rows[0].path, PathBuf::from("/b/weird:notanumber:thing"));
    }

    #[test]
    fn absolute_paths_kept() {
        let rows = parse("/etc/hosts\n", Path::new("/b"));
        assert_eq!(rows[0].path, PathBuf::from("/etc/hosts"));
    }
}
