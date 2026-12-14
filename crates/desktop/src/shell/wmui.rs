//! Window controls and a translucent placement preview over the active split.

use super::wm::{Act, Ev, Win, Wm, short_name};
use crate::kit::{self, El, Icon};
use crate::theme::{Palette, label_bold};
use iced::widget::{Space, button, column, container, image, mouse_area, pin, row, svg, text};
use iced::{Alignment, Background, Border, Color, Length, Padding};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

pub const CTL_W: u32 = kit::STRIP_W;
pub const CTL_H: u32 = 30;
const CELL: f32 = 30.0;
/// The shelf and tray keys: square, like the dock's.
pub const KEY: u32 = 72;
pub const SHELF_W: u32 = KEY + 12;
pub const SHELF_HEAD: u32 = 56;

fn fill(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(c)), ..Default::default() }
}

fn hair(c: Color) -> Border {
    Border { color: c, width: 1.0, radius: 5.0.into() }
}

fn glyphs() -> &'static [svg::Handle; 2] {
    static H: OnceLock<[svg::Handle; 2]> = OnceLock::new();
    H.get_or_init(|| {
        let make = |d: &str| {
            svg::Handle::from_memory(
                format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#fff\" \
                     stroke-width=\"2\" stroke-linecap=\"square\"><path d=\"{d}\"/></svg>"
                )
                .into_bytes(),
            )
        };
        // Corner brackets pulling outward (focus), and two columns of dots (the grip).
        [
            make("M4 9V4H9M20 9V4H15M4 15V20H9M20 15V20H15"),
            make("M8 5h1M8 9h1M8 13h1M8 17h1M8 21h1M8 1h1M15 5h1M15 9h1M15 13h1M15 17h1M15 21h1M15 1h1"),
        ]
    })
}

fn glyph<'a>(i: usize, size: f32, c: Color) -> El<'a, Ev> {
    svg(glyphs()[i].clone()).width(size).height(size).style(move |_, _| svg::Style { color: Some(c) }).into()
}

/// The strip that slides down from a window's top edge. `w` is the window it acts on.
pub fn ctl_view<'a>(wm: &'a Wm, w: &'a Win, p: &'static Palette) -> El<'a, Ev> {
    let key = |act: Act, art: El<'a, Ev>, danger: bool| -> El<'a, Ev> {
        let b = button(container(art).center(Length::Fill))
            .width(CELL)
            .height(Length::Fill)
            .padding(0)
            .style(move |_, st| {
                let hot = matches!(st, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: hot.then_some(Background::Color(if danger {
                        Color { a: 0.14, ..p.danger }
                    } else {
                        p.raised
                    })),
                    text_color: p.text,
                    ..Default::default()
                }
            })
            .on_press(Ev::Press(act));
        mouse_area(b).on_enter(Ev::Hover(Some(act))).on_exit(Ev::Hover(None)).into()
    };
    let ink = |act: Act, danger: bool| if wm.hover == Some(act) && danger { p.danger } else { p.text };
    let max_icon = if w.fullscreen == 1 { Icon::Restore } else { Icon::Maximise };
    let label = wm
        .hover
        .map_or_else(|| short_name(if w.class.is_empty() { &w.title } else { &w.class }), |a| a.name().to_string());
    let grip = mouse_area(
        container(glyph(1, 16.0, if wm.hover == Some(Act::Grip) { p.signal } else { p.muted }))
            .width(CELL - 2.0)
            .height(Length::Fill)
            .center(Length::Shrink),
    )
    .on_press(Ev::Press(Act::Grip))
    .on_enter(Ev::Hover(Some(Act::Grip)))
    .on_exit(Ev::Hover(None))
    .interaction(iced::mouse::Interaction::Grab);
    let strip = row![
        grip,
        kit::vrule(p.line),
        container(kit::mono(label, 10.0, if wm.hover.is_some() { p.signal } else { p.muted }))
            .width(Length::Fill)
            .padding(Padding::from([0.0, 10.0]))
            .center_y(Length::Fill),
        kit::vrule(p.line),
        key(Act::Minimise, kit::icon(Icon::Minimise, 14.0, ink(Act::Minimise, false)), false),
        key(Act::Focus, glyph(0, 14.0, ink(Act::Focus, false)), false),
        key(Act::Maximise, kit::icon(max_icon, 14.0, ink(Act::Maximise, false)), false),
        key(Act::Close, kit::icon(Icon::Close, 14.0, ink(Act::Close, true)), true),
    ]
    .height(Length::Fill);
    let body = mouse_area(container(strip).width(CTL_W as f32).height(CTL_H as f32).style(move |_| container::Style {
        background: Some(Background::Color(p.inset)),
        border: Border { radius: 9.0.into(), ..hair(p.line) },
        ..Default::default()
    }))
    .on_double_click(Ev::Double);
    // It slides in from behind the window's top edge: the surface clips what is still above it.
    let t = wm.reveal.value.clamp(0.0, 1.0);
    pin(body).y(-(1.0 - t) * CTL_H as f32).width(Length::Fill).height(Length::Fill).into()
}

/// While a drag is up: an edge bar when the pointer is on a screen edge (the window goes to
/// another desktop), else a translucent preview of the split. Only a drop moves the actual windows.
pub fn drop_view<'a>(wm: &'a Wm, p: &'static Palette) -> El<'a, Ev> {
    let Some(d) = &wm.drag else { return Space::new().into() };
    let sig = p.signal;
    if d.edge != 0 {
        let ws = super::wm::edge_ws(&wm.f.wins, wm.f.ws, d.edge);
        let word = match ws {
            _ if d.switched => format!("DESKTOP {}", wm.f.ws),
            Some(n) if wm.f.wins.iter().any(|w| w.ws == n) => format!("HOLD · DESKTOP {n}"),
            Some(n) => format!("HOLD · NEW DESKTOP {n}"),
            None => "NO DESKTOP THERE".to_string(),
        };
        // The bar fills out as the dwell runs, then the desktop slides over.
        let grow = if d.switched { 0.0 } else { d.dwell(std::time::Instant::now()) };
        let bar = container(Space::new()).width(4.0 + 12.0 * grow).height(Length::Fill).style(move |_| fill(sig));
        let label =
            container(kit::mono(word, 11.0, p.on_signal)).padding(Padding::from([5.0, 10.0])).style(move |_| fill(sig));
        let label = container(label)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_y(Length::Fill)
            .align_x(if d.edge < 0 { Alignment::Start } else { Alignment::End });
        let bar =
            container(bar).width(Length::Fill).align_x(if d.edge < 0 { Alignment::Start } else { Alignment::End });
        return iced::widget::stack![bar, label].into();
    }
    let Some(w) = d.target.as_deref().and_then(|id| wm.win(id)) else { return Space::new().into() };
    let (dx, dy, width, height) = d.zone.projection(w.size.0 as f32, w.size.1 as f32);
    let (x, y) = ((w.at.0 - wm.f.mon.x) as f32 + dx, (w.at.1 - wm.f.mon.y) as f32 + dy);
    let label = container(text(d.zone.word()).font(label_bold()).size(15).color(p.on_signal))
        .padding([10, 16])
        .style(move |_| container::Style { border: iced::border::rounded(10), ..fill(sig) });
    let frame = container(label).center_x(width).center_y(height).style(move |_| container::Style {
        background: Some(Background::Color(Color { a: 0.18, ..sig })),
        border: Border { color: sig, width: 2.0, radius: 14.0.into() },
        ..Default::default()
    });
    pin(frame).x(x).y(y).width(Length::Fill).height(Length::Fill).into()
}

fn art<'a>(class: &str, name: &str, icons: &HashMap<String, Option<PathBuf>>, p: &'static Palette) -> El<'a, Ev> {
    let size = 32.0;
    let found = icons.get(&class.to_lowercase()).and_then(Option::as_ref);
    match found {
        Some(path) if path.extension().is_some_and(|e| e == "svg") => {
            svg(svg::Handle::from_path(path)).width(size).height(size).into()
        }
        Some(path) => image(image::Handle::from_path(path)).width(size).height(size).into(),
        None => match super::dock::own_glyph(class) {
            // One of ours: just its glyph, no box.
            Some(g) => container(text(crate::theme::shown(g)).font(label_bold()).size(22).color(p.text))
                .width(size)
                .height(size)
                .center(Length::Shrink)
                .into(),
            // Anything else without an icon: a tile with its first letter.
            None => {
                let initial =
                    short_name(if name.is_empty() { class } else { name }).chars().next().unwrap_or('?').to_string();
                container(text(crate::theme::shown(initial)).font(label_bold()).size(15).color(p.muted))
                    .width(size)
                    .height(size)
                    .center(Length::Shrink)
                    .style(move |_| container::Style {
                        border: Border { radius: 9.0.into(), ..hair(p.line) },
                        ..Default::default()
                    })
                    .into()
            }
        },
    }
}

/// A square key for a window: its icon and short name, F-key style like the dock.
pub fn win_key<'a>(
    w: &'a Win,
    n: usize,
    icons: &HashMap<String, Option<PathBuf>>,
    p: &'static Palette,
    on: Ev,
) -> El<'a, Ev> {
    let name = short_name(&w.class);
    let body = iced::widget::stack![
        container(
            column![art(&w.class, &w.class, icons, p), kit::mono(&name, 9.0, p.muted)]
                .spacing(4)
                .align_x(Alignment::Center)
        )
        .center(Length::Fill),
        container(kit::mono(format!("{n}"), 9.0, p.dim)).padding(5),
    ];
    button(body)
        .width(KEY as f32)
        .height(KEY as f32)
        .padding(0)
        .style(move |_, st| button::Style {
            background: Some(Background::Color(if matches!(st, button::Status::Hovered | button::Status::Pressed) {
                p.raised
            } else {
                p.panel
            })),
            text_color: p.text,
            border: Border { radius: 9.0.into(), ..hair(p.line) },
            ..Default::default()
        })
        .on_press(on)
        .into()
}

/// The shelf: a header that leaves focus mode, then the windows that are out of the way.
pub fn shelf_view<'a>(wm: &'a Wm, icons: &HashMap<String, Option<PathBuf>>, p: &'static Palette) -> El<'a, Ev> {
    let head = button(
        container(
            column![glyph(0, 16.0, p.signal), text("Exit").font(crate::theme::label_bold()).size(12).color(p.text)]
                .spacing(4)
                .align_x(Alignment::Center),
        )
        .center(Length::Fill),
    )
    .width(KEY as f32)
    .height(SHELF_HEAD as f32)
    .padding(0)
    .style(move |_, st| button::Style {
        background: Some(Background::Color(if matches!(st, button::Status::Hovered) { p.raised } else { p.inset })),
        text_color: p.text,
        border: Border { radius: 12.0.into(), ..hair(p.line) },
        ..Default::default()
    })
    .on_press(Ev::FocusToggle);
    let mut col = column![head].spacing(6).align_x(Alignment::Center);
    for (i, w) in wm.shelf().into_iter().enumerate() {
        col = col.push(win_key(w, i + 1, icons, p, Ev::ShelfSwap(w.addr.clone())));
    }
    container(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding { top: 6.0, left: 6.0, right: 6.0, bottom: 6.0 })
        .style(move |_| container::Style {
            background: Some(Background::Color(p.inset)),
            border: Border { radius: 9.0.into(), ..hair(p.line) },
            ..Default::default()
        })
        .into()
}

/// How many minimised windows the tray shows as keys before the rest go behind +N.
pub const TRAY_KEYS: usize = 6;

/// Minimised windows, a key each (the first few); pressing one brings it back. Past
/// [`TRAY_KEYS`], a +N key opens the whole list.
pub fn tray_view<'a>(wm: &'a Wm, icons: &HashMap<String, Option<PathBuf>>, p: &'static Palette) -> El<'a, Ev> {
    let wins = wm.minimised();
    let frame = move |c: El<'a, Ev>| -> El<'a, Ev> {
        container(c)
            .padding(6)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.inset)),
                border: Border { radius: 9.0.into(), ..hair(p.line) },
                ..Default::default()
            })
            .into()
    };
    if wm.tray_more && wins.len() > TRAY_KEYS {
        let mut col = column![
            button(
                container(kit::mono(format!("MINIMISED · {}   CLOSE LIST", wins.len()), 9.5, p.muted))
                    .center_y(Length::Fill)
                    .padding(Padding::from([0.0, 8.0]))
            )
            .width(Length::Fill)
            .height(LIST_ROW)
            .padding(0)
            .style(move |_, _| button::Style { text_color: p.text, ..Default::default() })
            .on_press(Ev::TrayMore)
        ]
        .spacing(2);
        for w in wins {
            let name = short_name(&w.class);
            col = col.push(
                button(
                    row![
                        container(art(&w.class, &w.class, icons, p))
                            .width(LIST_ROW)
                            .height(LIST_ROW)
                            .center(Length::Shrink),
                        kit::mono(name, 10.5, p.text),
                        Space::new().width(Length::Fill),
                        kit::mono(truncate(&w.title, 22), 9.5, p.dim),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(LIST_ROW)
                .padding(Padding::from([0.0, 6.0]))
                .style(move |_, st| button::Style {
                    background: matches!(st, button::Status::Hovered | button::Status::Pressed)
                        .then_some(Background::Color(p.raised)),
                    text_color: p.text,
                    ..Default::default()
                })
                .on_press(Ev::Restore(w.addr.clone())),
            );
        }
        return frame(col.into());
    }
    let n = wins.len();
    let mut r =
        row![container(kit::mono("MIN", 9.0, p.dim)).center_y(Length::Fill)].spacing(6).align_y(Alignment::Center);
    for (i, w) in wins.into_iter().take(TRAY_KEYS).enumerate() {
        r = r.push(win_key(w, i + 1, icons, p, Ev::Restore(w.addr.clone())));
    }
    if n > TRAY_KEYS {
        r = r.push(
            button(container(kit::mono(format!("+{}", n - TRAY_KEYS), 14.0, p.signal)).center(Length::Fill))
                .width(KEY as f32)
                .height(KEY as f32)
                .padding(0)
                .style(move |_, st| button::Style {
                    background: Some(Background::Color(if matches!(st, button::Status::Hovered) {
                        p.raised
                    } else {
                        p.panel
                    })),
                    text_color: p.text,
                    border: Border { radius: 12.0.into(), ..hair(p.line) },
                    ..Default::default()
                })
                .on_press(Ev::TrayMore),
        );
    }
    frame(r.into())
}

const LIST_ROW: f32 = 30.0;
const LIST_W: u32 = 360;

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

/// The tray's surface for `n` minimised windows (`more`: the whole list is open).
pub fn tray_size(n: usize, more: bool) -> (u32, u32) {
    if more && n > TRAY_KEYS {
        return (LIST_W, 12 + (n as u32 + 1) * (LIST_ROW as u32 + 2));
    }
    let keys = n.min(TRAY_KEYS) as u32 + u32::from(n > TRAY_KEYS);
    (30 + keys * (KEY + 6) + 12, KEY + 12)
}
