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

const ALL: [Builtin; 3] = [
    Builtin { id: "clock", json: include_str!("../builtins/clock.json") },
    Builtin { id: "system", json: include_str!("../builtins/system.json") },
    Builtin { id: "weather", json: include_str!("../builtins/weather.json") },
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
    let Some(mut w) = ALL.iter().find(|x| x.id == id).and_then(parse) else { return false };
    let others = webwidget::list();
    (w.x, w.y) = webwidget::place_in(&others, w.w, w.h, b);
    webwidget::save(&w).is_ok()
}

/// First run: writes the built-ins. Old web versions of them are replaced (keeping their place).
pub fn ensure() {
    ensure_in(&webwidget::dir());
}

fn ensure_in(root: &Path) {
    let marker = root.join(".builtins-v3");
    if marker.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(root);
    for b in &ALL {
        let Some(new) = parse(b) else { continue };
        let d = root.join(b.id);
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
}
