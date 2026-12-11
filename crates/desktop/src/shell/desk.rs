//! The desktop surface: one full-screen layer surface under everything, holding the + key that
//! asks for a new widget. The widgets themselves are web pages drawn by `tripppin-widgets` (its own
//! layer-shell surfaces, and the arrange mode: it hears Hyprland's `arrange` submap, which Super+W
//! and Settings trigger); this shell only needs to open Ask in widget mode.

use crate::kit::{self, El};
use crate::theme::Palette;
use iced::mouse;
use iced::widget::canvas::{self, Path, Stroke};
use iced::widget::container;
use iced::{Alignment, Background, Border, Color, Length, Padding, Point, Rectangle, Size};

#[derive(Clone, Debug)]
pub enum Msg {
    /// The + key: the shell opens Ask in widget mode.
    Add,
    /// The wheel turned over the empty desktop: scroll the widgets by this many pixels.
    Scroll(i32),
}

/// The widget screen: a blueprint canvas (ground, a dot grid with a cross at every fourth dot) that
/// scrolls with the widgets, and the + key. Drawn once per theme or scroll change, never animated.
/// Empty while windows cover the desktop, so the wallpaper shows around them.
pub fn view<'a>(p: &'static Palette, scroll: i32, covered: bool, cache: &'a canvas::Cache) -> El<'a, Msg> {
    if covered {
        return iced::widget::Space::new().into();
    }
    let ground = iced::widget::canvas(Blueprint { p, scroll, cache }).width(Length::Fill).height(Length::Fill);
    let top = iced::widget::stack![ground, add_key(p)];
    iced::widget::mouse_area(top).on_scroll(|d| Msg::Scroll(-crate::widgets::scroll_px(d))).into()
}

const STEP: f32 = 24.0;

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
            let dot = Color { a: 0.55, ..self.p.grid };
            let cross = Stroke::default().with_color(Color { a: 0.8, ..self.p.line_strong }).with_width(1.0);
            for r in 0..rows {
                for c in 0..cols {
                    let (x, y) = (c as f32 * STEP + STEP / 2.0, r as f32 * STEP - off + STEP / 2.0);
                    if (c % 4 == 0) && ((r + first_row).rem_euclid(4) == 0) {
                        f.stroke(&Path::line(Point::new(x - 3.0, y), Point::new(x + 3.0, y)), cross);
                        f.stroke(&Path::line(Point::new(x, y - 3.0), Point::new(x, y + 3.0)), cross);
                    } else {
                        f.fill_rectangle(Point::new(x - 0.75, y - 0.75), Size::new(1.5, 1.5), dot);
                    }
                }
            }
        })]
    }
}

/// The + key at the top right of the widget area: asks for a new widget.
fn add_key<'a>(p: &'static Palette) -> El<'a, Msg> {
    let key = iced::widget::button(
        container(kit::mono("+", 18.0, p.text))
            .width(30)
            .height(30)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .padding(0)
    .style(move |_, st| iced::widget::button::Style {
        background: Some(Background::Color(if matches!(st, iced::widget::button::Status::Hovered) {
            p.raised
        } else {
            p.panel
        })),
        text_color: p.text,
        border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    })
    .on_press(Msg::Add);
    container(key)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .padding(Padding { top: 48.0, right: 16.0, ..Padding::ZERO })
        .into()
}
