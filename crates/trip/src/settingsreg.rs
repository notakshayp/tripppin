//! The settings registry: every persisted setting in one table, with its type, allowed values,
//! default, description and the Settings page that owns it. The Settings app's FIND box, the
//! AI's `setting` tool and validation all read this table, so a value is checked the same way
//! wherever it comes from. The files keep their existing formats; this only describes them.

use crate::paths;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// What a setting holds, and what it may be.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Bool,
    /// A whole number, first to last inclusive.
    Int(i64, i64),
    /// A whole number from this list.
    OneOfInts(&'static [i64]),
    Float(f64, f64),
    /// One of these words.
    Choice(&'static [&'static str]),
    /// Letters, digits and `-_.:@+`; no spaces.
    Word,
    /// Any of these words, separated by spaces (possibly none).
    Words(&'static [&'static str]),
    /// Free text (a network name).
    Text,
}

/// Where the value lives.
#[derive(Clone, Copy, Debug)]
pub enum Store {
    /// A field of a JSON file in the config folder.
    Json(&'static str, &'static str),
    /// A one-line file in the config folder.
    File(&'static str),
    /// Applied to the running machine, and remembered in `state.json` under this field.
    Live(Option<&'static str>),
    /// Set by the system image; shown, never changed here.
    ReadOnly(&'static str),
}

#[derive(Debug)]
pub struct Setting {
    pub key: &'static str,
    pub kind: Kind,
    pub default: &'static str,
    pub desc: &'static str,
    /// The Settings page that owns it, as named there.
    pub page: &'static str,
    pub store: Store,
}

const fn s(
    key: &'static str,
    kind: Kind,
    default: &'static str,
    desc: &'static str,
    page: &'static str,
    store: Store,
) -> Setting {
    Setting { key, kind, default, desc, page, store }
}

use Kind::*;
use Store::*;

const KINDS: &[&str] = &["installs", "deletes", "writes", "services", "settings"];

pub const SETTINGS: &[Setting] = &[
    s(
        "appearance.mode",
        Choice(&["dark", "light"]),
        "dark",
        "Dark or light theme",
        "Appearance",
        Json("appearance.json", "mode"),
    ),
    s(
        "appearance.auto",
        Bool,
        "false",
        "Switch between dark and light with the time of day",
        "Appearance",
        Json("appearance.json", "auto"),
    ),
    s("appearance.signal", Int(0, 4), "0", "Accent colour: 0 to 4", "Appearance", Json("appearance.json", "signal")),
    s(
        "appearance.motion",
        Int(0, 2),
        "0",
        "Animation: 0 fluid, 1 quick, 2 off",
        "Appearance",
        Json("appearance.json", "motion"),
    ),
    s("appearance.grid", Bool, "true", "Show the construction grid", "Appearance", Json("appearance.json", "grid")),
    s(
        "appearance.weight",
        Choice(&["regular", "medium", "bold"]),
        "medium",
        "Text weight",
        "Appearance",
        Json("appearance.json", "weight"),
    ),
    s(
        "appearance.case",
        Choice(&["upper", "normal"]),
        "upper",
        "Capital letters on labels",
        "Appearance",
        Json("appearance.json", "case"),
    ),
    s(
        "appearance.family",
        Choice(&["mixed", "sans", "mono"]),
        "mixed",
        "Text face",
        "Appearance",
        Json("appearance.json", "family"),
    ),
    s(
        "desktop.auto_tile",
        Bool,
        "true",
        "Windows tile themselves; off opens them floating",
        "Desktop and windows",
        Json("desktop.json", "auto_tile"),
    ),
    s(
        "desktop.gaps",
        OneOfInts(&[0, 4, 8, 16]),
        "8",
        "Space around windows, in pixels",
        "Desktop and windows",
        Json("desktop.json", "gaps"),
    ),
    s(
        "desktop.focus_follows_mouse",
        Bool,
        "true",
        "Focus the window under the pointer",
        "Desktop and windows",
        Json("desktop.json", "focus_follows_mouse"),
    ),
    s("desktop.dock", Bool, "true", "Show the dock", "Desktop and windows", Json("desktop.json", "dock")),
    s(
        "display.scale",
        Float(0.5, 3.0),
        "1",
        "Screen scale; 1 is normal size",
        "Display",
        Json("desktop.json", "scale"),
    ),
    s("brightness", Int(1, 100), "100", "Screen brightness, percent", "Display", Live(Some("brightness"))),
    s("volume", Int(0, 100), "50", "Sound volume, percent", "Sound", Live(Some("volume"))),
    s("mute", Bool, "false", "Mute the sound", "Sound", Live(Some("muted"))),
    s("wifi", Text, "", "Connect to this Wi-Fi network (give a password if it has one)", "Wi-Fi", Live(None)),
    s("bluetooth", Bool, "true", "Bluetooth power", "Bluetooth", Live(Some("bluetooth"))),
    s(
        "input.natural_scroll",
        Bool,
        "true",
        "Natural scrolling on the touchpad",
        "Keyboard and mouse",
        Json("input.json", "natural_scroll"),
    ),
    s("input.speed", Int(0, 100), "50", "Pointer speed, 0 to 100", "Keyboard and mouse", Json("input.json", "speed")),
    s(
        "input.variant",
        Word,
        "",
        "Keyboard layout variant, such as nodeadkeys",
        "Keyboard and mouse",
        Json("input.json", "variant"),
    ),
    s(
        "input.shortcut_assist",
        Bool,
        "true",
        "Hold Super to list the shortcuts",
        "Keyboard and mouse",
        Json("input.json", "shortcut_assist"),
    ),
    s(
        "keyboard.layout",
        Word,
        "us",
        "Keyboard layout code, such as us, de or fr",
        "Keyboard and mouse",
        File("keyboard-layout"),
    ),
    s(
        "privacy.ask_before",
        Words(KINDS),
        "installs deletes writes services settings",
        "Kinds of change the AI asks about first",
        "Privacy and permissions",
        File("ask-before"),
    ),
    s(
        "updates.channel",
        Choice(&["stable", "beta", "nightly"]),
        "nightly",
        "Update channel this image follows",
        "Updates",
        ReadOnly("/etc/tripppin/channel"),
    ),
];

pub fn lookup(key: &str) -> Option<&'static Setting> {
    let k = key.trim().to_lowercase();
    // The short names people and models use: "dark mode" style keys are searched, not aliased.
    SETTINGS.iter().find(|x| x.key == k)
}

impl Setting {
    /// The allowed values in words, for errors and help.
    pub fn allowed(&self) -> String {
        match self.kind {
            Bool => "on or off".into(),
            Int(a, b) => format!("a whole number from {a} to {b}"),
            OneOfInts(v) => format!("one of {}", join(v.iter().map(|n| n.to_string()))),
            Float(a, b) => format!("a number from {a} to {b}"),
            Choice(v) => format!("one of {}", v.join(", ")),
            Word => "letters, digits and - _ . : @ + only".into(),
            Words(v) => format!("any of {} separated by spaces, or none", v.join(", ")),
            Text => "text".into(),
        }
    }

    /// One line for a list: key, what it is and what it may be.
    pub fn line(&self) -> String {
        format!("{}: {} ({}; default {})", self.key, self.desc, self.allowed(), self.default)
    }

    /// The value as JSON, checked against the allowed range.
    pub fn parse(&self, raw: &str) -> Result<Value, String> {
        let v = raw.trim();
        let bad = || format!("\"{raw}\" isn't allowed for {}: it must be {}.", self.key, self.allowed());
        match self.kind {
            Bool => match v.to_lowercase().as_str() {
                "on" | "true" | "yes" | "1" => Ok(json!(true)),
                "off" | "false" | "no" | "0" => Ok(json!(false)),
                _ => Err(bad()),
            },
            Int(a, b) => {
                let n: i64 = v.trim_end_matches('%').trim().parse().map_err(|_| bad())?;
                if (a..=b).contains(&n) { Ok(json!(n)) } else { Err(bad()) }
            }
            OneOfInts(list) => {
                let n: i64 = v.parse().map_err(|_| bad())?;
                if list.contains(&n) { Ok(json!(n)) } else { Err(bad()) }
            }
            Float(a, b) => {
                let n: f64 = v.parse().map_err(|_| bad())?;
                if n.is_finite() && n >= a && n <= b { Ok(json!(n)) } else { Err(bad()) }
            }
            Choice(list) => {
                let w = v.to_lowercase();
                if list.contains(&w.as_str()) { Ok(json!(w)) } else { Err(bad()) }
            }
            Word => {
                let ok = v.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:@+".contains(c));
                if ok && (v.is_empty() && self.default.is_empty() || !v.is_empty()) { Ok(json!(v)) } else { Err(bad()) }
            }
            Words(list) => {
                let words: Vec<String> = v.split([' ', ',']).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
                if words.iter().all(|w| list.contains(&w.as_str())) { Ok(json!(words.join(" "))) } else { Err(bad()) }
            }
            Text => {
                if v.is_empty() || v.chars().any(char::is_control) {
                    Err(bad())
                } else {
                    Ok(json!(v))
                }
            }
        }
    }
}

fn join(it: impl Iterator<Item = String>) -> String {
    it.collect::<Vec<_>>().join(", ")
}

/// The setting for `key` with `value` checked: the normalised JSON value, or why it's refused.
pub fn validate(key: &str, value: &str) -> Result<(&'static Setting, Value), String> {
    let Some(s) = lookup(key) else {
        let keys: Vec<&str> = SETTINGS.iter().map(|s| s.key).collect();
        return Err(format!("There's no setting called \"{key}\". The settings are: {}.", keys.join(", ")));
    };
    s.parse(value).map(|v| (s, v))
}

/// Settings whose key, description or page contains every word of `q`.
pub fn search(q: &str) -> Vec<&'static Setting> {
    let words: Vec<String> = q.to_lowercase().split_whitespace().map(str::to_string).collect();
    SETTINGS
        .iter()
        .filter(|s| {
            let hay = format!("{} {} {}", s.key.replace(['.', '_'], " "), s.desc, s.page).to_lowercase();
            !words.is_empty() && words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// A list of every setting for the AI's brief: one line each.
pub fn brief() -> String {
    SETTINGS.iter().map(|s| format!("- {}", s.line())).collect::<Vec<_>>().join("\n")
}

fn file_of(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

/// The saved value as text, or the default.
pub fn read_in(dir: &Path, s: &Setting) -> String {
    let text = |v: &Value| match v {
        Value::String(t) => t.clone(),
        Value::Null => s.default.to_string(),
        o => o.to_string(),
    };
    match s.store {
        Json(f, field) => std::fs::read_to_string(file_of(dir, f))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get(field).cloned())
            .map_or_else(|| s.default.to_string(), |v| text(&v)),
        Live(Some(field)) => std::fs::read_to_string(file_of(dir, "state.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get(field).cloned())
            .map_or_else(|| s.default.to_string(), |v| text(&v)),
        File(f) => {
            std::fs::read_to_string(file_of(dir, f)).map_or_else(|_| s.default.to_string(), |t| t.trim().to_string())
        }
        ReadOnly(p) => std::fs::read_to_string(p).map_or_else(|_| s.default.to_string(), |t| t.trim().to_string()),
        Live(None) => s.default.to_string(),
    }
}

pub fn read(s: &Setting) -> String {
    read_in(&paths::config_dir(), s)
}

fn write_json(dir: &Path, file: &str, field: &str, v: Value) -> Result<(), String> {
    let path = file_of(dir, file);
    let mut obj = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| if let Value::Object(m) = v { Some(m) } else { None })
        .unwrap_or_default();
    obj.insert(field.to_string(), v);
    let text = serde_json::to_string_pretty(&Value::Object(obj)).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("can't write {}: {e}", dir.display()))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("can't write {file}: {e}"))
}

/// Saves a validated value in the setting's file. `Live` settings only get remembered; the
/// caller applies them to the machine.
pub fn save_in(dir: &Path, s: &Setting, v: &Value) -> Result<(), String> {
    match s.store {
        Json(f, field) => write_json(dir, f, field, v.clone()),
        Live(Some(field)) => write_json(dir, "state.json", field, v.clone()),
        Live(None) => Ok(()),
        File(f) => {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let t = v.as_str().unwrap_or_default();
            std::fs::write(file_of(dir, f), format!("{t}\n")).map_err(|e| format!("can't write {f}: {e}"))
        }
        ReadOnly(_) => Err(format!("{} is set by the system image and can't be changed here.", s.key)),
    }
}

pub fn save(s: &Setting, v: &Value) -> Result<(), String> {
    save_in(&paths::config_dir(), s, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trip-reg-{n}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn keys_are_unique_and_defaults_are_valid() {
        let mut seen = std::collections::HashSet::new();
        for s in SETTINGS {
            assert!(seen.insert(s.key), "{} twice", s.key);
            if !s.default.is_empty() {
                assert!(s.parse(s.default).is_ok(), "default of {} is refused", s.key);
            }
        }
    }

    #[test]
    fn refuses_values_out_of_range_with_the_range() {
        let e = validate("volume", "150").unwrap_err();
        assert!(e.contains("0 to 100"), "{e}");
        assert!(validate("appearance.mode", "purple").unwrap_err().contains("dark, light"));
        assert!(validate("desktop.gaps", "5").unwrap_err().contains("0, 4, 8, 16"));
        assert!(validate("mute", "maybe").is_err());
        assert!(validate("nope", "1").unwrap_err().contains("There's no setting"));
        assert!(validate("keyboard.layout", "us\nexec = x").is_err());
        assert!(validate("privacy.ask_before", "installs bogus").is_err());
        assert_eq!(validate("volume", "40%").unwrap().1, json!(40));
        assert_eq!(validate("Appearance.Mode", "Light").unwrap().1, json!("light"));
        assert_eq!(validate("mute", "on").unwrap().1, json!(true));
    }

    #[test]
    fn saving_keeps_other_fields_and_reads_back() {
        let d = tmp("save");
        std::fs::write(d.join("appearance.json"), r##"{"mode":"dark","signal":3,"extra":"keep"}"##).unwrap();
        let (s, v) = validate("appearance.mode", "light").unwrap();
        save_in(&d, s, &v).unwrap();
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(d.join("appearance.json")).unwrap()).unwrap();
        assert_eq!(
            (raw["mode"].as_str(), raw["signal"].as_i64(), raw["extra"].as_str()),
            (Some("light"), Some(3), Some("keep"))
        );
        assert_eq!(read_in(&d, s), "light");
        assert_eq!(read_in(&d, lookup("appearance.signal").unwrap()), "3");
        assert_eq!(read_in(&d, lookup("appearance.grid").unwrap()), "true");
        let (s, v) = validate("volume", "30").unwrap();
        save_in(&d, s, &v).unwrap();
        assert_eq!(read_in(&d, s), "30");
        let (s, v) = validate("keyboard.layout", "de").unwrap();
        save_in(&d, s, &v).unwrap();
        assert_eq!(read_in(&d, s), "de");
        let (s, v) = validate("privacy.ask_before", "installs, deletes").unwrap();
        save_in(&d, s, &v).unwrap();
        assert_eq!(read_in(&d, s), "installs deletes");
        assert!(save_in(&d, lookup("updates.channel").unwrap(), &json!("stable")).is_err());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn find_matches_words() {
        assert!(search("dark").iter().any(|s| s.key == "appearance.mode"));
        assert!(search("pointer speed").iter().any(|s| s.key == "input.speed"));
        assert!(search("").is_empty());
        assert!(brief().lines().count() == SETTINGS.len());
    }
}
