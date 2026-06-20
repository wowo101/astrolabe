//! Root component: the horizontal stack of Miller columns, optionally synced
//! with an embedded terminal.
//!
//! Navigation state is implicit in the column stack: selecting an entry in
//! column N truncates every column to the right of N, then (if a directory)
//! appends a fresh column. The visible columns are therefore always a function
//! of the current path.
//!
//! With the `terminal` feature, the active directory is kept in sync with the
//! shell in both directions (see `terminal.rs`).

use std::path::PathBuf;
#[cfg(feature = "terminal")]
use std::path::Path;

use relm4::adw;
use relm4::factory::FactoryVecDeque;
use relm4::gtk::{self, gio, prelude::*};
use relm4::prelude::*;

use crate::column::{Column, ColumnOutput};

pub struct App {
    columns: FactoryVecDeque<Column>,
    #[cfg(feature = "terminal")]
    root_path: PathBuf,
    /// Deepest directory currently shown — the sync anchor for the terminal.
    #[cfg(feature = "terminal")]
    active_dir: PathBuf,
    #[cfg(feature = "terminal")]
    terminal: crate::terminal::TerminalPane,
}

#[derive(Debug)]
pub enum AppMsg {
    /// An entry was selected in the column at `index`.
    ColumnSelected {
        index: usize,
        file: gio::File,
        is_dir: bool,
    },
    /// The shell reported a new working directory (terminal → navigator).
    #[cfg(feature = "terminal")]
    TerminalCd(PathBuf),
}

#[cfg(feature = "terminal")]
impl App {
    /// Rebuild the column stack so the rightmost column is `target`.
    fn navigate_to(&mut self, target: &Path) {
        let chain: Vec<PathBuf> = match target.strip_prefix(&self.root_path) {
            Ok(rel) => {
                let mut acc = self.root_path.clone();
                let mut chain = vec![acc.clone()];
                for component in rel.components() {
                    acc = acc.join(component);
                    chain.push(acc.clone());
                }
                chain
            }
            // cd'd outside our root: show the target as a fresh single column.
            Err(_) => vec![target.to_path_buf()],
        };

        let mut guard = self.columns.guard();
        guard.clear();
        for dir in chain {
            guard.push_back(gio::File::for_path(&dir));
        }
    }
}

#[relm4::component(pub)]
impl SimpleComponent for App {
    type Init = PathBuf;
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

        #[cfg(feature = "terminal")]
        let terminal = {
            let input = sender.input_sender().clone();
            crate::terminal::TerminalPane::new(move |path| {
                let _ = input.send(AppMsg::TerminalCd(path));
            })
        };

        let mut model = App {
            columns,
            #[cfg(feature = "terminal")]
            root_path: root_path.clone(),
            #[cfg(feature = "terminal")]
            active_dir: root_path.clone(),
            #[cfg(feature = "terminal")]
            terminal,
        };

        let columns_box = model.columns.widget();
        let widgets = view_output!();

        // The leftmost column is the starting directory.
        model
            .columns
            .guard()
            .push_back(gio::File::for_path(&root_path));

        // When a new column widens the content, scroll right to reveal it.
        widgets
            .columns_scroller
            .hadjustment()
            .connect_notify_local(Some("upper"), |adj, _| adj.set_value(adj.upper()));

        #[cfg(feature = "terminal")]
        widgets.outer.append(&model.terminal.widget);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, _sender: ComponentSender<Self>) {
        match msg {
            AppMsg::ColumnSelected {
                index,
                file,
                is_dir,
            } => {
                {
                    let mut guard = self.columns.guard();
                    while guard.len() > index + 1 {
                        guard.pop_back();
                    }
                    if is_dir {
                        guard.push_back(file.clone());
                    }
                }

                // Sync the terminal to the directory we're now looking at.
                #[cfg(feature = "terminal")]
                {
                    let new_dir = if is_dir {
                        file.path()
                    } else {
                        file.parent().and_then(|parent| parent.path())
                    };
                    if let Some(dir) = new_dir {
                        self.active_dir = dir.clone();
                        self.terminal.set_directory(&dir);
                    }
                }
            }

            #[cfg(feature = "terminal")]
            AppMsg::TerminalCd(path) => {
                // Ignore the echo of a cd we initiated; otherwise follow the shell.
                if path != self.active_dir {
                    self.active_dir = path.clone();
                    self.navigate_to(&path);
                }
            }
        }
    }
}
