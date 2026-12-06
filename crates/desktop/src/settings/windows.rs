//! 06 Desktop and windows: tiling, gaps, focus, dock. Saved to ~/.config/tripppin/desktop.json
//! (the shell reads it) and applied to the running desktop where it can be.

use super::ui::{self, work};
use crate::kit::{self, El};
use crate::theme::Palette;
use iced::widget::row;
use iced::{Alignment, Task};

pub const GAPS: [u32; 4] = [0, 4, 8, 16];

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cfg {
    #[serde(default = "yes")]
    pub auto_tile: bool,
    #[serde(default = "gap")]
    pub gaps: u32,
    #[serde(default = "yes")]
    pub focus_follows_mouse: bool,
    #[serde(default = "yes")]
    pub dock: bool,
    /// Screen scale (Display page).
    #[serde(default = "one")]
    pub scale: f32,
}

fn yes() -> bool {
    true
}
fn gap() -> u32 {
    8
}
fn one() -> f32 {
    1.0
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg { auto_tile: true, gaps: 8, focus_follows_mouse: true, dock: true, scale: 1.0 }
    }
}

impl Cfg {
    fn path() -> std::path::PathBuf {
        trip::paths::config_dir().join("desktop.json")
    }
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(trip::paths::config_dir());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Self::path(), s);
        }
    }
}

pub struct State {
    cfg: Cfg,
    msg: String,
}

impl Default for State {
    fn default() -> Self {
        State { cfg: Cfg::load(), msg: String::new() }
    }
}

#[derive(Clone, Debug)]
pub enum Msg {
    AutoTile,
    Gaps(usize),
    Focus,
    Dock,
    Applied(String),
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    let mut apply: Option<(&'static str, String)> = None;
    match m {
        Msg::AutoTile => {
            s.cfg.auto_tile = !s.cfg.auto_tile;
            s.cfg.save();
            super::persist::write();
            s.msg = "saved".into();
            // Window rules are only re-read by reloading the config.
            return work(|| match ui::reload() {
                Ok(()) => "saved and applied".to_string(),
                Err(e) => e,
            })
            .map(Msg::Applied);
        }
        Msg::Gaps(i) => {
            s.cfg.gaps = GAPS[i];
            apply = Some(("general:gaps_in", (GAPS[i] / 2).to_string()));
        }
        Msg::Focus => {
            s.cfg.focus_follows_mouse = !s.cfg.focus_follows_mouse;
            apply = Some(("input:follow_mouse", if s.cfg.focus_follows_mouse { "1" } else { "0" }.into()));
        }
        Msg::Dock => {
            s.cfg.dock = !s.cfg.dock;
            crate::shell::signal_dock(s.cfg.dock);
        }
        Msg::Applied(t) => {
            s.msg = t;
            return Task::none();
        }
    }
    s.cfg.save();
    super::persist::write();
    s.msg = "saved".into();
    let gaps_out = s.cfg.gaps;
    match apply {
        Some((k, v)) => work(move || {
            let r = ui::hypr(k, &v).and_then(|()| {
                if k == "general:gaps_in" { ui::hypr("general:gaps_out", &gaps_out.to_string()) } else { Ok(()) }
            });
            match r {
                Ok(()) => "saved and applied".to_string(),
                Err(e) => e,
            }
        })
        .map(Msg::Applied),
        None => Task::none(),
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let c = s.cfg;
    let on = |b: bool, word: &'static str, m: Msg| {
        row![kit::toggle(b, m, p), ui::value(word, p)].spacing(14).align_y(Alignment::Center)
    };
    let idx = GAPS.iter().position(|g| *g == c.gaps).unwrap_or(2);
    let gaps = row![kit::segmented(&["0", "4", "8", "16"], idx, Msg::Gaps, p), ui::muted("px between windows", p),]
        .spacing(16)
        .align_y(Alignment::Center);
    ui::page(
        &s.msg,
        vec![
            ui::spec("Auto-tile", on(c.auto_tile, "new windows share the screen", Msg::AutoTile), p),
            ui::spec("Gaps", gaps, p),
            ui::spec("Focus", on(c.focus_follows_mouse, "focus follows the pointer", Msg::Focus), p),
            ui::spec("Dock", on(c.dock, "shown at the bottom", Msg::Dock), p),
        ],
        p,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let c: Cfg = serde_json::from_str(r#"{"gaps":4}"#).unwrap();
        assert_eq!(c, Cfg { gaps: 4, ..Cfg::default() });
        assert!(c.auto_tile && c.dock && c.focus_follows_mouse);
    }
}
