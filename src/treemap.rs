//! Treemap view (the `treemap` feature) — the "insight" faculty (DESIGN.md P7).
//!
//! A zoomable, single-level map: it shows **one directory's children** (area ∝
//! disk usage), named in the header above. Clicking a child directory zooms in
//! (it becomes the framed dir); clicking the header (or empty space) goes up a
//! level. The browser carries the deeper hierarchy, so the map stays one level
//! deep instead of nesting many — the standard zoomable-treemap interaction. The
//! map is synced to the browser selection.
//!
//! **Zoom is animated** on single-level parent↔child moves, as a *two-layer
//! camera*: the child's children (the "subject") and the parent level (the
//! "context") share one camera that maps the child's cell ↔ the whole viewport.
//! On zoom-in the subject emerges from the child's cell and expands to fill while
//! the context scales up around it and fades; zoom-out is the mirror.
//!
//! **Rendering is GPU-composited.** During a transition each layer's squarified
//! layout is *constant* — only a uniform affine transform and a global opacity
//! change per frame. So we render each layer **once** into a cached `gsk`
//! render node (via this widget's `snapshot`) and per frame only push a transform
//! plus opacity around the cached node. Static (non-animating) frames likewise
//! cache the cell layer as a render node (`base_cache`) and, on hover, composite
//! it and redraw only the one hovered cell — so hovering a large directory doesn't
//! re-run cairo over every cell. Driven by `adw::TimedAnimation`.
//!
//! Directory sizes are cached so re-walking as you navigate stays cheap.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lru::LruCache;
use relm4::adw;
use relm4::adw::prelude::AnimationExt;
use relm4::gtk::subclass::prelude::*;
use relm4::gtk::{self, cairo, gdk, gio, glib, graphene, gsk, prelude::*};

/// Zoom duration — a deliberate but quick reshape. Tune here.
const ZOOM_MS: u32 = 200;

/// Upper bound on the directory-size cache, in entries. The walk records **every**
/// descendant directory (so drilling in is instant), so an unbounded walk of a huge
/// tree — worst case `/` — would cache every directory on the disk for the whole
/// session. LRU-evicting past this caps that at a few tens of MB; an evicted directory
/// is simply re-walked on revisit (the live render never reads the cache — see
/// `show_computing` — so eviction can't drop a cell mid-walk). ~2^18 ≈ 260k dirs.
const SIZE_CACHE_CAP: usize = 1 << 18;

#[derive(Clone)]
struct Node {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: f64,
    /// Direct `(files, subdirs)` count for a directory cell's label (`None` for
    /// files, or until [`fill_counts`] populates it). Shown after the size when the
    /// cell is rendered — both, so a GB-sized folder of subdirs doesn't read "0 files".
    entry_counts: Option<(usize, usize)>,
}

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// A squarified layout: each node's index paired with its rect. Shared (Rc) so
/// drawing and hit-testing reuse one computation.
type Layout = Rc<Vec<(usize, Rect)>>;

impl Rect {
    fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// An in-flight zoom. Each layer is rasterised **once** into a GPU `gdk::Texture`
/// (text-free — labels would distort under the scale and aren't legible mid-
/// flight anyway); per frame only the camera transform (derived from `t` +
/// `focal`/`inner`) and the opacity change, so frames are pure textured-quad
/// composites. `context` is the parent level, `subject` is the child's children;
/// `focal` is the child's cell rect (in widget coords) the camera maps to/from
/// the full viewport. `w`/`h` are the widget size the textures were built for.
struct Anim {
    context_tex: Option<gdk::Texture>,
    subject_tex: Option<gdk::Texture>,
    inner: Rect,
    focal: Rect,
    w: f64,
    h: f64,
    zoom_in: bool,
    t: f64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MapArea {
        /// The settled level's children (drawn when not animating).
        pub(super) nodes: RefCell<Vec<Node>>,
        /// Path highlighted by hover (map or browser).
        pub(super) hover: RefCell<Option<PathBuf>>,
        /// The hovered path resolved to its index in `nodes`, recomputed only when
        /// the hover or the nodes change — so the per-frame draw looks the hovered
        /// cell up by cheap index equality, not an O(n) `PathBuf` compare per frame.
        pub(super) hover_index: Cell<Option<usize>>,
        /// A multi-selection (P6): these cells are highlighted, the rest dimmed.
        pub(super) selection: RefCell<HashSet<PathBuf>>,
        /// Overlay label (e.g. "3 items · 12 MB") shown when a selection is active.
        pub(super) overlay: RefCell<Option<String>>,
        /// A sizing walk is in flight: overlay a "Computing…" badge **on top of** the
        /// (progressively refining) cells until it settles. Unlike a whole-pane
        /// message this doesn't replace the map — the cells keep growing beneath it.
        pub(super) computing: Cell<bool>,
        /// Radius of the map's bottom corners (matches the window's rounding).
        pub(super) corner_radius: Cell<f64>,
        /// Cached squarified layout for the current nodes at a given size — shared
        /// by drawing and hit-testing, recomputed only when nodes or size change.
        pub(super) layout_cache: RefCell<Option<(f64, f64, Layout)>>,
        /// Cached render node for the static cell layer (everything *except* the
        /// hover highlight), keyed by size. Re-rendering every cell with cairo per
        /// frame is expensive for a directory of thousands; a hover changes only one
        /// cell, so we composite this cached layer and redraw just the hovered cell
        /// on top. Invalidated whenever nodes / selection / overlay / message change.
        pub(super) base_cache: RefCell<Option<(f64, f64, gsk::RenderNode)>>,
        /// Active zoom transition, if any.
        pub(super) anim: RefCell<Option<Anim>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MapArea {
        const NAME: &'static str = "SeMapArea";
        type Type = super::MapArea;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for MapArea {}

    impl WidgetImpl for MapArea {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let w = obj.width() as f64;
            let h = obj.height() as f64;
            if w <= 1.0 || h <= 1.0 {
                return;
            }

            // Round the bottom corners to match the window (the map sits at the
            // window's bottom edge). Clip the GSK content so cells/animation honour it.
            // With the favourites rail (console feature) the rail owns the window's
            // bottom-left, so the map only meets the window edge at the bottom-right —
            // round just that corner; without the rail the map spans the full bottom.
            let radius = self.corner_radius.get();
            let clipped = radius > 0.0;
            if clipped {
                let r = radius as f32;
                let bl = if cfg!(feature = "console") { 0.0 } else { r };
                let rrect = gsk::RoundedRect::new(
                    graphene::Rect::new(0.0, 0.0, w as f32, h as f32),
                    graphene::Size::new(0.0, 0.0), // top-left
                    graphene::Size::new(0.0, 0.0), // top-right
                    graphene::Size::new(r, r),     // bottom-right
                    graphene::Size::new(bl, bl),   // bottom-left
                );
                snapshot.push_rounded_clip(&rrect);
            }

            let computing = self.computing.get();
            if let Some(a) = self.anim.borrow().as_ref() {
                render_transition(snapshot, a);
            } else {
                let nodes = self.nodes.borrow();
                let layout = obj.layout(w, h);
                let selection = self.selection.borrow();
                let overlay = self.overlay.borrow();

                // Composite the cached static layer (rebuilt only when it changed),
                // then draw just the hovered cell on top — so a hover doesn't repaint
                // every cell (the cost that lagged the pointer on large directories).
                let cached = self
                    .base_cache
                    .borrow()
                    .as_ref()
                    .filter(|(cw, ch, _)| *cw == w && *ch == h)
                    .map(|(_, _, node)| node.clone());
                let base = match cached {
                    Some(node) => Some(node),
                    None => {
                        let snap = gtk::Snapshot::new();
                        render_static(&snap, &nodes, &layout, &selection, overlay.as_deref(), w, h);
                        let node = snap.to_node();
                        if let Some(node) = &node {
                            *self.base_cache.borrow_mut() = Some((w, h, node.clone()));
                        }
                        node
                    }
                };
                if let Some(base) = &base {
                    snapshot.append_node(base);
                }

                // Genuinely empty directory (no entries at all) → the placeholder text
                // — but not while a walk is still filling the map in (the "Computing…"
                // badge says so instead; "Empty" would misread). A directory that holds
                // only empty subfolders / zero-byte files is *not* here: it renders
                // hatched placeholder cells (see `empty_placeholder_nodes`), so this is
                // the one case where "empty" is literally true. Drawn here, not in the
                // cached base, so the badge/placeholder swap needn't rebuild the cells.
                if nodes.is_empty() && !computing {
                    let cr =
                        snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32));
                    centered_dim_text(&cr, "Empty folder", w, h);
                }

                // The hovered cell is looked up by its cached node index (resolved
                // when the hover/nodes changed), so this is a cheap index compare
                // per frame rather than an O(n) path compare.
                if let Some(i) = self.hover_index.get() {
                    if let Some(node) = nodes.get(i) {
                        if !selection.contains(&node.path) {
                            if let Some((_, r)) = layout.iter().find(|(j, _)| *j == i) {
                                draw_hover_cell(snapshot, node, *r);
                            }
                        }
                    }
                }
            }

            // The "Computing…" badge rides on top of the cells (and the zoom), so the
            // map keeps refining visibly beneath it until the walk settles.
            if computing {
                render_computing_badge(snapshot, w, h);
            }

            if clipped {
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    /// GSK-snapshot drawing surface for the map (a custom widget so we can cache
    /// render nodes and GPU-composite the zoom).
    pub struct MapArea(ObjectSubclass<imp::MapArea>) @extends gtk::Widget;
}

impl MapArea {
    fn new() -> Self {
        glib::Object::new()
    }

    /// Drop the cached static-layer render node. Call from every mutation of state
    /// the base layer draws (nodes / selection / overlay / message) so the cache
    /// can't go stale; hover is *not* in the base, so it must not call this.
    fn invalidate_base(&self) {
        *self.imp().base_cache.borrow_mut() = None;
    }

    fn set_nodes(&self, nodes: Vec<Node>) {
        *self.imp().nodes.borrow_mut() = nodes;
        *self.imp().layout_cache.borrow_mut() = None; // nodes changed → relayout
        self.invalidate_base();
        self.resolve_hover_index(); // the hovered path may map to a new index (or none)
        self.queue_draw();
    }

    /// Recompute the cached `nodes` index of the hovered path. Called whenever the
    /// hover or the node set changes; keeps the per-frame draw an index lookup.
    fn resolve_hover_index(&self) {
        let imp = self.imp();
        let index = imp.hover.borrow().as_ref().and_then(|hp| {
            imp.nodes.borrow().iter().position(|n| n.path == *hp)
        });
        imp.hover_index.set(index);
    }

    fn nodes_snapshot(&self) -> Vec<Node> {
        self.imp().nodes.borrow().clone()
    }

    /// Squarified layout for the current nodes at `w`×`h`, memoised — drawing and
    /// hit-testing share it instead of each re-running the layout per event.
    fn layout(&self, w: f64, h: f64) -> Layout {
        if let Some((cw, ch, layout)) = self.imp().layout_cache.borrow().as_ref() {
            if *cw == w && *ch == h {
                return layout.clone();
            }
        }
        let layout = Rc::new(node_layout(&self.imp().nodes.borrow(), children_rect(w, h)));
        *self.imp().layout_cache.borrow_mut() = Some((w, h, layout.clone()));
        layout
    }

    /// Index of the cell at widget point (`x`, `y`), via the cached layout.
    fn cell_at(&self, x: f64, y: f64) -> Option<usize> {
        let (w, h) = (self.width() as f64, self.height() as f64);
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        self.layout(w, h)
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(i, _)| *i)
    }

    /// Toggle the "Computing…" badge (drawn over the cells while a sizing walk runs).
    /// The badge and the `computing`-gated "Empty" placeholder live outside the cached
    /// base layer (like hover), so a redraw suffices — no base rebuild.
    fn set_computing(&self, on: bool) {
        if self.imp().computing.replace(on) != on {
            self.queue_draw();
        }
    }

    fn set_corner_radius(&self, radius: f64) {
        self.imp().corner_radius.set(radius);
        self.queue_draw();
    }

    /// Update hover; returns whether it changed (so the caller can notify).
    fn set_hover(&self, path: Option<PathBuf>) -> bool {
        let changed = *self.imp().hover.borrow() != path;
        if changed {
            *self.imp().hover.borrow_mut() = path;
            self.resolve_hover_index(); // resolve once per change, not per frame
            self.queue_draw();
        }
        changed
    }

    fn set_selection(&self, paths: Vec<PathBuf>, overlay: Option<String>) {
        // A multi-selection is a settled-state highlight: cancel any in-flight
        // zoom so it renders immediately (the transition draw ignores the set,
        // which otherwise made the highlight/overlay appear late on a fast click).
        if !paths.is_empty() {
            *self.imp().anim.borrow_mut() = None;
        }
        *self.imp().selection.borrow_mut() = paths.into_iter().collect();
        *self.imp().overlay.borrow_mut() = overlay;
        self.invalidate_base(); // selection/overlay are in the base
        self.queue_draw();
    }

    fn start_anim(&self, a: Anim) {
        *self.imp().anim.borrow_mut() = Some(a);
        self.queue_draw();
    }

    fn set_anim_t(&self, t: f64) {
        if let Some(a) = self.imp().anim.borrow_mut().as_mut() {
            a.t = t;
        }
        self.queue_draw();
    }

    fn clear_anim(&self) {
        *self.imp().anim.borrow_mut() = None;
        self.queue_draw();
    }
}

pub struct Treemap {
    /// The drawing area and its seam header — handed to the app via `take_parts`
    /// (the header goes in the always-visible seam bar, the area in the collapsible
    /// pane). The component drives them directly.
    area: MapArea,
    header: gtk::Label,
    /// The framed (current) directory.
    current: Rc<RefCell<Option<PathBuf>>>,
    /// Reusable driver for the zoom (replayed per transition).
    animation: adw::TimedAnimation,
    /// Recursive size per directory, **LRU-bounded** (`SIZE_CACHE_CAP`) so an unbounded
    /// walk of a huge tree can't grow it without limit. Reads (rendering a level) and
    /// writes (a completed subtree) both refresh recency, so the directories around
    /// where you're navigating stay cached.
    sizes: Rc<RefCell<LruCache<PathBuf, u64>>>,
    /// Per-directory **direct `(files, subdirs)` count** (the cell's "N files · M
    /// folders" label), memoised so repeated shows / revisits don't re-scan.
    /// Populated lazily in [`fill_counts`].
    counts: Rc<RefCell<HashMap<PathBuf, (usize, usize)>>>,
    /// Bumped on every `show`; a background sizing job whose generation no longer
    /// matches has been superseded — its result is discarded and its (now unbounded)
    /// walk is cancelled mid-flight. An atomic so the worker thread can see the bump.
    generation: Arc<AtomicU64>,
    /// The directory currently being sized off-thread — so a re-entrant `show` for the
    /// same dir doesn't spawn a second walk. Distinct from the widget's `computing`
    /// badge flag (`MapArea::set_computing`): this is *which dir*, that is *show the
    /// badge*; they're set and cleared together but named apart so they can't be
    /// confused at a call site.
    sizing: Rc<RefCell<Option<PathBuf>>>,
    /// The seam header is **pinned** to a file/selection subject (name + size/count)
    /// rather than the framed directory — set when a file or multi-selection is the
    /// current subject, so the dir-tracking writes (`frame_label`, `show`, and the
    /// async `du` completion) don't clobber it. Cleared by [`unpin_header`].
    pinned: Rc<Cell<bool>>,
}

impl Treemap {
    /// `on_activate(path, is_dir)`: a child rectangle (drill in) or the frame
    /// itself (`path` == the current dir → the app treats it as "go up").
    /// `on_hover(path)`: the child under the pointer (cross-modal highlight).
    pub fn new(
        on_activate: impl Fn(PathBuf, bool) + 'static,
        on_hover: impl Fn(Option<PathBuf>) + 'static,
    ) -> Self {
        let area = MapArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.add_css_class("treemap");
        area.set_corner_radius(window_corner_radius());

        // Warm the render-to-texture pipeline at realize: the *first* render_texture
        // in the process pays a one-time ~80ms GPU/shader warmup, which would
        // otherwise land on the first zoom. Do it once here instead.
        area.connect_realize(|area| {
            if let Some(renderer) = area.native().and_then(|n| n.renderer()) {
                let snapshot = gtk::Snapshot::new();
                let dummy = graphene::Rect::new(0.0, 0.0, 1.0, 1.0);
                snapshot.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.0), &dummy);
                if let Some(node) = snapshot.to_node() {
                    let _ = renderer.render_texture(&node, Some(&dummy));
                }
            }
        });

        let current: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        // Shared so both the map (cell clicks / frame-gap) and the header (a
        // reliable "go up" target — the frame border is too thin to hit) can fire.
        let on_activate = std::rc::Rc::new(on_activate);

        // The zoom driver: an eased 0→1 value sets `t` and redraws each frame; on
        // completion the transition is cleared and the static level shows.
        let target = adw::CallbackAnimationTarget::new({
            let area = area.clone();
            move |v| area.set_anim_t(v)
        });
        let animation = adw::TimedAnimation::builder()
            .widget(&area)
            .value_from(0.0)
            .value_to(1.0)
            .duration(ZOOM_MS)
            // Ease-in-out spreads the motion across the whole duration (ease-out
            // front-loads it, which reads as a jump at short durations).
            .easing(adw::Easing::EaseInOutCubic)
            .target(&target)
            .build();
        animation.connect_done({
            let area = area.clone();
            move |_| area.clear_anim()
        });

        // Hover: brighten the cell under the pointer and report it to the app (the
        // cross-modal highlight). The cell's name/size/file-count live *in* the cell.
        {
            let area_ref = area.clone();
            let on_hover = std::rc::Rc::new(on_hover);
            let motion = gtk::EventControllerMotion::new();
            {
                let area_ref = area_ref.clone();
                let on_hover = on_hover.clone();
                motion.connect_motion(move |_, x, y| {
                    let new = area_ref
                        .cell_at(x, y)
                        .map(|i| area_ref.imp().nodes.borrow()[i].path.clone());
                    if area_ref.set_hover(new.clone()) {
                        on_hover(new);
                    }
                });
            }
            {
                let area_ref = area_ref.clone();
                let on_hover = on_hover.clone();
                motion.connect_leave(move |_| {
                    if area_ref.set_hover(None) {
                        on_hover(None);
                    }
                });
            }
            area.add_controller(motion);
        }

        {
            let current = current.clone();
            let area_ref = area.clone();
            let on_activate = on_activate.clone();
            let click = gtk::GestureClick::new();
            click.connect_pressed(move |_, _, x, y| {
                match area_ref.cell_at(x, y) {
                    // A child rectangle → drill into it.
                    Some(i) => {
                        let (path, is_dir) = {
                            let nodes = area_ref.imp().nodes.borrow();
                            (nodes[i].path.clone(), nodes[i].is_dir)
                        };
                        on_activate(path, is_dir);
                    }
                    // The frame (gaps) → go up a level.
                    None => {
                        if let Some(dir) = current.borrow().clone() {
                            on_activate(dir, true);
                        }
                    }
                }
            });
            area.add_controller(click);
        }

        // The framed directory's name + size live in the seam chrome above the map.
        let header = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        header.add_css_class("treemap-header");

        // Clicking the header ascends a level (the frame's go-up affordance, but
        // a real target) — `on_activate(current, true)` is the app's "go up".
        {
            let current = current.clone();
            let on_activate = on_activate.clone();
            let click = gtk::GestureClick::new();
            click.connect_pressed(move |_, _, _, _| {
                if let Some(dir) = current.borrow().clone() {
                    on_activate(dir, true);
                }
            });
            header.add_controller(click);
        }

        // `header` and `area` aren't wrapped in a container here — the app hosts them
        // (header in the seam bar, area in the collapsible pane) via `take_parts`.
        Treemap {
            area,
            header,
            current,
            animation,
            sizes: Rc::new(RefCell::new(LruCache::new(
                NonZeroUsize::new(SIZE_CACHE_CAP).expect("cap is non-zero"),
            ))),
            counts: Rc::new(RefCell::new(HashMap::new())),
            generation: Arc::new(AtomicU64::new(0)),
            sizing: Rc::new(RefCell::new(None)),
            pinned: Rc::new(Cell::new(false)),
        }
    }

    /// Pin the seam header to a **single file** subject — its name + size — so the bar
    /// headers the preview (and reads as a status line when collapsed) instead of the
    /// framed directory. Suppresses the dir-tracking writes until [`unpin_header`].
    pub fn set_header_file(&self, name: &str, size: u64) {
        self.pinned.set(true);
        set_header_markup(&self.header, name, &crate::util::format_size(size));
    }

    /// Pin the seam header to a **multi-selection** subject — "N items" + total size.
    pub fn set_header_summary(&self, count: usize, total: u64) {
        self.pinned.set(true);
        let items = if count == 1 { "1 item".to_string() } else { format!("{count} items") };
        set_header_markup(&self.header, &items, &crate::util::format_size(total));
    }

    /// Release the header back to tracking the framed directory (the map is the subject
    /// again — a directory selection or a deselect). The next dir write repaints it.
    pub fn unpin_header(&self) {
        self.pinned.set(false);
    }

    /// Hand out the header label and the map area, so the app can host the **header
    /// in an always-visible seam bar** (with the collapse toggle) and the **area in
    /// the collapsible pane**. The component keeps driving them via
    /// `self.header`/`self.area`. Call once, at layout time.
    pub fn take_parts(&self) -> (gtk::Label, gtk::Widget) {
        (self.header.clone(), self.area.clone().upcast())
    }

    /// Update just the seam header (name + cached size if known) without laying out
    /// the area — used while the map is collapsed, so the chrome still tracks the
    /// current directory.
    pub fn frame_label(&self, dir: &Path) {
        // Framing a *different* directory (a collapsed-map navigation) supersedes any
        // in-flight walk — its refine loop would otherwise keep overwriting this seam
        // header with the old dir's name/size for the whole (now unbounded) walk.
        // Collapsing *on the same dir* leaves the walk running (re-expanding wants it).
        if self.current.borrow().as_deref() != Some(dir) {
            self.generation.fetch_add(1, Ordering::Relaxed);
            *self.sizing.borrow_mut() = None;
            self.area.set_computing(false);
        }
        let (children, missing) = build_children(dir, &mut self.sizes.borrow_mut());
        let total: u64 = children.iter().map(|n| n.size as u64).sum();
        if !self.pinned.get() {
            // Collapsed header: sum the cached children — a lower bound (`~`) while any
            // are unsized, "…" when nothing is known yet.
            write_running_header(&self.header, dir, total, !missing.is_empty());
        }
        *self.current.borrow_mut() = Some(dir.to_path_buf());
    }

    /// Highlight the cell for `path` (driven by a hover in the browser).
    pub fn set_hover(&self, path: Option<PathBuf>) {
        self.area.set_hover(path);
    }

    /// Highlight a multi-selection set (the rest dims) with an overlay label;
    /// pass an empty set to clear.
    pub fn set_selection(&self, paths: Vec<PathBuf>, overlay: Option<String>) {
        // A selection is a settled-state highlight: stop the zoom timeline too
        // (the MapArea drops the Anim, but the adw animation keeps ticking otherwise).
        if !paths.is_empty() {
            self.animation.pause();
        }
        self.area.set_selection(paths, overlay);
    }

    /// Frame `dir` and show its children. If every child directory's recursive
    /// size is already cached, render immediately (with the zoom animation for a
    /// single-level move). Otherwise show "Computing…" and walk the missing sizes
    /// **off the main thread**, rendering once they arrive.
    pub fn show(&self, dir: &Path) {
        // Already walking exactly this dir: a re-entrant `show` (a single drill
        // fires several) would otherwise bump the generation and restart the walk.
        // Let the in-flight job keep refining.
        if self.sizing.borrow().as_deref() == Some(dir) {
            return;
        }
        // Supersede any in-flight sizing job (we're showing something new): its
        // worker sees the bump and cancels its walk, and its refine loop stops.
        self.generation.fetch_add(1, Ordering::Relaxed);

        let (mut children, missing) = build_children(dir, &mut self.sizes.borrow_mut());
        if missing.is_empty() {
            // Every size known; if none carries any bytes, show the (equal-area,
            // hatched) structure rather than a misleading "Empty".
            if children.is_empty() {
                children = empty_placeholder_nodes(dir);
            }
            fill_counts(&mut children, &self.counts);
            self.show_ready(dir, children);
        } else {
            self.show_computing(dir, children, missing);
        }
    }

    /// Render `dir` with its (fully-sized) `children`, animating a single-level
    /// parent/child move from the previously-framed dir.
    fn show_ready(&self, dir: &Path, children: Vec<Node>) {
        *self.sizing.borrow_mut() = None; // settled render, nothing in flight here
        self.area.set_computing(false); // a fully-cached frame carries no badge
        let old_dir = self.current.borrow().clone();
        let old_nodes = self.area.nodes_snapshot();
        let total: u64 = children.iter().map(|n| n.size as u64).sum();
        if !self.pinned.get() {
            write_header(&self.header, dir, Some(total), false);
        }

        // Re-entrant / live-refresh call for the dir we already frame: a single
        // drill fires several selection updates (go_to *and* the column's
        // selection echo both refresh the map), so a later same-dir call must
        // refresh the cells without clobbering an in-flight zoom.
        if old_dir.as_deref() == Some(dir) {
            if self.area.imp().anim.borrow().is_none() {
                self.area.set_nodes(children);
            }
            return;
        }

        // Classify the move against the previously-framed directory, and (if it's
        // a single-level zoom) build the transition's cached layer textures. Needs
        // the GSK renderer (available once realized) to rasterise to GPU textures.
        let (w, h) = (self.area.width() as f64, self.area.height() as f64);
        let renderer = self.area.native().and_then(|n| n.renderer());
        let transition = match (&old_dir, renderer) {
            (Some(old), Some(renderer)) if w > 1.0 && h > 1.0 && dir.parent() == Some(old.as_path()) => {
                build_anim(true, &old_nodes, &children, dir, &renderer, w, h)
            }
            (Some(old), Some(renderer)) if w > 1.0 && h > 1.0 && old.parent() == Some(dir) => {
                build_anim(false, &children, &old_nodes, old, &renderer, w, h)
            }
            _ => None,
        };

        self.area.set_nodes(children);
        *self.current.borrow_mut() = Some(dir.to_path_buf());

        match transition {
            Some(a) => {
                self.area.start_anim(a);
                self.animation.reset();
                self.animation.play();
            }
            None => self.area.clear_anim(),
        }
    }

    /// Frame `dir` but some child-directory sizes aren't cached yet: show what's
    /// already known immediately with a "Computing…" badge over it, then walk each
    /// remaining child's subtree **fully** (no time budget) off the main thread,
    /// **refining the map as each one lands** until every child is exact. `initial`
    /// is the already-cached children (rendered now); `missing` is what to walk.
    fn show_computing(&self, dir: &Path, mut initial: Vec<Node>, missing: Vec<PathBuf>) {
        let gen = self.generation.load(Ordering::Relaxed);
        let dir = dir.to_path_buf();
        *self.current.borrow_mut() = Some(dir.clone());
        *self.sizing.borrow_mut() = Some(dir.clone());

        // Render whatever is already cached right away (maybe nothing), badge on top.
        // `nodes` is the growing render list — the refine loop appends each walked child
        // to it directly rather than re-deriving from the cache, so the live map never
        // depends on a cache entry surviving (LRU eviction only costs a future re-walk).
        fill_counts(&mut initial, &self.counts);
        let seed_total: u64 = initial.iter().map(|n| n.size as u64).sum();
        if !self.pinned.get() {
            write_running_header(&self.header, &dir, seed_total, true);
        }
        self.area.clear_anim();
        self.area.set_nodes(initial.clone());
        self.area.set_computing(true);

        let mut nodes = initial;
        let sizes = self.sizes.clone();
        let counts = self.counts.clone();
        let area = self.area.clone();
        let header = self.header.clone();
        let generation = self.generation.clone();
        let sizing = self.sizing.clone();
        let pinned = self.pinned.clone();
        glib::spawn_future_local(async move {
            let n = missing.len();
            for (i, child) in missing.into_iter().enumerate() {
                // A newer frame took over → stop refining and let its walk run.
                if generation.load(Ordering::Relaxed) != gen {
                    return;
                }
                let gen_worker = generation.clone();
                let child_walk = child.clone();
                // Walk this child's whole subtree off-thread (unbounded), but bail the
                // moment a newer `show` supersedes us — an unbounded walk of a huge
                // tree must not pin a worker thread after we've navigated away.
                let (size, sub, done) = gio::spawn_blocking(move || {
                    let mut sub = HashMap::new();
                    let (size, done) = walk_sizes(&child_walk, &mut sub, &|| {
                        gen_worker.load(Ordering::Relaxed) != gen
                    });
                    (size, sub, done)
                })
                .await
                .unwrap_or((0, HashMap::new(), false));

                // Cache the fully-walked subtree (LRU-bounded) even if we've been
                // superseded since — it spares the next visit a re-walk. walk_sizes only
                // records *complete* subtrees, so this never caches a partial total.
                {
                    let mut cache = sizes.borrow_mut();
                    for (path, total) in sub {
                        cache.put(path, total);
                    }
                }
                if generation.load(Ordering::Relaxed) != gen {
                    return; // superseded — a newer frame owns the badge/render
                }
                if !done {
                    // Not superseded yet the walk didn't finish → the worker failed
                    // (a `spawn_blocking` join error). We still own this frame, so clear
                    // the badge rather than leave it stuck; the dir stays re-walkable.
                    *sizing.borrow_mut() = None;
                    area.set_computing(false);
                    return;
                }

                // Refine: append the just-finished child (a zero-byte subtree is dropped,
                // matching `build_children`) and re-render from our own node list. The
                // last child completes the walk → exact total, badge off.
                if size > 0 {
                    let mut node = Node {
                        name: name_of(&child),
                        path: child,
                        is_dir: true,
                        size: size as f64,
                        entry_counts: None,
                    };
                    fill_counts(std::slice::from_mut(&mut node), &counts);
                    nodes.push(node);
                }
                let last = i + 1 == n;
                if last && nodes.is_empty() {
                    // The whole directory settled with no disk usage — only empty
                    // folders / zero-byte files. Show that structure (equal-area,
                    // hatched) rather than "Empty".
                    nodes = empty_placeholder_nodes(&dir);
                    fill_counts(&mut nodes, &counts);
                }
                let total: u64 = nodes.iter().map(|node| node.size as u64).sum();
                if !pinned.get() {
                    write_running_header(&header, &dir, total, !last);
                }
                area.set_nodes(nodes.clone());
                if last {
                    *sizing.borrow_mut() = None;
                    area.set_computing(false);
                }
            }
        });
    }
}

/// Name in full shade; size (or "…" while computing) in the toned-down cell shade.
/// `partial` prefixes the size with `~` when the total is still a lower bound (a walk
/// in flight), so an approximate root-level total reads as approximate rather than exact.
fn write_header(header: &gtk::Label, dir: &Path, total: Option<u64>, partial: bool) {
    let size = match total {
        Some(t) => {
            let prefix = if partial { "~" } else { "" };
            format!("{prefix}{}", crate::util::format_size(t))
        }
        None => "…".to_string(),
    };
    set_header_markup(header, &name_of(dir), &size);
}

/// Write the seam header for a **running total** while a walk refines the map: the
/// summed cells so far, marked `~` when `approx` (children still pending). The single
/// place the "nothing counted yet" rule lives — an approximate zero shows "…", not a
/// bogus "~0 B", so the three refine call sites (`frame_label`, the seed render, each
/// refine step) can't drift on that edge.
fn write_running_header(header: &gtk::Label, dir: &Path, total: u64, approx: bool) {
    let shown = (total > 0 || !approx).then_some(total);
    write_header(header, dir, shown, approx);
}

/// Paint the seam header: `name` in full shade, `detail` (a size or count) toned down.
/// Shared by the directory tracking (`write_header`) and the pinned file/selection
/// subjects (`set_header_file`/`set_header_summary`).
fn set_header_markup(header: &gtk::Label, name: &str, detail: &str) {
    header.set_markup(&format!(
        "{}  <span alpha=\"55%\">{}</span>",
        glib::markup_escape_text(name),
        glib::markup_escape_text(detail),
    ));
}

/// Annotate each **directory** node with its direct `(files, subdirs)` count (the
/// cell's "N files · M folders" label), memoised in `cache` so repeated shows and
/// revisits don't re-scan. Files keep `None`. Runs only for the rendered level (not
/// the collapsed `frame_label` path), so the per-child `read_dir` cost stays off the
/// cheap path.
fn fill_counts(nodes: &mut [Node], cache: &Rc<RefCell<HashMap<PathBuf, (usize, usize)>>>) {
    let mut cache = cache.borrow_mut();
    for node in nodes.iter_mut().filter(|n| n.is_dir) {
        let counts = *cache
            .entry(node.path.clone())
            .or_insert_with(|| count_dir_entries(&node.path));
        node.entry_counts = Some(counts);
    }
}

/// Count a directory's *direct* children, split into files and sub-directories
/// (cheap, non-recursive). An unreadable dir reads as empty.
fn count_dir_entries(dir: &Path) -> (usize, usize) {
    let mut files = 0;
    let mut dirs = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(ft) if ft.is_dir() => dirs += 1,
                Ok(_) => files += 1,
                Err(_) => {}
            }
        }
    }
    (files, dirs)
}

/// Build a transition: locate the focal cell and rasterise both layers (text-
/// free) into GPU textures, once.
fn build_anim(
    zoom_in: bool,
    context: &[Node],
    subject: &[Node],
    focal_path: &Path,
    renderer: &gsk::Renderer,
    w: f64,
    h: f64,
) -> Option<Anim> {
    let inner = children_rect(w, h);
    let context_layout = node_layout(context, inner);
    let focal = context_layout
        .iter()
        .find(|(i, _)| context[*i].path == focal_path)
        .map(|(_, r)| *r)?;
    let subject_layout = node_layout(subject, inner);
    Some(Anim {
        context_tex: cells_texture(renderer, context, &context_layout, w, h),
        subject_tex: cells_texture(renderer, subject, &subject_layout, w, h),
        inner,
        focal,
        w,
        h,
        zoom_in,
        t: 0.0,
    })
}

/// Rasterise a layer's squarified cells (fills + borders only — **no text**, so
/// it scales cleanly and builds cheaply) into a GPU texture.
fn cells_texture(
    renderer: &gsk::Renderer,
    nodes: &[Node],
    layout: &[(usize, Rect)],
    w: f64,
    h: f64,
) -> Option<gdk::Texture> {
    let snapshot = gtk::Snapshot::new();
    // GPU-native quads (no cairo bitmap → render_texture has nothing to upload):
    // a dark base rect per cell with the fill inset 1px gives the cell border.
    let border = gdk::RGBA::new(0.0, 0.0, 0.0, 0.5);
    for (i, r) in layout {
        // Match the settled cell's colour (empties wash pale) so a zoom doesn't
        // colour-pop on settle; the hatch is text-like detail we skip in the texture.
        let base = color_for(&nodes[*i]);
        let (red, green, blue) = if is_empty_cell(&nodes[*i]) { empty_wash(base) } else { base };
        snapshot.append_color(&border, &graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32));
        if r.w > 2.0 && r.h > 2.0 {
            let fill = gdk::RGBA::new(red as f32, green as f32, blue as f32, 1.0);
            snapshot.append_color(
                &fill,
                &graphene::Rect::new(
                    (r.x + 1.0) as f32,
                    (r.y + 1.0) as f32,
                    (r.w - 2.0) as f32,
                    (r.h - 2.0) as f32,
                ),
            );
        }
    }
    let node = snapshot.to_node()?;
    Some(renderer.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32))))
}

/// Render the static cell layer — every cell in its settled state (selected /
/// dimmed / normal), plus the selection-summary overlay. The hover highlight is
/// *not* here: it's drawn separately (see `draw_hover_cell`) so this layer can be
/// cached and a hover needn't repaint every cell.
fn render_static(
    snapshot: &gtk::Snapshot,
    nodes: &[Node],
    layout: &[(usize, Rect)],
    selection: &HashSet<PathBuf>,
    overlay: Option<&str>,
    w: f64,
    h: f64,
) {
    // Nothing to map: an empty directory. The "Empty" placeholder is drawn by the
    // caller (so it can be suppressed while a walk is still filling the map in).
    if nodes.is_empty() {
        return;
    }

    let cr = snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32));
    set_cell_font(&cr);
    let has_selection = !selection.is_empty();
    for (i, r) in layout {
        let node = &nodes[*i];
        let state = if selection.contains(&node.path) {
            CellState::Selected
        } else if has_selection {
            CellState::Dimmed
        } else {
            CellState::Normal
        };
        draw_cell(&cr, node, *r, state);
    }

    // Selection summary overlay ("N items · size") in a pill near the bottom.
    if let Some(text) = overlay {
        draw_overlay(&cr, text, w, h);
    }
}

/// Draw a single cell in its hovered state, on top of the cached static layer.
fn draw_hover_cell(snapshot: &gtk::Snapshot, node: &Node, r: Rect) {
    // A little padding so the 2px hover border isn't clipped at the cell edge.
    let pad = 2.0;
    let bounds = graphene::Rect::new(
        (r.x - pad) as f32,
        (r.y - pad) as f32,
        (r.w + 2.0 * pad) as f32,
        (r.h + 2.0 * pad) as f32,
    );
    let cr = snapshot.append_cairo(&bounds);
    set_cell_font(&cr);
    draw_cell(&cr, node, r, CellState::Hovered);
}

/// A small dark pill with `text`, horizontally centred and anchored near the top edge
/// (`Anchor::Top`, a status badge) or the bottom (`Anchor::Bottom`, the selection
/// overlay). A no-op when the pane is too small to hold the pill, so it never overflows.
fn draw_pill(cr: &cairo::Context, text: &str, font_size: f64, w: f64, h: f64, anchor: Anchor) {
    cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(font_size);
    let Ok(ext) = cr.text_extents(text) else {
        return;
    };
    let pad = 8.0;
    let bw = ext.width() + 2.0 * pad;
    let bh = ext.height() + 2.0 * pad;
    if w < bw || h < bh {
        return; // pane too small for the pill — skip rather than overflow it
    }
    let bx = (w - bw) / 2.0;
    let by = match anchor {
        Anchor::Top => 12.0_f64.min(h - bh),
        Anchor::Bottom => h - bh - 10.0,
    };
    cr.rectangle(bx, by, bw, bh);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
    let _ = cr.fill();
    cr.set_source_rgba(0.95, 0.95, 0.95, 0.95);
    cr.move_to(bx + pad - ext.x_bearing(), by + pad - ext.y_bearing());
    let _ = cr.show_text(text);
}

#[derive(Clone, Copy)]
enum Anchor {
    Top,
    Bottom,
}

/// The selection-summary pill ("N items · size"), near the bottom of the map.
fn draw_overlay(cr: &cairo::Context, text: &str, w: f64, h: f64) {
    draw_pill(cr, text, 13.0, w, h, Anchor::Bottom);
}

/// The "Computing…" badge near the top-centre, drawn over the (refining) map so the
/// walk's progress stays visible beneath it (parked at the top to clear the cells).
fn render_computing_badge(snapshot: &gtk::Snapshot, w: f64, h: f64) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32));
    draw_pill(&cr, "Computing…", 12.0, w, h, Anchor::Top);
}

/// Dim text centred in the pane — the "Empty" / "Computing…" placeholder look.
fn centered_dim_text(cr: &cairo::Context, msg: &str, w: f64, h: f64) {
    cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(13.0);
    cr.set_source_rgba(0.9, 0.9, 0.9, 0.4);
    if let Ok(ext) = cr.text_extents(msg) {
        cr.move_to((w - ext.width()) / 2.0, h / 2.0);
        let _ = cr.show_text(msg);
    }
}

/// Transition draw: a single affine + opacity per layer, parameterised by
/// `s` = subject-expansion (1 = subject fills viewport, 0 = collapsed into the
/// focal cell). Both layers share the focal↔viewport camera, so they stay
/// registered while the context scales+fades around the subject.
fn render_transition(snapshot: &gtk::Snapshot, a: &Anim) {
    let s = if a.zoom_in { a.t } else { 1.0 - a.t };
    let (inner, focal) = (a.inner, a.focal);
    let bounds = graphene::Rect::new(0.0, 0.0, a.w as f32, a.h as f32);

    // Context (parent level): camera lerp(identity → focal-fills-viewport); fades
    // out. Subject (child's children): the inverse camera — compressed into the
    // focal cell at s=0, filling at s=1; fades in. Both share the camera so they
    // stay registered at the focal cell.
    if let Some(tex) = &a.context_tex {
        draw_layer(snapshot, tex, &bounds, layer_transform(s, inner, focal, false), 1.0 - s);
    }
    if let Some(tex) = &a.subject_tex {
        draw_layer(snapshot, tex, &bounds, layer_transform(s, inner, focal, true), s);
    }
}

/// Composite one cached layer texture under a (scale, translate) affine + opacity.
fn draw_layer(
    snapshot: &gtk::Snapshot,
    tex: &gdk::Texture,
    bounds: &graphene::Rect,
    (sx, sy, tx, ty): (f64, f64, f64, f64),
    opacity: f64,
) {
    snapshot.save();
    snapshot.translate(&graphene::Point::new(tx as f32, ty as f32));
    snapshot.scale(sx as f32, sy as f32);
    snapshot.push_opacity(opacity);
    snapshot.append_texture(tex, bounds);
    snapshot.pop();
    snapshot.restore();
}

/// The per-frame affine for one camera layer, `s` = subject-expansion (1 = full,
/// 0 = collapsed into the focal cell). `subject` selects the child layer (grows
/// from the focal cell) vs. the context layer (zooms so the focal cell fills).
fn layer_transform(s: f64, inner: Rect, focal: Rect, subject: bool) -> (f64, f64, f64, f64) {
    let kx = focal.w / inner.w;
    let ky = focal.h / inner.h;
    let (sx, tx) = camera_axis(s, kx, inner.x, focal.x, subject);
    let (sy, ty) = camera_axis(s, ky, inner.y, focal.y, subject);
    (sx, sy, tx, ty)
}

/// One axis of the camera affine → (scale, translate).
fn camera_axis(s: f64, k: f64, inner_o: f64, focal_o: f64, subject: bool) -> (f64, f64) {
    if subject {
        ((1.0 - s) * k + s, (1.0 - s) * (focal_o - k * inner_o))
    } else {
        ((1.0 - s) + s / k, s * (inner_o - focal_o / k))
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The window's corner radius for rounding the map's bottom corners: read niri's
/// `geometry-corner-radius` if present, else 12px (GTK4/Adwaita isn't readily
/// queryable, and 12 matches its default closely enough).
fn window_corner_radius() -> f64 {
    const FALLBACK: f64 = 12.0;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|c| c.join("niri").join("config.kdl"));
    let Some(path) = config else {
        return FALLBACK;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return FALLBACK;
    };
    // First `geometry-corner-radius <n> ...` wins (best-effort; rules can vary).
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("geometry-corner-radius"))
        .filter_map(|rest| rest.split_whitespace().next())
        .find_map(|tok| tok.parse::<f64>().ok())
        .filter(|r| *r >= 0.0)
        .unwrap_or(FALLBACK)
}

/// Build the child cells for `dir` from **already-cached** directory sizes. Files are
/// sized cheaply from metadata. Returns `(nodes, missing)`: the cells it could build
/// now, and the child directories whose recursive size isn't cached yet — the caller
/// renders `nodes` immediately and walks `missing` off-thread. Takes `&mut` because a
/// cache hit refreshes the entry's LRU recency (rendering a level keeps its children
/// hot). An unreadable `dir` yields both empty.
fn build_children(
    dir: &Path,
    sizes: &mut LruCache<PathBuf, u64>,
) -> (Vec<Node>, Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (Vec::new(), Vec::new());
    };
    let mut nodes = Vec::new();
    let mut missing = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let is_dir = file_type.is_dir();
        let path = entry.path();
        let size = if is_dir {
            match sizes.get(&path) {
                Some(&cached) => cached,
                None => {
                    missing.push(path);
                    continue;
                }
            }
        } else {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        };
        if size == 0 {
            continue;
        }
        nodes.push(Node {
            name: entry.file_name().to_string_lossy().into_owned(),
            path,
            is_dir,
            size: size as f64,
            entry_counts: None, // filled in by `fill_counts` for the rendered level
        });
    }
    (nodes, missing)
}

/// One placeholder cell per entry for a directory whose children carry **no** disk
/// usage — it holds only empty subfolders and/or zero-byte files. `build_children`
/// drops every zero-size entry, so such a directory yields an *empty* node list and
/// would otherwise render the bare "Empty" text — misreading a folder-of-folders as
/// nothing. These cells (size 0) let the map show the *structure* it can't size:
/// laid out equal-area (see [`node_layout`]) and hatched (see [`draw_cell`]). Returns
/// empty for a **genuinely** empty (or unreadable) directory — the one case where the
/// "Empty" placeholder is true.
fn empty_placeholder_nodes(dir: &Path) -> Vec<Node> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut nodes = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        nodes.push(Node {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path(),
            is_dir: file_type.is_dir(),
            size: 0.0,
            entry_counts: None,
        });
    }
    nodes
}

/// The standard Linux pseudo-filesystem mount points — never real storage, slow to
/// walk (`/proc`, `/sys` are huge), and `/proc` reports fake sizes. Excluded from
/// the disk-usage walk. (Real mounts like a separate `/home` are *not* here, so
/// they're still counted — only virtual filesystems are dropped.)
fn is_pseudo_fs(path: &Path) -> bool {
    matches!(path.to_str(), Some("/proc" | "/sys" | "/dev" | "/run"))
}

/// Recursive disk usage of `root`, **walked all the way down** (no time budget),
/// recording **every** directory's total in `out` so one walk populates the whole
/// subtree cache; skips symlinks (loop-safe). Returns `(total, complete)`: `complete`
/// is false only if `cancelled()` cut the walk short — a newer frame superseded it.
/// Pure + `Send` — runs on a worker thread; the caller supplies a cheap `cancelled`
/// (an atomic generation compare) so an unbounded walk can abandon a subtree the
/// instant the user navigates away rather than pinning the thread to completion.
///
/// A directory's size is cached in `out` **only when its subtree fully completed**,
/// so a cancelled (partial) total never poisons the cache — a later visit re-walks
/// it, and any descendant subtree that *did* finish stays cached.
///
/// Reflects **real storage**, two corrections:
/// - **Allocated size, not apparent.** We sum `blocks * 512` (what each file
///   actually occupies), not `len()` (the reported `st_size`). Sparse files and
///   especially `/proc` entries (e.g. `/proc/kcore` *reports* ~128 TB but allocates
///   nothing) otherwise swamp the map with space that doesn't exist.
/// - **Skip pseudo-filesystems** (see `is_pseudo_fs`) — virtual, not storage, and
///   the slow part of a root-level walk.
fn walk_sizes(
    root: &Path,
    out: &mut HashMap<PathBuf, u64>,
    cancelled: &dyn Fn() -> bool,
) -> (u64, bool) {
    if is_pseudo_fs(root) {
        out.insert(root.to_path_buf(), 0);
        return (0, true);
    }
    let mut total = 0u64;
    let mut complete = true;
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            if cancelled() {
                complete = false;
                break;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                let (sub, sub_complete) = walk_sizes(&entry.path(), out, cancelled);
                total += sub;
                complete &= sub_complete;
            } else if let Ok(meta) = entry.metadata() {
                total += meta.blocks() * 512;
            }
        }
    }
    // Cache only an authoritative (fully-walked) total.
    if complete {
        out.insert(root.to_path_buf(), total);
    }
    (total, complete)
}

/// The children area — the cells fill the whole drawing area.
fn children_rect(w: f64, h: f64) -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        w,
        h,
    }
}

fn set_cell_font(cr: &cairo::Context) {
    cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(11.0);
}

/// How a cell renders, resolved once per cell from hover + multi-selection.
#[derive(Clone, Copy, PartialEq)]
enum CellState {
    Normal,
    Hovered,
    /// In the active multi-selection (highlighted with an accent ring).
    Selected,
    /// Not in the active multi-selection (receded so the set stands out).
    Dimmed,
}

/// A placeholder cell for an entry with **no disk usage** — an empty folder or a
/// zero-byte file. These exist only when a whole directory carries no size (see
/// [`empty_placeholder_nodes`] and [`node_layout`]'s equal-area fallback); a sized
/// map never contains a zero-size cell, so a zero size unambiguously marks the cell
/// as one to draw with the "empty" convention (pale wash + hatch).
fn is_empty_cell(node: &Node) -> bool {
    node.size == 0.0
}

/// The base colour for an empty cell: a pale wash of its hue, distinctly lighter than
/// any sized cell — so the equal-area empty layout reads as "nothing to size" before
/// the hatch even registers. Keeps a little hue so adjacent empty folders still differ.
fn empty_wash((r, g, b): (f64, f64, f64)) -> (f64, f64, f64) {
    let wash = |c: f64| c * 0.35 + 0.62;
    (wash(r), wash(g), wash(b))
}

/// Faint 45° hatching clipped to a cell — the "empty" texture (cf. the blank-swatch
/// diagonal in vector editors). Subtle by design: it should whisper "no contents",
/// not fight the pale wash it sits on.
fn draw_empty_hatch(cr: &cairo::Context, r: Rect) {
    cr.save().ok();
    cr.rectangle(r.x, r.y, r.w, r.h);
    cr.clip();
    cr.set_line_width(1.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.12); // faint darker stripes over the pale wash
    // Lines of slope +1 (x − y = k), stepped so they evenly cover the cell.
    let gap = 9.0;
    let mut k = r.x - (r.y + r.h);
    let kmax = r.x + r.w - r.y;
    while k <= kmax {
        cr.move_to(k + r.y, r.y);
        cr.line_to(k + r.y + r.h, r.y + r.h);
        k += gap;
    }
    cr.stroke().ok();
    cr.restore().ok();
}

/// Draw one cell (fill + border + name/size label) into `r`. Used for the static
/// (settled) map; animation layers are built from GSK color nodes (text-free).
fn draw_cell(cr: &cairo::Context, node: &Node, r: Rect, state: CellState) {
    let empty = is_empty_cell(node);
    let (mut red, mut green, mut blue) =
        if empty { empty_wash(color_for(node)) } else { color_for(node) };
    match state {
        CellState::Dimmed => {
            red *= 0.4;
            green *= 0.4;
            blue *= 0.4;
        }
        CellState::Hovered | CellState::Selected => {
            red = (red + 0.16).min(1.0);
            green = (green + 0.16).min(1.0);
            blue = (blue + 0.16).min(1.0);
        }
        CellState::Normal => {}
    }
    cr.rectangle(r.x, r.y, r.w, r.h);
    cr.set_source_rgb(red, green, blue);
    let _ = cr.fill_preserve();
    match state {
        CellState::Selected => {
            cr.set_source_rgba(0.36, 0.60, 1.0, 0.95); // accent ring marks the set
            cr.set_line_width(2.0);
        }
        CellState::Hovered => {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.8);
            cr.set_line_width(2.0);
        }
        CellState::Normal | CellState::Dimmed => {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
            cr.set_line_width(1.0);
        }
    }
    let _ = cr.stroke();

    // Empty cells (no disk usage) get the 45° hatch over the pale wash — the map's
    // "no contents" texture, so an equal-area cell reads as empty rather than sized.
    if empty {
        draw_empty_hatch(cr, r);
    }

    // Label ink. A sized cell is a mid-tone, so near-white text reads well; an empty
    // cell's pale wash washes near-white out (every channel ≥ 0.62), so the name/size
    // would be illegible. Pick the ink by the cell's *actual* luminance instead — dark
    // grey on the pale wash, flipping back to light if a dimmed selection darkens it.
    let ink = if empty {
        let lum = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
        if lum > 0.6 { (0.15, 0.15, 0.15) } else { (0.97, 0.97, 0.97) }
    } else {
        (0.97, 0.97, 0.97)
    };

    // Directory marker: a "›" in the top-right corner (drillable — same affordance
    // as the browser rows). Files get nothing; the absence is the signal. Shown
    // even on cells too small for a name.
    if node.is_dir && r.w > 14.0 && r.h > 12.0 {
        cr.save().ok();
        cr.rectangle(r.x, r.y, r.w, r.h);
        cr.clip();
        cr.set_source_rgba(ink.0, ink.1, ink.2, 0.9);
        if let Ok(ext) = cr.text_extents("›") {
            cr.move_to(r.x + r.w - ext.width() - 5.0, r.y + 12.0);
            let _ = cr.show_text("›");
        }
        cr.restore().ok();
    }

    if r.w > 30.0 && r.h > 14.0 {
        cr.save().ok();
        // Reserve room on the right for the directory chevron so the name doesn't
        // run under it.
        let text_w = if node.is_dir { (r.w - 16.0).max(0.0) } else { r.w };
        cr.rectangle(r.x, r.y, text_w, r.h);
        cr.clip();
        cr.set_source_rgb(ink.0, ink.1, ink.2);
        cr.move_to(r.x + 5.0, r.y + 12.0);
        let _ = cr.show_text(&node.name);
        if r.h > 32.0 {
            cr.set_source_rgba(ink.0, ink.1, ink.2, 0.6);
            cr.move_to(r.x + 5.0, r.y + 26.0);
            // Size, then the folder's direct contents — files and subdirs (dirs only;
            // files have no contents to show). Each non-zero count is appended, so a
            // GB-sized folder of subdirs shows "… · 12 folders" rather than "0 files".
            let mut meta = crate::util::format_size(node.size as u64);
            if let Some((files, dirs)) = node.entry_counts {
                if files > 0 {
                    meta.push_str(&format!(" · {files} {}", if files == 1 { "file" } else { "files" }));
                }
                if dirs > 0 {
                    meta.push_str(&format!(" · {dirs} {}", if dirs == 1 { "folder" } else { "folders" }));
                }
            }
            let _ = cr.show_text(&meta);
        }
        cr.restore().ok();
    }
}

/// Squarified layout (Bruls/Huizing/van Wijk) of `nodes` (by size) into `rect`.
///
/// **Equal-area fallback:** when the level carries no disk usage at all (a directory
/// of only empty folders / zero-byte files) the cells are laid out *equally* instead
/// of collapsing to nothing — so the map still shows the structure it can't size.
/// Those cells are drawn with the "empty" hatch (see [`draw_cell`]) so equal areas
/// read as "nothing to size", not "same size".
fn node_layout(nodes: &[Node], rect: Rect) -> Vec<(usize, Rect)> {
    if nodes.is_empty() || rect.w <= 0.0 || rect.h <= 0.0 {
        return Vec::new();
    }
    let total: f64 = nodes.iter().map(|n| n.size).sum();
    let equal = total <= 0.0;
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    if !equal {
        // Size order matters for squarification; equal cells keep read_dir order.
        order.sort_by(|&a, &b| {
            nodes[b]
                .size
                .partial_cmp(&nodes[a].size)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    let denom = if equal { nodes.len() as f64 } else { total };
    let scale = (rect.w * rect.h) / denom;
    let areas: Vec<f64> =
        order.iter().map(|&i| if equal { scale } else { nodes[i].size * scale }).collect();
    let rects = squarify(&areas, rect);
    order.into_iter().zip(rects).collect()
}

fn squarify(areas: &[f64], rect: Rect) -> Vec<Rect> {
    let mut out = Vec::with_capacity(areas.len());
    let mut free = rect;
    let mut i = 0;
    while i < areas.len() {
        let side = free.w.min(free.h);
        let mut j = i;
        while j + 1 < areas.len() {
            let cur = worst(&areas[i..=j], side);
            let next = worst(&areas[i..=j + 1], side);
            if next <= cur {
                j += 1;
            } else {
                break;
            }
        }
        let row = &areas[i..=j];
        let row_sum: f64 = row.iter().sum();
        let thickness = row_sum / side;
        if free.h <= free.w {
            let mut y = free.y;
            for &a in row {
                let rh = a / thickness;
                out.push(Rect {
                    x: free.x,
                    y,
                    w: thickness,
                    h: rh,
                });
                y += rh;
            }
            free.x += thickness;
            free.w -= thickness;
        } else {
            let mut x = free.x;
            for &a in row {
                let rw = a / thickness;
                out.push(Rect {
                    x,
                    y: free.y,
                    w: rw,
                    h: thickness,
                });
                x += rw;
            }
            free.y += thickness;
            free.h -= thickness;
        }
        i = j + 1;
    }
    out
}

fn worst(row: &[f64], s: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    if sum <= 0.0 || s <= 0.0 {
        return f64::INFINITY;
    }
    let max = row.iter().cloned().fold(0.0_f64, f64::max);
    let min = row.iter().cloned().fold(f64::INFINITY, f64::min);
    let s2 = s * s;
    let sum2 = sum * sum;
    (s2 * max / sum2).max(sum2 / (s2 * min))
}

/// A stable hue per name; directories read brighter than files.
fn color_for(node: &Node) -> (f64, f64, f64) {
    let mut hash = 0u32;
    for b in node.name.bytes() {
        hash = hash.wrapping_mul(31).wrapping_add(b as u32);
    }
    let hue = (hash % 360) as f64;
    let (sat, light) = if node.is_dir { (0.42, 0.46) } else { (0.22, 0.36) };
    hsl_to_rgb(hue, sat, light)
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match hp as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    (r1 + m, g1 + m, b1 + m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_tiles_the_whole_rect() {
        let areas = [40.0, 30.0, 20.0, 10.0];
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        let rects = squarify(&areas, rect);
        assert_eq!(rects.len(), 4);
        let covered: f64 = rects.iter().map(|r| r.w * r.h).sum();
        assert!((covered - 100.0).abs() < 1e-6, "covered = {covered}");
        for r in rects {
            assert!(r.x >= -1e-9 && r.y >= -1e-9);
            assert!(r.x + r.w <= 10.0 + 1e-6 && r.y + r.h <= 10.0 + 1e-6);
        }
    }

    fn node(name: &str, size: f64) -> Node {
        Node {
            name: name.into(),
            path: PathBuf::from(name),
            is_dir: true,
            size,
            entry_counts: None,
        }
    }

    #[test]
    fn node_layout_lays_out_zero_size_children_equally() {
        // A directory of only empty subfolders: every child sizes to 0. The layout
        // must *not* collapse to nothing (that renders the misleading "Empty") — it
        // falls back to equal cells that tile the whole rect, one per child.
        let nodes = [node("a", 0.0), node("b", 0.0), node("c", 0.0)];
        let rect = Rect { x: 0.0, y: 0.0, w: 12.0, h: 8.0 };
        let layout = node_layout(&nodes, rect);
        assert_eq!(layout.len(), 3, "one cell per empty child");
        let covered: f64 = layout.iter().map(|(_, r)| r.w * r.h).sum();
        assert!((covered - 96.0).abs() < 1e-6, "covered = {covered}");
        // Equal weights → equal areas.
        let area = |i: usize| layout.iter().find(|(j, _)| *j == i).map(|(_, r)| r.w * r.h).unwrap();
        assert!((area(0) - area(1)).abs() < 1e-6 && (area(1) - area(2)).abs() < 1e-6);
        assert!(nodes.iter().all(is_empty_cell), "zero-size cells read as empty");
    }

    #[test]
    fn node_layout_empty_input_is_empty() {
        // A genuinely empty directory (no entries) still yields no cells — the caller
        // draws the "Empty folder" text for that, the one case where it's true.
        assert!(node_layout(&[], Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0 }).is_empty());
    }
}
