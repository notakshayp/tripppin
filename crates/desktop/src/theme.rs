//! The Industrial look: graphite or bone, hairlines, one signal colour. Every colour the
//! desktop draws comes from a `Palette`, so dark and light are the same design.

use iced::{Color, Font, font};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Case {
    #[default]
    Upper,
    Normal,
}

/// Settings → Appearance: which face the text uses. Mixed is sans text with mono labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    #[default]
    Mixed,
    Sans,
    Mono,
}

/// Settings → Appearance: what the widget screen is drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Desk {
    /// A dot grid on the widgets' 40 px cells, still.
    #[default]
    Dots,
    /// Contour lines of a slowly changing terrain, like a hiking map.
    Topography,
}

/// The saved desk background (Dots when there is none).
pub fn load_desk() -> Desk {
    std::fs::read_to_string(trip::paths::config_dir().join("appearance.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| serde_json::from_value(v["desk"].clone()).ok())
        .unwrap_or_default()
}

static FAMILY: AtomicU8 = AtomicU8::new(0);
static WEIGHT: AtomicU8 = AtomicU8::new(0);
static UPPER: AtomicBool = AtomicBool::new(true);

pub fn set_type(w: Weight, c: Case, f: Family) {
    FAMILY.store(f as u8, Ordering::Relaxed);
    WEIGHT.store(w as u8, Ordering::Relaxed);
    UPPER.store(c == Case::Upper, Ordering::Relaxed);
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
    Font { weight: weights(font::Weight::Bold, font::Weight::Bold, font::Weight::ExtraBold), ..family(true) }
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
        if UPPER.load(Ordering::Relaxed) { self.as_ref().to_uppercase() } else { fold(self.as_ref()) }
    }
}

/// Text for a label face: with Letter case = Upper it is as written; with Normal, text written in
/// capitals ("SHARP · 0 PX") becomes "Sharp · 0 px" (key names and acronyms stay).
pub fn shown(s: impl AsRef<str>) -> String {
    if UPPER.load(Ordering::Relaxed) { s.as_ref().to_string() } else { fold(s.as_ref()) }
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
/// Mono labels (uppercase; no letter-spacing in iced, so the size does the work).
pub const T_LABEL: f32 = 12.0;
/// Secondary text.
pub const T_SMALL: f32 = 13.0;
/// Body text (line height 1.45).
pub const T_BODY: f32 = 15.0;
pub const T_H3: f32 = 18.0;
pub const T_H2: f32 = 22.0;
pub const T_H1: f32 = 28.0;
/// Line height for body copy.
pub const LINE: f32 = 1.45;

pub const SIGNALS: [(&str, u32); 5] = trip::idle::SIGNALS;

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
}

const fn hex(rgb: u32) -> Color {
    Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const DARK: Palette = Palette {
    ground: hex(0x101010),
    grid: hex(0x1a1a1a),
    panel: hex(0x151515),
    inset: hex(0x0c0c0c),
    raised: hex(0x1f1f1f),
    line: hex(0x3d3d3d),
    line_strong: hex(0x6b6b6b),
    text: hex(0xe8e4dc),
    muted: hex(0xa8a49c),
    dim: hex(0x8f8c85),
    signal: hex(0xff5a1f),
    spark: hex(0x3ddc84),
    on_signal: hex(0x0c0c0c),
    shadow: hex(0x000000),
};

pub const LIGHT: Palette = Palette {
    ground: hex(0xe6e3dc),
    grid: hex(0xdcd8d0),
    panel: hex(0xf4f2ed),
    inset: hex(0xebe8e1),
    raised: hex(0xfbfaf7),
    line: hex(0xbab5ab),
    line_strong: hex(0x78746b),
    text: hex(0x121212),
    muted: hex(0x4d4a45),
    dim: hex(0x5f5c56),
    signal: hex(0xff5a1f),
    spark: hex(0x1f9d55),
    on_signal: hex(0x0c0c0c),
    shadow: hex(0x8f8a80),
};

const fn with_signal(mut base: Palette, rgb: u32) -> Palette {
    base.signal = hex(rgb);
    // Dark cobalt needs light ink on top; the other signals take dark ink.
    base.on_signal = if rgb == 0x3b5bdb { hex(0xe8e4dc) } else { hex(0x0c0c0c) };
    base
}

const DARK_SIGNALS: [Palette; 5] = [
    with_signal(DARK, SIGNALS[0].1),
    with_signal(DARK, SIGNALS[1].1),
    with_signal(DARK, SIGNALS[2].1),
    with_signal(DARK, SIGNALS[3].1),
    with_signal(DARK, SIGNALS[4].1),
];

const LIGHT_SIGNALS: [Palette; 5] = [
    with_signal(LIGHT, SIGNALS[0].1),
    with_signal(LIGHT, SIGNALS[1].1),
    with_signal(LIGHT, SIGNALS[2].1),
    with_signal(LIGHT, SIGNALS[3].1),
    // On bone light backgrounds, keep the 5th swatch readable against panel bone.
    with_signal(LIGHT, 0x121212),
];

impl Mode {
    pub fn palette(self) -> &'static Palette {
        self.palette_for(0)
    }

    pub fn palette_for(self, signal: usize) -> &'static Palette {
        let i = if signal < SIGNALS.len() { signal } else { 0 };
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
        set_type(get(&v, "weight"), get(&v, "case"), get(&v, "family"));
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
        .unwrap_or(0)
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
    iced_theme_for(mode, 0)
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
            warning: p.signal,
            danger: p.signal,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::fold;

    #[test]
    fn capitals_become_sentence_case_but_key_names_stay() {
        assert_eq!(fold("SHARP · 0 PX"), "Sharp · 0 px");
        assert_eq!(fold("ASK  SUPER SPACE"), "Ask  SUPER space");
        assert_eq!(fold("ESC TO FINISH"), "ESC to finish");
        assert_eq!(fold("Already Mixed"), "Already Mixed");
    }
}
