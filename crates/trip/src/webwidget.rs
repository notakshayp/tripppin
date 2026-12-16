//! Web widgets (format v2): a folder `~/.local/share/tripppin/widgets/<id>/` with `widget.json`
//! (title, size, place, permissions) and `index.html` (plus optional `app.js` and `style.css`).
//! The widget host (`tripppin-widgets`) shows each one in a web view; the agent writes them with
//! `widget_create`. This module is the format, its checks, and the folder operations.

use crate::paths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Widgets are placed and sized on a grid of this many pixels.
pub const CELL: u32 = 40;
pub const MIN_W: u32 = 2;
pub const MAX_W: u32 = 16;
pub const MIN_H: u32 = 2;
/// The person can resize past what the agent may ask for, up to the screen.
pub const LIMIT_W: u32 = 80;
pub const LIMIT_H: u32 = 45;
pub const MAX_H: u32 = 12;
/// How wide the desktop is assumed to be, in cells, when placing a new widget.
pub const DESK_COLS: u32 = 32;
pub const DESK_ROWS: u32 = 18;
/// The desktop Ask control and its bottom padding occupy this many grid rows.
pub const ASK_ROWS: i32 = 3;
pub const MAX_COMMAND: usize = 600;
pub const MAX_HTML: usize = 40_000;
pub const MAX_JS: usize = 40_000;
pub const MAX_CSS: usize = 20_000;
pub const MIN_EVERY_SECS: u64 = 5;
const MAX_HOSTS: usize = 8;
const MAX_COMMANDS: usize = 8;

/// Visible widget work area on the desktop, in grid cells (`top_cell..bottom_cell`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub cols: u32,
    pub rows: u32,
    pub top_cell: i32,
    pub bottom_cell: i32,
}

impl Default for Bounds {
    fn default() -> Self {
        Self { cols: DESK_COLS, rows: DESK_ROWS, top_cell: 1, bottom_cell: (DESK_ROWS as i32) - ASK_ROWS }
    }
}

/// Parses `hyprctl monitors -j` into cell bounds, leaving room for the top bar and bottom dock.
pub fn parse_bounds(json: &str) -> Option<Bounds> {
    let v: Value = serde_json::from_str(json).ok()?;
    let all = v.as_array()?;
    let m = all.iter().find(|m| m["focused"].as_bool().unwrap_or(false)).or_else(|| all.first())?;
    let scale = m["scale"].as_f64().unwrap_or(1.0).max(0.1);
    let lw = m["width"].as_f64()? / scale;
    let lh = m["height"].as_f64()? / scale;
    if lw <= 0.0 || lh <= 0.0 {
        return None;
    }
    let cell = CELL as f64;
    let cols = (lw / cell).floor().max(8.0) as u32;
    let rows = (lh / cell).floor().max(6.0) as u32;
    let res_top = m["reserved"].get(1).and_then(Value::as_f64).unwrap_or(40.0).max(0.0);
    let res_bottom = m["reserved"].get(3).and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
    let top_cell = ((res_top / cell).ceil() as i32).max(1);
    let bottom_reserved = ((res_bottom / cell).ceil() as i32).max(ASK_ROWS);
    let bottom_cell = (rows as i32 - bottom_reserved).clamp(top_cell + MIN_H as i32, rows as i32);
    Some(Bounds { cols, rows, top_cell, bottom_cell })
}

/// Live desktop work area from Hyprland, or sensible defaults off-compositor.
pub fn desktop_bounds() -> Bounds {
    #[cfg(target_os = "linux")]
    {
        use crate::quiet::{self, Limited};
        if let Ok(o) = quiet::command("hyprctl").args(["monitors", "-j"]).out()
            && let Some(b) = parse_bounds(&String::from_utf8_lossy(&o.stdout))
        {
            return b;
        }
    }
    Bounds::default()
}

/// True for the Hyprland events after which the focused desktop may have gained or lost windows.
pub fn desktop_event(line: &str) -> bool {
    let name = line.split(">>").next().unwrap_or_default();
    matches!(
        name,
        "workspace" | "workspacev2" | "focusedmon" | "openwindow" | "closewindow" | "movewindow" | "movewindowv2"
    )
}

/// Reads the window count out of `hyprctl activeworkspace -j`.
pub fn parse_windows(json: &str) -> Option<u64> {
    serde_json::from_str::<Value>(json).ok()?["windows"].as_u64()
}

/// Whether windows cover the focused desktop, so the widgets (which belong on the empty widget
/// screen) should be hidden. `false` when Hyprland cannot be asked.
pub fn desktop_covered() -> bool {
    #[cfg(target_os = "linux")]
    {
        use crate::quiet::{self, Limited};
        if let Ok(o) = quiet::command("hyprctl").args(["activeworkspace", "-j"]).out() {
            return parse_windows(&String::from_utf8_lossy(&o.stdout)).is_some_and(|n| n > 0);
        }
    }
    false
}

/// A command a widget may run by name through `tripppin.run(name)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cmd {
    pub name: String,
    pub cmd: String,
    /// When set, the host runs it on this interval and pushes the output to `tripppin.on(name, f)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_secs: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    /// Hosts the widget may reach with `tripppin.fetch` or load scripts and images from.
    #[serde(default)]
    pub net: Vec<String>,
    #[serde(default)]
    pub commands: Vec<Cmd>,
}

/// What runs a widget (`widget.json` v3). Widgets without `kind` are web widgets (HTML in a web view).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Legacy: `index.html` in a web view (`tripppin-widgets`).
    #[default]
    Web,
    /// `sources` and a `ui` tree, drawn natively (`widgetspec`).
    Declarative,
    /// `main.js` in a sandboxed QuickJS, drawing a `ui` tree or a canvas (`widgetjs`).
    Script,
}

impl Kind {
    fn is_web(&self) -> bool {
        *self == Kind::Web
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Web => "web",
            Kind::Declarative => "declarative",
            Kind::Script => "script",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebWidget {
    #[serde(default)]
    pub id: String,
    pub title: String,
    #[serde(default = "default_w")]
    pub w: u32,
    #[serde(default = "default_h")]
    pub h: u32,
    /// Position in grid cells; negative until the host first places it.
    #[serde(default = "unplaced")]
    pub x: i32,
    #[serde(default = "unplaced")]
    pub y: i32,
    /// When set, the page hears a `tick` event this often (`tripppin.on("tick", f)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_secs: Option<u64>,
    #[serde(default)]
    pub permissions: Permissions,
    /// Removed from the desktop but kept on disk; the ADD WIDGET panel brings it back.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Kind::is_web")]
    pub kind: Kind,
    /// Declarative and script widgets: where the data comes from, the state, and the ui tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<Value>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_w() -> u32 {
    8
}
fn default_h() -> u32 {
    4
}
fn unplaced() -> i32 {
    -1
}

impl WebWidget {
    fn overlaps(&self, x: i32, y: i32, w: u32, h: u32) -> bool {
        self.x >= 0
            && !self.hidden
            && x < self.x + self.w as i32
            && self.x < x + w as i32
            && y < self.y + self.h as i32
            && self.y < y + h as i32
    }
}

pub fn dir() -> PathBuf {
    paths::data_dir().join("widgets")
}

pub fn dir_of(id: &str) -> PathBuf {
    dir().join(id)
}

/// An id is a folder name: lower case letters, digits, dashes and underscores.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

pub fn valid_title(n: &str) -> bool {
    !n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ')
}

/// The folder name for a title: lower case, dashes for spaces.
pub fn slug(title: &str) -> String {
    title.trim().to_lowercase().replace(' ', "-")
}

pub fn read(id: &str) -> Option<WebWidget> {
    let mut w: WebWidget = serde_json::from_str(&std::fs::read_to_string(dir_of(id).join("widget.json")).ok()?).ok()?;
    w.id = id.to_string();
    w.w = w.w.clamp(MIN_W, LIMIT_W);
    w.h = w.h.clamp(MIN_H, LIMIT_H);
    Some(w)
}

/// Every widget folder that has a readable `widget.json` (and an `index.html`, for web widgets).
pub fn list() -> Vec<WebWidget> {
    let mut out: Vec<WebWidget> = std::fs::read_dir(dir())
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| {
                    let id = e.file_name().to_string_lossy().into_owned();
                    if !valid_id(&id) {
                        return None;
                    }
                    let w = read(&id)?;
                    (w.kind != Kind::Web || e.path().join("index.html").is_file()).then_some(w)
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| (a.y, a.x, &a.title).cmp(&(b.y, b.x, &b.title)));
    out
}

/// Writes `widget.json` (position and size included).
pub fn save(w: &WebWidget) -> Result<(), String> {
    let d = dir_of(&w.id);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(w).map_err(|e| e.to_string())?;
    // Write then rename, so the host never reads half a file.
    let tmp = d.join(".widget.json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, d.join("widget.json")).map_err(|e| e.to_string())
}

/// The first free spot for a `w`x`h` widget among `others`, scanning rows within `b`.
pub fn place_in(others: &[WebWidget], w: u32, h: u32, b: Bounds) -> (i32, i32) {
    let min_x = if b.cols.saturating_sub(w) >= 1 { 1 } else { 0 };
    let max_x = b.cols.saturating_sub(w).max(min_x) as i32;
    let max_y = b.bottom_cell - h as i32;
    for y in b.top_cell..=max_y {
        for x in min_x as i32..=max_x {
            if !others.iter().any(|o| o.overlaps(x, y, w, h)) {
                return (x, y);
            }
        }
    }
    // Overflow lives below the screen and can be reached by scrolling.
    for y in b.rows as i32..=b.rows as i32 + 200 {
        for x in min_x as i32..=max_x {
            if !others.iter().any(|o| o.overlaps(x, y, w, h)) {
                return (x, y);
            }
        }
    }
    (min_x as i32, b.rows as i32)
}

/// The first free spot for a `w`x`h` widget among `others`, scanning rows from the top.
/// The top two rows are left to the bar.
pub fn place(others: &[WebWidget], w: u32, h: u32, cols: u32) -> (i32, i32) {
    place_in(others, w, h, Bounds { cols, rows: 60, top_cell: 2, bottom_cell: 60 })
}

/// Every widget, with unplaced ones positioned using caller-supplied `Bounds`.
pub fn load_placed_in(b: Bounds) -> Vec<WebWidget> {
    let mut all = list();
    for i in 0..all.len() {
        let in_ask_area = all[i].y < b.rows as i32 && all[i].y + all[i].h as i32 > b.bottom_cell;
        if !all[i].hidden && (all[i].x < 0 || all[i].y < 0 || in_ask_area) {
            let (x, y) = place_in(&all, all[i].w, all[i].h, b);
            all[i].x = x;
            all[i].y = y;
            let _ = save(&all[i]);
        }
    }
    all
}

/// Every widget, with those that have no position placed (and saved).
pub fn load_placed() -> Vec<WebWidget> {
    load_placed_in(desktop_bounds())
}

/// Snaps a pixel length to the grid, no lower than `min` cells.
pub fn snap(px: f64, min: i32) -> i32 {
    ((px / CELL as f64).round() as i32).max(min)
}

fn find(name: &str) -> Option<WebWidget> {
    let want = name.trim().to_lowercase();
    list().into_iter().find(|w| w.id == want || w.title.to_lowercase() == want || slug(&w.title) == want)
}

/// Errors the desktop hit running a widget (script, data sources, bad output), newest last. A
/// dotfile, so writing it doesn't make the host reload the widget.
const ERRORS: &str = ".errors.log";
const MAX_ERRORS_BYTES: usize = 16 * 1024;

/// Records an error the host hit with widget `id` (`what`: script, source name…). The same
/// error twice in a row is written once.
pub fn log_error(id: &str, what: &str, error: &str) {
    if !valid_id(id) {
        return;
    }
    let f = dir_of(id).join(ERRORS);
    let mut text = std::fs::read_to_string(&f).unwrap_or_default();
    let line = format!("{what}: {}", error.replace('\n', " "));
    if text.lines().last().is_some_and(|l| l.split_once("] ").is_some_and(|(_, rest)| rest == line)) {
        return;
    }
    let now = crate::timex::from_unix(crate::timex::unix_now() + crate::timex::system_offset());
    text.push_str(&format!("[{:02}:{:02}:{:02}] {line}\n", now.hour, now.min, now.sec));
    if text.len() > MAX_ERRORS_BYTES {
        let cut = text.len() - MAX_ERRORS_BYTES / 2;
        text = text[text[cut..].find('\n').map_or(cut, |i| cut + i + 1)..].to_string();
    }
    let _ = std::fs::write(f, text);
}

/// The newest `n` errors of a widget, by title or id.
pub fn errors(name: &str, n: usize) -> Result<String, String> {
    let w = find(name).ok_or_else(|| format!("no widget called \"{name}\"."))?;
    let text = std::fs::read_to_string(dir_of(&w.id).join(ERRORS)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok(format!("No errors recorded for \"{}\".", w.title));
    }
    Ok(lines[lines.len().saturating_sub(n)..].join("\n"))
}

/// A widget's spec and script, as the agent wrote them (to change with widget_update).
pub fn inspect(name: &str) -> Result<String, String> {
    let w = find(name).ok_or_else(|| format!("no widget called \"{name}\". widget_list shows them."))?;
    let mut out = serde_json::to_string_pretty(&w).map_err(|e| e.to_string())?;
    if w.kind == Kind::Script {
        let js = std::fs::read_to_string(dir_of(&w.id).join("main.js")).unwrap_or_default();
        out.push_str(&format!("\n--- main.js ---\n{js}"));
    }
    Ok(out)
}

/// Makes the desktop load a widget again (its `widget.json` is rewritten) and starts its error
/// log afresh.
pub fn reload(name: &str) -> Result<String, String> {
    let w = find(name).ok_or_else(|| format!("no widget called \"{name}\"."))?;
    let _ = std::fs::remove_file(dir_of(&w.id).join(ERRORS));
    save(&w)?;
    Ok(w.title)
}

/// Takes a widget off the desktop. Its folder stays, marked hidden, so it can be added back.
pub fn remove(name: &str) -> bool {
    set_hidden(name, true)
}

/// Marks a widget hidden or shown. Showing it again puts it at its last place when that is free,
/// else at the first free spot within `b`.
pub fn set_hidden_in(name: &str, hidden: bool, b: Bounds) -> bool {
    let Some(mut w) = find(name) else { return false };
    if w.hidden == hidden {
        return true;
    }
    w.hidden = hidden;
    if !hidden {
        let others: Vec<WebWidget> = list().into_iter().filter(|o| o.id != w.id).collect();
        (w.x, w.y) = shown_at(&w, &others, b);
    }
    save(&w).is_ok()
}

/// Where a widget shown again goes: its last place when that is free, else the first free cell.
pub fn shown_at(w: &WebWidget, others: &[WebWidget], b: Bounds) -> (i32, i32) {
    let free = w.x >= 0
        && w.y >= b.top_cell
        && (w.y >= b.rows as i32 || w.y + w.h as i32 <= b.bottom_cell)
        && !others.iter().any(|o| o.overlaps(w.x, w.y, w.w, w.h));
    if free { (w.x, w.y) } else { place_in(others, w.w, w.h, b) }
}

pub fn set_hidden(name: &str, hidden: bool) -> bool {
    set_hidden_in(name, hidden, desktop_bounds())
}

/// Deletes a widget's folder for good (only the ADD WIDGET panel does this).
pub fn delete(name: &str) -> bool {
    find(name).is_some_and(|w| std::fs::remove_dir_all(dir_of(&w.id)).is_ok())
}

/// The widgets on the desktop (not hidden).
pub fn visible() -> Vec<WebWidget> {
    list().into_iter().filter(|w| !w.hidden).collect()
}

/// One line per widget, for the agent.
pub fn describe_all() -> String {
    let all = visible();
    if all.is_empty() {
        return "No widgets on the desktop.".into();
    }
    all.iter()
        .map(|w| {
            let cmds: Vec<&str> = w.permissions.commands.iter().map(|c| c.name.as_str()).collect();
            format!(
                "{} (id {}, {}): {}x{} cells at {},{}; net: [{}]; commands: [{}]",
                w.title,
                w.id,
                w.kind.name(),
                w.w,
                w.h,
                w.x,
                w.y,
                w.permissions.net.join(", "),
                cmds.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ---- what the agent asks for -----------------------------------------------------------------

/// A widget as the agent describes it.
#[derive(Clone, Debug)]
pub struct Spec {
    pub title: String,
    pub w: u32,
    pub h: u32,
    pub html: String,
    pub js: String,
    pub css: String,
    pub permissions: Permissions,
}

fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 80
        && h.contains('.')
        && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !h.starts_with('.')
        && !h.ends_with('.')
}

fn valid_cmd_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 24 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Parses and checks the `permissions` argument. Errors say how to fix the call.
pub fn parse_permissions(v: Option<&Value>) -> Result<Permissions, String> {
    let shape = "\"permissions\" looks like {\"net\": [\"api.coinbase.com\"], \"commands\": \
[{\"name\": \"cpu\", \"cmd\": \"awk '{print $1}' /proc/loadavg\", \"every_secs\": 5}]}; both lists are optional";
    let v = match v {
        None | Some(Value::Null) => return Ok(Permissions::default()),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(Permissions::default()),
        // Small models sometimes send the object as a JSON string.
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).map_err(|_| shape.to_string())?,
        Some(v) => v.clone(),
    };
    let obj = v.as_object().ok_or_else(|| shape.to_string())?;
    let mut p = Permissions::default();
    for host in obj.get("net").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
        let h = host.as_str().ok_or_else(|| shape.to_string())?.trim().to_lowercase();
        if !valid_host(&h) {
            return Err(format!(
                "net host \"{h}\" is not a bare host name. Give only the host, like \"wttr.in\", with no https:// and no path."
            ));
        }
        p.net.push(h);
    }
    if p.net.len() > MAX_HOSTS {
        return Err(format!("at most {MAX_HOSTS} hosts in permissions.net."));
    }
    for c in obj.get("commands").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
        let name = c["name"].as_str().unwrap_or("").trim().to_string();
        let cmd = c["cmd"].as_str().unwrap_or("").trim().to_string();
        if !valid_cmd_name(&name) {
            return Err("each command needs a \"name\" of letters, digits, _ or -, up to 24 characters.".into());
        }
        check_command(&cmd)?;
        let every_secs = match &c["every_secs"] {
            Value::Null => None,
            v => Some(v.as_u64().ok_or("\"every_secs\" is a whole number of seconds.")?.max(MIN_EVERY_SECS)),
        };
        if every_secs.is_some() && is_action_command(&cmd) {
            return Err(format!(
                "command \"{name}\" changes state and must not run on a timer; omit \"every_secs\" so it only runs when clicked via tripppin.run('{name}')"
            ));
        }
        if p.commands.iter().any(|o| o.name == name) {
            return Err(format!("two commands are named \"{name}\"."));
        }
        p.commands.push(Cmd { name, cmd, every_secs });
    }
    if p.commands.len() > MAX_COMMANDS {
        return Err(format!("at most {MAX_COMMANDS} commands in permissions.commands."));
    }
    Ok(p)
}

/// True if `cmd` mutates playback/device/system state rather than reading status, so it must
/// never be scheduled to repeat in an `every_secs` polling timer.
pub fn is_action_command(cmd: &str) -> bool {
    let low = cmd.to_lowercase();
    let normalized = low.split_whitespace().collect::<Vec<_>>().join(" ");
    const PATTERNS: &[&str] = &[
        "playerctl play",
        "playerctl pause",
        "playerctl play-pause",
        "playerctl next",
        "playerctl previous",
        "playerctl stop",
        "wpctl set-",
        "pactl set-",
        "amixer set",
        "brightnessctl set",
        "systemctl start",
        "systemctl stop",
        "systemctl restart",
    ];
    PATTERNS.iter().any(|p| normalized.contains(p))
}

/// A widget command only reads and prints: no installs, no privilege, no endless loops.
pub(crate) fn check_command(command: &str) -> Result<(), String> {
    if command.is_empty() {
        return Err("a command's \"cmd\" is empty. It is a shell command that prints data, e.g. `date +%H:%M`.".into());
    }
    if command.len() > MAX_COMMAND {
        return Err(format!("a command is {} characters; keep it under {MAX_COMMAND}.", command.len()));
    }
    if command.contains('\n') {
        return Err("a command must be one line; join steps with && or ;.".into());
    }
    let low = command.to_lowercase();
    let banned = ["apk add", "apk del", "pip install", "pip3 install", "npm install", "sudo ", "doas ", "while true"];
    if banned.iter().any(|bad| low.contains(bad)) {
        return Err("a command must only read and print data and then exit: no installing, no privilege escalation, \
no loops. Use busybox tools that are already there, for example `df / | awk 'NR==2{print $5}'`."
            .into());
    }
    Ok(())
}

/// The hosts a piece of markup or script pulls from (`src=`, `href=` of a link, `@import`, `url()`).
fn remote_hosts(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("//") {
        let before = &rest[..i];
        let after = &rest[i + 2..];
        // Only `http://` and `https://` (and protocol-relative `"//host"`) count.
        let scheme_ok = before.ends_with("http:")
            || before.ends_with("https:")
            || before.ends_with('"')
            || before.ends_with('\'')
            || before.ends_with('(');
        if scheme_ok {
            let host: String =
                after.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-').collect();
            if host.contains('.') {
                out.push(host.to_lowercase());
            }
        }
        rest = after;
    }
    out
}

/// Checks the page the agent wrote. Errors say what to change.
fn check_page(spec: &Spec) -> Result<(), String> {
    let all = format!("{}\n{}\n{}", spec.html, spec.js, spec.css).to_lowercase();
    for bad in ["eval(", "new function", "document.write(", "<iframe", "<object", "<embed"] {
        if all.contains(bad) {
            return Err(format!(
                "the widget must not use `{bad}`. Widgets run sandboxed: plain DOM code only, \
no eval, no iframes."
            ));
        }
    }
    // Any remote script, stylesheet or image must come from a declared host.
    let declared = &spec.permissions.net;
    for host in remote_hosts(&spec.html).into_iter().chain(remote_hosts(&spec.css)) {
        if !declared.iter().any(|d| host == *d || host.ends_with(&format!(".{d}"))) {
            return Err(format!(
                "the widget loads something from {host}, which is not in permissions.net. Add \"{host}\" there, \
or better, avoid remote scripts: draw charts with plain HTML, CSS or inline SVG."
            ));
        }
    }
    Ok(())
}

/// Checks everything. Errors say how to fix the call.
pub fn validate(spec: &Spec) -> Result<(), String> {
    if !valid_title(spec.title.trim()) {
        return Err("\"title\" must be letters, numbers, spaces or dashes, up to 32 characters. \
For example \"calendar\" or \"pull requests\"."
            .into());
    }
    if !(MIN_W..=MAX_W).contains(&spec.w) {
        return Err(format!(
            "\"w\" is the width in grid cells (40 px each), from {MIN_W} to {MAX_W}; you gave {}.",
            spec.w
        ));
    }
    if !(MIN_H..=MAX_H).contains(&spec.h) {
        return Err(format!(
            "\"h\" is the height in grid cells (40 px each), from {MIN_H} to {MAX_H}; you gave {}.",
            spec.h
        ));
    }
    if spec.html.trim().is_empty() {
        return Err("\"html\" is empty. It is the widget's markup, e.g. `<div class=\"big\" id=\"t\">--</div>`.".into());
    }
    for (name, text, max) in [("html", &spec.html, MAX_HTML), ("js", &spec.js, MAX_JS), ("css", &spec.css, MAX_CSS)] {
        if text.len() > max {
            return Err(format!("\"{name}\" is {} bytes; keep it under {max}. Make the widget simpler.", text.len()));
        }
    }
    check_page(spec)
}

// ---- native widgets (declarative and script) ----------------------------------------------

/// A native widget as the agent describes it.
#[derive(Clone, Debug)]
pub struct NativeSpec {
    pub title: String,
    pub w: u32,
    pub h: u32,
    pub kind: Kind,
    pub permissions: Permissions,
    pub sources: Option<Value>,
    pub state: Option<Value>,
    pub ui: Option<Value>,
    /// Script widgets: the code of `main.js`.
    pub script: String,
}

fn check_title_size(title: &str, w: u32, h: u32) -> Result<(), String> {
    if !valid_title(title.trim()) {
        return Err("\"title\" must be letters, numbers, spaces or dashes, up to 32 characters. \
For example \"calendar\" or \"pull requests\"."
            .into());
    }
    if !(MIN_W..=MAX_W).contains(&w) {
        return Err(format!("\"w\" is the width in grid cells (40 px each), from {MIN_W} to {MAX_W}; you gave {w}."));
    }
    if !(MIN_H..=MAX_H).contains(&h) {
        return Err(format!("\"h\" is the height in grid cells (40 px each), from {MIN_H} to {MAX_H}; you gave {h}."));
    }
    Ok(())
}

/// Checks a declarative or script widget. Script widgets are loaded and rendered once in the
/// sandbox, so syntax errors, endless loops and bad output come back here, not on the desktop.
pub fn validate_native(spec: &NativeSpec) -> Result<(), String> {
    use crate::widgetspec::{self, Declarative};
    check_title_size(&spec.title, spec.w, spec.h)?;
    match spec.kind {
        Kind::Web => Err("web widgets are not created any more; use kind \"declarative\" or \"script\".".into()),
        Kind::Declarative => {
            Declarative::parse(spec.sources.as_ref(), spec.state.as_ref(), spec.ui.as_ref(), &spec.permissions)
                .map(|_| ())
        }
        Kind::Script => {
            let (sources, state) =
                widgetspec::parse_data(spec.sources.as_ref(), spec.state.as_ref(), &spec.permissions)?;
            if spec.script.trim().is_empty() {
                return Err("\"script\" is empty. It defines function render(state, data) returning a ui node or {canvas: {w, h, cmds}}.".into());
            }
            let mut data = serde_json::Map::new();
            for s in &sources {
                let sample = match s.how {
                    widgetspec::How::Builtin(_) => crate::widgetsrc::time_value(&crate::timex::from_unix(0)),
                    _ => Value::Null,
                };
                data.insert(s.name.clone(), sample);
            }
            let out = crate::widgetjs::check(&spec.script, &Value::Object(state.clone()), &Value::Object(data))
                .map_err(|e| format!("script: {e}"))?;
            widgetspec::parse_out(&out, &sources, &state, &spec.permissions)
                .map(|_| ())
                .map_err(|e| format!("render output: {e}"))
        }
    }
}

/// Validates and writes a native widget folder (`widget.json`, plus `main.js` for scripts),
/// keeping the place of one with the same id.
pub fn create_native(spec: &NativeSpec) -> Result<WebWidget, String> {
    validate_native(spec)?;
    let title = spec.title.trim().to_string();
    let id = slug(&title);
    if !valid_id(&id) {
        return Err("\"title\" must be lower-case friendly: letters, numbers, spaces and dashes.".into());
    }
    let all = list();
    let (x, y, hidden) = match all.iter().find(|o| o.id == id) {
        Some(old) => (old.x, old.y, false),
        None => {
            let (x, y) = place_in(&all, spec.w, spec.h, desktop_bounds());
            (x, y, false)
        }
    };
    let widget = WebWidget {
        id: id.clone(),
        title,
        w: spec.w,
        h: spec.h,
        x,
        y,
        refresh_secs: None,
        permissions: spec.permissions.clone(),
        hidden,
        kind: spec.kind,
        sources: spec.sources.clone().filter(|v| !v.is_null()),
        state: spec.state.clone().filter(|v| !v.is_null()),
        ui: spec.ui.clone().filter(|v| !v.is_null()),
    };
    let d = dir_of(&id);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    if spec.kind == Kind::Script {
        write_file(&d, "main.js", &spec.script)?;
    }
    save(&widget)?;
    Ok(widget)
}

/// The `index.html` for a spec: a fragment is wrapped in a document, and the stylesheet and script
/// files are linked.
pub fn build_index(spec: &Spec) -> String {
    let html = spec.html.trim();
    let has_doc = html.to_lowercase().contains("<html");
    let css_link = if spec.css.trim().is_empty() { "" } else { "<link rel=\"stylesheet\" href=\"style.css\">" };
    let js_tag = if spec.js.trim().is_empty() { "" } else { "<script src=\"app.js\"></script>" };
    if has_doc {
        let mut out = html.to_string();
        let low = out.to_lowercase();
        if !css_link.is_empty() {
            let at = low.find("</head>").unwrap_or(0);
            out.insert_str(at, css_link);
        }
        if !js_tag.is_empty() {
            let low = out.to_lowercase();
            let at = low.rfind("</body>").unwrap_or(out.len());
            out.insert_str(at, js_tag);
        }
        out
    } else {
        format!(
            "<!doctype html>\n<html><head><meta charset=\"utf-8\">{css_link}</head>\n<body>\n{html}\n{js_tag}\n</body></html>\n"
        )
    }
}

/// Validates and writes the widget folder (replacing one with the same id, keeping its place).
pub fn create(spec: &Spec) -> Result<WebWidget, String> {
    validate(spec)?;
    let title = spec.title.trim().to_string();
    let id = slug(&title);
    if !valid_id(&id) {
        return Err("\"title\" must be lower-case friendly: letters, numbers, spaces and dashes.".into());
    }
    let all = list();
    let b = desktop_bounds();
    let (x, y) = match all.iter().find(|o| o.id == id) {
        Some(old) => (old.x, old.y),
        None => place_in(&all, spec.w, spec.h, b),
    };
    let widget = WebWidget {
        id: id.clone(),
        title,
        w: spec.w,
        h: spec.h,
        x,
        y,
        refresh_secs: None,
        permissions: spec.permissions.clone(),
        hidden: false,
        kind: Kind::Web,
        sources: None,
        state: None,
        ui: None,
    };
    let d = dir_of(&id);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    write_file(&d, "index.html", &build_index(spec))?;
    write_file_opt(&d, "app.js", &spec.js)?;
    write_file_opt(&d, "style.css", &spec.css)?;
    save(&widget)?;
    Ok(widget)
}

fn write_file(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    std::fs::write(dir.join(name), text).map_err(|e| e.to_string())
}

/// Writes `name`, or removes it when there is nothing to put in it.
fn write_file_opt(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        let _ = std::fs::remove_file(dir.join(name));
        Ok(())
    } else {
        write_file(dir, name, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(html: &str) -> Spec {
        Spec {
            title: "Test".into(),
            w: 6,
            h: 4,
            html: html.into(),
            js: String::new(),
            css: String::new(),
            permissions: Permissions::default(),
        }
    }

    #[test]
    fn rejects_eval_and_undeclared_remote_scripts() {
        assert!(validate(&spec("<p>hi</p>")).is_ok());
        assert!(validate(&spec("<script>eval('1')</script>")).unwrap_err().contains("eval"));
        let e = validate(&spec("<script src=\"https://cdn.example.com/x.js\"></script>")).unwrap_err();
        assert!(e.contains("cdn.example.com"));
        let mut s = spec("<script src=\"https://cdn.example.com/x.js\"></script>");
        s.permissions.net.push("cdn.example.com".into());
        assert!(validate(&s).is_ok());
    }

    #[test]
    fn checks_size_title_and_permissions() {
        let mut s = spec("<p>x</p>");
        s.w = 40;
        assert!(validate(&s).unwrap_err().contains("2 to 16"));
        s.w = 6;
        s.h = 1;
        assert!(validate(&s).unwrap_err().contains("2 to 12"));
        s.h = 4;
        s.title = "../x".into();
        assert!(validate(&s).is_err());
        assert!(parse_permissions(Some(&json!({"net": ["https://a.com/x"]}))).is_err());
        assert!(parse_permissions(Some(&json!({"commands": [{"name": "a", "cmd": "sudo ls"}]}))).is_err());
        let p = parse_permissions(Some(&json!({"net": ["wttr.in"], "commands": [{"name": "up", "cmd": "uptime"}]})))
            .unwrap();
        assert_eq!((p.net.len(), p.commands.len()), (1, 1));
        // A JSON string works too.
        assert!(parse_permissions(Some(&json!("{\"net\": [\"wttr.in\"]}"))).is_ok());
        assert!(parse_permissions(None).unwrap().net.is_empty());
    }

    #[test]
    fn index_wraps_fragments() {
        let mut s = spec("<b>hi</b>");
        s.js = "1".into();
        s.css = "b{}".into();
        let i = build_index(&s);
        assert!(i.contains("<!doctype html>") && i.contains("style.css") && i.contains("app.js"));
        let mut d = spec("<html><head></head><body>x</body></html>");
        d.js = "1".into();
        let i = build_index(&d);
        assert!(i.find("app.js").unwrap() < i.find("</body>").unwrap());
    }

    #[test]
    fn placing_avoids_overlap() {
        let a = WebWidget {
            id: "a".into(),
            title: "a".into(),
            w: 8,
            h: 4,
            x: 1,
            y: 2,
            refresh_secs: None,
            permissions: Permissions::default(),
            hidden: false,
            kind: Kind::Web,
            sources: None,
            state: None,
            ui: None,
        };
        let (x, y) = place(&[a], 8, 4, DESK_COLS);
        assert!(x >= 9 || y >= 6);
    }

    #[test]
    fn reads_window_counts_and_events() {
        assert_eq!(parse_windows(r#"{"id":1,"windows":2}"#), Some(2));
        assert_eq!(parse_windows("nope"), None);
        assert!(desktop_event("openwindow>>80a,1,x,y"));
        assert!(!desktop_event("activewindow>>x,y"));
    }

    #[test]
    fn parse_bounds_and_place_in_respect_reserved_area() {
        let json = r#"[{"focused":true,"width":1920,"height":1080,"scale":1.5,"reserved":[0,40,0,88]}]"#;
        let b = parse_bounds(json).unwrap();
        assert_eq!(b, Bounds { cols: 32, rows: 18, top_cell: 1, bottom_cell: 15 });
        let full_row = WebWidget {
            id: "w1".into(),
            title: "w1".into(),
            w: 30,
            h: 11,
            x: 1,
            y: 1,
            refresh_secs: None,
            permissions: Permissions::default(),
            hidden: false,
            kind: Kind::Web,
            sources: None,
            state: None,
            ui: None,
        };
        let (x, y) = place_in(std::slice::from_ref(&full_row), 8, 4, b);
        assert!(x >= 0 && x + 8 <= b.cols as i32);
        assert!(y >= b.top_cell && !full_row.overlaps(x, y, 8, 4));
    }

    #[test]
    fn ask_area_is_reserved_even_without_a_bottom_panel() {
        let b = parse_bounds(r#"[{"width":1280,"height":720,"scale":1,"reserved":[0,40,0,0]}]"#).unwrap();
        assert_eq!(b.bottom_cell, b.rows as i32 - ASK_ROWS);
        let mut w: WebWidget = serde_json::from_str(r#"{"title":"Full","x":0,"y":1,"w":32,"h":14}"#).unwrap();
        let (_, y) = place_in(std::slice::from_ref(&w), 8, 4, b);
        assert!(y >= b.rows as i32 || y + 4 <= b.bottom_cell);
        w.y = b.bottom_cell;
        w.h = 2;
        assert_ne!(shown_at(&w, &[], b), (w.x, w.y));
    }

    #[test]
    fn hidden_widgets_do_not_block_placement_and_serialise_only_when_set() {
        let mut a = WebWidget {
            id: "a".into(),
            title: "a".into(),
            w: 8,
            h: 4,
            x: 1,
            y: 2,
            refresh_secs: None,
            permissions: Permissions::default(),
            hidden: false,
            kind: Kind::Web,
            sources: None,
            state: None,
            ui: None,
        };
        assert!(!serde_json::to_string(&a).unwrap().contains("hidden"));
        assert!(a.overlaps(1, 2, 8, 4));
        a.hidden = true;
        assert!(serde_json::to_string(&a).unwrap().contains("\"hidden\":true"));
        assert!(!a.overlaps(1, 2, 8, 4));
        assert_eq!(place(std::slice::from_ref(&a), 8, 4, DESK_COLS), (1, 2));
        // Shown again: its old place if nobody took it, else the first free cell.
        let b = Bounds::default();
        assert_eq!(shown_at(&a, &[], b), (1, 2));
        let mut other = a.clone();
        other.id = "b".into();
        other.hidden = false;
        let (x, y) = shown_at(&a, &[other], b);
        assert_ne!((x, y), (1, 2));
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use serde_json::json;

    fn spec(kind: Kind) -> NativeSpec {
        NativeSpec {
            title: "Probe".into(),
            w: 6,
            h: 4,
            kind,
            permissions: Permissions::default(),
            sources: Some(json!([{"name": "t", "builtin": "time", "every_secs": 1}])),
            state: Some(json!({"n": 1})),
            ui: Some(json!({"type": "label", "text": "$t.hhmm"})),
            script: String::new(),
        }
    }

    #[test]
    fn declarative_and_script_specs_are_checked() {
        assert!(validate_native(&spec(Kind::Declarative)).is_ok());
        assert!(validate_native(&spec(Kind::Web)).unwrap_err().contains("not created"));
        let mut s = spec(Kind::Script);
        assert!(validate_native(&s).unwrap_err().contains("empty"));
        s.script = "function render(st, d){ return {type:'label', text: d.t.hhmm}; }".into();
        assert!(validate_native(&s).is_ok());
        s.script = "function render(){ for(;;){} }".into();
        assert!(validate_native(&s).unwrap_err().contains("was stopped"));
        s.script = "function render(){ return {type:'label', txt:'x'}; }".into();
        assert!(validate_native(&s).unwrap_err().contains("render output"));
        s.script = "function render(st){ return {canvas:{w:100,h:50,cmds:[{op:'rect',x:0,y:0,w:10,h:10,fill:'signal',click:'a'}]}}; }".into();
        assert!(validate_native(&s).is_ok());
    }

    #[test]
    fn hidden_survives_a_round_trip_with_its_place() {
        let mut w = WebWidget {
            id: "a".into(),
            title: "a".into(),
            w: 4,
            h: 3,
            x: 3,
            y: 3,
            refresh_secs: None,
            permissions: Permissions::default(),
            hidden: false,
            kind: Kind::Declarative,
            sources: None,
            state: None,
            ui: Some(json!({})),
        };
        let plain = serde_json::to_string(&w).unwrap();
        w.hidden = true;
        let h: WebWidget = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert!(h.hidden && (h.x, h.y) == (3, 3));
        assert!(!serde_json::from_str::<WebWidget>(&plain).unwrap().hidden);
    }

    #[test]
    fn action_commands_cannot_have_periodic_timers() {
        assert!(is_action_command("playerctl play-pause 2>/dev/null"));
        assert!(is_action_command("playerctl   next"));
        assert!(is_action_command("wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle"));
        assert!(!is_action_command("playerctl status 2>/dev/null || echo stopped"));

        let bad = serde_json::json!({
            "commands": [{"name": "playpause", "cmd": "playerctl play-pause", "every_secs": 5}]
        });
        assert!(parse_permissions(Some(&bad)).is_err());

        let ok = serde_json::json!({
            "commands": [
                {"name": "status", "cmd": "playerctl status", "every_secs": 5},
                {"name": "playpause", "cmd": "playerctl play-pause"}
            ]
        });
        let p = parse_permissions(Some(&ok)).unwrap();
        assert_eq!(p.commands[0].every_secs, Some(5));
        assert_eq!(p.commands[1].every_secs, None);
    }
}
