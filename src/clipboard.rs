//! File interchange with other apps (the `console` feature): the system clipboard
//! formats Copy/Cut publish and Paste reads.
//!
//! Copy/Cut publish the held set as a union of `x-special/gnome-copied-files`
//! (`copy`/`cut`, then one URI per line – what Nautilus and other GNOME apps read
//! to tell a cut from a copy), `application/x-kde-cutselection` on a cut (Dolphin's
//! cut marker), plain text (one path per line), and a `gdk::FileList`, which GTK
//! serialises to `text/uri-list` (plus the portal file-transfer formats while the
//! document portal is reachable). Paste reads another app's set back the same
//! way. Only local `file://` URIs are accepted: actions are shell commands on
//! paths, so a remote or virtual location (sftp://, trash://, an http link) is
//! refused with a message instead.

use std::path::{Path, PathBuf};

use relm4::gtk::{gdk, gio, glib, prelude::*};

use crate::actions::ClipMode;

/// Nautilus' clipboard format: `copy` or `cut`, then one URI per line.
pub(crate) const GNOME_COPIED_FILES: &str = "x-special/gnome-copied-files";
/// KDE's cut marker: `1` alongside a `text/uri-list` means the set was cut.
const KDE_CUT_SELECTION: &str = "application/x-kde-cutselection";
/// The formats a `gdk::FileList` can be read from (GTK's deserialisers).
const FILE_LIST_FORMATS: [&str; 3] = [
    "text/uri-list",
    "application/vnd.portal.filetransfer",
    "application/vnd.portal.files",
];

/// The `file://` URI of an absolute path (percent-encoded), or `None` for a
/// relative one.
pub(crate) fn path_uri(path: &Path) -> Option<String> {
    glib::filename_to_uri(path, None).ok().map(String::from)
}

/// The `x-special/gnome-copied-files` payload: the verb line, then one URI per
/// line, without a trailing newline.
pub(crate) fn gnome_copied_files(mode: ClipMode, uris: &[String]) -> String {
    let verb = match mode {
        ClipMode::Copy => "copy",
        ClipMode::Move => "cut",
    };
    std::iter::once(verb)
        .chain(uris.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse an `x-special/gnome-copied-files` payload into its mode and URIs. Line
/// endings may be `\n` or `\r\n`, and blank lines are skipped; `None` when the
/// first line is neither `copy` nor `cut`.
pub(crate) fn parse_gnome_copied_files(text: &str) -> Option<(ClipMode, Vec<String>)> {
    let mut lines = text.lines().map(str::trim);
    let mode = match lines.next()? {
        "copy" => ClipMode::Copy,
        "cut" => ClipMode::Move,
        _ => return None,
    };
    let uris = lines.filter(|l| !l.is_empty()).map(String::from).collect();
    Some((mode, uris))
}

/// The `text/plain` payload: one path per line.
pub(crate) fn plain_text(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether a clipboard advertising `mime_types` holds files Paste can read.
/// Plain text never counts, so copied text can't be pasted as file paths.
pub(crate) fn offers_files<S: AsRef<str>>(mime_types: &[S]) -> bool {
    mime_types.iter().any(|m| {
        let m = m.as_ref();
        m == GNOME_COPIED_FILES || FILE_LIST_FORMATS.contains(&m)
    })
}

/// The local paths `uris` name, or why they can't be used: every URI must be a
/// `file://` URI on this machine (no host, or `localhost`). One remote or virtual
/// URI refuses the whole set, so a paste or drop never half-happens.
pub(crate) fn local_paths(uris: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::with_capacity(uris.len());
    for uri in uris {
        match glib::filename_from_uri(uri) {
            Ok((path, host)) if host.as_deref().is_none_or(|h| h == "localhost") => {
                paths.push(path)
            }
            _ => {
                return Err(format!(
                    "{uri}: not a local file; only local files can be pasted or dropped for now"
                ))
            }
        }
    }
    Ok(paths)
}

/// The URIs of a dragged or pasted file list.
pub(crate) fn file_list_uris(list: &gdk::FileList) -> Vec<String> {
    list.files().iter().map(|f| f.uri().to_string()).collect()
}

/// A drag payload: the files as a `gdk::FileList` (GTK offers it as
/// `text/uri-list`, plain-text paths and, with the document portal, the portal
/// file-transfer formats).
pub(crate) fn drag_content(paths: &[PathBuf]) -> gdk::ContentProvider {
    let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
    gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value())
}

/// The clipboard content for a held set, in every format file managers read.
pub(crate) fn clipboard_content(paths: &[PathBuf], mode: ClipMode) -> gdk::ContentProvider {
    let uris: Vec<String> = paths.iter().filter_map(|p| path_uri(p)).collect();
    let bytes = |s: String| glib::Bytes::from_owned(s.into_bytes());
    let mut parts = vec![gdk::ContentProvider::for_bytes(
        GNOME_COPIED_FILES,
        &bytes(gnome_copied_files(mode, &uris)),
    )];
    if mode == ClipMode::Move {
        parts.push(gdk::ContentProvider::for_bytes(
            KDE_CUT_SELECTION,
            &bytes("1".into()),
        ));
    }
    parts.push(gdk::ContentProvider::for_value(&plain_text(paths).to_value()));
    parts.push(drag_content(paths));
    gdk::ContentProvider::new_union(&parts)
}

/// Read one mime type from the clipboard in full.
async fn read_bytes(clipboard: &gdk::Clipboard, mime: &str) -> Result<glib::Bytes, glib::Error> {
    let (stream, _) = clipboard.read_future(&[mime], glib::Priority::DEFAULT).await?;
    let out = gio::MemoryOutputStream::new_resizable();
    out.splice_future(
        &stream,
        gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET,
        glib::Priority::DEFAULT,
    )
    .await?;
    Ok(out.steal_as_bytes())
}

/// Read the files on the clipboard and whether they were cut or copied:
/// `x-special/gnome-copied-files` carries the mode itself; otherwise the file list
/// (`text/uri-list` or a portal format) is a copy, unless KDE's cut marker says
/// it was cut.
pub(crate) async fn read_files(clipboard: &gdk::Clipboard) -> Result<(ClipMode, Vec<String>), String> {
    let formats = clipboard.formats();
    if formats.contain_mime_type(GNOME_COPIED_FILES) {
        if let Ok(bytes) = read_bytes(clipboard, GNOME_COPIED_FILES).await {
            if let Some(parsed) = std::str::from_utf8(&bytes).ok().and_then(parse_gnome_copied_files) {
                return Ok(parsed);
            }
        }
    }
    let value = clipboard
        .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
        .await
        .map_err(|e| format!("couldn't read the clipboard: {e}"))?;
    let list = value
        .get::<gdk::FileList>()
        .map_err(|_| "the clipboard holds no files".to_string())?;
    let cut = formats.contain_mime_type(KDE_CUT_SELECTION)
        && read_bytes(clipboard, KDE_CUT_SELECTION)
            .await
            .is_ok_and(|b| b.as_ref().trim_ascii() == b"1");
    let mode = if cut { ClipMode::Move } else { ClipMode::Copy };
    Ok((mode, file_list_uris(&list)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uris(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| path_uri(Path::new(p)).unwrap()).collect()
    }

    #[test]
    fn gnome_copied_files_round_trips() {
        let u = uris(&["/tmp/a b.txt", "/tmp/ü/#1"]);
        let copy = gnome_copied_files(ClipMode::Copy, &u);
        assert_eq!(copy, "copy\nfile:///tmp/a%20b.txt\nfile:///tmp/%C3%BC/%231");
        assert!(parse_gnome_copied_files(&copy) == Some((ClipMode::Copy, u.clone())));
        let cut = gnome_copied_files(ClipMode::Move, &u);
        assert!(cut.starts_with("cut\n"));
        assert!(parse_gnome_copied_files(&cut) == Some((ClipMode::Move, u.clone())));
        // The URIs decode back to the original paths.
        assert_eq!(
            local_paths(&u).unwrap(),
            vec![PathBuf::from("/tmp/a b.txt"), PathBuf::from("/tmp/ü/#1")]
        );
    }

    #[test]
    fn gnome_copied_files_parsing_is_tolerant_but_needs_a_verb() {
        let parsed = parse_gnome_copied_files("cut\r\nfile:///a\r\n\r\nfile:///b\n");
        assert!(parsed == Some((ClipMode::Move, vec!["file:///a".into(), "file:///b".into()])));
        assert!(parse_gnome_copied_files("file:///a\nfile:///b").is_none());
        assert!(parse_gnome_copied_files("").is_none());
        assert!(parse_gnome_copied_files("move\nfile:///a").is_none());
    }

    #[test]
    fn only_file_formats_offer_files() {
        assert!(offers_files(&["text/plain", GNOME_COPIED_FILES]));
        assert!(offers_files(&["text/uri-list"]));
        assert!(offers_files(&["application/vnd.portal.filetransfer"]));
        assert!(!offers_files(&["text/plain", "text/plain;charset=utf-8", "UTF8_STRING"]));
        assert!(!offers_files::<&str>(&[]));
    }

    #[test]
    fn non_local_uris_are_refused() {
        for uri in [
            "sftp://host/home/x",
            "trash:///x",
            "https://example.org/a",
            "file://otherhost/etc/passwd",
            "/plain/path",
        ] {
            let err = local_paths(&[path_uri(Path::new("/tmp/ok")).unwrap(), uri.to_string()]);
            assert!(err.is_err_and(|e| e.contains(uri)), "{uri} should be refused");
        }
        assert_eq!(
            local_paths(&["file://localhost/tmp/x".to_string()]).unwrap(),
            vec![PathBuf::from("/tmp/x")]
        );
    }

    #[test]
    fn plain_text_is_one_path_per_line() {
        let text = plain_text(&[PathBuf::from("/a b"), PathBuf::from("/c")]);
        assert_eq!(text, "/a b\n/c");
    }

    /// Publishes a set on a real clipboard and reads it back through the same
    /// paths Paste uses. Needs a display that isn't the desktop's (its clipboard
    /// would be overwritten), so run it against a Broadway server:
    /// `gtk4-broadwayd -a 127.0.0.1 :9 &` then
    /// `env GDK_BACKEND=broadway BROADWAY_DISPLAY=:9 cargo test --features console -- --ignored clipboard_round_trip`.
    #[test]
    #[ignore = "needs a Broadway display"]
    fn clipboard_round_trip() {
        assert_eq!(
            std::env::var("GDK_BACKEND").as_deref(),
            Ok("broadway"),
            "refusing to touch a desktop clipboard"
        );
        relm4::gtk::init().unwrap();
        let clipboard = gdk::Display::default().unwrap().clipboard();
        let paths = vec![PathBuf::from("/tmp/a b.txt"), PathBuf::from("/tmp/ü.txt")];
        let ctx = glib::MainContext::default();
        for mode in [ClipMode::Copy, ClipMode::Move] {
            clipboard.set_content(Some(&clipboard_content(&paths, mode))).unwrap();
            let formats = clipboard.formats().mime_types();
            for m in [GNOME_COPIED_FILES, "text/uri-list", "text/plain"] {
                assert!(formats.iter().any(|f| f == m), "{m} missing from {formats:?}");
            }
            assert!(offers_files(&formats));
            let (got, uris) = ctx.block_on(read_files(&clipboard)).unwrap();
            assert!(got == mode);
            assert_eq!(local_paths(&uris).unwrap(), paths);
            let list = ctx.block_on(read_bytes(&clipboard, "text/uri-list")).unwrap();
            assert_eq!(&*list, b"file:///tmp/a%20b.txt\r\nfile:///tmp/%C3%BC.txt\r\n");
            let text = ctx.block_on(clipboard.read_text_future()).unwrap().unwrap();
            assert_eq!(text, "/tmp/a b.txt\n/tmp/ü.txt");
        }
        // The drag payload is offered to other apps as a URI list and plain text
        // (and the portal file-transfer formats, once GTK has reached the document
        // portal), and an in-app drop reads it straight from the content.
        let drag = drag_content(&paths);
        let offered = drag.formats().union_serialize_mime_types().mime_types();
        for m in ["text/uri-list", "text/plain;charset=utf-8"] {
            assert!(offered.iter().any(|f| f == m), "{m} missing from {offered:?}");
        }
        let value = drag.value(gdk::FileList::static_type()).unwrap();
        let list = value.get::<gdk::FileList>().unwrap();
        assert_eq!(local_paths(&file_list_uris(&list)).unwrap(), paths);
        // A FileList alone (another GTK app's copy) reads back as a copy.
        clipboard.set_content(Some(&drag)).unwrap();
        let (got, uris) = ctx.block_on(read_files(&clipboard)).unwrap();
        assert!(got == ClipMode::Copy);
        assert_eq!(local_paths(&uris).unwrap(), paths);
        // Plain text is not a file list.
        clipboard.set_text("/tmp/a b.txt");
        assert!(!offers_files(&clipboard.formats().mime_types()));
        assert!(ctx.block_on(read_files(&clipboard)).is_err());
        clipboard.set_content(None::<&gdk::ContentProvider>).unwrap();
    }
}
