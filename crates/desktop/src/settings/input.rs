//! 11 Keyboard and mouse: layout, natural scrolling, pointer speed.

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::{container, row};
use iced::{Alignment, Length, Task};
use trip::sysx;

const LAYOUTS: [(&str, &str); 8] = [
    ("us", "English (US)"),
    ("gb", "English (UK)"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("in", "English (India)"),
    ("br", "Portuguese (Brazil)"),
    ("jp", "Japanese"),
];

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Pointer {
    /// `None`: the system default (on).
    #[serde(default)]
    natural_scroll: Option<bool>,
    /// 0 to 100; `None` is the system default (50).
    #[serde(default)]
    speed: Option<u8>,
    #[serde(default)]
    variant: Option<String>,
}

impl Pointer {
    fn path() -> std::path::PathBuf {
        trip::paths::config_dir().join("input.json")
    }
    fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    fn save(&self) {
        let _ = std::fs::create_dir_all(trip::paths::config_dir());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Self::path(), s);
        }
    }
}

/// Speed 0 to 100 as the compositor's -1 to 1.
pub fn sensitivity(speed: u8) -> f32 {
    (f32::from(speed.min(100)) / 50.0 - 1.0).clamp(-1.0, 1.0)
}

/// The saved keyboard and pointer choices, for settings.conf.
pub fn saved() -> super::persist::Keys {
    let p = Pointer::load();
    super::persist::Keys {
        layout: std::fs::read_to_string(layout_file()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        variant: p.variant,
        natural_scroll: p.natural_scroll,
        speed: p.speed,
    }
}

fn layout_file() -> std::path::PathBuf {
    trip::paths::config_dir().join("keyboard-layout")
}

pub struct State {
    layout: String,
    ptr: Pointer,
    msg: String,
}

impl Default for State {
    fn default() -> Self {
        let layout = std::fs::read_to_string(layout_file())
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(sysx::keyboard_layout);
        State { layout, ptr: Pointer::load(), msg: String::new() }
    }
}

#[derive(Clone, Debug)]
pub enum Msg {
    Layout(usize),
    Natural,
    Speed(u8),
    Done(String),
}

fn applied(r: Result<(), String>) -> String {
    match r {
        Ok(()) => "saved and applied".into(),
        Err(e) => e,
    }
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Layout(i) => {
            let code = LAYOUTS[i].0;
            s.layout = code.into();
            let _ = std::fs::create_dir_all(trip::paths::config_dir());
            let _ = std::fs::write(layout_file(), code);
            s.ptr.variant = None;
            s.ptr.save();
            super::persist::write();
            work(move || applied(ui::hypr("input:kb_layout", code).and_then(|()| ui::hypr("input:kb_variant", ""))))
                .map(Msg::Done)
        }
        Msg::Natural => {
            let now = !s.ptr.natural_scroll.unwrap_or(true);
            s.ptr.natural_scroll = Some(now);
            s.ptr.save();
            super::persist::write();
            let v = if now { "true" } else { "false" };
            work(move || applied(ui::hypr("input:touchpad:natural_scroll", v))).map(Msg::Done)
        }
        Msg::Speed(pct) => {
            s.ptr.speed = Some(pct);
            s.ptr.save();
            super::persist::write();
            let v = format!("{:.2}", sensitivity(pct));
            work(move || applied(ui::hypr("input:sensitivity", &v))).map(Msg::Done)
        }
        Msg::Done(t) => {
            s.msg = t;
            Task::none()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let mut lines = Vec::new();
    for (i, (code, name)) in LAYOUTS.iter().enumerate() {
        let on = *code == s.layout;
        let action: crate::kit::El<'_, Msg> =
            if on { ui::status(true, "In use", p) } else { kit::key("Use", Key::Ghost, Some(Msg::Layout(i)), p) };
        lines.push(
            row![ui::name(name, "", p), container(action).width(88).center_y(crate::theme::HIT)]
                .spacing(12)
                .align_y(Alignment::Center)
                .width(Length::Fill)
                .into(),
        );
    }
    let nat = s.ptr.natural_scroll.unwrap_or(true);
    ui::page(
        &s.msg,
        vec![
            ui::block(
                "Pointer",
                ui::table(
                    vec![
                        ui::setting(
                            "Natural scroll",
                            "Content follows your fingers.",
                            kit::toggle(nat, Msg::Natural, p),
                            p,
                        ),
                        ui::setting(
                            "Pointer speed",
                            "",
                            ui::fader(s.ptr.speed.unwrap_or(50), Msg::Speed, p.signal, p),
                            p,
                        ),
                    ],
                    p,
                ),
                p,
            ),
            ui::spec("Keyboard layout", ui::table(lines, p), p),
        ],
        p,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_maps_to_sensitivity() {
        assert_eq!(sensitivity(0), -1.0);
        assert_eq!(sensitivity(50), 0.0);
        assert_eq!(sensitivity(100), 1.0);
        assert_eq!(sensitivity(250), 1.0);
    }
}
