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
//! change per frame. So each layer is rasterised **once** into a GPU
//! `gdk::Texture` (`gsk::Renderer::render_texture`, text-free) and per frame this
//! widget's `snapshot` only pushes a transform plus opacity around the two
//! textures. Static (non-animating) frames cache the cell layer as a render node
//! (`base_cache`) and, on hover, composite it and redraw only the one hovered cell
//! — so hovering a large directory doesn't re-run cairo over every cell. Driven by
//! `adw::TimedAnimation`.
//!
//! **Sizing never blocks the main thread.** The framed directory is read on a
//! worker (`scan_dir`); child directories whose recursive size isn't cached are
//! walked on one worker thread (`Walker`: allocated size, one filesystem, hard
//! links once within a cell), the map refining in ~100 ms batches. Totals are cached per
//! directory (LRU-bounded) and revalidated by inode + mtime; `Treemap::invalidate`
//! drops the ones a mutation made stale.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::du::{Crossing, LeftOut, MountFs, Mounts};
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

#[derive(Clone, PartialEq)]
struct Node {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: f64,
    /// Direct `(files, subdirs)` count for a directory cell's label (`None` for
    /// files, or until [`fill_counts`] populates it). Shown after the size when the
    /// cell is rendered — both, so a GB-sized folder of subdirs doesn't read "0 files".
    entry_counts: Option<(usize, usize)>,
    /// What a directory cell's size doesn't cover (see [`LeftOut`]).
    left_out: LeftOut,
}

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// One laid-out cell: the node it shows, where, and its hue (see [`spread_hues`]).
#[derive(Clone, Copy)]
struct Tile {
    node: usize,
    rect: Rect,
    hue: f64,
}

/// A squarified layout, one [`Tile`] per node. Shared (Rc) so drawing and
/// hit-testing reuse one computation.
type Layout = Rc<Vec<Tile>>;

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
        /// The selected file or set: these cells are highlighted.
        pub(super) selection: RefCell<HashSet<PathBuf>>,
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
        /// on top. Invalidated whenever nodes / selection / message change.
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
                        render_static(&snap, &nodes, &layout, &selection, w, h);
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
                            if let Some(t) = layout.iter().find(|t| t.node == i) {
                                draw_hover_cell(snapshot, node, *t);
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
    /// the base layer draws (nodes / selection / message) so the cache
    /// can't go stale; hover is *not* in the base, so it must not call this.
    fn invalidate_base(&self) {
        *self.imp().base_cache.borrow_mut() = None;
    }

    /// Replace the level's cells. An unchanged level (a re-entrant refresh of the
    /// same directory) keeps the cached layout and base layer — no re-render.
    fn set_nodes(&self, nodes: Vec<Node>) {
        if *self.imp().nodes.borrow() == nodes {
            return;
        }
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
            .find(|t| t.rect.contains(x, y))
            .map(|t| t.node)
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

    fn set_selection(&self, paths: Vec<PathBuf>) {
        // A selection is a settled-state highlight: cancel any in-flight zoom so it
        // renders immediately (the transition draw ignores the set, which otherwise
        // made the highlight appear late on a fast click).
        if !paths.is_empty() {
            *self.imp().anim.borrow_mut() = None;
        }
        *self.imp().selection.borrow_mut() = paths.into_iter().collect();
        self.invalidate_base(); // the selection is in the base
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

/// The treemap component. A cheap handle onto shared state, so the off-thread
/// scan and walk can hand their results back to it on the main loop.
pub struct Treemap {
    inner: Rc<Inner>,
}

struct Inner {
    /// The drawing area and its seam header — handed to the app via `take_parts`
    /// (the header goes in the always-visible seam bar, the area in the collapsible
    /// pane). The component drives them directly.
    area: MapArea,
    header: gtk::Label,
    /// The framed (current) directory.
    current: Rc<RefCell<Option<PathBuf>>>,
    /// Reusable driver for the zoom (replayed per transition).
    animation: adw::TimedAnimation,
    /// Recursive size and direct entry counts per directory, **LRU-bounded**
    /// (`SIZE_CACHE_CAP`) so an unbounded walk of a huge tree can't grow it without
    /// limit. Reads (rendering a level) and writes (a completed subtree) both
    /// refresh recency, so the directories around where you're navigating stay
    /// cached. An entry is used only while the directory's inode and mtime still
    /// match (see [`DirInfo::matches`]); [`Treemap::invalidate`] drops the totals a
    /// mutation made stale.
    sizes: RefCell<LruCache<PathBuf, DirInfo>>,
    /// Bumped on every new frame; a background scan or walk whose generation no
    /// longer matches has been superseded — its result is discarded and its walk is
    /// cancelled mid-flight. An atomic so the worker thread can see the bump.
    generation: Arc<AtomicU64>,
    /// Bumped by every [`Treemap::invalidate`]; a walk that started under an older
    /// epoch may have read the tree before the mutation, so its totals aren't cached.
    epoch: Cell<u64>,
    /// The directory currently being scanned or sized off-thread — so a re-entrant
    /// `show` for the same dir doesn't start over. Distinct from the widget's
    /// `computing` badge flag (`MapArea::set_computing`): this is *which dir*, that
    /// is *show the badge*.
    pending: RefCell<Option<PathBuf>>,
    /// The seam header is **pinned** to a file/selection subject (name + size/count)
    /// rather than the framed directory — set when a file or multi-selection is the
    /// current subject, so the dir-tracking writes (`frame_label`, `show`, and the
    /// async `du` completion) don't clobber it. Cleared by [`Treemap::unpin_header`].
    pinned: Cell<bool>,
    /// The mount table the cached sizes were walked under ([`Mounts::signature`]).
    /// A mount or unmount changes what a cached folder's total covers without
    /// touching its inode or mtime, so a new table drops the cache.
    mounts_sig: Cell<u64>,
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
            inner: Rc::new(Inner {
                area,
                header,
                current,
                animation,
                sizes: RefCell::new(LruCache::new(
                    NonZeroUsize::new(SIZE_CACHE_CAP).expect("cap is non-zero"),
                )),
                generation: Arc::new(AtomicU64::new(0)),
                epoch: Cell::new(0),
                pending: RefCell::new(None),
                pinned: Cell::new(false),
                mounts_sig: Cell::new(0),
            }),
        }
    }

    /// Pin the seam header to a **single file** subject — its name + size — so the bar
    /// headers the preview (and reads as a status line when collapsed) instead of the
    /// framed directory. Suppresses the dir-tracking writes until [`unpin_header`](Self::unpin_header).
    pub fn set_header_file(&self, name: &str, size: u64) {
        self.inner.pinned.set(true);
        set_header_markup(&self.inner.header, name, &crate::util::format_size(size));
    }

    /// Pin the seam header to a **multi-selection** subject — "N items" + its total
    /// as `du::total_text` writes it.
    pub fn set_header_summary(&self, count: usize, total: &str) {
        self.inner.pinned.set(true);
        let items = if count == 1 { "1 item".to_string() } else { format!("{count} items") };
        set_header_markup(&self.inner.header, &items, total);
    }

    /// Release the header back to tracking the framed directory (the map is the subject
    /// again — a directory selection or a deselect). The next dir write repaints it.
    pub fn unpin_header(&self) {
        self.inner.pinned.set(false);
    }

    /// Hand out the header label and the map area, so the app can host the **header
    /// in an always-visible seam bar** (with the collapse toggle) and the **area in
    /// the collapsible pane**. The component keeps driving them. Call once, at
    /// layout time.
    pub fn take_parts(&self) -> (gtk::Label, gtk::Widget) {
        (self.inner.header.clone(), self.inner.area.clone().upcast())
    }

    /// Update just the seam header (name + cached size if known) without laying out
    /// the area — used while the map is collapsed, so the chrome still tracks the
    /// current directory. The directory is read off the main thread; the header
    /// updates when that returns.
    pub fn frame_label(&self, dir: &Path) {
        let inner = &self.inner;
        // Framing a *different* directory (a collapsed-map navigation) supersedes any
        // in-flight walk — its refine loop would otherwise keep overwriting this seam
        // header with the old dir's name/size for the whole (now unbounded) walk.
        // Collapsing *on the same dir* leaves the walk running (re-expanding wants it).
        if inner.current.borrow().as_deref() != Some(dir) {
            inner.supersede();
        }
        *inner.current.borrow_mut() = Some(dir.to_path_buf());
        let gen = inner.generation.load(Ordering::Relaxed);
        let this = inner.clone();
        let dir = dir.to_path_buf();
        scan_async(dir.clone(), move |scan| {
            if this.generation.load(Ordering::Relaxed) != gen || this.pinned.get() {
                return;
            }
            this.check_mounts(&scan);
            let (children, missing, stale, notes) = this.cells(&scan);
            // Collapsed header: sum the cached children — approximate (`~`) while any
            // are unsized or due a recount, "…" when nothing is known yet.
            let approximate = !missing.is_empty() || !stale.is_empty();
            write_dir_header(&this.header, &dir, &children, notes, approximate);
        });
    }

    /// Highlight the cell for `path` (driven by a hover in the browser).
    pub fn set_hover(&self, path: Option<PathBuf>) {
        self.inner.area.set_hover(path);
    }

    /// The directory the map frames, or is about to (a read in flight).
    pub fn framed(&self) -> Option<PathBuf> {
        let pending = self.inner.pending.borrow().clone();
        pending.or_else(|| self.inner.current.borrow().clone())
    }

    /// Highlight the selected file or set; pass an empty set to clear.
    pub fn set_selection(&self, paths: Vec<PathBuf>) {
        // A selection is a settled-state highlight: stop the zoom timeline too
        // (the MapArea drops the Anim, but the adw animation keeps ticking otherwise).
        if !paths.is_empty() {
            self.inner.animation.pause();
        }
        self.inner.area.set_selection(paths);
    }

    /// Frame `dir` and show its children. The directory is read off the main
    /// thread; then, if every child directory's recursive size is cached, the level
    /// renders at once (with the zoom animation for a single-level move). Otherwise
    /// the known cells show with a "Computing…" badge while a worker thread walks
    /// the missing subtrees, the map refining in ~100 ms batches as they land.
    pub fn show(&self, dir: &Path) {
        let inner = &self.inner;
        // Already reading or walking exactly this dir: a re-entrant `show` (a single
        // drill fires several) would otherwise restart it. Let it finish.
        if inner.pending.borrow().as_deref() == Some(dir) {
            return;
        }
        let gen = inner.supersede();
        *inner.pending.borrow_mut() = Some(dir.to_path_buf());
        let this = inner.clone();
        let dir = dir.to_path_buf();
        let started = std::time::Instant::now();
        scan_async(dir.clone(), move |scan| {
            if this.generation.load(Ordering::Relaxed) != gen {
                return; // superseded while reading
            }
            tracing::debug!(
                "treemap: read {} ({} entries) in {:.1} ms",
                dir.display(),
                scan.entries.len(),
                started.elapsed().as_secs_f64() * 1e3
            );
            this.check_mounts(&scan);
            let (mut children, missing, stale, notes) = this.cells(&scan);
            // The scan carries the level's notes on, dropped folders' included.
            let scan = Scan { notes, ..scan };
            if missing.is_empty() {
                // Every size known; if none carries any bytes, show the (equal-area,
                // hatched) structure rather than a misleading "Empty".
                if children.is_empty() {
                    children = this.placeholder_nodes(&scan);
                }
                this.show_ready(&dir, children.clone(), notes, !stale.is_empty());
                if !stale.is_empty() {
                    // Shown (and zoomed to) at once; old totals recount behind it.
                    *this.pending.borrow_mut() = Some(dir.clone());
                    this.walk_children(dir, scan, children, stale, gen, started, false);
                }
            } else {
                let mut walk = missing;
                walk.extend(stale);
                this.show_computing(dir, scan, children, walk, gen, started);
            }
        });
    }

    /// Drop cached totals made stale by a change in each of `dirs` (a directory
    /// whose entries were created, removed, renamed or rewritten): the directory's
    /// own total and every ancestor's. Pass a mutation's written directories (for a
    /// typed command, its working directory). A child directory replaced or given
    /// new entries is caught on the next read by its changed inode/mtime; a change
    /// deeper inside an untouched child directory is caught by the background
    /// recount of totals older than [`RECOUNT_AFTER`].
    ///
    /// Returns whether the framed directory is affected — then any walk for it is
    /// cancelled, and the caller should re-show it (`show`/`frame_label`).
    #[cfg_attr(not(feature = "console"), allow(dead_code))] // only commands mutate
    pub fn invalidate(&self, dirs: &[PathBuf]) -> bool {
        let inner = &self.inner;
        {
            let mut sizes = inner.sizes.borrow_mut();
            for dir in dirs {
                for d in dir.ancestors() {
                    sizes.pop(d);
                }
            }
        }
        inner.epoch.set(inner.epoch.get() + 1);
        let affected = inner
            .current
            .borrow()
            .as_deref()
            .is_some_and(|cur| dirs.iter().any(|d| d.starts_with(cur)));
        if affected {
            inner.supersede();
        }
        affected
    }
}

impl Inner {
    /// Start a new frame: bump the generation (superseding any in-flight scan or
    /// walk) and drop the in-flight marker and badge. Returns the new generation.
    fn supersede(&self) -> u64 {
        let gen = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        *self.pending.borrow_mut() = None;
        self.area.set_computing(false);
        gen
    }

    /// Drop the size cache if the mount table changed since it was filled.
    fn check_mounts(&self, scan: &Scan) {
        let sig = scan.mounts.signature;
        if self.mounts_sig.replace(sig) != sig {
            self.sizes.borrow_mut().clear();
        }
    }

    /// The cells `scan` yields from what's known now: files (sized from the scan)
    /// and child directories whose cached size is still valid. Returns `(cells,
    /// missing, stale, notes)` — `missing` are the child directories to walk;
    /// `stale` those shown from a total old enough to recount ([`RECOUNT_AFTER`]);
    /// `notes` the level's header notes: the scan's, plus what dropped folders left
    /// out. A child directory on another mount is not a cell (see [`Walker`]).
    /// Zero-size entries are dropped (see [`Inner::placeholder_nodes`]); a stale
    /// one is walked as missing, so its notes aren't counted twice.
    fn cells(&self, scan: &Scan) -> (Vec<Node>, Vec<PathBuf>, Vec<PathBuf>, LevelNotes) {
        let mut notes = scan.notes;
        let mut sizes = self.sizes.borrow_mut();
        let mut nodes = Vec::new();
        let mut missing = Vec::new();
        let mut stale = Vec::new();
        for e in &scan.entries {
            let (size, entry_counts, left_out) = match e.kind {
                EntryKind::File => (e.size, None, LeftOut::default()),
                EntryKind::Mount => continue,
                EntryKind::Dir => match sizes.get(&e.path) {
                    Some(info) if info.matches(e) && !(info.is_stale() && info.size == 0) => {
                        if info.is_stale() {
                            stale.push(e.path.clone());
                        }
                        (info.size, Some(info.counts()), info.left_out)
                    }
                    _ => {
                        missing.push(e.path.clone());
                        continue;
                    }
                },
            };
            if size > 0 {
                nodes.push(Node {
                    name: e.name.clone(),
                    path: e.path.clone(),
                    is_dir: e.kind == EntryKind::Dir,
                    size: size as f64,
                    entry_counts,
                    left_out,
                });
            } else {
                notes.left_out.add(left_out);
            }
        }
        (nodes, missing, stale, notes)
    }

    /// One placeholder cell per entry for a directory whose children carry **no**
    /// disk usage — it holds only empty subfolders, zero-byte files and/or mount
    /// points. `cells` drops every zero-size entry, so such a directory yields an
    /// *empty* node list and would otherwise render the bare "Empty" text —
    /// misreading a folder-of-folders as nothing. These cells (size 0) let the map
    /// show the *structure* it can't size: laid out equal-area (see [`node_layout`])
    /// and hatched (see [`draw_cell`]). Returns empty for a **genuinely** empty (or
    /// unreadable) directory — the one case where the "Empty" placeholder is true.
    fn placeholder_nodes(&self, scan: &Scan) -> Vec<Node> {
        let sizes = self.sizes.borrow();
        scan.entries
            .iter()
            .map(|e| Node {
                name: e.name.clone(),
                path: e.path.clone(),
                is_dir: e.kind != EntryKind::File,
                size: 0.0,
                entry_counts: sizes.peek(&e.path).map(DirInfo::counts),
                // Already in the level's notes: `cells` counted these zero-size entries.
                left_out: LeftOut::default(),
            })
            .collect()
    }

    /// Render `dir` with its (fully-sized) `children`, animating a single-level
    /// parent/child move from the previously-framed dir.
    /// `recounting`: some cells show old totals being recounted, so the header's
    /// total is approximate.
    fn show_ready(&self, dir: &Path, children: Vec<Node>, notes: LevelNotes, recounting: bool) {
        *self.pending.borrow_mut() = None; // settled render, nothing in flight here
        self.area.set_computing(false); // a fully-cached frame carries no badge
        let old_dir = self.current.borrow().clone();
        if !self.pinned.get() {
            write_dir_header(&self.header, dir, &children, notes, recounting);
        }

        // Re-entrant / live-refresh call for the dir we already frame: a single
        // drill fires several selection updates (go_to *and* the column's
        // selection echo both refresh the map), so a later same-dir call must
        // refresh the cells without clobbering an in-flight zoom. (`set_nodes`
        // ignores an unchanged level, so a no-op refresh doesn't re-render.)
        if old_dir.as_deref() == Some(dir) {
            if self.area.imp().anim.borrow().is_none() {
                self.area.set_nodes(children);
            }
            return;
        }

        // Classify the move against the previously-framed directory, and (if it's
        // a single-level zoom) build the transition's cached layer textures. Needs
        // the GSK renderer (available once realized) to rasterise to GPU textures.
        let old_nodes = self.area.nodes_snapshot();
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
    /// already known immediately with a "Computing…" badge over it, then walk the
    /// `missing` children (see [`Inner::walk_children`]). `initial` is the
    /// already-known cells (rendered now).
    fn show_computing(
        self: &Rc<Self>,
        dir: PathBuf,
        scan: Scan,
        initial: Vec<Node>,
        missing: Vec<PathBuf>,
        gen: u64,
        started: std::time::Instant,
    ) {
        *self.current.borrow_mut() = Some(dir.clone());
        // Render whatever is already known right away (maybe nothing), badge on top.
        if !self.pinned.get() {
            write_dir_header(&self.header, &dir, &initial, scan.notes, true);
        }
        self.area.clear_anim();
        self.area.set_nodes(initial.clone());
        self.area.set_computing(true);
        self.walk_children(dir, scan, initial, missing, gen, started, true);
    }

    /// Walk the `to_walk` children of the framed `dir` **fully** (no time budget)
    /// on one worker thread, **refining the map in ~100 ms batches** as they land
    /// until every child is exact. `nodes` is what the map shows now: a walked
    /// child already among them (an old total being recounted) is updated in
    /// place, a new one appended. `badge`: the "Computing…" badge is up and clears
    /// when the walk settles; a quiet recount has none, and holds its updates while
    /// a zoom is playing. Each batch updates the map from `nodes` directly rather
    /// than re-deriving from the cache, so the live map never depends on a cache
    /// entry surviving (LRU eviction only costs a future re-walk).
    #[allow(clippy::too_many_arguments)]
    fn walk_children(
        self: &Rc<Self>,
        dir: PathBuf,
        scan: Scan,
        mut nodes: Vec<Node>,
        to_walk: Vec<PathBuf>,
        gen: u64,
        started: std::time::Instant,
        badge: bool,
    ) {
        let mut notes = scan.notes;
        let missing = to_walk;

        // The walk: one worker thread for all the missing children, in order,
        // sending each finished subtree back. It stops the moment a newer frame
        // supersedes this one — an unbounded walk of a huge tree must not pin a
        // thread after we've navigated away.
        let (tx, rx) = std::sync::mpsc::channel::<Walked>();
        {
            let generation = self.generation.clone();
            let (mounts, fs) = (scan.mounts.clone(), scan.fs.clone());
            let missing = missing.clone();
            let spawned = std::thread::Builder::new()
                .name("treemap-walk".into())
                .spawn(move || {
                    let cancelled = || generation.load(Ordering::Relaxed) != gen;
                    for child in missing {
                        if cancelled() {
                            return;
                        }
                        let mut walker = Walker::new(&mounts, fs.clone(), &cancelled);
                        let info = walker.walk_root(&child);
                        let walked = Walked { path: child, info, sub: walker.into_cacheable() };
                        if tx.send(walked).is_err() {
                            return;
                        }
                    }
                });
            if spawned.is_err() {
                // No thread → nothing will arrive; settle on what's known.
                *self.pending.borrow_mut() = None;
                self.area.set_computing(false);
                return;
            }
        }

        let epoch = self.epoch.get();
        let mut remaining = missing.len();
        let mut dirty = false;
        let this = self.clone();
        glib::timeout_add_local(REFINE_BATCH, move || {
            if this.generation.load(Ordering::Relaxed) != gen {
                return glib::ControlFlow::Break; // superseded — a newer frame owns the render
            }
            let mut landed = false;
            let mut settled = false;
            loop {
                match rx.try_recv() {
                    Ok(walked) => {
                        landed = true;
                        remaining -= 1;
                        // Cache the fully-walked subtree (LRU-bounded) unless the tree
                        // changed since the walk began. Only complete, exact totals are
                        // offered (see `Walker::into_cacheable`).
                        if this.epoch.get() == epoch {
                            let mut cache = this.sizes.borrow_mut();
                            for (path, info) in walked.sub {
                                cache.put(path, info);
                            }
                        }
                        // A recounted child replaces its old cell; a zero-byte subtree
                        // is dropped, matching `cells`.
                        let shown = nodes.iter().position(|n| n.path == walked.path);
                        match walked.info {
                            Some(info) if info.size > 0 => {
                                let node = Node {
                                    name: name_of(&walked.path),
                                    path: walked.path,
                                    is_dir: true,
                                    size: info.size as f64,
                                    entry_counts: Some(info.counts()),
                                    left_out: info.left_out,
                                };
                                match shown {
                                    Some(i) => nodes[i] = node,
                                    None => nodes.push(node),
                                }
                            }
                            // Its notes stay with the level, beside `nodes`.
                            Some(info) => {
                                if let Some(i) = shown {
                                    nodes.remove(i);
                                }
                                notes.left_out.add(info.left_out);
                            }
                            // Not superseded yet incomplete → the walk failed; settle
                            // on what's known rather than leave the badge stuck.
                            None => settled = true,
                        }
                        if remaining == 0 {
                            settled = true;
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    // The worker ended without sending everything (it panicked).
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        settled = true;
                        break;
                    }
                }
                if settled {
                    break;
                }
            }
            dirty |= landed;
            if !dirty && !settled {
                return glib::ControlFlow::Continue;
            }
            if settled && nodes.iter().all(|n| n.size == 0.0) {
                // The whole directory settled with no disk usage — only empty
                // folders / zero-byte files. Show that structure (equal-area,
                // hatched) rather than "Empty".
                nodes = this.placeholder_nodes(&scan);
            }
            // A quiet recount waits for a zoom to finish before changing the cells.
            if !badge && this.area.imp().anim.borrow().is_some() {
                return glib::ControlFlow::Continue;
            }
            if !this.pinned.get() {
                write_dir_header(&this.header, &dir, &nodes, notes, !settled);
            }
            this.area.set_nodes(nodes.clone());
            dirty = false;
            if settled {
                *this.pending.borrow_mut() = None;
                this.area.set_computing(false);
                tracing::debug!(
                    "treemap: settled {} ({} walked) in {:.0} ms",
                    dir.display(),
                    missing.len(),
                    started.elapsed().as_secs_f64() * 1e3
                );
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
}

/// The parts of a directory's header that don't come from its cells.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LevelNotes {
    /// What the level leaves out beyond its cells' own notes.
    left_out: LeftOut,
    /// The disk's used space, when the directory is a storage mount point.
    disk_used: Option<u64>,
}

/// Write the seam header for directory `dir` showing `nodes`: its name, then the
/// total (`du::total_text`: `~` while `counting`, `≥` with unreadable folders), what
/// it leaves out, and at a mount point the disk's used space, e.g.
/// "/  ≥ 333 GB · not counted: snapshots, 1 other mount, 66 unreadable folders ·
/// 415 GB used on this disk".
fn write_dir_header(header: &gtk::Label, dir: &Path, nodes: &[Node], level: LevelNotes, counting: bool) {
    let total: u64 = nodes.iter().map(|n| n.size as u64).sum();
    let mut left_out = level.left_out;
    for n in nodes {
        left_out.add(n.left_out);
    }
    let mut detail = crate::du::total_text(total, left_out, counting);
    if let Some(note) = left_out.describe() {
        detail.push_str(&format!(" · {note}"));
    }
    if let Some(used) = level.disk_used {
        detail.push_str(&format!(" · {} used on this disk", crate::util::format_size(used)));
    }
    set_header_markup(header, &name_of(dir), &detail);
}

/// Paint the seam header: `name` in full shade, `detail` (a size or count) toned down.
/// Shared by the directory tracking (`write_dir_header`) and the pinned file/selection
/// subjects (`set_header_file`/`set_header_summary`).
fn set_header_markup(header: &gtk::Label, name: &str, detail: &str) {
    header.set_markup(&format!(
        "{}  <span alpha=\"55%\">{}</span>",
        glib::markup_escape_text(name),
        glib::markup_escape_text(detail),
    ));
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
        .find(|t| context[t.node].path == focal_path)
        .map(|t| t.rect)?;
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
    layout: &[Tile],
    w: f64,
    h: f64,
) -> Option<gdk::Texture> {
    let snapshot = gtk::Snapshot::new();
    // GPU-native quads (no cairo bitmap → render_texture has nothing to upload):
    // a dark base rect per cell with the fill inset 1px gives the cell border.
    let border = gdk::RGBA::new(0.0, 0.0, 0.0, 0.5);
    for Tile { node: i, rect: r, hue } in layout {
        // Match the settled cell's colour (empties wash pale) so a zoom doesn't
        // colour-pop on settle; the hatch is text-like detail we skip in the texture.
        let base = color_for(&nodes[*i], *hue);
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

/// Render the static cell layer — every cell in its settled state (selected or
/// normal). The hover highlight is
/// *not* here: it's drawn separately (see `draw_hover_cell`) so this layer can be
/// cached and a hover needn't repaint every cell.
fn render_static(
    snapshot: &gtk::Snapshot,
    nodes: &[Node],
    layout: &[Tile],
    selection: &HashSet<PathBuf>,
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
    for tile in layout {
        let node = &nodes[tile.node];
        let state = if selection.contains(&node.path) {
            CellState::Selected
        } else {
            CellState::Normal
        };
        draw_cell(&cr, node, *tile, state);
    }
}

/// Draw a single cell in its hovered state, on top of the cached static layer.
fn draw_hover_cell(snapshot: &gtk::Snapshot, node: &Node, tile: Tile) {
    let r = tile.rect;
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
    draw_cell(&cr, node, tile, CellState::Hovered);
}

/// A small dark pill with `text`, horizontally centred near the top edge (a status
/// badge). A no-op when the pane is too small to hold the pill, so it never overflows.
fn draw_pill(cr: &cairo::Context, text: &str, font_size: f64, w: f64, h: f64) {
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
    let by = 12.0_f64.min(h - bh);
    cr.rectangle(bx, by, bw, bh);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
    let _ = cr.fill();
    cr.set_source_rgba(0.95, 0.95, 0.95, 0.95);
    cr.move_to(bx + pad - ext.x_bearing(), by + pad - ext.y_bearing());
    let _ = cr.show_text(text);
}

/// The "Computing…" badge near the top-centre, drawn over the (refining) map so the
/// walk's progress stays visible beneath it (parked at the top to clear the cells).
fn render_computing_badge(snapshot: &gtk::Snapshot, w: f64, h: f64) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32));
    draw_pill(&cr, "Computing…", 12.0, w, h);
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

/// How long the refine loop waits between applying batches of walked children.
/// Re-rendering per child made a level of n subdirectories cost O(n²); batching
/// bounds it to one relayout + base render per tick.
const REFINE_BATCH: std::time::Duration = std::time::Duration::from_millis(100);

/// How old a cached folder total may be before framing its parent recounts it in
/// the background. A change deep inside a folder (another program deleting files)
/// leaves the folder's own inode and mtime alone, so only a recount sees it. The
/// old total shows meanwhile, marked `~`. Short enough that outside changes show
/// within minutes; long enough that moving around a large tree doesn't recount it
/// on every step (a full count of `/` reads the disk for about a minute).
const RECOUNT_AFTER: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// What the size cache knows about a directory: its recursive allocated size, its
/// direct entry counts (the cell's "N files · M folders"), and the inode + mtime
/// it was walked at, to tell whether the entry still describes the directory.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct DirInfo {
    size: u64,
    files: usize,
    dirs: usize,
    ino: u64,
    mtime: (i64, i64),
    /// What `size` doesn't cover, anywhere in the subtree.
    left_out: LeftOut,
    /// When the walk finished this folder (`None` before then).
    counted_at: Option<std::time::Instant>,
}

impl DirInfo {
    /// Whether the total is old enough to recount ([`RECOUNT_AFTER`]).
    fn is_stale(&self) -> bool {
        self.counted_at.is_none_or(|t| t.elapsed() > RECOUNT_AFTER)
    }

    /// Whether this cache entry still describes the directory `e` read now: same
    /// inode (not replaced) and same mtime (no entry added, removed or renamed).
    fn matches(&self, e: &ScanEntry) -> bool {
        self.ino == e.ino && self.mtime == e.mtime
    }

    fn counts(&self) -> (usize, usize) {
        (self.files, self.dirs)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum EntryKind {
    File,
    /// A directory on the framed directory's filesystem (a btrfs subvolume of the
    /// same disk included).
    Dir,
    /// A directory on another filesystem (see [`Mounts::crossing`]).
    Mount,
}

/// One entry of a framed directory, read off the main thread.
#[derive(Debug)]
struct ScanEntry {
    name: String,
    path: PathBuf,
    kind: EntryKind,
    /// A file's allocated size (0 for a directory, a symlink or a further link
    /// to a multiply-linked file already counted in this directory).
    size: u64,
    ino: u64,
    mtime: (i64, i64),
}

/// A framed directory's entries, with the filesystem it lives on.
#[derive(Debug, Default)]
struct Scan {
    entries: Vec<ScanEntry>,
    /// The mount table, read with the directory – the walk of its children uses it.
    mounts: Arc<Mounts>,
    /// The filesystem the directory is on.
    fs: Option<MountFs>,
    /// What the level itself leaves out (its other-filesystem folders, or itself
    /// when unreadable) and, at a mount point, the disk's used space.
    notes: LevelNotes,
}

/// Read `dir`'s entries with their metadata (`lstat`; one `stat` per entry, so it
/// runs off the main thread). An unreadable `dir` yields no entries.
fn scan_dir(dir: &Path) -> Scan {
    let mounts = Mounts::load();
    // The mount table has real paths; `dir` may lie behind a symlink.
    let real = crate::du::real_path(dir);
    let fs = mounts.fs_of(&real).cloned();
    let dev = std::fs::metadata(dir).map(|m| m.dev()).unwrap_or(0);
    let mut notes = LevelNotes {
        disk_used: mounts.is_storage_mount(&real).then(|| crate::du::disk_used(&real)).flatten(),
        ..LevelNotes::default()
    };
    let read = std::fs::read_dir(dir);
    if read.is_err() {
        notes.left_out.unreadable += 1;
    }
    let mut entries = Vec::new();
    let mut links = HashSet::new();
    for entry in read.into_iter().flatten().flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let meta = entry.metadata().ok();
        let real_path = real.join(entry.file_name());
        let kind = if !file_type.is_dir() {
            EntryKind::File
        } else if meta.as_ref().is_some_and(|m| mounts.needs_check(&real_path, m.dev(), dev)) {
            match mounts.crossing(fs.as_ref(), &real_path) {
                Crossing::Same => EntryKind::Dir,
                Crossing::Storage => {
                    notes.left_out.mounts += 1;
                    EntryKind::Mount
                }
                Crossing::Snapshots => {
                    notes.left_out.snapshots += 1;
                    EntryKind::Mount
                }
                Crossing::Virtual => EntryKind::Mount,
            }
        } else {
            EntryKind::Dir
        };
        let size = match &meta {
            Some(m) if kind == EntryKind::File && !file_type.is_symlink() => {
                let repeat = m.nlink() > 1 && !links.insert((m.dev(), m.ino()));
                if repeat { 0 } else { m.blocks() * 512 }
            }
            _ => 0,
        };
        entries.push(ScanEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path,
            kind,
            size,
            ino: meta.as_ref().map_or(0, |m| m.ino()),
            mtime: meta.as_ref().map_or((0, 0), |m| (m.mtime(), m.mtime_nsec())),
        });
    }
    Scan { entries, mounts: Arc::new(mounts), fs, notes }
}

/// Read `dir` on a worker thread and hand the result to `f` on the main loop.
fn scan_async(dir: PathBuf, f: impl FnOnce(Scan) + 'static) {
    glib::spawn_future_local(async move {
        let scan = gio::spawn_blocking(move || scan_dir(&dir)).await.unwrap_or_default();
        f(scan);
    });
}

/// One walked child of the framed directory, sent back from the worker: its
/// total (`None` if the walk was cut short) and the subtree's cacheable entries.
struct Walked {
    path: PathBuf,
    info: Option<DirInfo>,
    sub: Vec<(PathBuf, DirInfo)>,
}

/// Recursive disk usage, `du -x` style. One `Walker` walks one child of the
/// framed directory, **all the way down** (no time budget), recording every
/// directory's [`DirInfo`] so one walk populates the whole subtree cache. It
///
/// - sums **allocated** size (`st_blocks * 512`), not apparent `st_size`, like the
///   framed level's files — so sparse files and `/proc`'s fake sizes (`kcore`
///   *reports* ~128 TB) don't swamp the map;
/// - **stays on the framed directory's filesystem**, by the mount table (see
///   [`Mounts::crossing`], on real paths): btrfs subvolumes of the same disk
///   count, while another mount (a NAS, a USB disk, a bind mount, the btrfs top
///   level) or a snapshot contributes nothing and is counted in
///   [`DirInfo::left_out`], as are folders that can't be read;
/// - counts a **multiply-linked file once** (by device + inode), in the first
///   directory it's met in. A directory that missed such a file because it was
///   counted elsewhere in the walk has a total that differs from walking it alone,
///   so it isn't cached (it's re-walked when framed);
/// - skips symlinks (loop-safe);
/// - stops at the next entry once `cancelled()` (a newer frame superseded it).
///
/// Only a **fully walked** directory's total is kept, so a cancelled walk never
/// poisons the cache.
struct Walker<'a> {
    mounts: &'a Mounts,
    /// The filesystem the walk started on.
    fs: Option<MountFs>,
    cancelled: &'a dyn Fn() -> bool,
    out: HashMap<PathBuf, DirInfo>,
    /// Multiply-linked files seen, by (dev, ino) → the directory counting them.
    links: HashMap<(u64, u64), PathBuf>,
    /// Directories whose totals lack a file counted elsewhere in this walk.
    inexact: HashSet<PathBuf>,
}

impl<'a> Walker<'a> {
    fn new(mounts: &'a Mounts, fs: Option<MountFs>, cancelled: &'a dyn Fn() -> bool) -> Self {
        Walker {
            mounts,
            fs,
            cancelled,
            out: HashMap::new(),
            links: HashMap::new(),
            inexact: HashSet::new(),
        }
    }

    /// Walk `root`; its info, or `None` if cancelled before it completed. A root
    /// that vanished since it was listed reads as empty.
    fn walk_root(&mut self, root: &Path) -> Option<DirInfo> {
        let Ok(meta) = std::fs::symlink_metadata(root) else {
            return Some(DirInfo::default());
        };
        let (info, complete) = self.walk(root, &crate::du::real_path(root), &meta);
        complete.then_some(info)
    }

    /// Walk `dir` (as shown; the cache's key) at the real path `real` (the mount
    /// table's form).
    fn walk(&mut self, dir: &Path, real: &Path, meta: &std::fs::Metadata) -> (DirInfo, bool) {
        let mut info = DirInfo {
            ino: meta.ino(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ..DirInfo::default()
        };
        let mut complete = true;
        let read = std::fs::read_dir(dir);
        if read.is_err() {
            info.left_out.unreadable += 1;
        }
        for entry in read.into_iter().flatten().flatten() {
            if (self.cancelled)() {
                complete = false;
                break;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                info.dirs += 1;
            } else {
                info.files += 1;
            }
            if file_type.is_symlink() {
                continue;
            }
            let Ok(m) = entry.metadata() else {
                continue;
            };
            if file_type.is_dir() {
                let path = entry.path();
                let real_path = real.join(entry.file_name());
                let crossing = if self.mounts.needs_check(&real_path, m.dev(), meta.dev()) {
                    self.mounts.crossing(self.fs.as_ref(), &real_path)
                } else {
                    Crossing::Same
                };
                match crossing {
                    Crossing::Same => {
                        let (sub, sub_complete) = self.walk(&path, &real_path, &m);
                        info.size += sub.size;
                        info.left_out.add(sub.left_out);
                        complete &= sub_complete;
                    }
                    Crossing::Storage => info.left_out.mounts += 1,
                    Crossing::Snapshots => info.left_out.snapshots += 1,
                    Crossing::Virtual => {}
                }
            } else {
                info.size += self.file_size(dir, &m);
            }
        }
        if complete {
            info.counted_at = Some(std::time::Instant::now());
            self.out.insert(dir.to_path_buf(), info);
        }
        (info, complete)
    }

    /// A file's allocated size, or 0 for a further link to a file already counted.
    fn file_size(&mut self, dir: &Path, m: &std::fs::Metadata) -> u64 {
        if m.nlink() > 1 {
            match self.links.entry((m.dev(), m.ino())) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(dir.to_path_buf());
                }
                std::collections::hash_map::Entry::Occupied(o) => {
                    // Counted in `o`'s directory: `dir` and its ancestors below the
                    // common ancestor lack it, unlike a walk of them alone.
                    for d in dir.ancestors().take_while(|d| !o.get().starts_with(d)) {
                        self.inexact.insert(d.to_path_buf());
                    }
                    return 0;
                }
            }
        }
        m.blocks() * 512
    }

    /// The walked directories whose totals are exact (complete, and not short of a
    /// hard-linked file counted elsewhere) — safe to cache.
    fn into_cacheable(self) -> Vec<(PathBuf, DirInfo)> {
        let inexact = self.inexact;
        self.out.into_iter().filter(|(p, _)| !inexact.contains(p)).collect()
    }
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
    /// The selected file, or a member of the selected set (lightened, with an
    /// accent ring); the other cells stay as they are.
    Selected,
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
fn draw_cell(cr: &cairo::Context, node: &Node, tile: Tile, state: CellState) {
    let r = tile.rect;
    let empty = is_empty_cell(node);
    let base = color_for(node, tile.hue);
    let (mut red, mut green, mut blue) = if empty { empty_wash(base) } else { base };
    match state {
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
        CellState::Normal => {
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
    // grey on the pale wash.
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
fn node_layout(nodes: &[Node], rect: Rect) -> Vec<Tile> {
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
    let mut tiles: Vec<Tile> = order
        .into_iter()
        .zip(rects)
        .map(|(node, rect)| Tile { node, rect, hue: name_hue(&nodes[node]) })
        .collect();
    spread_hues(&mut tiles);
    tiles
}

/// Hues at least this far apart (degrees) read as different colours side by side.
const MIN_HUE_GAP: f64 = 40.0;

/// Turn each tile's hue away from the larger neighbours it would otherwise match.
/// Tiles arrive largest first with their name's hue, so a big cell keeps its
/// colour and the smaller cells around it give way. A clashing hue is turned by
/// the golden angle until it clears every neighbour by [`MIN_HUE_GAP`]; if no turn
/// does, the one that clears them most wins. Deterministic for a given layout, so
/// the zoom textures and the settled map agree. Cells 2 px or less across show only
/// their border, so they keep their name's hue and stay out of the lookup: a folder
/// of a few big files and 20,000 tiny ones would otherwise pile the tiny cells into
/// a few buckets and compare them all with each other (0.9 s).
fn spread_hues(tiles: &mut [Tile]) {
    const GOLDEN_ANGLE: f64 = 137.507_764;
    // Neighbours are found through a coarse grid of buckets, each listing the
    // tiles that reach into it, so a big folder's thousands of cells each check
    // only the few around them.
    const BUCKET: f64 = 32.0;
    const TINY: f64 = 2.0;
    let Some(first) = tiles.first() else { return };
    let (x0, y0) = tiles.iter().fold((first.rect.x, first.rect.y), |(x, y), t| {
        (x.min(t.rect.x), y.min(t.rect.y))
    });
    let span = |r: Rect| {
        let cell = |v: f64, o: f64| ((v - o) / BUCKET).floor().max(0.0) as usize;
        (
            cell(r.x - 1.0, x0)..=cell(r.x + r.w + 1.0, x0),
            cell(r.y - 1.0, y0)..=cell(r.y + r.h + 1.0, y0),
        )
    };
    let mut grid: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for k in 0..tiles.len() {
        let rect = tiles[k].rect;
        if rect.w <= TINY || rect.h <= TINY {
            continue;
        }
        let (cols, rows) = span(rect);
        let mut near: Vec<f64> = Vec::new();
        for c in cols.clone() {
            for r in rows.clone() {
                let bucket = grid.entry((c, r)).or_default();
                near.extend(
                    bucket
                        .iter()
                        .filter(|&&j| touches(tiles[j].rect, rect))
                        .map(|&j| tiles[j].hue),
                );
                bucket.push(k);
            }
        }
        let gap = |h: f64| near.iter().map(|&n| hue_distance(h, n)).fold(f64::INFINITY, f64::min);
        let base = tiles[k].hue;
        let (mut best, mut best_gap) = (base, gap(base));
        for turn in 1..=16 {
            if best_gap >= MIN_HUE_GAP {
                break;
            }
            let h = (base + f64::from(turn) * GOLDEN_ANGLE) % 360.0;
            let g = gap(h);
            if g > best_gap {
                (best, best_gap) = (h, g);
            }
        }
        tiles[k].hue = best;
    }
}

/// Distance between two hues round the colour wheel, 0–180°.
fn hue_distance(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// Whether two cells share a stretch of border (a corner alone doesn't count).
fn touches(a: Rect, b: Rect) -> bool {
    const EPS: f64 = 0.5;
    let overlap = |a0: f64, a1: f64, b0: f64, b1: f64| a1.min(b1) - a0.max(b0) > EPS;
    let side_by_side = ((a.x + a.w - b.x).abs() < EPS || (b.x + b.w - a.x).abs() < EPS)
        && overlap(a.y, a.y + a.h, b.y, b.y + b.h);
    let stacked = ((a.y + a.h - b.y).abs() < EPS || (b.y + b.h - a.y).abs() < EPS)
        && overlap(a.x, a.x + a.w, b.x, b.x + b.w);
    side_by_side || stacked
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

/// A stable starting hue per name (see [`spread_hues`] for neighbours).
fn name_hue(node: &Node) -> f64 {
    let mut hash = 0u32;
    for b in node.name.bytes() {
        hash = hash.wrapping_mul(31).wrapping_add(b as u32);
    }
    f64::from(hash % 360)
}

/// A cell's colour at `hue`; directories read brighter than files.
fn color_for(node: &Node, hue: f64) -> (f64, f64, f64) {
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
            left_out: LeftOut::default(),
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
        let covered: f64 = layout.iter().map(|t| t.rect.w * t.rect.h).sum();
        assert!((covered - 96.0).abs() < 1e-6, "covered = {covered}");
        // Equal weights → equal areas.
        let area = |i: usize| layout.iter().find(|t| t.node == i).map(|t| t.rect.w * t.rect.h).unwrap();
        assert!((area(0) - area(1)).abs() < 1e-6 && (area(1) - area(2)).abs() < 1e-6);
        assert!(nodes.iter().all(is_empty_cell), "zero-size cells read as empty");
    }

    /// Names whose hashes give the same hue, laid out side by side, still end up
    /// with clearly different colours; and across a realistic spread of sizes no
    /// two touching cells share a hue.
    #[test]
    fn touching_cells_get_different_hues() {
        let names: Vec<String> = (0..2000).map(|i| format!("f{i}")).collect();
        let first = node(&names[0], 1.0);
        let twin = names[1..]
            .iter()
            .find(|n| name_hue(&node(n, 1.0)) == name_hue(&first))
            .expect("two names with one hue");
        let pair = [node(&names[0], 2.0), node(twin, 1.0)];
        let rect = Rect { x: 0.0, y: 0.0, w: 30.0, h: 20.0 };
        let layout = node_layout(&pair, rect);
        assert!(touches(layout[0].rect, layout[1].rect));
        assert!(hue_distance(layout[0].hue, layout[1].hue) >= MIN_HUE_GAP);

        let many: Vec<Node> = (0..40).map(|i| node(&names[i], 1.0 + (i * i % 97) as f64)).collect();
        let layout = node_layout(&many, Rect { x: 0.0, y: 0.0, w: 900.0, h: 500.0 });
        for (k, a) in layout.iter().enumerate() {
            for b in &layout[k + 1..] {
                if touches(a.rect, b.rect) {
                    let d = hue_distance(a.hue, b.hue);
                    assert!(d >= MIN_HUE_GAP, "{} and {} are {d:.0}° apart", many[a.node].name, many[b.node].name);
                }
            }
        }
    }

    #[test]
    fn node_layout_empty_input_is_empty() {
        // A genuinely empty directory (no entries) still yields no cells — the caller
        // draws the "Empty folder" text for that, the one case where it's true.
        assert!(node_layout(&[], Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0 }).is_empty());
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("se_tm_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn blocks(p: &Path) -> u64 {
        std::fs::metadata(p).unwrap().blocks() * 512
    }

    /// The mount table, and the filesystem `p` is on – a walker's arguments.
    fn fs(p: &Path) -> (Mounts, Option<MountFs>) {
        let mounts = Mounts::load();
        let fs = mounts.fs_of(p).cloned();
        (mounts, fs)
    }

    #[test]
    fn files_are_sized_by_allocation_at_every_level() {
        // A sparse file *reports* 1 GiB but allocates (almost) nothing; the framed
        // level (scan) and the recursive walk must agree on the allocated figure.
        let dir = scratch("alloc");
        std::fs::create_dir(dir.join("sub")).unwrap();
        let sparse = std::fs::File::create(dir.join("sub/sparse")).unwrap();
        sparse.set_len(1 << 30).unwrap();
        std::fs::write(dir.join("sub/small"), b"x").unwrap();
        std::fs::write(dir.join("small"), b"x").unwrap();
        let want = blocks(&dir.join("sub/sparse")) + blocks(&dir.join("sub/small"));
        assert!(want < 1 << 20, "sparse file should allocate little, got {want}");

        let cancelled = || false;
        let (mounts, on) = fs(&dir);
        let info = Walker::new(&mounts, on, &cancelled).walk_root(&dir.join("sub")).unwrap();
        assert_eq!(info.size, want);
        assert_eq!(info.counts(), (2, 0));

        let scan = scan_dir(&dir);
        let small = scan.entries.iter().find(|e| e.name == "small").unwrap();
        assert_eq!(small.size, blocks(&dir.join("small")));
        let sub = scan.entries.iter().find(|e| e.name == "sub").unwrap();
        assert_eq!(sub.kind, EntryKind::Dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hard_links_count_once_and_partial_totals_arent_cached() {
        // root/a/f and root/b/g are one inode. Walking root counts it once; the
        // subdirectory that met it second is short of it and must not be cached.
        let root = scratch("links");
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(root.join("a/f"), vec![7u8; 64 * 1024]).unwrap();
        std::fs::hard_link(root.join("a/f"), root.join("b/g")).unwrap();
        let one = blocks(&root.join("a/f"));

        let cancelled = || false;
        let (mounts, on) = fs(&root);
        let mut walker = Walker::new(&mounts, on.clone(), &cancelled);
        let info = walker.walk_root(&root).unwrap();
        assert_eq!(info.size, one, "the shared inode is counted once");
        let cached: HashMap<PathBuf, DirInfo> = walker.into_cacheable().into_iter().collect();
        assert_eq!(cached[&root].size, one);
        let (a, b) = (cached.get(&root.join("a")), cached.get(&root.join("b")));
        assert!(a.is_some() != b.is_some(), "exactly one subdir holds the counted link");
        assert_eq!(a.or(b).unwrap().size, one);

        // Walked alone, each subdirectory owns the file.
        let mut alone = Walker::new(&mounts, on, &cancelled);
        assert_eq!(alone.walk_root(&root.join("b")).unwrap().size, one);

        // Two links in the framed directory itself: the scan counts one.
        std::fs::hard_link(root.join("a/f"), root.join("h1")).unwrap();
        std::fs::hard_link(root.join("a/f"), root.join("h2")).unwrap();
        let scan = scan_dir(&root);
        let total: u64 = scan.entries.iter().filter(|e| e.name.starts_with('h')).map(|e| e.size).sum();
        assert_eq!(total, one);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unreadable_folders_are_counted_as_left_out() {
        // root/open/f counts; root/open/locked can't be read, which the totals of
        // open and root both report.
        let root = scratch("unreadable");
        std::fs::create_dir_all(root.join("open/locked")).unwrap();
        std::fs::write(root.join("open/f"), vec![1u8; 8192]).unwrap();
        let mode = |m| std::os::unix::fs::PermissionsExt::from_mode(m);
        std::fs::set_permissions(root.join("open/locked"), mode(0o000)).unwrap();
        let cancelled = || false;
        let (mounts, on) = fs(&root);
        let mut walker = Walker::new(&mounts, on, &cancelled);
        let info = walker.walk_root(&root).unwrap();
        let cached: HashMap<PathBuf, DirInfo> = walker.into_cacheable().into_iter().collect();
        std::fs::set_permissions(root.join("open/locked"), mode(0o755)).unwrap();
        assert_eq!(info.size, blocks(&root.join("open/f")));
        if unsafe { libc::geteuid() } != 0 {
            let one = LeftOut { unreadable: 1, ..LeftOut::default() };
            assert_eq!(info.left_out, one);
            assert_eq!(cached[&root.join("open")].left_out, one);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_behind_a_symlink_keeps_its_mounts() {
        // `link -> /`: the columns keep the link in the path, which the mount table
        // doesn't know; `link/proc` must still be a mount, not walked as a folder.
        let root = scratch("symlinked");
        std::os::unix::fs::symlink("/", root.join("link")).unwrap();
        let scan = scan_dir(&root.join("link"));
        let proc = scan.entries.iter().find(|e| e.name == "proc").map(|e| e.kind);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(proc, Some(EntryKind::Mount));
    }

    #[test]
    fn root_level_counts_subvolumes_of_its_own_disk() {
        // On this machine's own mounts: `/proc` is never a cell; a `/home` that is
        // another subvolume of the root's disk is one, and the header gets the
        // disk's used space. Elsewhere (CI) only the first part applies.
        let scan = scan_dir(Path::new("/"));
        let kind = |name: &str| scan.entries.iter().find(|e| e.name == name).map(|e| e.kind);
        assert_eq!(kind("proc"), Some(EntryKind::Mount));
        let mounts = Mounts::load();
        let (root, home) = (mounts.fs_of(Path::new("/")), mounts.fs_of(Path::new("/home")));
        let same_disk = root.is_some() && root == home && root.is_some_and(|f| f.source.starts_with('/'));
        if same_disk {
            assert_eq!(kind("home"), Some(EntryKind::Dir));
            assert!(scan.notes.disk_used.is_some_and(|u| u > 0));
        }
    }

    #[test]
    fn walked_totals_go_stale_after_the_recount_age() {
        let root = scratch("stale");
        let cancelled = || false;
        let (mounts, on) = fs(&root);
        let info = Walker::new(&mounts, on, &cancelled).walk_root(&root).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(!info.is_stale(), "a fresh walk is current");
        let old = std::time::Instant::now().checked_sub(RECOUNT_AFTER + std::time::Duration::from_secs(1));
        if let Some(old) = old {
            assert!(DirInfo { counted_at: Some(old), ..info }.is_stale());
        }
        assert!(DirInfo::default().is_stale(), "never counted is stale");
    }

    #[test]
    fn cancelled_walk_caches_nothing() {
        let root = scratch("cancel");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/f"), b"x").unwrap();
        let cancelled = || true;
        let (mounts, on) = fs(&root);
        let mut walker = Walker::new(&mounts, on, &cancelled);
        assert_eq!(walker.walk_root(&root), None);
        assert!(walker.into_cacheable().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_entry_is_revalidated_by_inode_and_mtime() {
        let root = scratch("valid");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let cancelled = || false;
        let (mounts, on) = fs(&root);
        let info = Walker::new(&mounts, on.clone(), &cancelled).walk_root(&root.join("sub")).unwrap();
        let entry = |root: &Path| {
            scan_dir(root).entries.into_iter().find(|e| e.name == "sub").unwrap()
        };
        assert!(info.matches(&entry(&root)));
        // A new entry in it moves its mtime → the cached total no longer applies.
        std::thread::sleep(std::time::Duration::from_millis(5));
        std::fs::write(root.join("sub/new"), vec![1u8; 4096]).unwrap();
        assert!(!info.matches(&entry(&root)));
        // Replaced by a different directory of the same name → new inode.
        let info = Walker::new(&mounts, on, &cancelled).walk_root(&root.join("sub")).unwrap();
        std::fs::remove_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir(root.join("other")).unwrap(); // keep the old inode from being reused
        std::fs::create_dir(root.join("sub")).unwrap();
        assert!(!info.matches(&entry(&root)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
