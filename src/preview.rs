//! File preview: a relm4 component showing a selected file's contents (image /
//! rendered PDF page / Markdown / pretty JSON / syntax-highlighted text / a
//! generic icon) under a metadata panel that floats over the top. Rendering is
//! asynchronous: file queries, decoding and reading run off the main thread.
//! Hidden when a directory is selected (non-treemap builds).

use std::cell::Cell;
use std::io::Read;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use relm4::gtk::{self, gio, prelude::*};
use relm4::prelude::*;
#[cfg(feature = "syntax")]
use sourceview5::prelude::*;

/// Double a regular column's width — a file preview wants more room to read than
/// a directory listing.
const WIDTH: i32 = 480;
const MAX_TEXT_BYTES: u64 = 256 * 1024;
/// Don't decode images past this size into a preview texture — generous for real
/// photos, but caps a hostile/accidental huge file (a local DoS: decoding a
/// multi-GB "image" would tie up a worker / exhaust memory). Pixel bombs
/// (a tiny file that decodes to a gigapixel surface) aren't caught by a byte cap,
/// but on GTK ≥ 4.20 image decoding runs in glycin's sandboxed, memory-limited
/// loader, which is the backstop for those.
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// Don't render PDFs past this size. The render runs on a worker thread (so it
/// can't freeze the UI), but a giant document would still spend real CPU/memory
/// decoding only to fill the preview pane — over the cap the icon shows instead.
#[cfg(feature = "pdf")]
const MAX_PDF_BYTES: u64 = 100 * 1024 * 1024;
/// How long a render may run before the loading page replaces the previous file's
/// content (about six frames: long enough that a local file never flashes it).
const LOADING_DELAY: std::time::Duration = std::time::Duration::from_millis(100);
/// Content inset, matching the columns' list padding.
const PAD: i32 = 8;

/// The zoomable image page's widgets + state, bundled so the layout helpers and
/// an asynchronous render handle one clonable unit instead of five parallel
/// clones.
#[derive(Clone)]
struct ImagePage {
    picture: gtk::Picture,
    /// The page's scroller (holds `picture`); re-laid-out on resize.
    scroll: gtk::ScrolledWindow,
    /// Current image zoom (1.0 = fit / a doc's 75%-width base). Reset on each new image.
    zoom: Rc<Cell<f64>>,
    /// `Some(height/width)` while a *rendered document* (PDF) is shown: it lays out
    /// at 75% of the pane width and scrolls, rather than fitting the viewport like a
    /// photo. `None` for images. Drives `layout_picture` (render, resize, zoom).
    doc_aspect: Rc<Cell<Option<f64>>>,
    /// Coalesces deferred doc relayouts (see `defer_doc_layout`).
    layout_pending: Rc<Cell<bool>>,
}

/// The widgets a render writes into, bundled so a render's asynchronous
/// continuation (which outlives `&self`) holds one clonable unit.
#[derive(Clone)]
struct Panes {
    stack: gtk::Stack,
    image_page: ImagePage,
    icon: gtk::Image,
    #[cfg(feature = "syntax")]
    source_buffer: sourceview5::Buffer,
    #[cfg(not(feature = "syntax"))]
    text_buffer: gtk::TextBuffer,
    /// The text page's view (scrolled to a grep hit's line; inset below the panel).
    text_view: gtk::TextView,
    meta: gtk::Box,
}

pub struct Preview {
    visible: bool,
    panes: Panes,
    /// Bumped by every message that changes what the pane shows. A render runs
    /// asynchronously (the file query, image decode, text read and PDF render all
    /// happen off the main thread) and checks this at each step, dropping its
    /// result once superseded — so arrow-keying through a folder never shows a
    /// stale file, and a worker skips work nobody will see. Atomic so the workers
    /// can read it too.
    render_gen: Arc<AtomicU64>,
}

#[derive(Debug)]
pub enum PreviewMsg {
    /// Show a preview of this file.
    Show(gio::File),
    /// Show this file's raw text, scrolled to and highlighting `line` (a grep
    /// result). Markdown and JSON show their source here, not the structural
    /// rendering, so the line number matches what grep matched.
    #[cfg(feature = "console")]
    ShowAt { file: gio::File, line: u32 },
    /// Show a summary for a multi-selection (a set to act on, not preview). The
    /// treemap build shows the set on the map instead.
    #[cfg(not(feature = "treemap"))]
    Summary { count: usize, total_size: u64 },
    /// Hide the pane (a directory is selected).
    Hide,
}

#[relm4::component(pub)]
impl SimpleComponent for Preview {
    type Init = ();
    type Input = PreviewMsg;
    type Output = ();

    view! {
        // The content stack fills the pane; the metadata panel *floats* over its
        // top (a `GtkOverlay`), 95% opaque, so the file's text scrolls underneath
        // it while the panel stays put. The text page scrolls in its own scroller
        // (so scroll-to-line works natively) with a top inset equal to the panel's
        // height, so the file starts just below it.
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_width_request: WIDTH,
            set_hexpand: false,
            add_css_class: "preview",
            #[watch]
            set_visible: model.visible,
        }
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        // Fill the pane vertically (in the treemap build the preview is the whole
        // bottom pane, not a short column strip).
        stack.set_vexpand(true);
        // Measure only the *visible* page, not the tallest of all pages. Otherwise the
        // stack's minimum height is the loading/icon page's (~a metadata panel's worth)
        // even while showing a scrollable text/image page that could shrink to nothing —
        // and that floor is what stops the bottom pane collapsing flat (it leaves the
        // metadata + a slice of the preview). The scrollable pages then reach 0, so the
        // pane collapses to the seam like the map does. (Expanded height is set by the
        // split, so this doesn't change the open layout.)
        stack.set_vhomogeneous(false);

        // Image page: the picture in a scroller so it can pan when pinch-zoomed. Vertical
        // policy External (not Automatic) so the page reports a 0 minimum height and the
        // pane collapses flat — the image still pans (kinetic/gesture), just without the
        // ScrolledWindow's own vertical bar; horizontal stays Automatic for zoom-pan.
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Contain);
        let image_scroll = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::External)
            .child(&picture)
            .build();
        stack.add_named(&image_scroll, Some("image"));

        // `Some(aspect)` while a rendered document is shown (see `doc_aspect`).
        let zoom: Rc<Cell<f64>> = Rc::new(Cell::new(1.0));
        let doc_aspect: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
        let doc_layout_pending: Rc<Cell<bool>> = Rc::new(Cell::new(false));

        // Re-lay-out the image page when the pane width changes (the doc width is a
        // fraction of it). Mirrors the inset's page-size hook; only docs need it
        // (an image fits the viewport via content-fit and tracks resize for free).
        {
            let page = ImagePage {
                picture: picture.clone(),
                scroll: image_scroll.clone(),
                zoom: zoom.clone(),
                doc_aspect: doc_aspect.clone(),
                layout_pending: doc_layout_pending.clone(),
            };
            image_scroll
                .hadjustment()
                .connect_notify_local(Some("page-size"), move |_, _| {
                    if page.doc_aspect.get().is_some() {
                        defer_doc_layout(&page);
                    }
                });
        }

        // Pinch-to-zoom (touchpad): scale the picture relative to its base (the fit
        // for an image, the 75% width for a doc). The base zoom is captured at
        // gesture start so the live scale multiplies it.
        {
            let gesture = gtk::GestureZoom::new();
            let base = Rc::new(Cell::new(1.0f64));
            {
                let zoom = zoom.clone();
                let base = base.clone();
                gesture.connect_begin(move |_, _| base.set(zoom.get()));
            }
            {
                let zoom = zoom.clone();
                let picture = picture.clone();
                let scroll = image_scroll.clone();
                let doc_aspect = doc_aspect.clone();
                gesture.connect_scale_changed(move |g, scale| {
                    let min = if doc_aspect.get().is_some() { DOC_ZOOM_MIN } else { 1.0 };
                    let z = (base.get() * scale).clamp(min, ZOOM_MAX);
                    zoom.set(z);
                    let aspect = doc_aspect.get();
                    // An image fitted at z≈1 needs no pan-anchoring (it just fits).
                    if aspect.is_none() && z <= 1.001 {
                        layout_picture(&scroll, &picture, z, aspect);
                        return;
                    }
                    // Keep the pinch's focal point pinned to the same spot as it
                    // zooms: the gesture's bounding-box centre is the pinch point in
                    // scroller (viewport) coords; turn it into a fraction of the
                    // *current* content, resize, then (after layout) re-anchor the
                    // adjustments to that fraction.
                    let hadj = scroll.hadjustment();
                    let vadj = scroll.vadjustment();
                    let (fx, fy) = g.bounding_box_center().unwrap_or((
                        scroll.width() as f64 / 2.0,
                        scroll.height() as f64 / 2.0,
                    ));
                    let frac = |adj: &gtk::Adjustment, f: f64| {
                        if adj.upper() > 0.0 {
                            (adj.value() + f) / adj.upper()
                        } else {
                            0.0
                        }
                    };
                    let (frac_x, frac_y) = (frac(&hadj, fx), frac(&vadj, fy));
                    layout_picture(&scroll, &picture, z, aspect);
                    gtk::glib::idle_add_local_once(move || {
                        hadj.set_value(frac_x * hadj.upper() - fx);
                        vadj.set_value(frac_y * vadj.upper() - fy);
                    });
                });
            }
            image_scroll.add_controller(gesture);
        }

        #[cfg(feature = "syntax")]
        let (source_buffer, text_view) = {
            let buffer = sourceview5::Buffer::new(None);
            crate::theme::follow_scheme(&buffer);
            let view = sourceview5::View::with_buffer(&buffer);
            view.set_editable(false);
            view.set_cursor_visible(false);
            view.set_monospace(true);
            view.set_show_line_numbers(true);
            view.set_wrap_mode(gtk::WrapMode::WordChar);
            set_text_margins(&view);
            // The view is the direct child of its own scroller, so it owns the
            // scroll adjustments and `scroll_to_mark` works.
            let text_scroll = gtk::ScrolledWindow::builder()
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                // External (not Automatic): reports a 0 minimum height so the pane
                // collapses flat to the seam; the text still scrolls (kinetic/wheel).
                .vscrollbar_policy(gtk::PolicyType::External)
                .child(&view)
                .build();
            stack.add_named(&text_scroll, Some("text"));
            (buffer, view.upcast::<gtk::TextView>())
        };
        #[cfg(not(feature = "syntax"))]
        let (text_buffer, text_view) = {
            let view = gtk::TextView::builder()
                .editable(false)
                .cursor_visible(false)
                .monospace(true)
                .wrap_mode(gtk::WrapMode::WordChar)
                .build();
            set_text_margins(&view);
            let buffer = view.buffer();
            let text_scroll = gtk::ScrolledWindow::builder()
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                // External (not Automatic): reports a 0 minimum height so the pane
                // collapses flat to the seam; the text still scrolls (kinetic/wheel).
                .vscrollbar_policy(gtk::PolicyType::External)
                .child(&view)
                .build();
            stack.add_named(&text_scroll, Some("text"));
            (buffer, view.upcast::<gtk::TextView>())
        };

        let icon = gtk::Image::new();
        icon.set_pixel_size(96);
        icon.set_halign(gtk::Align::Center);
        icon.set_hexpand(true); // fill the scroller's width so halign centres the icon
        // Centre in the space *below* the floating panel: with valign Center, GTK
        // centres the widget-plus-margins box, so the panel-height top margin
        // (apply_content_inset) shifts the centre down by half the panel — i.e.
        // the icon centres in the visible region under it.
        icon.set_valign(gtk::Align::Center);
        icon.add_css_class("dim-label");
        // In a min-height-0 scroller so the icon's inset below the panel can't floor the
        // pane's collapse — this page slides flat to the seam. The vertical policy must be
        // *External*, not Never/Automatic: Never requests the child's full height, and
        // Automatic reserves the scrollbar's minimum length (~46px) — both leave a sliver
        // of the floating panel showing. External keeps it scrollable (unused here) while
        // reporting a 0 minimum. (Inset: apply_content_inset.)
        let icon_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::External)
            .child(&icon)
            .build();
        stack.add_named(&icon_scroll, Some("none"));

        // Loading page: a centred spinner + label, shown while a PDF render is in
        // flight or any render runs past `LOADING_DELAY`. The spinner animates only
        // while this page is mapped.
        let loading = gtk::Box::new(gtk::Orientation::Vertical, 8);
        loading.set_halign(gtk::Align::Center);
        loading.set_valign(gtk::Align::Center);
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(32, 32);
        spinner.set_spinning(true);
        let loading_label = gtk::Label::new(Some("Rendering…"));
        loading_label.add_css_class("dim-label");
        loading.append(&spinner);
        loading.append(&loading_label);
        // Same min-0 (External) scroller treatment, so a collapse mid-render goes flat too.
        let loading_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::External)
            .child(&loading)
            .build();
        stack.add_named(&loading_scroll, Some("loading"));

        let meta = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            // Float across the top of the content, not down the whole pane.
            .valign(gtk::Align::Start)
            .halign(gtk::Align::Fill)
            .build();
        meta.add_css_class("preview-meta");

        // The stack fills the pane; the metadata panel floats over its top so the
        // content scrolls underneath the (95%-opaque) panel.
        let overlay = gtk::Overlay::new();
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);
        overlay.set_child(Some(&stack));
        overlay.add_overlay(&meta);
        root.append(&overlay);

        // Re-tuck the content under the panel when the pane width changes: a
        // narrower pane wraps the metadata values onto more lines, so the panel
        // grows and the inset must follow. The text page's scroller viewport width
        // (its hadjustment page-size) tracks the pane width — the same width-change
        // signal the breadcrumb uses to re-elide.
        if let Some(scroll) = stack.child_by_name("text").and_downcast::<gtk::ScrolledWindow>() {
            let meta = meta.clone();
            let text_view = text_view.clone();
            let icon = icon.clone();
            scroll
                .hadjustment()
                .connect_notify_local(Some("page-size"), move |_, _| {
                    // Defer out of the allocation pass this notify fires within —
                    // mutating margins synchronously here re-enters layout.
                    let (meta, text_view, icon) =
                        (meta.clone(), text_view.clone(), icon.clone());
                    gtk::glib::idle_add_local_once(move || {
                        apply_content_inset(&meta, &text_view, &icon);
                    });
                });
        }
        // Re-apply the inset once the text view is realized: `apply_content_inset`
        // skips the text top margin while unrealized (setting it then trips a
        // GtkTextView assertion), so the first preview shown before realization would
        // otherwise never get tucked below the panel until an unrelated resize fired.
        {
            let meta = meta.clone();
            let icon = icon.clone();
            text_view.connect_map(move |tv| {
                let (meta, tv, icon) = (meta.clone(), tv.clone(), icon.clone());
                gtk::glib::idle_add_local_once(move || {
                    apply_content_inset(&meta, &tv, &icon);
                });
            });
        }

        let model = Preview {
            visible: false,
            panes: Panes {
                stack,
                image_page: ImagePage {
                    picture,
                    scroll: image_scroll,
                    zoom,
                    doc_aspect,
                    layout_pending: doc_layout_pending,
                },
                icon,
                #[cfg(feature = "syntax")]
                source_buffer,
                #[cfg(not(feature = "syntax"))]
                text_buffer,
                text_view,
                meta,
            },
            render_gen: Arc::new(AtomicU64::new(0)),
        };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, _sender: ComponentSender<Self>) {
        match msg {
            PreviewMsg::Hide => {
                self.supersede();
                self.visible = false;
            }
            PreviewMsg::Show(file) => {
                self.visible = true;
                self.render(file, None);
            }
            #[cfg(feature = "console")]
            PreviewMsg::ShowAt { file, line } => {
                self.visible = true;
                self.render(file, Some(line));
            }
            #[cfg(not(feature = "treemap"))]
            PreviewMsg::Summary { count, total_size } => {
                self.supersede();
                self.visible = true;
                self.panes.show_summary(count, total_size);
            }
        }
    }
}

impl Preview {
    /// Invalidate any in-flight render; returns the new generation.
    fn supersede(&self) -> u64 {
        self.render_gen.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Start rendering `file`; `at_line` shows its raw text at that line instead.
    fn render(&self, file: gio::File, at_line: Option<u32>) {
        let gen = self.supersede();
        tracing::debug!(path = ?file.path(), gen, "preview render");
        let render = Render {
            panes: self.panes.clone(),
            gen,
            current: self.render_gen.clone(),
        };
        gtk::glib::spawn_future_local(render.run(file, at_line));
    }
}

/// One render of one file, abandoned at its next step once `current` moves past
/// `gen`.
struct Render {
    panes: Panes,
    gen: u64,
    current: Arc<AtomicU64>,
}

impl Render {
    fn stale(&self) -> bool {
        self.current.load(Ordering::Relaxed) != self.gen
    }

    async fn run(self, file: gio::File, at_line: Option<u32>) {
        let _loading = self.loading_soon();
        let p = gtk::glib::Priority::DEFAULT;
        let info = file
            .query_info_future(
                "standard::content-type,standard::size,standard::display-name,standard::icon,time::modified,time::created",
                gio::FileQueryInfoFlags::NONE,
                p,
            )
            .await
            .ok();
        // The render query follows a symlink (so `info` describes the target);
        // lstat it separately to show the link itself — this also surfaces a
        // broken link.
        let link = file
            .query_info_future(
                "standard::is-symlink,standard::symlink-target",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                p,
            )
            .await
            .ok();
        if self.stale() {
            return;
        }
        let panes = &self.panes;
        panes.show_meta(link.as_ref(), info.as_ref());

        let content_type = info
            .as_ref()
            .and_then(|i| i.content_type())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let size = info.as_ref().map(|i| i.size().max(0) as u64).unwrap_or(0);

        if content_type.starts_with("image/") && size <= MAX_IMAGE_BYTES {
            let texture = self.off_thread(file.clone(), |f| gtk::gdk::Texture::from_file(&f).ok()).await;
            if self.stale() {
                return;
            }
            if let Some(texture) = texture {
                // A photo fits the viewport (`None` aspect).
                show_texture(&panes.image_page, &panes.stack, &texture, None);
                return;
            }
        }

        let markdown = is_markdown(&content_type, &file);
        let json = is_json(&content_type, &file);
        if markdown || json || is_textual(&content_type) {
            let text = self.off_thread(file.clone(), |f| read_text(&f)).await;
            if self.stale() {
                return;
            }
            if let Some(text) = text {
                // Structural rendering, unless a grep hit wants the source lines.
                if at_line.is_none() && markdown {
                    #[cfg(feature = "syntax")]
                    panes.source_buffer.set_language(None); // our tags, not highlighting
                    render_markdown(&panes.text_view.buffer(), &text);
                    panes.stack.set_visible_child_name("text");
                    return;
                }
                // JSON is pretty-printed for structure; invalid JSON shows raw.
                let pretty = (at_line.is_none() && json).then(|| pretty_json(&text)).flatten();
                match pretty {
                    Some(pretty) => panes.set_text(&pretty, &file, "application/json"),
                    None => panes.set_text(&text, &file, &content_type),
                }
                panes.stack.set_visible_child_name("text");
                #[cfg(feature = "console")]
                if let Some(line) = at_line {
                    panes.scroll_to_line(line);
                }
                return;
            }
        }

        #[cfg(feature = "pdf")]
        if content_type == "application/pdf" && size <= MAX_PDF_BYTES {
            if let Some(path) = file.path() {
                // poppler renders synchronously on the CPU, so it runs on a worker;
                // the spinner shows meanwhile.
                panes.stack.set_visible_child_name("loading");
                let current = self.current.clone();
                let gen = self.gen;
                let rendered = self
                    .off_thread(path, move |path| {
                        render_pdf(&path, || current.load(Ordering::Relaxed) != gen)
                    })
                    .await;
                if self.stale() {
                    tracing::debug!(gen = self.gen, "pdf render discarded (stale)");
                    return;
                }
                if let Some((texture, aspect)) = rendered {
                    // A PDF is a rendered document → 75%-width, scrolling.
                    show_texture(&panes.image_page, &panes.stack, &texture, Some(aspect));
                    return;
                }
                // Not a renderable PDF (encrypted, broken) → icon, below.
            }
        }

        if let Some(gicon) = info.as_ref().and_then(|i| i.icon()) {
            panes.icon.set_from_gicon(&gicon);
        }
        panes.stack.set_visible_child_name("none");
    }

    /// Switch to the loading page if this render is still running after
    /// `LOADING_DELAY`, until the returned guard drops (when `run` returns). A slow
    /// file then never leaves the previous file's content showing under the new
    /// file's details, while a quick one doesn't flash a spinner.
    fn loading_soon(&self) -> LoadingGuard {
        let done = Rc::new(Cell::new(false));
        let (flag, stack) = (done.clone(), self.panes.stack.clone());
        let (current, gen) = (self.current.clone(), self.gen);
        gtk::glib::timeout_add_local_once(LOADING_DELAY, move || {
            if !flag.get() && current.load(Ordering::Relaxed) == gen {
                stack.set_visible_child_name("loading");
            }
        });
        LoadingGuard(done)
    }

    /// Run `work(input)` on a worker thread, unless this render is already stale
    /// by the time the worker picks it up (then `None`, without the work).
    async fn off_thread<I, T>(&self, input: I, work: impl FnOnce(I) -> Option<T> + Send + 'static) -> Option<T>
    where
        I: Send + 'static,
        T: Send + 'static,
    {
        let current = self.current.clone();
        let gen = self.gen;
        gio::spawn_blocking(move || {
            if current.load(Ordering::Relaxed) != gen {
                return None;
            }
            work(input)
        })
        .await
        .ok()
        .flatten()
    }
}

/// Marks a render finished when dropped (see [`Render::loading_soon`]).
struct LoadingGuard(Rc<Cell<bool>>);

impl Drop for LoadingGuard {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

impl Panes {
    /// Highlight the matched line and scroll it into view. 1-based (grep). Uses a
    /// persistent tag (visible regardless of focus) and `scroll_to_mark`, which
    /// defers until the view is laid out — robust when the pane just became visible.
    #[cfg(feature = "console")]
    fn scroll_to_line(&self, line: u32) {
        let buffer = self.text_view.buffer();
        let line0 = line.saturating_sub(1) as i32;
        let Some(start) = buffer.iter_at_line(line0) else {
            return;
        };
        let mut end = start;
        if !end.ends_line() {
            end.forward_to_line_end();
        }

        let tag = buffer.tag_table().lookup("match").unwrap_or_else(|| {
            buffer
                .create_tag(
                    Some("match"),
                    &[("background", &"#ffe9a8"), ("foreground", &"#1a1a1a")],
                )
                .expect("match tag")
        });
        buffer.remove_tag(&tag, &buffer.start_iter(), &buffer.end_iter());
        buffer.apply_tag(&tag, &start, &end);

        let mark = match buffer.mark("match-scroll") {
            Some(m) => {
                buffer.move_mark(&m, &start);
                m
            }
            None => buffer.create_mark(Some("match-scroll"), &start, false),
        };
        self.text_view.scroll_to_mark(&mark, 0.1, true, 0.0, 0.4);
    }

    #[cfg(feature = "syntax")]
    fn set_text(&self, text: &str, file: &gio::File, content_type: &str) {
        self.source_buffer.set_text(text);
        let filename = file.basename();
        let filename = filename.as_deref().and_then(|p| p.to_str());
        let lm = sourceview5::LanguageManager::default();
        // Name/content-type covers ~all languages GtkSourceView ships; fall back to
        // the shebang so an *extensionless* script still highlights.
        let language = lm
            .guess_language(filename, Some(content_type))
            .or_else(|| shebang_lang(text).and_then(|id| lm.language(id)));
        self.source_buffer.set_language(language.as_ref());
    }

    #[cfg(not(feature = "syntax"))]
    fn set_text(&self, text: &str, _file: &gio::File, _content_type: &str) {
        self.text_buffer.set_text(text);
    }

    #[cfg(not(feature = "treemap"))]
    fn show_summary(&self, count: usize, total_size: u64) {
        while let Some(child) = self.meta.first_child() {
            self.meta.remove(&child);
        }
        add_meta_row(&self.meta, "Selected", &format!("{count} items"));
        add_meta_row(
            &self.meta,
            "Total size",
            &crate::util::format_size(total_size),
        );
        self.icon.set_icon_name(Some("edit-select-all-symbolic"));
        self.sync_content_inset();
        self.stack.set_visible_child_name("none");
    }

    /// Keep the content tucked below the floating metadata panel. Deferred to idle
    /// so the panel is measured *after* this layout pass — its wrapped height
    /// depends on its allocated width, which (on the first preview) is only known
    /// once it's been allocated.
    fn sync_content_inset(&self) {
        let meta = self.meta.clone();
        let text_view = self.text_view.clone();
        let icon = self.icon.clone();
        gtk::glib::idle_add_local_once(move || {
            apply_content_inset(&meta, &text_view, &icon);
        });
    }

    /// Fill the metadata panel. `link` is the file's own (not-followed) info, for
    /// the link target; `info` the followed one.
    fn show_meta(&self, link: Option<&gio::FileInfo>, info: Option<&gio::FileInfo>) {
        while let Some(child) = self.meta.first_child() {
            self.meta.remove(&child);
        }

        // Name and size aren't shown here — the always-visible seam bar carries the
        // subject's name + size (see app::show_map_pane / set_header_file); this panel
        // holds only the detail that seam can't: link target, type, and dates.
        if let Some(link) = link.filter(|l| l.is_symlink()) {
            let target = link
                .symlink_target()
                .map(|t| t.display().to_string())
                .unwrap_or_default();
            add_meta_row(&self.meta, "Link target", &target);
        }

        if let Some(info) = info {
            if let Some(ct) = info.content_type() {
                add_meta_row(&self.meta, "Type", &ct);
            }
            if let Some(dt) = info.creation_date_time() {
                if let Ok(s) = dt.format("%Y-%m-%d %H:%M") {
                    add_meta_row(&self.meta, "Created", &s);
                }
            }
            if let Some(dt) = info.modification_date_time() {
                if let Ok(s) = dt.format("%Y-%m-%d %H:%M") {
                    add_meta_row(&self.meta, "Modified", &s);
                }
            }
        }
        self.sync_content_inset();
    }
}

/// Tuck the content below the floating metadata panel by the panel's measured height.
/// Every stack page lives in a **min-height-0 scroller**, so the inset is applied
/// *inside* the page (never as the page widget's own top margin) — otherwise the margin
/// would floor the pane's collapse and leave the panel + a slice of preview instead of a
/// bare seam. Only the two pages that would otherwise render *under* the panel are inset:
/// - the **text** page scrolls under the panel, so the inset is the text view's own top
///   margin (first line below the panel, then slides behind it as you scroll);
/// - the **icon** ("none") page centres below the panel: the inset is the icon's top
///   margin (inside its scroller), which with `valign: Center` shifts the centring
///   region down by the panel's height — the icon centres in the space under it.
///
/// The **image** page fills the pane with the panel floating over its top (like the text
/// page), and the transient **loading** spinner needs no inset.
fn apply_content_inset(meta: &gtk::Box, text_view: &gtk::TextView, icon: &gtk::Image) {
    let width = if meta.width() > 0 { meta.width() } else { WIDTH };
    let panel = meta.measure(gtk::Orientation::Vertical, width).1;
    let inset = panel + PAD;

    // Set each margin only when it actually changes: a top-margin change can add a
    // vertical scrollbar → the viewport width changes → the resize hook fires again,
    // so an unconditional set would feed back into an endless re-apply loop.

    // The text page's inset is the view's internal top margin. Set it only when the
    // view is *realized*: changing it while unrealized leaves the text layout
    // unvalidated and trips GTK's `gtk_text_view_validate_onscreen` assertion (a hard
    // abort). The first preview applies once the view maps (the map hook fires
    // post-realization).
    if text_view.is_realized() && text_view.top_margin() != inset {
        text_view.set_top_margin(inset);
    }

    // The icon page sits below the panel — inset the icon itself (inside its scroller,
    // so the scroller, and thus the collapse floor, stays at 0).
    if icon.margin_top() != inset {
        icon.set_margin_top(inset);
    }
}

/// Render a PDF's first page to a texture (poppler + cairo, then a
/// `MemoryTexture`, which is thread-safe) — CPU work for a worker thread. The
/// render scale targets ~1600px on the long edge: crisp without an outsized
/// surface. `superseded` is polled between the document load and the page render,
/// so a selection that moved on skips the expensive step. Returns the texture and
/// the page's aspect (height/width); `None` on any failure (not a PDF, encrypted,
/// broken) or when superseded → icon fallback.
#[cfg(feature = "pdf")]
fn render_pdf(path: &std::path::Path, superseded: impl Fn() -> bool) -> Option<(gtk::gdk::Texture, f64)> {
    use gtk::cairo;
    let doc = poppler::PopplerDocument::new_from_file(path, None).ok()?;
    let page = doc.get_page(0)?;
    let (w, h) = page.get_size();
    if w <= 0.0 || h <= 0.0 || superseded() {
        return None;
    }
    let scale = (1600.0_f64 / w.max(h)).clamp(0.5, 3.0);
    let (sw, sh) = ((w * scale) as i32, (h * scale) as i32);
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, sw, sh).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.set_source_rgb(1.0, 1.0, 1.0); // PDFs assume a white page
        cr.paint().ok()?;
        cr.scale(scale, scale);
        page.render(&cr);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    // One copy, out of the surface; the `Vec` then moves into the texture's bytes.
    let pixels = surface.data().ok()?.to_vec();
    // cairo ARGB32 is BGRA-premultiplied on little-endian (our target).
    let texture = gtk::gdk::MemoryTexture::new(
        sw,
        sh,
        gtk::gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &gtk::glib::Bytes::from_owned(pixels),
        stride,
    );
    Some((texture.upcast(), sh as f64 / sw.max(1) as f64))
}

/// Fraction of the pane width a rendered document occupies at zoom 1.
const DOC_WIDTH_FRAC: f64 = 0.75;
/// The pinch-zoom envelope. An image's floor is 1.0 (its base already fits the
/// viewport; shrinking further is useless letterboxing); a doc's base is the
/// `DOC_WIDTH_FRAC` column, which usefully shrinks further to an overview.
const DOC_ZOOM_MIN: f64 = 0.25;
const ZOOM_MAX: f64 = 8.0;

/// Size `picture` within its `scroll` for the current `zoom` and mode:
/// - a **rendered document** (`Some(aspect)` = height/width) takes
///   `DOC_WIDTH_FRAC` of the viewport width (× zoom), aspect-correct height, and
///   scrolls — `show_texture` centres it horizontally and top-aligns it;
/// - an **image** (`None`) fits the viewport via content-fit at zoom 1, and only
///   overflows (panning) above 1.
fn layout_picture(
    scroll: &gtk::ScrolledWindow,
    picture: &gtk::Picture,
    zoom: f64,
    doc_aspect: Option<f64>,
) {
    match doc_aspect {
        Some(aspect) => {
            let w = (DOC_WIDTH_FRAC * scroll.width() as f64 * zoom).max(1.0);
            let h = (w * aspect).max(1.0);
            picture.set_size_request(w as i32, h as i32);
        }
        None if zoom <= 1.001 => picture.set_size_request(-1, -1), // fit
        None => {
            let w = (scroll.width() as f64 * zoom) as i32;
            let h = (scroll.height() as f64 * zoom) as i32;
            picture.set_size_request(w.max(1), h.max(1));
        }
    }
}

/// Re-run the doc layout from an idle, coalescing bursts via `pending` (a
/// pane-resize drag fires a page-size notify per allocation — one relayout per
/// frame is enough). The deferral itself is load-bearing twice over: the notify
/// fires *inside* the allocation pass, where a `set_size_request` is a
/// `queue_resize` GTK can drop; and a doc shown before its scroller is allocated
/// (the session's first preview being a PDF) can only lay out correctly after
/// that allocation. `doc_aspect` is re-read at fire time, so a selection change
/// mid-flight (doc → image) makes the idle a no-op.
fn defer_doc_layout(page: &ImagePage) {
    if page.layout_pending.replace(true) {
        return;
    }
    let page = page.clone();
    gtk::glib::idle_add_local_once(move || {
        page.layout_pending.set(false);
        if page.doc_aspect.get().is_some() {
            layout_picture(&page.scroll, &page.picture, page.zoom.get(), page.doc_aspect.get());
        }
    });
}

/// Show `texture` on the zoomable image page. `aspect` is `Some(height/width)` for
/// a rendered document (75%-width, scrolling) or `None` for an image (fit). Shared
/// by the image and PDF paths of a render.
fn show_texture(
    page: &ImagePage,
    stack: &gtk::Stack,
    texture: &gtk::gdk::Texture,
    aspect: Option<f64>,
) {
    page.picture.set_paintable(Some(texture));
    page.zoom.set(1.0); // a new texture starts at its base (fit / 75%-width)
    page.doc_aspect.set(aspect);
    // A doc is a centred, top-anchored column; an image fills the viewport so
    // content-fit can letterbox it. (The alignment difference is why a doc must not
    // share the image's fill behaviour.)
    if aspect.is_some() {
        page.picture.set_halign(gtk::Align::Center);
        page.picture.set_valign(gtk::Align::Start);
    } else {
        page.picture.set_halign(gtk::Align::Fill);
        page.picture.set_valign(gtk::Align::Fill);
    }
    layout_picture(&page.scroll, &page.picture, 1.0, aspect);
    stack.set_visible_child_name("image");
    // A doc laid out against a not-yet-allocated scroller (the session's first
    // preview is a PDF) came out 1px wide above — self-correct by re-laying-out
    // from an idle, which runs after the allocation the stack switch just queued.
    // Idempotent when the width was already right; not left to the scroller's
    // page-size notify alone, so correctness doesn't hinge on one signal.
    if aspect.is_some() {
        defer_doc_layout(page);
    }
}

/// A file's lowercased extension, if any (`README.MD` → `md`).
fn extension_of(file: &gio::File) -> Option<String> {
    let name = file.basename()?;
    let ext = name.extension()?.to_ascii_lowercase();
    ext.to_str().map(str::to_owned)
}

/// Is this file Markdown (by content type or extension)?
fn is_markdown(content_type: &str, file: &gio::File) -> bool {
    content_type == "text/markdown"
        || extension_of(file)
            .as_deref()
            .is_some_and(|e| matches!(e, "md" | "markdown" | "mdown" | "mkd"))
}

/// Is this file JSON (by content type or extension)?
fn is_json(content_type: &str, file: &gio::File) -> bool {
    content_type == "application/json"
        || content_type.ends_with("+json")
        || extension_of(file).as_deref() == Some("json")
}

/// Pretty-print JSON for a structural preview (indented, then syntax-highlighted
/// by the caller). Returns `None` if it isn't valid JSON, so the caller falls back
/// to the raw-text path.
fn pretty_json(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    serde_json::to_string_pretty(&value).ok()
}

/// Get-or-create a named `TextTag` on the buffer with the given properties.
fn tag(buffer: &gtk::TextBuffer, name: &str, props: &[(&str, &dyn gtk::glib::value::ToValue)]) -> gtk::TextTag {
    buffer
        .tag_table()
        .lookup(name)
        .unwrap_or_else(|| buffer.create_tag(Some(name), props).expect("create tag"))
}

/// Like [`tag`], with a foreground from the light/dark palette that follows the
/// app's scheme for as long as the tag lives.
fn ink_tag(
    buffer: &gtk::TextBuffer,
    name: &str,
    props: &[(&str, &dyn gtk::glib::value::ToValue)],
    pick: fn(&crate::theme::Ink) -> &'static str,
) -> gtk::TextTag {
    buffer.tag_table().lookup(name).unwrap_or_else(|| {
        let tag = buffer.create_tag(Some(name), props).expect("create tag");
        crate::theme::follow(&tag, move |tag, dark| {
            tag.set_foreground(Some(pick(crate::theme::ink(dark))));
        });
        tag
    })
}

/// A style a Markdown run carries; [`render_markdown`] maps each to a text tag.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MdStyle {
    H1,
    H2,
    H3,
    Strong,
    Em,
    Code,
    CodeBlock,
    Quote,
    Link,
}

/// Lay Markdown out as styled text runs, in order — headings, emphasis, code,
/// lists, blockquotes, links. Pure (no GTK), so the layout rules (block breaks,
/// list bullets) are unit-testable; [`render_markdown`] inserts the runs.
///
/// Blocks are separated by a blank line. A list item's bullet is *buffered* until
/// the item produces content: an item with no `Text`/`Code` event (empty, or an
/// image without alt text) leaves no bare "• " behind, and the item's first block
/// — the paragraph of a loose list — starts on the bullet's line instead of a
/// blank line below it.
fn markdown_runs(text: &str) -> Vec<(String, Vec<MdStyle>)> {
    use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

    struct Layout {
        runs: Vec<(String, Vec<MdStyle>)>,
        pending_bullet: Option<String>,
    }
    impl Layout {
        fn is_empty(&self) -> bool {
            self.runs.iter().all(|(s, _)| s.is_empty())
        }
        fn push(&mut self, s: &str, styles: &[MdStyle]) {
            self.flush_bullet();
            self.runs.push((s.to_owned(), styles.to_vec()));
        }
        /// Emit a buffered bullet on a new line; returns whether there was one.
        fn flush_bullet(&mut self) -> bool {
            let Some(bullet) = self.pending_bullet.take() else {
                return false;
            };
            if !self.is_empty() {
                self.runs.push(("\n".into(), Vec::new()));
            }
            self.runs.push((bullet, Vec::new()));
            true
        }
        /// Start a block: on a pending bullet's line, else after a blank line.
        fn block_break(&mut self) {
            if !self.flush_bullet() && !self.is_empty() {
                self.runs.push(("\n\n".into(), Vec::new()));
            }
        }
    }

    let mut out = Layout {
        runs: Vec::new(),
        pending_bullet: None,
    };
    let mut active: Vec<MdStyle> = Vec::new();
    let mut list_depth: usize = 0;
    for event in Parser::new(text) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                out.block_break();
                active.push(match level {
                    HeadingLevel::H1 => MdStyle::H1,
                    HeadingLevel::H2 => MdStyle::H2,
                    _ => MdStyle::H3,
                });
            }
            Event::End(TagEnd::Heading(_)) => {
                active.pop();
            }
            Event::Start(Tag::Paragraph) => out.block_break(),
            Event::Start(Tag::Strong) => active.push(MdStyle::Strong),
            Event::Start(Tag::Emphasis) => active.push(MdStyle::Em),
            Event::Start(Tag::Link { .. }) => active.push(MdStyle::Link),
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Link) => {
                active.pop();
            }
            Event::Start(Tag::CodeBlock(_)) => {
                out.block_break();
                active.push(MdStyle::CodeBlock);
            }
            Event::End(TagEnd::CodeBlock) => {
                active.pop();
            }
            Event::Start(Tag::BlockQuote(_)) => active.push(MdStyle::Quote),
            Event::End(TagEnd::BlockQuote(_)) => {
                active.pop();
            }
            Event::Start(Tag::List(_)) => {
                // A list nested directly in an item flushes the item's bullet first
                // (the outer item had only this sub-list as its content).
                out.flush_bullet();
                list_depth += 1;
            }
            Event::End(TagEnd::List(_)) => list_depth = list_depth.saturating_sub(1),
            Event::Start(Tag::Item) => {
                // Buffer the bullet; the first content event flushes it.
                out.pending_bullet =
                    Some(format!("{}• ", "    ".repeat(list_depth.saturating_sub(1))));
            }
            Event::End(TagEnd::Item) => {
                // No content arrived → drop the bullet rather than render a bare one.
                out.pending_bullet = None;
            }
            Event::Code(s) => out.push(&s, &[MdStyle::Code]),
            Event::Text(s) => out.push(&s, &active),
            Event::SoftBreak => out.push(" ", &active),
            Event::HardBreak => out.push("\n", &active),
            Event::Rule => {
                out.block_break();
                out.push("──────────", &[]);
            }
            _ => {}
        }
    }
    out.runs
}

/// Render Markdown into `buffer` as styled text (see [`markdown_runs`]), reusing
/// the preview's text view (so it scrolls and honours the floating-meta inset).
fn render_markdown(buffer: &gtk::TextBuffer, text: &str) {
    buffer.set_text("");
    let tag_for = |style: MdStyle| match style {
        MdStyle::H1 => tag(buffer, "md-h1", &[("weight", &700i32), ("scale", &1.6f64), ("pixels-above-lines", &10i32), ("pixels-below-lines", &4i32)]),
        MdStyle::H2 => tag(buffer, "md-h2", &[("weight", &700i32), ("scale", &1.3f64), ("pixels-above-lines", &8i32), ("pixels-below-lines", &3i32)]),
        MdStyle::H3 => tag(buffer, "md-h3", &[("weight", &700i32), ("scale", &1.1f64), ("pixels-above-lines", &6i32)]),
        MdStyle::Strong => tag(buffer, "md-strong", &[("weight", &700i32)]),
        MdStyle::Em => tag(buffer, "md-em", &[("style", &gtk::pango::Style::Italic)]),
        MdStyle::Code => tag(buffer, "md-code", &[("family", &"monospace"), ("background", &"rgba(127,127,127,0.15)")]),
        MdStyle::CodeBlock => tag(buffer, "md-codeblock", &[("family", &"monospace"), ("background", &"rgba(127,127,127,0.10)"), ("left-margin", &24i32)]),
        MdStyle::Quote => ink_tag(buffer, "md-quote", &[("style", &gtk::pango::Style::Italic), ("left-margin", &24i32)], |ink| ink.muted),
        MdStyle::Link => ink_tag(buffer, "md-link", &[("underline", &gtk::pango::Underline::Single)], |ink| ink.link),
    };
    for (s, styles) in markdown_runs(text) {
        let off = buffer.end_iter().offset();
        let mut end = buffer.end_iter();
        buffer.insert(&mut end, &s);
        let start = buffer.iter_at_offset(off);
        let end = buffer.end_iter();
        for style in styles {
            buffer.apply_tag(&tag_for(style), &start, &end);
        }
    }
}

fn set_text_margins(view: &impl IsA<gtk::TextView>) {
    let view = view.as_ref();
    view.set_top_margin(PAD);
    view.set_bottom_margin(PAD);
    view.set_left_margin(PAD);
    view.set_right_margin(PAD);
}

/// The GtkSourceView language id implied by a script's `#!` line, for files with
/// no telltale extension. Returns `None` if there's no shebang or no mapping.
#[cfg(feature = "syntax")]
fn shebang_lang(text: &str) -> Option<&'static str> {
    let line = text.lines().next()?.strip_prefix("#!")?;
    let mut toks = line.split_whitespace();
    // The interpreter is the basename of the first token, or — for `/usr/bin/env
    // python` — the basename of the token after `env`.
    let mut prog = toks.next()?.rsplit('/').next()?;
    if prog == "env" {
        prog = toks.next()?.rsplit('/').next()?;
    }
    // Strip a trailing version (python3.11 → python3) only enough to match an id.
    Some(match prog {
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" => "sh",
        "python" | "python2" | "python3" => "python3",
        "node" | "nodejs" => "js",
        "ruby" => "ruby",
        "perl" => "perl",
        "lua" => "lua",
        "php" => "php",
        "awk" | "gawk" => "awk",
        "tcl" => "tcl",
        "r" | "Rscript" => "r",
        _ => return None,
    })
}

pub fn is_textual(content_type: &str) -> bool {
    content_type.starts_with("text/")
        || content_type.ends_with("+xml")
        || content_type.ends_with("+json")
        || matches!(
            content_type,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/toml"
                | "application/x-shellscript"
                | "application/x-yaml"
        )
}

fn read_text(file: &gio::File) -> Option<String> {
    let path = file.path()?;
    let handle = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    handle.take(MAX_TEXT_BYTES).read_to_end(&mut buf).ok()?;
    let truncated = buf.len() as u64 == MAX_TEXT_BYTES;
    decode_text(buf, truncated)
}

/// Decode a file's leading bytes as strict UTF-8 (binary falls through to the icon
/// page). When the read was cut at the size cap (`truncated`), an incomplete
/// character at the very end is the cut's doing, not the file's: drop it and keep
/// the text. Invalid bytes anywhere else still reject the whole read.
fn decode_text(buf: Vec<u8>, truncated: bool) -> Option<String> {
    match String::from_utf8(buf) {
        Ok(text) => Some(text),
        Err(e) if truncated && e.utf8_error().error_len().is_none() => {
            let valid = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).ok()
        }
        Err(_) => None,
    }
}

fn add_meta_row(parent: &gtk::Box, key: &str, value: &str) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let key_label = gtk::Label::builder()
        .label(key)
        .xalign(0.0)
        .width_chars(9)
        .build();
    key_label.add_css_class("dim-label");
    let value_label = gtk::Label::builder()
        .label(value)
        .xalign(0.0)
        .wrap(true)
        // WordChar breaks over-long tokens too, so a long value can't push the
        // pane wider than a column.
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .build();
    row.append(&key_label);
    row.append(&value_label);
    parent.append(&row);
}

#[cfg(test)]
mod tests {
    use super::{decode_text, is_textual, markdown_runs, pretty_json};

    fn plain(md: &str) -> String {
        markdown_runs(md).into_iter().map(|(s, _)| s).collect()
    }

    #[test]
    fn markdown_bullets_share_a_line_with_their_text() {
        assert_eq!(plain("- a\n- b\n"), "• a\n• b");
        // Loose list: each item is a paragraph, which must start on the bullet's line.
        assert_eq!(plain("- a\n\n- b\n"), "• a\n• b");
        assert_eq!(plain("- a\n\n  more\n"), "• a\n\nmore");
        assert_eq!(plain("Intro\n\n- a\n"), "Intro\n• a");
        // An empty item leaves no bare bullet.
        assert_eq!(plain("- a\n-\n- b\n"), "• a\n• b");
    }

    #[test]
    fn markdown_blocks_are_separated() {
        assert_eq!(plain("# T\n\nBody *em*\n"), "T\n\nBody em");
    }

    #[test]
    fn text_cut_mid_character_keeps_the_text() {
        let mut bytes = b"abc".to_vec();
        bytes.extend("é".as_bytes()); // two bytes
        let cut = bytes[..4].to_vec(); // ends inside 'é'
        assert_eq!(decode_text(cut.clone(), true).as_deref(), Some("abc"));
        // Not cut by us → the file itself ends mid-character: not text.
        assert_eq!(decode_text(cut, false), None);
        // Invalid bytes before the end are binary, cut or not.
        assert_eq!(decode_text(vec![b'a', 0xff, b'b'], true), None);
        assert_eq!(decode_text("ok é".into(), false).as_deref(), Some("ok é"));
    }

    #[test]
    fn json_keeps_key_order_and_number_precision() {
        let pretty =
            pretty_json(r#"{"zeta":1,"alpha":12345678901234567890123,"pi":3.14159265358979323846}"#);
        assert_eq!(
            pretty.as_deref(),
            Some("{\n  \"zeta\": 1,\n  \"alpha\": 12345678901234567890123,\n  \"pi\": 3.14159265358979323846\n}")
        );
        assert_eq!(pretty_json("{not json"), None);
    }

    #[test]
    fn recognises_text_types() {
        assert!(is_textual("text/plain"));
        assert!(is_textual("text/markdown"));
        assert!(is_textual("application/json"));
        assert!(is_textual("image/svg+xml"));
        assert!(is_textual("application/x-yaml"));
        assert!(!is_textual("image/png"));
        assert!(!is_textual("application/octet-stream"));
    }
}
