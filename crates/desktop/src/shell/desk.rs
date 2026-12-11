//! The desktop surface: one full-screen layer surface under everything, holding the + key that
//! asks for a new widget. The widgets themselves are web pages drawn by `tripppin-widgets` (its own
//! layer-shell surfaces, and the arrange mode: it hears Hyprland's `arrange` submap, which Super+W
//! and Settings trigger); this shell only needs to open Ask in widget mode.

use crate::kit::{self, El};
use crate::theme::Palette;
use iced::widget::container;
use iced::{Alignment, Background, Border, Length, Padding};

#[derive(Clone, Debug)]
pub enum Msg {
    /// The + key: the shell opens Ask in widget mode.
    Add,
    /// The wheel turned over the empty desktop: scroll the widgets by this many pixels.
    Scroll(i32),
}

pub fn view<'a>(p: &'static Palette) -> El<'a, Msg> {
    iced::widget::mouse_area(add_key(p)).on_scroll(|d| Msg::Scroll(-crate::widgets::scroll_px(d))).into()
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
