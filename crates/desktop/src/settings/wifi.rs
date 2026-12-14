//! 01 Wi-Fi: on or off, the network you're on, the others around, and a password row.

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::{column, row};
use iced::{Alignment, Length, Task};
use trip::quiet::{self, Limited};
use trip::sysx::{self, Network};

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub adapter: bool,
    pub powered: Option<bool>,
    pub nets: Vec<Network>,
    pub current: Option<String>,
}

#[derive(Default)]
pub struct State {
    data: Data,
    loaded: bool,
    busy: bool,
    pw_for: Option<String>,
    pw: String,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    Rescan,
    Toggle,
    Connect(String),
    Pw(String),
    Join,
    Cancel,
    Forget(String),
    Done(String),
}

/// `iwctl device wlan0 show`: the Powered line.
pub fn parse_powered(out: &str) -> Option<bool> {
    sysx::strip_ansi(out)
        .lines()
        .find(|l| l.trim_start().starts_with("Powered"))
        .map(|l| l.trim_start().trim_start_matches("Powered").trim() == "on")
}

fn load() -> Data {
    let Some(dev) = sysx::wifi_device() else { return Data::default() };
    let powered = quiet::command("iwctl")
        .args(["device", &dev, "show"])
        .out()
        .ok()
        .and_then(|o| parse_powered(&String::from_utf8_lossy(&o.stdout)));
    let nets = if powered == Some(false) { Vec::new() } else { sysx::wifi_networks() };
    Data { adapter: true, powered, nets, current: sysx::wifi_status() }
}

pub fn open() -> Task<Msg> {
    work(load).map(Msg::Loaded)
}

fn connect(s: &mut State, name: String, pw: Option<String>) -> Task<Msg> {
    s.busy = true;
    s.msg = format!("connecting to {name}");
    work(move || match sysx::wifi_connect(&name, pw.as_deref()) {
        Ok(()) => format!("connected to {name}"),
        Err(e) => format!("couldn't connect: {}", ui::one_line(&e)),
    })
    .map(Msg::Done)
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            s.data = d;
            s.loaded = true;
            s.busy = false;
            Task::none()
        }
        Msg::Rescan => {
            s.busy = true;
            s.msg.clear();
            open()
        }
        Msg::Toggle => {
            let on = s.data.powered != Some(true);
            s.busy = true;
            work(move || match sysx::wifi_device() {
                Some(dev) => {
                    let ok = quiet::command("iwctl")
                        .args(["device", &dev, "set-property", "Powered", if on { "on" } else { "off" }])
                        .out()
                        .is_ok_and(|o| o.status.success());
                    if ok { String::new() } else { "couldn't switch Wi-Fi (is iwd running?)".into() }
                }
                None => "no Wi-Fi adapter found".into(),
            })
            .map(Msg::Done)
        }
        Msg::Connect(name) => {
            if s.data.nets.iter().any(|n| n.name == name && n.secured) {
                s.pw_for = Some(name);
                s.pw.clear();
                Task::none()
            } else {
                connect(s, name, None)
            }
        }
        Msg::Pw(t) => {
            s.pw = t;
            Task::none()
        }
        Msg::Join => match s.pw_for.take() {
            Some(name) => {
                let pw = std::mem::take(&mut s.pw);
                connect(s, name, Some(pw))
            }
            None => Task::none(),
        },
        Msg::Cancel => {
            s.pw_for = None;
            Task::none()
        }
        Msg::Forget(name) => {
            s.busy = true;
            work(
                move || {
                    if sysx::wifi_forget(&name) { format!("forgot {name}") } else { format!("couldn't forget {name}") }
                },
            )
            .map(Msg::Done)
        }
        Msg::Done(text) => {
            s.msg = text;
            open()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let d = &s.data;
    if s.loaded && !d.adapter {
        return ui::page("no wi-fi adapter found on this machine", vec![], p);
    }
    let on = d.powered != Some(false);
    let power = row![
        kit::toggle(on, Msg::Toggle, p),
        ui::value(if on { "on" } else { "off" }, p),
        if s.busy { ui::muted("working...", p) } else { kit::key("Rescan", Key::Ghost, Some(Msg::Rescan), p) },
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    let mut rows = vec![ui::spec("Wi-Fi", power, p)];

    let here: El<'_, Msg> = match &d.current {
        Some(c) => {
            let bars = d.nets.iter().find(|n| n.connected).map_or(4, |n| n.bars);
            let name =
                ui::cell(ui::name(&kit::ellipsize(c, if kit::stacked() { 22 } else { 34 }), "", p), Length::Fill);
            let signal = ui::cell(kit::cells(4, usize::from(bars), p.spark, p), 70);
            let forget = kit::key("Forget", Key::Ghost, Some(Msg::Forget(c.clone())), p);
            if kit::stacked() {
                column![name, ui::line(vec![signal, forget])].spacing(8).width(Length::Fill).into()
            } else {
                ui::line(vec![name, signal, forget])
            }
        }
        None => ui::muted(if s.loaded { "not connected" } else { "looking..." }, p),
    };
    rows.push(ui::spec("Connected", here, p));

    let mut list = Vec::new();
    for n in d.nets.iter().filter(|n| !n.connected) {
        let name =
            ui::cell(ui::name(&kit::ellipsize(&n.name, if kit::stacked() { 22 } else { 34 }), "", p), Length::Fill);
        let secured = ui::cell(ui::muted(if n.secured { "secured" } else { "open" }, p), 90);
        let signal = ui::cell(kit::cells(4, usize::from(n.bars), p.muted, p), 70);
        let connect = kit::key("Connect", Key::Ghost, Some(Msg::Connect(n.name.clone())), p);
        list.push(if kit::stacked() {
            column![name, ui::line(vec![secured, signal, connect])].spacing(8).width(Length::Fill).into()
        } else {
            ui::line(vec![name, secured, signal, connect])
        });
        if s.pw_for.as_deref() == Some(n.name.as_str()) {
            list.push(ui::line(vec![
                ui::muted("password", p),
                ui::field("network password", &s.pw, true, Msg::Pw, Some(Msg::Join), p),
                kit::key("Join", Key::Signal, Some(Msg::Join), p),
                kit::key("Cancel", Key::Ghost, Some(Msg::Cancel), p),
            ]));
        }
    }
    let nets: El<'_, Msg> = if list.is_empty() {
        ui::muted(
            if !s.loaded {
                "scanning..."
            } else if on {
                "none found"
            } else {
                "wi-fi is off"
            },
            p,
        )
    } else {
        column![ui::table(list, p)].into()
    };
    rows.push(ui::spec("Networks", nets, p));
    ui::page(&s.msg, rows, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_powered_line() {
        assert_eq!(parse_powered("  Name      wlan0\n  Powered   on\n  Adapter  phy0"), Some(true));
        assert_eq!(parse_powered("\x1b[0m  Powered   off\n"), Some(false));
        assert_eq!(parse_powered("nothing"), None);
    }
}
