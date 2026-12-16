//! The arrange-mode geometry on the 40 px grid (shared by the desktop and the legacy host): what is under the pointer, and
//! where a drag or a resize lands. Positions and sizes are in cells.

use crate::webwidget::{CELL, LIMIT_H, LIMIT_W, MIN_H, MIN_W};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cells {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// The × at the top right.
    Close,
    /// The resize corner at the bottom right.
    Corner,
    Body,
}

/// The size of the × and corner hit areas, in pixels.
pub const HANDLE: f64 = 28.0;
/// The bar is the top cell row; nothing is dropped over it.
pub const TOP_CELL: i32 = 1;

impl Cells {
    pub fn px(self) -> (i32, i32, i32, i32) {
        let c = CELL as i32;
        (self.x * c, self.y * c, self.w as i32 * c, self.h as i32 * c)
    }

    pub fn overlaps(self, o: Cells) -> bool {
        self.x < o.x + o.w as i32
            && o.x < self.x + self.w as i32
            && self.y < o.y + o.h as i32
            && o.y < self.y + self.h as i32
    }

    /// Clamps a widget's position and size so it never sits over the bar, below the work area, or off-screen.
    pub fn clamp_in(self, cols: i32, top: i32, bottom: i32) -> Cells {
        let cols = cols.max(MIN_W as i32);
        let bottom = bottom.max(top + MIN_H as i32);
        let w = (self.w as i32).clamp(MIN_W as i32, (LIMIT_W as i32).min(cols)) as u32;
        let h = (self.h as i32).clamp(MIN_H as i32, (LIMIT_H as i32).min(bottom - top)) as u32;
        let x = self.x.clamp(0, (cols - w as i32).max(0));
        let y = self.y.clamp(top, (bottom - h as i32).max(top));
        Cells { x, y, w, h }
    }
}

/// The topmost rectangle (the last) under the pixel, and which part of it.
pub fn hit(rects: &[Cells], px: f64, py: f64) -> Option<(usize, Zone)> {
    for (i, r) in rects.iter().enumerate().rev() {
        let (x, y, w, h) = r.px();
        let (x, y, w, h) = (x as f64, y as f64, w as f64, h as f64);
        if px < x || py < y || px >= x + w || py >= y + h {
            continue;
        }
        let zone = if px >= x + w - HANDLE && py < y + HANDLE {
            Zone::Close
        } else if px >= x + w - HANDLE && py >= y + h - HANDLE {
            Zone::Corner
        } else {
            Zone::Body
        };
        return Some((i, zone));
    }
    None
}

/// Where a widget grabbed at `start` lands when the pointer has moved by (dx, dy) pixels.
/// Kept on screen (`cols` wide, rows `top..bottom`).
pub fn moved_in(start: Cells, dx: f64, dy: f64, cols: i32, top: i32, bottom: i32) -> Cells {
    let c = CELL as f64;
    let x = (start.x as f64 + dx / c).round() as i32;
    let y = (start.y as f64 + dy / c).round() as i32;
    Cells {
        x: x.clamp(0, (cols - start.w as i32).max(0)),
        y: y.clamp(top, (bottom - start.h as i32).max(top)),
        ..start
    }
}

/// Where a widget grabbed at `start` lands when the pointer has moved by (dx, dy) pixels.
/// Kept on screen (`cols` x `rows` cells) and off the bar.
pub fn moved(start: Cells, dx: f64, dy: f64, cols: i32, rows: i32) -> Cells {
    moved_in(start, dx, dy, cols, TOP_CELL, rows)
}

/// The size when the corner has moved by (dx, dy) pixels, within the limits and work area.
pub fn resized_in(start: Cells, dx: f64, dy: f64, cols: i32, bottom: i32) -> Cells {
    let c = CELL as f64;
    let w = (start.w as f64 + dx / c).round() as i32;
    let h = (start.h as f64 + dy / c).round() as i32;
    let max_w = (LIMIT_W as i32).min((cols - start.x).max(MIN_W as i32));
    let max_h = (LIMIT_H as i32).min((bottom - start.y).max(MIN_H as i32));
    Cells { w: w.clamp(MIN_W as i32, max_w) as u32, h: h.clamp(MIN_H as i32, max_h) as u32, ..start }
}

/// The size when the corner has moved by (dx, dy) pixels, within the limits and the screen.
pub fn resized(start: Cells, dx: f64, dy: f64, cols: i32, rows: i32) -> Cells {
    resized_in(start, dx, dy, cols, rows)
}

/// Keep the dropped rectangle in place and find a free position for each displaced rectangle.
/// The caller supplies a bottom bound large enough to accommodate the other rectangles.
pub fn settle(rects: &[Cells], dropped: usize, cols: i32, top: i32, bottom: i32) -> Vec<Cells> {
    let mut out = rects.to_vec();
    if dropped >= out.len() {
        return out;
    }
    let anchor = out[dropped];
    let mut occupied = vec![anchor];
    occupied.extend(
        rects.iter().copied().enumerate().filter_map(|(i, r)| (i != dropped && !anchor.overlaps(r)).then_some(r)),
    );
    for (i, r) in rects.iter().copied().enumerate() {
        if i == dropped || !anchor.overlaps(r) {
            continue;
        }
        if occupied.iter().any(|o| o.overlaps(r)) {
            let mut best = None;
            for y in top..=(bottom - r.h as i32) {
                for x in 0..=(cols - r.w as i32) {
                    let candidate = Cells { x, y, ..r };
                    if occupied.iter().any(|o| o.overlaps(candidate)) {
                        continue;
                    }
                    let distance = (x - r.x).abs() + (y - r.y).abs();
                    if best.is_none_or(|(d, _)| distance < d) {
                        best = Some((distance, candidate));
                    }
                }
            }
            if let Some((_, candidate)) = best {
                out[i] = candidate;
            }
        }
        occupied.push(out[i]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(x: i32, y: i32, w: u32, h: u32) -> Cells {
        Cells { x, y, w, h }
    }

    #[test]
    fn finds_the_part_under_the_pointer() {
        let r = [c(1, 2, 8, 4), c(3, 3, 4, 3)];
        // Top right of the first (the second doesn't cover it): the × .
        assert_eq!(hit(&r, 9.0 * 40.0 - 5.0, 2.0 * 40.0 + 5.0), Some((0, Zone::Close)));
        assert_eq!(hit(&r, 9.0 * 40.0 - 5.0, 6.0 * 40.0 - 5.0), Some((0, Zone::Corner)));
        // Where both overlap, the later one wins.
        assert_eq!(hit(&r, 4.0 * 40.0, 4.0 * 40.0), Some((1, Zone::Body)));
        assert_eq!(hit(&r, 5.0, 5.0), None);
    }

    #[test]
    fn moves_snap_and_stay_on_screen_and_off_the_bar() {
        let s = c(5, 5, 8, 4);
        assert_eq!(moved(s, 45.0, -41.0, 32, 20), c(6, 4, 8, 4));
        assert_eq!(moved(s, -10_000.0, -10_000.0, 32, 20), c(0, 1, 8, 4));
        assert_eq!(moved(s, 10_000.0, 10_000.0, 32, 20), c(24, 16, 8, 4));
    }

    #[test]
    fn resizes_in_cells_within_limits() {
        let s = c(5, 5, 8, 4);
        assert_eq!(resized(s, 80.0, 40.0, 32, 20), c(5, 5, 10, 5));
        assert_eq!(resized(s, -10_000.0, -10_000.0, 32, 20), c(5, 5, MIN_W, MIN_H));
        // As large as the screen allows from where it sits.
        assert_eq!(resized(s, 10_000.0, 10_000.0, 32, 20), c(5, 5, 27, 15));
        assert_eq!(resized(c(28, 5, 4, 3), 10_000.0, 0.0, 32, 20).w, 4);
    }

    #[test]
    fn overlap_is_by_cells() {
        assert!(c(0, 0, 4, 4).overlaps(c(3, 3, 4, 4)));
        assert!(!c(0, 0, 4, 4).overlaps(c(4, 0, 4, 4)));
    }

    #[test]
    fn dropping_keeps_the_anchor_and_moves_only_displaced_widgets() {
        let rects = [c(4, 2, 4, 3), c(5, 2, 4, 3), c(0, 2, 4, 3)];
        let settled = settle(&rects, 0, 12, 1, 14);
        assert_eq!(settled[0], rects[0]);
        assert_eq!(settled[2], rects[2]);
        assert!(!settled[0].overlaps(settled[1]));
        assert!(!settled[1].overlaps(settled[2]));
    }

    #[test]
    fn clamp_keeps_widget_inside_work_area() {
        assert_eq!(c(40, 20, 8, 6).clamp_in(32, 1, 15), c(24, 9, 8, 6));
        assert_eq!(c(-4, 0, 40, 20).clamp_in(32, 1, 15), c(0, 1, 32, 14));
    }
}
