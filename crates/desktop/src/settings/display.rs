//! 03 Display: brightness and screen scale.

use super::persist::{self, Screens};
use super::ui::{self, work};
use super::windows::Cfg;
use crate::kit::{self, El};
use crate::theme::Palette;
use iced::widget::row;
use iced::{Alignment, Task};
use trip::quiet::{self, Limited};
use trip::sysx;

const SCALES: [(&str, f32); 4] = [("100%", 1.0), ("125%", 1.25), ("150%", 1.5), ("200%", 2.0)];

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub width: u64,
    pub height: u64,
    pub hz: f64,
    pub scale: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub brightness: Option<u8>,
    pub monitors: Vec<Monitor>,
}

#[derive(Default)]
pub struct State {
    data: Data,
    loaded: bool,
    scale: f32,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    Brightness(u8),
    Scale(usize),
    Done(String),
}

/// `hyprctl monitors -j`.
pub fn parse_monitors(json: &str) -> Vec<Monitor> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    Some(Monitor {
                        name: m["name"].as_str()?.to_string(),
                        width: m["width"].as_u64()?,
                        height: m["height"].as_u64()?,
                        hz: m["refreshRate"].as_f64().unwrap_or(0.0),
                        scale: m["scale"].as_f64().unwrap_or(1.0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn open() -> Task<Msg> {
    work(|| {
        let json = quiet::command("hyprctl")
            .args(["monitors", "-j"])
            .out()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        Data { brightness: sysx::brightness(), monitors: parse_monitors(&json) }
    })
    .map(Msg::Loaded)
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            s.scale = d.monitors.first().map_or(Cfg::load().scale, |m| m.scale as f32);
            s.data = d;
            s.loaded = true;
            Task::none()
        }
        Msg::Brightness(pct) => {
            let pct = pct.max(1);
            s.data.brightness = Some(pct);
            work(
                move || if sysx::set_brightness(pct) { String::new() } else { "couldn't change the brightness".into() },
            )
            .map(Msg::Done)
        }
        Msg::Scale(i) => {
            let v = SCALES[i].1;
            s.scale = v;
            let mut cfg = Cfg::load();
            cfg.scale = v;
            cfg.save();
            // Saved per output, so it is the same after a restart.
            let names: Vec<String> = s.data.monitors.iter().map(|m| m.name.clone()).collect();
            let mut screens = Screens::load();
            screens.set_scale(names.iter().map(String::as_str), f64::from(v));
            screens.save();
            persist::write();
            work(move || {
                if names.is_empty() {
                    return "saved; it applies when the Tripppin desktop session runs".to_string();
                }
                let mut out = "scale saved and applied".to_string();
                for n in &names {
                    let mode = screens.monitors.get(n).and_then(|m| m.mode.clone()).unwrap_or("preferred".into());
                    if let Err(e) = ui::hypr("monitor", &format!("{n},{mode},auto,{v}")) {
                        out = e;
                    }
                }
                out
            })
            .map(Msg::Done)
        }
        Msg::Done(t) => {
            s.msg = t;
            Task::none()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let bright: El<'_, Msg> = match s.data.brightness {
        Some(b) => ui::fader(b, Msg::Brightness, p.signal, p),
        None => ui::muted(if s.loaded { "no adjustable screen found" } else { "reading..." }, p),
    };
    let cur = SCALES.iter().position(|(_, v)| (v - s.scale).abs() < 0.01).unwrap_or(0);
    let scale =
        row![kit::segmented(&SCALES.map(|x| x.0), cur, Msg::Scale, p), ui::muted("bigger text and controls", p),]
            .spacing(16)
            .align_y(Alignment::Center);
    let mut rows = vec![ui::spec("Brightness", bright, p), ui::spec("Scale", scale, p)];
    let screens: El<'_, Msg> = if s.data.monitors.is_empty() {
        ui::muted(if s.loaded { "needs the Tripppin desktop session" } else { "reading..." }, p)
    } else {
        let lines = s
            .data
            .monitors
            .iter()
            .map(|m| {
                ui::line(vec![
                    ui::value(&m.name, p),
                    ui::muted(
                        format!("{} × {} · {:.0} hz · {}%", m.width, m.height, m.hz, (m.scale * 100.0).round()),
                        p,
                    ),
                ])
            })
            .collect();
        ui::table(lines, p)
    };
    rows.push(ui::spec("Screens", screens, p));
    ui::page(&s.msg, rows, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hyprctl_monitors() {
        let m = parse_monitors(r#"[{"name":"eDP-1","width":2560,"height":1600,"refreshRate":60.0,"scale":1.25}]"#);
        assert_eq!(m, vec![Monitor { name: "eDP-1".into(), width: 2560, height: 1600, hz: 60.0, scale: 1.25 }]);
        assert!(parse_monitors("not json").is_empty());
    }
}
