//! What the dock shows: the pinned apps from `dock.json`, plus anything else that's running,
//! with each app's icon found the way a launcher would (`Icon=` in its `.desktop` file).

use super::hypr::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Nine app keys (F1 to F9) and the all-apps key after them.
pub const MAX: usize = 9;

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
    /// Open, but every window of it is minimised.
    pub minimised: bool,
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
        pin("Trippers", "tripppin-desktop trippers", "tripppin-trippers", "TRIPRS", Some("[:]")),
        pin("Files", "tripppin-desktop files", "tripppin-files", "FILES", Some("[=]")),
        pin("Terminal", "kitty", "kitty", "TERM", Some(">_")),
        pin("Chromium", "chromium", "chromium", "CHROME", None),
        pin("Firefox", "firefox", "firefox", "FOX", None),
        pin("Code", "code", "code", "CODE", None),
        pin("Settings", "tripppin-desktop settings", "tripppin-settings", "SET", Some("(*)")),
    ]
}

/// The pinned apps: `dock.json` if it holds a list, the defaults otherwise.
/// A saved list from before Trippers existed gets its key once, after Ask; removing it later sticks.
pub fn load_pins() -> Vec<Pin> {
    let dir = trip::paths::config_dir();
    let Some(mut pins) = std::fs::read_to_string(dir.join("dock.json")).ok().and_then(|s| parse_pins(&s)) else {
        return defaults();
    };
    let marker = dir.join(".dock-trippers");
    if !marker.exists() {
        if !pins.iter().any(|q| q.class == "tripppin-trippers") {
            let at = pins.iter().position(|q| q.class == "tripppin-ask").map_or(0, |i| i + 1);
            pins.insert(at, defaults().swap_remove(1));
            save_pins(&pins);
        }
        let _ = std::fs::write(marker, "");
    }
    pins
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

/// Which apps have a launcher (`.desktop` file, Alpine's or Flatpak's): a pin only shows while
/// its app is still installed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Installed {
    names: HashSet<String>,
}

impl Installed {
    /// From launcher ids, window classes and command names, any of which may name a pin.
    #[cfg(test)]
    pub fn of<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        Installed { names: names.into_iter().map(str::to_lowercase).collect() }
    }

    /// Reads every launcher on the system.
    pub fn scan() -> Self {
        let mut names = HashSet::new();
        for share in super::launcher::dirs() {
            let Ok(files) = std::fs::read_dir(share.join("applications")) else { continue };
            for f in files.flatten() {
                let path = f.path();
                if path.extension().is_none_or(|e| e != "desktop") {
                    continue;
                }
                if let Some(stem) = path.file_stem() {
                    names.insert(stem.to_string_lossy().to_lowercase());
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let (_, wm) = icon_of(&text);
                names.extend(wm.map(|w| w.to_lowercase()));
                names.extend(exec_name(&text));
            }
        }
        Installed { names }
    }

    /// Ours always are; others when a launcher names them.
    pub fn has(&self, p: &Pin) -> bool {
        if p.exec.starts_with("tripppin-desktop") {
            return true;
        }
        let first = p.exec.split_whitespace().next().and_then(|e| e.rsplit('/').next()).unwrap_or_default();
        [p.class.as_str(), first].iter().any(|n| !n.is_empty() && self.names.contains(&n.to_lowercase()))
    }
}

/// The program a launcher runs (the file name of the first word of `Exec=`).
fn exec_name(text: &str) -> Option<String> {
    let mut main = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
        } else if main && let Some(v) = line.strip_prefix("Exec=") {
            let first = v.split_whitespace().next()?;
            return Some(first.rsplit('/').next()?.to_lowercase());
        }
    }
    None
}

/// The glyph of one of our own apps, by window class (for tiles with no icon file).
pub fn own_glyph(class: &str) -> Option<&'static str> {
    match class {
        "tripppin-ask" => Some("AI"),
        "tripppin-trippers" => Some("[:]"),
        "tripppin-files" => Some("[=]"),
        "tripppin-apps" => Some("[+]"),
        "tripppin-settings" => Some("(*)"),
        "tripppin-installer" => Some("[v]"),
        "kitty" => Some(">_"),
        _ => None,
    }
}

/// Pinned apps that are installed, in their order, then every other running app; at most [`MAX`].
pub fn merge(pins: &[Pin], clients: &[Client], focused: &str, installed: &Installed) -> Vec<Key> {
    let open = |class: &str| clients.iter().any(|c| c.class.eq_ignore_ascii_case(class));
    let parked = |class: &str| {
        let mine: Vec<_> = clients.iter().filter(|c| c.class.eq_ignore_ascii_case(class)).collect();
        !mine.is_empty() && mine.iter().all(|c| c.workspace <= 0)
    };
    let is_focused = |class: &str| !focused.is_empty() && focused.eq_ignore_ascii_case(class);
    let mut keys: Vec<Key> = pins
        .iter()
        .filter(|p| installed.has(p))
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
                minimised: parked(&class),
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
            minimised: parked(&c.class),
            pinned: false,
            focused: is_focused(&c.class),
        });
    }
    keys.truncate(MAX);
    keys
}

// ---- icons ------------------------------------------------------------------------------

fn app_dirs() -> Vec<PathBuf> {
    super::launcher::dirs().into_iter().map(|d| d.join("applications")).collect()
}

/// A number that changes when a launcher is added or removed: the directories' modified times.
pub fn apps_stamp() -> u64 {
    app_dirs()
        .iter()
        .filter_map(|d| std::fs::metadata(d).and_then(|m| m.modified()).ok())
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b))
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
    let mut matches = Vec::new();
    for dir in app_dirs() {
        let Ok(files) = std::fs::read_dir(dir) else { continue };
        for f in files.flatten() {
            let path = f.path();
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let by_name = stem == class.to_lowercase();
            let by_exec = !first.is_empty() && stem == first.to_lowercase();
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let (icon, wm) = icon_of(&text);
            let by_class = wm.is_some_and(|w| w.eq_ignore_ascii_case(class));
            if (by_name || by_class || by_exec)
                && let Some(icon) = icon
            {
                // Prefer the window class over the command, which may be a shared wrapper.
                let rank = if by_class {
                    0
                } else if by_name {
                    1
                } else {
                    2
                };
                matches.push((rank, path, icon));
            }
        }
    }
    matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    matches.into_iter().next().map(|(_, _, icon)| icon).or_else(|| match class.to_ascii_lowercase().as_str() {
        "chrome" | "google-chrome" | "google-chrome-stable" => Some("google-chrome".into()),
        "chromium" | "chromium-browser" => Some("chromium".into()),
        _ => None,
    })
}

/// An icon name or path as a file: Papirus first, then the hicolor fallback and pixmaps.
pub fn find_icon(name: &str) -> Option<PathBuf> {
    super::launcher::dirs().iter().find_map(|share| find_icon_in(share, name))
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
        assert_eq!(pins.len(), 9);
        let pins = toggled(pins, pin("vlc", "vlc", "", "", None));
        assert_eq!(pins.len(), 8);
        let pins = toggled(pins, pin("Other", "x", "firefox", "", None));
        assert!(pins.iter().all(|p| p.name != "Firefox"));
    }

    fn client(class: &str) -> Client {
        Client { address: format!("0x{class}"), class: class.into(), title: String::new(), workspace: 1 }
    }

    fn everything() -> Installed {
        Installed::of(["chromium", "firefox", "code", "kitty"])
    }

    #[test]
    fn pins_of_apps_that_are_gone_are_left_out() {
        let only_kitty = Installed::of(["kitty", "foot"]);
        let keys = merge(&defaults(), &[], "", &only_kitty);
        let names: Vec<_> = keys.iter().map(|k| k.name.as_str()).collect();
        assert_eq!(names, ["Ask", "Trippers", "Files", "Terminal", "Settings"]);
        // A window of an app with no launcher still shows, unpinned.
        let keys = merge(&defaults(), &[client("Chromium")], "", &only_kitty);
        assert!(keys.iter().any(|k| k.name == "Chromium" && !k.pinned && k.running));
    }

    #[test]
    fn an_app_with_only_minimised_windows_is_marked() {
        let mut c = client("kitty");
        c.workspace = -98;
        let keys = merge(&defaults(), &[c], "", &everything());
        assert!(keys.iter().find(|k| k.name == "Terminal").is_some_and(|k| k.running && k.minimised));
    }

    #[test]
    fn pinned_keep_their_order_and_light_up_when_open() {
        let keys = merge(&defaults(), &[client("Chromium"), client("firefox")], "firefox", &everything());
        assert_eq!(keys.len(), 8);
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
        let keys = merge(&defaults(), &clients, "app0", &everything());
        assert_eq!(keys.len(), MAX);
        assert_eq!(keys[8].class, "app0");
        assert!(keys[8].exec.is_empty() && keys[8].running && !keys[8].pinned);
        assert!(keys[0].pinned);
    }

    #[test]
    fn a_window_of_a_pinned_app_is_not_added_twice() {
        let keys = merge(&defaults(), &[client("kitty"), client("kitty")], "", &everything());
        assert_eq!(keys.len(), 8);
        assert!(keys[3].running);
    }

    #[test]
    fn reads_the_pin_list() {
        let pins = parse_pins(
            r#"[{"name":"Music","exec":"spotify","glyph":"M"},{"name":"Zed","exec":"zed","class":"dev.zed.Zed"}]"#,
        )
        .unwrap();
        let keys = merge(&pins, &[], "", &Installed::of(["spotify", "dev.zed.zed"]));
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
