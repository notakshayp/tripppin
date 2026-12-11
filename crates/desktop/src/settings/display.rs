//! 03 Display: brightness, resolution and screen scale.

use super::persist::{self, Screens};
use super::ui::{self, work};
use super::windows::Cfg;
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::row;
use iced::{Alignment, Task};
use trip::quiet::{self, Limited};
use trip::sysx;

const SAVER_LABELS: [&str; 5] = ["Off", "2 min", "5 min", "10 min", "15 min"];
const LOCK_LABELS: [&str; 5] = ["Off", "5 min", "10 min", "15 min", "30 min"];
const SCALES: [(&str, f32); 4] = [("100%", 1.0), ("125%", 1.25), ("150%", 1.5), ("200%", 2.0)];

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub width: u64,
    pub height: u64,
    pub hz: f64,
    pub scale: f64,
    pub available_modes: Vec<String>,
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
    modes: Vec<String>,
    msg: String,
    idle: Option<trip::idle::Idle>,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    Brightness(u8),
    Scale(usize),
    Mode(usize),
    AppliedMode(Data, String),
    Saver(usize),
    LockAfter(usize),
    Done(String),
}

/// `hyprctl monitors -j`.
pub fn parse_monitors(json: &str) -> Vec<Monitor> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    let mut modes = Vec::new();
                    if let Some(arr) = m["availableModes"].as_array() {
                        for item in arr {
                            if let Some(s) = item.as_str()
                                && !modes.iter().any(|existing| existing == s)
                            {
                                modes.push(s.to_string());
                            }
                        }
                    }
                    Some(Monitor {
                        name: m["name"].as_str()?.to_string(),
                        width: m["width"].as_u64()?,
                        height: m["height"].as_u64()?,
                        hz: m["refreshRate"].as_f64().unwrap_or(0.0),
                        scale: m["scale"].as_f64().unwrap_or(1.0),
                        available_modes: modes,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_mode_parts(mode: &str) -> Option<(u64, u64, f64)> {
    let (res, rest) = mode.split_once('@')?;
    let (w, h) = res.split_once('x')?;
    let hz = rest.trim_end_matches("Hz").trim_end_matches("hz").parse::<f64>().ok()?;
    Some((w.parse().ok()?, h.parse().ok()?, hz))
}

/// Formats `1920x1080@60.01Hz` as `1920×1080 · 60 Hz`.
pub fn format_mode(mode: &str) -> String {
    match parse_mode_parts(mode) {
        Some((w, h, hz)) => format!("{w}×{h} · {:.0} Hz", hz.round()),
        None => mode.to_string(),
    }
}

/// True when `mode` matches the monitor's current width, height and refresh rate.
pub fn matches_mode(m: &Monitor, mode: &str) -> bool {
    parse_mode_parts(mode).is_some_and(|(w, h, hz)| m.width == w && m.height == h && (m.hz - hz).abs() < 1.0)
}

/// Picks up to 8 distinct resolution/refresh presets from `m.available_modes`.
pub fn mode_choices(m: &Monitor) -> Vec<String> {
    let mut out = Vec::new();
    let native = m.available_modes.first().and_then(|s| parse_mode_parts(s)).map(|(w, h, _)| (w, h));
    for mode in &m.available_modes {
        let Some((w, h, _)) = parse_mode_parts(mode) else { continue };
        let is_native = native == Some((w, h));
        let seen_res = out
            .iter()
            .any(|existing: &String| parse_mode_parts(existing).is_some_and(|(ew, eh, _)| ew == w && eh == h));
        if is_native || !seen_res {
            out.push(mode.clone());
            if out.len() >= 8 {
                break;
            }
        }
    }
    if let Some(cur) = m.available_modes.iter().find(|mode| matches_mode(m, mode))
        && !out.iter().any(|existing| existing == cur)
    {
        out.push(cur.clone());
    }
    out
}

fn read_data() -> Data {
    let json = quiet::command("hyprctl")
        .args(["monitors", "-j"])
        .out()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    Data { brightness: sysx::brightness(), monitors: parse_monitors(&json) }
}

pub fn open() -> Task<Msg> {
    work(read_data).map(Msg::Loaded)
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            s.scale = d.monitors.first().map_or(Cfg::load().scale, |m| m.scale as f32);
            s.modes = d.monitors.first().map(mode_choices).unwrap_or_default();
            s.data = d;
            s.loaded = true;
            Task::none()
        }
        Msg::Brightness(pct) => {
            let pct = pct.max(1);
            s.data.brightness = Some(pct);
            persist::save_brightness(pct);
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
                    return (Data::default(), "saved; it applies when the Tripppin desktop session runs".to_string());
                }
                let mut out = "scale saved and applied".to_string();
                for n in &names {
                    let mode = screens.monitors.get(n).and_then(|m| m.mode.clone()).unwrap_or("preferred".into());
                    if let Err(e) = ui::hypr("monitor", &format!("{n},{mode},auto,{v}")) {
                        out = e;
                    }
                }
                (read_data(), out)
            })
            .map(|(d, t)| Msg::AppliedMode(d, t))
        }
        Msg::Mode(i) => {
            let Some(mode) = s.modes.get(i).cloned() else { return Task::none() };
            let names: Vec<String> = s.data.monitors.iter().map(|m| m.name.clone()).collect();
            let scale = s.scale;
            let mut screens = Screens::load();
            screens.set_mode(names.iter().map(String::as_str), &mode, f64::from(scale));
            screens.save();
            persist::write();
            work(move || {
                if names.is_empty() {
                    return (Data::default(), "saved; it applies when the Tripppin desktop session runs".to_string());
                }
                let mut out = "resolution saved and applied".to_string();
                for n in &names {
                    let sc = screens.monitors.get(n).map_or(f64::from(scale), |m| m.scale);
                    if let Err(e) = ui::hypr("monitor", &format!("{n},{mode},auto,{sc}")) {
                        out = e;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(120));
                (read_data(), out)
            })
            .map(|(d, t)| Msg::AppliedMode(d, t))
        }
        Msg::AppliedMode(d, t) => {
            if !d.monitors.is_empty() {
                s.scale = d.monitors.first().map_or(s.scale, |m| m.scale as f32);
                s.modes = d.monitors.first().map(mode_choices).unwrap_or_else(|| s.modes.clone());
                s.data = d;
            }
            s.msg = t;
            Task::none()
        }
        Msg::Saver(i) => {
            let mut v = s.idle.unwrap_or_else(trip::idle::load);
            v.screensaver = trip::idle::SAVER_CHOICES[i];
            s.idle = Some(v);
            work(move || {
                trip::idle::save(v);
                trip::idle::restart();
                String::new()
            })
            .map(Msg::Done)
        }
        Msg::LockAfter(i) => {
            let mut v = s.idle.unwrap_or_else(trip::idle::load);
            v.lock = trip::idle::LOCK_CHOICES[i];
            s.idle = Some(v);
            work(move || {
                trip::idle::save(v);
                trip::idle::restart();
                String::new()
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
    if !s.modes.is_empty()
        && let Some(first) = s.data.monitors.first()
    {
        let mut modes = row![].spacing(8);
        for (i, mode) in s.modes.iter().enumerate() {
            let active = matches_mode(first, mode);
            modes = modes.push(kit::key(
                format_mode(mode),
                if active { Key::Solid } else { Key::Ghost },
                Some(Msg::Mode(i)),
                p,
            ));
        }
        rows.push(ui::spec("Resolution", modes.wrap(), p));
    }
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
    let idle = s.idle.unwrap_or_else(trip::idle::load);
    let pos = |c: &[u32], v: u32| c.iter().position(|x| *x == v).unwrap_or(0);
    let saver = row![
        kit::segmented(&SAVER_LABELS, pos(&trip::idle::SAVER_CHOICES, idle.screensaver), Msg::Saver, p),
        ui::muted("the logo plays when you stop using the computer", p),
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    let lock = row![
        kit::segmented(&LOCK_LABELS, pos(&trip::idle::LOCK_CHOICES, idle.lock), Msg::LockAfter, p),
        ui::muted("asks for your password; also before sleep", p),
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    rows.push(ui::spec("Screensaver after", saver, p));
    rows.push(ui::spec("Lock after", lock, p));
    ui::page(&s.msg, rows, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hyprctl_monitors() {
        let m = parse_monitors(
            r#"[{"name":"eDP-1","width":2560,"height":1600,"refreshRate":60.0,"scale":1.25,"availableModes":["2560x1600@60.00Hz","1920x1200@60.00Hz","1920x1200@60.00Hz"]}]"#,
        );
        assert_eq!(
            m,
            vec![Monitor {
                name: "eDP-1".into(),
                width: 2560,
                height: 1600,
                hz: 60.0,
                scale: 1.25,
                available_modes: vec!["2560x1600@60.00Hz".into(), "1920x1200@60.00Hz".into()],
            }]
        );
        assert_eq!(format_mode("1920x1080@60.01Hz"), "1920×1080 · 60 Hz");
        assert!(matches_mode(&m[0], "2560x1600@60.00Hz"));
        assert!(parse_monitors("not json").is_empty());
    }
}
