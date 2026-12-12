//! What the bar and quick settings show about the machine, and the switches behind them.
//! Everything here blocks briefly (a file, or a small command), so callers run it off the UI.

use crate::theme::Mode;
use trip::quiet::{self, Limited};
use trip::sysx;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The Wi-Fi network we're connected to.
    pub net: Option<String>,
    pub wifi_on: bool,
    /// Percent and muted.
    pub vol: Option<(u8, bool)>,
    pub bright: Option<u8>,
    pub bat: Option<u8>,
    pub bt_on: bool,
    pub mic_muted: bool,
    pub saver: bool,
    /// The model line: its name and whether it's ready.
    pub model: (String, bool),
}

/// Reads the status. The bar's numbers are always fresh; the switches in quick settings (each
/// a command of their own) only when `full`.
pub fn read(prev: &Status, full: bool) -> Status {
    let mut s = Status {
        net: sysx::wifi_status(),
        vol: sysx::volume(),
        bright: sysx::brightness(),
        bat: sysx::battery().map(|(p, ..)| p),
        ..prev.clone()
    };
    if full {
        s.wifi_on = sysx::wifi_device().is_some_and(|d| {
            quiet::command("iwctl")
                .args(["device", &d, "show"])
                .out()
                .is_ok_and(|o| parse_powered(&String::from_utf8_lossy(&o.stdout)))
        });
        s.bt_on = quiet::command("bluetoothctl")
            .arg("show")
            .out()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.trim() == "Powered: yes"));
        s.mic_muted = quiet::command("wpctl")
            .args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
            .out()
            .ok()
            .and_then(|o| sysx::parse_volume(&String::from_utf8_lossy(&o.stdout)))
            .is_some_and(|(_, muted)| muted);
        s.saver = sysx::power_profile().as_deref() == Some("power-saver");
        s.model = trip::models::model_label();
    }
    s
}

/// iwctl's `device wlan0 show` has a "Powered   on" row.
pub fn parse_powered(out: &str) -> bool {
    out.lines().any(|l| {
        let mut w = l.split_whitespace();
        w.next() == Some("Powered") && w.next() == Some("on")
    })
}

fn ok(mut c: std::process::Command) -> bool {
    c.out().is_ok_and(|o| o.status.success())
}

pub fn set_wifi(on: bool) -> bool {
    let Some(dev) = sysx::wifi_device() else { return false };
    let mut c = quiet::command("iwctl");
    c.args(["device", &dev, "set-property", "Powered", if on { "on" } else { "off" }]);
    ok(c)
}

pub fn set_bluetooth(on: bool) -> bool {
    let mut c = quiet::command("bluetoothctl");
    c.args(["power", if on { "on" } else { "off" }]);
    ok(c)
}

pub fn set_mic_mute(mute: bool) -> bool {
    let mut c = quiet::command("wpctl");
    c.args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", if mute { "1" } else { "0" }]);
    ok(c)
}

pub fn set_saver(on: bool) -> bool {
    sysx::set_power_profile(if on { "power-saver" } else { "balanced" })
}

/// Dark or light, the way Settings → Appearance saves it (other choices there are kept).
pub fn set_mode(mode: Mode) {
    let path = trip::paths::config_dir().join("appearance.json");
    let mut v: serde_json::Value =
        std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if !v.is_object() {
        v = serde_json::json!({});
    }
    v["mode"] = serde_json::to_value(mode).unwrap_or_default();
    v["auto"] = false.into();
    let _ = std::fs::create_dir_all(trip::paths::config_dir());
    if let Ok(s) = serde_json::to_string_pretty(&v) {
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

// ---- updates ----------------------------------------------------------------------------

/// How many packages `apk version -l '<'` lists as upgradable (it prints a header line first).
pub fn parse_updates(out: &str) -> usize {
    out.lines().filter(|l| l.contains(" < ")).count()
}

/// `None` when apk can't say (no network, no apk).
pub fn check_updates() -> Option<usize> {
    let o = quiet::command("apk").args(["version", "-l", "<"]).out_for(60).ok()?;
    o.status.success().then(|| parse_updates(&String::from_utf8_lossy(&o.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_upgradable_packages() {
        let out = "Installed:                                Available:\nmusl-1.2.5-r9                         < 1.2.5-r10\nbusybox-1.37.0-r18                    < 1.37.0-r19\n";
        assert_eq!(parse_updates(out), 2);
        assert_eq!(parse_updates("Installed:  Available:\n"), 0);
        assert_eq!(parse_updates(""), 0);
    }

    #[test]
    fn reads_wifi_power() {
        assert!(parse_powered("  Name      wlan0\n  Powered   on\n  Adapter   phy0\n"));
        assert!(!parse_powered("  Name      wlan0\n  Powered   off\n"));
        assert!(!parse_powered(""));
    }
}
