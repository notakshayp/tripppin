//! Paper, ink and mint, with saved accent and type choices. Every colour the
//! desktop draws comes from a `Palette`, so dark and light are the same design.

use iced::{Color, Font, font};
use std::sync::atomic::{AtomicU8, Ordering};

/// The interface face (Inter) and the label face (JetBrains Mono), bundled as real static cuts:
/// cosmic-text only applies the width axis of a variable font, so a variable file would draw
/// every weight as Regular. Other scripts, emoji and symbols come from the system fonts
/// (fontconfig's database, which cosmic-text loads next to these).
pub const INTER_REGULAR: &[u8] = include_bytes!("../fonts/Inter-Regular.ttf");
pub const INTER_MEDIUM: &[u8] = include_bytes!("../fonts/Inter-Medium.ttf");
pub const INTER_SEMIBOLD: &[u8] = include_bytes!("../fonts/Inter-SemiBold.ttf");
pub const INTER_BOLD: &[u8] = include_bytes!("../fonts/Inter-Bold.ttf");
pub const MONO_REGULAR: &[u8] = include_bytes!("../fonts/JetBrainsMono-Regular.ttf");
pub const MONO_MEDIUM: &[u8] = include_bytes!("../fonts/JetBrainsMono-Medium.ttf");
pub const MONO_BOLD: &[u8] = include_bytes!("../fonts/JetBrainsMono-Bold.ttf");
pub const MONO_EXTRABOLD: &[u8] = include_bytes!("../fonts/JetBrainsMono-ExtraBold.ttf");

const UI_FACE: Font = Font::with_name("Inter");
const LABEL_FACE: Font = Font::with_name("JetBrains Mono");

/// Settings → Appearance: how heavy the text is, and whether labels are capitals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weight {
    #[default]
    Regular,
    Medium,
    Bold,
}

/// Settings → Appearance: which face the text uses. Mixed is sans text with mono labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Mixed,
    #[default]
    Sans,
    Mono,
}

/// Settings → Appearance: what the widget screen is drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Desk {
    /// Solid desktop behind the widgets.
    #[default]
    Plain,
    /// A dot grid on the widgets' 40 px cells, still.
    Dots,
    /// Contour lines of a slowly changing terrain, like a hiking map.
    Topography,
}

/// The saved desk background (Plain when there is none).
pub fn load_desk() -> Desk {
    std::fs::read_to_string(trip::paths::config_dir().join("appearance.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| serde_json::from_value(v["desk"].clone()).ok())
        .unwrap_or_default()
}

static FAMILY: AtomicU8 = AtomicU8::new(Family::Sans as u8);
static WEIGHT: AtomicU8 = AtomicU8::new(0);

pub fn set_type(w: Weight, f: Family) {
    FAMILY.store(f as u8, Ordering::Relaxed);
    WEIGHT.store(w as u8, Ordering::Relaxed);
}

fn weights(regular: font::Weight, medium: font::Weight, bold: font::Weight) -> font::Weight {
    match WEIGHT.load(Ordering::Relaxed) {
        0 => regular,
        1 => medium,
        _ => bold,
    }
}

fn family(label: bool) -> Font {
    match FAMILY.load(Ordering::Relaxed) {
        1 => UI_FACE,
        2 => LABEL_FACE,
        _ if label => LABEL_FACE,
        _ => UI_FACE,
    }
}

/// The interface face and its heavier cut, at the saved weight and family.
pub fn ui() -> Font {
    Font { weight: weights(font::Weight::Normal, font::Weight::Medium, font::Weight::Bold), ..family(false) }
}

pub fn ui_bold() -> Font {
    Font { weight: weights(font::Weight::Semibold, font::Weight::Bold, font::Weight::ExtraBold), ..family(false) }
}

/// The label face and its heavier cut.
pub fn label_font() -> Font {
    Font { weight: weights(font::Weight::Normal, font::Weight::Medium, font::Weight::Bold), ..family(true) }
}

pub fn label_bold() -> Font {
    Font { weight: weights(font::Weight::Semibold, font::Weight::Bold, font::Weight::Bold), ..family(true) }
}

/// Code and numbers stay mono whatever the family.
pub fn code_font() -> Font {
    Font { weight: weights(font::Weight::Normal, font::Weight::Medium, font::Weight::Bold), ..LABEL_FACE }
}

/// Reads the saved type settings; `main` calls it before any window is built, so the default
/// font handed to iced already matches the file.
pub fn init() {
    Mode::load();
}

/// Capitals for labels, or the text as written, as Appearance says.
pub trait Caps {
    fn caps(&self) -> String;
}

impl<T: AsRef<str> + ?Sized> Caps for T {
    fn caps(&self) -> String {
        fold(self.as_ref())
    }
}

/// Keep acronyms and technical names readable in labels.
pub fn shown(s: impl AsRef<str>) -> String {
    fold(s.as_ref())
}

/// Words that stay in capitals in Normal case: key names and acronyms.
const KEEP: [&str; 24] = [
    "SUPER", "ALT", "CTRL", "SHIFT", "ESC", "TAB", "ENTER", "CPU", "GPU", "RAM", "USB", "DNS", "VPN", "AI", "ISO",
    "SSID", "PIN", "OK", "UI", "LAN", "IP", "NFC", "HDR", "PDF",
];

/// Sentence case for a string written in capitals; anything with lower case in it is left alone.
fn fold(s: &str) -> String {
    if !s.chars().any(char::is_alphabetic) || s.chars().any(char::is_lowercase) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut first = true;
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String, first: &mut bool| {
        if word.is_empty() {
            return;
        }
        let keep = KEEP.contains(&word.as_str())
            || (word.len() >= 2 && word.starts_with('F') && word[1..].chars().all(|c| c.is_ascii_digit()));
        if keep {
            out.push_str(word);
        } else {
            let mut cs = word.chars();
            if let Some(c) = cs.next() {
                if *first {
                    out.extend(c.to_uppercase());
                } else {
                    out.extend(c.to_lowercase());
                }
                out.extend(cs.flat_map(char::to_lowercase));
            }
        }
        if word.chars().any(char::is_alphabetic) {
            *first = false;
        }
        word.clear();
    };
    for c in s.chars() {
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            flush(&mut word, &mut out, &mut first);
            out.push(c);
        }
    }
    flush(&mut word, &mut out, &mut first);
    out
}

// --- type scale (px) ---
/// Compact labels and actions.
pub const T_LABEL: f32 = 13.0;
/// Secondary text.
pub const T_SMALL: f32 = 13.0;
/// Body text (line height 1.45).
pub const T_BODY: f32 = 15.0;
pub const T_H3: f32 = 18.0;
pub const T_H2: f32 = 22.0;
pub const T_H1: f32 = 28.0;
/// Line height for body copy.
pub const LINE: f32 = 1.45;

pub use trip::idle::{DEFAULT_SIGNAL, SIGNALS};

// --- spacing scale (px): an 8-pt grid, with 4 for fine steps ---
pub const GAP_S: f32 = 8.0;
pub const GAP_M: f32 = 16.0;
pub const GAP_L: f32 = 24.0;
/// Vertical padding of a list row.
pub const ROW_V: f32 = 16.0;
/// Padding inside a panel.
pub const PANEL: f32 = 24.0;
/// Smallest hit target.
pub const HIT: f32 = 36.0;
pub const CONTROL_RADIUS: f32 = 9.;
pub const SURFACE_RADIUS: f32 = 18.;
pub const CONTROL_TEXT: f32 = 14.;
impl Palette {
    /// Keep the foreground readable with bright custom accents, including yellow.
    pub fn selected_ink(&self) -> Color {
        if self.signal == LIGHT.signal || self.signal == DARK.signal { self.signal } else { self.text }
    }

    /// A selected value or a message the user owns, distinct from a primary button.
    pub fn selected(&self) -> Color {
        if self.signal == LIGHT.signal {
            return hex(0xd8e6d9);
        }
        if self.signal == DARK.signal {
            return hex(0x264834);
        }
        let t = if self.ground.r > 0.5 { 0.13 } else { 0.19 };
        let blend = |a: f32, b: f32| a + (b - a) * t;
        Color::from_rgb(
            blend(self.ground.r, self.signal.r),
            blend(self.ground.g, self.signal.g),
            blend(self.ground.b, self.signal.b),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Dark,
    Light,
}

/// The colours of one theme, named by what they're for.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// The desktop behind everything (the grid is drawn over it).
    pub ground: Color,
    pub grid: Color,
    /// Window and panel bodies, and the darker strips inside them.
    pub panel: Color,
    pub inset: Color,
    pub raised: Color,
    /// Hairlines: between rows, around windows.
    pub line: Color,
    pub line_strong: Color,
    pub text: Color,
    pub muted: Color,
    pub dim: Color,
    /// Focus, "needs you", progress: the one signal colour.
    pub signal: Color,
    /// The AI and the logo's spark.
    pub spark: Color,
    /// Text on a signal-coloured fill.
    pub on_signal: Color,
    pub shadow: Color,
    pub warning: Color,
    pub danger: Color,
}

const fn hex(rgb: u32) -> Color {
    Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const DARK: Palette = Palette {
    ground: hex(0x171a18),
    grid: hex(0x242824),
    panel: hex(0x171a18),
    inset: hex(0x222723),
    raised: hex(0x272b28),
    line: hex(0x353936),
    line_strong: hex(0x888f89),
    text: hex(0xeff2ec),
    muted: hex(0xc5cbc5),
    dim: hex(0xb4bbb5),
    signal: hex(0x9cdbb2),
    spark: hex(0x9cdbb2),
    on_signal: hex(0x112619),
    shadow: Color { a: 0.24, ..Color::BLACK },
    warning: hex(0xffc47a),
    danger: hex(0xff859a),
};

pub const LIGHT: Palette = Palette {
    ground: hex(0xeeede7),
    grid: hex(0xdddcd6),
    panel: hex(0xeeede7),
    inset: hex(0xfbfaf5),
    raised: hex(0xe5e5df),
    line: hex(0xd3d3cd),
    line_strong: hex(0x858984),
    text: hex(0x212523),
    muted: hex(0x505651),
    dim: hex(0x60665f),
    signal: hex(0x226346),
    spark: hex(0x226346),
    on_signal: hex(0xf7faf7),
    shadow: Color { a: 0.10, ..Color::BLACK },
    warning: hex(0x8f5100),
    danger: hex(0xae3129),
};

const fn with_signal(mut base: Palette, rgb: u32) -> Palette {
    base.signal = hex(rgb);
    // Cobalt and the light theme’s ink accent need light text.
    base.on_signal = if matches!(rgb, 0x3b5bdb | 0x121212) { hex(0xffffff) } else { hex(0x0c0c0c) };
    base
}

const DARK_SIGNALS: [Palette; SIGNALS.len()] = [
    with_signal(DARK, SIGNALS[0].1),
    with_signal(DARK, SIGNALS[1].1),
    with_signal(DARK, SIGNALS[2].1),
    with_signal(DARK, SIGNALS[3].1),
    with_signal(DARK, SIGNALS[4].1),
    DARK,
];

const LIGHT_SIGNALS: [Palette; SIGNALS.len()] = [
    with_signal(LIGHT, SIGNALS[0].1),
    with_signal(LIGHT, SIGNALS[1].1),
    with_signal(LIGHT, SIGNALS[2].1),
    with_signal(LIGHT, SIGNALS[3].1),
    // On bone light backgrounds, keep the 5th swatch readable against panel bone.
    with_signal(LIGHT, 0x121212),
    LIGHT,
];

impl Mode {
    pub fn palette(self) -> &'static Palette {
        self.palette_for(DEFAULT_SIGNAL)
    }

    pub fn palette_for(self, signal: usize) -> &'static Palette {
        let i = if signal < SIGNALS.len() { signal } else { DEFAULT_SIGNAL };
        match self {
            Mode::Dark => &DARK_SIGNALS[i],
            Mode::Light => &LIGHT_SIGNALS[i],
        }
    }

    /// The saved choice (Settings → Appearance), dark when there is none.
    pub fn load() -> Mode {
        static LAST: AtomicU8 = AtomicU8::new(0);
        // A file caught mid-write or missing keeps what was last read, rather than flipping to dark.
        let Some(v) = std::fs::read_to_string(trip::paths::config_dir().join("appearance.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        else {
            return if LAST.load(Ordering::Relaxed) == 1 { Mode::Light } else { Mode::Dark };
        };
        fn get<T: serde::de::DeserializeOwned + Default>(v: &serde_json::Value, k: &str) -> T {
            serde_json::from_value(v[k].clone()).unwrap_or_default()
        }
        crate::spring::set_motion(get(&v, "motion"));
        set_type(get(&v, "weight"), get(&v, "family"));
        let mode: Mode = get(&v, "mode");
        LAST.store((mode == Mode::Light) as u8, Ordering::Relaxed);
        mode
    }
}

/// The saved signal colour index (0 = Signal orange).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn load_signal() -> usize {
    let path = trip::paths::config_dir().join("appearance.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["signal"].as_u64())
        .map(|i| (i as usize).min(SIGNALS.len() - 1))
        .unwrap_or(DEFAULT_SIGNAL)
}

/// Tells an app when the system light/dark choice changes: a thread looks at the saved file's
/// modified time once a second and only wakes the window when it moved.
pub fn watch() -> iced::Subscription<Mode> {
    iced::Subscription::run(|| {
        iced::stream::channel(4, async |mut out: iced::futures::channel::mpsc::Sender<Mode>| {
            use iced::futures::{SinkExt, StreamExt};
            let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<Mode>();
            std::thread::spawn(move || {
                let path = trip::paths::config_dir().join("appearance.json");
                let stamp = || std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                let mut last = stamp();
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    let now = stamp();
                    if now != last {
                        last = now;
                        if tx.unbounded_send(Mode::load()).is_err() {
                            break;
                        }
                    }
                }
            });
            while let Some(m) = rx.next().await {
                if out.send(m).await.is_err() {
                    break;
                }
            }
        })
    })
}

/// An iced theme carrying the palette, for the widgets that read it.
pub fn iced_theme(mode: Mode) -> iced::Theme {
    iced_theme_for(mode, DEFAULT_SIGNAL)
}

pub fn iced_theme_for(mode: Mode, signal: usize) -> iced::Theme {
    let p = mode.palette_for(signal);
    iced::Theme::custom(
        match mode {
            Mode::Dark => "Tripppin dark",
            Mode::Light => "Tripppin light",
        }
        .to_string(),
        iced::theme::Palette {
            background: p.panel,
            text: p.text,
            primary: p.signal,
            success: p.spark,
            warning: p.warning,
            danger: p.danger,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_defaults_keep_saved_appearance_choices() {
        assert_eq!(Family::default(), Family::Sans);
        assert_eq!(Desk::default(), Desk::Plain);
        assert_eq!(serde_json::from_str::<Desk>(r#""dots""#).unwrap(), Desk::Dots);
        assert_eq!(serde_json::from_str::<Family>(r#""mixed""#).unwrap(), Family::Mixed);
        assert_eq!(Mode::Light.palette_for(0).signal, hex(0xff5a1f));
        for mode in [Mode::Light, Mode::Dark] {
            let palette = mode.palette();
            assert_eq!(palette.spark, palette.signal);
            assert_ne!(palette.warning, palette.signal);
            assert_ne!(palette.danger, palette.signal);
        }
    }
    #[test]
    fn text_and_accent_controls_have_readable_contrast() {
        fn luminance(c: iced::Color) -> f32 {
            let [r, g, b, _] = c.into_linear();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }
        fn ratio(c: iced::Color, d: iced::Color) -> f32 {
            let (a, b) = (luminance(c), luminance(d));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        }
        for mode in [Mode::Light, Mode::Dark] {
            let p = mode.palette();
            for ink in [p.text, p.muted, p.dim, p.signal, p.warning, p.danger] {
                for bg in [p.panel, p.ground, p.inset, p.raised] {
                    assert!(ratio(ink, bg) >= 4.5, "{mode:?}: {ink:?} on {bg:?}");
                }
            }
            for i in 0..SIGNALS.len() {
                let p = mode.palette_for(i);
                assert!(ratio(p.selected_ink(), p.selected()) >= 4.5, "{mode:?} selection {i}");
                assert!(ratio(p.on_signal, p.signal) >= 4.5, "{mode:?} signal {i}");
            }
        }
    }

    #[test]
    fn capitals_become_sentence_case_but_key_names_stay() {
        assert_eq!(fold("SHARP · 0 PX"), "Sharp · 0 px");
        assert_eq!(fold("ASK  SUPER SPACE"), "Ask  SUPER space");
        assert_eq!(fold("ESC TO FINISH"), "ESC to finish");
        assert_eq!(fold("Already Mixed"), "Already Mixed");
    }
}
