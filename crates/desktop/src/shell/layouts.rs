//! The layout keypad (Super+Z): twelve ways to arrange the windows of the focused desktop,
//! across vertical columns, a grid, full view, and horizontal slices.
//! Pick one with a click or the top-row keys (`1`–`9`, `0`, `-`, `=`); Esc or a click outside closes it.
//!
//! Hyprland has two tiling layouts we can use, and sets the layout per desktop with a
//! workspace rule (`keyword workspace N,layout:...`):
//!
//! - `master`: one big window and a stack beside (or below/above) it. Its orientation
//!   (`layoutmsg orientation*`) and the big window's share (`layoutmsg mfact exact F`) give
//!   both vertical and horizontal slice layouts.
//! - `dwindle`: every new window splits the one that has focus, in halves.
//!
//! What each key does (the windows in the picture are only an example; the layout applies to
//! however many windows the desktop has):
//!
//!  1. two equal columns: master on the left, share 0.5
//!  2. a big window on the left (two thirds) and the rest stacked on the right: master left, 0.667
//!  3. three equal columns: master in the centre (share 0.333), the others on either side
//!  4. a grid: dwindle. Hyprland has no grid layout, so with more than two windows this is
//!     halves of halves rather than an even grid
//!  5. one window at a time: toggles maximise (`fullscreen 1`) on the focused window
//!  6. a narrow column on the left and a wide one on the right: master on the right, 0.667
//!  7. a half on the left and the rest stacked on the right: master left, share 0.5
//!  8. a wide window in the middle with a column each side: master in the centre, share 0.5
//!  9. two equal horizontal slices: master on top, share 0.5
//! 10. (key `0`) a big slice on top (two thirds) and a strip below: master on top, share 0.667
//! 11. (key `-`) a strip on top (one third) and a big slice below: master on bottom, share 0.667
//! 12. (key `=`) two halves on top and a half slice below: master on bottom, share 0.5

use super::hypr;
use super::overview::Act;
use crate::kit::{self, El};
use crate::theme::{Mode, Palette, label_font};
use iced::widget::{Space, button, column, container, image, mouse_area, responsive, row, stack, text};
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, event, keyboard};

const KEYS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="];

/// Cells of each layout as (x, y, width, height) fractions of the picture.
pub const LAYOUTS: [&[(f32, f32, f32, f32)]; 12] = [
    &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 1.0)],
    &[(0.0, 0.0, 0.667, 1.0), (0.667, 0.0, 0.333, 0.5), (0.667, 0.5, 0.333, 0.5)],
    &[(0.0, 0.0, 0.333, 1.0), (0.333, 0.0, 0.333, 1.0), (0.667, 0.0, 0.333, 1.0)],
    &[(0.0, 0.0, 0.5, 0.5), (0.5, 0.0, 0.5, 0.5), (0.0, 0.5, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)],
    &[(0.0, 0.0, 1.0, 1.0)],
    &[(0.0, 0.0, 0.333, 1.0), (0.333, 0.0, 0.667, 1.0)],
    &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)],
    &[(0.0, 0.0, 0.25, 1.0), (0.25, 0.0, 0.5, 1.0), (0.75, 0.0, 0.25, 1.0)],
    &[(0.0, 0.0, 1.0, 0.5), (0.0, 0.5, 1.0, 0.5)],
    &[(0.0, 0.0, 1.0, 0.667), (0.0, 0.667, 0.5, 0.333), (0.5, 0.667, 0.5, 0.333)],
    &[(0.0, 0.333, 1.0, 0.667), (0.0, 0.0, 1.0, 0.333)],
    &[(0.0, 0.5, 1.0, 0.5), (0.0, 0.0, 0.5, 0.5), (0.5, 0.0, 0.5, 0.5)],
];

/// The Hyprland requests that apply layout `n` (0 to 11) to desktop `ws`.
pub fn commands(n: usize, ws: i64) -> Vec<String> {
    let master = |orientation: &str, share: f32| {
        vec![
            format!("keyword workspace {ws},layout:master"),
            format!("dispatch layoutmsg orientation{orientation}"),
            format!("dispatch layoutmsg mfact exact {share}"),
        ]
    };
    match n {
        0 => master("left", 0.5),
        1 => master("left", 0.667),
        2 => master("center", 0.333),
        3 => vec![format!("keyword workspace {ws},layout:dwindle")],
        4 => vec!["dispatch fullscreen 1".into()],
        5 => master("right", 0.667),
        6 => master("left", 0.5),
        7 => master("center", 0.5),
        8 => master("top", 0.5),
        9 => master("top", 0.667),
        10 => master("bottom", 0.667),
        11 => master("bottom", 0.5),
        _ => Vec::new(),
    }
}

/// Applies layout `n` to the focused desktop.
pub fn apply(n: usize) {
    let ws = hypr::request("j/activeworkspace").map(|s| hypr::parse_active_workspace(&s)).unwrap_or(1);
    for (i, c) in commands(n, ws).iter().enumerate() {
        if i > 0 {
            // The workspace rule has to land before the layout message does.
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        let _ = hypr::request(c);
    }
}

pub struct Keypad {
    pub mode: Mode,
    hover: Option<usize>,
    expanded: bool,
    /// Pictures of this desktop's windows, the focused one first, shown in the cells.
    thumbs: Vec<image::Handle>,
}

/// Live pictures of the windows on the focused desktop.
pub fn thumbs() -> Vec<image::Handle> {
    let Some(d) = super::overview::fetch() else { return Vec::new() };
    let mut wins: Vec<_> = d.wins.iter().filter(|w| w.workspace == d.current && w.thumb.is_some()).collect();
    wins.sort_by_key(|w| w.address != d.focused);
    wins.into_iter().filter_map(|w| w.thumb.clone()).collect()
}

#[derive(Clone, Debug)]
pub enum Ev {
    Hover(Option<usize>),
    Pick(usize),
    Swap,
    More,
    Key(keyboard::Event),
    Thumbs(Vec<image::Handle>),
    Close,
}

impl Keypad {
    pub fn new(mode: Mode) -> Self {
        Keypad { mode, hover: None, expanded: false, thumbs: Vec::new() }
    }

    pub fn update(&mut self, ev: Ev) -> Act {
        match ev {
            Ev::Hover(h) => self.hover = h,
            Ev::Pick(n) => {
                // The keypad closes at once; the layout is applied beside it.
                std::thread::spawn(move || apply(n));
                return Act::Close;
            }
            Ev::Swap => {
                std::thread::spawn(|| {
                    let Some(d) = super::overview::fetch() else { return };
                    let Some(other) = d
                        .wins
                        .iter()
                        .find(|w| w.workspace == d.current && !w.address.is_empty() && w.address != d.focused)
                    else {
                        return;
                    };
                    if d.focused.is_empty() {
                        return;
                    }
                    let _ = hypr::request(&format!("dispatch focuswindow address:{}", d.focused));
                    let _ = hypr::request(&format!("dispatch swapwindow address:{}", other.address));
                });
                return Act::Close;
            }
            Ev::More => self.expanded = !self.expanded,
            Ev::Thumbs(t) => self.thumbs = t,
            Ev::Close => return Act::Close,
            Ev::Key(keyboard::Event::KeyPressed { key, .. }) => match key.as_ref() {
                keyboard::Key::Named(keyboard::key::Named::Escape) => return Act::Close,
                keyboard::Key::Character(c) => {
                    if let Some(i) = KEYS.iter().position(|k| *k == c) {
                        return self.update(Ev::Pick(i));
                    }
                }
                _ => {}
            },
            Ev::Key(_) => {}
        }
        Act::None
    }
}

pub fn subscription() -> Subscription<Ev> {
    event::listen_with(|e, _, _| match e {
        iced::Event::Keyboard(k) => Some(Ev::Key(k)),
        _ => None,
    })
}

fn fill(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(c)), ..Default::default() }
}

fn hair(c: Color) -> Border {
    Border { color: c, width: 1.0, radius: 0.0.into() }
}

/// The picture of one layout.
fn picture<'a>(
    cells: &'static [(f32, f32, f32, f32)],
    hot: bool,
    p: &'static Palette,
    thumbs: &'a [image::Handle],
) -> El<'a, Ev> {
    responsive(move |size| {
        let mut layers = stack![Space::new().width(Length::Fill).height(Length::Fill)];
        for (i, &(x, y, w, h)) in cells.iter().enumerate() {
            let c = if hot && i == 0 { p.signal } else { p.line_strong };
            let content: El<'a, Ev> = match thumbs.get(i % thumbs.len().max(1)) {
                Some(path) => image(path.clone())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(iced::ContentFit::Contain)
                    .into(),
                None => Space::new().into(),
            };
            let cell = container(content)
                .width((w * size.width - 3.0).max(2.0))
                .height((h * size.height - 3.0).max(2.0))
                .padding(1)
                .style(move |_| container::Style {
                    background: Some(Background::Color(c)),
                    border: hair(c),
                    ..Default::default()
                });
            layers = layers.push(container(cell).padding(Padding {
                left: x * size.width,
                top: y * size.height,
                right: 0.0,
                bottom: 0.0,
            }));
        }
        layers.into()
    })
    .into()
}

pub fn view(k: &Keypad) -> El<'_, Ev> {
    let p = k.mode.palette();
    let quick = |label: &'static str, glyph: El<'static, Ev>, action: Ev, selected: bool| {
        let key = button(container(glyph).center(34))
            .width(34)
            .height(34)
            .padding(0)
            .style(move |_, st| button::Style {
                background: (selected || matches!(st, button::Status::Hovered | button::Status::Pressed))
                    .then_some(Background::Color(p.raised)),
                border: iced::border::rounded(8),
                ..Default::default()
            })
            .on_press(action);
        kit::tip(key, label, p)
    };
    let diagram = |index: usize| -> El<'static, Ev> {
        container(picture(LAYOUTS[index], false, p, &[])).width(17).height(17).into()
    };
    let bar = row![
        quick("Side by side", diagram(0), Ev::Pick(0), true),
        quick("Stack", diagram(8), Ev::Pick(8), false),
        quick("Swap focused windows", text("⇄").size(20).color(p.text).into(), Ev::Swap, false),
        container(text("Drag a title to an edge").font(label_font()).size(13).color(p.muted))
            .padding(Padding { left: 8.0, ..Padding::ZERO })
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    let more = button(
        text(if k.expanded { "Hide layouts" } else { "More layouts" }).font(label_font()).size(12).color(p.muted),
    )
    .padding(Padding::from([6, 8]))
    .style(move |_, st| button::Style {
        background: matches!(st, button::Status::Hovered | button::Status::Pressed)
            .then_some(Background::Color(p.raised)),
        ..Default::default()
    })
    .on_press(Ev::More);
    let mut controls = column![bar, more].spacing(6).align_x(Alignment::Center);
    if k.expanded {
        let mut grid = column![].spacing(2);
        for r in 0..3 {
            let mut line = row![].spacing(2);
            for c in 0..4 {
                let i = r * 4 + c;
                let hot = k.hover == Some(i);
                let key = button(
                    column![
                        text(KEYS[i]).font(label_font()).size(11).color(p.muted),
                        picture(LAYOUTS[i], hot, p, &k.thumbs)
                    ]
                    .spacing(5)
                    .padding(Padding::from([7, 9])),
                )
                .width(Length::Fill)
                .height(72)
                .padding(0)
                .on_press(Ev::Pick(i))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(if hot { p.raised } else { Color::TRANSPARENT })),
                    border: iced::border::rounded(7),
                    ..Default::default()
                });
                line = line.push(mouse_area(key).on_enter(Ev::Hover(Some(i))).on_exit(Ev::Hover(None)));
            }
            grid = grid.push(line);
        }
        let panel = kit::floating(
            column![text("Layouts · 1–9, 0, -, =").font(label_font()).size(12).color(p.muted), grid]
                .spacing(8)
                .padding(12),
            p,
        )
        .width(340);
        controls = controls.push(panel);
    }
    // Keep the quick actions close to the top edge, like the window layout controls.
    let sheet = container(controls)
        .padding(Padding { top: 30.0, ..Padding::ZERO })
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Start)
        .style(move |_| fill(Color { a: 0.15, ..p.ground }));
    mouse_area(sheet).on_press(Ev::Close).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_layout_has_cells_that_fit_and_a_command() {
        for (n, cells) in LAYOUTS.iter().enumerate() {
            assert!(!cells.is_empty() && !commands(n, 1).is_empty());
            for &(x, y, w, h) in *cells {
                assert!(x + w <= 1.01 && y + h <= 1.01);
            }
        }
        assert!(commands(12, 1).is_empty());
    }

    #[test]
    fn horizontal_slices_use_top_and_bottom_master_orientations() {
        assert_eq!(
            commands(8, 2),
            vec![
                "keyword workspace 2,layout:master",
                "dispatch layoutmsg orientationtop",
                "dispatch layoutmsg mfact exact 0.5",
            ]
        );
        assert_eq!(
            commands(10, 2),
            vec![
                "keyword workspace 2,layout:master",
                "dispatch layoutmsg orientationbottom",
                "dispatch layoutmsg mfact exact 0.667",
            ]
        );
    }

    #[test]
    fn two_thirds_left_is_master_left_with_a_big_share() {
        let c = commands(1, 3);
        assert_eq!(c[0], "keyword workspace 3,layout:master");
        assert!(c[1].ends_with("orientationleft") && c[2].ends_with("0.667"));
        assert_eq!(commands(4, 1), vec!["dispatch fullscreen 1"]);
    }

    #[test]
    fn escape_closes_and_other_keys_do_nothing() {
        let mut k = Keypad::new(Mode::Dark);
        let press = |key: keyboard::Key| {
            Ev::Key(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::default(),
                text: None,
                repeat: false,
            })
        };
        assert_eq!(k.update(press(keyboard::Key::Named(keyboard::key::Named::Escape))), Act::Close);
        assert_eq!(k.update(press(keyboard::Key::Character("x".into()))), Act::None);
    }
}
