//! The widgets that draw on a canvas: the line chart (with a hover read-out) and the script
//! canvas (rect, circle, line, path and text commands, with click and hover callbacks).

use crate::theme::{Palette, label_font};
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Frame, Path, Stroke, Text};
use iced::widget::text::Alignment as TextAlign;
use iced::{Color, Pixels, Point, Rectangle, Renderer, Size, Theme};
use trip::widgetspec::{Align, Canvas, Shape};

/// A theme name or `#rrggbb[aa]` as a colour.
pub fn color(name: &str, p: &Palette) -> Color {
    match name {
        "text" => p.text,
        "muted" => p.muted,
        "dim" => p.dim,
        "signal" => p.signal,
        "warn" => p.warning,
        "ok" | "spark" => p.spark,
        "bad" => p.danger,
        "line" => p.line,
        "panel" => p.panel,
        "raised" => p.raised,
        "inset" => p.inset,
        hex => {
            let v = |i: usize| u8::from_str_radix(hex.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
            let a = if hex.len() == 9 { f32::from(v(7)) / 255.0 } else { 1.0 };
            Color::from_rgba8(v(1), v(3), v(5), a)
        }
    }
}

// ---- line chart -------------------------------------------------------------------------------

pub struct Line {
    pub vals: Vec<f64>,
    pub unit: String,
    pub p: &'static Palette,
}

impl Line {
    fn point(&self, i: usize, b: Size, lo: f64, hi: f64) -> Point {
        let n = self.vals.len().max(2) - 1;
        let pad = 6.0;
        let x = pad + (b.width - 2.0 * pad) * i as f32 / n as f32;
        let y = b.height - 14.0 - (b.height - 24.0) * ((self.vals[i] - lo) / (hi - lo).max(1e-9)) as f32;
        Point::new(x, y)
    }

    fn range(&self) -> (f64, f64) {
        let lo = self.vals.iter().cloned().fold(f64::MAX, f64::min);
        let hi = self.vals.iter().cloned().fold(f64::MIN, f64::max);
        if (hi - lo).abs() < 1e-9 { (lo - 1.0, hi + 1.0) } else { (lo, hi) }
    }
}

impl<M> canvas::Program<M> for Line {
    /// The point under the pointer.
    type State = Option<usize>;

    fn update(
        &self,
        state: &mut Self::State,
        _event: &iced::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<canvas::Action<M>> {
        let at = cursor.position_in(bounds).and_then(|c| {
            let (lo, hi) = self.range();
            (0..self.vals.len()).min_by(|&a, &b| {
                let da = (self.point(a, bounds.size(), lo, hi).x - c.x).abs();
                let db = (self.point(b, bounds.size(), lo, hi).x - c.x).abs();
                da.total_cmp(&db)
            })
        });
        if at != *state {
            *state = at;
            return Some(canvas::Action::request_redraw());
        }
        None
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let p = self.p;
        let b = bounds.size();
        f.stroke(
            &Path::line(Point::new(0.0, b.height - 13.0), Point::new(b.width, b.height - 13.0)),
            Stroke::default().with_color(p.line).with_width(1.0),
        );
        for fraction in [0.25, 0.5, 0.75] {
            let y = (b.height - 13.0) * fraction;
            f.stroke(
                &Path::line(Point::new(0.0, y), Point::new(b.width, y)),
                Stroke::default().with_color(p.line).with_width(1.0),
            );
        }
        if self.vals.len() >= 2 {
            let (lo, hi) = self.range();
            let area = Path::new(|pb| {
                pb.move_to(self.point(0, b, lo, hi));
                for i in 1..self.vals.len() {
                    pb.line_to(self.point(i, b, lo, hi));
                }
                pb.line_to(Point::new(self.point(self.vals.len() - 1, b, lo, hi).x, b.height - 13.0));
                pb.line_to(Point::new(self.point(0, b, lo, hi).x, b.height - 13.0));
                pb.close();
            });
            f.fill(&area, Color { a: 0.12, ..p.signal });
            let path = Path::new(|pb| {
                pb.move_to(self.point(0, b, lo, hi));
                for i in 1..self.vals.len() {
                    pb.line_to(self.point(i, b, lo, hi));
                }
            });
            f.stroke(&path, Stroke::default().with_color(p.spark).with_width(2.0));
            if let Some(i) = *state {
                let pt = self.point(i, b, lo, hi);
                f.stroke(
                    &Path::line(Point::new(pt.x, 0.0), Point::new(pt.x, b.height - 13.0)),
                    Stroke::default().with_color(p.line_strong).with_width(1.0),
                );
                f.fill(&Path::circle(pt, 4.0), p.signal);
                let v = trip::widgetspec::show(&serde_json::json!(self.vals[i]));
                let x = if pt.x > b.width * 0.7 { pt.x - 6.0 } else { pt.x + 6.0 };
                f.fill_text(Text {
                    content: format!("{v}{}", self.unit),
                    position: Point::new(x, 2.0),
                    color: p.text,
                    size: Pixels(12.0),
                    font: label_font(),
                    align_x: if pt.x > b.width * 0.7 { TextAlign::Right } else { TextAlign::Left },
                    ..Text::default()
                });
            }
        }
        vec![f.into_geometry()]
    }

    fn mouse_interaction(&self, _: &Self::State, bounds: Rectangle, cursor: Cursor) -> mouse::Interaction {
        if cursor.is_over(bounds) { mouse::Interaction::Crosshair } else { mouse::Interaction::default() }
    }
}

// ---- script canvas ----------------------------------------------------------------------------

/// What a canvas tells the host: `(name, kind)` where kind is `click` or `hover` (`None` name: left).
#[derive(Clone, Debug)]
pub struct Hit {
    pub id: Option<String>,
    pub click: bool,
    pub x: f32,
    pub y: f32,
}

pub struct Script<'a> {
    pub canvas: &'a Canvas,
    pub p: &'static Palette,
}

impl Script<'_> {
    /// The scale and offset that fit the script's w x h into the bounds, centred.
    fn fit(&self, b: Size) -> (f32, Point) {
        let s = (b.width / self.canvas.w).min(b.height / self.canvas.h).max(0.01);
        (s, Point::new((b.width - self.canvas.w * s) / 2.0, (b.height - self.canvas.h * s) / 2.0))
    }

    /// The topmost draw with a callback under the point (in script units), by its bounding box.
    fn under(&self, x: f32, y: f32, pick: impl Fn(&trip::widgetspec::Draw) -> Option<&String>) -> Option<String> {
        self.canvas
            .draws
            .iter()
            .rev()
            .filter(|d| pick(d).is_some())
            .find(|d| inside(&d.shape, x, y))
            .and_then(|d| pick(d).cloned())
    }
}

fn inside(s: &Shape, x: f32, y: f32) -> bool {
    match s {
        Shape::Rect { x: rx, y: ry, w, h, .. } => x >= *rx && x <= rx + w && y >= *ry && y <= ry + h,
        Shape::Circle { x: cx, y: cy, r } => (x - cx).powi(2) + (y - cy).powi(2) <= r * r,
        Shape::Line { x1, y1, x2, y2 } => {
            x >= x1.min(*x2) - 4.0 && x <= x1.max(*x2) + 4.0 && y >= y1.min(*y2) - 4.0 && y <= y1.max(*y2) + 4.0
        }
        Shape::Path { points, .. } => {
            let (minx, maxx) = points.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
            let (miny, maxy) = points.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
            x >= minx && x <= maxx && y >= miny && y <= maxy
        }
        Shape::Text { x: tx, y: ty, text, size, .. } => {
            x >= *tx && x <= tx + text.len() as f32 * size * 0.6 && y >= *ty && y <= ty + size
        }
    }
}

impl canvas::Program<Hit> for Script<'_> {
    /// The hover name last reported.
    type State = Option<String>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<canvas::Action<Hit>> {
        let (s, off) = self.fit(bounds.size());
        let c = cursor.position_in(bounds);
        let at = c.map(|c| ((c.x - off.x) / s, (c.y - off.y) / s));
        if let iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event
            && let Some((x, y)) = at
        {
            let id = self.under(x, y, |d| d.click.as_ref());
            return Some(canvas::Action::publish(Hit { id, click: true, x, y }).and_capture());
        }
        let name = at.and_then(|(x, y)| self.under(x, y, |d| d.hover.as_ref()));
        if name != *state {
            *state = name.clone();
            let (x, y) = at.unwrap_or((0.0, 0.0));
            return Some(canvas::Action::publish(Hit { id: name, click: false, x, y }));
        }
        None
    }

    fn draw(
        &self,
        _: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let (s, off) = self.fit(bounds.size());
        let pt = |x: f32, y: f32| Point::new(off.x + x * s, off.y + y * s);
        for d in &self.canvas.draws {
            let fill = d.fill.as_deref().map(|c| color(c, self.p));
            let stroke =
                d.stroke.as_deref().map(|c| Stroke::default().with_color(color(c, self.p)).with_width(d.width * s));
            let path = match &d.shape {
                Shape::Rect { x, y, w, h, r } => Some(if *r > 0.0 {
                    Path::rounded_rectangle(pt(*x, *y), Size::new(w * s, h * s), (r * s).into())
                } else {
                    Path::rectangle(pt(*x, *y), Size::new(w * s, h * s))
                }),
                Shape::Circle { x, y, r } => Some(Path::circle(pt(*x, *y), r * s)),
                Shape::Line { x1, y1, x2, y2 } => Some(Path::line(pt(*x1, *y1), pt(*x2, *y2))),
                Shape::Path { points, close } => (points.len() >= 2).then(|| {
                    Path::new(|b| {
                        b.move_to(pt(points[0].0, points[0].1));
                        for q in &points[1..] {
                            b.line_to(pt(q.0, q.1));
                        }
                        if *close {
                            b.close();
                        }
                    })
                }),
                Shape::Text { x, y, text, size, align } => {
                    f.fill_text(Text {
                        content: text.clone(),
                        position: pt(*x, *y),
                        color: fill.unwrap_or(self.p.text),
                        size: Pixels(size * s),
                        font: label_font(),
                        align_x: match align {
                            Align::Start => TextAlign::Left,
                            Align::Center => TextAlign::Center,
                            Align::End => TextAlign::Right,
                        },
                        ..Text::default()
                    });
                    None
                }
            };
            if let Some(path) = path {
                // A line has no inside: it takes its stroke, or its fill colour as the stroke.
                let is_line = matches!(d.shape, Shape::Line { .. });
                if let (Some(c), false) = (fill, is_line) {
                    f.fill(&path, c);
                }
                match (stroke, fill) {
                    (Some(st), _) => f.stroke(&path, st),
                    (None, Some(c)) if is_line => {
                        f.stroke(&path, Stroke::default().with_color(c).with_width(d.width * s))
                    }
                    _ => {}
                }
            }
        }
        vec![f.into_geometry()]
    }

    fn mouse_interaction(&self, _: &Self::State, bounds: Rectangle, cursor: Cursor) -> mouse::Interaction {
        let (s, off) = self.fit(bounds.size());
        match cursor.position_in(bounds) {
            Some(c) if self.under((c.x - off.x) / s, (c.y - off.y) / s, |d| d.click.as_ref()).is_some() => {
                mouse::Interaction::Pointer
            }
            _ => mouse::Interaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_come_from_names_or_hex() {
        let p = &crate::theme::DARK;
        assert_eq!(color("signal", p), p.signal);
        assert_eq!(color("#ff0000", p), Color::from_rgb8(255, 0, 0));
        assert!((color("#ff000080", p).a - 0.5).abs() < 0.01);
    }

    #[test]
    fn hit_boxes_pick_the_topmost() {
        let c = trip::widgetspec::parse_canvas(&serde_json::json!({"w": 100, "h": 100, "cmds": [
            {"op": "rect", "x": 0, "y": 0, "w": 100, "h": 100, "click": "bg"},
            {"op": "circle", "x": 50, "y": 50, "r": 10, "click": "dot"}]}))
        .unwrap();
        let s = Script { canvas: &c, p: &crate::theme::DARK };
        assert_eq!(s.under(50.0, 50.0, |d| d.click.as_ref()).as_deref(), Some("dot"));
        assert_eq!(s.under(5.0, 5.0, |d| d.click.as_ref()).as_deref(), Some("bg"));
        assert_eq!(s.under(150.0, 5.0, |d| d.click.as_ref()), None);
    }
}
