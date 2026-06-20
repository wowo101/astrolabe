# Handoff — motion work to (re)build

Two "feel" features to build in a fresh session: the treemap **zoom animation**
(first attempt reverted) and the browser **scroll boundary bounce** (not started).
For each: the requirements, the status quo ante (the baseline now in `main`), and
implementation notes. Companion to `DESIGN.md` (P1 native feel, P7 treemap).

---

## 1. Treemap zoom animation

### Requirements (intended behaviour)
The treemap is a zoomable single-level map: the current directory is a glowing
frame + its children; click a child dir → zoom in (it becomes the frame); click
the frame → go up (DESIGN P7). When the framed directory changes **by one level**,
the transition should be **animated** so the area reshaping is legible:

- **Zoom in (to child C):** the new content (C's children) appears to *emerge from
  where C's cell was* and expand to fill the map.
- **Zoom out (to parent P):** the current content appears to *shrink back into the
  cell C now occupies* within P's layout, with P's other children appearing around it.
- **Only single-level parent/child transitions animate.** Sibling switches and
  arbitrary jumps swap instantly.
- Eased, ~150–250 ms. Must not block the UI; must survive rapid navigation.

### Status quo ante (current baseline in `main`)
- **Instant, no animation.** `Treemap::show(dir)` recomputes children + redraws
  immediately. Working; just not animated.
- Code: `src/treemap.rs`. The map is a `gtk::DrawingArea` (`self.area`) inside a
  `gtk::Box` (`self.widget`) with a header `gtk::Label`. State: `nodes:
  Rc<RefCell<Vec<Node>>>`, `current: Rc<RefCell<Option<PathBuf>>>`, `hover:
  Rc<RefCell<Option<PathBuf>>>`, `sizes` cache. Layout: `node_layout()` →
  `squarify()`; cells in `children_rect()`; hit-test `child_at()`. Cross-modal
  hover is present and working (`set_hover`, the motion controller, `on_hover`).
- `show()` is called from `App::refresh_treemap()` (on `go_to`, `ColumnSelected`,
  `ToggleTreemap`) and from `AppMsg::TreemapActivate` (map clicks → drill / go up),
  in `src/app.rs`.

### The reverted attempt (commit `81330f7`) — what it did and what to check
Approach: in `show()`, detect child-vs-parent of the previously-framed dir and
compute a **focal** cell rect (the child's rect in the old layout for zoom-in; the
old dir's rect in the new layout for zoom-out), normalized 0..1. A
`WidgetExt::add_tick_callback` eased `t` 0→1; `draw()` applied a cairo transform
mapping the children area `inner` → `lerp(focal→full)` (in) / `lerp(expanded→full)`
(out). It did not look right. Prime suspects when redoing:

1. **`add_tick_callback` lifetime** — the returned `TickCallbackId` was dropped
   immediately. Confirm whether dropping it cancels the callback (if so, `t` never
   advances and you'd see a single static frame). If so, retain the id, or drive the
   animation with `glib::timeout_add_local` / an `adw` animation instead.
2. **Trigger detection** — `dir.parent() == Some(old.as_path())` /
   `old.parent() == Some(dir)`. Verify `old` vs `new` are what you expect at
   `show()` time for each call path (TreemapActivate vs ColumnSelected vs go_to),
   and that `rect_of` actually finds the focal cell (path equality, full paths).
3. **Transform / clip math** — re-derive the `inner→target` map and the clip;
   double-check `expanded()` for zoom-out; decide whether the glow frame and header
   should stay static (they were drawn after the transform restore).
4. **Squarified aspect dependence** — the focal was computed at show-time widget
   size and reused at draw-time; fine without a resize mid-animation, but note it.

See `git show 81330f7` for the full diff to salvage or discard.

### Suggested approach for the redo
- First make a tick actually fire and log `t` each frame; fix the callback lifetime.
- Consider a robust first cut (cross-fade + uniform scale-from-focal), validated
  visually, before the precise squarified morph.
- The ideal ("areas morph into place") interpolates per-cell rects across the old
  and new layouts, matching cells by path where they persist — more work, nicer.

---

## 2. Browser scroll boundary bounce

### Requirements
The columns area should **rubber-band** when overscrolled past the start/end:
scrolling past the boundary moves the content a damped amount, then springs back
when the gesture stops (macOS-style). Applies to **horizontal** scrolling (the
column stack). Smooth, native feel — this is load-bearing (DESIGN P1).

### Status quo ante
- **Not implemented.** No overscroll affordance at all. Note: GTK's built-in edge
  shadow (`undershoot`/`overshoot` nodes) was deliberately *removed* in
  `src/styles.css` (to kill a stray shadow under the columns); if you want the
  shadow back as a cheaper alternative, that's where to undo it.
- The scroller is `columns_scroller` in `src/app.rs` `view!` — a
  `gtk::ScrolledWindow` (`.columns-pane`, hscroll Auto / vscroll Never). Under the
  `treemap` feature it's the start child of a vertical `gtk::Paned`; under
  `terminal` it's also inside a Paned.

### Why it's non-trivial (GTK4)
GTK4 has **no built-in overscroll/rubber-band**. A real one needs custom work:
- Intercept scroll at the boundary: `gtk::EventControllerScroll` (horizontal / both
  axes) on the scroller; detect the hadjustment at min/max + a further delta.
- Apply a **render offset** to the content — GTK4 has no widget-level transform
  setter, so options: a CSS `transform: translateX()` updated per frame (hacky), a
  `gtk::Fixed` / small custom container, or a `snapshot` override via a subclass.
- **Spring back** with `adw::SpringAnimation` (libadwaita) animating the offset → 0.
- Mind the touchpad kinetic-scroll interplay (don't fight GTK's own kinetic scroll).

### Suggested approach
Prototype with `EventControllerScroll` capturing overscroll into a damped offset,
applied via a transform container (or CSS transform), springing back with
`adw::SpringAnimation`. Validate the feel on the touchpad, not just the mouse wheel.

---

*Baseline commit for restart: `d4d70e5` (animation reverted, hover kept).*
