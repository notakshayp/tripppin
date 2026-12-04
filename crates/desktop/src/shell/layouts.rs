//! The layout keypad (Super+Z): eight ways to arrange the windows of the focused desktop.
//! Pick one with a click or the number keys 1 to 8; Esc or a click outside closes it.
//!
//! Hyprland has two tiling layouts we can use, and sets the layout per desktop with a
//! workspace rule (`keyword workspace N,layout:...`):
//!
//! - `master`: one big window and a stack beside it. Its orientation (`layoutmsg orientation*`)
//!   and the big window's share (`layoutmsg mfact exact F`) give most of the keys.
//! - `dwindle`: every new window splits the one that has focus, in halves.
//!
//! What each key does (the windows in the picture are only an example; the layout applies to
//! however many windows the desktop has):
//!
//! 1. two equal columns: master on the left, share 0.5
//! 2. a big window on the left (two thirds) and the rest stacked on the right: master left, 0.667
//! 3. three equal columns: master in the centre (share 0.333), the others on either side
//! 4. a grid: dwindle. Hyprland has no grid layout, so with more than two windows this is
//!    halves of halves rather than an even grid
//! 5. one window at a time: toggles maximise (`fullscreen 1`) on the focused window
//! 6. a narrow column on the left and a wide one on the right: master on the right, 0.667
//! 7. a half on the left and the rest stacked on the right: master left, share 0.5
//! 8. a wide window in the middle with a column each side: master in the centre, share 0.5

use super::hypr;
use super::overview::Act;
use crate::kit::{self, El};
use crate::theme::{LABEL, Mode, Palette};
use iced::widget::{Space, button, column, container, mouse_area, responsive, row, stack, text};
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, event, keyboard};

/// Cells of each layout as (x, y, width, height) fractions of the picture.
pub const LAYOUTS: [&[(f32, f32, f32, f32)]; 8] = [
    &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 1.0)],
    &[(0.0, 0.0, 0.667, 1.0), (0.667, 0.0, 0.333, 0.5), (0.667, 0.5, 0.333, 0.5)],
    &[(0.0, 0.0, 0.333, 1.0), (0.333, 0.0, 0.333, 1.0), (0.667, 0.0, 0.333, 1.0)],
    &[(0.0, 0.0, 0.5, 0.5), (0.5, 0.0, 0.5, 0.5), (0.0, 0.5, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)],
    &[(0.0, 0.0, 1.0, 1.0)],
    &[(0.0, 0.0, 0.333, 1.0), (0.333, 0.0, 0.667, 1.0)],
    &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)],
    &[(0.0, 0.0, 0.25, 1.0), (0.25, 0.0, 0.5, 1.0), (0.75, 0.0, 0.25, 1.0)],
];

/// The Hyprland requests that apply layout `n` (0 to 7) to desktop `ws`.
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
}

#[derive(Clone, Debug)]
pub enum Ev {
    Hover(Option<usize>),
    Pick(usize),
    Key(keyboard::Event),
    Close,
}

impl Keypad {
    pub fn new(mode: Mode) -> Self {
        Keypad { mode, hover: None }
    }

    pub fn update(&mut self, ev: Ev) -> Act {
        match ev {
            Ev::Hover(h) => self.hover = h,
            Ev::Pick(n) => {
                // The keypad closes at once; the layout is applied beside it.
                std::thread::spawn(move || apply(n));
                return Act::Close;
            }
            Ev::Close => return Act::Close,
            Ev::Key(keyboard::Event::KeyPressed { key, .. }) => match key.as_ref() {
                keyboard::Key::Named(keyboard::key::Named::Escape) => return Act::Close,
                keyboard::Key::Character(c) => {
                    if let Some(n) = c.parse::<usize>().ok().filter(|n| (1..=8).contains(n)) {
                        return self.update(Ev::Pick(n - 1));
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
fn picture<'a>(cells: &'static [(f32, f32, f32, f32)], hot: bool, p: &'static Palette) -> El<'a, Ev> {
    responsive(move |size| {
        let mut layers = stack![Space::new().width(Length::Fill).height(Length::Fill)];
        for (i, &(x, y, w, h)) in cells.iter().enumerate() {
            let c = if hot && i == 0 { p.signal } else { p.line_strong };
            let cell = container(Space::new())
                .width((w * size.width - 3.0).max(2.0))
                .height((h * size.height - 3.0).max(2.0))
                .style(move |_| fill(c));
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
    let mut grid = column![];
    for r in 0..2 {
        let mut line = row![];
        for c in 0..4 {
            let i = r * 4 + c;
            let hot = k.hover == Some(i);
            let key = button(
                column![text(format!("{}", i + 1)).font(LABEL).size(9).color(p.dim), picture(LAYOUTS[i], hot, p)]
                    .spacing(8)
                    .padding(Padding { top: 6.0, right: 12.0, bottom: 12.0, left: 8.0 }),
            )
            .width(Length::Fill)
            .height(92)
            .padding(0)
            .on_press(Ev::Pick(i))
            .style(move |_, _| button::Style {
                background: Some(Background::Color(if hot { p.raised } else { Color::TRANSPARENT })),
                text_color: p.text,
                border: hair(p.line),
                ..Default::default()
            });
            line = line.push(mouse_area(key).on_enter(Ev::Hover(Some(i))).on_exit(Ev::Hover(None)));
        }
        grid = grid.push(line);
    }
    let keypad = kit::floating(
        column![
            container(
                row![
                    text("LAYOUT").font(LABEL).size(11).color(p.text),
                    Space::new().width(Length::Fill),
                    text("1…8 · ESC").font(LABEL).size(11).color(p.dim)
                ]
                .align_y(Alignment::Center)
            )
            .padding(Padding::from([10, 12])),
            kit::rule(p.line_strong),
            grid,
            container(text("APPLIES TO THIS DESKTOP · SUPER + DRAG TO SWAP").font(LABEL).size(10.5).color(p.muted))
                .padding(Padding::from([10, 12])),
        ],
        p,
    )
    .width(380);

    // The whole screen is a catcher: a click outside the keypad closes it.
    let dim = Color { a: 0.45, ..p.ground };
    let sheet = container(
        row![Space::new().width(Length::Fill), keypad, Space::new().width(50)]
            .align_y(Alignment::Center)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| fill(dim));
    // Clicks on the keypad itself are taken by its keys; a click anywhere else closes.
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
        assert!(commands(8, 1).is_empty());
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
