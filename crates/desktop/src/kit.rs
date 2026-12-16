//! Shared type, flat actions, separators and overlays for the desktop.

use crate::theme::Caps;
use crate::theme::{self, Palette, label_bold, label_font, ui, ui_bold};
use iced::widget::{Space, button, column, container, mouse_area, row, svg, text, text_input, tooltip};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Subscription, Task, Vector, keyboard,
    window,
};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

pub type El<'a, M> = Element<'a, M>;

/// Scroll with wheel, touchpad and keyboard without an overlay stealing the last column.
pub fn scroll<'a, M: 'a>(content: impl Into<El<'a, M>>) -> iced::widget::Scrollable<'a, M> {
    use iced::widget::scrollable::{self, Direction, Scrollbar};
    iced::widget::scrollable(content).direction(Direction::Vertical(Scrollbar::new().width(0).scroller_width(0))).style(
        |theme, status| {
            let mut style = scrollable::default(theme, status);
            for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
                rail.background = None;
                rail.scroller.background = Color::TRANSPARENT.into();
            }
            style
        },
    )
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgb(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t)
}

fn border(color: Color) -> Border {
    Border { color, width: 1.0, radius: 10.0.into() }
}

/// Draw only the last one or two pixels of a field. The paper and the text
/// stay still while keyboard focus changes the weight of the writing line.
pub fn writing_line(p: &Palette, focused: bool, hovered: bool, height: f32) -> Background {
    let ink = if focused {
        p.selected_ink()
    } else if hovered {
        p.muted
    } else {
        p.line_strong
    };
    field_line(ink, focused, height)
}

pub fn field_line(ink: Color, focused: bool, height: f32) -> Background {
    let edge = 1. - (if focused { 2. } else { 1. }) / height;
    iced::gradient::Linear::new(std::f32::consts::PI)
        .add_stop(0., Color { a: 0., ..ink })
        .add_stop(edge - 0.0001, Color { a: 0., ..ink })
        .add_stop(edge, ink)
        .add_stop(1., ink)
        .into()
}

pub fn field_style(p: &'static Palette, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: writing_line(p, focused, matches!(status, text_input::Status::Hovered), 38.),
        border: Border::default(),
        icon: p.muted,
        placeholder: p.dim,
        value: p.text,
        selection: Color { a: 0.22, ..p.selected_ink() },
    }
}

/// A compact label following the saved case and family.
pub fn label<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(s.to_string().caps()).font(label_font()).size(crate::theme::T_LABEL).color(p.muted).into()
}

pub fn label_c<'a, M: 'a>(s: impl ToString, c: Color) -> El<'a, M> {
    text(s.to_string().caps()).font(label_font()).size(crate::theme::T_LABEL).color(c).into()
}

/// Body text, and a heading.
pub fn body<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(s.to_string()).font(ui()).size(theme::T_BODY).line_height(theme::LINE).color(p.text).into()
}

pub fn heading<'a, M: 'a>(s: impl ToString, size: f32, p: &'static Palette) -> El<'a, M> {
    text(s.to_string()).font(ui_bold()).size(size).color(p.text).into()
}

pub fn mono<'a, M: 'a>(s: impl ToString, size: f32, c: Color) -> El<'a, M> {
    text(crate::theme::shown(s.to_string())).font(label_font()).size(size).color(c).into()
}

/// Status indicator.
pub fn led<'a, M: 'a>(c: Color, size: f32) -> El<'a, M> {
    container(Space::new().width(size).height(size))
        .style(move |_| container::Style {
            border: iced::border::rounded(size / 2.),
            background: Some(Background::Color(c)),
            ..Default::default()
        })
        .into()
}

/// A self-contained surface on the desktop canvas.
pub fn panel<'a, M: 'a>(content: impl Into<El<'a, M>>, bg: Color, _line: Color) -> container::Container<'a, M> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: iced::border::rounded(theme::SURFACE_RADIUS),
        ..Default::default()
    })
}

/// Only transient overlays cast a shadow.
pub fn floating<'a, M: 'a>(content: impl Into<El<'a, M>>, p: &'static Palette) -> container::Container<'a, M> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(p.inset)),
        border: iced::border::rounded(16),
        shadow: Shadow { color: p.shadow, offset: Vector::new(0.0, 4.0), blur_radius: 16.0 },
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
    /// Selected or secondary action.
    Solid,
    /// Inverse ink for the one thing to do now.
    Signal,
    /// Irreversible confirmation.
    Danger,
    /// Quiet action in a group.
    Ghost,
}

/// An action with a text label.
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
    let (bg, fg) = match kind {
        Key::Solid => (p.selected(), p.selected_ink()),
        Key::Signal | Key::Danger if on.is_none() => (p.line, p.muted),
        Key::Signal => (p.text, p.ground),
        Key::Danger => (p.danger, p.ground),
        Key::Ghost => (Color::TRANSPARENT, if on.is_some() { p.text } else { p.dim }),
    };
    let font = if kind == Key::Solid { label_bold() } else { label_font() };
    let mut face = row![].spacing(8).align_y(Alignment::Center);
    if let Some(i) = i {
        face = face.push(icon(i, 16.0, fg));
    }
    if !s.is_empty() {
        face = face.push(text(s.caps()).font(font).size(theme::CONTROL_TEXT).color(fg));
    }
    let pad = match kind {
        _ if s.is_empty() => 10,
        Key::Signal => 14,
        _ => 11,
    };
    button(container(face).center_y(theme::HIT))
        .padding([0, pad])
        .style(move |_, status| {
            let pressed = status == button::Status::Pressed;
            let surface = match status {
                button::Status::Hovered | button::Status::Pressed => match kind {
                    Key::Solid => mix(bg, fg, if pressed { 0.13 } else { 0.05 }),
                    Key::Danger | Key::Signal => mix(bg, p.ground, if pressed { 0.19 } else { 0.09 }),
                    Key::Ghost => {
                        if pressed {
                            p.line
                        } else {
                            p.raised
                        }
                    }
                },
                _ => bg,
            };
            button::Style {
                background: Some(Background::Color(surface)),
                text_color: fg,
                border: iced::border::rounded(theme::CONTROL_RADIUS),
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
    let mut r = row![].spacing(2);
    for (i, o) in options.iter().enumerate() {
        r = r.push(key(o, if i == chosen { Key::Solid } else { Key::Ghost }, Some(on(i)), p));
    }
    r.wrap().into()
}

/// A switch with an inset circular thumb.
pub fn toggle<'a, M: Clone + 'a>(on: bool, msg: M, p: &'static Palette) -> El<'a, M> {
    let knob = container(Space::new().width(16).height(16)).style(move |_| container::Style {
        background: Some(Background::Color(if on { p.on_signal } else { p.inset })),
        border: iced::border::rounded(8),
        ..Default::default()
    });
    let track = container(knob)
        .width(40)
        .height(22)
        .padding(3)
        .align_x(if on { Alignment::End } else { Alignment::Start })
        .style(move |_| container::Style {
            background: Some(Background::Color(if on { p.signal } else { p.line_strong })),
            border: iced::border::rounded(11),
            ..Default::default()
        });
    button(container(track).center_y(theme::HIT))
        .padding([0, 4])
        .style(move |_, status| button::Style {
            background: match status {
                button::Status::Hovered => Some(p.raised.into()),
                button::Status::Pressed => Some(p.line.into()),
                _ => None,
            },
            border: iced::border::rounded(theme::CONTROL_RADIUS),
            ..Default::default()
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

/// The icon set: 24-unit grid, softened corners and clipped silhouettes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Play,
    Edit,
    Sleep,
    Restart,
    Power,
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
    Trippers,
    Ask,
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
    Cut,
    GridView,
    ListView,
    Up,
}

const ICONS: [Icon; 51] = [
    Icon::Play,
    Icon::Edit,
    Icon::Sleep,
    Icon::Restart,
    Icon::Power,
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
    Icon::Trippers,
    Icon::Ask,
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
    Icon::Cut,
    Icon::GridView,
    Icon::ListView,
    Icon::Up,
];

impl Icon {
    /// The SVG path data (`d`), on a 24 x 24 grid.
    pub fn path(self) -> &'static str {
        match self {
            Icon::Play => "M7 4L20 12L7 20Z",
            Icon::Edit => "M4 16L16 4L20 8L8 20H4ZM13 7L17 11",
            Icon::Sleep => "M20 15A9 9 0 0 1 9 4A9 9 0 1 0 20 15Z",
            Icon::Restart => "M4 5V10H9M4 10A8 8 0 1 1 5 16",
            Icon::Power => "M12 2V11M7 5A9 9 0 1 0 17 5",
            Icon::Close => "M5 5L19 19M19 5L5 19",
            Icon::Maximise => "M5 5H19V19H5Z",
            Icon::Restore => "M8 8H19V19H8ZM5 15V5H15",
            Icon::Minimise => "M5 18H19",
            Icon::Search => "M3 8L8 3H14L18 7V13L14 17H7L3 13ZM16 15L21 20",
            Icon::Plus => "M12 5V19M5 12H19",
            Icon::Settings => "M3 7H6M12 7H21M6 4H12V10H6ZM3 17H13M19 17H21M13 14H19V20H13Z",
            Icon::Wifi => "M3 9a14 14 0 0 1 18 0M6 12.5a9 9 0 0 1 12 0M9 16a4.5 4.5 0 0 1 6 0M12 19.5H12.01",
            Icon::Bluetooth => "M7 8L17 16L12 20V4L17 8L7 16",
            Icon::Display => "M3 8L7 4H21V13L18 16H3ZM8 20H16M12 16V20",
            Icon::Sound => "M4 9H8L13 5V19L8 15H4ZM17 9a4 4 0 0 1 0 6",
            Icon::Palette => "M3 12L12 3H16L21 8V12L12 21H8L3 16ZM6 9L15 18M12 8L16 12",
            Icon::Windows => "M3 8L7 4H10V20H3ZM14 4H21V16L17 20H14Z",
            Icon::Widgets => "M3 8L8 3H13V12H3ZM17 3H21V12H17ZM3 16H13V21H3ZM17 16H21V21H17Z",
            Icon::Trippers => "M12 2L19 6V10L12 14L5 10V6ZM3 14L12 19L21 14M12 14V22M5 10L3 14M19 10L21 14",
            Icon::Ask => "M8 3H5L2 6V16L5 19H8V22L13 19H19L22 16V6L19 3H13M7 11H9L11 7L13 15L15 11H17",
            Icon::Spark => "M12 3L14 10L21 12L14 14L12 21L10 14L3 12L10 10Z",
            Icon::Mic => "M9 6L12 3H15V13L12 16H9ZM5 11V15L9 19H15L19 15V11M12 19V22",
            Icon::Lock => "M4 11H20V18L17 21H4ZM8 11V7L11 4H16V11M12 15V17",
            Icon::Keyboard => "M2 6H22V18H2ZM6 10H6.01M10 10H10.01M14 10H14.01M18 10H18.01M7 14H17",
            Icon::Battery => "M3 7H19V17H3ZM21 10V14M6 10V14",
            Icon::Update => "M4 11V8L9 3H16L20 7M15 7H20V2M20 13V16L15 21H8L4 17M9 17H4V22",
            Icon::Info => "M12 3a9 9 0 1 0 0 18a9 9 0 0 0 0-18ZM12 11V17M12 7.5H12.01",
            Icon::Folder => "M3 5H9L12 8H21V16L18 19H3ZM3 11H11",
            Icon::File => "M6 3H14L19 8V21H6ZM14 3V8H19",
            Icon::Image => "M3 4H21V20H3ZM3 16L9 10L14 15L17 12L21 16M16 8H16.01",
            Icon::Music => "M9 18V5L19 3V16M9 18a3 3 0 1 1-6 0a3 3 0 0 1 6 0ZM19 16a3 3 0 1 1-6 0a3 3 0 0 1 6 0Z",
            Icon::Trash => "M4 7H20M9 7V4H15V7M6 7L7 21H17L18 7",
            Icon::Back => "M19 12H5M11 6L5 12L11 18",
            Icon::Forward => "M5 12H19M13 6L19 12L13 18",
            Icon::Home => "M3 11L12 3L21 11M5 10V21H19V10",
            Icon::Download => "M12 3V15M6 10L12 16L18 10M4 20H20",
            Icon::Apps => "M3 8L8 3H11V11H3ZM15 3H21V11H15ZM3 15H11V21H3ZM15 15H21V18L18 21H15Z",
            Icon::Terminal => "M3 8L7 4H21V16L17 20H3ZM7 9L10 12L7 15M13 15H16",
            Icon::Send => "M3 17L12 5L21 17L12 13ZM12 17V20",
            Icon::Stop => "M6 6H18V18H6Z",
            Icon::Check => "M4 12L10 18L20 6",
            Icon::Warning => "M12 3L22 20H2ZM12 10V14M12 17H12.01",
            Icon::Copy => "M9 9H20V21H9ZM5 16H4V3H15V5",
            Icon::Paste => "M8 4H16V8H8ZM6 6H4V21H20V6H18M8 13H16M8 17H13",
            Icon::History => "M5 7L9 3H16L21 8V16L16 21H8L3 16V12M12 7V12L15 14",
            Icon::Eye => "M2 12C5 6 19 6 22 12C19 18 5 18 2 12ZM12 10a2 2 0 1 0 0 4a2 2 0 0 0 0-4",
            Icon::Cut => "M9 6a3 3 0 1 1-6 0a3 3 0 1 1 6 0ZM9 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0ZM8 8L20 20M8 16L20 4",
            Icon::GridView => "M4 4H10V10H4ZM14 4H20V10H14ZM4 14H10V20H4ZM14 14H20V20H14Z",
            Icon::ListView => "M4 5H5M4 12H5M4 19H5M10 5H21M10 12H21M10 19H21",
            Icon::Up => "M12 19V5M6 11L12 5L18 11",
        }
    }

    /// The whole SVG document for this icon, white so a tint can colour it.
    pub fn svg_source(self) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#fff\" \
             stroke-width=\"1.85\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"{}\"/></svg>",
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

/// The same artwork identifies a widget in Settings and in the desktop library.
pub fn widget_mark<'a, M: 'a>(id: &str, p: &'static Palette) -> El<'a, M> {
    let (path, accent) = match id {
        "clock" => (Icon::History.path(), p.spark),
        "year-in-view" => ("M12 3A9 9 0 1 0 21 12H12ZM16 3V8H21", p.warning),
        "calendar" => (
            "M5 5H19Q21 5 21 7V19Q21 21 19 21H5Q3 21 3 19V7Q3 5 5 5ZM7 3V7M17 3V7M3 10H21M7 14H9M13 14H16M7 17H9",
            p.danger,
        ),
        "weather" => ("M7 9A5 5 0 1 1 15 10M6 19A3 3 0 0 1 6 13A5 5 0 0 1 16 12A3.5 3.5 0 0 1 18 19Z", p.warning),
        "trippers" => (Icon::Trippers.path(), p.spark),
        "disk-space" => ("M3 14L6 5H18L21 14V19H3ZM3 14H21M16 16.5H18", p.signal),
        "memory" => ("M3 6H21V17H3ZM6 9V14M10 9V14M14 9V14M18 9V14M6 17V19M18 17V19", p.warning),
        "system" => ("M2 12H6L9 4L14 20L17 12H22", p.signal),
        "battery" => ("M3 7H19V17H3ZM22 10V14M6 10V14M9 10V14M12 10V14", p.spark),
        _ => (Icon::Widgets.path(), p.muted),
    };
    let art=svg::Handle::from_memory(format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{path}" fill="none" stroke="{}" stroke-linejoin="round" stroke-linecap="round" stroke-width="1.8"/></svg>"##,hex(accent)).into_bytes());
    container(svg(art).width(23).height(23)).center(36).into()
}

/// An icon of `size` px in colour `c`.
pub fn icon<'a, M: 'a>(i: Icon, size: f32, c: Color) -> El<'a, M> {
    svg(i.handle()).width(size).height(size).style(move |_, _| svg::Style { color: Some(c) }).into()
}

fn battery_svg(percent: u8) -> String {
    let width = f32::from(percent.min(100)) * 16.0 / 100.0;
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
      <rect x="1" y="6" width="20" height="12" rx="2.5" fill="none" stroke="#fff" stroke-width="1.6"/>
      <rect x="22.5" y="10" width="1.5" height="4" rx=".75" fill="#fff"/>
      <rect x="3" y="8" width="{width}" height="8" rx="1" fill="#fff"/>
    </svg>"##
    )
}

/// Use the same capacity as the adjacent label. Cache only levels actually seen.
pub fn battery_level<'a, M: 'a>(percent: u8, size: f32, c: Color) -> El<'a, M> {
    static LEVELS: [OnceLock<svg::Handle>; 101] = [const { OnceLock::new() }; 101];
    let handle = LEVELS[usize::from(percent.min(100))]
        .get_or_init(|| svg::Handle::from_memory(battery_svg(percent).into_bytes()));
    svg(handle.clone()).width(size).height(size).style(move |_, _| svg::Style { color: Some(c) }).into()
}

/// A quiet tooltip for compact controls.
pub fn tip<'a, M: 'a>(content: impl Into<El<'a, M>>, label: impl ToString, p: &'static Palette) -> El<'a, M> {
    let words =
        container(text(crate::theme::shown(label.to_string())).font(label_font()).size(theme::T_LABEL).color(p.text))
            .padding(Padding::from([6, 10]))
            .style(move |_| container::Style {
                background: Some(Background::Color(p.inset)),
                border: border(p.line),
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
    if s.is_empty() {
        return key_with_icon(Some(i), "", kind, on, p);
    }
    tip(key_with_icon(Some(i), "", kind, on, p), s, p)
}

/// Icon-only action with a tooltip.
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
            border: iced::border::rounded(theme::CONTROL_RADIUS),
            text_color: if status == button::Status::Disabled { p.dim } else { p.text },
            ..Default::default()
        })
        .on_press_maybe(on);
    tip(b, label, p)
}

// --- windows ---

/// What an app asks of its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Win {
    Drag,
    Minimise,
    Toggle,
    Close,
    /// Esc.
    Escape,
    /// The tiny-window tile was clicked: maximise and focus.
    Expand,
}

/// Brings this program's window to the front and gives it the keyboard.
pub fn focus_self() {
    hypr(&["focuswindow", &format!("pid:{}", std::process::id())]);
}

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

pub fn win_task<M: Send + 'static>(w: Win) -> Task<M> {
    match w {
        Win::Close => iced::exit(),
        Win::Drag => {
            let pid = std::process::id();
            // Wayland moves floating windows directly. Tiled windows use the shell's
            // split/swap preview, addressed to the app that received the press.
            let tiled = crate::shell::hypr::request("j/activewindow")
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .is_some_and(|w| w["pid"].as_u64() == Some(pid.into()) && w["floating"] == false);
            if tiled && crate::shell::signal_shell(&format!("grip {pid}")) {
                DRAGGING.store(true, Ordering::Relaxed);
                Task::none()
            } else {
                window::latest().and_then(window::drag)
            }
        }
        Win::Minimise | Win::Toggle => {
            let action = if w == Win::Toggle { "zoom" } else { "minimise" };
            if crate::shell::signal_shell(&format!("{action} {}", std::process::id())) {
                Task::none()
            } else if w == Win::Toggle {
                window::latest().and_then(window::toggle_maximize)
            } else {
                window::latest().and_then(|id| window::minimize(id, true))
            }
        }
        Win::Expand => {
            hypr(&["fullscreenstate", "1", "0"]);
            Task::none()
        }
        Win::Escape => Task::none(),
    }
}

/// Opt in only for forms. Leave app shortcuts and captured editor keys alone.
pub fn form_tabs() -> Subscription<bool> {
    iced::event::listen_with(|event, status, _| match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Tab),
            modifiers,
            ..
        }) if status == iced::event::Status::Ignored
            && !modifiers
                .intersects(keyboard::Modifiers::CTRL | keyboard::Modifiers::ALT | keyboard::Modifiers::LOGO) =>
        {
            Some(modifiers.shift())
        }
        _ => None,
    })
}

pub fn step_field<M>(backward: bool) -> Task<M> {
    if backward { iced::widget::operation::focus_previous() } else { iced::widget::operation::focus_next() }
}

/// Window focus and Esc, for every app.
#[derive(Clone, Copy, Debug)]
pub enum WinEvent {
    Focus(bool),
    Escape,
}

pub fn win_events() -> Subscription<WinEvent> {
    iced::event::listen_with(|e, status, _| match e {
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
            if DRAGGING.swap(false, Ordering::Relaxed) =>
        {
            crate::shell::signal_shell(&format!("drop {}", std::process::id()));
            None
        }
        iced::Event::Window(window::Event::Focused) => Some(WinEvent::Focus(true)),
        iced::Event::Window(window::Event::Unfocused) => Some(WinEvent::Focus(false)),
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) if status == iced::event::Status::Ignored => Some(WinEvent::Escape),
        _ => None,
    })
}

static DRAGGING: AtomicBool = AtomicBool::new(false);
/// Fallback controls for clients without a Tripppin frame.
pub const STRIP_W: u32 = 244;

pub fn frame<'a, M: Clone + 'a>(
    title: &'static str,
    glyph: Icon,
    content: El<'a, M>,
    on: fn(Win) -> M,
    p: &'static Palette,
) -> El<'a, M> {
    // Hyprland provides move, resize and window actions outside the client.
    // Keep the normal controls for standalone previews and fallback compositors.
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        return container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
            .into();
    }
    let control = |i, action| {
        button(container(icon(i, 15., p.text)).center(Length::Fill))
            .width(36)
            .height(32)
            .padding(0)
            .on_press(on(action))
            .style(move |_, state| button::Style {
                background: matches!(state, button::Status::Hovered | button::Status::Pressed).then_some(
                    Background::Color(if action == Win::Close { mix(p.panel, p.danger, 0.32) } else { p.line_strong }),
                ),
                border: iced::border::rounded(9),
                ..Default::default()
            })
    };
    let mark: El<'a, M> =
        if title == "Ask" { svg(logo(p)).width(16).height(18).into() } else { icon(glyph, 16., p.muted) };
    let titlebar = mouse_area(
        container(
            row![mark, text(title).font(ui_bold()).size(14).color(p.text), Space::new().width(Length::Fill)]
                .spacing(8)
                .align_y(Alignment::Center),
        )
        .padding([0, 12])
        .width(Length::Fill)
        .center_y(38),
    )
    .interaction(iced::mouse::Interaction::Grab)
    .on_press(on(Win::Drag));
    let bar = container(
        row![
            titlebar,
            control(Icon::Minimise, Win::Minimise),
            control(Icon::Maximise, Win::Toggle),
            control(Icon::Close, Win::Close)
        ]
        .align_y(Alignment::Center),
    )
    .padding([2, 9])
    .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() });
    column![bar, container(content).width(Length::Fill).height(Length::Fill)].into()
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
        container(if name == "Ask" { svg(logo(p)).width(36).height(42).into() } else { icon(i, 40.0, p.signal) })
            .padding(14)
            .style(move |_| container::Style {
                border: border(p.line),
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
            container(label(k, p)).width(224).padding(Padding::from([24, 32])),
            container(v).width(Length::Fill).padding(Padding::from([theme::ROW_V, 0.0]))
        ]
        .align_y(Alignment::Center),
        rule(p.line),
    ]
    .into()
}

fn hex(c: Color) -> String {
    let [r, g, b, _] = c.into_rgba8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Draw the four numerals as a single scalable face. The two small lozenges
/// use the theme accent, while every numeral has the same advance.
pub fn readout(value: &str, ink: Color, accent: Color) -> Option<svg::Handle> {
    const DIGITS: [&str; 10] = [
        "M15 5H35L45 15V65L35 75H15L5 65V15Z",
        "M10 20L25 5H28V75M12 75H44",
        "M5 18V15L15 5H35L45 15V28L5 65V75H45",
        "M5 5H45V14L23 36H35L45 46V65L35 75H5",
        "M36 75V5H31L5 44V51H46",
        "M45 5H5V36H35L45 46V65L35 75H5",
        "M40 5H21L5 21V65L15 75H35L45 65V46L35 36H5",
        "M5 5H45V15L16 75",
        "M14 5H36L45 14V30L35 40H15L5 30V14ZM15 40L5 50V66L14 75H36L45 66V50L35 40",
        "M10 75H29L45 59V15L35 5H15L5 15V34L15 44H45",
    ];
    let [a, b, b':', c, d] = *value.as_bytes() else { return None };
    let mut doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 260 86"><g transform="translate(4 3)" stroke="{}" stroke-linejoin="round" stroke-linecap="round" stroke-width="9" fill="none">"#,
        hex(ink)
    );
    for (x, digit) in [(0, a), (60, b), (142, c), (202, d)] {
        let path = DIGITS.get(digit.checked_sub(b'0')? as usize)?;
        doc.push_str(&format!(r#"<path transform="translate({x} 0)" d="{path}"/>"#));
    }
    doc.push_str(&format!(
        r#"</g><path fill="{}" d="M124 23h13v10l-3 3h-10ZM124 50h13v10l-3 3h-10Z"/></svg>"#,
        hex(accent)
    ));
    Some(svg::Handle::from_memory(doc.into_bytes()))
}

pub fn logo(p: &Palette) -> svg::Handle {
    brand_frame(p, 1., 1.)
}

/// Reuse the real mark. Quantised phases keep the renderer's SVG cache bounded.
pub fn working_logo(p: &Palette, secs: f32) -> svg::Handle {
    if crate::spring::reduced() {
        return logo(p);
    }
    let phase = ((secs / 1.9).fract() * 48.).floor() / 48.;
    let ease = |x: f32| {
        let u = x.clamp(0., 1.);
        u * u * (3. - 2. * u)
    };
    let pop =
        0.65 + 0.53 * ease(phase / 0.15) - 0.18 * ease((phase - 0.15) / 0.12) - 0.35 * ease((phase - 0.85) / 0.15);
    let ring = ease((phase - 0.10) / 0.55) * (1. - ease((phase - 0.80) / 0.20));
    brand_frame(p, pop, ring)
}

fn brand_frame(p: &Palette, scale: f32, ring: f32) -> svg::Handle {
    let arc = if ring <= 0.001 {
        String::new()
    } else {
        format!(
            r##"<path d="M58.32 70.84 A60 60 0 1 0 141.68 70.84" fill="none" stroke="{}" stroke-width="22" stroke-linecap="round" stroke-dasharray="{} 400"/>"##,
            hex(p.text),
            ring * 286.
        )
    };
    svg::Handle::from_memory(
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="26 6 148 183">{arc}<path transform="translate(100 50) scale({scale}) translate(-100 -50)" d="M100 14 106.11 43.89 136 50 106.11 56.11 100 86 93.89 56.11 64 50 93.89 43.89Z" fill="{}"/></svg>"##,
            hex(p.spark)
        ).into_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_focus_only_emphasizes_the_writing_line() {
        use text_input::Status;
        for p in [&theme::LIGHT, &theme::DARK] {
            let edge = |status| {
                let field = field_style(p, status);
                assert_eq!(field.border.width, 0.);
                let Background::Gradient(iced::Gradient::Linear(line)) = field.background else {
                    panic!("a field must not fill its entire surface");
                };
                let first = line.stops.iter().flatten().find(|stop| stop.color.a > 0.).unwrap();
                assert!(first.offset > 0.94);
                first.offset
            };
            let idle = edge(Status::Active);
            assert_eq!(idle, edge(Status::Hovered));
            let editing = edge(Status::Focused { is_hovered: false });
            assert!(editing < idle);
            assert_eq!(editing, edge(Status::Focused { is_hovered: true }));
        }
    }

    #[test]
    fn battery_fill_tracks_charge() {
        for (percent, width) in [(0, "0"), (50, "8"), (92, "14.72"), (100, "16"), (255, "16")] {
            assert!(battery_svg(percent).contains(&format!(r#"width="{width}" height="8""#)));
        }
    }

    #[test]
    fn ellipsis() {
        assert_eq!(ellipsize("short", 10), "short");
        assert_eq!(ellipsize("a long sentence here", 10), "a long...");
    }

    #[test]
    fn clock_face_accepts_only_ascii_clock_shapes() {
        for v in ["01:23", "45:67", "89:00"] {
            assert!(readout(v, Color::BLACK, Color::WHITE).is_some());
        }
        for v in ["1:30", "00.11", "é:30", "07:9x"] {
            assert!(readout(v, Color::BLACK, Color::WHITE).is_none());
        }
    }

    #[test]
    fn icons_are_whole_documents() {
        for i in ICONS {
            assert!(i.svg_source().contains("<path d=\"M"));
        }
    }
}
