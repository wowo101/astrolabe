// SPDX-License-Identifier: MPL-2.0
//! Light and dark: Astrolabe follows the desktop's colour-scheme preference, which
//! libadwaita's `StyleManager` reads from the settings portal and tracks live. The
//! stylesheet uses named colours (`@view_bg_color`, `@accent_bg_color`) and
//! `currentColor`, so it adapts by itself. This module serves the few places that
//! paint fixed colours: syntax-highlighting schemes, Pango markup and text tags.

use relm4::adw;
use relm4::gtk::prelude::*;

/// Whether the app is currently drawn dark.
pub fn is_dark() -> bool {
    adw::StyleManager::default().is_dark()
}

/// Call `apply(obj, dark)` now and again whenever the app switches between light and
/// dark, for as long as `obj` lives. The handler holds `obj` weakly and is
/// disconnected when `obj` is finalised, so short-lived objects (one buffer per
/// console command) don't pile handlers onto the process-wide style manager.
pub fn follow<O: ObjectType>(obj: &O, apply: impl Fn(&O, bool) + 'static) {
    let manager = adw::StyleManager::default();
    apply(obj, manager.is_dark());
    let weak = obj.downgrade();
    let id = manager.connect_dark_notify(move |m| {
        if let Some(obj) = weak.upgrade() {
            apply(&obj, m.is_dark());
        }
    });
    // The handle only matters for cancelling the notify early; dropping it keeps it.
    let _ = obj.add_weak_ref_notify_local(move || manager.disconnect(id));
}

/// Fixed text colours, one set per scheme. The light set reaches 4.5:1 or better on
/// the powerline's tinted ground (`#dbdbdc` measured in a light render); the dark set
/// is the original palette (3.7:1 for `muted` on its ground, more for the rest). The
/// separator stays deliberately faint in both.
pub struct Ink {
    /// Secondary text: the powerline clock, Markdown block quotes.
    pub muted: &'static str,
    /// Separators between powerline fragments.
    pub faint: &'static str,
    /// A clean git tree.
    pub clean: &'static str,
    /// A dirty git tree.
    pub dirty: &'static str,
    /// Markdown links.
    pub link: &'static str,
}

const DARK: Ink = Ink {
    muted: "#9aa0a6",
    faint: "#5a5a5a",
    clean: "#a3be8c",
    dirty: "#ebcb8b",
    link: "#5aa2ff",
};

const LIGHT: Ink = Ink {
    muted: "#4f5358",
    faint: "#b0b0b0",
    clean: "#116329",
    dirty: "#7d5400",
    link: "#0b57d0",
};

/// The colours for the given scheme.
pub fn ink(dark: bool) -> &'static Ink {
    if dark {
        &DARK
    } else {
        &LIGHT
    }
}

/// Highlighting scheme ids to try, best first, for the given scheme. Adwaita's pair
/// matches the rest of the UI; the others are fallbacks shipped with GtkSourceView.
#[cfg(feature = "syntax")]
const SCHEMES_DARK: &[&str] = &["Adwaita-dark", "classic-dark", "oblivion", "solarized-dark"];
#[cfg(feature = "syntax")]
const SCHEMES_LIGHT: &[&str] = &["Adwaita", "classic", "tango", "solarized-light"];

/// Give `buffer` the highlighting scheme matching the app's light or dark look, now
/// and on every switch.
#[cfg(feature = "syntax")]
pub fn follow_scheme(buffer: &sourceview5::Buffer) {
    use sourceview5::prelude::*;
    follow(buffer, |buffer, dark| {
        let manager = sourceview5::StyleSchemeManager::default();
        let ids = if dark { SCHEMES_DARK } else { SCHEMES_LIGHT };
        if let Some(scheme) = ids.iter().find_map(|id| manager.scheme(id)) {
            buffer.set_style_scheme(Some(&scheme));
        }
    });
}
