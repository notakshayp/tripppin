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
    #[serde(default)]
    pub manual_split: bool,
    #[serde(default)]
    pub snap: Snap,

    #[serde(default = "gap")]
    pub gaps: u32,
    #[serde(default = "yes")]
    pub focus_follows_mouse: bool,
    #[serde(default)]
    pub dock: bool,
    /// Screen scale (Display page).
    #[serde(default = "one")]
    pub scale: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Snap {
    Precise,
    #[default]
    Balanced,
    Wide,
}
impl Snap {
    pub fn center_radius(self) -> f32 {
        match self {
            Self::Precise => 0.34,
            Self::Balanced => 0.25,
            Self::Wide => 0.16,
        }
    }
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
        Cfg {
            auto_tile: true,
            manual_split: false,
            snap: Snap::default(),
            gaps: 8,
            focus_follows_mouse: true,
            dock: false,
            scale: 1.0,
        }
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
    Placement(usize),
    Snap(usize),
    Gaps(usize),
    Focus,
    Dock,
    Applied(String),
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    let mut apply: Option<(&'static str, String)> = None;
    match m {
        Msg::Snap(i) => {
            s.cfg.snap = [Snap::Precise, Snap::Balanced, Snap::Wide][i.min(2)];
            s.cfg.save();
            s.msg = "Applies on the next drag".into();
            return Task::none();
        }
        Msg::Placement(i) => {
            s.cfg.auto_tile = i != 2;
            s.cfg.manual_split = i == 1;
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
    let on = |b: bool, label: &'static str, m: Msg| {
        row![
            kit::toggle(b, m, p),
            iced::widget::text(label).font(crate::theme::ui()).size(crate::theme::T_BODY).color(p.text)
        ]
        .spacing(14)
        .align_y(Alignment::Center)
    };
    let mode = if !c.auto_tile {
        2
    } else if c.manual_split {
        1
    } else {
        0
    };
    let placement = iced::widget::column![
        kit::segmented(&["Auto", "Manual", "Float"], mode, Msg::Placement, p),
        ui::muted(
            [
                "Extra windows move to the next desktop when space runs out.",
                "Point near the edge to split there. Keep all tiles on this desktop.",
                "New windows float. Use Super + T to tile a window."
            ][mode],
            p
        )
    ]
    .spacing(8);
    let snap = iced::widget::column![
        kit::segmented(&["Precise", "Balanced", "Wide"], c.snap as usize, Msg::Snap, p),
        ui::muted("Drag the window grip to an edge to split, or to the centre to swap.", p)
    ]
    .spacing(8);
    let idx = GAPS.iter().position(|g| *g == c.gaps).unwrap_or(2);
    let gaps = row![kit::segmented(&["0", "4", "8", "16"], idx, Msg::Gaps, p), ui::muted("px between windows", p),]
        .spacing(16)
        .align_y(Alignment::Center);
    ui::page(
        &s.msg,
        vec![
            ui::spec("New windows", placement, p),
            ui::spec("Snap zones", snap, p),
            ui::spec("Gaps", gaps, p),
            ui::spec("Focus follows pointer", on(c.focus_follows_mouse, "Move pointer to focus", Msg::Focus), p),
            ui::spec("Desktop dock", on(c.dock, "Show at the bottom of the screen", Msg::Dock), p),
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
        assert!(c.auto_tile && !c.dock && c.focus_follows_mouse);
    }
}
