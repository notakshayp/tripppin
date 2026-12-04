//! What the dock shows: the pinned apps from `dock.json`, plus anything else that's running,
//! with each app's icon found the way a launcher would (`Icon=` in its `.desktop` file).

use super::hypr::Client;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Eight app keys (F1 to F8) and the all-apps key after them.
pub const MAX: usize = 8;

/// One pinned app, as written in `dock.json`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Pin {
    pub name: String,
    /// The command to launch it.
    pub exec: String,
    /// The window class it opens with; the file name of its launcher when left out.
    #[serde(default)]
    pub class: String,
    /// Up to six letters under the key.
    #[serde(default)]
    pub label: String,
    /// Drawn as a square glyph tile instead of an icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
}

/// One key of the dock.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub name: String,
    pub label: String,
    pub glyph: Option<String>,
    pub class: String,
    /// Run when it isn't open yet; empty for a running app that isn't pinned.
    pub exec: String,
    pub running: bool,
    pub focused: bool,
    /// Whether it is in the pin list (as opposed to just running).
    pub pinned: bool,
}

fn pin(name: &str, exec: &str, class: &str, label: &str, glyph: Option<&str>) -> Pin {
    Pin { name: name.into(), exec: exec.into(), class: class.into(), label: label.into(), glyph: glyph.map(Into::into) }
}

pub fn defaults() -> Vec<Pin> {
    vec![
        pin("Ask", "tripppin-desktop ask", "tripppin-ask", "ASK", Some("AI")),
        pin("Files", "tripppin-desktop files", "tripppin-files", "FILES", Some("[=]")),
        pin("Terminal", "kitty", "kitty", "TERM", Some(">_")),
        pin("Chromium", "chromium", "chromium", "CHROME", None),
        pin("Firefox", "firefox", "firefox", "FOX", None),
        pin("Code", "code", "code", "CODE", None),
        pin("Settings", "tripppin-desktop settings", "tripppin-settings", "SET", Some("(*)")),
    ]
}

/// The pinned apps: `dock.json` if it holds a list, the defaults otherwise.
pub fn load_pins() -> Vec<Pin> {
    let path = trip::paths::config_dir().join("dock.json");
    std::fs::read_to_string(path).ok().and_then(|s| parse_pins(&s)).unwrap_or_else(defaults)
}

/// `pins` with `p` added, or removed when a pin of that name (or window class) is already there.
pub fn toggled(mut pins: Vec<Pin>, p: Pin) -> Vec<Pin> {
    let same = |q: &Pin| {
        q.name.eq_ignore_ascii_case(&p.name) || (!p.class.is_empty() && q.class.eq_ignore_ascii_case(&p.class))
    };
    if pins.iter().any(same) {
        pins.retain(|q| !same(q));
    } else {
        pins.push(p);
    }
    pins
}

/// Writes the pin list where the dock reads it.
pub fn save_pins(pins: &[Pin]) {
    let dir = trip::paths::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(pins) {
        let _ = std::fs::write(dir.join("dock.json"), json);
    }
}

/// Pins `p`, or unpins it when it is pinned.
pub fn toggle_pin(p: Pin) {
    save_pins(&toggled(load_pins(), p));
}

pub fn parse_pins(s: &str) -> Option<Vec<Pin>> {
    serde_json::from_str(s).ok()
}

fn short(s: &str) -> String {
    super::wm::short_name(s)
}

/// The label under a pinned key: the one written in `dock.json`, unless that is an old name cut
/// off mid-word ("BITWAR"), which is made again from the name.
fn label_of(p: &Pin) -> String {
    let given = p.label.to_uppercase();
    let name = p.name.to_uppercase().replace(' ', "");
    let cut = !given.is_empty() && given.len() < name.len() && name.starts_with(&given) && given.len() >= 5;
    if given.is_empty() || cut { short(&p.name) } else { given }
}

/// Pinned apps in their order, then every other running app; at most [`MAX`].
pub fn merge(pins: &[Pin], clients: &[Client], focused: &str) -> Vec<Key> {
    let open = |class: &str| clients.iter().any(|c| c.class.eq_ignore_ascii_case(class));
    let is_focused = |class: &str| !focused.is_empty() && focused.eq_ignore_ascii_case(class);
    let mut keys: Vec<Key> = pins
        .iter()
        .map(|p| {
            let class = if p.class.is_empty() {
                p.exec.split_whitespace().next().unwrap_or("").to_string()
            } else {
                p.class.clone()
            };
            Key {
                name: p.name.clone(),
                label: label_of(p),
                glyph: p.glyph.clone(),
                pinned: true,
                running: open(&class),
                focused: is_focused(&class),
                class,
                exec: p.exec.clone(),
            }
        })
        .collect();
    for c in clients {
        if keys.iter().any(|k| k.class.eq_ignore_ascii_case(&c.class)) {
            continue;
        }
        keys.push(Key {
            name: c.class.clone(),
            label: short(&c.class),
            glyph: None,
            class: c.class.clone(),
            exec: String::new(),
            running: true,
            pinned: false,
            focused: is_focused(&c.class),
        });
    }
    keys.truncate(MAX);
    keys
}

// ---- icons ------------------------------------------------------------------------------

fn app_dirs() -> Vec<PathBuf> {
    let mut d = vec![PathBuf::from("/usr/share/applications"), PathBuf::from("/usr/local/share/applications")];
    if let Some(home) = std::env::var_os("HOME") {
        d.push(PathBuf::from(home).join(".local/share/applications"));
    }
    d
}

/// `Icon=` and `StartupWMClass=` from a launcher file's main section.
pub(super) fn icon_of(text: &str) -> (Option<String>, Option<String>) {
    let (mut icon, mut wm, mut main) = (None, None, false);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
        } else if main && let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "Icon" => icon = Some(v.trim().to_string()),
                "StartupWMClass" => wm = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    (icon, wm)
}

/// The icon name of the launcher for `class`: the file is named after it, or says so.
pub fn icon_name(class: &str, exec: &str) -> Option<String> {
    let first = exec.split_whitespace().next().and_then(|e| e.rsplit('/').next()).unwrap_or_default();
    for dir in app_dirs() {
        let Ok(files) = std::fs::read_dir(dir) else { continue };
        for f in files.flatten() {
            let path = f.path();
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let by_name = stem == class.to_lowercase() || (!first.is_empty() && stem == first.to_lowercase());
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let (icon, wm) = icon_of(&text);
            if (by_name || wm.is_some_and(|w| w.eq_ignore_ascii_case(class)))
                && let Some(icon) = icon
            {
                return Some(icon);
            }
        }
    }
    None
}

/// An icon name or path as a file: Papirus first, then the hicolor fallback and pixmaps.
pub fn find_icon(name: &str) -> Option<PathBuf> {
    find_icon_in(Path::new("/usr/share"), name)
}

pub(super) fn find_icon_in(share: &Path, name: &str) -> Option<PathBuf> {
    if name.starts_with('/') {
        return Path::new(name).exists().then(|| PathBuf::from(name));
    }
    const SIZES: [&str; 7] = ["64x64", "48x48", "scalable", "128x128", "32x32", "256x256", "96x96"];
    for theme in ["Papirus", "hicolor"] {
        for size in SIZES {
            for ext in ["svg", "png"] {
                let p = share.join("icons").join(theme).join(size).join("apps").join(format!("{name}.{ext}"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    ["png", "svg"].iter().map(|e| share.join("pixmaps").join(format!("{name}.{e}"))).find(|p| p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinning_toggles_by_name_or_class() {
        let pins = toggled(defaults(), pin("VLC", "vlc", "vlc", "VLC", None));
        assert_eq!(pins.len(), 8);
        let pins = toggled(pins, pin("vlc", "vlc", "", "", None));
        assert_eq!(pins.len(), 7);
        let pins = toggled(pins, pin("Other", "x", "firefox", "", None));
        assert!(pins.iter().all(|p| p.name != "Firefox"));
    }

    fn client(class: &str) -> Client {
        Client { class: class.into(), title: String::new(), workspace: 1 }
    }

    #[test]
    fn pinned_keep_their_order_and_light_up_when_open() {
        let keys = merge(&defaults(), &[client("Chromium"), client("firefox")], "firefox");
        assert_eq!(keys.len(), 7);
        let chrome = keys.iter().find(|k| k.name == "Chromium").unwrap();
        assert!(chrome.running && !chrome.focused);
        let fox = keys.iter().find(|k| k.name == "Firefox").unwrap();
        assert!(fox.running && fox.focused);
        assert!(!keys[0].running);
        assert_eq!(keys[0].name, "Ask");
    }

    #[test]
    fn other_running_apps_follow_the_pins_and_the_dock_stops_at_nine() {
        let clients: Vec<Client> = (0..6).map(|i| client(&format!("app{i}"))).collect();
        let keys = merge(&defaults(), &clients, "app0");
        assert_eq!(keys.len(), MAX);
        assert_eq!(keys[7].class, "app0");
        assert!(keys[7].exec.is_empty() && keys[7].running && !keys[7].pinned);
        assert!(keys[0].pinned);
    }

    #[test]
    fn a_window_of_a_pinned_app_is_not_added_twice() {
        let keys = merge(&defaults(), &[client("kitty"), client("kitty")], "");
        assert_eq!(keys.len(), 7);
        assert!(keys[2].running);
    }

    #[test]
    fn reads_the_pin_list() {
        let pins = parse_pins(
            r#"[{"name":"Music","exec":"spotify","glyph":"M"},{"name":"Zed","exec":"zed","class":"dev.zed.Zed"}]"#,
        )
        .unwrap();
        let keys = merge(&pins, &[], "");
        assert_eq!(keys[0].class, "spotify");
        assert_eq!(keys[0].glyph.as_deref(), Some("M"));
        assert_eq!(keys[1].class, "dev.zed.Zed");
        assert_eq!(keys[1].label, "ZED");
        assert!(parse_pins("nope").is_none());
    }

    #[test]
    fn reads_icon_and_window_class_from_a_launcher() {
        let t = "[Desktop Entry]\nName=X\nIcon=firefox\nStartupWMClass=Navigator\n[Desktop Action a]\nIcon=no\n";
        assert_eq!(icon_of(t), (Some("firefox".into()), Some("Navigator".into())));
    }

    #[test]
    fn finds_icons_in_theme_order() {
        let root = std::env::temp_dir().join(format!("tripppin-icons-{}", std::process::id()));
        let hi = root.join("icons/hicolor/48x48/apps");
        let pa = root.join("icons/Papirus/64x64/apps");
        std::fs::create_dir_all(&hi).unwrap();
        std::fs::create_dir_all(&pa).unwrap();
        std::fs::write(hi.join("a.png"), b"x").unwrap();
        std::fs::write(hi.join("b.png"), b"x").unwrap();
        std::fs::write(pa.join("b.svg"), b"x").unwrap();
        assert_eq!(find_icon_in(&root, "a"), Some(hi.join("a.png")));
        assert_eq!(find_icon_in(&root, "b"), Some(pa.join("b.svg")));
        assert_eq!(find_icon_in(&root, "c"), None);
        let _ = std::fs::remove_dir_all(root);
    }
}
