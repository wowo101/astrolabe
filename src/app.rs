//! Root component: the horizontal stack of Miller columns, optionally synced
//! with an embedded terminal.
//!
//! Navigation state is implicit in the column stack: selecting an entry in
//! column N truncates every column to the right of N, then (if a directory)
//! appends a fresh column. The visible columns are therefore always a function
//! of the current path.
//!
//! With the `terminal` feature the active directory is kept in sync with the
//! shell in both directions, and terminal-driven moves mutate only the columns
//! that differ (no full rebuild — see `navigate_to`).

use std::cell::Cell;
#[cfg(feature = "terminal")]
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;

use relm4::adw;
use relm4::factory::FactoryVecDeque;
use relm4::gtk::{self, gio, glib, prelude::*};
use relm4::prelude::*;

use crate::column::{Column, ColumnInit, ColumnInput, ColumnOutput};
use crate::preview::PreviewPane;

pub struct App {
    columns: FactoryVecDeque<Column>,
    preview: PreviewPane,
    /// Index of the column the keyboard currently acts on.
    focused_col: usize,
    /// Shared with every column's hidden-files filter.
    show_hidden: Rc<Cell<bool>>,
    #[cfg(feature = "terminal")]
    root_path: PathBuf,
    /// Deepest directory currently shown — the sync anchor for the terminal.
    #[cfg(feature = "terminal")]
    active_dir: PathBuf,
    /// Mirrors the directory shown in each live column, for incremental sync.
    #[cfg(feature = "terminal")]
    column_dirs: Vec<PathBuf>,
    #[cfg(feature = "terminal")]
    terminal: Box<dyn crate::terminal::TerminalBackend>,
}

/// Keyboard navigation directions (arrows or vim hjkl).
#[derive(Debug)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug)]
pub enum AppMsg {
    /// An entry was selected in the column at `index`.
    ColumnSelected {
        index: usize,
        file: gio::File,
        is_dir: bool,
    },
    /// Keyboard navigation within/between columns.
    Nav(Nav),
    /// Toggle whether hidden files are shown.
    SetShowHidden(bool),
    /// The shell reported a new working directory (terminal → navigator).
    #[cfg(feature = "terminal")]
    TerminalCd(PathBuf),
    /// Force the terminal to the current folder (discard input + cd).
    #[cfg(feature = "terminal")]
    CatchUp,
}

#[cfg(feature = "terminal")]
impl App {
    /// The chain of directories from the navigator root down to `target`
    /// (or just `[target]` if it's outside the root).
    fn chain_for(&self, target: &Path) -> Vec<PathBuf> {
        match target.strip_prefix(&self.root_path) {
            Ok(rel) => {
                let mut acc = self.root_path.clone();
                let mut chain = vec![acc.clone()];
                for component in rel.components() {
                    acc = acc.join(component);
                    chain.push(acc.clone());
                }
                chain
            }
            Err(_) => vec![target.to_path_buf()],
        }
    }

    /// Move the column stack to `target`, mutating only the columns that differ
    /// from what's already shown — shared left columns stay put (no flicker).
    fn navigate_to(&mut self, target: &Path) {
        let chain = self.chain_for(target);
        let common = self
            .column_dirs
            .iter()
            .zip(chain.iter())
            .take_while(|(a, b)| a == b)
            .count();

        {
            let mut guard = self.columns.guard();
            while guard.len() > common {
                guard.pop_back();
            }
            self.column_dirs.truncate(common);
            for dir in &chain[common..] {
                guard.push_back(ColumnInit {
                    dir: gio::File::for_path(dir),
                    show_hidden: self.show_hidden.clone(),
                });
                self.column_dirs.push(dir.clone());
            }
        }

        // Highlight the trail: select each child in its parent column.
        for i in 0..self.column_dirs.len().saturating_sub(1) {
            self.columns
                .send(i, ColumnInput::SelectChild(self.column_dirs[i + 1].clone()));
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

                #[name = "header_bar"]
                adw::HeaderBar {
                    pack_end = &gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 6,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_label: "Show hidden",
                        },
                        gtk::Switch {
                            set_active: true,
                            connect_active_notify[sender] => move |switch| {
                                sender.input(AppMsg::SetShowHidden(switch.is_active()));
                            },
                        },
                    },
                },

                #[name = "columns_scroller"]
                gtk::ScrolledWindow {
                    add_css_class: "columns-pane",
                    set_vexpand: true,
                    set_hexpand: true,
                    set_hscrollbar_policy: gtk::PolicyType::Automatic,
                    set_vscrollbar_policy: gtk::PolicyType::Never,

                    #[name = "stack_box"]
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 0,

                        #[local_ref]
                        columns_box -> gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 0,
                            add_css_class: "columns",
                        },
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
        // The terminal is always Ghostty-dark, so force the whole app dark for a
        // cohesive surface (and to avoid dark-theme text on our dark panes under
        // a light system theme).
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);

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
        let look = crate::ghostty::load();
        #[cfg(feature = "terminal")]
        let terminal = {
            let input = sender.input_sender().clone();
            crate::terminal::backend(&root_path, &look, move |path| {
                let _ = input.send(AppMsg::TerminalCd(path));
            })
        };

        let mut model = App {
            columns,
            preview: PreviewPane::new(),
            focused_col: 0,
            show_hidden: Rc::new(Cell::new(true)),
            #[cfg(feature = "terminal")]
            root_path: root_path.clone(),
            #[cfg(feature = "terminal")]
            active_dir: root_path.clone(),
            #[cfg(feature = "terminal")]
            column_dirs: vec![root_path.clone()],
            #[cfg(feature = "terminal")]
            terminal,
        };

        let columns_box = model.columns.widget();
        let widgets = view_output!();

        // The leftmost column is the starting directory.
        let show_hidden = model.show_hidden.clone();
        model.columns.guard().push_back(ColumnInit {
            dir: gio::File::for_path(&root_path),
            show_hidden,
        });

        // The preview is the rightmost element of the scrolling stack, so it
        // appears just after the selected file's column and scrolls with it
        // (hidden until a file is selected).
        widgets.stack_box.append(&model.preview.widget);

        // When a new column widens the content, scroll right to reveal it.
        widgets
            .columns_scroller
            .hadjustment()
            .connect_notify_local(Some("upper"), |adj, _| adj.set_value(adj.upper()));

        // Resizable vertical split: columns on top, terminal below.
        #[cfg(feature = "terminal")]
        {
            // The explorer + preview panes share the terminal's background.
            relm4::set_global_css(&format!(
                ".columns-pane, .column, .column listview, .preview {{ background-color: {}; color: {}; }}",
                look.background, look.foreground
            ));

            widgets.outer.remove(&widgets.columns_scroller);
            let paned = gtk::Paned::new(gtk::Orientation::Vertical);
            paned.add_css_class("split");
            paned.set_vexpand(true);
            paned.set_wide_handle(false);
            paned.set_resize_start_child(true);
            paned.set_resize_end_child(false);
            paned.set_shrink_end_child(false);
            paned.set_start_child(Some(&widgets.columns_scroller));
            paned.set_end_child(Some(&model.terminal.widget()));

            // A button to force-sync the terminal to the current folder, even
            // when smart-cd is holding back because the user is mid-typing.
            let catch_up = gtk::Button::from_icon_name("go-jump-symbolic");
            catch_up.set_tooltip_text(Some("Sync terminal to this folder"));
            let input = sender.input_sender().clone();
            catch_up.connect_clicked(move |_| {
                let _ = input.send(AppMsg::CatchUp);
            });
            widgets.header_bar.pack_start(&catch_up);
            paned.set_position(440);
            widgets.outer.append(&paned);
        }

        // Keyboard navigation, scoped to the columns area so it never intercepts
        // typing in the terminal pane (which lives outside `main_area`).
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let input = sender.input_sender().clone();
            keys.connect_key_pressed(move |_, keyval, _, _| {
                use gtk::gdk::Key;
                let nav = match keyval {
                    Key::Down | Key::j => Some(Nav::Down),
                    Key::Up | Key::k => Some(Nav::Up),
                    Key::Right | Key::l => Some(Nav::Right),
                    Key::Left | Key::h => Some(Nav::Left),
                    _ => None,
                };
                match nav {
                    Some(direction) => {
                        let _ = input.send(AppMsg::Nav(direction));
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                }
            });
        }
        widgets.columns_scroller.add_controller(keys);

        // Focus the first column so the keyboard works without a click first.
        model.columns.send(0, ColumnInput::GrabFocus);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, _sender: ComponentSender<Self>) {
        match msg {
            AppMsg::ColumnSelected {
                index,
                file,
                is_dir,
            } => {
                self.focused_col = index;
                {
                    let mut guard = self.columns.guard();
                    while guard.len() > index + 1 {
                        guard.pop_back();
                    }
                    if is_dir {
                        guard.push_back(ColumnInit {
                            dir: file.clone(),
                            show_hidden: self.show_hidden.clone(),
                        });
                    }
                }

                // A directory opens a new column; a file shows a preview instead.
                if is_dir {
                    self.preview.hide();
                } else {
                    self.preview.show(&file);
                }

                // Keep our mirror + the terminal in sync with the selection.
                #[cfg(feature = "terminal")]
                {
                    self.column_dirs.truncate(index + 1);
                    if is_dir {
                        if let Some(path) = file.path() {
                            self.column_dirs.push(path);
                        }
                    }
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

            AppMsg::SetShowHidden(show) => {
                self.show_hidden.set(show);
                for i in 0..self.columns.len() {
                    self.columns.send(i, ColumnInput::RefreshFilter);
                }
            }

            AppMsg::Nav(direction) => {
                let n_cols = self.columns.len();
                match direction {
                    Nav::Down => {
                        self.columns
                            .send(self.focused_col, ColumnInput::MoveSelection(1));
                    }
                    Nav::Up => {
                        self.columns
                            .send(self.focused_col, ColumnInput::MoveSelection(-1));
                    }
                    Nav::Right => {
                        if self.focused_col + 1 < n_cols {
                            self.focused_col += 1;
                            self.columns.send(self.focused_col, ColumnInput::SelectFirst);
                            self.columns.send(self.focused_col, ColumnInput::GrabFocus);
                        }
                    }
                    Nav::Left => {
                        if self.focused_col > 0 {
                            self.focused_col -= 1;
                            self.columns.send(self.focused_col, ColumnInput::GrabFocus);
                        }
                    }
                }
            }

            #[cfg(feature = "terminal")]
            AppMsg::CatchUp => {
                self.terminal.catch_up(&self.active_dir);
            }

            #[cfg(feature = "terminal")]
            AppMsg::TerminalCd(path) => {
                // Ignore the echo of a cd we initiated; otherwise follow the shell
                // (incrementally — navigate_to is a no-op when nothing changed).
                if path != self.active_dir {
                    self.active_dir = path.clone();
                    self.navigate_to(&path);
                }
            }
        }
    }
}
