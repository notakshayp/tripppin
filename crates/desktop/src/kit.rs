//! The building blocks every screen is made of, drawn the Industrial way: square corners,
//! hairline borders, small monospace labels, square status lights, keys instead of pills.

use crate::theme::{self, LABEL, LABEL_BOLD, Palette, UI, UI_BOLD};
use iced::widget::{Space, button, column, container, mouse_area, row, svg, text, tooltip};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Subscription, Task, Vector, keyboard,
    window,
};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub type El<'a, M> = Element<'a, M>;

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgb(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t)
}

fn border(color: Color) -> Border {
    Border { color, width: 1.0, radius: 0.0.into() }
}

/// A small uppercase monospace label: "W.01 — CHROME", "SIGNAL COLOUR".
pub fn label<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(s.to_string().to_uppercase()).font(LABEL).size(crate::theme::T_LABEL).color(p.muted).into()
}

pub fn label_c<'a, M: 'a>(s: impl ToString, c: Color) -> El<'a, M> {
    text(s.to_string().to_uppercase()).font(LABEL).size(crate::theme::T_LABEL).color(c).into()
}

/// Body text, and a heading.
pub fn body<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(s.to_string()).font(UI).size(theme::T_BODY).line_height(theme::LINE).color(p.text).into()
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
    key_with_icon(None, &s.to_string(), kind, on, p)
}

fn key_with_icon<'a, M: Clone + 'a>(
    i: Option<Icon>,
    s: &str,
    kind: Key,
    on: Option<M>,
    p: &'static Palette,
) -> El<'a, M> {
    let (bg, fg, line) = match kind {
        Key::Solid => (p.text, p.inset, p.text),
        Key::Signal => (p.signal, p.on_signal, p.signal),
        Key::Ghost => (Color::TRANSPARENT, p.text, p.line_strong),
    };
    let fg = if on.is_none() { p.dim } else { fg };
    let font = if kind == Key::Ghost { LABEL } else { LABEL_BOLD };
    let mut face = row![].spacing(8).align_y(Alignment::Center);
    if let Some(i) = i {
        face = face.push(icon(i, 15.0, fg));
    }
    if !s.is_empty() {
        face = face.push(text(s.to_uppercase()).font(font).size(crate::theme::T_LABEL).color(fg));
    }
    button(face)
        .padding(Padding::from(if s.is_empty() { [10, 11] } else { [10, 18] }))
        .style(move |_, status| {
            let (bg, fg, line) = match status {
                button::Status::Disabled => (
                    if kind == Key::Ghost { Color::TRANSPARENT } else { p.line },
                    p.dim,
                    p.line,
                ),
                button::Status::Hovered | button::Status::Pressed => {
                    let t = if status == button::Status::Pressed { 0.3 } else { 0.15 };
                    match kind {
                        Key::Solid => (mix(bg, p.inset, t), fg, p.text),
                        Key::Signal => (mix(bg, p.text, t), fg, mix(line, p.text, t)),
                        Key::Ghost => (if t > 0.2 { p.line } else { p.raised }, fg, p.text),
                    }
                }
                _ => (bg, fg, line),
            };
            button::Style { background: Some(Background::Color(bg)), text_color: fg, border: border(line), ..Default::default() }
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
    let mut r = row![].spacing(-1.0);
    for (i, o) in options.iter().enumerate() {
        r = r.push(key(o, if i == chosen { Key::Solid } else { Key::Ghost }, Some(on(i)), p));
    }
    r.into()
}

/// A square toggle: a block that slides.
pub fn toggle<'a, M: Clone + 'a>(on: bool, msg: M, p: &'static Palette) -> El<'a, M> {
    let knob = container(Space::new().width(18).height(18))
        .style(move |_| container::Style { background: Some(Background::Color(p.inset)), ..Default::default() });
    let track = container(knob)
        .width(48)
        .height(26)
        .padding(3)
        .align_x(if on { Alignment::End } else { Alignment::Start })
        .style(move |_| container::Style {
            background: Some(Background::Color(if on { p.signal } else { p.line_strong })),
            ..Default::default()
        });
    button(track)
        .padding(0)
        .style(move |_, status| {
            let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                border: border(if hot { p.text } else { Color::TRANSPARENT }),
                ..Default::default()
            }
        })
        .on_press(msg)
        .into()
}

/// A fader drawn as cells: `filled` of `count` lit.
pub fn cells<'a, M: 'a>(count: usize, filled: usize, lit: Color, p: &'static Palette) -> El<'a, M> {
    let mut r = row![].spacing(2);
    for i in 0..count {
        let c = if i < filled { lit } else { p.line };
        r = r.push(
            container(Space::new().width(Length::Fill).height(16))
                .width(Length::Fill)
                .style(move |_| container::Style { background: Some(Background::Color(c)), ..Default::default() }),
        );
    }
    r.width(Length::Fill).into()
}

// --- layout flags ---
//
// The responsive wrappers record how much room their content has, so deep helpers (keys, spec
// rows) can pick icon-only or stacked forms without every page threading a flag through.

static COMPACT: AtomicBool = AtomicBool::new(false);
static STACK: AtomicBool = AtomicBool::new(false);

/// Records the room the content below has (call inside a `responsive` closure).
pub fn set_layout(compact: bool, stack: bool) {
    COMPACT.store(compact, Ordering::Relaxed);
    STACK.store(stack, Ordering::Relaxed);
}

/// Keys drop their labels and show the icon only.
pub fn compact() -> bool {
    COMPACT.load(Ordering::Relaxed)
}

/// Label | control rows put the label above the control.
pub fn stacked() -> bool {
    STACK.load(Ordering::Relaxed)
}

/// Cuts `s` to at most `max` characters, ending in "..." (the mono face has no ellipsis).
pub fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let keep = max.saturating_sub(3);
        format!("{}...", s.chars().take(keep).collect::<String>().trim_end())
    }
}

// --- icons ---

/// The icon set: 24-unit grid, 2-unit square-capped strokes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Close,
    Maximise,
    Restore,
    Minimise,
    Search,
    Plus,
    Settings,
    Wifi,
    Bluetooth,
    Display,
    Sound,
    Palette,
    Windows,
    Widgets,
    Spark,
    Mic,
    Lock,
    Keyboard,
    Battery,
    Update,
    Info,
    Folder,
    File,
    Image,
    Music,
    Trash,
    Back,
    Forward,
    Home,
    Download,
    Apps,
    Terminal,
    Send,
    Stop,
    Check,
    Warning,
    Copy,
    Paste,
    Eye,
    History,
    Up,
}

const ICONS: [Icon; 41] = [
    Icon::Close,
    Icon::Maximise,
    Icon::Restore,
    Icon::Minimise,
    Icon::Search,
    Icon::Plus,
    Icon::Settings,
    Icon::Wifi,
    Icon::Bluetooth,
    Icon::Display,
    Icon::Sound,
    Icon::Palette,
    Icon::Windows,
    Icon::Widgets,
    Icon::Spark,
    Icon::Mic,
    Icon::Lock,
    Icon::Keyboard,
    Icon::Battery,
    Icon::Update,
    Icon::Info,
    Icon::Folder,
    Icon::File,
    Icon::Image,
    Icon::Music,
    Icon::Trash,
    Icon::Back,
    Icon::Forward,
    Icon::Home,
    Icon::Download,
    Icon::Apps,
    Icon::Terminal,
    Icon::Send,
    Icon::Stop,
    Icon::Check,
    Icon::Warning,
    Icon::Copy,
    Icon::Paste,
    Icon::Eye,
    Icon::History,
    Icon::Up,
];

impl Icon {
    /// The SVG path data (`d`), on a 24 x 24 grid.
    pub fn path(self) -> &'static str {
        match self {
            Icon::Close => "M5 5L19 19M19 5L5 19",
            Icon::Maximise => "M5 5H19V19H5Z",
            Icon::Restore => "M8 8H19V19H8ZM5 15V5H15",
            Icon::Minimise => "M5 18H19",
            Icon::Search => "M10 4a6 6 0 1 0 0 12a6 6 0 0 0 0-12M15 15L20 20",
            Icon::Plus => "M12 5V19M5 12H19",
            Icon::Settings => "M4 7H20M4 17H20M9 4V10M15 14V20",
            Icon::Wifi => "M3 9a14 14 0 0 1 18 0M6 12.5a9 9 0 0 1 12 0M9 16a4.5 4.5 0 0 1 6 0M12 19.5H12.01",
            Icon::Bluetooth => "M7 8L17 16L12 20V4L17 8L7 16",
            Icon::Display => "M3 5H21V16H3ZM8 20H16M12 16V20",
            Icon::Sound => "M4 9H8L13 5V19L8 15H4ZM17 9a4 4 0 0 1 0 6",
            Icon::Palette => {
                "M12 3a9 9 0 1 0 0 18c1.5 0 2-1 1.5-2.2-.5-1.3.3-2.3 1.7-2.3H18a3 3 0 0 0 3-3A9 9 0 0 0 12 3ZM7.5 11H7.51M10 7.5H10.01M14.5 7.5H14.51"
            }
            Icon::Windows => "M3 4H21V20H3ZM3 9H21",
            Icon::Widgets => "M4 4H10V10H4ZM14 4H20V10H14ZM4 14H10V20H4ZM14 14H20V20H14Z",
            Icon::Spark => "M12 3L14 10L21 12L14 14L12 21L10 14L3 12L10 10Z",
            Icon::Mic => "M9 3H15V13a3 3 0 0 1-6 0ZM5 11a7 7 0 0 0 14 0M12 18V21",
            Icon::Lock => "M5 11H19V21H5ZM8 11V7a4 4 0 0 1 8 0V11",
            Icon::Keyboard => "M2 6H22V18H2ZM6 10H6.01M10 10H10.01M14 10H14.01M18 10H18.01M7 14H17",
            Icon::Battery => "M3 7H19V17H3ZM21 10V14M6 10V14",
            Icon::Update => "M20 12a8 8 0 1 1-2.5-5.8M20 4V9H15",
            Icon::Info => "M12 3a9 9 0 1 0 0 18a9 9 0 0 0 0-18ZM12 11V17M12 7.5H12.01",
            Icon::Folder => "M3 6H10L12 8H21V19H3Z",
            Icon::File => "M6 3H14L19 8V21H6ZM14 3V8H19",
            Icon::Image => "M3 4H21V20H3ZM3 16L9 10L14 15L17 12L21 16M16 8H16.01",
            Icon::Music => "M9 18V5L19 3V16M9 18a3 3 0 1 1-6 0a3 3 0 0 1 6 0ZM19 16a3 3 0 1 1-6 0a3 3 0 0 1 6 0Z",
            Icon::Trash => "M4 7H20M9 7V4H15V7M6 7L7 21H17L18 7",
            Icon::Back => "M19 12H5M11 6L5 12L11 18",
            Icon::Forward => "M5 12H19M13 6L19 12L13 18",
            Icon::Home => "M3 11L12 3L21 11M5 10V21H19V10",
            Icon::Download => "M12 3V15M6 10L12 16L18 10M4 20H20",
            Icon::Apps => {
                "M4 4H8V8H4ZM10 4H14V8H10ZM16 4H20V8H16ZM4 10H8V14H4ZM10 10H14V14H10ZM16 10H20V14H16ZM4 16H8V20H4ZM10 16H14V20H10ZM16 16H20V20H16Z"
            }
            Icon::Terminal => "M3 4H21V20H3ZM7 9L11 12L7 15M13 16H17",
            Icon::Send => "M12 20V5M6 11L12 5L18 11",
            Icon::Stop => "M6 6H18V18H6Z",
            Icon::Check => "M4 12L10 18L20 6",
            Icon::Warning => "M12 3L22 20H2ZM12 10V14M12 17H12.01",
            Icon::Copy => "M9 9H20V21H9ZM5 16H4V3H15V5",
            Icon::Paste => "M8 4H16V8H8ZM6 6H4V21H20V6H18M8 13H16M8 17H13",
            Icon::History => "M12 3a9 9 0 1 0 0 18a9 9 0 0 0 0-18ZM12 7V12L15.5 14",
            Icon::Eye => "M2 12C5 6 19 6 22 12C19 18 5 18 2 12ZM12 10a2 2 0 1 0 0 4a2 2 0 0 0 0-4",
            Icon::Up => "M12 19V5M6 11L12 5L18 11",
        }
    }

    /// The whole SVG document for this icon, white so a tint can colour it.
    pub fn svg_source(self) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#fff\" \
             stroke-width=\"2\" stroke-linecap=\"square\" stroke-linejoin=\"miter\"><path d=\"{}\"/></svg>",
            self.path()
        )
    }

    fn handle(self) -> svg::Handle {
        static HANDLES: OnceLock<Vec<svg::Handle>> = OnceLock::new();
        let all = HANDLES
            .get_or_init(|| ICONS.iter().map(|i| svg::Handle::from_memory(i.svg_source().into_bytes())).collect());
        let at = ICONS.iter().position(|i| *i == self).unwrap_or(0);
        all[at].clone()
    }
}

/// An icon of `size` px in colour `c`.
pub fn icon<'a, M: 'a>(i: Icon, size: f32, c: Color) -> El<'a, M> {
    svg(i.handle()).width(size).height(size).style(move |_, _| svg::Style { color: Some(c) }).into()
}

/// A tooltip in the Industrial style: inset ground, hairline, 12 px mono.
pub fn tip<'a, M: 'a>(content: impl Into<El<'a, M>>, label: impl ToString, p: &'static Palette) -> El<'a, M> {
    let words = container(text(label.to_string()).font(LABEL).size(theme::T_LABEL).color(p.text))
        .padding(Padding::from([6, 10]))
        .style(move |_| container::Style {
            background: Some(Background::Color(p.inset)),
            border: border(p.line_strong),
            ..Default::default()
        });
    tooltip(content, words, tooltip::Position::Bottom).gap(6).into()
}

/// A key with an icon and its label; with only the icon (and a tooltip) when space is tight.
pub fn ikey<'a, M: Clone + 'a>(i: Icon, s: impl ToString, kind: Key, on: Option<M>, p: &'static Palette) -> El<'a, M> {
    let s = s.to_string();
    if !compact() {
        return key_with_icon(Some(i), &s, kind, on, p);
    }
    tip(key_with_icon(Some(i), "", kind, on, p), s, p)
}

/// A square icon-only button with a tooltip.
pub fn icon_button<'a, M: Clone + 'a>(i: Icon, label: impl ToString, on: Option<M>, p: &'static Palette) -> El<'a, M> {
    let b = button(container(icon(i, 16.0, if on.is_none() { p.dim } else { p.text })).center(Length::Fill))
        .width(theme::HIT)
        .height(theme::HIT)
        .padding(0)
        .style(move |_, status| button::Style {
            background: match status {
                button::Status::Hovered => Some(Background::Color(p.raised)),
                button::Status::Pressed => Some(Background::Color(p.line)),
                _ => None,
            },
            text_color: if status == button::Status::Disabled { p.dim } else { p.text },
            ..Default::default()
        })
        .on_press_maybe(on);
    tip(b, label, p)
}

// --- windows ---

/// What the strip's keys ask of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Win {
    Close,
    /// The `_` key.
    Minimise,
    /// The square key: true full screen, or back from it.
    Full,
    /// Double-click on the strip: maximise inside the desktop, or restore.
    Toggle,
    /// Press on the strip: start moving the window.
    Drag,
    /// Esc: leave full screen.
    Escape,
    /// The tiny-window tile was clicked: maximise and focus.
    Expand,
}

/// Where the window is: tiled, maximised (fills the work area, bar and dock stay, border shows)
/// or full screen (edge to edge).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinState {
    Tiled,
    Maximised,
    Full,
}

static WIN_STATE: AtomicU8 = AtomicU8::new(0);
static WIN_BEFORE_FULL: AtomicU8 = AtomicU8::new(0);

fn to_u8(s: WinState) -> u8 {
    match s {
        WinState::Tiled => 0,
        WinState::Maximised => 1,
        WinState::Full => 2,
    }
}

fn from_u8(n: u8) -> WinState {
    match n {
        1 => WinState::Maximised,
        2 => WinState::Full,
        _ => WinState::Tiled,
    }
}

pub fn win_state() -> WinState {
    from_u8(WIN_STATE.load(Ordering::Relaxed))
}

/// The next state for a request, given the state now and the one before full screen.
pub fn next_state(now: WinState, before_full: WinState, w: Win) -> Option<WinState> {
    match (w, now) {
        (Win::Toggle, WinState::Tiled) => Some(WinState::Maximised),
        (Win::Toggle, WinState::Maximised) => Some(WinState::Tiled),
        (Win::Toggle, WinState::Full) | (Win::Full, WinState::Full) | (Win::Escape, WinState::Full) => {
            Some(before_full)
        }
        (Win::Full, _) => Some(WinState::Full),
        _ => None,
    }
}

/// Hyprland: `fullscreenstate <internal> <client>` sets the state of the focused window.
/// 1 = maximise (fills the work area; layer-shell bar and dock stay, gaps and border remain),
/// 2 = true full screen, 0 = back to tiled. Minimise parks it silently on a special workspace.
fn hypr(args: &[&str]) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("hyprctl")
            .arg("dispatch")
            .args(&args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

/// Brings this program's window to the front and gives it the keyboard.
pub fn focus_self() {
    hypr(&["focuswindow", &format!("pid:{}", std::process::id())]);
}

/// Does what a window key asks. Close and Drag go through iced; the rest through Hyprland.
pub fn win_task<M: Send + 'static>(w: Win) -> Task<M> {
    match w {
        Win::Close => iced::exit(),
        Win::Drag => window::latest().and_then(window::drag),
        Win::Expand => {
            WIN_STATE.store(to_u8(WinState::Maximised), Ordering::Relaxed);
            hypr(&["fullscreenstate", "1", "0"]);
            Task::none()
        }
        Win::Minimise => {
            hypr(&["movetoworkspacesilent", "special:minimized"]);
            Task::none()
        }
        Win::Toggle | Win::Full | Win::Escape => {
            let now = win_state();
            let before = from_u8(WIN_BEFORE_FULL.load(Ordering::Relaxed));
            if let Some(next) = next_state(now, before, w) {
                if next == WinState::Full {
                    WIN_BEFORE_FULL.store(to_u8(now), Ordering::Relaxed);
                }
                WIN_STATE.store(to_u8(next), Ordering::Relaxed);
                match next {
                    WinState::Tiled => hypr(&["fullscreenstate", "0", "0"]),
                    WinState::Maximised => hypr(&["fullscreenstate", "1", "0"]),
                    WinState::Full => hypr(&["fullscreenstate", "2", "2"]),
                }
            }
            Task::none()
        }
    }
}

/// Window focus and Esc, for every app.
#[derive(Clone, Copy, Debug)]
pub enum WinEvent {
    Focus(bool),
    Escape,
}

pub fn win_events() -> Subscription<WinEvent> {
    iced::event::listen_with(|e, status, _| match e {
        iced::Event::Window(window::Event::Focused) => Some(WinEvent::Focus(true)),
        iced::Event::Window(window::Event::Unfocused) => Some(WinEvent::Focus(false)),
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) if status == iced::event::Status::Ignored && win_state() == WinState::Full => Some(WinEvent::Escape),
        _ => None,
    })
}

/// The strip at the top of every window: number, name, and square window keys. Focused it is
/// signal-coloured, otherwise a neutral raised panel. Press and drag moves the window;
/// double-click maximises or restores.
pub fn title_strip<'a, M: Clone + 'a>(
    number: usize,
    name: &str,
    focused: bool,
    on: fn(Win) -> M,
    p: &'static Palette,
) -> El<'a, M> {
    let (bg, fg) = if focused { (p.signal, p.on_signal) } else { (p.raised, p.text) };
    let title =
        text(format!("W.{number:02} — {}", name.to_uppercase())).font(LABEL_BOLD).size(theme::T_LABEL).color(fg);
    let wkey = |i: Icon, tip_text: &'static str, w: Win| {
        let b = button(container(icon(i, 14.0, fg)).center(Length::Fill))
            .width(34)
            .height(34)
            .padding(0)
            .style(move |_, status| button::Style {
                background: matches!(status, button::Status::Hovered)
                    .then_some(Background::Color(Color { a: 0.15, ..p.shadow })),
                text_color: fg,
                ..Default::default()
            })
            .on_press(on(w));
        tip(b, tip_text, p)
    };
    let full = win_state() == WinState::Full;
    let drag = mouse_area(
        container(row![Space::new().width(10), title].align_y(Alignment::Center))
            .width(Length::Fill)
            .height(34)
            .center_y(34),
    )
    .on_press(on(Win::Drag))
    .on_double_click(on(Win::Toggle));
    container(
        row![
            drag,
            wkey(Icon::Minimise, "Minimise", Win::Minimise),
            wkey(
                if full { Icon::Restore } else { Icon::Maximise },
                if full { "Restore" } else { "Full screen" },
                Win::Full
            ),
            wkey(Icon::Close, "Close", Win::Close),
        ]
        .align_y(Alignment::Center)
        .height(34),
    )
    .style(move |_| container::Style { background: Some(Background::Color(bg)), ..Default::default() })
    .into()
}

/// Below this the window shows only its tile (see `tiny`).
pub const TINY_W: f32 = 360.0;
pub const TINY_H: f32 = 260.0;

pub fn is_tiny(size: iced::Size) -> bool {
    size.width < TINY_W || size.height < TINY_H
}

/// The whole window when it is too small to use: the app's glyph, its name and CLICK TO EXPAND.
/// Clicking it maximises the window.
pub fn tiny<'a, M: Clone + 'a>(i: Icon, name: &str, on: fn(Win) -> M, p: &'static Palette) -> El<'a, M> {
    let face = column![
        container(icon(i, 40.0, p.signal)).padding(14).style(move |_| container::Style {
            border: border(p.line_strong),
            background: Some(Background::Color(p.raised)),
            ..Default::default()
        }),
        label_c(name, p.text),
        label("Click to expand", p),
    ]
    .spacing(theme::GAP_S)
    .align_x(Alignment::Center);
    let tile = mouse_area(
        container(face)
            .center(Length::Fill)
            .style(move |_| container::Style { background: Some(Background::Color(p.panel)), ..Default::default() }),
    )
    .on_press(on(Win::Expand))
    .interaction(iced::mouse::Interaction::Pointer);
    container(tile).width(Length::Fill).height(Length::Fill).into()
}

/// Rows of a definition list: LABEL | value, hairlines between. Narrow: label above value.
pub fn spec_row<'a, M: 'a>(k: &str, v: impl Into<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    if stacked() {
        return column![
            column![label(k, p), v.into()]
                .spacing(theme::GAP_S)
                .padding(Padding::from([theme::ROW_V, 18.0]))
                .width(Length::Fill),
            rule(p.line),
        ]
        .into();
    }
    column![
        row![
            container(label(k, p)).width(220).padding(Padding::from([22, 32])),
            container(v).width(Length::Fill).padding(Padding::from([theme::ROW_V, 0.0]))
        ]
        .align_y(Alignment::Center),
        rule(p.line),
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipsis() {
        assert_eq!(ellipsize("short", 10), "short");
        assert_eq!(ellipsize("a long sentence here", 10), "a long...");
    }

    #[test]
    fn states() {
        use WinState::*;
        assert_eq!(next_state(Tiled, Tiled, Win::Toggle), Some(Maximised));
        assert_eq!(next_state(Maximised, Tiled, Win::Toggle), Some(Tiled));
        assert_eq!(next_state(Maximised, Tiled, Win::Full), Some(Full));
        assert_eq!(next_state(Full, Maximised, Win::Escape), Some(Maximised));
        assert_eq!(next_state(Full, Maximised, Win::Toggle), Some(Maximised));
        assert_eq!(next_state(Tiled, Tiled, Win::Escape), None);
    }

    #[test]
    fn icons_are_whole_documents() {
        for i in ICONS {
            assert!(i.svg_source().contains("<path d=\"M"));
        }
    }
}
