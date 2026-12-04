//! Makes Settings stick: everything a page applies to the running desktop is also written to
//! `~/.config/tripppin/settings.conf`, a generated Hyprland file the system config sources
//! (before the person's own `hyprland.conf`). The JSON files the pages read stay the source;
//! this file is rebuilt from them after every change.

use super::windows::Cfg;
use std::collections::BTreeMap;
use std::path::PathBuf;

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
    o.push_str(&format!("\ngeneral {{\n    gaps_in = {}\n    gaps_out = {gaps}\n}}\n", gaps / 2));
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
    if !c.desk.auto_tile {
        o.push_str("\n# Auto-tile is off: windows open floating.\nwindowrule = float on, match:class .*\n");
    }
    o
}

pub fn path() -> PathBuf {
    trip::paths::config_dir().join("settings.conf")
}

fn current() -> Conf {
    Conf { screens: Screens::load(), keys: super::input::saved(), desk: Cfg::load() }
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

/// At session start: make sure the file exists, built from whatever was saved before.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn ensure() {
    if !std::fs::read_to_string(path()).is_ok_and(|s| !s.trim().is_empty()) {
        write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conf() -> Conf {
        Conf { screens: Screens::default(), keys: Keys::default(), desk: Cfg::default() }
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
}
