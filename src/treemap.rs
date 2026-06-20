//! Treemap view (the `treemap` feature) — the "insight" faculty (DESIGN.md P7).
//!
//! A spatial projection of the *same* segment of space the browser shows. Rather
//! than a flat map of one directory, it renders the **last few levels nested**:
//! the grandparent (if any) contains the parent contains the selected directory
//! contains its children, with siblings at each level as context — so "ah, *this*
//! is so big" / "on this level everything's small" read against the structure.
//! Area ∝ disk usage at every level. Clicking a rectangle drills into it; up is
//! via the breadcrumb. Directory sizes are cached so re-walking context (the
//! parent/grandparent levels) stays cheap as you navigate.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::gtk::{self, cairo, prelude::*};

/// Title strip + padding reserved inside a subdivided (spine) rectangle.
const HEADER: f64 = 15.0;
const PAD: f64 = 2.0;

struct Node {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: f64,
    /// Populated for nodes on the active path (subdivided) — empty for the
    /// context siblings and the innermost leaves.
    children: Vec<Node>,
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

pub struct Treemap {
    pub widget: gtk::DrawingArea,
    nodes: Rc<RefCell<Vec<Node>>>,
    /// Memoised directory sizes (path → bytes); keeps context levels cheap.
    sizes: Rc<RefCell<HashMap<PathBuf, u64>>>,
}

impl Treemap {
    /// `on_activate` fires with a clicked entry's path and whether it's a
    /// directory.
    pub fn new(on_activate: impl Fn(PathBuf, bool) + 'static) -> Self {
        let widget = gtk::DrawingArea::new();
        widget.set_hexpand(true);
        widget.set_vexpand(true);
        widget.add_css_class("treemap");

        let nodes: Rc<RefCell<Vec<Node>>> = Rc::new(RefCell::new(Vec::new()));

        {
            let nodes = nodes.clone();
            widget.set_draw_func(move |_, cr, w, h| {
                let rect = Rect {
                    x: 0.0,
                    y: 0.0,
                    w: w as f64,
                    h: h as f64,
                };
                cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
                cr.set_font_size(11.0);
                draw_nodes(cr, &nodes.borrow(), rect, 0);
            });
        }

        {
            let nodes = nodes.clone();
            let area = widget.clone();
            let click = gtk::GestureClick::new();
            click.connect_pressed(move |_, _, x, y| {
                let rect = Rect {
                    x: 0.0,
                    y: 0.0,
                    w: area.width() as f64,
                    h: area.height() as f64,
                };
                if let Some((path, is_dir)) = hit(&nodes.borrow(), rect, x, y) {
                    on_activate(path, is_dir);
                }
            });
            widget.add_controller(click);
        }

        Treemap {
            widget,
            nodes,
            sizes: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    /// Render the nested view for `chain` (directories from the view root down to
    /// the selected one — typically grandparent → parent → selected).
    pub fn show(&self, chain: &[PathBuf]) {
        let nodes = match chain.first() {
            Some(root) => {
                let mut sizes = self.sizes.borrow_mut();
                build(root, chain, 0, &mut sizes)
            }
            None => Vec::new(),
        };
        *self.nodes.borrow_mut() = nodes;
        self.widget.queue_draw();
    }
}

/// Build the children of `chain[idx]`, recursing into the next item on the chain
/// (the active path) so it gets subdivided; everything else is a context leaf.
fn build(dir: &Path, chain: &[PathBuf], idx: usize, sizes: &mut HashMap<PathBuf, u64>) -> Vec<Node> {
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
        let children = if idx + 1 < chain.len() && path == chain[idx + 1] {
            build(&path, chain, idx + 1, sizes)
        } else {
            Vec::new()
        };
        nodes.push(Node {
            name: entry.file_name().to_string_lossy().into_owned(),
            path,
            is_dir,
            size: size as f64,
            children,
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

/// Squarified layout (Bruls/Huizing/van Wijk) of `nodes` (by size) into `rect`,
/// returning each node's index paired with its rectangle.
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

/// The inner area of a subdivided rectangle (below its title strip).
fn inner_of(r: Rect) -> Rect {
    Rect {
        x: r.x + PAD,
        y: r.y + HEADER,
        w: r.w - 2.0 * PAD,
        h: r.h - HEADER - PAD,
    }
}

fn draw_nodes(cr: &cairo::Context, nodes: &[Node], rect: Rect, depth: u32) {
    for (i, r) in node_layout(nodes, rect) {
        let node = &nodes[i];
        let (red, green, blue) = color_for(node, depth);
        cr.rectangle(r.x, r.y, r.w, r.h);
        cr.set_source_rgb(red, green, blue);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        let subdivided = !node.children.is_empty();
        let inner = inner_of(r);
        let recurse = subdivided && inner.w > 24.0 && inner.h > 24.0;

        // Label (clipped to the cell so long names don't bleed out).
        if r.w > 30.0 && r.h > 14.0 {
            cr.save().ok();
            cr.rectangle(r.x, r.y, r.w, r.h);
            cr.clip();
            cr.set_source_rgb(0.97, 0.97, 0.97);
            cr.move_to(r.x + 5.0, r.y + 11.0);
            let _ = cr.show_text(&node.name);
            if !subdivided && r.h > 32.0 {
                cr.set_source_rgba(0.95, 0.95, 0.95, 0.6);
                cr.move_to(r.x + 5.0, r.y + 25.0);
                let _ = cr.show_text(&crate::util::format_size(node.size as u64));
            }
            cr.restore().ok();
        }

        if recurse {
            draw_nodes(cr, &node.children, inner, depth + 1);
        }
    }
}

/// Deepest node under (x, y): drill into subdivided rectangles' inner areas.
fn hit(nodes: &[Node], rect: Rect, x: f64, y: f64) -> Option<(PathBuf, bool)> {
    for (i, r) in node_layout(nodes, rect) {
        if r.contains(x, y) {
            let node = &nodes[i];
            if !node.children.is_empty() {
                let inner = inner_of(r);
                if inner.contains(x, y) {
                    if let Some(found) = hit(&node.children, inner, x, y) {
                        return Some(found);
                    }
                }
            }
            return Some((node.path.clone(), node.is_dir));
        }
    }
    None
}

/// A stable hue per name; directories read brighter, deeper levels lighter.
fn color_for(node: &Node, depth: u32) -> (f64, f64, f64) {
    let mut hash = 0u32;
    for b in node.name.bytes() {
        hash = hash.wrapping_mul(31).wrapping_add(b as u32);
    }
    let hue = (hash % 360) as f64;
    let (sat, base) = if node.is_dir { (0.42, 0.34) } else { (0.22, 0.30) };
    let light = (base + depth as f64 * 0.07).min(0.62);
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
