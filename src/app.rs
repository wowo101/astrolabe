//! Root component: the horizontal stack of Miller columns.
//!
//! Navigation state is implicit in the column stack: selecting an entry in
//! column N truncates every column to the right of N, then (if a directory)
//! appends a fresh column. The visible columns are therefore always a function
//! of the current path.

use relm4::adw;
use relm4::factory::FactoryVecDeque;
use relm4::gtk::{self, gio, prelude::*};
use relm4::prelude::*;

use crate::column::{Column, ColumnOutput};

pub struct App {
    columns: FactoryVecDeque<Column>,
}

#[derive(Debug)]
pub enum AppMsg {
    /// An entry was selected in the column at `index`.
    ColumnSelected {
        index: usize,
        file: gio::File,
        is_dir: bool,
    },
}

#[relm4::component(pub)]
impl SimpleComponent for App {
    type Init = std::path::PathBuf;
    type Input = AppMsg;
    type Output = ();

    view! {
        adw::ApplicationWindow {
            set_title: Some("space-explorer"),
            set_default_width: 1100,
            set_default_height: 700,

            #[name = "outer"]
            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,

                adw::HeaderBar {},

                #[name = "columns_scroller"]
                gtk::ScrolledWindow {
                    set_vexpand: true,
                    set_hexpand: true,
                    set_hscrollbar_policy: gtk::PolicyType::Automatic,
                    set_vscrollbar_policy: gtk::PolicyType::Never,

                    #[local_ref]
                    columns_box -> gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 0,
                        add_css_class: "columns",
                    },
                },
            }
        }
    }

    fn init(
        root_path: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let columns = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |output| match output {
                ColumnOutput::Selected {
                    index,
                    file,
                    is_dir,
                } => AppMsg::ColumnSelected {
                    index,
                    file,
                    is_dir,
                },
            });

        let mut model = App { columns };
        let columns_box = model.columns.widget();
        let widgets = view_output!();

        // The leftmost column is the starting directory.
        model
            .columns
            .guard()
            .push_back(gio::File::for_path(&root_path));

        // When a new column widens the content, scroll right to reveal it —
        // Finder's behavior, and the fix for the deep-nesting failure mode.
        widgets
            .columns_scroller
            .hadjustment()
            .connect_notify_local(Some("upper"), |adj, _| adj.set_value(adj.upper()));

        #[cfg(feature = "terminal")]
        widgets.outer.append(&crate::terminal::build_terminal());

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, _sender: ComponentSender<Self>) {
        match msg {
            AppMsg::ColumnSelected {
                index,
                file,
                is_dir,
            } => {
                let mut guard = self.columns.guard();
                // Drop any columns to the right of the one that changed.
                while guard.len() > index + 1 {
                    guard.pop_back();
                }
                // Drill into directories; files just show as the rightmost selection.
                if is_dir {
                    guard.push_back(file);
                }
            }
        }
    }
}
