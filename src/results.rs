//! The search results pane (the `console` feature): a list of grep/find hits
//! shown between the console and the browser. A recognised search command
//! (grep/rg/find/fd/glob) routes its output here instead of the transcript;
//! selecting a row steers the browser to that file; closing hides the pane.
//!
//! The list is a **virtualised `GtkListView`** over a `gio::ListStore` of
//! `ResultObject`s, so only the handful of rows on screen are ever realised as
//! widgets. Virtualisation bounds the *widgets*, not the *data*: the model still
//! holds one object per row and the parse builds one row per hit, so a
//! match-everything search is capped at `MAX_ROWS` (with the true total reported)
//! — and the upstream stdout read is byte-capped in `app.rs` (`MAX_SEARCH_BYTES`).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::gtk::subclass::prelude::*;
use relm4::gtk::{self, gio, glib, pango, prelude::*};

/// Cap on rows materialised into the model. `GtkListView` virtualises the *widgets*,
/// but the `ListStore` still holds one `ResultObject` per row, and the parse builds
/// one `ResultRow` per hit — so a match-everything search would still allocate
/// millions of objects synchronously. We show the first `MAX_ROWS` and report the
/// true total. (Bounding the upstream stdout read is a separate follow-up.)
const MAX_ROWS: usize = 5000;

/// One result: a file, an optional line number (grep), and the matched text.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultRow {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub text: String,
}

mod imp {
    use super::*;

    /// GObject wrapper so result rows can live in a `gio::ListStore` (the model a
    /// `GtkListView` virtualises over).
    #[derive(Default)]
    pub struct ResultObject {
        pub row: RefCell<Option<ResultRow>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ResultObject {
        const NAME: &'static str = "SeResultObject";
        type Type = super::ResultObject;
    }

    impl ObjectImpl for ResultObject {}
}

glib::wrapper! {
    pub struct ResultObject(ObjectSubclass<imp::ResultObject>);
}

impl ResultObject {
    fn new(row: ResultRow) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().row.borrow_mut() = Some(row);
        obj
    }

    fn row(&self) -> ResultRow {
        self.imp().row.borrow().clone().expect("ResultObject row set")
    }
}

pub struct Results {
    pub widget: gtk::Box,
    store: gio::ListStore,
    title: gtk::Label,
    /// The directory the results are relative to (read by `bind` for display).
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

        let base: Rc<RefCell<PathBuf>> = Rc::new(RefCell::new(PathBuf::new()));
        let store = gio::ListStore::new::<ResultObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&store)
            .autoselect(false)
            .can_unselect(true)
            .build();

        // A row is a fixed [location, matched-text] pair; build the structure once
        // (setup) and fill it per item (bind), so the view can recycle widgets.
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.add_css_class("results-row");
            let loc = gtk::Label::builder()
                .xalign(0.0)
                .css_classes(["monospace", "results-loc"])
                .build();
            let text = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::End)
                .hexpand(true)
                .css_classes(["monospace", "dim-label"])
                .build();
            row.append(&loc);
            row.append(&text);
            item.set_child(Some(&row));
        });
        {
            let base = base.clone();
            factory.connect_bind(move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                let Some(obj) = item.item().and_downcast::<ResultObject>() else {
                    return;
                };
                let Some(row) = item.child().and_downcast::<gtk::Box>() else {
                    return;
                };
                let loc = row.first_child().and_downcast::<gtk::Label>().unwrap();
                let text = loc.next_sibling().and_downcast::<gtk::Label>().unwrap();

                let r = obj.row();
                let rel = r
                    .path
                    .strip_prefix(&*base.borrow())
                    .unwrap_or(&r.path)
                    .display()
                    .to_string();
                loc.set_label(&match r.line {
                    Some(n) => format!("{rel}:{n}"),
                    None => rel,
                });
                let matched = r.text.trim();
                text.set_label(matched);
                text.set_visible(!matched.is_empty());
            });
        }

        let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
        list.add_css_class("results-list");
        // Selecting a result steers the browser — a single click is the gesture.
        list.set_single_click_activate(true);
        {
            let on_select = Rc::new(on_select);
            list.connect_activate(move |list, pos| {
                if let Some(obj) = list
                    .model()
                    .and_then(|m| m.item(pos))
                    .and_downcast::<ResultObject>()
                {
                    let r = obj.row();
                    on_select(r.path, r.line);
                }
            });
        }

        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&list)
            .build();
        widget.append(&scroll);

        Results {
            widget,
            store,
            title,
            base,
        }
    }

    /// Replace the contents with `rows` (already capped at `MAX_ROWS` by `parse`;
    /// paths relative to `base` for display). `total` is the true match count and
    /// `truncated` is set when the upstream read hit its byte cap — so the title
    /// reads `shown of total`, or `shown+` when the count itself is a lower bound.
    pub fn set_rows(
        &self,
        query: &str,
        base: &Path,
        rows: Vec<ResultRow>,
        total: usize,
        truncated: bool,
    ) {
        *self.base.borrow_mut() = base.to_path_buf();
        let shown = rows.len();
        let count = if truncated {
            format!("{shown}+ results (output truncated)")
        } else if total > shown {
            format!("{shown} of {total} results")
        } else {
            format!("{total} result{}", if total == 1 { "" } else { "s" })
        };
        self.title.set_text(&format!("{count} — {}", query.trim()));
        self.store.remove_all();
        let objects: Vec<ResultObject> = rows.into_iter().map(ResultObject::new).collect();
        self.store.extend_from_slice(&objects);
    }

    pub fn clear(&self) {
        self.store.remove_all();
    }
}

/// Parse search-command output into result rows, resolving relative paths against
/// `base`. Recognises grep/rg `path:line:text`; otherwise treats each line as a
/// path (find/fd/glob). Returns `(rows, total)` where `rows` is capped at
/// `MAX_ROWS` (so the intermediate `Vec` can't blow up on a match-everything
/// search) and `total` counts every matching line, so the caller can report
/// `shown of total`. Lines that don't resolve to a path are skipped.
pub fn parse(output: &str, base: &Path) -> (Vec<ResultRow>, usize) {
    let mut rows = Vec::new();
    let mut total = 0;
    for line in output.lines() {
        if line.trim().is_empty() {
            continue;
        }
        total += 1;
        // Count every hit, but stop *storing* past the cap (the title still gets
        // the true total; the model only ever holds `MAX_ROWS`).
        if rows.len() >= MAX_ROWS {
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
    (rows, total)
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
        let (rows, total) = parse(out, base);
        assert_eq!(rows.len(), 3);
        assert_eq!(total, 3);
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
        let (rows, _) = parse("weird:notanumber:thing\n", Path::new("/b"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].line, None);
        assert_eq!(rows[0].path, PathBuf::from("/b/weird:notanumber:thing"));
    }

    #[test]
    fn absolute_paths_kept() {
        let (rows, _) = parse("/etc/hosts\n", Path::new("/b"));
        assert_eq!(rows[0].path, PathBuf::from("/etc/hosts"));
    }

    #[test]
    fn caps_rows_but_counts_total() {
        // More matches than the cap → store only MAX_ROWS, report the true total.
        let out: String = (0..MAX_ROWS + 50).map(|i| format!("f{i}\n")).collect();
        let (rows, total) = parse(&out, Path::new("/b"));
        assert_eq!(rows.len(), MAX_ROWS);
        assert_eq!(total, MAX_ROWS + 50);
    }
}
