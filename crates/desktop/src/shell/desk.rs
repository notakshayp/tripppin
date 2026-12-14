//! The desktop surface: one full-screen layer surface under everything, holding the + key that
//! asks for a new widget. The widgets themselves are web pages drawn by `tripppin-widgets` (its own
//! layer-shell surfaces, and the arrange mode: it hears Hyprland's `arrange` submap, which Super+W
//! and Settings trigger); this shell only needs to open Ask in widget mode.

use crate::kit::{self, El};
use crate::theme::{Desk, Palette};
use iced::mouse;
use iced::widget::canvas::{self, Path, Stroke};
use iced::widget::container;
use iced::{Alignment, Background, Color, Length, Padding, Point, Rectangle, Size};

#[derive(Clone, Debug)]
pub enum Msg {
    /// The + key: the shell opens Ask in widget mode.
    Add,
    Ask,
    Edit,
    /// The wheel turned over the empty desktop: scroll the widgets by this many pixels.
    Scroll(i32),
}

/// The widget screen: the chosen ground (plain, dots, or topography)
/// that scrolls with the widgets, and the + key. Empty while windows cover the desktop, so the
/// wallpaper shows around them.
pub fn view<'a>(
    p: &'static Palette,
    scroll: i32,
    covered: bool,
    cache: &'a canvas::Cache,
    style: Desk,
    secs: f32,
) -> El<'a, Msg> {
    if covered {
        return iced::widget::Space::new().into();
    }
    let ground: El<'a, Msg> = match style {
        Desk::Plain => container(iced::widget::Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
            .into(),
        Desk::Dots => {
            iced::widget::canvas(Blueprint { p, scroll, cache }).width(Length::Fill).height(Length::Fill).into()
        }
        Desk::Topography => {
            iced::widget::canvas(Topo { p, scroll, secs }).width(Length::Fill).height(Length::Fill).into()
        }
    };
    let prompt = iced::widget::button(
        iced::widget::row![
            iced::widget::svg(kit::logo(p)).width(18).height(22),
            iced::widget::text("Ask…").font(crate::theme::ui()).size(16).color(p.text),
            iced::widget::Space::new().width(Length::Fill),
            kit::label("Super + Space", p),
            kit::icon(kit::Icon::Up, 17., p.signal)
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding([13, 18])
    .width(Length::Fill)
    .style(move |_, status| iced::widget::button::Style {
        background: Some(Background::Color(p.panel)),
        border: iced::Border {
            radius: 13.0.into(),
            width: 1.,
            color: if matches!(status, iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed) {
                p.signal
            } else {
                p.line
            },
        },
        text_color: p.text,
        ..Default::default()
    })
    .on_press(Msg::Ask);
    let ask =
        container(container(prompt).max_width(400)).center_x(Length::Fill).align_bottom(Length::Fill).padding([34, 20]);
    let top = iced::widget::stack![ground, ask, add_key(p)];
    iced::widget::mouse_area(top)
        .on_right_press(Msg::Edit)
        .on_scroll(|d| Msg::Scroll(-crate::widgets::scroll_px(d)))
        .into()
}

/// Dots every third of a widget cell, so the lattice lines up with the 40 px grid widgets snap to.
const STEP: f32 = trip::webwidget::CELL as f32 / 3.0;
/// A cross every this many dots (two cells).
const CROSS_EVERY: i32 = 6;

struct Blueprint<'a> {
    p: &'static Palette,
    scroll: i32,
    cache: &'a canvas::Cache,
}

impl canvas::Program<Msg> for Blueprint<'_> {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        vec![self.cache.draw(renderer, bounds.size(), |f| {
            f.fill_rectangle(Point::ORIGIN, bounds.size(), self.p.ground);
            let (cols, rows) = ((bounds.width / STEP) as i32 + 2, (bounds.height / STEP) as i32 + 2);
            // Dots sit on a fixed lattice that moves with the widgets.
            let first_row = (self.scroll as f32 / STEP).floor() as i32;
            let off = self.scroll as f32 - first_row as f32 * STEP;
            let dot = Color { a: 0.5, ..self.p.grid };
            let cross = Stroke::default().with_color(Color { a: 0.8, ..self.p.line_strong }).with_width(1.0);
            for r in 0..rows {
                for c in 0..cols {
                    let (x, y) = (c as f32 * STEP, r as f32 * STEP - off);
                    if c % CROSS_EVERY == 0 && (r + first_row).rem_euclid(CROSS_EVERY) == 0 {
                        f.stroke(&Path::line(Point::new(x - 3.0, y), Point::new(x + 3.0, y)), cross);
                        f.stroke(&Path::line(Point::new(x, y - 3.0), Point::new(x, y + 3.0)), cross);
                    } else {
                        f.fill_rectangle(Point::new(x - 0.6, y - 0.6), Size::new(1.2, 1.2), dot);
                    }
                }
            }
        })]
    }
}

// ---- topography ---------------------------------------------------------------------------

/// Frames a second while the terrain changes. It changes slowly, so this is smooth.
pub const FPS: u64 = 8;
/// The sampling grid, in logical pixels; contours are interpolated between samples.
const SAMPLE: f32 = 20.0;
/// The terrain repeats every this many pixels down the canvas, so it scrolls forever.
const PERIOD: f32 = 1800.0;
/// Hills (and hollows) in one period.
const HILLS: usize = 22;
/// The heights drawn as contour lines; one is the faint accent line.
const LEVELS: [f32; 10] = [-0.7, -0.52, -0.36, -0.22, -0.1, 0.1, 0.22, 0.36, 0.52, 0.7];
const ACCENT: usize = 7;

/// A stable pseudo-random number in 0..1 for hill `i`, property `k`.
fn rnd(i: usize, k: u32) -> f32 {
    let x = ((i as f32 + 1.0) * 12.9898 + k as f32 * 78.233).sin() * 43_758.547;
    x - x.floor()
}

/// One hill: where it is at `t` seconds (centre in logical pixels), how wide, and how high
/// (negative for a hollow). Each wanders on its own slow closed loop and breathes in height, so
/// the terrain changes shape without drifting anywhere.
fn hill(i: usize, t: f32, width: f32) -> (f32, f32, f32, f32) {
    use std::f32::consts::TAU;
    let speed = |k| TAU / (70.0 + 90.0 * rnd(i, k));
    let cx = rnd(i, 1) * width + 160.0 * (t * speed(2) + TAU * rnd(i, 3)).sin();
    let cy = rnd(i, 4) * PERIOD + 140.0 * (t * speed(5) + TAU * rnd(i, 6)).cos();
    let sigma = 140.0 + 200.0 * rnd(i, 7);
    let sign = if i % 3 == 2 { -1.0 } else { 1.0 };
    let height = sign * (0.55 + 0.45 * (t * speed(8) + TAU * rnd(i, 9)).sin()) * (0.7 + 0.6 * rnd(i, 10));
    (cx, cy, sigma, height)
}

/// The terrain's height at (`x`, world `y`) for the hills of one moment.
fn height(hills: &[(f32, f32, f32, f32)], x: f32, y: f32) -> f32 {
    let mut h = 0.0;
    for &(cx, cy, s, a) in hills {
        let dx = x - cx;
        let dy = (y - cy + PERIOD * 0.5).rem_euclid(PERIOD) - PERIOD * 0.5;
        let d2 = dx * dx + dy * dy;
        let r = 3.0 * s;
        if d2 < r * r {
            h += a * (-d2 / (2.0 * s * s)).exp();
        }
    }
    h
}

/// The contour lines of the terrain at `t` over a `w` x `h` screen scrolled by `scroll`: for each
/// of `LEVELS`, the line segments (marching squares, interpolated along the cell edges).
pub fn contours(w: f32, h: f32, scroll: i32, t: f32) -> Vec<Vec<(Point, Point)>> {
    let hills: Vec<_> = (0..HILLS).map(|i| hill(i, t, w)).collect();
    // Samples sit on a world lattice, so the lines do not shimmer as the canvas scrolls.
    let first = (scroll as f32 / SAMPLE).floor();
    let off = scroll as f32 - first * SAMPLE;
    let (nx, ny) = ((w / SAMPLE).ceil() as usize + 1, (h / SAMPLE).ceil() as usize + 2);
    let mut v = Vec::with_capacity(nx * ny);
    for j in 0..ny {
        let wy = (first + j as f32) * SAMPLE;
        for i in 0..nx {
            v.push(height(&hills, i as f32 * SAMPLE, wy));
        }
    }
    let at = |i: usize, j: usize| Point::new(i as f32 * SAMPLE, j as f32 * SAMPLE - off);
    LEVELS
        .iter()
        .map(|&l| {
            let mut segs = Vec::new();
            for j in 0..ny - 1 {
                for i in 0..nx - 1 {
                    let (a, b) = (v[j * nx + i], v[j * nx + i + 1]);
                    let (d, c) = (v[(j + 1) * nx + i], v[(j + 1) * nx + i + 1]);
                    let case = (usize::from(a > l) << 3)
                        | (usize::from(b > l) << 2)
                        | (usize::from(c > l) << 1)
                        | usize::from(d > l);
                    if case == 0 || case == 15 {
                        continue;
                    }
                    let lerp = |p: Point, q: Point, va: f32, vb: f32| {
                        let k = ((l - va) / (vb - va)).clamp(0.0, 1.0);
                        Point::new(p.x + (q.x - p.x) * k, p.y + (q.y - p.y) * k)
                    };
                    let (tl, tr, br, bl) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
                    let top = || lerp(tl, tr, a, b);
                    let right = || lerp(tr, br, b, c);
                    let bottom = || lerp(bl, br, d, c);
                    let left = || lerp(tl, bl, a, d);
                    let centre_high = (a + b + c + d) / 4.0 > l;
                    match case {
                        1 | 14 => segs.push((left(), bottom())),
                        2 | 13 => segs.push((bottom(), right())),
                        3 | 12 => segs.push((left(), right())),
                        4 | 11 => segs.push((top(), right())),
                        6 | 9 => segs.push((top(), bottom())),
                        7 | 8 => segs.push((top(), left())),
                        // Saddles: the centre decides which corners join.
                        5 if centre_high => segs.extend([(top(), left()), (bottom(), right())]),
                        5 => segs.extend([(top(), right()), (left(), bottom())]),
                        10 if centre_high => segs.extend([(top(), right()), (left(), bottom())]),
                        _ => segs.extend([(top(), left()), (bottom(), right())]),
                    }
                }
            }
            segs
        })
        .collect()
}

/// The topography: thin contour lines in the grid colours, one level faintly in the accent.
struct Topo {
    p: &'static Palette,
    scroll: i32,
    secs: f32,
}

impl canvas::Program<Msg> for Topo {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let p = self.p;
        let mut f = canvas::Frame::new(renderer, bounds.size());
        f.fill_rectangle(Point::ORIGIN, bounds.size(), p.ground);
        for (k, segs) in contours(bounds.width, bounds.height, self.scroll, self.secs).iter().enumerate() {
            if segs.is_empty() {
                continue;
            }
            let colour = match k {
                ACCENT => Color { a: 0.45, ..p.signal },
                0 | 9 => Color { a: 0.9, ..p.line_strong },
                _ => Color { a: 0.85, ..p.line },
            };
            let path = Path::new(|b| {
                for &(a, z) in segs {
                    b.move_to(a);
                    b.line_to(z);
                }
            });
            f.stroke(&path, Stroke::default().with_color(colour).with_width(1.0));
        }
        vec![f.into_geometry()]
    }
}

/// The + key at the top right of the widget area: asks for a new widget.
fn add_key<'a>(p: &'static Palette) -> El<'a, Msg> {
    let key = kit::icon_button(kit::Icon::Plus, "Add a widget", Some(Msg::Add), p);

    container(iced::widget::row![key].spacing(6).align_y(Alignment::Center))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .padding(Padding { top: 48.0, right: 16.0, ..Padding::ZERO })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terrain_has_contours_that_change_without_jumps() {
        let a = contours(1920.0, 1080.0, 0, 100.0);
        assert_eq!(a.len(), LEVELS.len());
        assert!(a.iter().map(Vec::len).sum::<usize>() > 200, "there are lines to draw");
        // A twelfth of a second later the heights barely move.
        let hills: Vec<_> = (0..HILLS).map(|i| hill(i, 100.0, 1920.0)).collect();
        let later: Vec<_> = (0..HILLS).map(|i| hill(i, 100.0 + 1.0 / FPS as f32, 1920.0)).collect();
        for (x, y) in [(300.0, 200.0), (960.0, 540.0), (1500.0, 900.0)] {
            assert!((height(&hills, x, y) - height(&later, x, y)).abs() < 0.02);
        }
    }

    #[test]
    fn the_terrain_repeats_down_the_canvas() {
        let hills: Vec<_> = (0..HILLS).map(|i| hill(i, 7.0, 1920.0)).collect();
        for (x, y) in [(100.0, 50.0), (900.0, 700.0)] {
            assert!((height(&hills, x, y) - height(&hills, x, y + PERIOD)).abs() < 1e-4);
        }
    }

    #[test]
    fn scrolling_moves_the_lines_with_the_widgets() {
        // Scrolled by one sample row, every line sits one row higher.
        let a = contours(640.0, 480.0, 0, 3.0);
        let b = contours(640.0, 480.0, SAMPLE as i32, 3.0);
        let probe = |segs: &Vec<(Point, Point)>, dy: f32| {
            segs.iter().filter(|(p, _)| p.y > 40.0 && p.y < 400.0).map(|(p, _)| (p.x, p.y - dy)).next()
        };
        if let Some((x, y)) = probe(&a[3], 0.0) {
            assert!(b[3].iter().any(|(p, _)| (p.x - x).abs() < 1e-3 && (p.y - (y - SAMPLE)).abs() < 1e-3));
        }
    }
}
