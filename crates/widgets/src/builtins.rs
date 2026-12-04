//! CLOCK, WEATHER and SYSTEM: shipped inside the host, copied to the widgets folder the first
//! time (and only the first time, so removing one sticks).

use std::path::Path;
use trip::webwidget;

struct Builtin {
    id: &'static str,
    json: &'static str,
    html: &'static str,
    js: &'static str,
}

const ALL: [Builtin; 3] = [
    Builtin {
        id: "clock",
        json: include_str!("../builtins/clock/widget.json"),
        html: include_str!("../builtins/clock/index.html"),
        js: include_str!("../builtins/clock/app.js"),
    },
    Builtin {
        id: "weather",
        json: include_str!("../builtins/weather/widget.json"),
        html: include_str!("../builtins/weather/index.html"),
        js: include_str!("../builtins/weather/app.js"),
    },
    Builtin {
        id: "system",
        json: include_str!("../builtins/system/widget.json"),
        html: include_str!("../builtins/system/index.html"),
        js: include_str!("../builtins/system/app.js"),
    },
];

pub fn ensure() {
    ensure_in(&webwidget::dir());
}

fn ensure_in(root: &Path) {
    let marker = root.join(".builtins-v2");
    if marker.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(root);
    for b in &ALL {
        let d = root.join(b.id);
        if d.exists() {
            continue;
        }
        if std::fs::create_dir_all(&d).is_ok() {
            let _ = std::fs::write(d.join("index.html"), b.html);
            let _ = std::fs::write(d.join("app.js"), b.js);
            let _ = std::fs::write(d.join("widget.json"), b.json);
        }
    }
    let _ = std::fs::write(marker, "");
    // The host places any widget without a position when it loads them.
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtins_are_valid_widgets() {
        for b in &super::ALL {
            let w: trip::webwidget::WebWidget = serde_json::from_str(b.json).unwrap();
            assert_eq!(trip::webwidget::slug(&w.title), b.id);
            assert!(w.x < 0 && b.html.contains("app.js"));
        }
    }
}
