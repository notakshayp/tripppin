//! Settings: icon navigation on the left, the chosen page on the right.

mod about;
mod ai;
mod battery;
mod bluetooth;
mod defaults;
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

use crate::kit::{self, El};
use crate::theme::{self, Mode, Palette, ui_bold};
use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Task};
use trip::diag;

pub const PAGES: [&str; 15] = [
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
    "Default apps",
];

const MOTION: [&str; 3] = ["Fluid", "Quick", "Off"];
const WEIGHTS: [&str; 3] = ["Regular", "Medium", "Bold"];
const FAMILIES: [&str; 3] = ["Mixed", "Sans", "Mono"];
const DESKS: [&str; 3] = ["Plain", "Dots", "Topography"];

#[derive(Clone, Debug)]
pub enum Msg {
    Look(Mode),
    StepField(bool),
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
    Defaults(defaults::Msg),
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize, Default)]
struct Appearance {
    mode: Mode,
    /// `None`: follow the time of day.
    #[serde(default)]
    auto: bool,
    #[serde(default = "default_signal")]
    signal: usize,
    #[serde(default)]
    motion: usize,
    #[serde(default = "yes")]
    grid: bool,
    #[serde(default)]
    weight: theme::Weight,
    #[serde(default)]
    family: theme::Family,
    #[serde(default)]
    desk: theme::Desk,
}

fn default_signal() -> usize {
    theme::DEFAULT_SIGNAL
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
            .unwrap_or(Appearance { grid: true, signal: theme::DEFAULT_SIGNAL, ..Default::default() });
        a.motion = a.motion.min(2);
        crate::spring::set_motion(a.motion);
        theme::set_type(a.weight, a.family);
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
    defaults: defaults::State,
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
            defaults: Default::default(),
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
        14 => defaults::open().map(Msg::Defaults),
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
    iced::Subscription::batch([
        tick,
        frames,
        sock,
        kit::win_events().map(Msg::Ev),
        kit::form_tabs().map(Msg::StepField),
        theme::watch().map(Msg::Look),
    ])
}

pub fn run(page: Option<&str>) -> anyhow::Result<()> {
    // One Settings window: a running one is sent the page and brought forward.
    if crate::shell::overview::signal("tripppin-settings", page.unwrap_or("")) {
        return Ok(());
    }
    let (start, models) = resolve_page(page.unwrap_or(""));
    iced::application(
        move || {
            let mut settings = Settings::new(start);
            let load = if models { ai::select_models(&mut settings.ai).map(Msg::Ai) } else { open(start) };
            (settings, Task::batch([crate::shot::take(Msg::Shot), load]))
        },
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

/// Resolve command shortcuts consistently for new and already open windows.
fn resolve_page(page: &str) -> (usize, bool) {
    let page = page.trim().to_lowercase();
    if page == "models" {
        return (7, true);
    }
    let index = if page.is_empty() {
        0
    } else {
        PAGES.iter().position(|name| name.to_lowercase().starts_with(&page)).unwrap_or(0)
    };
    (index, false)
}

fn update(s: &mut Settings, m: Msg) -> Task<Msg> {
    let was = s.page;
    let shortcut = matches!(&m,Msg::Goto(page) if !page.is_empty());
    let t = update_page(s, m);
    if s.page != was {
        s.page_in.set(0.0);
        s.page_in.to(1.0);
    }
    if shortcut || s.page != was {
        s.ai.conceal_keys();
        return Task::batch([
            t,
            iced::widget::operation::scroll_to(
                "settings-content",
                iced::widget::scrollable::AbsoluteOffset { x: None, y: Some(0.) },
            ),
        ]);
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
        Msg::StepField(backward) => return kit::step_field(backward),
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
            let query = page.trim().to_lowercase();
            if query == "models"
                || (!query.is_empty() && PAGES.iter().any(|name| name.to_lowercase().starts_with(&query)))
            {
                let (i, models) = resolve_page(&page);
                s.page = i;
                s.find.clear();
                s.run = None;
                return if models { ai::select_models(&mut s.ai).map(Msg::Ai) } else { open(i) };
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
            theme::set_type(s.look.weight, s.look.family);
        }
        Msg::Family(i) => {
            s.look.family = [theme::Family::Mixed, theme::Family::Sans, theme::Family::Mono][i.min(2)];
            s.look.save();
            theme::set_type(s.look.weight, s.look.family);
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
            s.look.desk = [theme::Desk::Plain, theme::Desk::Dots, theme::Desk::Topography][i.min(2)];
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
        Msg::Defaults(m) => return defaults::update(&mut s.defaults, m).map(Msg::Defaults),
    }
    Task::none()
}

/// Below this width the page list collapses to an icon rail.
const RAIL_AT: f32 = 700.0;
const NAV_WIDTH: f32 = 264.0;
const MAX_WIDTH: f32 = 1080.0;
const RAIL: f32 = 52.0;

fn view(s: &Settings) -> El<'_, Msg> {
    let p = s.look.mode.palette_for(s.look.signal);
    kit::frame("Settings", kit::Icon::Settings, app_content(s), Msg::Win, p)
}

fn app_content(s: &Settings) -> El<'_, Msg> {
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
        let outer = if rail { 8.0 } else { size.width * 0.08 };
        let width = (size.width - 2.0 * outer).min(MAX_WIDTH);
        let side = if rail { 14.0 } else { (size.width * 0.06).min(80.0) };
        let nav_width = if rail { RAIL } else { NAV_WIDTH };
        let content_width = width - nav_width - 1.0 - side;
        let stack_at = if s.page == 4 { 480.0 } else { 550.0 };
        kit::set_layout(content_width < 480.0, content_width < stack_at);
        container(
            container(
                row![
                    nav(s, p, rail),
                    container(iced::widget::Space::new()).width(1).height(Length::Fill).style(move |_| {
                        container::Style { background: Some(Background::Color(p.line)), ..Default::default() }
                    }),
                    page(s, p, side),
                ]
                .height(Length::Fill),
            )
            .width(Length::Fill)
            .max_width(width)
            .height(Length::Fill)
            .padding(Padding::from([if rail { 12.0 } else { 30.0 }, 0.0])),
        )
        .center_x(Length::Fill)
        .into()
    });
    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
        .into()
}

const PAGE_ICONS: [kit::Icon; 15] = [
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
    kit::Icon::Apps,
];

fn nav_mark<'a>(i: usize, size: f32, on: bool, p: &'static Palette) -> El<'a, Msg> {
    if matches!(PAGE_ICONS[i], kit::Icon::Spark) {
        iced::widget::svg(kit::logo(p)).width(size).height(size).into()
    } else {
        kit::icon(PAGE_ICONS[i], size, if on { p.selected_ink() } else { p.muted })
    }
}

fn nav<'a>(s: &'a Settings, p: &'static Palette, rail: bool) -> El<'a, Msg> {
    if rail {
        return nav_rail(s, p);
    }
    let find = row![
        kit::icon(kit::Icon::Search, 16.0, p.muted),
        text_input("Find a setting or ask…", &s.find)
            .on_input(Msg::Find)
            .on_submit(Msg::FindGo)
            .font(theme::ui())
            .size(crate::theme::T_LABEL)
            .padding(0)
            .style(move |_, _| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: iced::Border::default(),
                icon: p.muted,
                placeholder: p.dim,
                value: p.text,
                selection: Color { a: 0.35, ..p.signal },
            }),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let find = container(find).width(Length::Fill).padding(Padding::from([10, 10]));
    let q = s.find.clone();
    let mut list = column![].spacing(3);
    for (i, name) in PAGES.iter().enumerate() {
        if !find::matches(i, &q) {
            continue;
        }
        let on = i == s.page;
        let item = button(
            row![
                nav_mark(i, 17., on, p),
                text(*name).font(if on { ui_bold() } else { theme::ui() }).size(14).color(if on {
                    p.selected_ink()
                } else {
                    p.text
                }),
            ]
            .spacing(13)
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(37)
        .padding(Padding::from([0, 10]))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if on {
                p.selected()
            } else if matches!(status, button::Status::Hovered) {
                p.raised
            } else {
                Color::TRANSPARENT
            })),
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 9.0.into() },
            ..Default::default()
        })
        .on_press(Msg::Page(i));
        list = list.push(item);
    }
    let side = column![
        container(text("Settings").font(ui_bold()).size(23).color(p.text)).padding(Padding::from([0, 10])),
        crate::elastic::elastic(crate::kit::scroll(list).height(Length::Fill)),
        find
    ]
    .spacing(16)
    .width(Length::Fill);
    container(side)
        .width(NAV_WIDTH)
        .height(Length::Fill)
        .padding(Padding { top: 2.0, bottom: 0.0, left: 0.0, right: 24.0 })
        .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
        .into()
}

/// The page list as a column of icons, each with a tooltip.
fn nav_rail<'a>(s: &'a Settings, p: &'static Palette) -> El<'a, Msg> {
    let mut list = column![];
    for (i, name) in PAGES.iter().enumerate() {
        let on = i == s.page;
        let b = button(container(nav_mark(i, 18., on, p)).center(Length::Fill))
            .width(RAIL)
            .height(44)
            .padding(0)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if on {
                    p.selected()
                } else if matches!(status, button::Status::Hovered) {
                    p.raised
                } else {
                    Color::TRANSPARENT
                })),
                border: iced::border::rounded(10),
                ..Default::default()
            })
            .on_press(Msg::Page(i));
        list = list.push(kit::tip(b, *name, p));
    }
    container(crate::kit::scroll(list)).width(RAIL).height(Length::Fill).into()
}

fn page<'a>(s: &'a Settings, p: &'static Palette, side: f32) -> El<'a, Msg> {
    let head = container(
        text(PAGES[s.page])
            .font(ui_bold())
            .size(if kit::stacked() { 30 } else { 40 })
            .wrapping(text::Wrapping::WordOrGlyph)
            .color(p.text),
    )
    .width(Length::Fill)
    .padding(Padding { top: 0.0, bottom: 25.0, left: side, right: 0.0 });
    if let Some(r) = &s.run {
        return column![head, find::view(r, p).map(Msg::Ask)].spacing(8).width(Length::Fill).into();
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
        14 => defaults::view(&s.defaults, p).map(Msg::Defaults),
        _ => about::view(&s.about, p).map(Msg::About),
    };
    // A new page rises into place.
    let rise = 16.0 * (1.0 - s.page_in.value);
    let content = container(content).width(Length::Fill).padding(Padding {
        top: rise.max(0.0),
        bottom: 28.0,
        left: side,
        right: 0.0,
    });
    let head = if s.page == 6 {
        column![head, widgets::toolbar(p, side).map(Msg::Widgets)].width(Length::Fill)
    } else {
        column![head].width(Length::Fill)
    };
    column![
        head,
        crate::elastic::elastic(
            crate::kit::scroll(content).id("settings-content").width(Length::Fill).height(Length::Fill)
        )
    ]
    .width(Length::Fill)
    .into()
}

fn appearance<'a>(s: &'a Settings, p: &'static Palette) -> El<'a, Msg> {
    let look = s.look;
    let mode_index = if look.auto {
        2
    } else if look.mode == Mode::Light {
        0
    } else {
        1
    };
    let mut swatches = row![].spacing(5).align_y(Alignment::Center);
    for i in 0..theme::SIGNALS.len() {
        let c = look.mode.palette_for(i).signal;
        let chosen = i == look.signal;
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let luminance = 0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b);
        let mark = if luminance > 0.179 { Color::BLACK } else { Color::WHITE };
        let face: El<'a, Msg> =
            if chosen { kit::icon(kit::Icon::Check, 16., mark) } else { iced::widget::Space::new().into() };
        let dot = container(face).center(24).style(move |_| container::Style {
            background: Some(Background::Color(c)),
            border: iced::border::rounded(12),
            ..Default::default()
        });
        let swatch = button(dot)
            .width(36)
            .height(36)
            .padding(6)
            .style(move |_, status| button::Style {
                background: matches!(status, button::Status::Hovered).then_some(Background::Color(p.raised)),
                border: Border {
                    color: if chosen { p.text } else { Color::TRANSPARENT },
                    width: 1.0,
                    radius: 18.0.into(),
                },
                ..Default::default()
            })
            .on_press(Msg::Signal(i));
        swatches = swatches.push(kit::tip(swatch, theme::SIGNALS[i].0, p));
    }
    let rows = [
        (
            "Theme",
            ui::segments(
                &["Light", "Dark", "Automatic"],
                mode_index,
                |i| Msg::Theme([Some(Mode::Light), Some(Mode::Dark), None][i]),
                p,
            ),
        ),
        ("Accent", swatches.wrap().into()),
        ("Motion", ui::segments(&MOTION, look.motion, Msg::Motion, p)),
        ("Font weight", ui::segments(&WEIGHTS, look.weight as usize, Msg::Weight, p)),
        ("Font", ui::segments(&FAMILIES, look.family as usize, Msg::Family, p)),
        ("Show grid while arranging", kit::toggle(look.grid, Msg::Grid, p)),
        ("Desktop background", ui::segments(&DESKS, look.desk as usize, Msg::Desk, p)),
    ];
    let mut preferences = column![].width(Length::Fill);
    for (label, control) in rows {
        let label = text(label).font(ui_bold()).size(theme::T_BODY).color(p.text).width(Length::Fill);
        let line: El<'a, Msg> = if kit::stacked() {
            column![label, control].spacing(10).into()
        } else {
            row![label, control].spacing(12).align_y(Alignment::Center).into()
        };
        preferences = preferences
            .push(container(line).width(Length::Fill).padding(Padding::from([17, 2])))
            .push(kit::rule(p.line));
    }
    preferences.into()
}

#[cfg(test)]
mod route_tests {
    use super::resolve_page;

    #[test]
    fn models_and_ai_open_the_ai_page() {
        assert_eq!(resolve_page("models"), (7, true));
        assert_eq!(resolve_page(" AI "), (7, false));
        assert_eq!(resolve_page("AI and models"), (7, false));
    }
}
