// SPDX-License-Identifier: MPL-2.0
//! The preview column's page for videos and audio: a still with a play button over
//! it – a video's frame, or an audio file's embedded cover. The still comes from the
//! sandboxed thumbnailers (see `thumbnails::still`), so selecting either decodes
//! nothing in this process; without one, the file's icon shows. The button starts
//! GTK's player (GStreamer, built into GTK), which only then decodes the file here:
//! a video swaps in a video view, muted, with its own controls; audio plays with
//! sound, under a control bar over the still. Leaving the page, or any new preview,
//! stops the player and closes the file.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use relm4::gtk::{self, gdk, gio, prelude::*};

/// What a [`MediaPage`] plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Plays in a video view, starting muted.
    Video,
    /// Plays with sound, the still staying in view.
    Audio,
}

impl Kind {
    /// The kind a content type plays as, if any. Playlists don't play: they list
    /// other files, possibly on the network.
    pub fn of(content_type: &str) -> Option<Self> {
        if is_playlist(content_type) {
            None
        } else if content_type.starts_with("video/") {
            Some(Kind::Video)
        } else if content_type.starts_with("audio/") {
            Some(Kind::Audio)
        } else {
            None
        }
    }
}

/// Whether `content_type` is a playlist: the text ones (`.m3u`, `.m3u8`, XSPF – text
/// subtypes, which the preview shows as text) and the others named under `audio/`.
fn is_playlist(content_type: &str) -> bool {
    gio::content_type_is_a(content_type, "text/plain")
        || matches!(
            content_type,
            "audio/x-scpls" | "audio/x-ms-asx" | "application/vnd.ms-wpl"
        )
}

#[derive(Clone)]
pub struct MediaPage(Rc<Inner>);

struct Inner {
    root: gtk::Overlay,
    /// "still" (a frame or cover), "icon" (none could be made), "player" (video).
    stack: gtk::Stack,
    still: gtk::Picture,
    icon: gtk::Image,
    player: gtk::Video,
    /// Audio's controls, over the foot of the still while it plays.
    controls: gtk::MediaControls,
    /// Replaces audio's controls when the file can't be played (GTK's video view
    /// shows its own error).
    error: gtk::Label,
    play: gtk::Button,
    /// What the play button plays, and as what.
    file: RefCell<Option<gio::File>>,
    kind: Cell<Kind>,
    /// The playing stream, until stopped.
    stream: RefCell<Option<gtk::MediaFile>>,
}

impl MediaPage {
    pub fn new() -> Self {
        let still = gtk::Picture::new();
        still.set_can_shrink(true);
        still.set_content_fit(gtk::ContentFit::Contain);

        let icon = gtk::Image::new();
        icon.set_pixel_size(96);
        icon.set_halign(gtk::Align::Center);
        icon.set_valign(gtk::Align::Center);
        icon.add_css_class("dim-label");

        // Clicking the players' controls must not take focus from the columns, where
        // the arrow keys and the rest of the keyboard work.
        let player = gtk::Video::new();
        player.set_can_focus(false);

        let controls = gtk::MediaControls::new(None::<&gtk::MediaStream>);
        controls.add_css_class("osd");
        controls.add_css_class("media-bar");
        controls.set_valign(gtk::Align::End);
        controls.set_can_focus(false);
        controls.set_visible(false);

        let error = gtk::Label::new(Some("Can't play this file"));
        error.add_css_class("osd");
        error.add_css_class("media-bar");
        error.set_valign(gtk::Align::End);
        error.set_visible(false);

        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.add_named(&still, Some("still"));
        stack.add_named(&icon, Some("icon"));
        stack.add_named(&player, Some("player"));

        let play = gtk::Button::from_icon_name("media-playback-start-symbolic");
        play.add_css_class("osd");
        play.add_css_class("circular");
        play.add_css_class("media-play");
        play.set_halign(gtk::Align::Center);
        play.set_valign(gtk::Align::Center);
        play.set_can_focus(false);

        let root = gtk::Overlay::new();
        root.set_child(Some(&stack));
        root.add_overlay(&controls);
        root.add_overlay(&error);
        root.add_overlay(&play);

        let page = MediaPage(Rc::new(Inner {
            root,
            stack,
            still,
            icon,
            player,
            controls,
            error,
            play,
            file: RefCell::new(None),
            kind: Cell::new(Kind::Video),
            stream: RefCell::new(None),
        }));
        let weak = Rc::downgrade(&page.0);
        page.0.play.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                MediaPage(inner).play();
            }
        });
        page
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.0.root
    }

    /// Show `file`, ready to play as `kind`: its `still`, or its `icon` when there is
    /// none.
    pub fn show(
        &self,
        file: &gio::File,
        kind: Kind,
        still: Option<&gdk::Texture>,
        icon: Option<&gio::Icon>,
    ) {
        self.stop();
        *self.0.file.borrow_mut() = Some(file.clone());
        self.0.kind.set(kind);
        self.0.play.set_tooltip_text(Some(match kind {
            Kind::Video => "Play (muted)",
            Kind::Audio => "Play",
        }));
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
                    None => self.0.icon.set_icon_name(Some(match kind {
                        Kind::Video => "video-x-generic",
                        Kind::Audio => "audio-x-generic",
                    })),
                }
                self.0.stack.set_visible_child_name("icon");
            }
        }
    }

    /// Start the player: a video in the video view, muted; audio with sound, under
    /// the control bar.
    fn play(&self) {
        let Some(file) = self.0.file.borrow().clone() else {
            return;
        };
        let media = gtk::MediaFile::for_file(&file);
        match self.0.kind.get() {
            Kind::Video => {
                media.set_muted(true);
                self.0.player.set_media_stream(Some(&media));
                self.0.stack.set_visible_child_name("player");
            }
            Kind::Audio => {
                self.0.controls.set_media_stream(Some(&media));
                self.0.controls.set_visible(true);
                let weak = Rc::downgrade(&self.0);
                media.connect_notify_local(Some("error"), move |media, _| {
                    let (Some(inner), Some(error)) = (weak.upgrade(), media.error()) else {
                        return;
                    };
                    inner.controls.set_visible(false);
                    inner.error.set_tooltip_text(Some(error.message()));
                    inner.error.set_visible(true);
                });
            }
        }
        media.play();
        *self.0.stream.borrow_mut() = Some(media);
        self.0.play.set_visible(false);
    }

    /// Stop the player, if it runs, and close its file. The play button hides until
    /// the next [`MediaPage::show`], so it can't play this file under another file's
    /// details while a new preview loads.
    pub fn stop(&self) {
        if let Some(media) = self.0.stream.take() {
            media.pause();
            media.clear();
            self.0.player.set_media_stream(None::<&gtk::MediaStream>);
            self.0.controls.set_media_stream(None::<&gtk::MediaStream>);
        }
        self.0.controls.set_visible(false);
        self.0.error.set_visible(false);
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
                MediaPage(inner).stop();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::Kind;

    #[test]
    fn media_types_play_and_playlists_dont() {
        assert_eq!(Kind::of("video/mp4"), Some(Kind::Video));
        assert_eq!(Kind::of("audio/flac"), Some(Kind::Audio));
        assert_eq!(Kind::of("audio/mpeg"), Some(Kind::Audio));
        assert_eq!(Kind::of("audio/x-mpegurl"), None, ".m3u");
        assert_eq!(Kind::of("video/vnd.mpegurl"), None);
        assert_eq!(Kind::of("audio/x-scpls"), None, ".pls");
        assert_eq!(Kind::of("image/png"), None);
    }
}
