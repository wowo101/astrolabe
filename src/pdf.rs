//! The PDF preview: every page of the document in one scrolling column, each page
//! fitted whole into the panel, with a page counter, ‹ › buttons and `ö` `ä` (sent
//! by the app), and a pinch that zooms the pages from fit to 4×.
//!
//! poppler renders on one worker thread per open document. Only pages within half a
//! panel of the view render, once the scroll has rested, nearest the panel's middle
//! first, at the width they are shown in device pixels (up to `MAX_RENDER_PX`), and draw
//! one texel per device pixel on the device grid (see `imp::PageWidget::snapshot`). A
//! pinch re-renders the pages in view when it ends. Pages more than `KEEP_PANELS`
//! panels from the view drop their renders, so memory stays bounded however long
//! the document. Dropping the document (another file, a directory) stops its worker
//! after the page it is on.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use relm4::gtk::{self, gdk, glib, graphene, prelude::*, subclass::prelude::*};

/// Space around and between pages, in px.
const GAP: i32 = 12;
/// The pinch's ceiling; its floor is the fit (1.0).
const ZOOM_MAX: f64 = 4.0;
/// The widest render, in device px. A page shown wider is scaled up from it.
const MAX_RENDER_PX: u32 = 3200;
/// The largest render, in device pixels (~61 MB of texture), for very tall pages.
const MAX_RENDER_AREA: f64 = 3200.0 * 4800.0;
/// How long the scroll must rest before the pages near the view render.
const SETTLE: Duration = Duration::from_millis(150);
/// Pages farther than this many panels from the view drop their renders.
const KEEP_PANELS: f64 = 2.0;

// ---------------------------------------------------------------------------
// Geometry (pure, tested)

/// A page of `page` points, fitted whole into `avail` px, times `zoom`.
fn fit(page: (f64, f64), avail: (f64, f64), zoom: f64) -> (i32, i32) {
    let s = (avail.0 / page.0).min(avail.1 / page.1).max(0.0) * zoom;
    (((page.0 * s).round() as i32).max(1), ((page.1 * s).round() as i32).max(1))
}

/// The width in device px to render a page shown at `shown` px on a surface of
/// `scale`: its device width, capped by `MAX_RENDER_PX` and `MAX_RENDER_AREA`. The
/// worker renders exactly this width, so a rendered page compares equal to its need.
fn render_width(shown: (i32, i32), scale: f64) -> u32 {
    let (w, h) = (shown.0.max(1) as f64, shown.1.max(1) as f64);
    let by_area = (MAX_RENDER_AREA * w / h).sqrt();
    (w * scale).ceil().min(MAX_RENDER_PX as f64).min(by_area).max(1.0) as u32
}

/// The shift, in px, that puts a point at `px` on a surface of `scale` onto the
/// nearest device pixel boundary.
fn to_grid(px: f64, scale: f64) -> f64 {
    let device = px * scale;
    (device.round() - device) / scale
}

/// Whether a page rendered `have` px wide (0 = not rendered) is too coarse for `need`.
fn too_coarse(have: u32, need: u32) -> bool {
    (have as f64) < need as f64 * 0.95
}

/// Where the pages sit in the scrolled content: a column with `GAP` around and
/// between the pages, each centred across the content's width.
#[derive(Default)]
struct Layout {
    /// Each page's top edge, in content px.
    tops: Vec<f64>,
    /// Each page's shown size, px.
    sizes: Vec<(i32, i32)>,
    /// The column's full height and the widest page.
    height: f64,
    widest: f64,
}

impl Layout {
    /// Pages of `sizes` stacked with `GAP` around and between them.
    fn new(sizes: Vec<(i32, i32)>) -> Self {
        let gap = GAP as f64;
        let mut tops = Vec::with_capacity(sizes.len());
        let mut y = gap;
        for &(_, h) in &sizes {
            tops.push(y);
            y += h as f64 + gap;
        }
        let widest = sizes.iter().map(|&(w, _)| w as f64).fold(0.0, f64::max);
        Layout { tops, sizes, height: y, widest }
    }

    fn top(&self, page: usize) -> f64 {
        self.tops[page]
    }

    fn page_height(&self, page: usize) -> f64 {
        self.sizes[page].1 as f64
    }

    /// The content's width in a viewport `vw` wide (the column is centred in it).
    fn content_width(&self, vw: f64) -> f64 {
        vw.max(self.widest + 2.0 * GAP as f64)
    }

    /// Page `i`'s left edge in content `cw` wide: the column is centred in the
    /// content and each page in the column.
    fn left(&self, i: usize, cw: f64) -> f64 {
        (cw - self.sizes[i].0 as f64) / 2.0
    }

    /// The page at content height `y`; a gap belongs half to each neighbour.
    fn page_at(&self, y: f64) -> usize {
        let half = GAP as f64 / 2.0;
        self.tops.partition_point(|&t| t - half <= y).saturating_sub(1)
    }

    /// The page the counter names for a view of `[top, top + panel]`: the first
    /// page at the top of the scroll, the last at its end, else the page showing
    /// the most of itself (the earlier on a tie), so pages smaller than the panel
    /// still count from the first to the last.
    fn current(&self, top: f64, panel: f64) -> usize {
        let last = self.tops.len().saturating_sub(1);
        let end = (self.height - panel).max(0.0);
        if top <= 0.5 {
            return 0;
        }
        if top >= end - 0.5 {
            return last;
        }
        let bottom = top + panel;
        let shown = |i: usize| (self.tops[i] + self.page_height(i)).min(bottom) - self.tops[i].max(top);
        (0..=last).fold(0, |best, i| if shown(i) > shown(best) + 0.5 { i } else { best })
    }

    /// The pages that meet `[top, bottom]`, nearest its middle first.
    fn pages_in(&self, top: f64, bottom: f64) -> Vec<usize> {
        let mid = (top + bottom) / 2.0;
        let mut pages: Vec<usize> = (0..self.tops.len())
            .filter(|&i| self.tops[i] < bottom && self.tops[i] + self.page_height(i) > top)
            .collect();
        let off = |i: usize| (self.tops[i] + self.page_height(i) / 2.0 - mid).abs();
        pages.sort_by(|&a, &b| off(a).total_cmp(&off(b)));
        pages
    }

    /// How far page `i` is from `[top, bottom]`, px (0 when they meet).
    fn distance(&self, i: usize, top: f64, bottom: f64) -> f64 {
        let (a, b) = (self.tops[i], self.tops[i] + self.page_height(i));
        (top - b).max(a - bottom).max(0.0)
    }

    /// The scroll position that puts `anchor`'s spot back under its viewport point,
    /// clamped to the content of a viewport `vw`×`vh`.
    fn scroll_for(&self, anchor: &Anchor, vw: f64, vh: f64) -> (f64, f64) {
        let page = anchor.page.min(self.tops.len().saturating_sub(1));
        let y = self.top(page) + anchor.fy * self.page_height(page) - anchor.vy;
        let cw = self.content_width(vw);
        let x = self.left(page, cw) + anchor.fx * self.sizes[page].0 as f64 - anchor.vx;
        (x.clamp(0.0, (cw - vw).max(0.0)), y.clamp(0.0, (self.height - vh).max(0.0)))
    }
}

/// A spot in the document held under a point of the viewport while the layout
/// changes: fractions down and across a page.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    page: usize,
    fy: f64,
    vy: f64,
    fx: f64,
    vx: f64,
}

// ---------------------------------------------------------------------------
// The worker

/// The worker's to-do list: (page, width px) jobs, nearest first.
#[derive(Default)]
struct Jobs {
    queue: VecDeque<(usize, u32)>,
    closed: bool,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<Jobs>,
    wake: Condvar,
}

/// The main thread's end of a worker. Dropping it stops the worker after the page
/// it is rendering.
struct DocHandle(Arc<Queue>);

impl DocHandle {
    /// Replace the queued jobs; returns the ones dropped unstarted.
    fn replace(&self, jobs: VecDeque<(usize, u32)>) -> VecDeque<(usize, u32)> {
        let old = std::mem::replace(&mut self.0.jobs.lock().unwrap().queue, jobs);
        self.0.wake.notify_one();
        old
    }
}

impl Drop for DocHandle {
    fn drop(&mut self) {
        self.0.jobs.lock().unwrap().closed = true;
        self.0.wake.notify_one();
    }
}

enum Event {
    /// The document opened: each page's size in points.
    Opened(Vec<(f64, f64)>),
    /// A render of `page`, `px` wide; `None` if poppler or cairo failed, so the
    /// page can be asked for again.
    Rendered { page: usize, px: u32, texture: Option<gdk::Texture> },
}

/// Read and open the PDF at `path`, and run `f` on it.
///
/// The bytes are read here and handed over with `new_from_data`. The crate's
/// `new_from_file` pastes the path into a `file://` URI unescaped, so a name with
/// `#`, `?` or `%` would name another file.
fn with_document<R>(path: &std::path::Path, f: impl FnOnce(&poppler::PopplerDocument) -> R) -> Option<R> {
    // poppler borrows `data` without copying it, and the crate's types don't say so:
    // `data` is declared first so it is dropped after `doc`.
    let mut data = std::fs::read(path).ok()?;
    let doc = poppler::PopplerDocument::new_from_data(&mut data, None).ok()?;
    Some(f(&doc))
}

/// Each page's size in points; a page poppler can't size gets US Letter's.
fn page_sizes(doc: &poppler::PopplerDocument) -> Vec<(f64, f64)> {
    (0..doc.get_n_pages())
        .map(|i| {
            doc.get_page(i)
                .map(|p| p.get_size())
                .filter(|&(w, h)| w > 0.0 && h > 0.0)
                .unwrap_or((612.0, 792.0))
        })
        .collect()
}

/// Render page `index` `px` wide (poppler + cairo, then a thread-safe
/// `MemoryTexture`), on a white ground: PDFs assume a white page.
fn render_page(doc: &poppler::PopplerDocument, index: usize, px: u32) -> Option<gdk::Texture> {
    use gtk::cairo;
    let page = doc.get_page(index)?;
    let (w, h) = page.get_size();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let scale = px as f64 / w;
    let (sw, sh) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, sw, sh).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint().ok()?;
        cr.scale(scale, scale);
        page.render(&cr);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    // One copy, out of the surface; the `Vec` then moves into the texture's bytes.
    let pixels = surface.data().ok()?.to_vec();
    // cairo ARGB32 is BGRA-premultiplied on little-endian (our target).
    let texture = gdk::MemoryTexture::new(
        sw,
        sh,
        gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &glib::Bytes::from_owned(pixels),
        stride,
    );
    Some(texture.upcast())
}

/// The worker: open the document, report its page sizes, then render jobs until
/// the handle drops. Returning drops `tx`, which ends the main thread's receiver.
fn worker(path: PathBuf, queue: Arc<Queue>, tx: relm4::Sender<Event>, superseded: impl Fn() -> bool) {
    let closed = || queue.jobs.lock().unwrap().closed || superseded();
    if closed() {
        return;
    }
    with_document(&path, |doc| {
        let sizes = page_sizes(doc);
        if sizes.is_empty() || closed() || tx.send(Event::Opened(sizes)).is_err() {
            return;
        }
        loop {
            let (page, px) = {
                let mut jobs = queue.jobs.lock().unwrap();
                loop {
                    if jobs.closed {
                        return;
                    }
                    if let Some(job) = jobs.queue.pop_front() {
                        break job;
                    }
                    jobs = queue.wake.wait(jobs).unwrap();
                }
            };
            let texture = render_page(doc, page, px);
            if tx.send(Event::Rendered { page, px, texture }).is_err() {
                return;
            }
        }
    });
}

/// An opened document, not yet shown. Dropping it stops its worker.
pub struct Loaded {
    sizes: Vec<(f64, f64)>,
    handle: DocHandle,
    rx: relm4::Receiver<Event>,
}

/// Open the PDF at `path` on a new worker thread and wait for its page sizes.
/// `None` if it can't be read or opened (encrypted, broken, empty), or once
/// `superseded` says nobody wants it.
pub async fn load(path: PathBuf, superseded: impl Fn() -> bool + Send + 'static) -> Option<Loaded> {
    let queue = Arc::new(Queue::default());
    let handle = DocHandle(queue.clone());
    let (tx, rx) = relm4::channel();
    std::thread::Builder::new()
        .name("pdf-render".into())
        .spawn(move || worker(path, queue, tx, superseded))
        .ok()?;
    match rx.recv().await? {
        Event::Opened(sizes) => Some(Loaded { sizes, handle, rx }),
        Event::Rendered { .. } => None,
    }
}

// ---------------------------------------------------------------------------
// The page widget

glib::wrapper! {
    /// One page: a fixed size set by the layout (never the texture's own), a white
    /// ground from CSS until its render lands, then the render scaled to fit.
    pub struct PageWidget(ObjectSubclass<imp::PageWidget>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PageWidget {
    fn new() -> Self {
        // Centred: a vertical box stretches a `Fill` child to its widest sibling.
        glib::Object::builder().property("halign", gtk::Align::Center).build()
    }

    fn set_size(&self, (w, h): (i32, i32)) {
        if self.imp().size.replace((w, h)) != (w, h) {
            self.queue_resize();
        }
    }

    fn set_texture(&self, texture: Option<gdk::Texture>) {
        self.imp().texture.replace(texture);
        self.queue_draw();
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PageWidget {
        pub size: Cell<(i32, i32)>,
        pub texture: RefCell<Option<gdk::Texture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PageWidget {
        const NAME: &'static str = "AstrolabePdfPage";
        type Type = super::PageWidget;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("pdfpage");
            klass.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for PageWidget {}

    impl WidgetImpl for PageWidget {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (w, h) = self.size.get();
            let v = if orientation == gtk::Orientation::Horizontal { w } else { h };
            (v, v, -1, -1)
        }

        /// A render made for this size is drawn one texel per device pixel, on the
        /// device pixel grid; any other (mid-pinch, before its re-render) is
        /// stretched to the page. Both as a plain texture node: GTK's scaled-texture
        /// node (any filter) measured at a fifth of the texture's sharpness at 1:1
        /// on GTK 4.24's GL renderer, and a half-pixel offset at two thirds.
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(texture) = &*self.texture.borrow() else { return };
            let obj = self.obj();
            let (w, h) = (obj.width() as f64, obj.height() as f64);
            let native = obj.native();
            let scale = native.as_ref().and_then(|n| n.surface()).map(|s| s.scale()).unwrap_or(1.0);
            let (tw, th) = (texture.width() as f64, texture.height() as f64);
            let bounds = if (tw - w * scale).abs() <= 2.0 {
                let origin = native.and_then(|n| {
                    let (tx, ty) = n.surface_transform();
                    obj.compute_point(&n, &graphene::Point::zero()).map(|p| (p.x() as f64 + tx, p.y() as f64 + ty))
                });
                let (dx, dy) = origin.map(|(x, y)| (to_grid(x, scale), to_grid(y, scale))).unwrap_or((0.0, 0.0));
                graphene::Rect::new(dx as f32, dy as f32, (tw / scale) as f32, (th / scale) as f32)
            } else {
                graphene::Rect::new(0.0, 0.0, w as f32, h as f32)
            };
            snapshot.append_texture(texture, &bounds);
        }
    }
}

// ---------------------------------------------------------------------------
// The view

/// The document on show.
struct Doc {
    /// Tells this document's renders from a previous one's.
    id: u64,
    handle: DocHandle,
    /// Each page's size in points.
    sizes: Vec<(f64, f64)>,
    pages: Vec<PageWidget>,
    /// Each page's render width in device px; 0 = none.
    rendered: Vec<u32>,
    /// The width queued or rendering for each page; 0 = none.
    requested: Vec<u32>,
    layout: Layout,
}

struct Inner {
    root: gtk::Overlay,
    scroll: gtk::ScrolledWindow,
    column: gtk::Box,
    bar: gtk::Box,
    counter: gtk::Label,
    prev: gtk::Button,
    next: gtk::Button,
    doc: RefCell<Option<Doc>>,
    next_id: Cell<u64>,
    /// 1.0 = each page fits the panel.
    zoom: Cell<f64>,
    /// A scroll position the content can't hold yet (see `scroll_to`).
    pending: Cell<Option<(f64, f64)>>,
    settle: RefCell<Option<glib::SourceId>>,
    relayout_queued: Cell<bool>,
}

/// The PDF page of the preview's stack. Clones share one view.
#[derive(Clone)]
pub struct PdfView(Rc<Inner>);

impl PdfView {
    pub fn new() -> Self {
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(GAP)
            .margin_top(GAP)
            .margin_bottom(GAP)
            .margin_start(GAP)
            .margin_end(GAP)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Start)
            .build();
        let scroll = gtk::ScrolledWindow::builder().child(&column).vexpand(true).hexpand(true).build();

        let prev = gtk::Button::from_icon_name("go-previous-symbolic");
        prev.set_tooltip_text(Some("Previous page  ö"));
        let next = gtk::Button::from_icon_name("go-next-symbolic");
        next.set_tooltip_text(Some("Next page  ä"));
        let counter = gtk::Label::new(None);
        counter.add_css_class("numeric");
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        bar.add_css_class("osd");
        bar.add_css_class("pdf-bar");
        bar.set_halign(gtk::Align::Center);
        bar.set_valign(gtk::Align::End);
        for b in [&prev, &next] {
            b.add_css_class("flat");
            b.add_css_class("circular");
            b.set_focusable(false);
        }
        bar.append(&prev);
        bar.append(&counter);
        bar.append(&next);

        let root = gtk::Overlay::new();
        root.set_child(Some(&scroll));
        root.add_overlay(&bar);

        let view = PdfView(Rc::new(Inner {
            root,
            scroll,
            column,
            bar,
            counter,
            prev,
            next,
            doc: RefCell::new(None),
            next_id: Cell::new(0),
            zoom: Cell::new(1.0),
            pending: Cell::new(None),
            settle: RefCell::new(None),
            relayout_queued: Cell::new(false),
        }));
        view.connect();
        view
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.0.root
    }

    /// Drop the document whenever `stack` shows another page than this view's.
    pub fn close_when_left(&self, stack: &gtk::Stack) {
        let (weak, root) = (self.weak(), self.0.root.clone());
        stack.connect_visible_child_notify(move |stack| {
            if stack.visible_child().as_ref() != Some(root.upcast_ref()) {
                if let Some(inner) = weak.upgrade() {
                    PdfView(inner).close();
                }
            }
        });
    }

    fn weak(&self) -> std::rc::Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    fn connect(&self) {
        let i = &self.0;
        let (hadj, vadj) = (i.scroll.hadjustment(), i.scroll.vadjustment());

        // Scrolling: the counter follows at once; renders wait for the scroll to rest.
        let weak = self.weak();
        vadj.connect_value_changed(move |_| {
            if let Some(inner) = weak.upgrade() {
                let view = PdfView(inner);
                view.update_counter();
                view.schedule_render(SETTLE);
            }
        });
        // A new panel size refits the pages, keeping the spot at the panel's middle.
        // Deferred: the notify fires inside the allocation, where a size change can
        // be dropped.
        for adj in [&hadj, &vadj] {
            let weak = self.weak();
            adj.connect_notify_local(Some("page-size"), move |_, _| {
                if let Some(inner) = weak.upgrade() {
                    PdfView(inner).queue_relayout();
                }
            });
            // The content grew: a scroll position it couldn't hold may fit now.
            // `changed` fires inside the viewport's allocation, where a new value's
            // re-allocation is dropped (the adjustment moves, the pages don't), so
            // the value is set from an idle once the allocation is done.
            let weak = self.weak();
            adj.connect_changed(move |_| {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(inner) = weak.upgrade() {
                        PdfView(inner).apply_pending();
                    }
                });
            });
        }

        // The user's own scroll wins over a position still waiting to land.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak();
        wheel.connect_scroll(move |_, _, _| {
            if let Some(inner) = weak.upgrade() {
                inner.pending.set(None);
            }
            glib::Propagation::Proceed
        });
        i.scroll.add_controller(wheel);

        for (button, delta) in [(&i.prev, -1), (&i.next, 1)] {
            let weak = self.weak();
            button.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    PdfView(inner).step(delta);
                }
            });
        }

        // Pinch: zoom from fit to `ZOOM_MAX`, holding the spot under the fingers. The
        // spot is taken once, when the pinch begins: re-reading it at every step
        // drifts wherever the scroll clamps.
        let gesture = gtk::GestureZoom::new();
        let start: Rc<Cell<(f64, Option<Anchor>)>> = Rc::new(Cell::new((1.0, None)));
        {
            let (weak, start) = (self.weak(), start.clone());
            gesture.connect_begin(move |g, _| {
                let Some(inner) = weak.upgrade() else { return };
                let view = PdfView(inner);
                let (x, y) = g.bounding_box_center().unwrap_or_else(|| view.viewport_middle());
                start.set((view.0.zoom.get(), view.anchor_at(x, y)));
            });
        }
        {
            let weak = self.weak();
            gesture.connect_scale_changed(move |_, scale| {
                let Some(inner) = weak.upgrade() else { return };
                let view = PdfView(inner);
                let (base, anchor) = start.get();
                let z = (base * scale).clamp(1.0, ZOOM_MAX);
                if (z - view.0.zoom.get()).abs() > 1e-4 {
                    view.0.zoom.set(z);
                    view.relayout(anchor);
                }
            });
        }
        {
            let weak = self.weak();
            gesture.connect_end(move |_, _| {
                if let Some(inner) = weak.upgrade() {
                    PdfView(inner).schedule_render(Duration::ZERO);
                }
            });
        }
        i.scroll.add_controller(gesture);
    }

    /// Show `loaded` from its first page, fitted, in place of any document on show.
    pub fn show(&self, loaded: Loaded) {
        self.close();
        let i = &self.0;
        let Loaded { sizes, handle, rx } = loaded;
        let n = sizes.len();
        let pages: Vec<PageWidget> = (0..n)
            .map(|_| {
                let page = PageWidget::new();
                i.column.append(&page);
                page
            })
            .collect();
        let id = i.next_id.get() + 1;
        i.next_id.set(id);
        i.zoom.set(1.0);
        i.doc.replace(Some(Doc {
            id,
            handle,
            sizes,
            pages,
            rendered: vec![0; n],
            requested: vec![0; n],
            layout: Layout::default(),
        }));
        i.bar.set_visible(n > 1);
        i.counter.set_text(&format!("1 / {n}"));
        i.prev.set_sensitive(false);
        i.next.set_sensitive(n > 1);
        self.relayout(None);
        i.scroll.hadjustment().set_value(0.0);
        i.scroll.vadjustment().set_value(0.0);

        // Renders land here until the worker stops (its document dropped).
        let weak = self.weak();
        glib::spawn_future_local(async move {
            while let Some(event) = rx.recv().await {
                let Some(inner) = weak.upgrade() else { break };
                if let Event::Rendered { page, px, texture } = event {
                    PdfView(inner).rendered(id, page, px, texture);
                }
            }
        });
        self.render_now();
    }

    /// Drop the document on show (its renders, and its worker after its current page).
    pub fn close(&self) {
        let i = &self.0;
        if let Some(source) = i.settle.take() {
            source.remove();
        }
        i.pending.set(None);
        if let Some(doc) = i.doc.take() {
            for page in &doc.pages {
                i.column.remove(page);
            }
        }
    }

    /// Jump `delta` pages from the one the counter names, to its top.
    pub fn step(&self, delta: i32) {
        let i = &self.0;
        let target = {
            let doc = i.doc.borrow();
            let Some(doc) = doc.as_ref() else { return };
            let Some(current) = self.current_page(doc) else { return };
            let last = doc.pages.len() as i64 - 1;
            let page = (current as i64 + delta as i64).clamp(0, last) as usize;
            doc.layout.top(page) - GAP as f64
        };
        i.pending.set(None);
        i.scroll.vadjustment().set_value(target.max(0.0));
    }

    /// The visible part of the content, px: the scroller less any scrollbar that
    /// takes room (with "always show scrollbars").
    fn viewport(&self) -> (f64, f64) {
        let s = &self.0.scroll;
        (s.hadjustment().page_size(), s.vadjustment().page_size())
    }

    fn viewport_middle(&self) -> (f64, f64) {
        let (w, h) = self.viewport();
        (w / 2.0, h / 2.0)
    }

    /// The page the counter names (see `Layout::current`).
    fn current_page(&self, doc: &Doc) -> Option<usize> {
        if doc.layout.tops.is_empty() {
            return None;
        }
        let vadj = self.0.scroll.vadjustment();
        Some(doc.layout.current(vadj.value(), vadj.page_size()))
    }

    /// The spot under viewport point (`vx`, `vy`) in the current layout.
    fn anchor_at(&self, vx: f64, vy: f64) -> Option<Anchor> {
        let i = &self.0;
        let doc = i.doc.borrow();
        let layout = &doc.as_ref()?.layout;
        if layout.tops.is_empty() {
            return None;
        }
        let y = i.scroll.vadjustment().value() + vy;
        let page = layout.page_at(y);
        let fy = (y - layout.top(page)) / layout.page_height(page);
        let cw = layout.content_width(self.viewport().0);
        let x = i.scroll.hadjustment().value() + vx;
        let fx = (x - layout.left(page, cw)) / layout.sizes[page].0 as f64;
        Some(Anchor { page, fy, vy, fx, vx })
    }

    /// Refit the pages to the panel at the current zoom; with an `anchor`, scroll
    /// so its spot stays under its point. Nothing happens before the panel has a size.
    fn relayout(&self, anchor: Option<Anchor>) {
        let i = &self.0;
        let (vw, vh) = self.viewport();
        let avail = (vw - 2.0 * GAP as f64, vh - 2.0 * GAP as f64);
        if avail.0 < 1.0 || avail.1 < 1.0 {
            return;
        }
        let target = {
            let mut doc = i.doc.borrow_mut();
            let Some(doc) = doc.as_mut() else { return };
            let zoom = i.zoom.get();
            let sizes: Vec<(i32, i32)> = doc.sizes.iter().map(|&s| fit(s, avail, zoom)).collect();
            for (page, &size) in doc.pages.iter().zip(&sizes) {
                page.set_size(size);
            }
            doc.layout = Layout::new(sizes);
            anchor.map(|a| doc.layout.scroll_for(&a, vw, vh))
        };
        if let Some(target) = target {
            self.scroll_to(target);
        }
        self.update_counter();
    }

    /// Relayout from an idle, once per burst, holding the spot at the panel's middle.
    fn queue_relayout(&self) {
        if self.0.relayout_queued.replace(true) {
            return;
        }
        let weak = self.weak();
        glib::idle_add_local_once(move || {
            let Some(inner) = weak.upgrade() else { return };
            inner.relayout_queued.set(false);
            let view = PdfView(inner);
            let (x, y) = view.viewport_middle();
            let anchor = view.anchor_at(x, y);
            view.relayout(anchor);
            // A document shown before its panel had a size renders now.
            let fresh = view.0.doc.borrow().as_ref().is_some_and(|d| d.rendered.iter().all(|&r| r == 0));
            view.schedule_render(if fresh { Duration::ZERO } else { SETTLE });
        });
    }

    /// Scroll to `(x, y)`. The adjustments clamp to the content's last allocated
    /// size, which lags a relayout by a frame or more; whatever they can't take yet
    /// is applied again each time the content's size changes (`apply_pending`),
    /// until it lands, the user scrolls, or another relayout replaces it.
    fn scroll_to(&self, target: (f64, f64)) {
        self.0.pending.set(Some(target));
        self.apply_pending();
    }

    fn apply_pending(&self) {
        let i = &self.0;
        let Some((x, y)) = i.pending.get() else { return };
        let (hadj, vadj) = (i.scroll.hadjustment(), i.scroll.vadjustment());
        hadj.set_value(x);
        vadj.set_value(y);
        if (hadj.value() - x).abs() < 0.5 && (vadj.value() - y).abs() < 0.5 {
            i.pending.set(None);
        }
    }

    fn update_counter(&self) {
        let i = &self.0;
        let doc = i.doc.borrow();
        let Some(doc) = doc.as_ref() else { return };
        let Some(current) = self.current_page(doc) else { return };
        let n = doc.pages.len();
        i.counter.set_text(&format!("{} / {}", current + 1, n));
        i.prev.set_sensitive(current > 0);
        i.next.set_sensitive(current + 1 < n);
    }

    /// Run `render_now` after `delay`, restarting any wait already running.
    fn schedule_render(&self, delay: Duration) {
        if let Some(source) = self.0.settle.take() {
            source.remove();
        }
        let weak = self.weak();
        let source = glib::timeout_add_local_once(delay, move || {
            if let Some(inner) = weak.upgrade() {
                inner.settle.take();
                PdfView(inner).render_now();
            }
        });
        self.0.settle.replace(Some(source));
    }

    /// The device pixels per px of the window's surface (fractional on Wayland).
    fn device_scale(&self) -> f64 {
        let scroll = &self.0.scroll;
        scroll
            .native()
            .and_then(|n| n.surface())
            .map(|s| s.scale())
            .unwrap_or_else(|| scroll.scale_factor() as f64)
    }

    /// Queue the pages within half a panel of the view that lack a sharp enough
    /// render, nearest the middle first, and drop the renders of pages far away.
    fn render_now(&self) {
        let i = &self.0;
        let scale = self.device_scale();
        let mut doc = i.doc.borrow_mut();
        let Some(doc) = doc.as_mut() else { return };
        if doc.layout.tops.is_empty() {
            return;
        }
        let vadj = i.scroll.vadjustment();
        let (top, panel) = (vadj.value(), vadj.page_size().max(1.0));
        let bottom = top + panel;

        // Jobs still queued may not be wanted any more; forget them first.
        for (page, px) in doc.handle.replace(VecDeque::new()) {
            if doc.requested[page] == px {
                doc.requested[page] = 0;
            }
        }
        let mut jobs = VecDeque::new();
        for page in doc.layout.pages_in(top - panel / 2.0, bottom + panel / 2.0) {
            let need = render_width(doc.layout.sizes[page], scale);
            let have = if doc.requested[page] > 0 { doc.requested[page] } else { doc.rendered[page] };
            // Too coarse, or far finer than shown (after a zoom out): memory back.
            if too_coarse(have, need) || have > 2 * need {
                doc.requested[page] = need;
                jobs.push_back((page, need));
            }
        }
        doc.handle.replace(jobs);

        let keep = KEEP_PANELS * panel;
        for page in 0..doc.pages.len() {
            if doc.rendered[page] > 0 && doc.layout.distance(page, top, bottom) > keep {
                doc.pages[page].set_texture(None);
                doc.rendered[page] = 0;
            }
        }
    }

    /// A render landed: show it, unless it belongs to a document no longer shown.
    fn rendered(&self, id: u64, page: usize, px: u32, texture: Option<gdk::Texture>) {
        let mut doc = self.0.doc.borrow_mut();
        let Some(doc) = doc.as_mut().filter(|d| d.id == id) else { return };
        if doc.requested[page] == px {
            doc.requested[page] = 0;
        }
        let Some(texture) = texture else { return };
        doc.pages[page].set_texture(Some(texture));
        doc.rendered[page] = px;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use relm4::gtk::gsk;
    use std::time::Instant;

    #[test]
    fn a_page_fits_whole_then_zooms() {
        // A4 portrait in a tall narrow panel: width limits.
        assert_eq!(fit((595.0, 842.0), (300.0, 900.0), 1.0), (300, 425));
        // In a wide panel: height limits.
        assert_eq!(fit((595.0, 842.0), (1000.0, 842.0), 1.0), (595, 842));
        assert_eq!(fit((595.0, 842.0), (1000.0, 842.0), 2.0), (1190, 1684));
    }

    #[test]
    fn the_grid_shift_lands_on_a_device_pixel() {
        for (px, scale) in [(51.0, 1.5), (12.0, 1.5), (7.3, 1.25), (100.0, 1.0), (33.0, 2.0)] {
            let device = (px + to_grid(px, scale)) * scale;
            assert!((device - device.round()).abs() < 1e-9, "{px} at {scale} lands on {device}");
            assert!(to_grid(px, scale).abs() * scale <= 0.5);
        }
        assert_eq!(to_grid(51.0, 1.5), 0.5 / 1.5);
    }

    #[test]
    fn render_width_follows_the_device_and_caps() {
        assert_eq!(render_width((400, 566), 1.0), 400);
        assert_eq!(render_width((400, 566), 1.5), 600);
        assert_eq!(render_width((3000, 4243), 2.0), MAX_RENDER_PX);
        // A very tall page is capped by area: 3200 wide would be 3200×32000.
        let w = render_width((1600, 16000), 2.0);
        assert!((w as f64 * w as f64 * 10.0) <= MAX_RENDER_AREA * 1.001, "{w}");
        assert!(!too_coarse(render_width((400, 566), 2.0), render_width((400, 566), 2.0)));
        assert!(too_coarse(0, 1));
        assert!(too_coarse(400, 800));
    }

    fn three_pages() -> Layout {
        Layout::new(vec![(100, 200), (100, 200), (300, 100)])
    }

    #[test]
    fn layout_stacks_pages_with_gaps() {
        let l = three_pages();
        assert_eq!(l.tops, vec![12.0, 224.0, 436.0]);
        assert_eq!(l.height, 548.0);
        assert_eq!(l.content_width(200.0), 324.0);
        assert_eq!(l.content_width(500.0), 500.0);
        assert_eq!(l.left(0, 324.0), 112.0);
    }

    #[test]
    fn the_counter_reaches_every_page_however_small() {
        // Ten slides, two and a half to a panel.
        let l = Layout::new(vec![(300, 150); 10]);
        let end = l.height - 400.0;
        assert_eq!(l.current(0.0, 400.0), 0);
        assert_eq!(l.current(end, 400.0), 9);
        // A page's top at the panel's top: that page, the first of two shown whole.
        assert_eq!(l.current(l.top(3) - GAP as f64, 400.0), 3);
        // Mostly page 4 in view.
        assert_eq!(l.current(l.top(4) - 20.0, 400.0), 4);
        // A page taller than the panel: the one filling it.
        let tall = Layout::new(vec![(300, 1000); 3]);
        assert_eq!(tall.current(tall.top(1) + 300.0, 400.0), 1);
    }

    #[test]
    fn a_gap_belongs_half_to_each_page() {
        let l = three_pages();
        assert_eq!(l.page_at(0.0), 0);
        assert_eq!(l.page_at(217.0), 0);
        assert_eq!(l.page_at(219.0), 1);
        assert_eq!(l.page_at(10_000.0), 2);
    }

    #[test]
    fn pages_in_view_come_nearest_first() {
        let l = three_pages();
        // View centred on page 1's middle reaching into both neighbours.
        assert_eq!(l.pages_in(150.0, 498.0), vec![1, 2, 0]);
        assert_eq!(l.pages_in(225.0, 420.0), vec![1]);
        assert_eq!(l.distance(2, 0.0, 200.0), 236.0);
        assert_eq!(l.distance(0, 0.0, 200.0), 0.0);
    }

    #[test]
    fn an_anchor_keeps_its_spot_across_a_zoom() {
        let before = Layout::new(vec![(100, 200); 4]);
        // The spot 50 px into page 2, at viewport y 80.
        let anchor = Anchor { page: 2, fy: 0.25, vy: 80.0, fx: 0.5, vx: 60.0 };
        let (_, y) = before.scroll_for(&anchor, 124.0, 224.0);
        assert_eq!(y, before.top(2) + 50.0 - 80.0);
        // Doubled: the spot is now 100 px into the page, still under y 80.
        let after = Layout::new(vec![(200, 400); 4]);
        let (_, y) = after.scroll_for(&anchor, 124.0, 224.0);
        assert_eq!(y, after.top(2) + 100.0 - 80.0);
        // Across, the spot is a fraction of the page: a quarter in, at viewport x
        // 60. Zoomed past a 300 px panel, the page's left edge is at 12.
        let quarter = Anchor { fx: 0.25, ..anchor };
        let wide = Layout::new(vec![(400, 800); 4]);
        assert_eq!(wide.scroll_for(&quarter, 300.0, 224.0).0, 12.0 + 100.0 - 60.0);
        // Near the end the scroll clamps to the content.
        let last = Anchor { page: 3, fy: 1.0, vy: 0.0, fx: 0.0, vx: 0.0 };
        assert_eq!(after.scroll_for(&last, 124.0, 224.0).1, after.height - 224.0);
    }

    /// A PDF of `n` blank A4 pages, page 2 landscape.
    fn a4_pages(n: usize) -> Vec<u8> {
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", i + 3)).collect();
        let mut pdf = format!(
            "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [{}] /Count {n} >> endobj\n",
            kids.join(" ")
        );
        for i in 0..n {
            let size = if i == 1 { "842 595" } else { "595 842" };
            pdf += &format!("{} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 {size}] >> endobj\n", i + 3);
        }
        pdf += "trailer << /Root 1 0 R >>\n%%EOF\n";
        pdf.into_bytes()
    }

    /// Run the main loop until `done` holds, or panic with `what` after 5 s.
    fn pump_until(what: &str, done: impl Fn() -> bool) {
        let ctx = glib::MainContext::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            while ctx.iteration(false) {}
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The view in a real window: the layout model matches GTK's allocation, the
    /// pages near the view render at their device width and far ones drop their
    /// renders, `step` lands on a page's top, and a zoom keeps the spot it anchors.
    /// `gtk4-broadwayd :9 &` then `env GDK_BACKEND=broadway BROADWAY_DISPLAY=:9
    /// cargo test --features pdf -- --ignored pdf_view_in_a_window`.
    #[test]
    #[ignore = "needs a Broadway display"]
    fn pdf_view_in_a_window() {
        assert_eq!(std::env::var("GDK_BACKEND").as_deref(), Ok("broadway"), "stay off the desktop");
        gtk::init().unwrap();
        let path = std::env::temp_dir().join(format!("astrolabe-pdfview-{}.pdf", std::process::id()));
        std::fs::write(&path, a4_pages(12)).unwrap();
        let view = PdfView::new();
        let window = gtk::Window::builder().default_width(600).default_height(800).child(view.widget()).build();
        window.present();
        let loaded = glib::MainContext::default().block_on(load(path.clone(), || false)).expect("opens");
        std::fs::remove_file(&path).unwrap();
        view.show(loaded);
        let i = view.0.clone();
        let doc = || std::cell::Ref::map(i.doc.borrow(), |d| d.as_ref().unwrap());

        // Layout: each page fits the panel's height and sits where the model says.
        pump_until("a layout", || !doc().layout.tops.is_empty() && i.column.width() > 0);
        pump_until("the allocation to catch up", || {
            let d = doc();
            d.pages[11].compute_bounds(&i.column).is_some_and(|b| b.y() as f64 + GAP as f64 == d.layout.top(11))
        });
        {
            let d = doc();
            assert_eq!(d.layout.sizes[0].1 as f64, view.viewport().1 - 2.0 * GAP as f64, "page 1 fills the panel's height");
            assert!(d.layout.sizes[1].0 > d.layout.sizes[0].0, "page 2 is landscape");
            // Bounds are relative to the column's box, which starts inside its margin.
            let column_w = i.column.width() as f64;
            assert_eq!(column_w, d.layout.widest, "the column is as wide as its widest page");
            for (n, page) in d.pages.iter().enumerate() {
                let b = page.compute_bounds(&i.column).unwrap();
                let (w, h) = d.layout.sizes[n];
                let got = (b.x() as f64, b.y() as f64 + GAP as f64, b.width() as i32, b.height() as i32);
                assert_eq!(got, ((column_w - w as f64) / 2.0, d.layout.top(n), w, h), "page {n}");
            }
        }
        assert_eq!(i.counter.text(), "1 / 12");

        // Renders: page 1 and its neighbour within half a panel; nothing farther.
        let scale = view.device_scale();
        pump_until("pages 1–2 to render", || doc().rendered[..2].iter().all(|&r| r > 0));
        {
            let d = doc();
            for n in 0..2 {
                assert_eq!(d.rendered[n], render_width(d.layout.sizes[n], scale), "page {n}'s render width");
                let t = d.pages[n].imp().texture.borrow().as_ref().map(|t| t.width() as u32);
                assert_eq!(t, Some(d.rendered[n]), "page {n}'s texture");
            }
            assert!(d.rendered[3..].iter().all(|&r| r == 0), "far pages rendered: {:?}", d.rendered);
            // Page 1 draws as a plain texture node, one texel per device pixel.
            let snap = gtk::Snapshot::new();
            d.pages[0].imp().snapshot(&snap);
            let node = snap.to_node().expect("page 1 draws");
            assert_eq!(node.node_type(), gsk::RenderNodeType::TextureNode, "page 1 draws as {:?}", node.node_type());
            let shown = node.bounds().width() as f64 * scale;
            assert!((shown - d.rendered[0] as f64).abs() < 0.01, "{} texels over {shown} device px", d.rendered[0]);
        }

        // Paging: `]` lands on page 2's top; eight more reach page 10, whose
        // render comes in while pages 1–2, now far away, drop theirs.
        view.step(1);
        assert_eq!(i.scroll.vadjustment().value(), doc().layout.top(1) - GAP as f64);
        assert_eq!(i.counter.text(), "2 / 12");
        view.step(8);
        assert_eq!(i.counter.text(), "10 / 12");
        pump_until("page 10 to render", || doc().rendered[9] > 0);
        {
            let d = doc();
            assert_eq!(&d.rendered[..2], &[0, 0], "far pages kept their renders");
            assert!(d.pages[0].imp().texture.borrow().is_none());
        }
        view.step(-20);
        assert_eq!(i.counter.text(), "1 / 12");
        view.step(4);

        // Zoom: the spot under a point stays under it as the pages double. The spot
        // is measured from GTK's allocation and scroll, as a fraction of its page.
        let (vx, vy) = (200.0, 300.0);
        // The allocation follows the scroll at the next frame; measure after two.
        let frames = || {
            let clock = i.scroll.frame_clock().unwrap();
            let start = clock.frame_counter();
            pump_until("two frames", || {
                i.scroll.queue_allocate();
                clock.frame_counter() >= start + 2
            });
        };
        let spot = |page: usize| {
            frames();
            let widget = doc().pages[page].clone();
            let p = i.scroll.compute_point(&widget, &graphene::Point::new(vx as f32, vy as f32)).unwrap();
            (p.x() as f64 / widget.width() as f64, p.y() as f64 / widget.height() as f64)
        };
        let before = view.anchor_at(vx, vy).unwrap();
        let (fx0, fy0) = spot(before.page);
        i.zoom.set(2.0);
        view.relayout(Some(before));
        pump_until("the zoomed allocation", || {
            let d = doc();
            d.pages[11].compute_bounds(&i.column).is_some_and(|b| b.y() as f64 + GAP as f64 == d.layout.top(11))
        });
        pump_until("the pending scroll to settle", || i.pending.get().is_none());
        let (fx1, fy1) = spot(before.page);
        let (w, h) = doc().layout.sizes[before.page];
        assert!(((fx1 - fx0) * w as f64).abs() < 1.0, "spot drifted {} px across the page", (fx1 - fx0) * w as f64);
        assert!(((fy1 - fy0) * h as f64).abs() < 1.0, "spot drifted {} px down the page", (fy1 - fy0) * h as f64);

        // `]` reaches the last page.
        view.step(20);
        assert_eq!(i.counter.text(), "12 / 12");

        // Scrollbars that take room ("always show"): fitted pages fit what's left.
        i.zoom.set(1.0);
        i.scroll.set_overlay_scrolling(false);
        pump_until("a refit to the narrower view", || {
            let h = i.scroll.hadjustment();
            h.page_size() < i.scroll.width() as f64 && h.upper() <= h.page_size() + 0.5
        });

        view.close();
        assert_eq!(i.column.first_child(), None);
    }

    /// A two-page PDF: 200×100 pt, then 100×300 pt.
    const TWO_PAGES: &[u8] = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >> endobj
4 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 300] >> endobj
trailer << /Root 1 0 R >>
%%EOF
";

    /// File names carry URI-reserved characters (`#`, `%`, `?`) and non-ASCII;
    /// each must still reach poppler as the same file. Every page sizes and renders
    /// at the width asked.
    #[test]
    fn pdf_opens_whatever_its_name_and_renders_each_page() {
        let dir = std::env::temp_dir().join(format!("astrolabe-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let failed: Vec<_> = ["plain.pdf", "issue #2.pdf", "100%25 sure.pdf", "what?.pdf", "Anna’s （x）.pdf"]
            .into_iter()
            .filter(|name| {
                let path = dir.join(name);
                std::fs::write(&path, TWO_PAGES).unwrap();
                let got = with_document(&path, |doc| {
                    let dims = |i| render_page(doc, i, 400).map(|t| (t.width(), t.height()));
                    (page_sizes(doc), dims(0), dims(1))
                });
                got != Some((vec![(200.0, 100.0), (100.0, 300.0)], Some((400, 200)), Some((400, 1200))))
            })
            .collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(failed.is_empty(), "did not open or render: {failed:?}");
    }
}
