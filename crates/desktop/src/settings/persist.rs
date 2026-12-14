//! Makes Settings stick: everything a page applies to the running desktop is also written to
//! `~/.config/tripppin/settings.conf`, a generated Hyprland file the system config sources
//! (before the person's own `hyprland.conf`). The JSON files the pages read stay the source;
//! this file is rebuilt from them after every change.

use super::sound;
use super::windows::Cfg;
use crate::theme::SIGNALS;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use trip::quiet::{self, Limited};
use trip::sysx;

/// One screen's saved choice.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Screen {
    pub scale: f64,
    /// `WIDTHxHEIGHT@HZ`; `None` keeps the screen's preferred mode.
    #[serde(default)]
    pub mode: Option<String>,
}

/// `display.json`: the saved screens by output name.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Screens {
    #[serde(default)]
    pub monitors: BTreeMap<String, Screen>,
}

impl Screens {
    fn path() -> PathBuf {
        trip::paths::config_dir().join("display.json")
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
    /// Sets the scale of these outputs, keeping any mode already chosen.
    pub fn set_scale<'a>(&mut self, names: impl IntoIterator<Item = &'a str>, scale: f64) {
        for n in names {
            self.monitors.entry(n.to_string()).and_modify(|m| m.scale = scale).or_insert(Screen { scale, mode: None });
        }
    }

    pub fn set_mode<'a>(&mut self, names: impl IntoIterator<Item = &'a str>, mode: &str, fallback_scale: f64) {
        for n in names {
            self.monitors
                .entry(n.to_string())
                .and_modify(|m| m.mode = Some(mode.to_string()))
                .or_insert(Screen { scale: fallback_scale, mode: Some(mode.to_string()) });
        }
    }
}

/// Keyboard and pointer, as saved. `None` leaves the system default alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
    pub layout: Option<String>,
    pub variant: Option<String>,
    pub natural_scroll: Option<bool>,
    /// 0 to 100.
    pub speed: Option<u8>,
}

/// Everything settings.conf is made from.
#[derive(Clone, Debug, PartialEq)]
pub struct Conf {
    pub screens: Screens,
    pub keys: Keys,
    pub desk: Cfg,
    pub signal: usize,
    pub motion: usize,
}

/// A value that can't break the config line.
fn clean(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:@+".contains(c))
}

/// The Hyprland text for these settings.
pub fn render(c: &Conf) -> String {
    let mut o = String::from(
        "# Written by Tripppin Settings; changes made there are rewritten here.\n# Put your own additions in hyprland.conf next to this file.\n\n",
    );
    for (name, m) in &c.screens.monitors {
        if !clean(name) || !m.scale.is_finite() || m.scale <= 0.0 {
            continue;
        }
        let mode = m.mode.as_deref().filter(|x| clean(x)).unwrap_or("preferred");
        o.push_str(&format!("monitor = {name}, {mode}, auto, {}\n", m.scale));
    }
    let gaps = c.desk.gaps;
    let sig = SIGNALS[c.signal.min(SIGNALS.len() - 1)].1;
    o.push_str(&format!(
        "\ngeneral {{\n    gaps_in = {}\n    gaps_out = {gaps}\n    col.active_border = rgb({sig:06x})\n}}\n",
        gaps / 2
    ));
    if c.motion == 2 {
        o.push_str("\nanimations {\n    enabled = false\n}\n");
    } else if c.motion == 1 {
        o.push_str(
            "\nanimations {\n    enabled = true\n    animation = windowsIn, 1, 1.6, settle, popin 94%\n    animation = windowsOut, 1, 1.4, out, popin 96%\n    animation = windowsMove, 1, 1.6, settle\n    animation = border, 1, 1.6, settle\n    animation = layersIn, 1, 1.6, settle, slide\n    animation = layersOut, 1, 1.4, out, slide\n    animation = workspaces, 1, 1.8, settle, slide\n}\n",
        );
    }
    o.push_str("\ninput {\n");
    if let Some(l) = c.keys.layout.as_deref().filter(|l| clean(l)) {
        o.push_str(&format!("    kb_layout = {l}\n"));
        // A variant belongs to one layout; saved with the layout, empty otherwise.
        o.push_str(&format!("    kb_variant = {}\n", c.keys.variant.as_deref().filter(|v| clean(v)).unwrap_or("")));
    }
    o.push_str(&format!("    follow_mouse = {}\n", u8::from(c.desk.focus_follows_mouse)));
    if let Some(s) = c.keys.speed {
        o.push_str(&format!("    sensitivity = {:.2}\n", super::input::sensitivity(s)));
    }
    if let Some(n) = c.keys.natural_scroll {
        o.push_str(&format!("    touchpad {{\n        natural_scroll = {n}\n    }}\n"));
    }
    o.push_str("}\n");
    if c.desk.auto_tile && c.desk.manual_split {
        o.push_str("\ndwindle {\n    force_split = 0\n    smart_split = true\n}\n");
    }
    if !c.desk.auto_tile {
        o.push_str("\n# Auto-tile is off: windows open floating.\nwindowrule = float on, match:class .*\n");
    }
    o
}

pub fn path() -> PathBuf {
    trip::paths::config_dir().join("settings.conf")
}

fn current() -> Conf {
    let look = super::Appearance::load();
    Conf {
        screens: Screens::load(),
        keys: super::input::saved(),
        desk: Cfg::load(),
        signal: look.signal,
        motion: look.motion,
    }
}

/// Rebuilds settings.conf from the saved settings (atomically).
pub fn write() {
    let text = render(&current());
    let p = path();
    let _ = std::fs::create_dir_all(trip::paths::config_dir());
    if std::fs::read_to_string(&p).is_ok_and(|old| old == text) {
        return;
    }
    let tmp = p.with_extension("conf.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

/// At session start: ensure settings.conf matches whatever was saved before.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn ensure() {
    write();
}

/// Saved hardware choices not managed by `settings.conf` (brightness, audio, Bluetooth power).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RuntimeState {
    #[serde(default)]
    pub brightness: Option<u8>,
    #[serde(default)]
    pub volume: Option<u8>,
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub default_sink: Option<String>,
    #[serde(default)]
    pub bluetooth: Option<bool>,
}

impl RuntimeState {
    fn path() -> PathBuf {
        trip::paths::config_dir().join("state.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let p = Self::path();
        let _ = std::fs::create_dir_all(trip::paths::config_dir());
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }
}

pub fn save_brightness(pct: u8) {
    let mut s = RuntimeState::load();
    s.brightness = Some(pct.clamp(1, 100));
    s.save();
}

pub fn save_volume(vol: Option<u8>, muted: Option<bool>, default_sink: Option<String>) {
    let mut s = RuntimeState::load();
    if let Some(v) = vol {
        s.volume = Some(v.min(100));
    }
    if let Some(m) = muted {
        s.muted = Some(m);
    }
    if let Some(sink) = default_sink {
        s.default_sink = Some(sink);
    }
    s.save();
}

pub fn save_bluetooth(on: bool) {
    let mut s = RuntimeState::load();
    s.bluetooth = Some(on);
    s.save();
}

fn apply_audio(s: &RuntimeState) -> bool {
    if s.default_sink.is_none() && s.volume.is_none() && s.muted.is_none() {
        return true;
    }
    if sysx::volume().is_none() {
        return false;
    }
    if let Some(name) = &s.default_sink
        && let Ok(o) = quiet::command("wpctl").arg("status").out()
    {
        let sinks = sound::parse_sinks(&String::from_utf8_lossy(&o.stdout));
        if let Some(sink) = sinks.iter().find(|k| &k.name == name) {
            let _ = quiet::command("wpctl").args(["set-default", &sink.id.to_string()]).out();
        }
    }
    if let Some(v) = s.volume {
        let _ = sysx::set_volume(v);
    }
    if let Some(m) = s.muted {
        let _ = sysx::set_mute(m);
    }
    true
}

/// Restores saved hardware state at session start (run off the UI thread).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn restore_runtime() {
    let s = RuntimeState::load();
    if let Some(b) = s.brightness {
        let _ = sysx::set_brightness(b);
    }
    if let Some(on) = s.bluetooth {
        let _ = quiet::command("bluetoothctl").args(["power", if on { "on" } else { "off" }]).out();
    }
    if !apply_audio(&s) {
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let _ = apply_audio(&s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conf() -> Conf {
        Conf { screens: Screens::default(), keys: Keys::default(), desk: Cfg::default(), signal: 0, motion: 0 }
    }

    #[test]
    fn defaults_keep_the_system_look() {
        let t = render(&conf());
        assert!(t.contains("gaps_in = 4") && t.contains("gaps_out = 8"));
        assert!(t.contains("follow_mouse = 1"));
        assert!(!t.contains("monitor =") && !t.contains("kb_layout") && !t.contains("windowrule"));
    }

    #[test]
    fn writes_each_screen_by_name_with_its_scale() {
        let mut c = conf();
        c.screens.set_scale(["eDP-1", "HDMI-A-1"], 1.0);
        c.screens.monitors.get_mut("HDMI-A-1").unwrap().mode = Some("1920x1080@60".into());
        let t = render(&c);
        assert!(t.contains("monitor = eDP-1, preferred, auto, 1\n"));
        assert!(t.contains("monitor = HDMI-A-1, 1920x1080@60, auto, 1\n"));
        c.screens.set_scale(["eDP-1"], 1.25);
        assert!(render(&c).contains("monitor = eDP-1, preferred, auto, 1.25\n"));
    }

    #[test]
    fn keyboard_pointer_and_windows() {
        let mut c = conf();
        c.keys = Keys {
            layout: Some("de".into()),
            variant: Some("nodeadkeys".into()),
            natural_scroll: Some(false),
            speed: Some(75),
        };
        c.desk = Cfg { gaps: 16, focus_follows_mouse: false, auto_tile: false, ..Cfg::default() };
        let t = render(&c);
        for want in [
            "kb_layout = de",
            "kb_variant = nodeadkeys",
            "natural_scroll = false",
            "sensitivity = 0.50",
            "follow_mouse = 0",
            "gaps_in = 8",
            "gaps_out = 16",
            "windowrule = float on, match:class .*",
        ] {
            assert!(t.contains(want), "missing {want}\n{t}");
        }
    }

    #[test]
    fn hostile_names_are_dropped() {
        let mut c = conf();
        c.screens.set_scale(["bad\nname"], 1.0);
        c.keys.layout = Some("us\nexec = x".into());
        let t = render(&c);
        assert!(!t.contains("bad") && !t.contains("exec"));
    }

    #[test]
    fn manual_placement_keeps_the_cursor_split_rule_out_of_float_mode() {
        let mut c =
            Conf { screens: Screens::default(), keys: Keys::default(), desk: Cfg::default(), signal: 0, motion: 0 };
        c.desk.manual_split = true;
        assert!(render(&c).contains("smart_split = true"));
        c.desk.auto_tile = false;
        assert!(!render(&c).contains("smart_split"));
    }

    #[test]
    fn appearance_signal_and_motion_render_into_conf() {
        let mut c = conf();
        c.signal = 1;
        c.motion = 2;
        let t = render(&c);
        assert!(t.contains("col.active_border = rgb(3ddc84)"), "{t}");
        assert!(t.contains("enabled = false"), "{t}");
    }
}
