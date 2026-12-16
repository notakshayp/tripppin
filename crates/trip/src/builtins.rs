//! The widgets that ship with the desktop (CLOCK, SYSTEM, WEATHER) as declarative specs. They are
//! written to the widgets folder the first time, and offered again by the ADD WIDGET panel after
//! they are hidden or deleted.

use crate::webwidget::{self, Bounds, Kind, WebWidget};
use serde::Serialize;
use std::path::Path;

struct Builtin {
    id: &'static str,
    json: &'static str,
}

const ALL: [Builtin; 9] = [
    Builtin { id: "clock", json: include_str!("../builtins/clock.json") },
    Builtin { id: "system", json: include_str!("../builtins/system.json") },
    Builtin { id: "weather", json: include_str!("../builtins/weather.json") },
    Builtin { id: "trippers", json: include_str!("../builtins/trippers.json") },
    Builtin { id: "calendar", json: include_str!("../builtins/calendar.json") },
    Builtin { id: "year-in-view", json: include_str!("../builtins/year.json") },
    Builtin { id: "battery", json: include_str!("../builtins/battery.json") },
    Builtin { id: "memory", json: include_str!("../builtins/memory.json") },
    Builtin { id: "disk-space", json: include_str!("../builtins/disk-space.json") },
];

// Exact previous shipped specs, used only to recognize untouched defaults.
const V3: [&str; 3] = [
    include_str!("../builtins/v3/clock.json"),
    include_str!("../builtins/v3/system.json"),
    include_str!("../builtins/v3/weather.json"),
];

fn parse(b: &Builtin) -> Option<WebWidget> {
    let mut w: WebWidget = serde_json::from_str(b.json).ok()?;
    w.id = b.id.to_string();
    Some(w)
}

/// One row of the ADD WIDGET panel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub kind: &'static str,
    pub w: u32,
    pub h: u32,
    /// On disk but off the desktop (so it can be deleted for good); else a built-in not on disk.
    pub hidden: bool,
}

/// What can be put on the desktop: hidden widgets, and built-ins that are not on disk.
pub fn catalog() -> Vec<Entry> {
    let on_disk = webwidget::list();
    let mut out: Vec<Entry> = on_disk
        .iter()
        .filter(|w| w.hidden)
        .map(|w| Entry { id: w.id.clone(), title: w.title.clone(), kind: w.kind.name(), w: w.w, h: w.h, hidden: true })
        .collect();
    for b in &ALL {
        if !on_disk.iter().any(|w| w.id == b.id)
            && let Some(w) = parse(b)
        {
            out.push(Entry { id: w.id, title: w.title, kind: w.kind.name(), w: w.w, h: w.h, hidden: false });
        }
    }
    out
}

/// Puts a hidden widget, or a built-in that is not on disk, on the desktop: at its last place if
/// that is free, else the first free cell within `b`.
pub fn add(id: &str, b: Bounds) -> bool {
    if webwidget::list().iter().any(|w| w.id == id) {
        return webwidget::set_hidden_in(id, false, b);
    }
    if webwidget::dir_of(id).exists() {
        return false;
    }
    let Some(mut w) = ALL.iter().find(|x| x.id == id).and_then(parse) else { return false };
    let others = webwidget::list();
    (w.x, w.y) = webwidget::place_in(&others, w.w, w.h, b);
    webwidget::save(&w).is_ok()
}

/// First run: writes the built-ins. Old web versions of them are replaced (keeping their place).
pub fn ensure() {
    ensure_in(&webwidget::dir());
}

/// Give newly shipped tiles a balanced desk on wide screens. Existing placements,
/// hidden tiles and edited specs are left alone. Narrow screens use normal placement.
pub fn place_defaults(bounds: Bounds) {
    if bounds.cols < 20 || bounds.bottom_cell - bounds.top_cell < 11 {
        return;
    }
    let mut widgets = webwidget::list();
    for (id, x, y) in [
        ("clock", 2, bounds.top_cell + 2),
        ("weather", 2, bounds.top_cell + 6),
        ("system", bounds.cols as i32 - 8, bounds.top_cell + 2),
        ("trippers", bounds.cols as i32 - 8, bounds.top_cell + 6),
    ] {
        let Some(i) = widgets.iter().position(|w| w.id == id && !w.hidden && w.x < 0 && w.y < 0) else {
            continue;
        };
        let Some(mut original) = ALL.iter().find(|b| b.id == id).and_then(parse) else { continue };
        let w = &widgets[i];
        original.id = w.id.clone();
        original.x = w.x;
        original.y = w.y;
        original.w = w.w;
        original.h = w.h;
        original.hidden = w.hidden;
        if *w != original {
            continue;
        }
        let target = crate::widgetgrid::Cells { x, y, w: w.w, h: w.h };
        if x < 0
            || x + w.w as i32 > bounds.cols as i32
            || y + w.h as i32 > bounds.bottom_cell
            || widgets.iter().enumerate().any(|(j, other)| {
                j != i
                    && !other.hidden
                    && other.x >= 0
                    && target.overlaps(crate::widgetgrid::Cells { x: other.x, y: other.y, w: other.w, h: other.h })
            })
        {
            continue;
        }
        let mut placed = w.clone();
        placed.x = x;
        placed.y = y;
        if webwidget::save(&placed).is_ok() {
            widgets[i] = placed;
        }
    }
}

fn ensure_in(root: &Path) {
    let marker = root.join(".builtins-v3");
    if !marker.exists() {
        let _ = std::fs::create_dir_all(root);
        // Only the original desktop defaults are installed automatically. The rest are opt-in.
        for b in ALL.iter().take(4) {
            let Some(new) = parse(b) else { continue };
            let d = root.join(b.id);
            // A person may already have a widget or an incomplete folder with this name.
            if b.id == "trippers" && d.exists() {
                continue;
            }
            let old: Option<WebWidget> =
                std::fs::read_to_string(d.join("widget.json")).ok().and_then(|s| serde_json::from_str(&s).ok());
            match old {
                // The shipped web version (small script, same title): swap it for the native one.
                Some(o) if o.kind == Kind::Web && o.title == new.title && shipped_web(&d) => {
                    let w = WebWidget { x: o.x, y: o.y, w: o.w, h: o.h, hidden: o.hidden, ..new };
                    let _ = std::fs::remove_file(d.join("index.html"));
                    let _ = std::fs::remove_file(d.join("app.js"));
                    let _ = std::fs::remove_file(d.join("style.css"));
                    let _ = std::fs::write(d.join("widget.json"), serde_json::to_string_pretty(&w).unwrap_or_default());
                }
                Some(_) => {}
                None => {
                    if std::fs::create_dir_all(&d).is_ok() {
                        let _ = std::fs::write(d.join("widget.json"), b.json);
                    }
                }
            }
        }
        let _ = std::fs::write(marker, "");
    }
    upgrade_v3(root);
}

/// Refresh only an unchanged shipped spec. Keep placement, size and visibility, and never
/// recreate a removed widget or replace a widget the person has edited.
fn upgrade_v3(root: &Path) {
    let marker = root.join(".builtins-v4");
    if marker.exists() {
        return;
    }
    for (b, previous) in ALL.iter().zip(V3) {
        let path = root.join(b.id).join("widget.json");
        let Some(mut current): Option<WebWidget> =
            std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok())
        else {
            continue;
        };
        let Ok(mut original) = serde_json::from_str::<WebWidget>(previous) else { continue };
        original.id = current.id.clone();
        original.x = current.x;
        original.y = current.y;
        original.w = current.w;
        original.h = current.h;
        original.hidden = current.hidden;
        if current != original {
            continue;
        }
        let Some(mut new) = parse(b) else { continue };
        new.id = current.id.clone();
        new.x = current.x;
        new.y = current.y;
        new.w = current.w;
        new.h = current.h;
        new.hidden = current.hidden;
        current = new;
        if let Ok(json) = serde_json::to_string_pretty(&current) {
            let tmp = path.with_extension("json.v4.tmp");
            if std::fs::write(&tmp, json).is_err() || std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(tmp);
                return;
            }
        }
    }
    let _ = std::fs::write(marker, "");
}

/// The widget's page is the one this build used to ship (a short `app.js` that is not the AI's).
fn shipped_web(d: &Path) -> bool {
    std::fs::read_to_string(d.join("app.js")).is_ok_and(|s| s.len() < 1500)
        && std::fs::read_to_string(d.join("index.html")).is_ok_and(|s| s.contains("class=\"label\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgetspec::Declarative;

    #[test]
    fn the_built_ins_are_valid_declarative_widgets() {
        for b in &ALL {
            let w = parse(b).unwrap();
            assert_eq!(webwidget::slug(&w.title), b.id);
            assert_eq!(w.kind, Kind::Declarative);
            assert!(w.x < 0, "built-ins are placed by the host");
            Declarative::parse(w.sources.as_ref(), w.state.as_ref(), w.ui.as_ref(), &w.permissions)
                .unwrap_or_else(|e| panic!("{}: {e}", b.id));
        }
    }

    #[test]
    fn first_run_writes_them_once_and_replaces_shipped_web_ones() {
        let root = std::env::temp_dir().join(format!("trip-builtins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let clock = root.join("clock");
        std::fs::create_dir_all(&clock).unwrap();
        std::fs::write(clock.join("widget.json"), r#"{"title":"Clock","w":10,"h":5,"x":3,"y":4}"#).unwrap();
        std::fs::write(clock.join("index.html"), "<div class=\"label\">Clock</div>").unwrap();
        std::fs::write(clock.join("app.js"), "tick();").unwrap();
        ensure_in(&root);
        for id in ["calendar", "year-in-view", "battery", "memory", "disk-space"] {
            assert!(!root.join(id).exists(), "{id} must remain opt-in");
        }
        let w: WebWidget = serde_json::from_str(&std::fs::read_to_string(clock.join("widget.json")).unwrap()).unwrap();
        assert_eq!((w.kind, w.x, w.y, w.w), (Kind::Declarative, 3, 4, 10));
        assert!(!clock.join("index.html").exists());
        assert!(root.join("system/widget.json").exists() && root.join("weather/widget.json").exists());
        // Removing one afterwards sticks: the marker stops a second run.
        std::fs::remove_dir_all(root.join("system")).unwrap();
        ensure_in(&root);
        assert!(!root.join("system").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upgrades_only_untouched_specs_and_keeps_placement() {
        let root = std::env::temp_dir().join(format!("trip-builtins-upgrade-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".builtins-v3"), "").unwrap();
        for (id, previous) in ALL.iter().map(|b| b.id).zip(V3) {
            let dir = root.join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let mut old: WebWidget = serde_json::from_str(previous).unwrap();
            old.id = id.into();
            old.x = 3;
            old.y = 7;
            old.w = 10;
            old.h = 5;
            old.hidden = true;
            if id == "weather" {
                old.title = "My weather".into();
            }
            std::fs::write(dir.join("widget.json"), serde_json::to_string(&old).unwrap()).unwrap();
        }
        ensure_in(&root);
        let read = |id: &str| -> WebWidget {
            serde_json::from_str(&std::fs::read_to_string(root.join(id).join("widget.json")).unwrap()).unwrap()
        };
        let clock = read("clock");
        assert_eq!((clock.x, clock.y, clock.w, clock.h, clock.hidden), (3, 7, 10, 5, true));
        assert_eq!(clock.ui, parse(&ALL[0]).unwrap().ui);
        assert_eq!(read("weather").title, "My weather");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn first_run_preserves_an_existing_trippers_folder() {
        let root = std::env::temp_dir().join(format!("trip-builtins-trippers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("trippers");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("widget.json"), "custom content").unwrap();
        ensure_in(&root);
        assert_eq!(std::fs::read_to_string(dir.join("widget.json")).unwrap(), "custom content");
        let _ = std::fs::remove_dir_all(root);
    }
}
