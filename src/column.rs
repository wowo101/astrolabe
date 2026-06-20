//! One Miller column: a header (folder/file/size summary) over a `GtkListView`
//! of a single directory, backed by a `GtkDirectoryList` (async enumeration +
//! live file-monitor updates for free).
//!
//! Patterns here are adapted from euclio/fm (MIT) — notably retrieving the
//! `gio::File` for a row via the synthetic `"standard::file"` attribute that
//! `GtkDirectoryList` attaches to each `GFileInfo`.
//!
//! Selection is made robust against the async/live model: the user's chosen
//! path is remembered in `desired` and re-applied whenever the list changes, so
//! a refresh (or a click that lands mid-load) doesn't drop the highlight or the
//! preview.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use relm4::factory::{DynamicIndex, FactoryComponent, FactorySender};
use relm4::gtk::{self, gio, pango, prelude::*};

/// Fixed column width — avoids the Miller-columns "deep nesting → unreadably
/// narrow columns" failure mode; horizontal auto-scroll keeps the active edge
/// visible instead of shrinking columns.
const WIDTH: i32 = 240;

/// What a column needs to display a directory: the directory itself and the
/// shared "show hidden files" flag (so the filter reacts to the global toggle).
pub struct ColumnInit {
    pub dir: gio::File,
    pub show_hidden: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub struct Column {
    selection: gtk::SingleSelection,
    filter: gtk::CustomFilter,
    index: DynamicIndex,
    list_view: Option<gtk::ListView>,
    /// Set while we select an entry programmatically, so the selection-changed
    /// handler doesn't mistake it for a user action and emit a navigation.
    suppress: Rc<Cell<bool>>,
    /// The path we want selected, re-applied as the (async/live) model changes.
    desired: Rc<RefCell<Option<PathBuf>>>,
    /// Whether re-applying `desired` should emit (true for user selections,
    /// false for the terminal-driven highlight, which must not loop back).
    desired_emit: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub enum ColumnInput {
    /// Move the selection by a delta (keyboard up/down); emits a selection.
    MoveSelection(i32),
    /// Select the first entry if nothing is selected (entering a column).
    SelectFirst,
    /// Give the list keyboard focus.
    GrabFocus,
    /// Re-evaluate the hidden-files filter (the global toggle changed).
    RefreshFilter,
    /// Highlight the row for this child path *without* emitting (terminal reverse
    /// sync, so following the shell's cwd doesn't loop back as a navigation).
    #[cfg(feature = "terminal")]
    SelectChild(PathBuf),
}

/// Emitted when an entry in this column becomes selected.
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
    type Init = ColumnInit;
    type Input = ColumnInput;
    type Output = ColumnOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::Box;
    type Widgets = ColumnWidgets;

    view! {
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_width_request: WIDTH,
            add_css_class: "column",

            #[name = "header"]
            gtk::Label {
                add_css_class: "column-header",
                set_xalign: 0.0,
                set_single_line_mode: true,
                set_ellipsize: pango::EllipsizeMode::End,
            },

            gtk::ScrolledWindow {
                set_hscrollbar_policy: gtk::PolicyType::Never,
                set_vexpand: true,

                #[name = "list_view"]
                gtk::ListView {
                    set_single_click_activate: false,
                }
            }
        }
    }

    fn init_model(init: Self::Init, index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        let attributes = [
            "standard::name",
            "standard::display-name",
            "standard::icon",
            "standard::type",
            "standard::is-symlink",
            "standard::is-hidden",
            "standard::content-type",
            "standard::size",
        ]
        .join(",");

        let directory_list = gtk::DirectoryList::new(Some(attributes.as_str()), Some(&init.dir));

        let show_hidden = init.show_hidden.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            obj.downcast_ref::<gio::FileInfo>()
                .map(|info| show_hidden.get() || !info.is_hidden())
                .unwrap_or(true)
        });
        let filter_model = gtk::FilterListModel::new(Some(directory_list), Some(filter.clone()));
        let sort_model = gtk::SortListModel::new(Some(filter_model), Some(file_sorter()));
        let selection = gtk::SingleSelection::builder()
            .model(&sort_model)
            .autoselect(false)
            .can_unselect(true)
            .build();

        Column {
            selection,
            filter,
            index: index.clone(),
            list_view: None,
            suppress: Rc::new(Cell::new(false)),
            desired: Rc::new(RefCell::new(None)),
            desired_emit: Rc::new(Cell::new(true)),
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
            // Dim hidden files.
            if info.is_hidden() {
                row.add_css_class("hidden");
            } else {
                row.remove_css_class("hidden");
            }
        });

        let widgets = view_output!();
        widgets.list_view.set_factory(Some(&factory));
        widgets.list_view.set_model(Some(&self.selection));
        self.list_view = Some(widgets.list_view.clone());

        // Selecting an entry (mouse or keyboard) drives navigation — unless we
        // set the selection ourselves to follow the terminal.
        {
            let sender = sender.clone();
            let index = self.index.clone();
            let suppress = self.suppress.clone();
            let desired = self.desired.clone();
            let desired_emit = self.desired_emit.clone();
            self.selection
                .connect_selection_changed(move |selection, _, _| {
                    if suppress.get() {
                        return;
                    }
                    let Some(info) = selection.selected_item().and_downcast::<gio::FileInfo>()
                    else {
                        return;
                    };
                    let file = info
                        .attribute_object("standard::file")
                        .and_downcast::<gio::File>()
                        .expect("GtkDirectoryList sets the standard::file attribute");
                    if let Some(path) = file.path() {
                        *desired.borrow_mut() = Some(path);
                    }
                    desired_emit.set(true);
                    let is_dir = info.file_type() == gio::FileType::Directory;
                    let _ = sender.output(ColumnOutput::Selected {
                        index: index.current_index(),
                        file,
                        is_dir,
                    });
                });
        }

        // The list loads asynchronously and updates live (file monitor); on every
        // change, refresh the header and re-apply the desired selection.
        {
            let header = widgets.header.clone();
            let desired = self.desired.clone();
            let desired_emit = self.desired_emit.clone();
            let suppress = self.suppress.clone();
            self.selection
                .connect_items_changed(move |selection, _, _, _| {
                    update_header(selection, &header);
                    apply_desired(selection, &desired, &desired_emit, &suppress);
                });
        }

        update_header(&self.selection, &widgets.header);

        widgets
    }

    fn update(&mut self, msg: Self::Input, _sender: FactorySender<Self>) {
        match msg {
            ColumnInput::MoveSelection(delta) => {
                let n = self.selection.n_items();
                if n == 0 {
                    return;
                }
                let current = self.selection.selected();
                let new = if current == gtk::INVALID_LIST_POSITION {
                    0
                } else {
                    (current as i64 + delta as i64).clamp(0, n as i64 - 1) as u32
                };
                self.selection.set_selected(new);
                if let Some(list_view) = &self.list_view {
                    list_view.scroll_to(new, gtk::ListScrollFlags::empty(), None);
                }
            }
            ColumnInput::SelectFirst => {
                if self.selection.n_items() > 0
                    && self.selection.selected() == gtk::INVALID_LIST_POSITION
                {
                    self.selection.set_selected(0);
                }
            }
            ColumnInput::GrabFocus => {
                if let Some(list_view) = &self.list_view {
                    list_view.grab_focus();
                }
            }
            ColumnInput::RefreshFilter => {
                self.filter.changed(gtk::FilterChange::Different);
            }
            #[cfg(feature = "terminal")]
            ColumnInput::SelectChild(path) => {
                *self.desired.borrow_mut() = Some(path);
                self.desired_emit.set(false);
                apply_desired(
                    &self.selection,
                    &self.desired,
                    &self.desired_emit,
                    &self.suppress,
                );
            }
        }
    }
}

/// Re-select the desired path if the model no longer has it selected. Emits a
/// real selection (so the preview/columns follow) for user selections, or a
/// suppressed one for the terminal-driven highlight.
fn apply_desired(
    selection: &gtk::SingleSelection,
    desired: &Rc<RefCell<Option<PathBuf>>>,
    desired_emit: &Rc<Cell<bool>>,
    suppress: &Rc<Cell<bool>>,
) {
    let Some(want) = desired.borrow().clone() else {
        return;
    };
    if selected_path(selection).as_deref() == Some(want.as_path()) {
        return;
    }
    for i in 0..selection.n_items() {
        let path = selection
            .item(i)
            .and_downcast::<gio::FileInfo>()
            .and_then(|info| info.attribute_object("standard::file").and_downcast::<gio::File>())
            .and_then(|file| file.path());
        if path.as_deref() == Some(want.as_path()) {
            if desired_emit.get() {
                selection.set_selected(i);
            } else {
                suppress.set(true);
                selection.set_selected(i);
                suppress.set(false);
            }
            return;
        }
    }
}

fn selected_path(selection: &gtk::SingleSelection) -> Option<PathBuf> {
    selection
        .selected_item()
        .and_downcast::<gio::FileInfo>()
        .and_then(|info| info.attribute_object("standard::file").and_downcast::<gio::File>())
        .and_then(|file| file.path())
}

/// Summarise a column's directory: folder/file counts and total file size.
fn update_header(selection: &gtk::SingleSelection, header: &gtk::Label) {
    let mut dirs = 0u32;
    let mut files = 0u32;
    let mut size = 0u64;
    for i in 0..selection.n_items() {
        if let Some(info) = selection.item(i).and_downcast::<gio::FileInfo>() {
            if info.file_type() == gio::FileType::Directory {
                dirs += 1;
            } else {
                files += 1;
                size += info.size().max(0) as u64;
            }
        }
    }
    header.set_text(&format!(
        "{dirs} folders · {files} files · {}",
        format_size(size)
    ));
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

fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}
