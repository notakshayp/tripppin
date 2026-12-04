//! Widgets: a data command, how to draw its output, a size and a place on the desktop; and the
//! calendar behind the "today" pane. Widgets live in `~/.local/share/tripppin/widgets/*.json`
//! (versioned); the calendar is plain `.ics` files in `~/.local/share/tripppin/calendar/`.
//! How output becomes something drawable is in `widgetdata`.

use crate::paths;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MAX_LINES: usize = 14;
pub const MAX_CHARS: usize = 1500;
pub const MIN_EVERY_SECS: u64 = 5;
/// The file format version written by this build.
pub const VERSION: u32 = 1;
/// Widgets are placed and sized on a grid of this many pixels.
pub const CELL: u32 = 40;
pub const MIN_W: u32 = 3;
pub const MAX_W: u32 = 16;
pub const MIN_H: u32 = 2;
pub const MAX_H: u32 = 12;
pub const MAX_COMMAND: usize = 600;
/// How wide the desktop is assumed to be, in cells, when placing a new widget.
pub const DESK_COLS: u32 = 32;

/// How a widget draws what its data command printed. A closed list: the shell knows how to
/// draw each, and nothing the data says can run code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// One big value and a caption.
    Big,
    /// Rows of label and value, the value coloured by state.
    List,
    /// A small bar chart from numbers.
    Bars,
    /// Labelled cells: a name, a bar filled 0 to 100, and a short text.
    Meter,
    /// Wrapped text.
    #[default]
    Text,
}

impl Layout {
    pub const ALL: [Layout; 5] = [Layout::Big, Layout::List, Layout::Bars, Layout::Meter, Layout::Text];

    pub fn name(self) -> &'static str {
        match self {
            Layout::Big => "big",
            Layout::List => "list",
            Layout::Bars => "bars",
            Layout::Meter => "meter",
            Layout::Text => "text",
        }
    }

    pub fn parse(s: &str) -> Option<Layout> {
        let s = s.trim().to_lowercase();
        Layout::ALL.into_iter().find(|l| l.name() == s)
    }

    /// Width and height in cells when none is asked for.
    pub fn default_size(self) -> (u32, u32) {
        match self {
            Layout::Big | Layout::Meter | Layout::Bars => (8, 4),
            Layout::List | Layout::Text => (9, 5),
        }
    }
}

/// A widget on the desktop. Stored as `widgets/<id>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Widget {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub id: String,
    #[serde(rename = "title", alias = "name")]
    pub name: String,
    #[serde(default)]
    pub layout: Layout,
    /// Size in grid cells.
    #[serde(default = "default_w")]
    pub w: u32,
    #[serde(default = "default_h")]
    pub h: u32,
    /// Position in grid cells; negative until the desktop first places it.
    #[serde(default = "unplaced")]
    pub x: i32,
    #[serde(default = "unplaced")]
    pub y: i32,
    #[serde(rename = "refresh_secs", alias = "every_secs")]
    pub every_secs: u64,
    /// The data source: a shell command whose output is JSON or lines.
    #[serde(rename = "data", alias = "command")]
    pub command: String,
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

impl Widget {
    pub fn new(name: &str, layout: Layout, command: &str, every_secs: u64) -> Widget {
        let (w, h) = layout.default_size();
        Widget {
            version: VERSION,
            id: slug(name),
            name: name.trim().to_string(),
            layout,
            w,
            h,
            x: -1,
            y: -1,
            every_secs: every_secs.max(MIN_EVERY_SECS),
            command: command.trim().to_string(),
        }
    }

    fn overlaps(&self, x: i32, y: i32, w: u32, h: u32) -> bool {
        self.x >= 0
            && x < self.x + self.w as i32
            && self.x < x + w as i32
            && y < self.y + self.h as i32
            && self.y < y + h as i32
    }
}

pub fn dir() -> PathBuf {
    paths::data_dir().join("widgets")
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ')
}

/// The file name stem for a title: lower case, dashes for spaces.
pub fn slug(name: &str) -> String {
    name.trim().to_lowercase().replace(' ', "-")
}

fn file_for(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

pub fn list() -> Vec<Widget> {
    let mut out: Vec<Widget> = std::fs::read_dir(dir())
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .filter_map(|e| {
                    let mut w: Widget = serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
                    if w.id.is_empty() {
                        w.id = e.path().file_stem()?.to_string_lossy().into_owned();
                    }
                    w.w = w.w.clamp(MIN_W, MAX_W);
                    w.h = w.h.clamp(MIN_H, MAX_H);
                    Some(w)
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| (a.y, a.x, &a.name).cmp(&(b.y, b.x, &b.name)));
    out
}

/// Writes a widget (its position and size included).
pub fn save(w: &Widget) -> Result<(), String> {
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let mut w = w.clone();
    w.version = VERSION;
    std::fs::write(file_for(&w.id), serde_json::to_string_pretty(&w).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

/// The first free spot for a `w`x`h` widget among `others`, scanning rows from the top.
/// The top two rows are left to the bar.
pub fn place(others: &[Widget], w: u32, h: u32, cols: u32) -> (i32, i32) {
    let max_x = cols.saturating_sub(w).max(1) as i32;
    for y in 2..60 {
        for x in 1..=max_x {
            if !others.iter().any(|o| o.overlaps(x, y, w, h)) {
                return (x, y);
            }
        }
    }
    (1, 2)
}

/// Every widget, with those that have no position placed (and saved), so the desktop can draw them.
pub fn load_placed() -> Vec<Widget> {
    let mut all = list();
    for i in 0..all.len() {
        if all[i].x < 0 || all[i].y < 0 {
            let (x, y) = place(&all, all[i].w, all[i].h, DESK_COLS);
            all[i].x = x;
            all[i].y = y;
            let _ = save(&all[i]);
        }
    }
    all
}

/// Snaps a pixel length to the grid, no lower than `min` cells.
pub fn snap(px: f32, min: i32) -> i32 {
    ((px / CELL as f32).round() as i32).max(min)
}

/// Checks and builds a widget from what the agent asked for. Errors say how to fix the call.
pub fn build(
    name: &str,
    layout: &str,
    command: &str,
    every_secs: u64,
    size: Option<(u32, u32)>,
) -> Result<Widget, String> {
    if !valid_name(name.trim()) {
        return Err("the widget \"name\" must be letters, numbers, spaces or dashes, up to 32 characters. \
For example \"calendar\" or \"pull requests\"."
            .into());
    }
    let layout = Layout::parse(layout).ok_or_else(|| {
        format!(
            "\"layout\" must be one of big, list, bars, meter or text, not \"{layout}\". \
big: one value and a caption. list: rows of label and value. bars: numbers as a bar chart. \
meter: labelled 0-100 bars. text: plain lines."
        )
    })?;
    let command = command.trim();
    if command.is_empty() {
        return Err(
            "\"command\" is empty. It is a shell command that prints the data, for example `date +%H:%M`.".into()
        );
    }
    if command.len() > MAX_COMMAND {
        return Err(format!(
            "\"command\" is {} characters; keep it under {MAX_COMMAND}. Put a long script in a file and run that.",
            command.len()
        ));
    }
    // A widget only reads and prints: no installs, no privilege, no endless loops.
    let low = command.to_lowercase();
    let banned = ["apk add", "apk del", "pip install", "pip3 install", "npm install", "sudo ", "doas ", "while true"];
    if banned.iter().any(|bad| low.contains(bad)) {
        return Err("\"command\" must only read and print data and then exit: no installing (apk, pip, npm), no \
privilege escalation, no loops. Use busybox tools that are already there, for example `df / | awk 'NR==2{print $5}'`."
            .into());
    }
    if command.contains('\n') {
        return Err("\"command\" must be one line; join steps with && or ;.".into());
    }
    let (w, h) = size.unwrap_or_else(|| layout.default_size());
    if !(MIN_W..=MAX_W).contains(&w) {
        return Err(format!("\"w\" is the width in grid cells (40 px each), from {MIN_W} to {MAX_W}; you gave {w}."));
    }
    if !(MIN_H..=MAX_H).contains(&h) {
        return Err(format!("\"h\" is the height in grid cells (40 px each), from {MIN_H} to {MAX_H}; you gave {h}."));
    }
    let mut widget = Widget::new(name, layout, command, every_secs);
    widget.w = w;
    widget.h = h;
    Ok(widget)
}

/// Creates (or replaces, keeping its place) a widget.
pub fn create(
    name: &str,
    layout: &str,
    command: &str,
    every_secs: u64,
    size: Option<(u32, u32)>,
) -> Result<Widget, String> {
    let mut w = build(name, layout, command, every_secs, size)?;
    let all = list();
    if let Some(old) = all.iter().find(|o| o.id == w.id) {
        w.x = old.x;
        w.y = old.y;
    } else {
        let (x, y) = place(&all, w.w, w.h, DESK_COLS);
        w.x = x;
        w.y = y;
    }
    save(&w)?;
    Ok(w)
}

/// Removes a widget by its id or title.
pub fn remove(name: &str) -> bool {
    let want = name.trim().to_lowercase();
    list()
        .into_iter()
        .find(|w| w.id.to_lowercase() == want || w.name.to_lowercase() == want || slug(&w.name) == want)
        .is_some_and(|w| std::fs::remove_file(file_for(&w.id)).is_ok())
}

const SYSTEM_DATA: &str = "(grep '^cpu ' /proc/stat; sleep 1; grep '^cpu ' /proc/stat) | \
awk '{b=$2+$3+$4+$7+$8; t=b+$5+$6; if (n++) c=int(100*(b-pb)/(t-pt)); pb=b; pt=t} END {print \"CPU \" c}'; \
awk '/MemTotal/{t=$2} /MemAvailable/{a=$2} END {printf \"MEM %d\\n\", 100*(t-a)/t}' /proc/meminfo; \
if pgrep llama-server >/dev/null 2>&1; then echo 'MODEL 100 READY'; else echo 'MODEL 0 IDLE'; fi";

/// Adds CLOCK, WEATHER and SYSTEM the first time (and only the first time, so removing one sticks).
pub fn ensure_builtins() {
    let marker = dir().join(".builtins-v1");
    if marker.exists() {
        return;
    }
    let mut all = list();
    let sets: [(&str, Layout, &str, u64); 3] = [
        ("Clock", Layout::Big, "date '+%H:%M%n%a %d %b' | tr a-z A-Z", 10),
        ("Weather", Layout::Big, "curl -fsS -m 8 'wttr.in/?format=%t%n%C+%l' 2>/dev/null || true", 900),
        ("System", Layout::Meter, SYSTEM_DATA, 5),
    ];
    for (name, layout, cmd, every) in sets {
        let mut w = Widget::new(name, layout, cmd, every);
        if all.iter().any(|o| o.id == w.id) {
            continue;
        }
        let (x, y) = place(&all, w.w, w.h, DESK_COLS);
        w.x = x;
        w.y = y;
        if save(&w).is_ok() {
            all.push(w);
        }
    }
    let _ = std::fs::write(marker, "");
}

/// Runs a widget's command (through `sh -c`), waiting at most `timeout`, and returns what it
/// printed, with colour codes stripped, at most 8 KiB.
pub fn run_raw(command: &str, timeout: Duration) -> Option<String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.take(8192).read_to_end(&mut buf);
        }
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let bytes = reader.join().unwrap_or_default();
    Some(crate::term::strip_ansi(&String::from_utf8_lossy(&bytes)))
}

/// `run_raw`, cut to a handful of short lines (what the TUI shows).
pub fn run_command(command: &str, timeout: Duration) -> String {
    run_raw(command, timeout).map_or_else(|| "(could not start)".into(), |o| shorten(&o))
}

pub fn shorten(text: &str) -> String {
    let mut out: Vec<String> = text.lines().map(|l| l.trim_end().chars().take(120).collect()).take(MAX_LINES).collect();
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    let s = out.join("\n");
    s.chars().take(MAX_CHARS).collect()
}

/// The last result of a widget and when it was asked for.
#[derive(Clone, Debug)]
pub struct State {
    pub text: String,
    pub updated: Option<Instant>,
    pub updated_at: String,
    pub running: bool,
    pub last_start: Option<Instant>,
}

#[derive(Default)]
pub struct Runner {
    pub states: std::collections::HashMap<String, State>,
}

impl Runner {
    /// The widgets whose time has come (and that aren't running); marks them running.
    pub fn due(&mut self, widgets: &[Widget], now: Instant) -> Vec<Widget> {
        let mut out = Vec::new();
        for w in widgets {
            let st = self.states.entry(w.name.clone()).or_insert(State {
                text: String::new(),
                updated: None,
                updated_at: String::new(),
                running: false,
                last_start: None,
            });
            let due = st.last_start.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(w.every_secs));
            if due && !st.running {
                st.running = true;
                st.last_start = Some(now);
                out.push(w.clone());
            }
        }
        out
    }

    pub fn finished(&mut self, name: &str, text: String, at: String) {
        if let Some(s) = self.states.get_mut(name) {
            s.text = text;
            s.updated = Some(Instant::now());
            s.updated_at = at;
            s.running = false;
        }
    }

    /// When the next widget is due, to sleep until.
    pub fn next_due(&self, widgets: &[Widget], now: Instant) -> Option<Duration> {
        widgets
            .iter()
            .map(|w| {
                let st = self.states.get(&w.name);
                let at = st.and_then(|s| s.last_start).map(|t| t + Duration::from_secs(w.every_secs));
                at.map_or(Duration::ZERO, |a| a.saturating_duration_since(now))
            })
            .min()
    }
}

// ---- calendar ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// "HH:MM", or empty for an all-day event.
    pub time: String,
    pub title: String,
}

pub fn calendar_dir() -> PathBuf {
    paths::data_dir().join("calendar")
}

/// Today's events from the .ics text of one file (`ymd` is "20261126"), by start time.
pub fn events_on(ics: &str, ymd: &str) -> Vec<Event> {
    // Long lines are folded: a continuation starts with a space.
    let mut unfolded: Vec<String> = Vec::new();
    for l in ics.lines() {
        match (l.strip_prefix(' ').or_else(|| l.strip_prefix('\t')), unfolded.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => unfolded.push(l.trim_end().to_string()),
        }
    }
    let mut out = Vec::new();
    let (mut start, mut title, mut inside) = (String::new(), String::new(), false);
    for l in &unfolded {
        match l.as_str() {
            "BEGIN:VEVENT" => {
                inside = true;
                start.clear();
                title.clear();
            }
            "END:VEVENT" if inside => {
                inside = false;
                if start.starts_with(ymd) && !title.is_empty() {
                    let time = start
                        .get(9..13)
                        .filter(|_| start.len() >= 13)
                        .map(|t| format!("{}:{}", &t[..2], &t[2..]))
                        .unwrap_or_default();
                    out.push(Event { time, title: title.clone() });
                }
            }
            l if inside && l.starts_with("DTSTART") => start = l.rsplit(':').next().unwrap_or("").to_string(),
            l if inside && l.starts_with("SUMMARY") => {
                title = l.split_once(':').map(|(_, v)| v.replace("\\,", ",").replace("\\;", ";")).unwrap_or_default()
            }
            _ => {}
        }
    }
    out
}

pub fn today(ymd: &str) -> Vec<Event> {
    let mut all: Vec<Event> = std::fs::read_dir(calendar_dir())
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "ics"))
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .flat_map(|t| events_on(&t, ymd))
                .collect()
        })
        .unwrap_or_default();
    all.sort_by(|a, b| a.time.cmp(&b.time));
    all
}

/// An .ics file's text for one event (`when` is "YYYY-MM-DD HH:MM" local time).
pub fn ics_for(title: &str, when: &str, minutes: u32, uid: &str) -> Result<String, String> {
    let bad = || "when must look like 2026-11-27 18:30.".to_string();
    let (date, time) = when.trim().split_once(' ').ok_or_else(bad)?;
    let d: Vec<&str> = date.split('-').collect();
    let t: Vec<&str> = time.split(':').collect();
    if d.len() != 3 || t.len() < 2 || d[0].len() != 4 || d[1].len() != 2 || d[2].len() != 2 {
        return Err(bad());
    }
    let nums: Vec<u32> = d.iter().chain(t.iter().take(2)).filter_map(|x| x.parse().ok()).collect();
    if nums.len() != 5 || nums[1] == 0 || nums[1] > 12 || nums[2] == 0 || nums[2] > 31 || nums[3] > 23 || nums[4] > 59 {
        return Err(bad());
    }
    let start = format!("{:04}{:02}{:02}T{:02}{:02}00", nums[0], nums[1], nums[2], nums[3], nums[4]);
    let end_min = nums[3] * 60 + nums[4] + minutes.max(1);
    let end = format!("{:04}{:02}{:02}T{:02}{:02}00", nums[0], nums[1], nums[2], (end_min / 60).min(23), end_min % 60);
    let title = title.replace(['\n', '\r'], " ").replace(',', "\\,").replace(';', "\\;");
    Ok(format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//tripppin//EN\nBEGIN:VEVENT\nUID:{uid}\nDTSTART:{start}\nDTEND:{end}\nSUMMARY:{title}\nEND:VEVENT\nEND:VCALENDAR\n"
    ))
}

pub fn add_event(title: &str, when: &str, minutes: u32) -> Result<String, String> {
    let uid = format!("{}-{}@tripppin", crate::timex::unix_now(), title.len());
    let ics = ics_for(title, when, minutes, &uid)?;
    std::fs::create_dir_all(calendar_dir()).map_err(|e| e.to_string())?;
    std::fs::write(calendar_dir().join(format!("{uid}.ics")), ics).map_err(|e| e.to_string())?;
    Ok(format!("Added \"{}\" at {when}.", title.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_a_widget_command_and_caps_output() {
        assert_eq!(run_command("echo hello; echo world", Duration::from_secs(5)), "hello\nworld");
        let long = run_command("seq 1 100", Duration::from_secs(5));
        assert_eq!(long.lines().count(), MAX_LINES);
        assert_eq!(run_command("sleep 5; echo late", Duration::from_millis(200)), "");
    }

    #[test]
    fn runner_schedules_by_interval() {
        let w = vec![Widget::new("a", Layout::Text, "true", 10)];
        let mut r = Runner::default();
        let t0 = Instant::now();
        assert_eq!(r.due(&w, t0).len(), 1);
        assert!(r.due(&w, t0 + Duration::from_secs(11)).is_empty(), "still running");
        r.finished("a", "x".into(), "21:00".into());
        assert!(r.due(&w, t0 + Duration::from_secs(5)).is_empty());
        assert_eq!(r.due(&w, t0 + Duration::from_secs(11)).len(), 1);
        assert_eq!(r.states["a"].text, "x");
    }

    #[test]
    fn widget_commands_must_only_read_and_print() {
        assert!(build("a", "big", "df / | awk 'NR==2{print $5}'", 60, None).is_ok());
        for bad in ["apk add jq && jq .", "pip install requests", "sudo reboot", "while true; do date; done"] {
            let err = build("a", "big", bad, 60, None).unwrap_err();
            assert!(err.contains("only read and print"), "{bad}");
        }
    }

    #[test]
    fn widget_names_are_checked() {
        assert!(valid_name("weather"));
        assert!(valid_name("my clock-2"));
        assert!(!valid_name("../x"));
        assert!(!valid_name(""));
        assert!(create("../x", "text", "true", 10, None).is_err());
    }

    #[test]
    fn reads_todays_events_from_ics() {
        let ics = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261126T190000\nSUMMARY:gym\nEND:VEVENT\n\
BEGIN:VEVENT\nDTSTART;TZID=Asia/Kolkata:20261126T100000\nSUMMARY:design\n review\nEND:VEVENT\n\
BEGIN:VEVENT\nDTSTART;VALUE=DATE:20261126\nSUMMARY:birthday\nEND:VEVENT\n\
BEGIN:VEVENT\nDTSTART:20261127T090000\nSUMMARY:tomorrow\nEND:VEVENT\nEND:VCALENDAR\n";
        let e = events_on(ics, "20261126");
        assert_eq!(e.len(), 3);
        assert_eq!(e[0], Event { time: "19:00".into(), title: "gym".into() });
        assert_eq!(e[1], Event { time: "10:00".into(), title: "designreview".into() });
        assert_eq!(e[2].time, "");
    }

    #[test]
    fn makes_ics_that_reads_back() {
        let ics = ics_for("lunch, priya", "2026-11-27 13:00", 60, "u1").unwrap();
        let e = events_on(&ics, "20261127");
        assert_eq!(e, vec![Event { time: "13:00".into(), title: "lunch, priya".into() }]);
        assert!(ics_for("x", "tomorrow", 30, "u").is_err());
        assert!(ics_for("x", "2026-13-01 10:00", 30, "u").is_err());
    }
}
