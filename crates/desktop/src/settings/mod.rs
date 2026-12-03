//! Settings: numbered pages down the left, the chosen page on the right.

mod about;
mod ai;
mod battery;
mod bluetooth;
mod display;
mod input;
mod privacy;
mod sound;
mod ui;
mod updates;
mod voice;
mod widgets;
mod wifi;
mod windows;

use crate::kit::{self, El, Key};
use crate::theme::{self, Mode, Palette, UI_BOLD};
use iced::widget::{Space, button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Task};

pub const PAGES: [&str; 14] = [
    "Wi-Fi",
    "Bluetooth",
    "Display",
    "Sound",
    "Appearance",
    "Desktop and windows",
    "Widgets",
    "AI and models",
    "Voice",
    "Privacy and permissions",
    "Keyboard and mouse",
    "Battery",
    "Updates",
    "About",
];

const MOTION: [&str; 3] = ["Fluid", "Quick", "Off"];
const SIGNALS: [(&str, u32); 5] = [
    ("Signal orange", 0xff5a1f),
    ("Spark green", 0x3ddc84),
    ("Cobalt", 0x3b5bdb),
    ("Sodium", 0xfcc419),
    ("Bone", 0xe8e4dc),
];

#[derive(Clone, Debug)]
pub enum Msg {
    Page(usize),
    Find(String),
    Theme(Option<Mode>),
    Signal(usize),
    Motion(usize),
    Grid,
    Close,
    Tick,
    Shot(iced::window::Screenshot),
    Wifi(wifi::Msg),
    Bluetooth(bluetooth::Msg),
    Display(display::Msg),
    Sound(sound::Msg),
    Windows(windows::Msg),
    Widgets(widgets::Msg),
    Ai(ai::Msg),
    Voice(voice::Msg),
    Privacy(privacy::Msg),
    Input(input::Msg),
    Battery(battery::Msg),
    Updates(updates::Msg),
    About(about::Msg),
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize, Default)]
struct Appearance {
    mode: Mode,
    /// `None`: follow the time of day.
    #[serde(default)]
    auto: bool,
    #[serde(default)]
    signal: usize,
    #[serde(default)]
    motion: usize,
    #[serde(default = "yes")]
    grid: bool,
}

fn yes() -> bool {
    true
}

impl Appearance {
    fn path() -> std::path::PathBuf {
        trip::paths::config_dir().join("appearance.json")
    }
    fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Appearance { grid: true, ..Default::default() })
    }
    fn save(&self) {
        let _ = std::fs::create_dir_all(trip::paths::config_dir());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Self::path(), s);
        }
    }
}

pub struct Settings {
    page: usize,
    find: String,
    look: Appearance,
    wifi: wifi::State,
    bluetooth: bluetooth::State,
    display: display::State,
    sound: sound::State,
    windows: windows::State,
    widgets: widgets::State,
    ai: ai::State,
    voice: voice::State,
    privacy: privacy::State,
    input: input::State,
    battery: battery::State,
    updates: updates::State,
    about: about::State,
}

impl Settings {
    fn new(page: usize) -> Self {
        Settings {
            page,
            find: String::new(),
            look: Appearance::load(),
            wifi: Default::default(),
            bluetooth: Default::default(),
            display: Default::default(),
            sound: Default::default(),
            windows: Default::default(),
            widgets: Default::default(),
            ai: Default::default(),
            voice: Default::default(),
            privacy: Default::default(),
            input: Default::default(),
            battery: Default::default(),
            updates: Default::default(),
            about: Default::default(),
        }
    }
}

/// Reads what a page shows, off the UI thread, when it is opened.
fn open(page: usize) -> Task<Msg> {
    match page {
        0 => wifi::open().map(Msg::Wifi),
        1 => bluetooth::open().map(Msg::Bluetooth),
        2 => display::open().map(Msg::Display),
        3 => sound::open().map(Msg::Sound),
        6 => widgets::open().map(Msg::Widgets),
        7 => ai::open().map(Msg::Ai),
        8 => voice::open().map(Msg::Voice),
        9 => privacy::open().map(Msg::Privacy),
        11 => battery::open().map(Msg::Battery),
        13 => about::open().map(Msg::About),
        _ => Task::none(),
    }
}

fn subscription(s: &Settings) -> iced::Subscription<Msg> {
    // Downloads and the updater move on their own; redraw while one runs.
    if s.ai.busy() || s.voice.busy() || s.updates.running() {
        iced::time::every(std::time::Duration::from_millis(500)).map(|_| Msg::Tick)
    } else {
        iced::Subscription::none()
    }
}

pub fn run(page: Option<&str>) -> anyhow::Result<()> {
    let start =
        page.and_then(|p| PAGES.iter().position(|n| n.to_lowercase().starts_with(&p.to_lowercase()))).unwrap_or(4);
    iced::application(
        move || (Settings::new(start), Task::batch([crate::shot::take(Msg::Shot), open(start)])),
        update,
        view,
    )
    .subscription(subscription)
    .title("Settings")
    .theme(|s: &Settings| theme::iced_theme(s.look.mode))
    .font(theme::INTER)
    .font(theme::MONO)
    .default_font(theme::UI)
    .window_size((1160.0, 760.0))
    .run()?;
    Ok(())
}

fn update(s: &mut Settings, m: Msg) -> Task<Msg> {
    match m {
        Msg::Page(i) => {
            s.page = i;
            return open(i);
        }
        Msg::Tick => {}
        Msg::Find(t) => s.find = t,
        Msg::Theme(mode) => {
            s.look.auto = mode.is_none();
            if let Some(mode) = mode {
                s.look.mode = mode;
            }
            s.look.save();
        }
        Msg::Signal(i) => {
            s.look.signal = i;
            s.look.save();
        }
        Msg::Motion(i) => {
            s.look.motion = i;
            s.look.save();
        }
        Msg::Grid => {
            s.look.grid = !s.look.grid;
            s.look.save();
        }
        Msg::Close => return iced::exit(),
        Msg::Shot(s) => return crate::shot::save(s),
        Msg::Wifi(m) => return wifi::update(&mut s.wifi, m).map(Msg::Wifi),
        Msg::Bluetooth(m) => return bluetooth::update(&mut s.bluetooth, m).map(Msg::Bluetooth),
        Msg::Display(m) => return display::update(&mut s.display, m).map(Msg::Display),
        Msg::Sound(m) => return sound::update(&mut s.sound, m).map(Msg::Sound),
        Msg::Windows(m) => return windows::update(&mut s.windows, m).map(Msg::Windows),
        Msg::Widgets(m) => return widgets::update(&mut s.widgets, m).map(Msg::Widgets),
        Msg::Ai(m) => return ai::update(&mut s.ai, m).map(Msg::Ai),
        Msg::Voice(m) => return voice::update(&mut s.voice, m).map(Msg::Voice),
        Msg::Privacy(m) => return privacy::update(&mut s.privacy, m).map(Msg::Privacy),
        Msg::Input(m) => return input::update(&mut s.input, m).map(Msg::Input),
        Msg::Battery(m) => return battery::update(&mut s.battery, m).map(Msg::Battery),
        Msg::Updates(m) => return updates::update(&mut s.updates, m).map(Msg::Updates),
        Msg::About(m) => return about::update(&mut s.about, m).map(Msg::About),
    }
    Task::none()
}

fn view(s: &Settings) -> El<'_, Msg> {
    let p = s.look.mode.palette();
    let body = row![nav(s, p), kit::vrule(p.line), page(s, p)].height(Length::Fill);
    container(column![kit::title_strip(5, "Settings", true, Some(Msg::Close), p), body])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.panel)),
            border: Border { color: p.signal, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .into()
}

fn nav<'a>(s: &'a Settings, p: &'static Palette) -> El<'a, Msg> {
    let find = row![
        kit::label_c("Find", p.spark),
        text_input("or say what to change", &s.find)
            .on_input(Msg::Find)
            .font(theme::LABEL)
            .size(11.5)
            .padding(0)
            .style(move |_, _| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: p.muted,
                placeholder: p.dim,
                value: p.text,
                selection: Color { a: 0.35, ..p.signal },
            }),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .padding(Padding::from([14, 14]));
    let q = s.find.to_lowercase();
    let mut list = column![find, kit::rule(p.line)];
    for (i, name) in PAGES.iter().enumerate() {
        if !q.is_empty() && !name.to_lowercase().contains(&q) {
            continue;
        }
        let on = i == s.page;
        let item = button(
            row![
                text(format!("{:02}", i + 1)).font(theme::LABEL).size(11.5).color(p.dim).width(30),
                text(name.to_uppercase()).font(theme::LABEL).size(11.5).color(if on { p.text } else { p.muted }),
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding { top: 8.0, bottom: 8.0, left: 12.0, right: 14.0 })
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if on || matches!(status, button::Status::Hovered) {
                p.raised
            } else {
                Color::TRANSPARENT
            })),
            border: Border { color: if on { p.signal } else { Color::TRANSPARENT }, width: 0.0, radius: 0.0.into() },
            ..Default::default()
        })
        .on_press(Msg::Page(i));
        // The chosen page is marked by a signal bar on its left edge.
        let marker =
            container(Space::new().width(2).height(Length::Fill)).height(34).style(move |_| container::Style {
                background: Some(Background::Color(if on { p.signal } else { Color::TRANSPARENT })),
                ..Default::default()
            });
        list = list.push(column![row![marker, item].height(34), kit::rule(p.line)]);
    }
    container(scrollable(list)).width(280).height(Length::Fill).into()
}

fn page<'a>(s: &'a Settings, p: &'static Palette) -> El<'a, Msg> {
    let head = row![
        text(format!("{:02}", s.page + 1)).font(theme::LABEL).size(12).color(p.dim),
        text(PAGES[s.page]).font(UI_BOLD).size(32).color(p.text),
    ]
    .spacing(16)
    .align_y(Alignment::End)
    .padding(Padding::from([22, 32]));
    let content: El<'a, Msg> = match s.page {
        0 => wifi::view(&s.wifi, p).map(Msg::Wifi),
        1 => bluetooth::view(&s.bluetooth, p).map(Msg::Bluetooth),
        2 => display::view(&s.display, p).map(Msg::Display),
        3 => sound::view(&s.sound, p).map(Msg::Sound),
        4 => appearance(s, p),
        5 => windows::view(&s.windows, p).map(Msg::Windows),
        6 => widgets::view(&s.widgets, p).map(Msg::Widgets),
        7 => ai::view(&s.ai, p).map(Msg::Ai),
        8 => voice::view(&s.voice, p).map(Msg::Voice),
        9 => privacy::view(&s.privacy, p).map(Msg::Privacy),
        10 => input::view(&s.input, p).map(Msg::Input),
        11 => battery::view(&s.battery, p).map(Msg::Battery),
        12 => updates::view(&s.updates, p).map(Msg::Updates),
        _ => about::view(&s.about, p).map(Msg::About),
    };
    column![head, kit::rule(p.line), scrollable(content)].width(Length::Fill).into()
}

fn appearance<'a>(s: &'a Settings, p: &'static Palette) -> El<'a, Msg> {
    let look = s.look;
    let theme_card = |name: &'static str, mode: Option<Mode>| {
        let chosen = if look.auto { mode.is_none() } else { mode == Some(look.mode) };
        let swatch: El<'a, Msg> = match mode {
            Some(m) => container(Space::new().width(134).height(80))
                .style(move |_| container::Style {
                    background: Some(Background::Color(m.palette().ground)),
                    border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
                    ..Default::default()
                })
                .into(),
            None => row![
                container(Space::new().width(67).height(80)).style(|_| container::Style {
                    background: Some(Background::Color(theme::LIGHT.ground)),
                    ..Default::default()
                }),
                container(Space::new().width(67).height(80)).style(|_| container::Style {
                    background: Some(Background::Color(theme::DARK.ground)),
                    ..Default::default()
                }),
            ]
            .into(),
        };
        let framed = container(swatch).padding(3).style(move |_| container::Style {
            border: Border {
                color: if chosen { p.signal } else { Color::TRANSPARENT },
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        });
        button(column![framed, kit::label_c(name, p.text)].spacing(8))
            .padding(0)
            .style(|_, _| button::Style::default())
            .on_press(Msg::Theme(mode))
    };
    let themes =
        row![theme_card("Graphite", Some(Mode::Dark)), theme_card("Bone", Some(Mode::Light)), theme_card("Auto", None)]
            .spacing(16);

    let mut swatches = row![].spacing(10).align_y(Alignment::Center);
    for (i, (_, rgb)) in SIGNALS.iter().enumerate() {
        let c = Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, *rgb as u8);
        let chosen = i == look.signal;
        swatches = swatches.push(
            button(
                container(Space::new().width(30).height(30))
                    .style(move |_| container::Style { background: Some(Background::Color(c)), ..Default::default() }),
            )
            .padding(3)
            .style(move |_, _| button::Style {
                border: Border {
                    color: if chosen { p.text } else { Color::TRANSPARENT },
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .on_press(Msg::Signal(i)),
        );
    }
    swatches = swatches.push(Space::new().width(14)).push(kit::label(SIGNALS[look.signal].0, p));

    let motion = row![
        kit::segmented(&MOTION, look.motion, Msg::Motion, p),
        Space::new().width(16),
        kit::label(["300 ms · soft spring", "160 ms · no overshoot", "instant"][look.motion], p),
    ]
    .align_y(Alignment::Center);

    let grid = row![kit::toggle(look.grid, Msg::Grid, p), kit::mono("ON · 40 PX · WIDGETS SNAP TO IT", 12.0, p.text)]
        .spacing(14)
        .align_y(Alignment::Center);
    let corners = row![
        container(Space::new().width(30).height(30)).style(move |_| container::Style {
            border: Border { color: p.text, width: 2.0, radius: 0.0.into() },
            ..Default::default()
        }),
        kit::mono("SHARP · 0 PX", 12.0, p.text),
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    let lock = row![kit::mono("THE MARK, LARGE · READOUT ON", 12.0, p.text), kit::label("Edit ›", p)].spacing(14);

    column![
        kit::spec_row("Theme", themes, p),
        kit::spec_row("Signal colour", swatches, p),
        kit::spec_row("Motion", motion, p),
        kit::spec_row("Grid", grid, p),
        kit::spec_row("Corners", corners, p),
        kit::spec_row("Lock screen", lock, p),
        container(kit::key("Done", Key::Ghost, Some(Msg::Close), p)).padding(32),
    ]
    .into()
}
