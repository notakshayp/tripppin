//! 02 Bluetooth: power, scan, devices, connect and disconnect (through bluetoothctl).

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::row;
use iced::{Alignment, Length, Task};
use trip::quiet::{self, Limited};

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub powered: Option<bool>,
    pub devices: Vec<Device>,
}

#[derive(Default)]
pub struct State {
    data: Data,
    loaded: bool,
    busy: bool,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    Scan,
    Toggle,
    Connect(String),
    Disconnect(String),
    Remove(String),
    Done(String),
}

/// `bluetoothctl show`: the Powered line.
pub fn parse_powered(out: &str) -> Option<bool> {
    out.lines().find_map(|l| l.trim().strip_prefix("Powered:").map(|v| v.trim() == "yes"))
}

/// `bluetoothctl devices`: "Device AA:BB:CC:DD:EE:FF Name".
pub fn parse_devices(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("Device ")?;
            let (mac, name) = rest.split_once(' ').unwrap_or((rest, ""));
            (mac.matches(':').count() == 5).then(|| (mac.to_string(), name.trim().to_string()))
        })
        .collect()
}

/// `bluetoothctl info MAC`: (paired, connected).
pub fn parse_info(out: &str) -> (bool, bool) {
    let yes = |k: &str| out.lines().any(|l| l.trim().strip_prefix(k).is_some_and(|v| v.trim() == "yes"));
    (yes("Paired:"), yes("Connected:"))
}

fn ctl(args: &[&str], secs: u64) -> Result<String, String> {
    match quiet::command("bluetoothctl").args(args).out_for(secs) {
        Ok(o) => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
        Err(_) => Err("bluetoothctl isn't available here".into()),
    }
}

fn load(scan: bool) -> Data {
    let powered = ctl(&["show"], 5).ok().and_then(|o| parse_powered(&o));
    if powered != Some(true) {
        return Data { powered, devices: Vec::new() };
    }
    if scan {
        let _ = ctl(&["--timeout", "6", "scan", "on"], 12);
    }
    let mut devices: Vec<Device> = parse_devices(&ctl(&["devices"], 5).unwrap_or_default())
        .into_iter()
        .take(24)
        .map(|(mac, name)| {
            let (paired, connected) = parse_info(&ctl(&["info", &mac], 5).unwrap_or_default());
            Device { name: if name.is_empty() { mac.clone() } else { name }, mac, paired, connected }
        })
        .collect();
    devices.sort_by_key(|d| (!d.connected, !d.paired));
    Data { powered, devices }
}

pub fn open() -> Task<Msg> {
    work(|| load(false)).map(Msg::Loaded)
}

fn act(s: &mut State, f: impl FnOnce() -> String + Send + 'static) -> Task<Msg> {
    s.busy = true;
    work(f).map(Msg::Done)
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            s.data = d;
            s.loaded = true;
            s.busy = false;
            Task::none()
        }
        Msg::Scan => {
            s.busy = true;
            s.msg = "scanning for six seconds".into();
            work(|| load(true)).map(Msg::Loaded)
        }
        Msg::Toggle => {
            let on = s.data.powered != Some(true);
            act(s, move || match ctl(&["power", if on { "on" } else { "off" }], 8) {
                Ok(o) if o.contains("succeeded") => {
                    super::persist::save_bluetooth(on);
                    String::new()
                }
                Ok(o) => ui::one_line(&o),
                Err(e) => e,
            })
        }
        Msg::Connect(mac) => {
            let paired = s.data.devices.iter().any(|d| d.mac == mac && d.paired);
            act(s, move || {
                if !paired {
                    let _ = ctl(&["pair", &mac], 25);
                    let _ = ctl(&["trust", &mac], 5);
                }
                match ctl(&["connect", &mac], 20) {
                    Ok(o) if o.contains("successful") => "connected".into(),
                    Ok(o) => format!("couldn't connect: {}", ui::one_line(&o)),
                    Err(e) => e,
                }
            })
        }
        Msg::Disconnect(mac) => act(s, move || match ctl(&["disconnect", &mac], 10) {
            Ok(_) => "disconnected".into(),
            Err(e) => e,
        }),
        Msg::Remove(mac) => act(s, move || match ctl(&["remove", &mac], 10) {
            Ok(_) => "removed".into(),
            Err(e) => e,
        }),
        Msg::Done(text) => {
            s.msg = text;
            open()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let d = &s.data;
    if s.loaded && d.powered.is_none() {
        return ui::page("bluetooth isn't available on this machine", vec![], p);
    }
    let on = d.powered == Some(true);
    let power = row![
        kit::toggle(on, Msg::Toggle, p),
        ui::value(if on { "on" } else { "off" }, p),
        if s.busy { ui::muted("working...", p) } else { kit::key("Scan", Key::Ghost, on.then_some(Msg::Scan), p) },
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    let mut rows = vec![ui::spec("Bluetooth", power, p)];

    let mut list = Vec::new();
    for dev in &d.devices {
        let state = if dev.connected {
            "connected"
        } else if dev.paired {
            "paired"
        } else {
            "nearby"
        };
        let main = if dev.connected {
            kit::key("Disconnect", Key::Ghost, Some(Msg::Disconnect(dev.mac.clone())), p)
        } else {
            kit::key("Connect", Key::Ghost, Some(Msg::Connect(dev.mac.clone())), p)
        };
        let mut cells = vec![
            ui::cell(ui::name(&dev.name, &dev.mac, p), Length::Fill),
            ui::cell(ui::status(dev.connected, state, p), 130),
            main,
        ];
        if dev.paired {
            cells.push(kit::key("Forget", Key::Ghost, Some(Msg::Remove(dev.mac.clone())), p));
        }
        list.push(ui::line(cells));
    }
    let devices: El<'_, Msg> = if list.is_empty() {
        ui::muted(
            if !s.loaded {
                "looking..."
            } else if on {
                "no devices yet · press scan"
            } else {
                "bluetooth is off"
            },
            p,
        )
    } else {
        ui::table(list, p)
    };
    rows.push(ui::spec("Devices", devices, p));
    ui::page(&s.msg, rows, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bluetoothctl() {
        assert_eq!(parse_powered("Controller AA\n\tPowered: yes\n\tPairable: yes"), Some(true));
        assert_eq!(parse_powered("\tPowered: no"), Some(false));
        assert_eq!(parse_powered("No default controller available"), None);
        let d = parse_devices("Device 00:11:22:33:44:55 Magic Keyboard\nDevice AA:BB:CC:DD:EE:FF \nnoise\n");
        assert_eq!(d[0], ("00:11:22:33:44:55".to_string(), "Magic Keyboard".to_string()));
        assert_eq!(d.len(), 2);
        assert_eq!(parse_info("\tName: x\n\tPaired: yes\n\tConnected: no"), (true, false));
    }
}
