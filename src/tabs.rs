// SPDX-License-Identifier: MPL-2.0
//! Tabs: a window's list of saved locations and the strip that shows them.
//!
//! A tab owns a location – its folder, selected file, back/forward history and
//! column scroll – and nothing else. One set of columns serves every tab: switching
//! saves the live location into the tab being left and rebuilds the columns from
//! the one being entered (DESIGN.md P2: the columns are a function of the location).
//! [`TabList`] holds the order and the active index; [`TabStrip`] draws them as
//! equal-width, square-cornered tabs across the window, Finder-style, hidden while
//! there is only one.

use std::rc::Rc;

use relm4::gtk;
use relm4::gtk::prelude::*;

/// The tabs of one window, in strip order, and which one is active. Never empty:
/// closing the last tab closes the window instead, which the caller handles.
#[derive(Debug)]
pub struct TabList<T> {
    items: Vec<T>,
    active: usize,
}

impl<T> TabList<T> {
    pub fn new(first: T) -> Self {
        TabList { items: vec![first], active: 0 }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.items.get(index)
    }

    pub fn set(&mut self, index: usize, item: T) {
        if let Some(slot) = self.items.get_mut(index) {
            *slot = item;
        }
    }

    /// Append a tab at the end of the strip (where Finder opens new tabs) without
    /// activating it; returns its index.
    pub fn push(&mut self, item: T) -> usize {
        self.items.push(item);
        self.items.len() - 1
    }

    pub fn set_active(&mut self, index: usize) {
        if index < self.items.len() {
            self.active = index;
        }
    }

    /// The index `delta` steps from the active tab, wrapping round the ends.
    pub fn step(&self, delta: i32) -> usize {
        let len = self.items.len() as i64;
        (self.active as i64 + delta as i64).rem_euclid(len) as usize
    }

    /// Remove the tab at `index`. Refused for the last tab (`None`). Closing the
    /// active tab activates its right neighbour, or its left one at the end; the
    /// returned flag says the active tab changed, so its location must be restored.
    pub fn remove(&mut self, index: usize) -> Option<(T, bool)> {
        if self.items.len() <= 1 || index >= self.items.len() {
            return None;
        }
        let item = self.items.remove(index);
        let was_active = index == self.active;
        if index < self.active || self.active >= self.items.len() {
            self.active -= 1;
        }
        Some((item, was_active))
    }

    /// Move the tab at `from` to `to` (both indices in the current order); the
    /// active tab stays active wherever it ends up.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        let len = self.items.len();
        if from >= len || to >= len || from == to {
            return;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.active = moved_index(self.active, from, to);
    }
}

/// Where the tab at `index` sits after the tab at `from` moved to `to`.
fn moved_index(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < index && index <= to {
        index - 1
    } else if to <= index && index < from {
        index + 1
    } else {
        index
    }
}

/// What the strip asks of its window. Indices are positions in the strip when the
/// gesture happened.
#[derive(Debug)]
pub enum TabEvent {
    Select(usize),
    Close(usize),
    New,
    Move { from: usize, to: usize },
}

/// The tab strip: equal-width tabs filling the window's width, shrinking as more
/// open, and a "+" at the right end. Click a tab to switch, middle-click or its ×
/// to close, drag it along the strip to reorder. Past the point where the tabs
/// can't shrink further, the strip scrolls sideways instead of widening the window.
pub struct TabStrip {
    pub widget: gtk::Box,
    strip: gtk::Box,
    emit: Rc<dyn Fn(TabEvent)>,
}

impl TabStrip {
    pub fn new(emit: impl Fn(TabEvent) + 'static) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.add_css_class("tab-strip");
        // The background tabs' shade needs a deeper step in dark mode (styles.css).
        crate::theme::follow(&widget, |w, dark| {
            if dark {
                w.add_css_class("dark");
            } else {
                w.remove_css_class("dark");
            }
        });
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        strip.set_homogeneous(true);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        scroller.set_propagate_natural_width(false);
        scroller.set_propagate_natural_height(true);
        scroller.set_hexpand(true);
        scroller.set_child(Some(&strip));
        widget.append(&scroller);
        let emit: Rc<dyn Fn(TabEvent)> = Rc::new(emit);
        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.add_css_class("flat");
        add.add_css_class("tab-new");
        add.set_focus_on_click(false);
        add.set_tooltip_text(Some("New Tab (Ctrl+T)"));
        {
            let emit = emit.clone();
            add.connect_clicked(move |_| emit(TabEvent::New));
        }
        widget.append(&add);
        widget.set_visible(false);
        TabStrip { widget, strip, emit }
    }

    fn tabs(&self) -> impl Iterator<Item = gtk::Widget> {
        children(&self.strip)
    }

    fn tab(&self, index: usize) -> Option<gtk::Widget> {
        self.tabs().nth(index)
    }

    /// Append a tab titled `title` (its tooltip: `path`).
    pub fn push(&self, title: &str, path: &str) {
        let tab = self.build_tab();
        self.strip.append(&tab);
        set_title(tab.upcast_ref(), title, path);
        self.sync_visibility();
    }

    pub fn remove(&self, index: usize) {
        if let Some(tab) = self.tab(index) {
            self.strip.remove(&tab);
        }
        self.sync_visibility();
    }

    /// Move the tab at `from` to `to`, as `TabList::move_tab` does.
    pub fn move_tab(&self, from: usize, to: usize) {
        let Some(tab) = self.tab(from) else { return };
        self.strip.remove(&tab);
        match to.checked_sub(1).and_then(|i| self.tab(i)) {
            Some(before) => self.strip.insert_child_after(&tab, Some(&before)),
            None => self.strip.prepend(&tab),
        }
    }

    pub fn set_active(&self, index: usize) {
        for (i, tab) in self.tabs().enumerate() {
            if i == index {
                tab.add_css_class("active");
            } else {
                tab.remove_css_class("active");
            }
        }
    }

    pub fn set_title(&self, index: usize, title: &str, path: &str) {
        if let Some(tab) = self.tab(index) {
            set_title(&tab, title, path);
        }
    }

    /// One tab shows no strip, as in Finder.
    fn sync_visibility(&self) {
        self.widget.set_visible(self.tabs().nth(1).is_some());
    }

    /// A tab: its title centred (ellipsised as the tab narrows), a × at the left
    /// while the pointer is over the tab, and the gestures. Each handler looks up
    /// the tab's position when it fires, since tabs move.
    fn build_tab(&self) -> gtk::Overlay {
        let tab = gtk::Overlay::new();
        tab.add_css_class("tab");
        tab.set_hexpand(true);
        let label = gtk::Label::new(None);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_single_line_mode(true);
        label.set_width_chars(1);
        label.set_hexpand(true);
        tab.set_child(Some(&label));
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.add_css_class("tab-close");
        close.set_focus_on_click(false);
        close.set_tooltip_text(Some("Close Tab (Ctrl+W)"));
        close.set_halign(gtk::Align::Start);
        close.set_valign(gtk::Align::Center);
        // Hidden, not just transparent, while the pointer is elsewhere, so a tap
        // on the tab's left edge can't close it unseen.
        close.set_visible(false);
        tab.add_overlay(&close);
        let hover = gtk::EventControllerMotion::new();
        {
            let close = close.clone();
            hover.connect_enter(move |_, _, _| close.set_visible(true));
        }
        {
            let close = close.clone();
            hover.connect_leave(move |_| close.set_visible(false));
        }
        tab.add_controller(hover);

        let strip = self.strip.clone();
        let index_of = move |w: &gtk::Widget| children(&strip).position(|c| &c == w);
        {
            let (emit, index_of) = (self.emit.clone(), index_of.clone());
            let tab = tab.clone().upcast::<gtk::Widget>();
            close.connect_clicked(move |_| {
                if let Some(i) = index_of(&tab) {
                    emit(TabEvent::Close(i));
                }
            });
        }
        // Press selects (as Finder does); a middle-click closes on release.
        let click = gtk::GestureClick::new();
        click.set_button(0);
        {
            let (emit, index_of) = (self.emit.clone(), index_of.clone());
            let close = close.clone();
            click.connect_pressed(move |gesture, _, x, y| {
                let Some(tab) = gesture.widget() else { return };
                let on_close = tab
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|w| w == close || w.is_ancestor(&close));
                if gesture.current_button() == gtk::gdk::BUTTON_PRIMARY && !on_close {
                    if let Some(i) = index_of(&tab) {
                        emit(TabEvent::Select(i));
                    }
                }
            });
        }
        {
            let (emit, index_of) = (self.emit.clone(), index_of.clone());
            click.connect_released(move |gesture, _, _, _| {
                let Some(tab) = gesture.widget() else { return };
                if gesture.current_button() == gtk::gdk::BUTTON_MIDDLE {
                    if let Some(i) = index_of(&tab) {
                        emit(TabEvent::Close(i));
                    }
                }
            });
        }
        tab.add_controller(click);

        // Drag along the strip to reorder: the drop lands the tab where the tab
        // under the pointer is. The drag carries the tab widget itself, a type no
        // other target (text fields, other apps) accepts; a tab from another
        // window's strip isn't among this strip's children and is refused.
        let drag = gtk::DragSource::new();
        drag.set_actions(gtk::gdk::DragAction::MOVE);
        drag.connect_prepare(|source, _, _| {
            let tab = source.widget()?;
            Some(gtk::gdk::ContentProvider::for_value(&tab.to_value()))
        });
        drag.connect_drag_begin(|source, _| {
            let Some(tab) = source.widget() else { return };
            let icon = gtk::WidgetPaintable::new(Some(&tab));
            source.set_icon(Some(&icon), tab.width() / 2, tab.height() / 2);
        });
        tab.add_controller(drag);

        let drop = gtk::DropTarget::new(gtk::Widget::static_type(), gtk::gdk::DragAction::MOVE);
        {
            let (emit, index_of) = (self.emit.clone(), index_of.clone());
            drop.connect_drop(move |target, value, _, _| {
                let Ok(source) = value.get::<gtk::Widget>() else { return false };
                let (Some(from), Some(to)) = (index_of(&source), target.widget().and_then(|w| index_of(&w)))
                else {
                    return false;
                };
                if from != to {
                    emit(TabEvent::Move { from, to });
                }
                true
            });
        }
        tab.add_controller(drop);
        tab
    }
}

/// A tab's title and its tooltip.
fn set_title(tab: &gtk::Widget, title: &str, path: &str) {
    tab.set_tooltip_text(Some(path));
    if let Some(label) = tab.first_child().and_downcast::<gtk::Label>() {
        label.set_label(title);
    }
}

/// `strip`'s children, in order.
fn children(strip: &gtk::Box) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(strip.first_child(), |w| w.next_sibling())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize, active: usize) -> TabList<usize> {
        let mut l = TabList::new(0);
        for i in 1..n {
            l.push(i);
        }
        l.set_active(active);
        l
    }

    #[test]
    fn push_appends_without_activating() {
        let mut l = list(2, 0);
        assert_eq!(l.push(9), 2);
        assert_eq!(l.active(), 0);
        assert_eq!(l.get(2), Some(&9));
    }

    #[test]
    fn the_last_tab_cannot_be_removed() {
        let mut l = list(1, 0);
        assert!(l.remove(0).is_none());
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn closing_the_active_tab_activates_its_right_neighbour() {
        let mut l = list(3, 1);
        assert_eq!(l.remove(1), Some((1, true)));
        assert_eq!(l.active(), 1);
        assert_eq!(l.get(1), Some(&2));
    }

    #[test]
    fn closing_the_active_last_tab_activates_its_left_neighbour() {
        let mut l = list(3, 2);
        assert_eq!(l.remove(2), Some((2, true)));
        assert_eq!(l.active(), 1);
        assert_eq!(l.get(1), Some(&1));
    }

    #[test]
    fn closing_another_tab_keeps_the_active_one() {
        let mut l = list(3, 2);
        assert_eq!(l.remove(0), Some((0, false)));
        assert_eq!(l.get(l.active()), Some(&2));
        let mut l = list(3, 0);
        assert_eq!(l.remove(2), Some((2, false)));
        assert_eq!(l.get(l.active()), Some(&0));
    }

    #[test]
    fn step_wraps_round_both_ends() {
        let l = list(3, 2);
        assert_eq!(l.step(1), 0);
        assert_eq!(l.step(-1), 1);
        let l = list(3, 0);
        assert_eq!(l.step(-1), 2);
    }

    #[test]
    fn moving_keeps_the_active_tab_active() {
        for (from, to) in [(0, 2), (2, 0), (1, 2), (2, 1), (0, 1), (1, 0)] {
            for active in 0..3 {
                let mut l = list(3, active);
                l.move_tab(from, to);
                assert_eq!(l.get(l.active()), Some(&active), "move {from}->{to}, active {active}");
            }
        }
        let mut l = list(4, 0);
        l.move_tab(0, 3);
        assert_eq!(l.items, vec![1, 2, 3, 0]);
        l.move_tab(3, 1);
        assert_eq!(l.items, vec![1, 0, 2, 3]);
    }
}
