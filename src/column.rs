//! One Miller column: a `GtkListView` over a single directory, backed by a
//! `GtkDirectoryList` (async enumeration + live file-monitor updates for free).
//!
//! Patterns here are adapted from euclio/fm (MIT) — notably retrieving the
//! `gio::File` for a row via the synthetic `"standard::file"` attribute that
//! `GtkDirectoryList` attaches to each `GFileInfo`.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use relm4::factory::{DynamicIndex, FactoryComponent, FactorySender};
use relm4::gtk::{self, gio, pango, prelude::*};

/// Fixed column width — avoids the Miller-columns "deep nesting → unreadably
/// narrow columns" failure mode; horizontal auto-scroll keeps the active edge
/// visible instead of shrinking columns.
const WIDTH: i32 = 240;

#[derive(Debug)]
pub struct Column {
    selection: gtk::SingleSelection,
    index: DynamicIndex,
    /// Set while we select an entry programmatically, so the selection-changed
    /// handler doesn't mistake it for a user click and emit a navigation.
    suppress: Rc<Cell<bool>>,
    /// A child path to highlight once the (async) directory listing contains it.
    pending: Rc<RefCell<Option<PathBuf>>>,
}

#[derive(Debug)]
// `SelectChild` is only ever sent with the `terminal` feature (reverse sync).
#[cfg_attr(not(feature = "terminal"), allow(dead_code))]
pub enum ColumnInput {
    /// Highlight the row for this child path (used when the terminal cd's and
    /// the navigator follows). Highlights without emitting a selection.
    SelectChild(PathBuf),
}

/// Emitted when the user selects an entry in this column.
#[derive(Debug)]
pub enum ColumnOutput {
    Selected {
        index: usize,
        file: gio::File,
        is_dir: bool,
    },
}

#[relm4::factory(pub)]
impl FactoryComponent for Column {
    type Init = gio::File;
    type Input = ColumnInput;
    type Output = ColumnOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;
    type Widgets = ColumnWidgets;

    view! {
        gtk::ScrolledWindow {
            set_width_request: WIDTH,
            set_hscrollbar_policy: gtk::PolicyType::Never,
            set_vexpand: true,
            add_css_class: "column",

            #[name = "list_view"]
            gtk::ListView {
                set_single_click_activate: false,
            }
        }
    }

    fn init_model(dir: Self::Init, index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let attributes = [
            "standard::name",
            "standard::display-name",
            "standard::icon",
            "standard::type",
            "standard::is-symlink",
            "standard::content-type",
        ]
        .join(",");

        let directory_list = gtk::DirectoryList::new(Some(attributes.as_str()), Some(&dir));
        let sort_model = gtk::SortListModel::new(Some(directory_list), Some(file_sorter()));
        let selection = gtk::SingleSelection::builder()
            .model(&sort_model)
            .autoselect(false)
            .can_unselect(true)
            .build();

        Column {
            selection,
            index: index.clone(),
            suppress: Rc::new(Cell::new(false)),
            pending: Rc::new(RefCell::new(None)),
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &gtk::Widget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let factory = gtk::SignalListItemFactory::new();

        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let icon = gtk::Image::new();
            let label = gtk::Label::builder()
                .ellipsize(pango::EllipsizeMode::Middle)
                .xalign(0.0)
                .build();
            let arrow = gtk::Image::builder()
                .halign(gtk::Align::End)
                .hexpand(true)
                .build();
            row.append(&icon);
            row.append(&label);
            row.append(&arrow);
            item.set_child(Some(&row));
        });

        factory.connect_bind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let info = item.item().and_downcast::<gio::FileInfo>().unwrap();
            let row = item.child().and_downcast::<gtk::Box>().unwrap();
            let icon = row.first_child().and_downcast::<gtk::Image>().unwrap();
            let label = icon.next_sibling().and_downcast::<gtk::Label>().unwrap();
            let arrow = label.next_sibling().and_downcast::<gtk::Image>().unwrap();

            if let Some(gicon) = info.icon() {
                icon.set_from_gicon(&gicon);
            }
            label.set_label(&info.display_name());
            if info.file_type() == gio::FileType::Directory {
                arrow.set_icon_name(Some("go-next-symbolic"));
            } else {
                arrow.set_icon_name(None);
            }
        });

        let widgets = view_output!();
        widgets.list_view.set_factory(Some(&factory));
        widgets.list_view.set_model(Some(&self.selection));

        // Selecting an entry (mouse click or keyboard) drives navigation —
        // unless we set the selection ourselves to follow the terminal.
        let sender = sender.clone();
        let index = self.index.clone();
        let suppress = self.suppress.clone();
        self.selection
            .connect_selection_changed(move |selection, _, _| {
                if suppress.get() {
                    return;
                }
                let Some(info) = selection.selected_item().and_downcast::<gio::FileInfo>() else {
                    return;
                };
                let file = info
                    .attribute_object("standard::file")
                    .and_downcast::<gio::File>()
                    .expect("GtkDirectoryList sets the standard::file attribute");
                let is_dir = info.file_type() == gio::FileType::Directory;
                let _ = sender.output(ColumnOutput::Selected {
                    index: index.current_index(),
                    file,
                    is_dir,
                });
            });

        // The directory loads asynchronously, so retry any pending highlight as
        // items arrive.
        let pending = self.pending.clone();
        let suppress = self.suppress.clone();
        self.selection
            .connect_items_changed(move |selection, _, _, _| {
                apply_pending(selection, &pending, &suppress);
            });

        widgets
    }

    fn update(&mut self, msg: Self::Input, _sender: FactorySender<Self>) {
        match msg {
            ColumnInput::SelectChild(path) => {
                *self.pending.borrow_mut() = Some(path);
                apply_pending(&self.selection, &self.pending, &self.suppress);
            }
        }
    }
}

/// Select the row whose file matches the pending child path, if present in the
/// model yet. Suppresses the selection-changed → navigation echo.
fn apply_pending(
    selection: &gtk::SingleSelection,
    pending: &Rc<RefCell<Option<PathBuf>>>,
    suppress: &Rc<Cell<bool>>,
) {
    let Some(want) = pending.borrow().clone() else {
        return;
    };
    for i in 0..selection.n_items() {
        let Some(info) = selection.item(i).and_downcast::<gio::FileInfo>() else {
            continue;
        };
        let path = info
            .attribute_object("standard::file")
            .and_downcast::<gio::File>()
            .and_then(|file| file.path());
        if path.as_deref() == Some(want.as_path()) {
            if selection.selected() != i {
                suppress.set(true);
                selection.set_selected(i);
                suppress.set(false);
            }
            *pending.borrow_mut() = None;
            return;
        }
    }
}

/// Directories first, then case-insensitive by display name.
fn file_sorter() -> gtk::Sorter {
    gtk::CustomSorter::new(|a, b| {
        let a = a.downcast_ref::<gio::FileInfo>().unwrap();
        let b = b.downcast_ref::<gio::FileInfo>().unwrap();
        let a_dir = a.file_type() == gio::FileType::Directory;
        let b_dir = b.file_type() == gio::FileType::Directory;
        match (a_dir, b_dir) {
            (true, false) => gtk::Ordering::Smaller,
            (false, true) => gtk::Ordering::Larger,
            _ => a
                .display_name()
                .to_lowercase()
                .cmp(&b.display_name().to_lowercase())
                .into(),
        }
    })
    .upcast()
}
