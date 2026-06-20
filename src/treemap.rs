//! Treemap view (the `treemap` feature) — the "insight" faculty (DESIGN.md P7).
//!
//! A zoomable, single-level map: it shows **one directory as a glowing frame and
//! its children** (area ∝ disk usage). Clicking a child directory zooms in (it
//! becomes the new frame); clicking the frame itself goes up a level. The
//! browser carries the deeper hierarchy, so the map stays one level deep instead
//! of nesting many — the standard zoomable-treemap interaction. The map is
//! synced to the browser selection.
//!
//! Directory sizes are cached so re-walking as you navigate stays cheap.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::gtk::{self, cairo, glib, prelude::*};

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

impl Rect {
    fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Zoom transition: `focal` (normalized 0..1 within the children area) is the
/// framed child's rect that the new content grows *from* (zoom in) or shrinks
/// *to* (zoom out); `t` runs 0→1.
#[derive(Clone, Copy)]
struct Anim {
    focal: Rect,
    t: f64,
    zoom_in: bool,
}

pub struct Treemap {
    /// Header (framed dir name, in the seam chrome) on top of the drawing area.
    pub widget: gtk::Box,
    area: gtk::DrawingArea,
    header: gtk::Label,
    /// The framed (current) directory.
    current: Rc<RefCell<Option<PathBuf>>>,
    /// Its children (flat — one level).
    nodes: Rc<RefCell<Vec<Node>>>,
    /// Path highlighted by hover (from the map or the browser).
    hover: Rc<RefCell<Option<PathBuf>>>,
    /// Active zoom transition, if any.
    anim: Rc<RefCell<Option<Anim>>>,
    sizes: Rc<RefCell<HashMap<PathBuf, u64>>>,
}

impl Treemap {
    /// `on_activate(path, is_dir)`: a child rectangle (drill in) or the frame
    /// itself (`path` == the current dir → the app treats it as "go up").
    /// `on_hover(path)`: the child under the pointer (cross-modal highlight).
    pub fn new(
        on_activate: impl Fn(PathBuf, bool) + 'static,
        on_hover: impl Fn(Option<PathBuf>) + 'static,
    ) -> Self {
        let area = gtk::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.add_css_class("treemap");

        let current: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        let nodes: Rc<RefCell<Vec<Node>>> = Rc::new(RefCell::new(Vec::new()));
        let hover: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        let anim: Rc<RefCell<Option<Anim>>> = Rc::new(RefCell::new(None));

        {
            let nodes = nodes.clone();
            let hover = hover.clone();
            let anim = anim.clone();
            area.set_draw_func(move |_, cr, w, h| {
                draw(
                    cr,
                    w as f64,
                    h as f64,
                    &nodes.borrow(),
                    hover.borrow().as_deref(),
                    *anim.borrow(),
                );
            });
        }

        // Hover: brighten the cell under the pointer and report it to the app.
        {
            let nodes = nodes.clone();
            let hover = hover.clone();
            let area_ref = area.clone();
            let on_hover = std::rc::Rc::new(on_hover);
            let motion = gtk::EventControllerMotion::new();
            {
                let nodes = nodes.clone();
                let hover = hover.clone();
                let area_ref = area_ref.clone();
                let on_hover = on_hover.clone();
                motion.connect_motion(move |_, x, y| {
                    let rect = Rect {
                        x: 0.0,
                        y: 0.0,
                        w: area_ref.width() as f64,
                        h: area_ref.height() as f64,
                    };
                    let new = {
                        let nb = nodes.borrow();
                        child_at(&nb, rect, x, y).map(|i| nb[i].path.clone())
                    };
                    if *hover.borrow() != new {
                        *hover.borrow_mut() = new.clone();
                        area_ref.queue_draw();
                        on_hover(new);
                    }
                });
            }
            {
                let hover = hover.clone();
                let area_ref = area_ref.clone();
                let on_hover = on_hover.clone();
                motion.connect_leave(move |_| {
                    if hover.borrow().is_some() {
                        *hover.borrow_mut() = None;
                        area_ref.queue_draw();
                        on_hover(None);
                    }
                });
            }
            area.add_controller(motion);
        }

        {
            let current = current.clone();
            let nodes = nodes.clone();
            let area_ref = area.clone();
            let click = gtk::GestureClick::new();
            click.connect_pressed(move |_, _, x, y| {
                let rect = Rect {
                    x: 0.0,
                    y: 0.0,
                    w: area_ref.width() as f64,
                    h: area_ref.height() as f64,
                };
                let nodes = nodes.borrow();
                match child_at(&nodes, rect, x, y) {
                    // A child rectangle → drill into it.
                    Some(i) => on_activate(nodes[i].path.clone(), nodes[i].is_dir),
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

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.append(&header);
        widget.append(&area);

        Treemap {
            widget,
            area,
            header,
            current,
            nodes,
            hover,
            anim,
            sizes: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    fn start_anim(&self, a: Anim) {
        *self.anim.borrow_mut() = Some(a);
        let anim = self.anim.clone();
        self.area.add_tick_callback(move |area, _clock| {
            let cont = match anim.borrow_mut().as_mut() {
                Some(a) => {
                    a.t += 0.10;
                    a.t < 1.0
                }
                None => false,
            };
            if !cont {
                *anim.borrow_mut() = None;
            }
            area.queue_draw();
            if cont {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// Highlight the cell for `path` (driven by a hover in the browser).
    pub fn set_hover(&self, path: Option<PathBuf>) {
        if *self.hover.borrow() != path {
            *self.hover.borrow_mut() = path;
            self.area.queue_draw();
        }
    }

    /// Frame `dir` and show its children, animating the zoom when `dir` is the
    /// parent or a child of the previously framed directory.
    pub fn show(&self, dir: &Path) {
        let old_dir = self.current.borrow().clone();
        let children = {
            let mut sizes = self.sizes.borrow_mut();
            compute_children(dir, &mut sizes)
        };
        let total: u64 = children.iter().map(|n| n.size as u64).sum();

        // Work out the zoom focal rect (against the current widget size).
        let mut anim = None;
        let (w, h) = (self.area.width() as f64, self.area.height() as f64);
        if w > 1.0 && h > 1.0 {
            let inner = children_rect(w, h);
            if let Some(old) = &old_dir {
                if dir.parent() == Some(old.as_path()) {
                    // Zoom in: where the new dir sat in the old layout.
                    if let Some(r) = rect_of(&self.nodes.borrow(), dir, inner) {
                        anim = Some(Anim { focal: normalize(r, inner), t: 0.0, zoom_in: true });
                    }
                } else if old.parent() == Some(dir) {
                    // Zoom out: where the old dir sits in the new layout.
                    if let Some(r) = rect_of(&children, old, inner) {
                        anim = Some(Anim { focal: normalize(r, inner), t: 0.0, zoom_in: false });
                    }
                }
            }
        }

        *self.nodes.borrow_mut() = children;
        *self.current.borrow_mut() = Some(dir.to_path_buf());
        // Name in full shade, size in the same toned-down shade as the cells.
        self.header.set_markup(&format!(
            "{}  <span alpha=\"55%\">{}</span>",
            glib::markup_escape_text(&name_of(dir)),
            crate::util::format_size(total)
        ));

        match anim {
            Some(a) => self.start_anim(a),
            None => self.area.queue_draw(),
        }
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn compute_children(dir: &Path, sizes: &mut HashMap<PathBuf, u64>) -> Vec<Node> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut nodes = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let is_dir = file_type.is_dir();
        let path = entry.path();
        let size = if is_dir {
            dir_size(&path, sizes)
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
    nodes
}

/// Recursive disk usage, memoised, skipping symlinks (loop-safe).
fn dir_size(root: &Path, sizes: &mut HashMap<PathBuf, u64>) -> u64 {
    if let Some(&cached) = sizes.get(root) {
        return cached;
    }
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                total += dir_size(&entry.path(), sizes);
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    sizes.insert(root.to_path_buf(), total);
    total
}

/// The children area (below the title strip), where child rectangles live.
fn children_rect(w: f64, h: f64) -> Rect {
    // Small inset so the glow border doesn't overlap the cells.
    Rect {
        x: 3.0,
        y: 3.0,
        w: w - 6.0,
        h: h - 6.0,
    }
}

/// The rect of the cell for `path` in `nodes` laid out within `inner`.
fn rect_of(nodes: &[Node], path: &Path, inner: Rect) -> Option<Rect> {
    node_layout(nodes, inner)
        .into_iter()
        .find(|(i, _)| nodes[*i].path == path)
        .map(|(_, r)| r)
}

fn normalize(r: Rect, inner: Rect) -> Rect {
    Rect {
        x: (r.x - inner.x) / inner.w,
        y: (r.y - inner.y) / inner.h,
        w: r.w / inner.w,
        h: r.h / inner.h,
    }
}

fn denormalize(n: Rect, inner: Rect) -> Rect {
    Rect {
        x: inner.x + n.x * inner.w,
        y: inner.y + n.y * inner.h,
        w: n.w * inner.w,
        h: n.h * inner.h,
    }
}

fn lerp_rect(a: Rect, b: Rect, t: f64) -> Rect {
    Rect {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
        w: a.w + (b.w - a.w) * t,
        h: a.h + (b.h - a.h) * t,
    }
}

/// The rect that, mapped from `inner`, makes `focal` fill `inner` (zoom-out start).
fn expanded(focal: Rect, inner: Rect) -> Rect {
    let sx = inner.w / focal.w;
    let sy = inner.h / focal.h;
    Rect {
        x: inner.x - (focal.x - inner.x) * sx,
        y: inner.y - (focal.y - inner.y) * sy,
        w: inner.w * sx,
        h: inner.h * sy,
    }
}

fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn child_at(nodes: &[Node], outer: Rect, x: f64, y: f64) -> Option<usize> {
    let inner = children_rect(outer.w, outer.h);
    node_layout(nodes, inner)
        .into_iter()
        .find(|(_, r)| r.contains(x, y))
        .map(|(i, _)| i)
}

fn draw(cr: &cairo::Context, w: f64, h: f64, nodes: &[Node], hover: Option<&Path>, anim: Option<Anim>) {
    cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(11.0);

    // Children fill the area; the framed dir's name + size live in the seam chrome.
    let inner = children_rect(w, h);

    cr.save().ok();
    // During a zoom, map the children area to an interpolated rect (grows from /
    // shrinks to the focal cell) so the reshaping is legible.
    if let Some(a) = anim {
        let focal = denormalize(a.focal, inner);
        let from = if a.zoom_in {
            focal
        } else {
            expanded(focal, inner)
        };
        let target = lerp_rect(from, inner, ease(a.t));
        cr.rectangle(inner.x, inner.y, inner.w, inner.h);
        cr.clip();
        let sx = target.w / inner.w;
        let sy = target.h / inner.h;
        cr.translate(target.x - inner.x * sx, target.y - inner.y * sy);
        cr.scale(sx, sy);
    }

    for (i, r) in node_layout(nodes, inner) {
        let node = &nodes[i];
        let hovered = hover == Some(node.path.as_path());
        let (mut red, mut green, mut blue) = color_for(node);
        if hovered {
            red = (red + 0.16).min(1.0);
            green = (green + 0.16).min(1.0);
            blue = (blue + 0.16).min(1.0);
        }
        cr.rectangle(r.x, r.y, r.w, r.h);
        cr.set_source_rgb(red, green, blue);
        let _ = cr.fill_preserve();
        if hovered {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.8);
            cr.set_line_width(2.0);
        } else {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
            cr.set_line_width(1.0);
        }
        let _ = cr.stroke();

        if r.w > 30.0 && r.h > 14.0 {
            cr.save().ok();
            cr.rectangle(r.x, r.y, r.w, r.h);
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

    // End the zoom transform; the glow frames the static viewport.
    cr.restore().ok();
    // Selection glow: the frame is the current (selected) directory.
    glow(cr, w, h);
}

/// A soft accent glow around the frame — marks it as the current selection.
fn glow(cr: &cairo::Context, w: f64, h: f64) {
    for (inset, width, alpha) in [(3.0, 6.0, 0.10), (1.5, 3.0, 0.20), (0.75, 1.5, 0.55)] {
        cr.rectangle(inset, inset, w - 2.0 * inset, h - 2.0 * inset);
        cr.set_source_rgba(0.36, 0.60, 1.0, alpha);
        cr.set_line_width(width);
        let _ = cr.stroke();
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
}
