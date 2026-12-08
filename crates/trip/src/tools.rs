//! The AI's everyday tools beyond running commands: the web, packages, system info, files,
//! services, widgets, the calendar, settings and the model in use.
//!
//! Each is a typed tool with a short schema (small local models cope better with few, plain
//! fields). Their names use underscores on the wire (`web_search`) and are shown as `web.search`.
//! Risky ones (installing, removing, overwriting, services) ask the person first; what asks is a
//! setting (`ask-before`), and "allow always" turns one kind off.

use crate::agent::Ui;
use crate::{apk, paths, sysx, web, webwidget, widgets};
use serde_json::{Map, Value, json};
use std::sync::atomic::AtomicBool;

/// What a risky tool call wants, for the "needs your ok" box.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    /// The kind it falls under (`installs`, `deletes`, `writes`, `services`, `settings`).
    pub kind: &'static str,
    pub title: String,
    pub lines: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Allow, and stop asking about this kind.
    AllowAlways,
    Deny,
}

impl Decision {
    pub fn allowed(self) -> bool {
        self != Decision::Deny
    }
}

/// The kinds of action that can ask first, with the words Settings shows.
pub const KINDS: [(&str, &str); 5] = [
    ("installs", "installing"),
    ("deletes", "deleting"),
    ("writes", "overwriting files"),
    ("services", "services"),
    ("settings", "changing settings"),
];

fn ask_file() -> std::path::PathBuf {
    paths::config_dir().join("ask-before")
}

/// The kinds that ask first. Everything, until the person changes it.
pub fn ask_before() -> Vec<String> {
    match std::fs::read_to_string(ask_file()) {
        Ok(t) => t.split_whitespace().map(str::to_string).collect(),
        Err(_) => KINDS.iter().map(|k| k.0.to_string()).collect(),
    }
}

pub fn set_ask_before(kinds: &[String]) {
    let f = ask_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, format!("{}\n", kinds.join(" ")));
}

pub fn allow_always(kind: &str) {
    let k: Vec<String> = ask_before().into_iter().filter(|x| x != kind).collect();
    set_ask_before(&k);
}

/// What `widget_create` tells the model. Strict and complete, for a small model.
pub const WIDGET_HELP: &str = "Put a WEB widget on the desktop with ONE call; nothing needs installing. A widget is a small \
web page (HTML + JavaScript) shown on the desktop. Give title, w, h (40 px cells) and html (just the body markup). Style it \
with the built-in tripppin.css classes: .card (padded panel), .label (small uppercase mono caption), .big (large number), \
.muted, .row (flex row), .col, .grow, .btn (button, .btn.signal for the accent), .bar (progress: <div class=bar><i style=width:60%>), \
.cells, .spark. Colours are CSS variables: var(--text) var(--muted) var(--signal) var(--spark) var(--line) var(--panel). \
Never set a page background: it is transparent. JavaScript API: `await tripppin.run(name)` runs a command declared in \
permissions.commands and returns its stdout text; `tripppin.on(name, f)` gets the output of read-only commands that have every_secs \
(NEVER set every_secs on button-click actions like play-pause, next, previous, or toggles—omit every_secs so they only run on click), \
and `tripppin.on('tick', f)` fires every few seconds; `await tripppin.fetch(url)` returns the response text (tripppin.json(url) the parsed JSON), only for hosts \
in permissions.net; `tripppin.open(appOrUrl)`; `tripppin.notify(text)`. Commands are ONE busybox shell line that prints a \
little text and exits (no sudo, apk, loops); test them with exec first. No eval, no iframes, no remote scripts \
(draw charts with CSS or inline SVG). Example: {\"title\":\"cpu\",\"w\":6,\"h\":4,\"html\":\"<div class=card><div class=label>CPU</div>\
<div class=big id=v>--</div><div class=bar><i id=b></i></div><button class='btn signal' id=r>REFRESH</button></div>\",\
\"js\":\"function show(t){const n=parseInt(t);v.textContent=n+'%';b.style.width=n+'%'} \
r.onclick=async()=>show(await tripppin.run('cpu'));tripppin.on('cpu',show);r.click()\",\
\"permissions\":{\"commands\":[{\"name\":\"cpu\",\"cmd\":\"awk '{print int($1*100)}' /proc/loadavg\",\"every_secs\":5}]}}. \
When it succeeds just say so in one sentence.";

/// The tools' JSON schemas, added to the agent's own.
pub fn schemas() -> Vec<Value> {
    let t = |name: &str, desc: &str, props: &[(&str, &str, &str)], req: &[&str]| {
        let p: Map<String, Value> =
            props.iter().map(|(n, ty, d)| (n.to_string(), json!({ "type": ty, "description": d }))).collect();
        json!({"type": "function", "function": {"name": name, "description": desc,
            "parameters": {"type": "object", "properties": p, "required": req}}})
    };
    vec![
        t(
            "web_search",
            "Search the internet. Use this for anything you don't know or that may have changed.",
            &[("query", "string", "What to search for.")],
            &["query"],
        ),
        t(
            "web_read",
            "Open a web page and read its text.",
            &[("url", "string", "A full http(s) address, from web_search.")],
            &["url"],
        ),
        t("pkg_search", "Search installable packages.", &[("query", "string", "Name or what it does.")], &["query"]),
        t(
            "open_app",
            "Open an installed app (a browser, an editor…) full screen, and check its window appeared.",
            &[("name", "string", "The app's name, like chromium or firefox.")],
            &["name"],
        ),
        t(
            "pkg_add",
            "Install packages (asks first). An app it installs is opened and checked on screen.",
            &[("names", "string", "Package names, space separated.")],
            &["names"],
        ),
        t(
            "pkg_remove",
            "Remove packages (asks first).",
            &[("names", "string", "Package names, space separated.")],
            &["names"],
        ),
        t("sys_info", "Memory, cpu, disk, battery, Wi-Fi and the model in use.", &[], &[]),
        t("list_files", "List a folder.", &[("path", "string", "Folder path; ~ is home.")], &["path"]),
        t(
            "service",
            "Check, start, stop or restart a system service (start/stop/restart ask first).",
            &[("name", "string", "Service name."), ("action", "string", "status, start, stop or restart.")],
            &["name", "action"],
        ),
        t(
            "widget_create",
            WIDGET_HELP,
            &[
                ("title", "string", "Short title, letters, numbers, spaces, dashes."),
                ("w", "integer", "Width in 40 px cells, 2 to 16."),
                ("h", "integer", "Height in cells, 2 to 12."),
                ("html", "string", "The widget's body markup (no <html> or <head>), using the tripppin.css classes."),
                ("js", "string", "Optional JavaScript (runs after the html). Use tripppin.run / tripppin.fetch."),
                ("css", "string", "Optional extra CSS."),
                ("permissions", "object", "Optional: {net: [hosts], commands: [{name, cmd, every_secs}]}."),
            ],
            &["title", "w", "h", "html"],
        ),
        t("widget_remove", "Remove a desktop widget.", &[("name", "string", "Its title or id.")], &["name"]),
        t("widget_list", "List the widgets on the desktop: title, id, size, permissions.", &[], &[]),
        t(
            "calendar_add",
            "Add an event to the calendar.",
            &[
                ("title", "string", "What it is."),
                ("when", "string", "Local time as YYYY-MM-DD HH:MM."),
                ("minutes", "integer", "How long, default 60."),
            ],
            &["title", "when"],
        ),
        t(
            "setting",
            "Change a setting: volume (0-100), brightness (0-100), mute (on/off), wifi (value = network name).",
            &[
                ("name", "string", "volume, brightness, mute or wifi."),
                ("value", "string", "The new value."),
                ("password", "string", "Wi-Fi password, if the network has one."),
            ],
            &["name", "value"],
        ),
        t(
            "model_switch",
            "Use another downloaded model for the next message.",
            &[("name", "string", "Part of its name.")],
            &["name"],
        ),
    ]
}

pub const NAMES: &[&str] = &[
    "web_search",
    "web_read",
    "pkg_search",
    "pkg_add",
    "pkg_remove",
    "open_app",
    "sys_info",
    "list_files",
    "service",
    "widget_create",
    "widget_remove",
    "widget_list",
    "calendar_add",
    "setting",
    "model_switch",
];

pub fn is_ext(name: &str) -> bool {
    NAMES.contains(&name)
}

pub fn example(name: &str) -> &'static str {
    match name {
        "web_search" => r#"{"query": "python scraping library comparison"}"#,
        "web_read" => r#"{"url": "https://example.com/docs"}"#,
        "pkg_search" => r#"{"query": "browser"}"#,
        "pkg_add" | "pkg_remove" => r#"{"names": "python3 py3-pip"}"#,
        "open_app" => r#"{"name": "chromium"}"#,
        "list_files" => r#"{"path": "~/Downloads"}"#,
        "service" => r#"{"name": "sshd", "action": "status"}"#,
        "widget_create" => {
            r#"{"title": "disk", "w": 5, "h": 3, "html": "<div class=card><div class=label>DISK</div><div class=big id=v>--</div></div>", "js": "tripppin.on('d', t => v.textContent = t.trim()); tripppin.run('d').then(t => v.textContent = t.trim())", "permissions": {"commands": [{"name": "d", "cmd": "df / | awk 'NR==2{print $5}'", "every_secs": 60}]}}"#
        }
        "widget_remove" => r#"{"name": "uptime"}"#,
        "calendar_add" => r#"{"title": "dentist", "when": "2026-12-01 15:30"}"#,
        "setting" => r#"{"name": "volume", "value": "40"}"#,
        "model_switch" => r#"{"name": "9b"}"#,
        _ => "{}",
    }
}

/// Checks an extension call's fields. Returns the arguments cleaned up, or what to tell the model.
pub fn check(name: &str, args: &Map<String, Value>) -> Result<Value, String> {
    let text = |k: &str| -> Result<String, String> {
        match args.get(k) {
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
            Some(Value::String(_)) => Err(format!("\"{k}\" for {name} is empty.")),
            Some(Value::Array(a)) if k == "names" => {
                Ok(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "))
            }
            Some(Value::Number(n)) => Ok(n.to_string()),
            Some(_) => Err(format!("\"{k}\" for {name} must be a string.")),
            None => Err(format!("{name} needs a \"{k}\" field. For example: {}.", example(name))),
        }
    };
    let opt_num = |k: &str, default: u64| -> Result<u64, String> {
        match args.get(k) {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Number(n)) => {
                n.as_f64().filter(|v| *v >= 0.0).map(|v| v as u64).ok_or(format!("\"{k}\" must be a positive number."))
            }
            Some(Value::String(s)) => s.trim().parse().map_err(|_| format!("\"{k}\" must be a number.")),
            Some(_) => Err(format!("\"{k}\" must be a number.")),
        }
    };
    Ok(match name {
        "web_search" => json!({"query": text("query")?}),
        "web_read" => {
            let url = text("url")?;
            web::check_url(&url).map_err(|e| format!("{e} Use an address from web_search."))?;
            json!({"url": url})
        }
        "pkg_search" => json!({"query": text("query")?}),
        "open_app" => json!({"name": text("name")?}),
        "pkg_add" | "pkg_remove" => {
            let names = text("names")?.replace(',', " ");
            let list: Vec<&str> = names.split_whitespace().collect();
            if list.is_empty() || list.len() > 12 || !list.iter().all(|n| apk::valid_name(n)) {
                return Err("\"names\" must be 1 to 12 package names, like python3 py3-pip.".into());
            }
            json!({"names": list.join(" ")})
        }
        "sys_info" => json!({}),
        "list_files" => json!({"path": text("path")?}),
        "service" => {
            let (n, a) = (text("name")?, text("action")?.to_lowercase());
            if !["status", "start", "stop", "restart"].contains(&a.as_str()) {
                return Err("\"action\" must be status, start, stop or restart.".into());
            }
            if !apk::valid_name(&n) {
                return Err("\"name\" must be a service name like sshd.".into());
            }
            json!({"name": n, "action": a})
        }
        "widget_create" => {
            let spec = widget_spec(args, &text)?;
            json!({"title": spec.title, "w": spec.w, "h": spec.h, "html": spec.html, "js": spec.js, "css": spec.css,
                "permissions": spec.permissions})
        }
        "widget_remove" => json!({"name": text("name")?}),
        "widget_list" => json!({}),
        "calendar_add" => json!({"title": text("title")?, "when": text("when")?, "minutes": opt_num("minutes", 60)?}),
        "setting" => {
            let n = text("name")?.to_lowercase();
            if !["volume", "brightness", "mute", "wifi"].contains(&n.as_str()) {
                return Err("\"name\" must be volume, brightness, mute or wifi.".into());
            }
            let v = text("value")?;
            if matches!(n.as_str(), "volume" | "brightness") && v.trim_end_matches('%').parse::<u8>().is_err() {
                return Err(format!("\"value\" for {n} must be a number from 0 to 100."));
            }
            json!({"name": n, "value": v, "password": args.get("password").and_then(Value::as_str).unwrap_or("")})
        }
        "model_switch" => json!({"name": text("name")?}),
        _ => return Err(format!("There's no tool called \"{name}\".")),
    })
}

/// Reads a widget_create call's fields into a spec (checked).
fn widget_spec(
    args: &Map<String, Value>,
    text: &dyn Fn(&str) -> Result<String, String>,
) -> Result<webwidget::Spec, String> {
    let num = |k: &str, d: u32| -> Result<u32, String> {
        match args.get(k) {
            None | Some(Value::Null) => Ok(d),
            Some(Value::Number(n)) => {
                n.as_f64().filter(|v| *v >= 0.0).map(|v| v as u32).ok_or(format!("\"{k}\" must be a number."))
            }
            Some(Value::String(s)) => s.trim().parse().map_err(|_| format!("\"{k}\" must be a number.")),
            Some(_) => Err(format!("\"{k}\" must be a number.")),
        }
    };
    let opt = |k: &str| -> String { args.get(k).and_then(Value::as_str).unwrap_or("").to_string() };
    let spec = webwidget::Spec {
        title: text("title")?,
        w: num("w", 8)?,
        h: num("h", 4)?,
        html: text("html")?,
        js: opt("js"),
        css: opt("css"),
        permissions: webwidget::parse_permissions(args.get("permissions"))?,
    };
    // The same checks the folder gets, so the model hears what to fix before anything is written.
    webwidget::validate(&spec)?;
    Ok(spec)
}

/// The same, from the cleaned-up arguments `check` produced.
fn widget_spec_of(a: &Value) -> Result<webwidget::Spec, String> {
    let g = |k: &str| a[k].as_str().unwrap_or("").to_string();
    Ok(webwidget::Spec {
        title: g("title"),
        w: a["w"].as_u64().unwrap_or(8) as u32,
        h: a["h"].as_u64().unwrap_or(4) as u32,
        html: g("html"),
        js: g("js"),
        css: g("css"),
        permissions: webwidget::parse_permissions(Some(&a["permissions"]))?,
    })
}

fn s<'a>(a: &'a Value, k: &str) -> &'a str {
    a[k].as_str().unwrap_or("")
}

/// The label and one-line detail shown for a call.
pub fn describe(name: &str, a: &Value) -> (String, String) {
    let label = name.replacen('_', ".", 1);
    let detail = match name {
        "web_search" | "pkg_search" => format!("\"{}\"", s(a, "query")),
        "web_read" => s(a, "url").to_string(),
        "pkg_add" | "pkg_remove" => s(a, "names").to_string(),
        "list_files" => s(a, "path").to_string(),
        "service" => format!("{} {}", s(a, "name"), s(a, "action")),
        "widget_create" => format!("{} {}x{} cells", s(a, "title"), a["w"], a["h"]),
        "widget_remove" | "model_switch" | "open_app" => s(a, "name").to_string(),
        "calendar_add" => format!("{} at {}", s(a, "title"), s(a, "when")),
        "setting" => format!("{} {}", s(a, "name"), s(a, "value")),
        _ => String::new(),
    };
    (label, detail)
}

/// The shell command a call runs, for the tools that are one (they go through the agent's exec).
pub fn to_exec(name: &str, a: &Value) -> Option<String> {
    let names: Vec<String> = s(a, "names").split_whitespace().map(str::to_string).collect();
    match name {
        "pkg_add" => Some(apk::add_command(&names)),
        "pkg_remove" => Some(apk::del_command(&names)),
        "service" if s(a, "action") != "status" => {
            Some(format!("{}rc-service {} {}", apk::privilege(), s(a, "name"), s(a, "action")))
        }
        _ => None,
    }
}

/// Whether a tool call asks first, and what to show.
/// What a call would ask before running, whatever the person chose to be asked about.
fn confirm_for(name: &str, a: &Value) -> Option<Confirm> {
    let c = match name {
        "pkg_add" => Confirm {
            kind: "installs",
            title: format!("Install {} package{}?", s(a, "names").split_whitespace().count(), plural(s(a, "names"))),
            lines: vec![
                ("packages".into(), s(a, "names").into()),
                ("from".into(), "alpine, signed".into()),
                ("undo".into(), "pkg.remove, any time".into()),
            ],
        },
        "pkg_remove" => Confirm {
            kind: "deletes",
            title: format!("Remove {}?", s(a, "names")),
            lines: vec![("packages".into(), s(a, "names").into())],
        },
        "service" if s(a, "action") != "status" => Confirm {
            kind: "services",
            title: format!("{} {}?", capital(s(a, "action")), s(a, "name")),
            lines: vec![("service".into(), s(a, "name").into()), ("action".into(), s(a, "action").into())],
        },
        "setting" if s(a, "name") == "wifi" => Confirm {
            kind: "settings",
            title: format!("Connect to {}?", s(a, "value")),
            lines: vec![("network".into(), s(a, "value").into())],
        },
        _ => return None,
    };
    Some(c)
}

pub fn needs_ok(name: &str, a: &Value) -> Option<Confirm> {
    confirm_for(name, a).filter(asked)
}

/// Whether the person wants to be asked about this kind of step.
fn asked(c: &Confirm) -> bool {
    ask_before().iter().any(|k| k == c.kind)
}

fn plural(names: &str) -> &'static str {
    if names.split_whitespace().count() == 1 { "" } else { "s" }
}

fn capital(w: &str) -> String {
    let mut c = w.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// Confirmation for the agent's older tools: exec (by what the command does) and write_file.
/// What a shell command would ask before running, whatever the person chose to be asked about.
fn classify_exec(command: &str) -> Option<Confirm> {
    let words: Vec<&str> =
        command.split(|c: char| c.is_whitespace() || ";&|".contains(c)).filter(|w| !w.is_empty()).collect();
    let has = |w: &str| words.contains(&w);
    let kind = if (has("apk") && (has("add") || has("upgrade") || has("fix"))) || has("pip") && has("install") {
        "installs"
    } else if has("rm")
        || has("rmdir")
        || has("shred")
        || (has("apk") && has("del"))
        || crate::permissions::is_risky(command)
    {
        "deletes"
    } else if has("rc-service") || has("rc-update") || has("reboot") || has("poweroff") || has("shutdown") {
        "services"
    } else if has("mv") || has("dd") || has("tee") {
        "writes"
    } else {
        return None;
    };
    let c = Confirm {
        kind,
        title: match kind {
            "installs" => "Install software?",
            "deletes" => "Delete something?",
            "services" => "Change a service?",
            _ => "Move or overwrite files?",
        }
        .into(),
        lines: vec![("command".into(), command.lines().next().unwrap_or("").chars().take(100).collect())],
    };
    Some(c)
}

pub fn needs_ok_exec(command: &str) -> Option<Confirm> {
    classify_exec(command).filter(asked)
}

pub fn needs_ok_write(path: &str) -> Option<Confirm> {
    let p = paths::expand(path);
    let outside = std::env::var_os("HOME").is_some_and(|h| !p.starts_with(h));
    if !(p.exists() || outside) {
        return None;
    }
    let c = Confirm {
        kind: "writes",
        title: "Overwrite a file?".into(),
        lines: vec![
            ("file".into(), path.into()),
            ("exists".into(), if p.exists() { "yes, it's replaced".into() } else { "no, new file".into() }),
        ],
    };
    Some(c).filter(asked)
}

/// Runs the tools that aren't a shell command.
pub fn run(name: &str, a: &Value, _cancel: &AtomicBool, _ui: &mut dyn Ui) -> String {
    match name {
        "web_search" => match web::search(s(a, "query"), 8) {
            Ok(h) if h.is_empty() => format!("No results for \"{}\". Try different words.", s(a, "query")),
            Ok(h) => web::format_hits(&h),
            Err(e) => format!("Error: search failed: {e:#}. Check the internet connection."),
        },
        "web_read" => match web::read(s(a, "url")) {
            Ok(t) if t.trim().is_empty() => "The page has no readable text.".into(),
            Ok(t) => t,
            Err(e) => format!("Error: {e:#}"),
        },
        "pkg_search" => {
            let hits = apk::search(s(a, "query"));
            if hits.is_empty() {
                return format!("No packages found for \"{}\".", s(a, "query"));
            }
            hits.iter()
                .take(12)
                .map(|p| {
                    format!(
                        "{}{}{}: {}",
                        p.name,
                        if p.gui { " [app]" } else { "" },
                        if p.installed { " [installed]" } else { "" },
                        p.desc
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        "sys_info" => sys_info(),
        "list_files" => list_files(s(a, "path")),
        "service" => {
            let out = {
                use crate::quiet::Limited;
                crate::quiet::command("rc-service").args([s(a, "name"), "status"]).out()
            };
            match out {
                Ok(o) => format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
                    .trim()
                    .to_string(),
                Err(e) => format!("Error: rc-service didn't start: {e}"),
            }
        }
        "widget_create" => match widget_spec_of(a).and_then(|spec| webwidget::create(&spec)) {
            Ok(w) => format!(
                "Added the widget \"{}\" to the desktop ({}x{} cells). The person can drag it in arrange mode \
(Super+W) and resize it. If it doesn't appear within a few seconds, the widget host is not running.",
                w.title, w.w, w.h
            ),
            Err(e) => format!("Error: {e}"),
        },
        "widget_remove" => {
            if webwidget::remove(s(a, "name")) {
                format!("Removed the widget \"{}\".", s(a, "name"))
            } else {
                format!("Error: no widget called \"{}\".", s(a, "name"))
            }
        }
        "widget_list" => webwidget::describe_all(),
        "calendar_add" => widgets::add_event(s(a, "title"), s(a, "when"), a["minutes"].as_u64().unwrap_or(60) as u32)
            .unwrap_or_else(|e| format!("Error: {e}")),
        "setting" => setting(a),
        "open_app" => match crate::apps::find(s(a, "name")).and_then(|e| crate::apps::open(&e)) {
            Ok(t) => t,
            Err(e) => format!("Error: {e}"),
        },
        "model_switch" => model_switch(s(a, "name")),
        _ => format!("Error: no tool called {name}."),
    }
}

fn setting(a: &Value) -> String {
    let v = s(a, "value");
    let pct = || v.trim_end_matches('%').parse::<u8>().unwrap_or(50).min(100);
    let ok = |done: bool, what: String| if done { what } else { format!("Error: couldn't change {}.", s(a, "name")) };
    match s(a, "name") {
        "volume" => ok(sysx::set_volume(pct()), format!("Volume is now {}%.", pct())),
        "brightness" => ok(sysx::set_brightness(pct()), format!("Brightness is now {}%.", pct())),
        "mute" => {
            let on = matches!(v, "on" | "true" | "1" | "yes");
            ok(sysx::set_mute(on), format!("Sound is {}.", if on { "muted" } else { "on" }))
        }
        "wifi" => match sysx::wifi_connect(v, Some(s(a, "password"))) {
            Ok(()) => format!("Connected to {v}."),
            Err(e) => format!("Error: couldn't connect to {v}: {e}"),
        },
        _ => "Error: unknown setting.".into(),
    }
}

fn model_switch(name: &str) -> String {
    let want = name.to_lowercase();
    let Ok(models) = crate::models::list() else { return "Error: can't read the model list.".into() };
    let Some(m) = models.iter().find(|m| m.installed && m.tier.model.to_lowercase().contains(&want)) else {
        let have: Vec<String> = models.iter().filter(|m| m.installed).map(|m| m.tier.model.clone()).collect();
        return format!(
            "Error: no downloaded model matches \"{name}\". Downloaded: {}.",
            if have.is_empty() { "none".into() } else { have.join(", ") }
        );
    };
    match crate::models::activate(&m.tier) {
        Ok(()) => format!("Now using {} (applies to the next message).", m.tier.model),
        Err(e) => format!("Error: {e:#}"),
    }
}

fn list_files(path: &str) -> String {
    let p = paths::expand(path);
    let Ok(rd) = std::fs::read_dir(&p) else { return format!("Error: can't open {path}.") };
    let mut rows: Vec<(bool, String, u64)> = rd
        .flatten()
        .map(|e| {
            let m = e.metadata().ok();
            (
                m.as_ref().is_some_and(|m| m.is_dir()),
                e.file_name().to_string_lossy().into_owned(),
                m.map_or(0, |m| m.len()),
            )
        })
        .collect();
    rows.sort_by_key(|a| (!a.0, a.1.to_lowercase()));
    let total = rows.len();
    let mut out: Vec<String> = rows
        .iter()
        .take(60)
        .map(|(d, n, sz)| if *d { format!("{n}/") } else { format!("{n}  {}", apk::size_words(*sz)) })
        .collect();
    if total > 60 {
        out.push(format!("… and {} more", total - 60));
    }
    if out.is_empty() { "(empty folder)".into() } else { out.join("\n") }
}

pub fn sys_info() -> String {
    let mut prev = sysx::CpuCounters::default();
    let mut snap = sysx::Snapshot::default();
    snap = sysx::read_fast(&mut prev, &snap);
    sysx::read_slow(&mut snap);
    let (model, local) = crate::models::model_label();
    let mut out = vec![
        format!("host     {}", sysx::hostname()),
        format!(
            "memory   {:.1} of {:.1} GB used",
            snap.mem_used_kib as f64 / 1048576.0,
            snap.mem_total_kib as f64 / 1048576.0
        ),
        format!("load     {}", snap.load),
        format!("disk     {} of {} used", apk::size_words(snap.disk_used), apk::size_words(snap.disk_total)),
    ];
    if let Some((p, c)) = snap.battery {
        out.push(format!("battery  {p}%{}", if c { " charging" } else { "" }));
    }
    if let Some(w) = sysx::wifi_status() {
        out.push(format!("wi-fi    {w}"));
    }
    out.push(format!("model    {model} ({})", if local { "on this computer" } else { "cloud" }));
    if let Ok(k) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
        out.push(format!("kernel   {}", k.trim()));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn every_tool_has_a_schema_and_an_example_that_passes() {
        let tools = schemas();
        assert_eq!(tools.len(), NAMES.len());
        for n in NAMES {
            assert!(tools.iter().any(|t| t["function"]["name"] == *n), "{n} has no schema");
            let ex: Value = serde_json::from_str(example(n)).unwrap();
            assert!(check(n, ex.as_object().unwrap()).is_ok(), "example for {n} fails its own check");
        }
        // Compact: all extra schemas together stay small for small models.
        assert!(Value::Array(tools).to_string().len() < 8000);
    }

    #[test]
    fn checks_arguments() {
        assert!(check("web_search", &obj(json!({}))).unwrap_err().contains("needs a \"query\""));
        assert!(check("web_read", &obj(json!({"url": "file:///etc/passwd"}))).is_err());
        assert!(check("pkg_add", &obj(json!({"names": "-rf /"}))).is_err());
        assert_eq!(check("pkg_add", &obj(json!({"names": ["a", "b"]}))).unwrap(), json!({"names": "a b"}));
        assert_eq!(check("pkg_add", &obj(json!({"names": "a, b"}))).unwrap(), json!({"names": "a b"}));
        assert!(check("service", &obj(json!({"name": "sshd", "action": "explode"}))).is_err());
        assert!(check("setting", &obj(json!({"name": "volume", "value": "loud"}))).is_err());
        let ok = check("widget_create", &obj(json!({"title": "up", "w": 4, "h": 3, "html": "<p>x</p>"}))).unwrap();
        assert_eq!((ok["w"].as_u64(), ok["h"].as_u64()), (Some(4), Some(3)));
        let err = |v: Value| check("widget_create", &obj(v)).unwrap_err();
        assert!(err(json!({"title": "../x", "html": "x"})).contains("title"));
        assert!(err(json!({"title": "a", "html": "x", "w": 40})).contains("2 to 16"));
        assert!(err(json!({"title": "a", "html": "x", "h": 1})).contains("2 to 12"));
        assert!(err(json!({"title": "a"})).contains("needs a \"html\""));
        assert!(err(json!({"title": "a", "html": "<script>eval(1)</script>"})).contains("eval"));
        assert!(err(json!({"title": "a", "html": "x", "permissions": {"net": ["https://x.com/a"]}})).contains("host"));
    }

    #[test]
    fn labels_use_dots() {
        let (l, d) = describe("web_search", &json!({"query": "rust"}));
        assert_eq!((l.as_str(), d.as_str()), ("web.search", "\"rust\""));
        assert_eq!(describe("pkg_add", &json!({"names": "a b"})).0, "pkg.add");
        assert_eq!(describe("sys_info", &json!({})).0, "sys.info");
    }

    #[test]
    fn installs_and_removals_ask_and_are_commands() {
        let a = json!({"names": "python3 py3-pip"});
        let c = confirm_for("pkg_add", &a).unwrap();
        assert_eq!(c.kind, "installs");
        assert_eq!(c.title, "Install 2 packages?");
        assert!(to_exec("pkg_add", &a).unwrap().contains("apk add --no-progress python3 py3-pip"));
        assert_eq!(confirm_for("pkg_remove", &a).unwrap().kind, "deletes");
        assert!(confirm_for("service", &json!({"name": "sshd", "action": "status"})).is_none());
        assert_eq!(confirm_for("service", &json!({"name": "sshd", "action": "stop"})).unwrap().kind, "services");
        assert!(confirm_for("web_search", &json!({"query": "x"})).is_none());
        assert!(to_exec("service", &json!({"name": "sshd", "action": "status"})).is_none());
    }

    #[test]
    fn shell_commands_are_classified() {
        let kind = |c: &str| classify_exec(c).map(|c| c.kind);
        assert_eq!(kind("apk add git"), Some("installs"));
        assert_eq!(kind("doas apk del git"), Some("deletes"));
        assert_eq!(kind("rm -rf ~/x"), Some("deletes"));
        assert_eq!(kind("rc-service sshd restart"), Some("services"));
        assert_eq!(kind("mv a b"), Some("writes"));
        assert_eq!(kind("ls -la"), None);
        assert_eq!(kind("grep apk notes.txt"), None);
    }

    #[test]
    fn lists_a_folder() {
        let out = list_files("/");
        assert!(out.lines().count() > 3);
        assert!(list_files("/definitely/not/here").starts_with("Error"));
    }
}
