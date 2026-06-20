//! Treemap view (the `treemap` feature) — the "insight" faculty (DESIGN.md P7).
//!
//! A spatial projection of the *same* location state as the columns: the current
//! directory's children laid out as rectangles whose **area ∝ disk usage**, so
//! you see where the weight is. Clicking a directory drills into it (navigation
//! via the map); going up is via the breadcrumb. Selection-highlighting and
//! file interaction are deliberate follow-ups — this first cut validates the
//! modality (does seeing my space as a map feel insightful and navigable?).
//!
//! Sizing walks the tree synchronously on each `show_dir` (user-initiated, and
//! bounded); moving it off-thread is a refinement.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use relm4::gtk::{self, cairo, prelude::*};

/// Cap on entries walked per directory size, so a pathological tree can't hang.
const WALK_BUDGET: u64 = 200_000;

struct Item {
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

pub struct Treemap {
    pub widget: gtk::DrawingArea,
    items: Rc<RefCell<Vec<Item>>>,
}

impl Treemap {
    /// `on_activate` fires with a clicked entry's path and whether it's a
    /// directory (so the app can drill in / select).
    pub fn new(on_activate: impl Fn(PathBuf, bool) + 'static) -> Self {
        let widget = gtk::DrawingArea::new();
        widget.set_hexpand(true);
        widget.set_vexpand(true);
        widget.add_css_class("treemap");

        let items: Rc<RefCell<Vec<Item>>> = Rc::new(RefCell::new(Vec::new()));

        {
            let items = items.clone();
            widget.set_draw_func(move |_, cr, w, h| draw(cr, w as f64, h as f64, &items.borrow()));
        }

        {
            let items = items.clone();
            let area = widget.clone();
            let click = gtk::GestureClick::new();
            click.connect_pressed(move |_, _, x, y| {
                let items = items.borrow();
                let layout = layout(&items, area.width() as f64, area.height() as f64);
                if let Some((i, _)) = layout.into_iter().find(|(_, r)| r.contains(x, y)) {
                    on_activate(items[i].path.clone(), items[i].is_dir);
                }
            });
            widget.add_controller(click);
        }

        Treemap { widget, items }
    }

    /// Recompute for `dir` and repaint.
    pub fn show_dir(&self, dir: &Path) {
        *self.items.borrow_mut() = compute_items(dir);
        self.widget.queue_draw();
    }
}

fn compute_items(dir: &Path) -> Vec<Item> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let is_dir = file_type.is_dir();
        let size = if is_dir {
            dir_size(&entry.path())
        } else {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        };
        if size == 0 {
            continue; // zero area — nothing to show
        }
        items.push(Item {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path(),
            is_dir,
            size: size as f64,
        });
    }
    items
}

/// Recursive disk usage, skipping symlinks (loop-safe) and bounded by a budget.
fn dir_size(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut budget = WALK_BUDGET;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 {
                return total;
            }
            budget -= 1;
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}

/// Squarified layout of `items` (by size) into `w × h`, returning each item's
/// original index paired with its rectangle.
fn layout(items: &[Item], w: f64, h: f64) -> Vec<(usize, Rect)> {
    let total: f64 = items.iter().map(|i| i.size).sum();
    if total <= 0.0 || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| {
        items[b]
            .size
            .partial_cmp(&items[a].size)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let scale = (w * h) / total;
    let areas: Vec<f64> = order.iter().map(|&i| items[i].size * scale).collect();
    let rects = squarify(&areas, Rect { x: 0.0, y: 0.0, w, h });
    order.into_iter().zip(rects).collect()
}

/// Squarified treemap (Bruls/Huizing/van Wijk): keep rectangles close to square
/// by filling rows along the shorter side while aspect ratio keeps improving.
fn squarify(areas: &[f64], rect: Rect) -> Vec<Rect> {
    let mut out = Vec::with_capacity(areas.len());
    let mut free = rect;
    let mut i = 0;
    while i < areas.len() {
        let side = free.w.min(free.h);
        // Extend the row [i..=j] while adding the next item doesn't worsen the
        // worst aspect ratio.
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
            // Vertical strip on the left, items stacked top-to-bottom.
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
            // Horizontal strip on top, items laid left-to-right.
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

/// Worst (largest) aspect ratio of a row laid along side `s`.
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

fn draw(cr: &cairo::Context, w: f64, h: f64, items: &[Item]) {
    cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(11.0);
    for (i, r) in layout(items, w, h) {
        let it = &items[i];
        let (red, green, blue) = color_for(it);
        cr.rectangle(r.x, r.y, r.w, r.h);
        cr.set_source_rgb(red, green, blue);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        if r.w > 46.0 && r.h > 18.0 {
            cr.set_source_rgb(0.96, 0.96, 0.96);
            cr.move_to(r.x + 6.0, r.y + 15.0);
            let _ = cr.show_text(&it.name);
            if r.h > 34.0 {
                cr.set_source_rgba(0.95, 0.95, 0.95, 0.65);
                cr.move_to(r.x + 6.0, r.y + 29.0);
                let _ = cr.show_text(&crate::util::format_size(it.size as u64));
            }
        }
    }
}

/// A stable hue per name; directories read brighter/more saturated than files.
fn color_for(it: &Item) -> (f64, f64, f64) {
    let mut hash = 0u32;
    for b in it.name.bytes() {
        hash = hash.wrapping_mul(31).wrapping_add(b as u32);
    }
    let hue = (hash % 360) as f64;
    let (sat, light) = if it.is_dir { (0.42, 0.52) } else { (0.22, 0.40) };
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
        // Every rect stays within bounds.
        for r in rects {
            assert!(r.x >= -1e-9 && r.y >= -1e-9);
            assert!(r.x + r.w <= 10.0 + 1e-6 && r.y + r.h <= 10.0 + 1e-6);
        }
    }
}
