// SPDX-License-Identifier: MPL-2.0
//! The search results pane (the `console` feature): a list of hits shown between
//! the console and the browser. A recognised search command (grep/rg/find/fd/
//! glob/locate) routes its output here instead of the transcript, and the indexed
//! search (`search.rs`) fills it in batches as its sources answer; selecting a row
//! steers the browser to that file; closing hides the pane.
//!
//! The list is a **virtualised `GtkListView`** over a `gio::ListStore` of
//! `ResultObject`s, so only the handful of rows on screen are ever realised as
//! widgets. Virtualisation bounds the *widgets*, not the *data*: the model still
//! holds one object per row and the parse builds one row per hit, so a
//! match-everything search is capped at `MAX_ROWS` (with the true total reported)
//! — and the upstream stdout read is byte-capped in `actions.rs` (`MAX_SEARCH_BYTES`).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::gtk::subclass::prelude::*;
use relm4::gtk::{self, gio, glib, pango, prelude::*};

/// Cap on rows materialised into the model. `GtkListView` virtualises the *widgets*,
/// but the `ListStore` still holds one `ResultObject` per row, and the parse builds
/// one `ResultRow` per hit — so a match-everything search would still allocate
/// millions of objects synchronously. We show the first `MAX_ROWS` and report the
/// true total; the stdout feeding the parse is byte-capped upstream (`MAX_SEARCH_BYTES`).
pub(crate) const MAX_ROWS: usize = 5000;

/// One result: a file, an optional line number (grep), the matched text, and
/// byte-identical copies of the file found elsewhere (listed on this row).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResultRow {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub text: String,
    pub copies: Vec<PathBuf>,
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
    /// "Search all of Home", shown while an indexed search covers a folder below it.
    widen: gtk::Button,
    /// The result the browser was last steered to (cleared for a new set).
    shown: Rc<RefCell<Option<ResultRow>>>,
    /// The directory the results are relative to (read by `bind` for display).
    base: Rc<RefCell<PathBuf>>,
}

impl Results {
    /// `on_select` fires with a result's absolute path and optional line (grep
    /// hit) when a row is activated; `on_close` fires on the close button and
    /// `on_widen` on "Search all of Home".
    pub fn new(
        on_select: impl Fn(PathBuf, Option<u32>) + 'static,
        on_close: impl Fn() + 'static,
        on_widen: impl Fn() + 'static,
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
        let widen = gtk::Button::with_label("Search all of Home");
        widen.add_css_class("flat");
        widen.set_visible(false);
        widen.connect_clicked(move |_| on_widen());
        header.append(&title);
        header.append(&widen);
        header.append(&close);
        widget.append(&header);

        let base: Rc<RefCell<PathBuf>> = Rc::new(RefCell::new(PathBuf::new()));
        let store = gio::ListStore::new::<ResultObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&store)
            .autoselect(false)
            .can_unselect(true)
            .build();

        // The selected result is the file the browser shows, however it was
        // selected – a click or the arrow keys – as in the columns, where moving
        // the selection is what shows a file. `force` re-steers to the same result
        // (a click on the selected row, Enter), for when the browser has moved
        // on since; otherwise a selection that lands on the result already shown
        // (the list re-filled around it) doesn't steer again.
        let shown: Rc<RefCell<Option<ResultRow>>> = Rc::default();
        let shown_field = shown.clone();
        let open = move |obj: Option<glib::Object>, force: bool| {
            let Some(obj) = obj.and_downcast::<ResultObject>() else {
                return;
            };
            let r = obj.row();
            if !force && shown.borrow().as_ref() == Some(&r) {
                return;
            }
            *shown.borrow_mut() = Some(r.clone());
            on_select(r.path, r.line);
        };
        let open: Rc<dyn Fn(Option<glib::Object>, bool)> = Rc::new(open);

        // A row is a fixed [location, matched-text] pair; build the structure once
        // (setup) and fill it per item (bind), so the view can recycle widgets.
        let factory = gtk::SignalListItemFactory::new();
        let row_open = open.clone();
        factory.connect_setup(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.add_css_class("results-row");
            // A click on a fresh row selects it (the list's own gesture), which
            // steers; a click on the row already selected changes nothing, so it
            // steers here – the browser may have moved on since. (Not the list's
            // single-click mode: that also selects whichever row the pointer
            // *enters*, and GTK re-sends that enter when the rows change under a
            // still pointer, so the arrow keys kept losing to the pointer.)
            let click = gtk::GestureClick::new();
            click.set_button(gtk::gdk::BUTTON_PRIMARY);
            {
                // Pressed runs before the list selects the row (this gesture is on
                // the row, inside the list item), so it sees the old state.
                let was_selected = Rc::new(Cell::new(false));
                let item_w = item.downgrade();
                let pressed = was_selected.clone();
                click.connect_pressed(move |_, _, _, _| {
                    pressed.set(item_w.upgrade().is_some_and(|i| i.is_selected()));
                });
                let item = item.downgrade();
                let open = row_open.clone();
                click.connect_released(move |_, n_press, _, _| {
                    if n_press == 1 && was_selected.get() {
                        if let Some(item) = item.upgrade() {
                            open(item.item(), true);
                        }
                    }
                });
            }
            row.add_controller(click);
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
                let base = base.borrow();
                let rel = |p: &Path| p.strip_prefix(&*base).unwrap_or(p).display().to_string();
                let mut label = match r.line {
                    Some(n) => format!("{}:{n}", rel(&r.path)),
                    None => rel(&r.path),
                };
                // Identical copies fold into this row: say how many, and where.
                if r.copies.is_empty() {
                    row.set_tooltip_text(None);
                } else {
                    label.push_str(&format!("  (+{} identical)", r.copies.len()));
                    let places: Vec<String> = std::iter::once(&r.path)
                        .chain(&r.copies)
                        .map(|p| rel(p))
                        .collect();
                    row.set_tooltip_text(Some(&format!(
                        "Identical in {} places:\n{}",
                        places.len(),
                        places.join("\n")
                    )));
                }
                loc.set_label(&label);
                let matched = r.text.trim();
                text.set_label(matched);
                text.set_visible(!matched.is_empty());
            });
        }

        let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
        list.add_css_class("results-list");
        {
            let open = open.clone();
            selection.connect_selection_changed(move |sel, _, _| open(sel.selected_item(), false));
        }
        // Enter (and a double click) steer again to the selected result.
        list.connect_activate(move |list, pos| open(list.model().and_then(|m| m.item(pos)), true));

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
            widen,
            shown: shown_field,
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
        let shown = rows.len();
        let count = if truncated {
            format!("{shown}+ results (output truncated)")
        } else if total > shown {
            format!("{shown} of {total} results")
        } else {
            format!("{total} result{}", plural(total))
        };
        self.start(base, &format!("{count} — {}", query.trim()), false);
        self.splice(0, 0, rows);
    }

    /// Empty the list for a new set of results relative to `base`, titled
    /// `title`; `widen` shows "Search all of Home".
    pub fn start(&self, base: &Path, title: &str, widen: bool) {
        *self.base.borrow_mut() = base.to_path_buf();
        self.shown.take();
        self.store.remove_all();
        self.set_title(title);
        self.widen.set_visible(widen);
    }

    pub fn set_title(&self, title: &str) {
        self.title.set_text(title);
    }

    /// At `pos`, remove `remove` rows and insert `rows`. Rows elsewhere keep their
    /// place (and the list its scroll position), so results can arrive in batches.
    pub fn splice(&self, pos: u32, remove: u32, rows: Vec<ResultRow>) {
        let objects: Vec<ResultObject> = rows.into_iter().map(ResultObject::new).collect();
        self.store.splice(pos, remove, &objects);
    }

    pub fn clear(&self) {
        self.store.remove_all();
    }
}

/// The plural suffix for a count of `n`: `"s"` unless `n` is 1.
pub(crate) fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// Parse search-command output into result rows, resolving relative paths against
/// `base`. Each line is, in order of preference: a path that exists (find/fd/
/// glob/locate — even one containing `:`); `path:line:text` or `path:text` whose
/// `path` is an existing file (grep/rg with or without line numbers — piped rg and
/// `grep -r` omit them); `path:line:text` by shape (a file since removed); else a
/// bare path. A file appears once, at its first match (grep prints a line per
/// match). Returns `(rows, total)` where `rows` is capped at `MAX_ROWS` (so the
/// intermediate `Vec` can't blow up on a match-everything search) and `total`
/// counts every matching file, so the caller can report `shown of total`.
pub fn parse(output: &str, base: &Path) -> (Vec<ResultRow>, usize) {
    let mut rows = Vec::new();
    let mut files = std::collections::HashSet::new();
    for line in output.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let row = parse_line(line, base);
        // Count every file, but stop *storing* past the cap (the title still gets
        // the true total; the model only ever holds `MAX_ROWS`).
        if files.insert(row.path.clone()) && rows.len() < MAX_ROWS {
            rows.push(row);
        }
    }
    (rows, files.len())
}

fn parse_line(line: &str, base: &Path) -> ResultRow {
    let whole = resolve(base, line.trim());
    if whole.exists() {
        return ResultRow { path: whole, line: None, text: String::new(), copies: Vec::new() };
    }
    // The first `:` whose prefix is an existing file splits path from the rest.
    for (i, _) in line.match_indices(':') {
        let path = resolve(base, &line[..i]);
        if path.is_file() {
            let rest = &line[i + 1..];
            return match rest.split_once(':') {
                Some((num, text)) if num.parse::<u32>().is_ok() => ResultRow {
                    path,
                    line: num.parse().ok(),
                    text: text.to_string(), copies: Vec::new(),
                },
                _ => ResultRow { path, line: None, text: rest.to_string(), copies: Vec::new() },
            };
        }
    }
    // Nothing on disk to anchor on: `path:line:text` by shape, else a bare path.
    let mut parts = line.splitn(3, ':');
    if let (Some(p), Some(num), Some(text)) = (parts.next(), parts.next(), parts.next()) {
        if let Ok(lineno) = num.parse::<u32>() {
            return ResultRow {
                path: resolve(base, p),
                line: Some(lineno),
                text: text.to_string(), copies: Vec::new(),
            };
        }
    }
    ResultRow { path: whole, line: None, text: String::new(), copies: Vec::new() }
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
    fn path_text_without_line_numbers() {
        // Piped `rg foo` / `grep -r foo` print `path:text` (no line number).
        let base = std::env::temp_dir().join(format!("se_results_{}", std::process::id()));
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("src/a.rs"), b"").unwrap();
        std::fs::write(base.join("odd:name"), b"").unwrap();
        let out = "src/a.rs:    fn x(): u8\nodd:name\n";
        let (rows, _) = parse(out, &base);
        assert_eq!(rows[0].path, base.join("src/a.rs"));
        assert_eq!(rows[0].line, None);
        assert_eq!(rows[0].text, "    fn x(): u8");
        // A whole line naming a file with a colon is that file.
        assert_eq!(rows[1].path, base.join("odd:name"));
        assert_eq!(rows[1].text, "");
        let (rows, _) = parse("odd:name:12:hit\n", &base);
        assert_eq!((rows[0].path.clone(), rows[0].line), (base.join("odd:name"), Some(12)));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn absolute_paths_kept() {
        let (rows, _) = parse("/etc/hosts\n", Path::new("/b"));
        assert_eq!(rows[0].path, PathBuf::from("/etc/hosts"));
    }

    #[test]
    fn one_row_per_file_at_its_first_match() {
        let out = "a.rs:3:first\na.rs:9:second\nb.rs:1:x\na.rs:12:third\n";
        let (rows, total) = parse(out, Path::new("/p"));
        assert_eq!(total, 2);
        let got: Vec<_> = rows.iter().map(|r| (r.path.to_str().unwrap(), r.line)).collect();
        assert_eq!(got, [("/p/a.rs", Some(3)), ("/p/b.rs", Some(1))]);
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
