// SPDX-License-Identifier: MPL-2.0
//! The preview column's video page: a still frame of the video with a play button
//! over it. The still comes from the sandboxed thumbnailers (see
//! `thumbnails::still`), so selecting a video decodes nothing in this process. The
//! button swaps in GTK's player, muted, with its own controls; only then does
//! GStreamer (built into GTK) decode the file here. Leaving the page, or any new
//! preview, stops the player and closes the file.

use std::cell::RefCell;
use std::rc::Rc;

use relm4::gtk::{self, gdk, gio, prelude::*};

#[derive(Clone)]
pub struct VideoPage(Rc<Inner>);

struct Inner {
    root: gtk::Overlay,
    /// "still" (the frame), "icon" (no frame could be made), "player".
    stack: gtk::Stack,
    still: gtk::Picture,
    icon: gtk::Image,
    player: gtk::Video,
    play: gtk::Button,
    /// What the play button plays.
    file: RefCell<Option<gio::File>>,
}

impl VideoPage {
    pub fn new() -> Self {
        let still = gtk::Picture::new();
        still.set_can_shrink(true);
        still.set_content_fit(gtk::ContentFit::Contain);

        let icon = gtk::Image::new();
        icon.set_pixel_size(96);
        icon.set_halign(gtk::Align::Center);
        icon.set_valign(gtk::Align::Center);
        icon.add_css_class("dim-label");

        let player = gtk::Video::new();
        // Clicking its controls must not take focus from the columns, where the
        // arrow keys and the rest of the keyboard work.
        player.set_can_focus(false);

        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.add_named(&still, Some("still"));
        stack.add_named(&icon, Some("icon"));
        stack.add_named(&player, Some("player"));

        let play = gtk::Button::from_icon_name("media-playback-start-symbolic");
        play.set_tooltip_text(Some("Play (muted)"));
        play.add_css_class("osd");
        play.add_css_class("circular");
        play.add_css_class("video-play");
        play.set_halign(gtk::Align::Center);
        play.set_valign(gtk::Align::Center);
        play.set_can_focus(false);

        let root = gtk::Overlay::new();
        root.set_child(Some(&stack));
        root.add_overlay(&play);

        let page = VideoPage(Rc::new(Inner {
            root,
            stack,
            still,
            icon,
            player,
            play,
            file: RefCell::new(None),
        }));
        let weak = Rc::downgrade(&page.0);
        page.0.play.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                VideoPage(inner).play();
            }
        });
        page
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.0.root
    }

    /// Show `file`, ready to play: its `still`, or its `icon` when there is none.
    pub fn show(&self, file: &gio::File, still: Option<&gdk::Texture>, icon: Option<&gio::Icon>) {
        self.stop();
        *self.0.file.borrow_mut() = Some(file.clone());
        self.0.play.set_visible(true);
        match still {
            Some(texture) => {
                self.0.still.set_paintable(Some(texture));
                self.0.stack.set_visible_child_name("still");
            }
            None => {
                self.0.still.set_paintable(None::<&gdk::Paintable>);
                match icon {
                    Some(icon) => self.0.icon.set_from_gicon(icon),
                    None => self.0.icon.set_icon_name(Some("video-x-generic")),
                }
                self.0.stack.set_visible_child_name("icon");
            }
        }
    }

    /// Swap the still for the player and start it, muted.
    fn play(&self) {
        let Some(file) = self.0.file.borrow().clone() else {
            return;
        };
        let media = gtk::MediaFile::for_file(&file);
        media.set_muted(true);
        self.0.player.set_media_stream(Some(&media));
        media.play();
        self.0.play.set_visible(false);
        self.0.stack.set_visible_child_name("player");
    }

    /// Stop the player, if it runs, and close its file. The play button hides until
    /// the next [`VideoPage::show`], so it can't play this file under another
    /// file's details while a new preview loads.
    pub fn stop(&self) {
        if let Some(stream) = self.0.player.media_stream() {
            stream.pause();
            if let Ok(file) = stream.downcast::<gtk::MediaFile>() {
                file.clear();
            }
            self.0.player.set_media_stream(None::<&gtk::MediaStream>);
        }
        self.0.play.set_visible(false);
        *self.0.file.borrow_mut() = None;
        if self.0.stack.visible_child_name().as_deref() == Some("player") {
            let showing = if self.0.still.paintable().is_some() {
                "still"
            } else {
                "icon"
            };
            self.0.stack.set_visible_child_name(showing);
        }
    }

    /// Stop the player whenever `stack` shows another page.
    pub fn stop_when_left(&self, stack: &gtk::Stack) {
        let weak = Rc::downgrade(&self.0);
        stack.connect_visible_child_notify(move |stack| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            if stack.visible_child().as_ref() != Some(inner.root.upcast_ref()) {
                VideoPage(inner).stop();
            }
        });
    }
}
