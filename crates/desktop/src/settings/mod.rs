//! Settings: numbered pages down the left, the chosen page on the right.

mod about;
mod ai;
mod battery;
mod bluetooth;
mod display;
mod find;
mod input;
mod persist;
#[cfg(test)]
mod persist_tests;
mod privacy;
mod sound;
pub(crate) mod ui;
mod updates;
mod voice;
mod widgets;
pub(crate) mod wifi;
pub(crate) mod windows;

use crate::kit::{self, El, Key};
use crate::theme::Caps;
use crate::theme::{self, Mode, Palette, ui_bold};
use iced::widget::{Space, button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Task};
use trip::diag;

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
const WEIGHTS: [&str; 3] = ["Regular", "Medium", "Bold"];
const FAMILIES: [&str; 3] = ["Mixed", "Sans", "Mono"];
const CASES: [&str; 2] = ["UPPERCASE", "Normal"];
const DESKS: [&str; 2] = ["Dots", "Topography"];

#[derive(Clone, Debug)]
pub enum Msg {
    Look(Mode),
    Page(usize),
    Find(String),
    FindGo,
    Ask(find::Msg),
    Goto(String),
    Theme(Option<Mode>),
    Signal(usize),
    Motion(usize),
    Weight(usize),
    Family(usize),
    Case(usize),
    Desk(usize),
    Grid,
    Win(kit::Win),
    Ev(kit::WinEvent),
    Tick,
    /// A frame while the page slides in.
    Frame(std::time::Instant),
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
    #[serde(default)]
    weight: theme::Weight,
    #[serde(default)]
    case: theme::Case,
    #[serde(default)]
    family: theme::Family,
    #[serde(default)]
    desk: theme::Desk,
}

fn yes() -> bool {
    true
}

impl Appearance {
    fn path() -> std::path::PathBuf {
        trip::paths::config_dir().join("appearance.json")
    }
    fn load() -> Self {
        let mut a: Self = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Appearance { grid: true, ..Default::default() });
        a.motion = a.motion.min(2);
        crate::spring::set_motion(a.motion);
        theme::set_type(a.weight, a.case, a.family);
        a
    }
    fn save(&self) {
        let _ = std::fs::create_dir_all(trip::paths::config_dir());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let tmp = Self::path().with_extension("tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(tmp, Self::path());
            }
        }
    }
}

pub struct Settings {
    focused: bool,
    page: usize,
    /// 0 to 1 as a new page slides up into place.
    page_in: crate::spring::Spring,
    find: String,
    run: Option<find::Run>,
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
            focused: true,
            page,
            page_in: crate::spring::Spring::with(1.0, 0.38, 0.9),
            find: String::new(),
            run: None,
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

/// At session start: the generated Hyprland file exists and matches what was saved.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn ensure_conf() {
    persist::ensure();
}

/// Whether the dock is switched on (Desktop and windows).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn dock_enabled() -> bool {
    windows::Cfg::load().dock
}

/// Restores saved hardware state (brightness, audio, Bluetooth) at session start.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn restore_runtime() {
    persist::restore_runtime();
}

/// Persists Quick Settings hardware adjustments so they survive reboots.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn save_brightness(pct: u8) {
    persist::save_brightness(pct);
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn save_volume(vol: Option<u8>, muted: Option<bool>) {
    persist::save_volume(vol, muted, None);
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn save_bluetooth(on: bool) {
    persist::save_bluetooth(on);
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
    let tick = if s.ai.busy() || s.voice.busy() || s.updates.running() {
        iced::time::every(std::time::Duration::from_millis(500)).map(|_| Msg::Tick)
    } else {
        iced::Subscription::none()
    };
    let sock = iced::Subscription::run(|| {
        iced::futures::StreamExt::map(crate::shell::overview::requests("tripppin-settings"), Msg::Goto)
    });
    // Frames only while a page slides in; at rest nothing ticks.
    let frames = if s.page_in.moving() { iced::window::frames().map(Msg::Frame) } else { iced::Subscription::none() };
    iced::Subscription::batch([tick, frames, sock, kit::win_events().map(Msg::Ev), theme::watch().map(Msg::Look)])
}

pub fn run(page: Option<&str>) -> anyhow::Result<()> {
    // One Settings window: a running one is sent the page and brought forward.
    if crate::shell::overview::signal("tripppin-settings", page.unwrap_or("")) {
        return Ok(());
    }
    let start =
        page.and_then(|p| PAGES.iter().position(|n| n.to_lowercase().starts_with(&p.to_lowercase()))).unwrap_or(0);
    iced::application(
        move || (Settings::new(start), Task::batch([crate::shot::take(Msg::Shot), open(start)])),
        update,
        view,
    )
    .subscription(subscription)
    .title("Settings")
    .theme(|s: &Settings| theme::iced_theme_for(s.look.mode, s.look.signal))
    .font(theme::INTER_REGULAR)
    .font(theme::INTER_MEDIUM)
    .font(theme::INTER_SEMIBOLD)
    .font(theme::INTER_BOLD)
    .font(theme::MONO_REGULAR)
    .font(theme::MONO_MEDIUM)
    .font(theme::MONO_BOLD)
    .font(theme::MONO_EXTRABOLD)
    .default_font(theme::ui())
    .window_size(crate::shot::size((1160.0, 760.0)))
    .run()?;
    Ok(())
}

fn update(s: &mut Settings, m: Msg) -> Task<Msg> {
    let was = s.page;
    let t = update_page(s, m);
    if s.page != was {
        s.page_in.set(0.0);
        s.page_in.to(1.0);
    }
    t
}

fn update_page(s: &mut Settings, m: Msg) -> Task<Msg> {
    let _span = diag::Span::start("settings", "update", format!("{m:?}").chars().take(64).collect::<String>(), 15);
    match m {
        Msg::Frame(now) => s.page_in.tick(now),
        Msg::Page(i) => {
            diag::log("settings", "NAV", "page", PAGES.get(i).copied().unwrap_or("?"));
            s.page = i;
            return open(i);
        }
        Msg::Tick => {}
        Msg::Look(m) => {
            s.look = Appearance::load();
            s.look.mode = m;
        }
        Msg::Find(t) => s.find = t,
        Msg::FindGo => {
            let q = s.find.trim().to_string();
            if q.is_empty() {
                return Task::none();
            }
            if let Some(i) = find::first_match(&q) {
                s.find.clear();
                s.page = i;
                s.run = None;
                return open(i);
            }
            if s.run.as_ref().is_some_and(find::Run::busy) {
                return Task::none();
            }
            s.find.clear();
            let (run, t) = find::start(q);
            s.run = Some(run);
            return t.map(Msg::Ask);
        }
        Msg::Goto(page) => {
            kit::focus_self();
            if let Some(i) = PAGES.iter().position(|n| n.to_lowercase().starts_with(&page.to_lowercase())) {
                s.page = i;
                s.run = None;
                return open(i);
            }
        }
        Msg::Ask(find::Msg::Goto(i)) => {
            s.run = None;
            s.page = i;
            return open(i);
        }
        Msg::Ask(m) => {
            let closing = matches!(m, find::Msg::Close);
            if find::update(&mut s.run, m) || closing {
                // The agent may have changed the look or hardware: read it all again.
                s.look = Appearance::load();
                persist::write();
                crate::shell::signal_look();
                return open(s.page);
            }
        }
        Msg::Theme(mode) => {
            diag::log("settings", "THEME", "select", &format!("{mode:?}"));
            s.look.auto = mode.is_none();
            if let Some(mode) = mode {
                s.look.mode = mode;
            }
            s.look.save();
            persist::write();
            crate::shell::signal_look();
        }
        Msg::Signal(i) => {
            s.look.signal = i.min(theme::SIGNALS.len() - 1);
            s.look.save();
            persist::write();
            let rgb = theme::SIGNALS[s.look.signal].1;
            crate::shell::signal_look();
            return ui::work(move || {
                ui::hypr("general:col.active_border", &format!("rgb({rgb:06x})")).err().unwrap_or_default()
            })
            .map(|_| Msg::Tick);
        }
        Msg::Weight(i) => {
            s.look.weight = [theme::Weight::Regular, theme::Weight::Medium, theme::Weight::Bold][i.min(2)];
            s.look.save();
            theme::set_type(s.look.weight, s.look.case, s.look.family);
        }
        Msg::Case(i) => {
            s.look.case = if i == 0 { theme::Case::Upper } else { theme::Case::Normal };
            s.look.save();
            theme::set_type(s.look.weight, s.look.case, s.look.family);
        }
        Msg::Family(i) => {
            s.look.family = [theme::Family::Mixed, theme::Family::Sans, theme::Family::Mono][i.min(2)];
            s.look.save();
            theme::set_type(s.look.weight, s.look.case, s.look.family);
        }
        Msg::Motion(i) => {
            s.look.motion = i;
            s.look.save();
            persist::write();
            crate::spring::set_motion(i);
            crate::shell::signal_look();
            return ui::work(move || {
                let _ = ui::reload();
            })
            .map(|()| Msg::Tick);
        }
        Msg::Desk(i) => {
            s.look.desk = if i == 0 { theme::Desk::Dots } else { theme::Desk::Topography };
            s.look.save();
            crate::shell::signal_look();
        }
        Msg::Grid => {
            s.look.grid = !s.look.grid;
            s.look.save();
            crate::shell::signal_look();
        }
        Msg::Win(w) => return kit::win_task(w),
        Msg::Ev(kit::WinEvent::Focus(f)) => s.focused = f,
        Msg::Ev(kit::WinEvent::Escape) => return kit::win_task(kit::Win::Escape),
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

/// Below this width the page list collapses to an icon rail.
const RAIL_AT: f32 = 760.0;
const RAIL: f32 = 52.0;

fn view(s: &Settings) -> El<'_, Msg> {
    let p = s.look.mode.palette_for(s.look.signal);
    iced::widget::responsive(move |size| {
        if kit::is_tiny(size) { kit::tiny(kit::Icon::Settings, "Settings", Msg::Win, p) } else { full_view(s) }
    })
    .into()
}

fn full_view(s: &Settings) -> El<'_, Msg> {
    let p = s.look.mode.palette_for(s.look.signal);
    let body = iced::widget::responsive(move |size| {
        let rail = size.width <= RAIL_AT;
        let content = size.width - if rail { RAIL } else { 280.0 };
        kit::set_layout(content < 560.0, content < 640.0);
        row![nav(s, p, rail), kit::vrule(p.line), page(s, p, content < 560.0)].height(Length::Fill).into()
    });
    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.panel)), ..Default::default() })
        .into()
}

const PAGE_ICONS: [kit::Icon; 14] = [
    kit::Icon::Wifi,
    kit::Icon::Bluetooth,
    kit::Icon::Display,
    kit::Icon::Sound,
    kit::Icon::Palette,
    kit::Icon::Windows,
    kit::Icon::Widgets,
    kit::Icon::Spark,
    kit::Icon::Mic,
    kit::Icon::Lock,
    kit::Icon::Keyboard,
    kit::Icon::Battery,
    kit::Icon::Update,
    kit::Icon::Info,
];

fn nav<'a>(s: &'a Settings, p: &'static Palette, rail: bool) -> El<'a, Msg> {
    if rail {
        return nav_rail(s, p);
    }
    let find = row![
        kit::label_c("Find", p.spark),
        text_input("or say what to change", &s.find)
            .on_input(Msg::Find)
            .on_submit(Msg::FindGo)
            .font(theme::label_font())
            .size(crate::theme::T_LABEL)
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
    .padding(Padding::from([16, 16]));
    let q = s.find.clone();
    let mut list = column![find, kit::rule(p.line)];
    for (i, name) in PAGES.iter().enumerate() {
        if !find::matches(i, &q) {
            continue;
        }
        let on = i == s.page;
        let item = button(
            row![
                text(crate::theme::shown(format!("{:02}", i + 1)))
                    .font(theme::label_font())
                    .size(crate::theme::T_LABEL)
                    .color(p.dim)
                    .width(30),
                container(kit::icon(PAGE_ICONS[i], 14.0, if on { p.text } else { p.muted }))
                    .padding(Padding { right: 10.0, ..Padding::ZERO }),
                text(name.caps()).font(theme::label_font()).size(crate::theme::T_LABEL).color(if on {
                    p.text
                } else {
                    p.muted
                }),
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
            container(Space::new().width(2).height(Length::Fill)).height(40).style(move |_| container::Style {
                background: Some(Background::Color(if on { p.signal } else { Color::TRANSPARENT })),
                ..Default::default()
            });
        list = list.push(column![row![marker, item].height(40), kit::rule(p.line)]);
    }
    container(crate::elastic::elastic(scrollable(list))).width(280).height(Length::Fill).into()
}

/// The page list as a column of icons, each with a tooltip.
fn nav_rail<'a>(s: &'a Settings, p: &'static Palette) -> El<'a, Msg> {
    let mut list = column![];
    for (i, name) in PAGES.iter().enumerate() {
        let on = i == s.page;
        let b =
            button(container(kit::icon(PAGE_ICONS[i], 18.0, if on { p.text } else { p.muted })).center(Length::Fill))
                .width(Length::Fill)
                .height(44)
                .padding(0)
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(if on || matches!(status, button::Status::Hovered) {
                        p.raised
                    } else {
                        Color::TRANSPARENT
                    })),
                    ..Default::default()
                })
                .on_press(Msg::Page(i));
        let marker = container(Space::new().width(2).height(44)).style(move |_| container::Style {
            background: Some(Background::Color(if on { p.signal } else { Color::TRANSPARENT })),
            ..Default::default()
        });
        list = list.push(column![row![marker, kit::tip(b, *name, p)], kit::rule(p.line)]);
    }
    container(scrollable(list)).width(RAIL).height(Length::Fill).into()
}

fn page<'a>(s: &'a Settings, p: &'static Palette, narrow: bool) -> El<'a, Msg> {
    let head = row![
        text(crate::theme::shown(format!("{:02}", s.page + 1))).font(theme::label_font()).size(12).color(p.dim),
        text(PAGES[s.page]).font(ui_bold()).size(if narrow { 22 } else { 32 }).color(p.text),
    ]
    .spacing(16)
    .align_y(Alignment::End)
    .padding(if narrow { Padding::from([16, 16]) } else { Padding::from([24, 32]) });
    if let Some(r) = &s.run {
        return column![head, kit::rule(p.line), find::view(r, p).map(Msg::Ask)].width(Length::Fill).into();
    }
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
    // A new page rises into place.
    let rise = 16.0 * (1.0 - s.page_in.value);
    let content = container(content).padding(Padding { top: rise.max(0.0), ..Padding::ZERO });
    column![
        head,
        kit::rule(p.line),
        crate::elastic::elastic(scrollable(content).width(Length::Fill).height(Length::Fill))
    ]
    .width(Length::Fill)
    .into()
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
            .spacing(16)
            .wrap();

    let mut swatches = row![].spacing(10).align_y(Alignment::Center);
    for (i, (_, rgb)) in theme::SIGNALS.iter().enumerate() {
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
    let swatches =
        column![swatches, kit::label(theme::SIGNALS[look.signal.min(theme::SIGNALS.len() - 1)].0, p)].spacing(8);

    let motion = row![
        kit::segmented(&MOTION, look.motion, Msg::Motion, p),
        Space::new().width(16),
        kit::label(["300 ms · soft spring", "160 ms · no overshoot", "instant"][look.motion], p),
    ]
    .align_y(Alignment::Center)
    .wrap();

    let weight = kit::segmented(&WEIGHTS, look.weight as usize, Msg::Weight, p);
    let family = kit::segmented(&FAMILIES, look.family as usize, Msg::Family, p);
    let case = kit::segmented(&CASES, look.case as usize, Msg::Case, p);
    let desk = row![
        kit::segmented(&DESKS, look.desk as usize, Msg::Desk, p),
        Space::new().width(16),
        kit::label(
            match look.desk {
                theme::Desk::Dots => "dots on the 40 px grid · still",
                theme::Desk::Topography => "moving contour lines · pauses when covered or locked",
            },
            p,
        ),
    ]
    .align_y(Alignment::Center)
    .wrap();

    let grid = row![
        kit::toggle(look.grid, Msg::Grid, p),
        kit::mono(if look.grid { "ON · 40 PX · WIDGETS SNAP TO IT" } else { "OFF" }, crate::theme::T_LABEL, p.text)
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    let corners = kit::mono("SHARP · 0 PX", crate::theme::T_LABEL, p.text);
    let lock = kit::mono("THE MARK, LARGE · READOUT ON", crate::theme::T_LABEL, p.text);

    column![
        kit::spec_row("Theme", themes, p),
        kit::spec_row("Signal colour", swatches, p),
        kit::spec_row("Motion", motion, p),
        kit::spec_row("Font weight", weight, p),
        kit::spec_row("Font", family, p),
        kit::spec_row("Letter case", case, p),
        kit::spec_row("Grid", grid, p),
        kit::spec_row("Desk background", desk, p),
        kit::spec_row("Corners", corners, p),
        kit::spec_row("Lock screen", lock, p),
        container(kit::key("Done", Key::Ghost, Some(Msg::Win(kit::Win::Close)), p)).padding(32),
    ]
    .into()
}
