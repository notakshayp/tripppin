//! The building blocks every screen is made of, drawn the Industrial way: square corners,
//! hairline borders, small monospace labels, square status lights, keys instead of pills.

use crate::theme::{LABEL, LABEL_BOLD, Palette, UI, UI_BOLD};
use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Vector};

pub type El<'a, M> = Element<'a, M>;

fn border(color: Color) -> Border {
    Border { color, width: 1.0, radius: 0.0.into() }
}

/// A small uppercase monospace label: "W.01 — CHROME", "SIGNAL COLOUR".
pub fn label<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(s.to_string().to_uppercase()).font(LABEL).size(11).color(p.muted).into()
}

pub fn label_c<'a, M: 'a>(s: impl ToString, c: Color) -> El<'a, M> {
    text(s.to_string().to_uppercase()).font(LABEL).size(11).color(c).into()
}

/// Body text, and a heading.
pub fn body<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(s.to_string()).font(UI).size(14).color(p.text).into()
}

pub fn heading<'a, M: 'a>(s: impl ToString, size: f32, p: &'static Palette) -> El<'a, M> {
    text(s.to_string()).font(UI_BOLD).size(size).color(p.text).into()
}

pub fn mono<'a, M: 'a>(s: impl ToString, size: f32, c: Color) -> El<'a, M> {
    text(s.to_string()).font(LABEL).size(size).color(c).into()
}

/// A square status light.
pub fn led<'a, M: 'a>(c: Color, size: f32) -> El<'a, M> {
    container(Space::new().width(size).height(size))
        .style(move |_| container::Style { background: Some(Background::Color(c)), ..Default::default() })
        .into()
}

/// A body with a hairline around it.
pub fn panel<'a, M: 'a>(content: impl Into<El<'a, M>>, bg: Color, line: Color) -> container::Container<'a, M> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: border(line),
        ..Default::default()
    })
}

/// A floating panel: hairline in the text colour and a hard offset shadow, like the mock.
pub fn floating<'a, M: 'a>(content: impl Into<El<'a, M>>, p: &'static Palette) -> container::Container<'a, M> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(p.inset)),
        border: border(p.text),
        shadow: Shadow { color: p.shadow, offset: Vector::new(10.0, 10.0), blur_radius: 0.0 },
        ..Default::default()
    })
}

/// A plain rule.
pub fn rule<'a, M: 'a>(c: Color) -> El<'a, M> {
    container(Space::new().width(Length::Fill).height(1))
        .style(move |_| container::Style { background: Some(Background::Color(c)), ..Default::default() })
        .into()
}

pub fn vrule<'a, M: 'a>(c: Color) -> El<'a, M> {
    container(Space::new().width(1).height(Length::Fill))
        .style(move |_| container::Style { background: Some(Background::Color(c)), ..Default::default() })
        .into()
}

/// How a key looks.
#[derive(Clone, Copy, PartialEq)]
pub enum Key {
    /// Filled with the text colour: the chosen one, or the main action.
    Solid,
    /// Signal-coloured: the one thing to do now.
    Signal,
    /// Hairline only.
    Ghost,
}

/// A square key with a monospace label.
pub fn key<'a, M: Clone + 'a>(s: impl ToString, kind: Key, on: Option<M>, p: &'static Palette) -> El<'a, M> {
    let (bg, fg, line) = match kind {
        Key::Solid => (p.text, p.inset, p.text),
        Key::Signal => (p.signal, p.on_signal, p.signal),
        Key::Ghost => (Color::TRANSPARENT, p.text, p.line_strong),
    };
    let font = if kind == Key::Ghost { LABEL } else { LABEL_BOLD };
    button(text(s.to_string().to_uppercase()).font(font).size(11.5))
        .padding(Padding::from([9, 16]))
        .style(move |_, status| {
            let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if hover && kind == Key::Ghost { p.raised } else { bg })),
                text_color: fg,
                border: border(if hover { p.text } else { line }),
                ..Default::default()
            }
        })
        .on_press_maybe(on)
        .into()
}

/// A row of keys where one is chosen: FLUID | QUICK | OFF.
pub fn segmented<'a, M: Clone + 'a>(
    options: &[&str],
    chosen: usize,
    on: impl Fn(usize) -> M,
    p: &'static Palette,
) -> El<'a, M> {
    let mut r = row![];
    for (i, o) in options.iter().enumerate() {
        r = r.push(key(o, if i == chosen { Key::Solid } else { Key::Ghost }, Some(on(i)), p));
    }
    r.into()
}

/// A square toggle: a block that slides.
pub fn toggle<'a, M: Clone + 'a>(on: bool, msg: M, p: &'static Palette) -> El<'a, M> {
    let knob = container(Space::new().width(16).height(16))
        .style(move |_| container::Style { background: Some(Background::Color(p.inset)), ..Default::default() });
    let track = container(knob)
        .width(44)
        .height(22)
        .padding(3)
        .align_x(if on { Alignment::End } else { Alignment::Start })
        .style(move |_| container::Style {
            background: Some(Background::Color(if on { p.signal } else { p.line_strong })),
            ..Default::default()
        });
    button(track).padding(0).style(|_, _| button::Style::default()).on_press(msg).into()
}

/// A fader drawn as cells: `filled` of `count` lit.
pub fn cells<'a, M: 'a>(count: usize, filled: usize, lit: Color, p: &'static Palette) -> El<'a, M> {
    let mut r = row![].spacing(2);
    for i in 0..count {
        let c = if i < filled { lit } else { p.line };
        r = r.push(
            container(Space::new().width(Length::Fill).height(14))
                .width(Length::Fill)
                .style(move |_| container::Style { background: Some(Background::Color(c)), ..Default::default() }),
        );
    }
    r.width(Length::Fill).into()
}

/// The strip at the top of every window: number, name, and square window keys.
pub fn title_strip<'a, M: Clone + 'a>(
    number: usize,
    name: &str,
    focused: bool,
    close: Option<M>,
    p: &'static Palette,
) -> El<'a, M> {
    let (bg, fg) = if focused { (p.signal, p.on_signal) } else { (p.raised, p.text) };
    let title = text(format!("W.{number:02} — {}", name.to_uppercase())).font(LABEL_BOLD).size(11).color(fg);
    let wkey = |glyph: &'static str, m: Option<M>| {
        button(text(glyph).font(LABEL).size(12).color(fg).align_x(Alignment::Center))
            .width(30)
            .height(30)
            .padding(Padding::from([7, 0]))
            .style(move |_, status| button::Style {
                background: matches!(status, button::Status::Hovered)
                    .then_some(Background::Color(Color { a: 0.15, ..p.shadow })),
                text_color: fg,
                ..Default::default()
            })
            .on_press_maybe(m)
    };
    container(
        row![
            Space::new().width(10),
            title,
            Space::new().width(Length::Fill),
            wkey("_", None),
            wkey("□", None),
            wkey("×", close),
        ]
        .align_y(Alignment::Center)
        .height(30),
    )
    .style(move |_| container::Style { background: Some(Background::Color(bg)), ..Default::default() })
    .into()
}

/// Rows of a definition list: LABEL | value, hairlines between.
pub fn spec_row<'a, M: 'a>(k: &str, v: impl Into<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    column![
        row![
            container(label(k, p)).width(220).padding(Padding::from([20, 32])),
            container(v).padding(Padding::from([14, 0]))
        ]
        .align_y(Alignment::Center),
        rule(p.line),
    ]
    .into()
}
