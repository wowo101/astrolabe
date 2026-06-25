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
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use relm4::adw;
use relm4::adw::prelude::AnimationExt;
use relm4::gtk::subclass::prelude::*;
use relm4::gtk::{self, cairo, gdk, gio, glib, graphene, gsk, prelude::*};

/// Zoom duration — a deliberate but quick reshape. Tune here.
const ZOOM_MS: u32 = 200;

/// Total wall-clock budget for sizing a directory's children (off-thread). Sizing
/// is recursive disk usage, so framing `/` would otherwise walk the whole disk and
/// "Computing…" never settles. The budget is split fairly across the children (see
/// [`Treemap::show_computing`]) so each gets a turn — a fully-walked subtree is
/// exact (and cached); one that runs out of time is shown at its partial size
/// (approximate, not cached, so a revisit refines it). Tune here.
const WALK_BUDGET: Duration = Duration::from_millis(2500);
/// Per-child floor and ceiling for that fair split, so a directory with very many
/// children still gives each a usable turn, and one with few doesn't burn the whole
/// budget on the first.
const WALK_PER_CHILD: (Duration, Duration) =
    (Duration::from_millis(120), Duration::from_millis(700));

#[derive(Clone)]
struct Node {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: f64,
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
        /// A whole-pane message (e.g. "Computing…") shown instead of cells.
        pub(super) message: RefCell<Option<String>>,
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
            let radius = self.corner_radius.get();
            let clipped = radius > 0.0;
            if clipped {
                let r = radius as f32;
                let rrect = gsk::RoundedRect::new(
                    graphene::Rect::new(0.0, 0.0, w as f32, h as f32),
                    graphene::Size::new(0.0, 0.0),
                    graphene::Size::new(0.0, 0.0),
                    graphene::Size::new(r, r),
                    graphene::Size::new(r, r),
                );
                snapshot.push_rounded_clip(&rrect);
            }

            if let Some(a) = self.anim.borrow().as_ref() {
                render_transition(snapshot, a);
            } else if let Some(msg) = self.message.borrow().as_deref() {
                render_message(snapshot, msg, w, h);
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
        *self.imp().message.borrow_mut() = None; // cells supersede any message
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

    /// Show a whole-pane message (e.g. "Computing…") instead of cells.
    fn set_message(&self, msg: Option<String>) {
        *self.imp().message.borrow_mut() = msg;
        self.invalidate_base();
        self.queue_draw();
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
    /// The MapArea wrapped in a GtkOverlay so the hover-info panel renders *in the
    /// same surface* as the map (no separate tooltip surface → no under-pointer
    /// flicker). This — not the bare `area` — is what the app parents into the pane.
    overlay: gtk::Overlay,
    header: gtk::Label,
    /// The framed (current) directory.
    current: Rc<RefCell<Option<PathBuf>>>,
    /// Reusable driver for the zoom (replayed per transition).
    animation: adw::TimedAnimation,
    sizes: Rc<RefCell<HashMap<PathBuf, u64>>>,
    /// Bumped on every `show`; a background sizing job whose generation no longer
    /// matches has been superseded and its result is discarded.
    generation: Rc<Cell<u64>>,
    /// The directory currently being sized off-thread — so a re-entrant `show`
    /// for the same dir doesn't spawn a second walk of the whole subtree.
    computing: Rc<RefCell<Option<PathBuf>>>,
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

        // The hover-info panel lives in a GtkOverlay over the MapArea — same surface
        // as the map, so it can't flicker against the pointer the way a native
        // tooltip surface does (the tooltip appears under the cursor, GTK dismisses
        // it when the pointer reaches it, it re-shows → flicker loop). The panel is
        // a persistent box we *refill* per hovered cell rather than rebuild.
        let overlay = gtk::Overlay::new();
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);
        overlay.set_child(Some(&area));

        // The hover-info panel sits in a `gtk::Fixed` overlaid on the map and is
        // placed by absolute coordinates (`Fixed::move_`), NOT widget margins.
        // Margins were the bug behind the panel jumping to random spots: GTK's
        // `Widget::measure` *includes* a widget's own margins, so measuring the panel
        // to clamp its position fed the previously-set margin back into the measured
        // size, and the next placement compounded it. In a Fixed the panel keeps zero
        // margins, so `measure` reports just its content and placement is exact.
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 2);
        panel.add_css_class("map-tip");
        panel.set_visible(false);
        // Both the layer and the panel are non-interactive, so pointer events fall
        // straight through to the MapArea beneath (same surface → its motion
        // controller keeps firing, no enter/leave churn).
        panel.set_can_target(false);
        panel.set_can_focus(false);
        let tip_layer = gtk::Fixed::new();
        tip_layer.set_can_target(false);
        tip_layer.put(&panel, 0.0, 0.0);
        overlay.add_overlay(&tip_layer);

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

        // Hover: brighten the cell under the pointer, report it to the app, and
        // drive the in-surface info panel — show it positioned near (but never
        // under) the pointer on a cell, hide it over a gap or on leave, refill its
        // content only when the hovered cell changes. One hit-test per motion event
        // serves all three (highlight, cross-modal callback, info panel).
        {
            let area_ref = area.clone();
            let on_hover = std::rc::Rc::new(on_hover);
            let motion = gtk::EventControllerMotion::new();
            {
                let area_ref = area_ref.clone();
                let on_hover = on_hover.clone();
                let panel = panel.clone();
                let tip_layer = tip_layer.clone();
                motion.connect_motion(move |_, x, y| {
                    let cell = area_ref.cell_at(x, y);
                    let new = cell.map(|i| area_ref.imp().nodes.borrow()[i].path.clone());
                    // Only act when the hovered cell *changes* (set_hover reports it).
                    // Positioning the panel on every motion would relayout it each
                    // frame and leave a lagging ghost at its previous spot ("two copies
                    // following the pointer"); anchoring it once per cell (like a
                    // tooltip) avoids that. This also drives the highlight and the
                    // cross-modal callback.
                    if !area_ref.set_hover(new.clone()) {
                        return;
                    }
                    on_hover(new);
                    match cell {
                        Some(i) => {
                            let (path, is_dir, size) = {
                                let nodes = area_ref.imp().nodes.borrow();
                                let n = &nodes[i];
                                (n.path.clone(), n.is_dir, n.size as u64)
                            };
                            fill_hover_info(&panel, &path, is_dir, size);
                            panel.set_visible(true); // visible first → measure() is valid
                            position_panel(&tip_layer, &panel, &area_ref, x, y);
                        }
                        None => panel.set_visible(false),
                    }
                });
            }
            {
                let area_ref = area_ref.clone();
                let on_hover = on_hover.clone();
                let panel = panel.clone();
                motion.connect_leave(move |_| {
                    panel.set_visible(false);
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
            let panel = panel.clone();
            let click = gtk::GestureClick::new();
            click.connect_pressed(move |_, _, x, y| {
                // A click drills in / goes up, replacing the node set — so the panel's
                // current content is about to be stale (and no motion fires for a
                // still click). Hide it; the next pointer move refills it if needed.
                panel.set_visible(false);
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
            overlay,
            header,
            current,
            animation,
            sizes: Rc::new(RefCell::new(HashMap::new())),
            generation: Rc::new(Cell::new(0)),
            computing: Rc::new(RefCell::new(None)),
        }
    }

    /// Hand out the header label and the map area, so the app can host the **header
    /// in an always-visible seam bar** (with the collapse toggle) and the **area in
    /// the collapsible pane**. The second element is the **overlay** wrapping the
    /// MapArea (so the hover-info panel renders over the map in the same surface),
    /// not the bare MapArea — but the component keeps driving the area/header
    /// directly via `self.area`/`self.header`. Call once, at layout time.
    pub fn take_parts(&self) -> (gtk::Label, gtk::Widget) {
        (self.header.clone(), self.overlay.clone().upcast())
    }

    /// Update just the seam header (name + cached size if known) without laying out
    /// the area — used while the map is collapsed, so the chrome still tracks the
    /// current directory.
    pub fn frame_label(&self, dir: &Path) {
        let total = build_children(dir, &self.sizes.borrow(), None)
            .ok()
            .map(|c| c.iter().map(|n| n.size as u64).sum());
        write_header(&self.header, dir, total, false);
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
        // fires several) would otherwise bump the generation and re-walk the whole
        // subtree. Let the in-flight job finish and render.
        if self.computing.borrow().as_deref() == Some(dir) {
            return;
        }
        // Invalidate any in-flight sizing job (we're showing something new).
        self.generation.set(self.generation.get() + 1);

        let built = build_children(dir, &self.sizes.borrow(), None);
        match built {
            Ok(children) => self.show_ready(dir, children),
            Err(missing) => self.show_computing(dir, missing),
        }
    }

    /// Render `dir` with its (fully-sized) `children`, animating a single-level
    /// parent/child move from the previously-framed dir.
    fn show_ready(&self, dir: &Path, children: Vec<Node>) {
        *self.computing.borrow_mut() = None; // settled render, nothing in flight here
        let old_dir = self.current.borrow().clone();
        let old_nodes = self.area.nodes_snapshot();
        let total: u64 = children.iter().map(|n| n.size as u64).sum();
        write_header(&self.header, dir, Some(total), false);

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

    /// Frame `dir` but its child-directory sizes aren't cached yet: show
    /// "Computing…" and walk `missing` (recursively, caching every descendant)
    /// off the main thread, then render once the result for *this* `show` arrives.
    fn show_computing(&self, dir: &Path, missing: Vec<PathBuf>) {
        let gen = self.generation.get();
        let dir = dir.to_path_buf();
        *self.current.borrow_mut() = Some(dir.clone());
        *self.computing.borrow_mut() = Some(dir.clone());
        write_header(&self.header, &dir, None, false);
        self.area.clear_anim();
        self.area.set_message(Some("Computing…".into()));

        let handle = gio::spawn_blocking(move || {
            // Split the budget fairly across the children so each gets a turn (a
            // single huge child can't starve the rest), clamped per child. `out`
            // collects authoritative (fully-walked) subtree sizes; `partial` holds
            // every child's total — exact if it finished, approximate if it timed
            // out — so none vanishes from the map.
            let per_child = (WALK_BUDGET / missing.len().max(1) as u32)
                .clamp(WALK_PER_CHILD.0, WALK_PER_CHILD.1);
            let mut out = HashMap::new();
            let mut partial = HashMap::new();
            let mut complete = true;
            for d in &missing {
                let (size, done) = walk_sizes(d, &mut out, Instant::now() + per_child);
                partial.insert(d.clone(), size);
                complete &= done;
            }
            (out, partial, complete)
        });

        let sizes = self.sizes.clone();
        let area = self.area.clone();
        let header = self.header.clone();
        let generation = self.generation.clone();
        let computing = self.computing.clone();
        glib::spawn_future_local(async move {
            let (out, partial, complete) = handle.await.unwrap_or_default();
            // Populate the cache even if we've been superseded (idempotent, and it
            // spares the next visit a re-walk).
            sizes.borrow_mut().extend(out);
            // A newer `show` now owns the computing flag and the render.
            if generation.get() != gen {
                return;
            }
            *computing.borrow_mut() = None;
            // Fast path: every child fully sized → render straight from the cache.
            // Otherwise overlay the approximate child totals (without cloning the
            // cache) so a budget-truncated directory still shows at its partial
            // size, and mark the header `~`.
            let overlay = (!complete).then_some(&partial);
            let children = build_children(&dir, &sizes.borrow(), overlay).unwrap_or_default();
            let total: u64 = children.iter().map(|n| n.size as u64).sum();
            write_header(&header, &dir, Some(total), !complete);
            area.set_nodes(children); // clears the "Computing…" message
        });
    }
}

/// Name in full shade; size (or "…" while computing) in the toned-down cell shade.
/// `partial` prefixes the size with `~` when the walk was budget-truncated, so an
/// approximate root-level total reads as approximate rather than exact.
fn write_header(header: &gtk::Label, dir: &Path, total: Option<u64>, partial: bool) {
    let size = match total {
        Some(t) => {
            let prefix = if partial { "~" } else { "" };
            format!("{prefix}{}", crate::util::format_size(t))
        }
        None => "…".to_string(),
    };
    header.set_markup(&format!(
        "{}  <span alpha=\"55%\">{}</span>",
        glib::markup_escape_text(&name_of(dir)),
        size
    ));
}

/// Refill the persistent hover-info panel for a map cell: the cell's name in bold,
/// then a few `key  value` rows — a directory's item counts and total size, or a
/// file's type / size / modified time (the same facts the preview panel shows).
/// `du_size` is the cell's area size (recursive for a directory). The panel is
/// reused across hovers (an in-surface overlay child, not a fresh tooltip widget),
/// so we clear its rows and repopulate rather than build a new box each time.
fn fill_hover_info(panel: &gtk::Box, path: &Path, is_dir: bool, du_size: u64) {
    // Drop the previous cell's rows before refilling.
    while let Some(child) = panel.first_child() {
        panel.remove(&child);
    }

    let title = gtk::Label::builder().xalign(0.0).build();
    title.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(&name_of(path))));
    panel.append(&title);

    // A dim `key`, a normal `value`, left-aligned on one row.
    let row = |key: &str, value: &str| {
        let label = gtk::Label::builder().xalign(0.0).build();
        label.set_markup(&format!(
            "<span alpha=\"60%\">{}</span>  {}",
            glib::markup_escape_text(key),
            glib::markup_escape_text(value)
        ));
        panel.append(&label);
    };

    if is_dir {
        let (files, dirs) = count_dir_entries(path);
        row("Contents", &format!("{files} files, {dirs} folders"));
        row("Size", &crate::util::format_size(du_size));
    } else {
        // Mirror the preview's metadata footer: type, (apparent) size, modified.
        if let Ok(info) = gio::File::for_path(path).query_info(
            "standard::content-type,standard::size,time::modified",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        ) {
            if let Some(ct) = info.content_type() {
                row("Type", &ct);
            }
            row("Size", &crate::util::format_size(info.size().max(0) as u64));
            if let Some(dt) = info.modification_date_time() {
                if let Ok(s) = dt.format("%Y-%m-%d %H:%M") {
                    row("Modified", &s);
                }
            }
        } else {
            row("Size", &crate::util::format_size(du_size));
        }
    }
}

/// Offset of the hover-info panel from the pointer (px). Down-right unless that
/// would clip, then it flips — see [`tip_position`].
const HOVER_OFFSET: f64 = 14.0;

/// Place the hover-info panel within `layer` (the `gtk::Fixed` over the map) near
/// the pointer `(x, y)`. The panel must already be visible so `measure` reports its
/// real content size (an invisible widget measures as zero). Positioning is by
/// absolute `Fixed::move_` coordinates, so the panel keeps zero margins and `measure`
/// can't feed its own position back into the size.
fn position_panel(layer: &gtk::Fixed, panel: &gtk::Box, area: &MapArea, x: f64, y: f64) {
    let (aw, ah) = (area.width() as f64, area.height() as f64);
    let pw = panel.measure(gtk::Orientation::Horizontal, -1).1 as f64;
    let ph = panel.measure(gtk::Orientation::Vertical, -1).1 as f64;
    let (left, top) = tip_position(x, y, pw, ph, aw, ah, HOVER_OFFSET);
    tracing::debug!(x, y, pw, ph, aw, ah, left, top, "treemap hover panel position");
    layer.move_(panel, left, top);
}

/// Pure placement math for the hover-info panel: put its top-left `offset` px
/// down-right of the pointer `(x, y)`, but **flip to the opposite side** of the
/// pointer when that would overflow the area's right/bottom edge (area `aw`×`ah`,
/// panel `pw`×`ph`), clamped to `≥ 0` so it always stays within the map and never
/// sits under the cursor. Pure → unit-tested without a display.
fn tip_position(x: f64, y: f64, pw: f64, ph: f64, aw: f64, ah: f64, offset: f64) -> (f64, f64) {
    let left = if x + offset + pw <= aw {
        x + offset
    } else {
        (x - offset - pw).max(0.0)
    };
    let top = if y + offset + ph <= ah {
        y + offset
    } else {
        (y - offset - ph).max(0.0)
    };
    (left, top)
}

/// Count a directory's *direct* children, split into files and sub-directories
/// (cheap, non-recursive — for the hover panel). An unreadable dir reads as empty.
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
        let (red, green, blue) = color_for(&nodes[*i]);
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
    let cr = snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32));

    // Nothing to map: an empty directory (or one whose content is all zero-byte).
    if nodes.is_empty() {
        centered_dim_text(&cr, "Empty", w, h);
        return;
    }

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

/// A small dark pill with `text`, centred near the bottom of the map.
fn draw_overlay(cr: &cairo::Context, text: &str, w: f64, h: f64) {
    cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(13.0);
    let Ok(ext) = cr.text_extents(text) else {
        return;
    };
    let pad = 8.0;
    let bw = ext.width() + 2.0 * pad;
    let bh = ext.height() + 2.0 * pad;
    let bx = (w - bw) / 2.0;
    let by = h - bh - 10.0;
    cr.rectangle(bx, by, bw, bh);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
    let _ = cr.fill();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
    cr.move_to(bx + pad - ext.x_bearing(), by + pad - ext.y_bearing());
    let _ = cr.show_text(text);
}

/// A dim, centred whole-pane message (e.g. "Computing…").
fn render_message(snapshot: &gtk::Snapshot, msg: &str, w: f64, h: f64) {
    let cr = snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32));
    centered_dim_text(&cr, msg, w, h);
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

/// Build the child cells for `dir` from **already-cached** directory sizes
/// (read-only). Files are sized cheaply from metadata. Returns `Err(missing)`
/// listing the child directories whose recursive size isn't cached yet — the
/// caller walks those off-thread. An unreadable `dir` is simply empty.
///
/// `overlay` is consulted after `sizes` for a directory's size — used to render a
/// budget-truncated walk from the worker's *approximate* child totals without
/// cloning the whole authoritative cache (the partials must not be cached).
fn build_children(
    dir: &Path,
    sizes: &HashMap<PathBuf, u64>,
    overlay: Option<&HashMap<PathBuf, u64>>,
) -> Result<Vec<Node>, Vec<PathBuf>> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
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
            match sizes.get(&path).or_else(|| overlay.and_then(|o| o.get(&path))) {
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
        });
    }
    if missing.is_empty() {
        Ok(nodes)
    } else {
        Err(missing)
    }
}

/// The standard Linux pseudo-filesystem mount points — never real storage, slow to
/// walk (`/proc`, `/sys` are huge), and `/proc` reports fake sizes. Excluded from
/// the disk-usage walk. (Real mounts like a separate `/home` are *not* here, so
/// they're still counted — only virtual filesystems are dropped.)
fn is_pseudo_fs(path: &Path) -> bool {
    matches!(path.to_str(), Some("/proc" | "/sys" | "/dev" | "/run"))
}

/// Recursive disk usage of `root` up to `deadline`, recording **every** directory's
/// total in `out` (so one walk populates the whole subtree cache), skipping symlinks
/// (loop-safe). Returns `(total, complete)`: `complete` is false if the deadline cut
/// the walk short. Pure + `Send` — runs on a worker thread.
///
/// A directory's size is cached in `out` **only when its subtree fully completed**,
/// so a budget-truncated (approximate) total never poisons the cache — a later visit
/// re-walks and refines it, and any descendant subtree that *did* finish in time
/// stays cached. The caller renders a truncated child at its partial total so it
/// still appears on the map.
///
/// Reflects **real storage**, two corrections:
/// - **Allocated size, not apparent.** We sum `blocks * 512` (what each file
///   actually occupies), not `len()` (the reported `st_size`). Sparse files and
///   especially `/proc` entries (e.g. `/proc/kcore` *reports* ~128 TB but allocates
///   nothing) otherwise swamp the map with space that doesn't exist.
/// - **Skip pseudo-filesystems** (see `is_pseudo_fs`) — virtual, not storage, and
///   the slow part of a root-level walk.
fn walk_sizes(root: &Path, out: &mut HashMap<PathBuf, u64>, deadline: Instant) -> (u64, bool) {
    if is_pseudo_fs(root) {
        out.insert(root.to_path_buf(), 0);
        return (0, true);
    }
    let mut total = 0u64;
    let mut complete = true;
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            if Instant::now() >= deadline {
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
                let (sub, sub_complete) = walk_sizes(&entry.path(), out, deadline);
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

/// Draw one cell (fill + border + name/size label) into `r`. Used for the static
/// (settled) map; animation layers are built from GSK color nodes (text-free).
fn draw_cell(cr: &cairo::Context, node: &Node, r: Rect, state: CellState) {
    let (mut red, mut green, mut blue) = color_for(node);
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

    // Directory marker: a "›" in the top-right corner (drillable — same affordance
    // as the browser rows). Files get nothing; the absence is the signal. Shown
    // even on cells too small for a name.
    if node.is_dir && r.w > 14.0 && r.h > 12.0 {
        cr.save().ok();
        cr.rectangle(r.x, r.y, r.w, r.h);
        cr.clip();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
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
        cr.set_source_rgb(0.97, 0.97, 0.97);
        cr.move_to(r.x + 5.0, r.y + 12.0);
        let _ = cr.show_text(&node.name);
        if r.h > 32.0 {
            cr.set_source_rgba(0.95, 0.95, 0.95, 0.6);
            cr.move_to(r.x + 5.0, r.y + 26.0);
            let _ = cr.show_text(&crate::util::format_size(node.size as u64));
        }
        cr.restore().ok();
    }
}

/// Squarified layout (Bruls/Huizing/van Wijk) of `nodes` (by size) into `rect`.
fn node_layout(nodes: &[Node], rect: Rect) -> Vec<(usize, Rect)> {
    let total: f64 = nodes.iter().map(|n| n.size).sum();
    if total <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    order.sort_by(|&a, &b| {
        nodes[b]
            .size
            .partial_cmp(&nodes[a].size)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let scale = (rect.w * rect.h) / total;
    let areas: Vec<f64> = order.iter().map(|&i| nodes[i].size * scale).collect();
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

    // Hover-info panel placement (`tip_position`): all values are integral, so exact
    // float equality is fine. Area is 1000×1000, panel 150×80, offset 14 unless noted.
    #[test]
    fn tip_sits_below_right_when_there_is_room() {
        assert_eq!(
            tip_position(100.0, 100.0, 150.0, 80.0, 1000.0, 1000.0, 14.0),
            (114.0, 114.0)
        );
    }

    #[test]
    fn tip_flips_left_near_right_edge() {
        // 950 + 14 + 150 = 1114 > 1000 → flip: 950 - 14 - 150 = 786.
        assert_eq!(
            tip_position(950.0, 100.0, 150.0, 80.0, 1000.0, 1000.0, 14.0),
            (786.0, 114.0)
        );
    }

    #[test]
    fn tip_flips_up_near_bottom_edge() {
        // 980 + 14 + 80 = 1074 > 1000 → flip: 980 - 14 - 80 = 886.
        assert_eq!(
            tip_position(100.0, 980.0, 150.0, 80.0, 1000.0, 1000.0, 14.0),
            (114.0, 886.0)
        );
    }

    #[test]
    fn tip_clamps_to_zero_when_panel_exceeds_area() {
        // Panel larger than the area near the origin: both sides clip, so clamp to 0
        // (never positions the panel off-screen / outside the map).
        assert_eq!(
            tip_position(10.0, 10.0, 5000.0, 5000.0, 800.0, 600.0, 14.0),
            (0.0, 0.0)
        );
    }
}
