//! `trip check`: validates a native widget the way the desktop would run it, so an author (a
//! person or the AI) sees its own result. It parses the spec, reads each data source once with a
//! timeout, renders a script widget with that real data, lists readable errors, and asks the
//! desktop's own renderer (`tripppin-desktop widget-preview`) for a PNG of the result.

use crate::webwidget::{self, Kind, WebWidget};
use crate::widgetspec::{self, Declarative};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long all the data sources together may take.
const SOURCES_BUDGET: Duration = Duration::from_secs(15);
/// How long the preview renderer may take.
const PREVIEW_BUDGET: Duration = Duration::from_secs(25);

/// What the script tier does not have, and what to do instead.
const MISSING: &[(&str, &str)] = &[
    (
        "DOMParser",
        "there is no DOM or XML parser; read the data as JSON (a fetch source with format json) or pick text out with string methods",
    ),
    ("document.", "there is no document"),
    ("window.", "there is no window"),
    ("XMLHttpRequest", "scripts cannot use the network; add a \"fetch\" source and read it from `data`"),
    ("fetch(", "scripts cannot use the network; add a \"fetch\" source and read it from `data`"),
    ("setTimeout", "there are no timers; sources refresh on their own (every_secs)"),
    ("setInterval", "there are no timers; sources refresh on their own (every_secs)"),
    ("localStorage", "there is no storage; keep values in `state`"),
    ("require(", "there are no modules; put everything in main.js"),
];

#[derive(Debug, Default)]
pub struct Report {
    pub title: String,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// What each source gave, as the widget will see it.
    pub data: Map<String, Value>,
    pub preview: Option<PathBuf>,
    /// Why there is no preview, when there is none.
    pub preview_note: Option<String>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// Readable text: errors, warnings, the data each source gave, and where the preview is.
    pub fn text(&self) -> String {
        let mut o = String::new();
        let head = if self.ok() { "OK" } else { "ERRORS" };
        o.push_str(&format!("{head}: widget \"{}\"\n", self.title));
        for e in &self.errors {
            o.push_str(&format!("  error: {e}\n"));
        }
        for w in &self.warnings {
            o.push_str(&format!("  warning: {w}\n"));
        }
        for (k, v) in &self.data {
            let s = widgetspec::show(v);
            let s: String = s.chars().take(80).collect::<String>().replace('\n', " ");
            o.push_str(&format!("  data {k}: {s}\n"));
        }
        match (&self.preview, &self.preview_note) {
            (Some(p), _) => o.push_str(&format!("  preview: {}\n", p.display())),
            (None, Some(n)) => o.push_str(&format!("  preview: none ({n})\n")),
            _ => {}
        }
        o
    }
}

/// Finds a widget by id or title, or reads one from a folder or a `widget.json` path.
pub fn resolve(arg: &str) -> Result<(WebWidget, String), String> {
    let p = crate::paths::expand(arg);
    let folder = if p.is_dir() {
        Some(p.clone())
    } else if p.file_name().is_some_and(|n| n == "widget.json") && p.is_file() {
        p.parent().map(Path::to_path_buf)
    } else {
        None
    };
    if let Some(d) = folder {
        let text = std::fs::read_to_string(d.join("widget.json"))
            .map_err(|e| format!("can't read {}: {e}", d.join("widget.json").display()))?;
        let mut w: WebWidget =
            serde_json::from_str(&text).map_err(|e| format!("{} is not a valid widget.json: {e}", d.display()))?;
        if w.id.is_empty() {
            w.id = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        }
        let script = std::fs::read_to_string(d.join("main.js")).unwrap_or_default();
        return Ok((w, script));
    }
    let w = webwidget::read(arg)
        .or_else(|| webwidget::read(&webwidget::slug(arg)))
        .ok_or_else(|| format!("no widget called \"{arg}\", and it is not a widget folder."))?;
    let script = std::fs::read_to_string(webwidget::dir_of(&w.id).join("main.js")).unwrap_or_default();
    Ok((w, script))
}

/// Reads every source once, in parallel, each with its own timeout and all within a budget.
fn read_sources(sources: &[widgetspec::Source], net: &[String], r: &mut Report) {
    let (tx, rx) = mpsc::channel();
    for (i, s) in sources.iter().enumerate() {
        let (s, net, tx) = (s.clone(), net.to_vec(), tx.clone());
        std::thread::spawn(move || {
            let t = Instant::now();
            let _ = tx.send((i, crate::widgetsrc::read(&s, &net), t.elapsed()));
        });
    }
    drop(tx);
    let end = Instant::now() + SOURCES_BUDGET;
    let mut got = vec![false; sources.len()];
    while let Ok((i, res, took)) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
        got[i] = true;
        let name = &sources[i].name;
        match res {
            Ok(v) => {
                if v.is_null() || v == json!("") || v == json!([]) {
                    r.warnings.push(format!(
                        "source \"{name}\" returned nothing; the command printed no output or the path matched an empty value."
                    ));
                }
                if took > Duration::from_secs(5) {
                    r.warnings.push(format!(
                        "source \"{name}\" took {:.0}s; it may time out on the desktop.",
                        took.as_secs_f64()
                    ));
                }
                r.data.insert(name.clone(), v);
            }
            Err(e) => {
                r.errors.push(format!("source \"{name}\" failed: {e}"));
                r.data.insert(name.clone(), Value::Null);
            }
        }
        if got.iter().all(|g| *g) {
            break;
        }
    }
    for (i, g) in got.iter().enumerate() {
        if !g {
            r.errors.push(format!(
                "source \"{}\" didn't answer within {}s.",
                sources[i].name,
                SOURCES_BUDGET.as_secs()
            ));
            r.data.insert(sources[i].name.clone(), Value::Null);
        }
    }
}

/// Which names the script uses that scripts don't have.
fn missing_apis(code: &str) -> Vec<String> {
    MISSING
        .iter()
        .filter(|(k, _)| code.lines().any(|l| !l.trim_start().starts_with("//") && l.contains(k)))
        .map(|(k, why)| format!("main.js uses {}, but {why}.", k.trim_end_matches(['.', '('])))
        .collect()
}

/// Checks a widget: the spec, the data sources, the render. With `png`, also draws a preview there.
pub fn run(w: &WebWidget, script: &str, png: Option<&Path>) -> Report {
    let mut r = Report { title: w.title.clone(), ..Default::default() };
    let perms = &w.permissions;
    let mut out: Option<Value> = None;
    match w.kind {
        Kind::Web => {
            r.errors.push("this is a web widget; web widgets are not supported any more. Rebuild it as kind \"declarative\" or \"script\".".into());
            return r;
        }
        Kind::Declarative => match Declarative::parse(w.sources.as_ref(), w.state.as_ref(), w.ui.as_ref(), perms) {
            Ok(d) => read_sources(&d.sources, &perms.net, &mut r),
            Err(e) => r.errors.push(e),
        },
        Kind::Script => match widgetspec::parse_data(w.sources.as_ref(), w.state.as_ref(), perms) {
            Err(e) => r.errors.push(e),
            Ok((sources, state)) => {
                read_sources(&sources, &perms.net, &mut r);
                let found = missing_apis(script);
                if script.trim().is_empty() {
                    r.errors.push("main.js is empty or missing.".into());
                } else {
                    match crate::widgetjs::check(script, &Value::Object(state.clone()), &Value::Object(r.data.clone()))
                    {
                        Err(e) => {
                            r.errors.push(format!("script: {e}"));
                            r.errors.extend(found);
                        }
                        Ok(v) => {
                            r.warnings.extend(found);
                            match widgetspec::parse_out(&v, &sources, &state, perms) {
                                Ok(_) => out = Some(v),
                                Err(e) => r.errors.push(format!("render output: {e}")),
                            }
                        }
                    }
                }
            }
        },
    }
    if let Some(png) = png {
        if r.ok() {
            match preview(w, &r.data, out.as_ref(), png) {
                Ok(()) => r.preview = Some(png.to_path_buf()),
                Err(e) => r.preview_note = Some(e),
            }
        } else {
            r.preview_note = Some("fix the errors first".into());
        }
    }
    r
}

/// Where previews go.
pub fn preview_path(id: &str) -> PathBuf {
    crate::paths::cache_dir().join("check").join(format!("{id}.png"))
}

/// The desktop binary that draws widgets: next to this one, or on the PATH.
fn desktop_bin() -> Option<PathBuf> {
    let name = "tripppin-desktop";
    let near = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name)));
    near.filter(|p| p.is_file()).or_else(|| {
        std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|c| c.is_file()))
    })
}

/// Asks `tripppin-desktop widget-preview` to draw the widget with this data into `png`.
fn preview(w: &WebWidget, data: &Map<String, Value>, out: Option<&Value>, png: &Path) -> Result<(), String> {
    let bin = desktop_bin().ok_or("tripppin-desktop isn't installed here, so nothing can draw the widget")?;
    let dir = png.parent().ok_or("bad preview path")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let input = png.with_extension("json");
    let body = json!({"widget": w, "data": data, "out": out});
    std::fs::write(&input, body.to_string()).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(png);
    let mut child = std::process::Command::new(bin)
        .arg("widget-preview")
        .arg(&input)
        .arg("--shot")
        .arg(png)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't start the preview: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < PREVIEW_BUDGET => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let _ = std::fs::remove_file(&input);
    if png.is_file() { Ok(()) } else { Err("the preview didn't draw (is a display available?)".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script_widget(js: &str) -> (WebWidget, String) {
        let w: WebWidget = serde_json::from_value(json!({
            "title": "news", "w": 8, "h": 4, "kind": "script",
            "sources": [{"name": "feed", "cmd": "echo '<rss><item>hi</item></rss>'", "every_secs": 60}]
        }))
        .unwrap();
        (w, js.to_string())
    }

    #[test]
    fn a_widget_using_domparser_is_reported_with_what_to_do() {
        let (w, js) = script_widget(
            "function render(s, d) { var x = new DOMParser().parseFromString(d.feed, 'text/xml'); return {type:'label', text:'x'}; }",
        );
        let r = run(&w, &js, None);
        assert!(!r.ok());
        let t = r.text();
        assert!(t.contains("ERRORS") && t.contains("DOMParser") && t.contains("no DOM"), "{t}");
        // The data was still read once.
        assert!(r.data["feed"].as_str().unwrap().contains("<rss>"));
    }

    #[test]
    fn a_good_script_renders_with_real_data() {
        let (w, js) = script_widget("function render(s, d) { return {type:'label', text: d.feed}; }");
        let r = run(&w, &js, None);
        assert!(r.ok(), "{}", r.text());
        assert!(r.text().starts_with("OK"));
    }

    #[test]
    fn failing_sources_and_bad_specs_are_errors() {
        let w: WebWidget = serde_json::from_value(json!({
            "title": "bad", "kind": "declarative",
            "sources": [{"name": "a", "cmd": "echo nope", "every_secs": 60, "format": "json"}],
            "ui": {"type": "label", "text": "$a"}
        }))
        .unwrap();
        let r = run(&w, "", None);
        assert!(r.errors.iter().any(|e| e.contains("source \"a\"")), "{}", r.text());
        let w: WebWidget = serde_json::from_value(json!({
            "title": "bad", "kind": "declarative", "ui": {"type": "nope"}
        }))
        .unwrap();
        assert!(!run(&w, "", None).ok());
    }

    #[test]
    fn finds_a_widget_in_a_folder() {
        let d = std::env::temp_dir().join(format!("trip-check-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("widget.json"), r#"{"title":"t","kind":"script"}"#).unwrap();
        std::fs::write(d.join("main.js"), "function render(){return {type:'label',text:'a'}}").unwrap();
        let (w, js) = resolve(d.to_str().unwrap()).unwrap();
        assert_eq!((w.kind, js.contains("render")), (Kind::Script, true));
        assert!(resolve("/no/such/widget-xyz").is_err());
        std::fs::remove_dir_all(&d).ok();
    }
}
