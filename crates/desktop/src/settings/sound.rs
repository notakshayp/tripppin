//! 04 Sound: output volume, mute and which output to use (through wpctl).

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::row;
use iced::{Alignment, Length, Task};
use trip::quiet::{self, Limited};
use trip::sysx;

#[derive(Clone, Debug, PartialEq)]
pub struct Sink {
    pub id: u32,
    pub name: String,
    pub default: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub volume: Option<(u8, bool)>,
    pub sinks: Vec<Sink>,
}

#[derive(Default)]
pub struct State {
    data: Data,
    loaded: bool,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    Volume(u8),
    Mute,
    Use(u32),
    Done(String),
}

/// The Sinks section of `wpctl status`.
pub fn parse_sinks(status: &str) -> Vec<Sink> {
    let mut out = Vec::new();
    let mut in_sinks = false;
    for l in status.lines() {
        let t = l.trim_start_matches(|c: char| "│├└─ \t".contains(c)).trim_end();
        if t.ends_with(':') {
            in_sinks = t == "Sinks:";
            continue;
        }
        if t.is_empty() {
            in_sinks = false;
        }
        if !in_sinks {
            continue;
        }
        let (default, rest) = match t.strip_prefix('*') {
            Some(r) => (true, r.trim_start()),
            None => (false, t),
        };
        let Some((id, name)) = rest.split_once(". ") else { continue };
        let Ok(id) = id.trim().parse() else { continue };
        let name = name.split(" [vol").next().unwrap_or(name).trim().to_string();
        out.push(Sink { id, name, default });
    }
    out
}

pub fn open() -> Task<Msg> {
    work(|| {
        let status = quiet::command("wpctl")
            .arg("status")
            .out()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        Data { volume: sysx::volume(), sinks: parse_sinks(&status) }
    })
    .map(Msg::Loaded)
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            s.data = d;
            s.loaded = true;
            Task::none()
        }
        Msg::Volume(pct) => {
            let muted = s.data.volume.is_some_and(|v| v.1);
            s.data.volume = Some((pct, muted));
            super::persist::save_volume(Some(pct), None, None);
            work(move || if sysx::set_volume(pct) { String::new() } else { "couldn't change the volume".into() })
                .map(Msg::Done)
        }
        Msg::Mute => {
            let now = s.data.volume.is_some_and(|v| v.1);
            if let Some(v) = &mut s.data.volume {
                v.1 = !now;
            }
            super::persist::save_volume(None, Some(!now), None);
            work(move || if sysx::set_mute(!now) { String::new() } else { "couldn't change mute".into() })
                .map(Msg::Done)
        }
        Msg::Use(id) => {
            let mut sink_name = None;
            for k in &mut s.data.sinks {
                k.default = k.id == id;
                if k.default {
                    sink_name = Some(k.name.clone());
                }
            }
            super::persist::save_volume(None, None, sink_name);
            work(move || {
                let ok = quiet::command("wpctl")
                    .args(["set-default", &id.to_string()])
                    .out()
                    .is_ok_and(|o| o.status.success());
                if ok { String::new() } else { "couldn't switch the output".into() }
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
    let Some((vol, muted)) = s.data.volume else {
        return ui::page(if s.loaded { "no sound server found (wpctl)" } else { "reading..." }, vec![], p);
    };
    let mute = row![kit::toggle(muted, Msg::Mute, p), ui::value(if muted { "muted" } else { "sound on" }, p)]
        .spacing(14)
        .align_y(Alignment::Center);
    let lines = s
        .data
        .sinks
        .iter()
        .map(|k| {
            ui::line(vec![
                ui::cell(ui::name(&k.name, "", p), Length::Fill),
                ui::cell(ui::status(k.default, if k.default { "in use" } else { "" }, p), 110),
                kit::key(
                    "Use",
                    if k.default { Key::Solid } else { Key::Ghost },
                    (!k.default).then_some(Msg::Use(k.id)),
                    p,
                ),
            ])
        })
        .collect();
    ui::page(
        &s.msg,
        vec![
            ui::spec("Output volume", ui::fader(vol, Msg::Volume, if muted { p.dim } else { p.signal }, p), p),
            ui::spec("Mute", mute, p),
            ui::spec(
                "Output",
                if s.data.sinks.is_empty() { ui::muted("no outputs listed", p) } else { ui::table(lines, p) },
                p,
            ),
        ],
        p,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wpctl_sinks() {
        let out = "PipeWire 'pipewire-0'\nAudio\n ├─ Devices:\n │      46. Built-in Audio   [alsa]\n │\n ├─ Sinks:\n │  *   47. Analog Stereo   [vol: 0.40]\n │      48. HDMI / DisplayPort   [vol: 1.00]\n │\n ├─ Sink endpoints:\n │\nVideo\n";
        let s = parse_sinks(out);
        assert_eq!(
            s,
            vec![
                Sink { id: 47, name: "Analog Stereo".into(), default: true },
                Sink { id: 48, name: "HDMI / DisplayPort".into(), default: false },
            ]
        );
    }
}
