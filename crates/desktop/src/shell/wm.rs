//! Window management beyond what Hyprland draws: controls for every window, moving tiles by
//! dragging, focus mode with its shelf, and the tile limit. This file is the logic (parsing,
//! geometry, bookkeeping) and the state; `wmui.rs` draws it and `ui.rs` owns the surfaces.

use super::hypr;
use crate::spring::Spring;
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The smallest tile worth having, in logical pixels.
pub const MIN_TILE: (f32, f32) = (460.0, 340.0);
/// Focus must rest on a window this long before its controls slide down.
pub const SHOW_AFTER: Duration = Duration::from_millis(150);
/// The pointer must be away from the window and its controls this long before they slide up.
pub const HIDE_AFTER: Duration = Duration::from_millis(1500);
pub const MINIMISED: &str = "special:minimized";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Win {
    pub addr: String,
    pub pid: u32,
    pub class: String,
    pub title: String,
    pub at: (i32, i32),
    pub size: (i32, i32),
    pub ws: i64,
    pub ws_name: String,
    pub floating: bool,
    /// 0 none, 1 maximised, 2 fullscreen.
    pub fullscreen: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mon {
    pub x: i32,
    pub y: i32,
    pub w: f32,
    pub h: f32,
    /// Left, top, right, bottom: what bars and docks reserve.
    pub reserved: [f32; 4],
}

impl Mon {
    /// The room tiles share, after bars, docks and the outer gaps.
    pub fn work(&self, gaps_out: f32) -> (f32, f32) {
        (
            self.w - self.reserved[0] - self.reserved[2] - 2.0 * gaps_out,
            self.h - self.reserved[1] - self.reserved[3] - 2.0 * gaps_out,
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fetch {
    pub wins: Vec<Win>,
    pub mon: Mon,
    pub active: Option<String>,
    pub ws: i64,
}

fn json(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

fn pair(v: &Value) -> (i32, i32) {
    (v[0].as_f64().unwrap_or(0.0) as i32, v[1].as_f64().unwrap_or(0.0) as i32)
}

fn win_of(c: &Value) -> Option<Win> {
    let w = Win {
        addr: c["address"].as_str().unwrap_or_default().to_string(),
        pid: c["pid"].as_u64().unwrap_or_default() as u32,
        class: hypr::canon_class(c["class"].as_str().unwrap_or_default(), c["title"].as_str().unwrap_or_default()),
        title: c["title"].as_str().unwrap_or_default().to_string(),
        at: pair(&c["at"]),
        size: pair(&c["size"]),
        ws: c["workspace"]["id"].as_i64().unwrap_or(0),
        ws_name: c["workspace"]["name"].as_str().unwrap_or_default().to_string(),
        floating: c["floating"].as_bool().unwrap_or(false),
        fullscreen: c["fullscreen"].as_i64().unwrap_or(0),
    };
    let parked = w.ws_name.starts_with("special:");
    (!w.addr.is_empty() && c["mapped"].as_bool().unwrap_or(true) && (parked || !c["hidden"].as_bool().unwrap_or(false)))
        .then_some(w)
}

/// Mapped windows, including those parked on special workspaces.
pub fn parse_wins(s: &str) -> Vec<Win> {
    json(s).as_array().into_iter().flatten().filter_map(win_of).collect()
}

pub fn parse_mon(s: &str) -> Option<Mon> {
    let v = json(s);
    let all = v.as_array()?;
    let m = all.iter().find(|m| m["focused"].as_bool().unwrap_or(false)).or_else(|| all.first())?;
    let scale = m["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
    let r = &m["reserved"];
    let res = |i: usize| r[i].as_f64().unwrap_or(0.0) as f32;
    Some(Mon {
        x: m["x"].as_i64().unwrap_or(0) as i32,
        y: m["y"].as_i64().unwrap_or(0) as i32,
        w: (m["width"].as_f64()? / scale) as f32,
        h: (m["height"].as_f64()? / scale) as f32,
        reserved: [res(0), res(1), res(2), res(3)],
    })
}

/// The pointer, in the same global logical pixels as window positions.
pub fn parse_cursor(s: &str) -> Option<(f32, f32)> {
    let v = json(s);
    Some((v["x"].as_f64()? as f32, v["y"].as_f64()? as f32))
}

/// An address from an event (no `0x`) or from JSON (with it), in the JSON form.
pub fn addr(s: &str) -> String {
    let s = s.trim();
    if s.starts_with("0x") { s.to_string() } else { format!("0x{s}") }
}

pub fn fetch() -> Option<Fetch> {
    let wins = parse_wins(&hypr::request("j/clients").ok()?);
    let mon = parse_mon(&hypr::request("j/monitors").ok()?)?;
    let active = json(&hypr::request("j/activewindow").ok()?)["address"].as_str().map(str::to_string);
    let ws = hypr::parse_active_workspace(&hypr::request("j/activeworkspace").ok()?);
    Some(Fetch { wins, mon, active, ws })
}

/// The pointer, and the focused window's current geometry (it changes without an event when
/// someone resizes it by its border). The geometry is only asked for when `full` (a drag or the
/// controls are up) or the pointer moved since `last`: while it rests, one request is enough.
pub fn poll(last: Option<(f32, f32)>, full: bool) -> Option<((f32, f32), Option<Win>)> {
    let c = cursor()?;
    if !full && last == Some(c) {
        return Some((c, None));
    }
    let w = win_of(&json(&hypr::request("j/activewindow").unwrap_or_default()));
    Some((c, w))
}

/// The drop overlay already has the target windows from the compositor snapshot.
pub fn cursor() -> Option<(f32, f32)> {
    parse_cursor(&hypr::request("j/cursorpos").ok()?)
}

pub fn gaps() -> (f32, f32) {
    let get = |name: &str, d: f32| {
        let v = json(&hypr::request(&format!("j/getoption {name}")).unwrap_or_default());
        v["int"]
            .as_f64()
            .map(|x| x as f32)
            .or_else(|| v["custom"].as_str()?.split_whitespace().next()?.parse().ok())
            .unwrap_or(d)
    };
    (get("general:gaps_in", 4.0), get("general:gaps_out", 8.0))
}

// ---- the tile limit ------------------------------------------------------------------------

/// How many tiles a dwindle layout can hold before one gets smaller than [`MIN_TILE`]: each new
/// window splits the newest tile, alternately across and down.
pub fn max_tiles(work_w: f32, work_h: f32, gap_in: f32) -> usize {
    let (mut w, mut h, mut n) = (work_w, work_h, 1usize);
    while n < 16 {
        let (nw, nh) = if n % 2 == 1 { ((w - gap_in) / 2.0, h) } else { (w, (h - gap_in) / 2.0) };
        if nw < MIN_TILE.0 || nh < MIN_TILE.1 {
            break;
        }
        (w, h, n) = (nw, nh, n + 1);
    }
    n
}

fn is_tile(w: &Win) -> bool {
    !w.floating && w.ws > 0 && w.fullscreen != 2
}

pub fn tiles_on(wins: &[Win], ws: i64) -> usize {
    wins.iter().filter(|w| w.ws == ws && is_tile(w)).count()
}

/// Whether a window that just opened is one the limit applies to: a tile. Popups and dialogs
/// float (a tile's size says nothing, dwindle squeezes them all).
pub fn limited(w: &Win) -> bool {
    is_tile(w)
}

/// The first desktop after `from` with room for another tile.
pub fn next_workspace(wins: &[Win], from: i64, max: usize) -> i64 {
    (from + 1..).find(|id| tiles_on(wins, *id) < max).unwrap_or(from + 1)
}

pub fn full_message(from: i64, to: i64) -> String {
    format!("DESKTOP {from} IS FULL · OPENED ON DESKTOP {to}")
}

/// Runs when a window opens: moves it on when its desktop is at the limit. Returns the desktops
/// it was moved from and to.
pub fn enforce_limit(address: &str) -> Option<(i64, i64)> {
    let cfg = crate::settings::windows::Cfg::load();
    if !cfg.auto_tile || cfg.manual_split {
        return None;
    }
    let f = fetch()?;
    let w = f.wins.iter().find(|w| w.addr == address)?;
    if !limited(w) {
        return None;
    }
    let (gap_in, gap_out) = gaps();
    let (ww, wh) = f.mon.work(gap_out);
    let max = max_tiles(ww, wh, gap_in);
    if tiles_on(&f.wins, w.ws) <= max {
        return None;
    }
    let to = next_workspace(&f.wins, w.ws, max);
    hypr::dispatch(&format!("movetoworkspace {to},address:{address}"));
    Some((w.ws, to))
}

// ---- who gets controls -----------------------------------------------------------------------

/// The quick-ask popup and the installer: ours, but not windows to close or tile by hand.
fn is_popup(title: &str) -> bool {
    title == "Ask quick" || title.starts_with("Install")
}

/// Old processes survive an atomic upgrade. Keep their shell controls until
/// the app is reopened with the same executable as this shell.
pub fn native_app(w: &Win) -> bool {
    matches!(
        w.class.as_str(),
        "tripppin-ask" | "tripppin-files" | "tripppin-settings" | "tripppin-trippers" | "tripppin-apps"
    )
}

pub fn framed(w: &Win) -> bool {
    #[cfg(target_os = "linux")]
    if !native_app(w) {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(app) = std::fs::metadata(format!("/proc/{}/exe", w.pid)) else { return false };
        std::fs::metadata("/proc/self/exe").is_ok_and(|me| me.dev() == app.dev() && me.ino() == app.ino())
    }
    #[cfg(not(target_os = "linux"))]
    {
        native_app(w)
    }
}

/// Clients without native controls retain the shell fallback.
pub fn wants_controls(w: &Win) -> bool {
    w.floating && !framed(w) && w.ws > 0 && w.fullscreen != 2 && !is_popup(&w.title)
}

/// The tile under a point, other than `src`, on `ws`.
pub fn drop_target<'a>(wins: &'a [Win], ws: i64, src: &str, p: (f32, f32)) -> Option<&'a Win> {
    wins.iter().find(|w| {
        w.ws == ws
            && w.addr != src
            && !w.floating
            && p.0 >= w.at.0 as f32
            && p.0 < (w.at.0 + w.size.0) as f32
            && p.1 >= w.at.1 as f32
            && p.1 < (w.at.1 + w.size.1) as f32
    })
}

// ---- names under keys -------------------------------------------------------------------------

const NAMES: [(&str, &str); 20] = [
    ("bitwarden", "BITWRD"),
    ("chromium", "CHROME"),
    ("google-chrome", "CHROME"),
    ("firefox", "FOX"),
    ("kitty", "TERM"),
    ("alacritty", "TERM"),
    ("foot", "TERM"),
    ("code", "CODE"),
    ("org.gnome.nautilus", "FILES"),
    ("thunar", "FILES"),
    ("libreoffice", "OFFICE"),
    ("vlc", "VLC"),
    ("obsidian", "NOTES"),
    ("tripppin-desktop", "TRIP"),
    ("tripppin-ask", "ASK"),
    ("tripppin-files", "FILES"),
    ("tripppin-trippers", "TRIPRS"),
    ("tripppin-apps", "STORE"),
    ("tripppin-settings", "SET"),
    ("tripppin-installer", "SETUP"),
];

/// Up to six capitals for a key: from a small table, else the first word; a long word loses its
/// vowels rather than its end, so it is never cut mid-word.
pub fn short_name(class: &str) -> String {
    let lower = class.to_lowercase();
    if let Some((_, n)) = NAMES.iter().find(|(c, _)| *c == lower) {
        return (*n).to_string();
    }
    let word = class.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).unwrap_or("?");
    let up = word.to_uppercase();
    if up.chars().count() <= 6 {
        return up;
    }
    let mut out: String = up.chars().take(1).collect();
    out.extend(up.chars().skip(1).filter(|c| !"AEIOU".contains(*c)));
    out.chars().take(6).collect()
}

// ---- focus mode -------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Focus {
    pub ws: i64,
    pub current: String,
    /// Windows on the shelf, in the order they went there.
    pub shelf: Vec<String>,
    /// Every window of the desktop as it was, in reading order.
    pub order: Vec<String>,
}

/// What closing a window does to focus mode.
#[derive(Clone, Debug, PartialEq)]
pub enum Closed {
    Nothing,
    /// The focused window went: this shelf window takes its place.
    Promote(String),
    /// Nothing is left on the shelf: leave.
    Leave,
}

impl Focus {
    pub fn special(&self) -> String {
        format!("special:shelf-{}", self.ws)
    }

    /// Focus mode for `current` on `ws`, from the windows there; the rest go on the shelf.
    pub fn enter(ws: i64, current: &str, wins: &[Win]) -> Focus {
        let mut on: Vec<&Win> = wins.iter().filter(|w| w.ws == ws).collect();
        on.sort_by_key(|w| (w.at.1, w.at.0));
        let order: Vec<String> = on.iter().map(|w| w.addr.clone()).collect();
        let shelf = order.iter().filter(|a| *a != current).cloned().collect();
        Focus { ws, current: current.to_string(), shelf, order }
    }

    pub fn enter_cmds(&self) -> Vec<String> {
        let mut c: Vec<String> =
            self.shelf.iter().map(|a| format!("movetoworkspacesilent {},address:{a}", self.special())).collect();
        c.push(format!("focuswindow address:{}", self.current));
        c
    }

    /// Makes `to` the focused window; the one that was goes on the shelf, in `to`'s place.
    pub fn swap_to(&mut self, to: &str) -> Option<String> {
        let at = self.shelf.iter().position(|a| a == to)?;
        let old = std::mem::replace(&mut self.current, to.to_string());
        self.shelf[at] = old.clone();
        Some(old)
    }

    pub fn swap_cmds(&self, old: &str) -> Vec<String> {
        vec![
            format!("movetoworkspacesilent {},address:{}", self.ws, self.current),
            format!("movetoworkspacesilent {},address:{old}", self.special()),
            format!("focuswindow address:{}", self.current),
        ]
    }

    /// A window opened on this desktop: it becomes the focused one. Returns the one it replaced.
    pub fn adopt(&mut self, new: &str) -> Option<String> {
        if self.current == new || self.shelf.iter().any(|a| a == new) {
            return None;
        }
        let old = std::mem::replace(&mut self.current, new.to_string());
        self.shelf.push(old.clone());
        self.order.push(new.to_string());
        Some(old)
    }

    pub fn adopt_cmds(&self, old: &str) -> Vec<String> {
        vec![format!("movetoworkspacesilent {},address:{old}", self.special())]
    }

    pub fn closed(&mut self, gone: &str) -> Closed {
        self.order.retain(|a| a != gone);
        if self.current == gone {
            if self.shelf.is_empty() {
                return Closed::Leave;
            }
            let next = self.shelf.remove(0);
            self.current = next.clone();
            return Closed::Promote(next);
        }
        let before = self.shelf.len();
        self.shelf.retain(|a| a != gone);
        if self.shelf.len() != before && self.shelf.is_empty() { Closed::Leave } else { Closed::Nothing }
    }

    pub fn promote_cmds(&self) -> Vec<String> {
        vec![
            format!("movetoworkspacesilent {},address:{}", self.ws, self.current),
            format!("focuswindow address:{}", self.current),
        ]
    }

    /// Puts everything back in its old order: when the focused window was not first it steps
    /// out for a moment so it re-enters in its place.
    pub fn leave_cmds(&self) -> Vec<String> {
        let mut c = Vec::new();
        let bounce = self.order.first().is_some_and(|f| *f != self.current);
        if bounce {
            c.push(format!("movetoworkspacesilent {},address:{}", self.special(), self.current));
        }
        for a in &self.order {
            if bounce || *a != self.current {
                c.push(format!("movetoworkspacesilent {},address:{a}", self.ws));
            }
        }
        c.push(format!("focuswindow address:{}", self.current));
        c
    }
}

// ---- state ------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Minimise,
    Maximise,
    Close,
    Grip,
}

impl Act {
    pub fn name(self) -> &'static str {
        match self {
            Act::Minimise => "MINIMISE",
            Act::Maximise => "MAXIMISE",
            Act::Close => "CLOSE",
            Act::Grip => "DRAG TO MOVE",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Ev {
    /// A line from Hyprland's event socket.
    Line(String),
    Fetched(Option<Box<Fetch>>),
    Poll,
    Pointer(Option<((f32, f32), Option<Win>)>),
    Address(String, Act),
    Press(Act),
    Native(u32, Act),
    NativeDrop(u32),
    /// A double click on the strip.
    Double,
    Hover(Option<Act>),
    DragEnd,
    Cancel,
    /// Super+drag began or ended (Hyprland's mouse binds run `shell --mdrag down|up`).
    HoldStart,
    HoldEnd,
    FocusToggle,
    ShelfSwap(String),
    Restore(String),
    /// The tray's +N key: show or hide the list of every minimised window.
    TrayMore,
    Full(Option<(i64, i64)>),
    Noop,
}

#[derive(Debug)]
pub struct Drag {
    pub src: String,
    pub target: Option<String>,
    pub outer: bool,
    pub partner: Option<String>,
    pub origin: Option<(f32, f32)>,
    pub zone: Zone,
    pub preview: Option<[crate::spring::Spring; 4]>,
    pub started: Instant,
    pub from_ws: i64,
    center_radius: f32,
    /// -1 or 1 while the pointer is on the left or right screen edge.
    pub edge: i32,
    /// Since when the pointer has rested on that edge.
    pub edge_since: Option<Instant>,
    /// The drag already went to another desktop from this edge visit, so letting go there
    /// drops it where it is.
    pub switched: bool,
}

impl Drag {
    pub fn new(src: String, from_ws: i64) -> Drag {
        Drag {
            src,
            from_ws,
            center_radius: crate::settings::windows::Cfg::load().snap.center_radius(),
            started: Instant::now(),
            target: None,
            outer: false,
            partner: None,
            origin: None,
            zone: Zone::Swap,
            preview: None,
            edge: 0,
            edge_since: None,
            switched: false,
        }
    }

    /// How far through the edge dwell it is, 0 to 1.
    pub fn dwell(&self, now: Instant) -> f32 {
        self.edge_since.map_or(0.0, |t| now.duration_since(t).as_secs_f32() / EDGE_DWELL.as_secs_f32()).min(1.0)
    }
}

/// A window Hyprland is moving for Super+drag: only the edge dwell is ours.
#[derive(Debug, Default)]
pub struct Hold {
    /// The window under the pointer when the drag began (found on the first poll).
    pub src: Option<String>,
    pub edge: i32,
    pub edge_since: Option<Instant>,
    pub switched: bool,
    pub started: Option<Instant>,
}

/// One pointer sample for an edge dwell: tracks the edge and says when the dwell has run out.
fn dwell_step(edge: &mut i32, since: &mut Option<Instant>, switched: &mut bool, now_edge: i32, now: Instant) -> bool {
    if now_edge != *edge {
        *since = (now_edge != 0).then_some(now);
        if now_edge == 0 {
            *switched = false;
        }
    }
    *edge = now_edge;
    *edge != 0 && since.is_some_and(|t| now.duration_since(t) >= EDGE_DWELL)
}

/// The topmost window of desktop `ws` under `p` (floating ones sit on top).
pub fn window_at(wins: &[Win], ws: i64, p: (f32, f32)) -> Option<&Win> {
    let hit = |w: &&Win| {
        w.ws == ws
            && p.0 >= w.at.0 as f32
            && p.0 < (w.at.0 + w.size.0) as f32
            && p.1 >= w.at.1 as f32
            && p.1 < (w.at.1 + w.size.1) as f32
    };
    wins.iter().filter(|w| w.floating).find(hit).or_else(|| wins.iter().find(hit))
}

/// How long a dragged window rests on a screen edge before the desktop switches under it.
pub const EDGE_DWELL: Duration = Duration::from_millis(500);

/// The desktop a dwell on edge `dir` switches to, if any: not a second new one past the last
/// (a window alone on a new desktop has nowhere newer to go).
pub fn dwell_ws(wins: &[Win], cur: i64, dir: i32, src: &str) -> Option<i64> {
    let ws = edge_ws(wins, cur, dir)?;
    let exists = wins.iter().any(|w| w.ws == ws);
    let alone = !wins.iter().any(|w| w.ws == cur && w.addr != src);
    (exists || !alone).then_some(ws)
}

const EDGE_PX: f32 = 3.0;

/// -1 or 1 when the pointer is on the left or right edge of the monitor, else 0.
pub fn edge_of(c: (f32, f32), mon: &Mon) -> i32 {
    let x = c.0 - mon.x as f32;
    if x <= EDGE_PX {
        -1
    } else if x >= mon.w - 1.0 - EDGE_PX {
        1
    } else {
        0
    }
}

/// Only move to occupied neighbours. Creating a workspace is an explicit + action.
pub fn edge_ws(wins: &[Win], cur: i64, dir: i32) -> Option<i64> {
    let ids = wins.iter().map(|w| w.ws).filter(|&id| id > 0);
    if dir > 0 { ids.filter(|&id| id > cur).min() } else { ids.filter(|&id| id < cur).max() }
}

pub fn edge_cmds(src: &str, ws: i64) -> Vec<String> {
    vec![format!("movetoworkspace {ws},address:{src}")]
}

/// Where on the target window a dragged window is dropped: the middle swaps, an edge splits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Zone {
    #[default]
    Swap,
    Left,
    Right,
    Up,
    Down,
}

impl Zone {
    /// The zone at a point given as fractions (0 to 1) of the target's width and height.
    pub fn at(fx: f32, fy: f32, center_radius: f32) -> Zone {
        let (dx, dy) = (fx - 0.5, fy - 0.5);
        if dx.abs() < center_radius && dy.abs() < center_radius {
            Zone::Swap
        } else if dx.abs() >= dy.abs() {
            if dx < 0.0 { Zone::Left } else { Zone::Right }
        } else if dy < 0.0 {
            Zone::Up
        } else {
            Zone::Down
        }
    }

    /// Pixel rectangle selected before the compositor is asked to retile.
    pub fn projection(self, w: f32, h: f32) -> (f32, f32, f32, f32) {
        match self {
            Self::Swap => (0., 0., w, h),
            Self::Left => (0., 0., w / 2., h),
            Self::Right => (w / 2., 0., w / 2., h),
            Self::Up => (0., 0., w, h / 2.),
            Self::Down => (0., h / 2., w, h / 2.),
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Zone::Swap => "Swap windows",
            Zone::Left => "Left half",
            Zone::Right => "Right half",
            Zone::Up => "Top half",
            Zone::Down => "Bottom half",
        }
    }
}

/// Hyprland commands that drop `src` onto `target` in `zone`: a swap, or a re-tile into the
/// chosen half (the target's pre-selected side takes the window as it comes back from a stash).
pub fn drop_cmds(src: &str, target: &str, zone: Zone, ws: i64) -> Vec<String> {
    let dir = match zone {
        Zone::Swap => return vec![format!("focuswindow address:{src}"), format!("swapwindow address:{target}")],
        Zone::Left => "l",
        Zone::Right => "r",
        Zone::Up => "u",
        Zone::Down => "d",
    };
    vec![
        format!("focuswindow address:{target}"),
        format!("layoutmsg preselect {dir}"),
        format!("movetoworkspacesilent special:tilingtmp,address:{src}"),
        format!("movetoworkspacesilent {ws},address:{src}"),
        format!("focuswindow address:{src}"),
    ]
}

pub struct Wm {
    pub f: Fetch,
    pub reveal: Spring,
    pub hover: Option<Act>,
    /// The window whose controls are up (or about to be).
    pub cand: Option<String>,
    focus_since: Option<Instant>,
    outside_since: Option<Instant>,
    pub want: bool,
    pub cursor: Option<(f32, f32)>,
    pub drag: Option<Drag>,
    /// Super+drag, between Hyprland's press and release binds.
    pub hold: Option<Hold>,
    /// Commands a drag preview wants run now.
    pub pending: Vec<String>,
    pub focus: Option<Focus>,
    /// Where a minimised window came from.
    pub from_ws: HashMap<String, i64>,
    pub fetch_busy: bool,
    pub fetch_again: bool,
    pub poll_busy: bool,
    /// The tray shows its whole list instead of the first few.
    pub tray_more: bool,
}

/// Events that can change which windows exist, where they are or which one has focus.
pub fn interesting(line: &str) -> bool {
    let name = line.split(">>").next().unwrap_or_default();
    matches!(
        name,
        "activewindowv2"
            | "openwindow"
            | "closewindow"
            | "movewindow"
            | "movewindowv2"
            | "windowtitle"
            | "windowtitlev2"
            | "fullscreen"
            | "workspacev2"
            | "focusedmon"
            | "changefloatingmode"
            | "destroyworkspace"
    )
}

/// The data of an event line, split on commas into at most `n` parts.
pub fn event_args(line: &str, n: usize) -> Vec<String> {
    line.split_once(">>").map(|(_, d)| d.splitn(n, ',').map(str::to_string).collect()).unwrap_or_default()
}

impl Wm {
    pub fn new() -> Self {
        Wm {
            f: Fetch::default(),
            reveal: Spring::new(0.0),
            hover: None,
            cand: None,
            focus_since: None,
            outside_since: None,
            want: false,
            cursor: None,
            drag: None,
            hold: None,
            pending: Vec::new(),
            focus: None,
            from_ws: HashMap::new(),
            fetch_busy: false,
            fetch_again: false,
            poll_busy: false,
            tray_more: false,
        }
    }

    pub fn win(&self, a: &str) -> Option<&Win> {
        self.f.wins.iter().find(|w| w.addr == a)
    }

    pub fn active_win(&self) -> Option<&Win> {
        self.f.active.as_deref().and_then(|a| self.win(a))
    }

    pub fn cand_win(&self) -> Option<&Win> {
        self.cand.as_deref().and_then(|a| self.win(a))
    }

    /// Windows parked by MINIMISE.
    pub fn minimised(&self) -> Vec<&Win> {
        self.f.wins.iter().filter(|w| w.ws_name == MINIMISED).collect()
    }

    /// The shelf's windows, in order.
    pub fn shelf(&self) -> Vec<&Win> {
        self.focus.as_ref().map(|f| f.shelf.iter().filter_map(|a| self.win(a)).collect()).unwrap_or_default()
    }

    /// Whether the shelf shows: focus mode is on for the desktop in view.
    pub fn shelf_visible(&self) -> bool {
        self.focus.as_ref().is_some_and(|f| f.ws == self.f.ws)
    }

    /// How often to look at the pointer: fast while something moves, slowly while a focused
    /// window just waits for the pointer to come near (#126).
    pub fn poll_every(&self) -> std::time::Duration {
        let ms = if self.drag.is_some() {
            16
        } else if self.hold.is_some() {
            33
        } else if self.reveal.value > 0.01 || self.want {
            100
        } else {
            200
        };
        std::time::Duration::from_millis(ms)
    }

    /// Whether the poll should also read the window geometry.
    pub fn poll_full(&self) -> bool {
        self.drag.is_some() || self.reveal.value > 0.01 || self.want
    }

    pub fn polling(&self) -> bool {
        self.cand.is_some() || self.reveal.value > 0.01 || self.drag.is_some() || self.hold.is_some()
    }

    pub fn apply(&mut self, f: Fetch, now: Instant) {
        self.f = f;
        let eligible = self.active_win().filter(|w| wants_controls(w)).map(|w| w.addr.clone());
        if eligible != self.cand {
            self.cand = eligible;
            self.focus_since = Some(now);
            self.outside_since = None;
            self.want = false;
            if self.drag.is_none() {
                self.reveal.value = 0.0;
                self.reveal.to(0.0);
            }
        }
        self.decide(now);
    }

    /// The poll came back: is the pointer near the window, and should the controls be up?
    pub fn pointer(&mut self, c: (f32, f32), geo: Option<Win>, now: Instant) {
        self.cursor = Some(c);
        if let Some(g) = geo
            && let Some(w) = self.f.wins.iter_mut().find(|w| w.addr == g.addr)
        {
            w.at = g.at;
            w.size = g.size;
            w.fullscreen = g.fullscreen;
            w.floating = g.floating;
        }
        let mut cmds = Vec::new();
        if let Some(d) = &mut self.drag {
            if d.origin.is_some_and(|o| (o.0 - c.0).hypot(o.1 - c.1) > 6.) {
                d.partner = None;
            }
            let outside = super::edge::outer(&self.f, c);
            let t = drop_target(&self.f.wins, self.f.ws, &d.src, c);
            d.outer = outside.is_some();
            let mut edge = edge_of(c, &self.f.mon);
            if !d.switched && (outside.is_some() || t.is_some() || edge_ws(&self.f.wins, self.f.ws, edge).is_none()) {
                edge = 0;
            }
            let dwelt = dwell_step(&mut d.edge, &mut d.edge_since, &mut d.switched, edge, now);
            d.zone = t
                .map(|w| {
                    Zone::at(
                        (c.0 - w.at.0 as f32) / w.size.0.max(1) as f32,
                        (c.1 - w.at.1 as f32) / w.size.1.max(1) as f32,
                        d.center_radius,
                    )
                })
                .unwrap_or_default();
            if let Some(zone) = outside {
                d.zone = zone;
                let m = self.f.mon;
                let (w, h) = m.work(0.);
                let (x, y, width, height) = zone.projection(w, h);
                d.preview = Some(
                    [x + m.reserved[0], y + m.reserved[1], width, height]
                        .map(|v| crate::spring::Spring::with(v, 0.205, 0.94)),
                );
                d.target = None;
                return;
            }
            if let Some(w) = t
                && !super::edge::can_split(w.size, d.zone)
                && super::edge::tiles(&self.f).count() > 2
            {
                d.zone = Zone::Swap;
            }
            // Settle the outline only. The actual hit zone follows the pointer immediately.
            if let Some(w) = t {
                let (x, y, width, height) = d.zone.projection(w.size.0 as f32, w.size.1 as f32);
                let rect = [x, y, width, height];
                if d.target.as_deref() != Some(&w.addr) {
                    d.preview = Some(rect.map(|v| crate::spring::Spring::with(v, 0.205, 0.94)));
                } else if let Some(edges) = &mut d.preview {
                    for (edge, value) in edges.iter_mut().zip(rect) {
                        edge.to(value);
                        edge.tick(now);
                    }
                }
            } else {
                d.preview = None;
            }
            d.target = t.map(|w| w.addr.clone());
            // Held on the edge long enough: go to that desktop, window and all, and carry on.
            if dwelt && let Some(ws) = dwell_ws(&self.f.wins, self.f.ws, d.edge, &d.src) {
                cmds.push(format!("movetoworkspace {ws},address:{}", d.src));
                if let Some(w) = self.f.wins.iter_mut().find(|w| w.addr == d.src) {
                    w.ws = ws;
                }
                self.f.ws = ws;
                d.target = None;
                d.switched = true;
                d.edge_since = Some(now);
            }
        }
        if let Some(h) = &mut self.hold {
            if h.src.is_none() {
                h.src = window_at(&self.f.wins, self.f.ws, c).map(|w| w.addr.clone());
            }
            let dwelt = dwell_step(&mut h.edge, &mut h.edge_since, &mut h.switched, edge_of(c, &self.f.mon), now);
            if dwelt
                && let Some(src) = h.src.clone()
                && let Some(ws) = dwell_ws(&self.f.wins, self.f.ws, h.edge, &src)
            {
                // Hyprland keeps the drag going when the window it holds moves desktop.
                cmds.push(format!("movetoworkspace {ws},address:{src}"));
                if let Some(w) = self.f.wins.iter_mut().find(|w| w.addr == src) {
                    w.ws = ws;
                }
                self.f.ws = ws;
                h.switched = true;
                h.edge_since = Some(now);
            }
        }
        self.pending = cmds;
        self.decide(now);
    }

    fn near(&self) -> bool {
        let (Some(c), Some(w)) = (self.cursor, self.cand_win()) else { return false };
        let (x, y) = (w.at.0 as f32, w.at.1 as f32);
        c.0 >= x - 4.0 && c.0 < x + w.size.0 as f32 + 4.0 && c.1 >= y - 4.0 && c.1 < y + w.size.1 as f32 + 4.0
    }

    fn decide(&mut self, now: Instant) {
        if self.cand.is_none() {
            self.want = false;
        } else {
            if self.near() || self.drag.is_some() {
                self.outside_since = None;
            } else {
                self.outside_since.get_or_insert(now);
            }
            let settled = self.focus_since.is_some_and(|t| now.duration_since(t) >= SHOW_AFTER);
            let gone = self.outside_since.is_some_and(|t| now.duration_since(t) >= HIDE_AFTER);
            self.want = self.cand_win().is_some_and(native_app) || (settled && !gone);
        }
        self.reveal.to(if self.want { 1.0 } else { 0.0 });
    }

    /// Where the controls go: the top right inside the window's frame, in monitor coordinates.
    pub fn ctl_origin(&self, w: &Win, width: i32) -> (i32, i32) {
        (w.at.0 + w.size.0 - width - 6 - self.f.mon.x, w.at.1 - self.f.mon.y + 1)
    }

    /// The desktop a minimised window comes back to.
    pub fn home_of(&self, a: &str) -> i64 {
        self.from_ws.get(a).copied().filter(|w| *w > 0).unwrap_or(self.f.ws)
    }
}

pub fn dispatch_all(cmds: &[String]) {
    // Apply a tile move in one compositor turn. In particular, never
    // render the temporary parking workspace between detach and reattach.
    if cmds.len() > 1 && cmds.iter().all(|c| !c.contains([';', '\n', '\r'])) {
        let _ = hypr::request(&format!("[[BATCH]]dispatch {}", cmds.join(";dispatch ")));
    } else {
        for c in cmds {
            hypr::dispatch(c);
        }
    }
}

pub fn maximise_cmd(w: &Win) -> String {
    if w.fullscreen == 1 { "fullscreenstate 0 0".into() } else { "fullscreenstate 1 0".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_zones_split_by_edge_and_swap_in_the_middle() {
        assert_eq!(Zone::at(0.5, 0.5, 0.25), Zone::Swap);
        assert_eq!(Zone::at(0.25, 0.5, 0.34), Zone::Swap);
        assert_eq!(Zone::at(0.25, 0.5, 0.16), Zone::Left);
        assert_eq!(Zone::at(0.1, 0.5, 0.25), Zone::Left);
        assert_eq!(Zone::at(0.9, 0.4, 0.25), Zone::Right);
        assert_eq!(Zone::at(0.5, 0.1, 0.25), Zone::Up);
        assert_eq!(Zone::at(0.6, 0.95, 0.25), Zone::Down);
        assert_eq!(drop_cmds("a", "b", Zone::Left, 2)[1], "layoutmsg preselect l");
    }

    fn win(a: &str, ws: i64, at: (i32, i32), size: (i32, i32)) -> Win {
        Win { addr: a.into(), class: "kitty".into(), ws, ws_name: ws.to_string(), at, size, ..Default::default() }
    }

    #[test]
    fn a_1080p_screen_holds_four_tiles() {
        let mon = Mon { w: 1920.0, h: 1080.0, reserved: [0.0, 40.0, 0.0, 104.0], ..Default::default() };
        let (w, h) = mon.work(8.0);
        assert_eq!(max_tiles(w, h, 4.0), 4);
        assert_eq!(max_tiles(800.0, 600.0, 4.0), 1);
        assert_eq!(max_tiles(3800.0, 2100.0, 4.0), 6);
    }

    #[test]
    fn full_desktops_pass_the_window_on() {
        let mut wins: Vec<Win> = (0..4).map(|i| win(&format!("0x{i}"), 1, (i, 0), (500, 400))).collect();
        wins.push(win("0x9", 2, (0, 0), (500, 400)));
        assert_eq!(tiles_on(&wins, 1), 4);
        assert_eq!(next_workspace(&wins, 1, 4), 2);
        wins.extend((0..3).map(|i| win(&format!("0xa{i}"), 2, (0, 0), (500, 400))));
        assert_eq!(next_workspace(&wins, 1, 4), 3);
        assert_eq!(full_message(1, 3), "DESKTOP 1 IS FULL · OPENED ON DESKTOP 3");
    }

    #[test]
    fn popups_and_floating_windows_are_exempt() {
        let mut w = win("0x1", 1, (0, 0), (500, 400));
        assert!(limited(&w));
        w.floating = true;
        assert!(!limited(&w));
        assert!(limited(&win("0x2", 1, (0, 0), (200, 100))));
        assert!(limited(&win("0x3", 1, (0, 0), (0, 0))));
        assert!(!limited(&win("0x4", -99, (0, 0), (500, 400))));
    }

    #[test]
    fn controls_for_every_app_but_popups() {
        assert!(!wants_controls(&Win {
            pid: std::process::id(),
            class: "tripppin-ask".into(),
            ws: 1,
            ..Default::default()
        }));
        assert!(!wants_controls(&Win { class: "tripppin-desktop".into(), ws: 1, ..Default::default() }));
        assert!(!wants_controls(&Win { title: "Ask quick".into(), ws: 1, ..Default::default() }));
        assert!(!wants_controls(&win("0x1", 1, (0, 0), (1, 1))));
    }

    #[test]
    fn a_drop_lands_on_the_tile_under_the_pointer() {
        let wins = vec![
            win("0xa", 1, (8, 48), (900, 900)),
            win("0xb", 1, (912, 48), (900, 440)),
            win("0xc", 2, (8, 48), (900, 900)),
        ];
        assert_eq!(drop_target(&wins, 1, "0xa", (1000.0, 100.0)).map(|w| w.addr.as_str()), Some("0xb"));
        assert!(drop_target(&wins, 1, "0xb", (1000.0, 100.0)).is_none());
        assert!(drop_target(&wins, 1, "0xa", (1000.0, 800.0)).is_none());
        assert_eq!(drop_target(&wins, 2, "0xa", (10.0, 100.0)).map(|w| w.addr.as_str()), Some("0xc"));
    }

    fn on_screen(wins: Vec<Win>) -> Wm {
        let mut wm = Wm::new();
        wm.f = Fetch { wins, mon: Mon { w: 1920.0, h: 1080.0, ..Default::default() }, active: None, ws: 1 };
        wm
    }

    #[test]
    fn preview_is_immediate_and_never_moves_windows() {
        let mut wm = on_screen(vec![win("a", 1, (0, 0), (800, 800)), win("b", 1, (800, 0), (800, 800))]);
        wm.drag = Some(Drag::new("a".into(), 1));
        let now = Instant::now();
        for (i, (x, y, z)) in
            [(850., 400., Zone::Left), (1200., 780., Zone::Down), (1200., 400., Zone::Swap)].into_iter().enumerate()
        {
            for dt in [0, 300] {
                wm.pointer((x, y), None, now + Duration::from_millis(i as u64 * 500 + dt));
                let d = wm.drag.as_ref().unwrap();
                assert_eq!(d.target.as_deref(), Some("b"));
                assert_eq!(d.zone, z);
                assert!(wm.pending.is_empty());
            }
        }
        assert_eq!(Zone::Down.projection(800., 800.), (0., 400., 800., 400.));
    }

    #[test]
    fn holding_a_grip_on_an_outer_edge_reserves_the_whole_side() {
        let mut wm = on_screen(vec![
            win("0xa", 1, (8, 48), (900, 900)),
            win("0xb", 1, (912, 48), (900, 900)),
            win("0xc", 2, (8, 48), (900, 900)),
        ]);
        wm.drag = Some(Drag::new("0xa".into(), 1));
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        wm.pointer((1919.0, 500.0), None, at(0));
        wm.pointer((1919.0, 500.0), None, at(300));
        assert!(wm.pending.is_empty());
        wm.pointer((1919., 500.), None, at(620));
        assert!(wm.pending.is_empty());
        let d = wm.drag.as_ref().unwrap();
        assert!(d.outer);
        assert_eq!(d.zone, Zone::Right);
    }

    #[test]
    fn super_drag_finds_its_window_and_dwells_too() {
        let mut wm = on_screen(vec![
            win("0xa", 1, (8, 48), (900, 900)),
            win("0xb", 1, (912, 48), (900, 900)),
            win("0xc", 2, (8, 48), (900, 900)),
        ]);
        wm.hold = Some(Hold::default());
        assert!(wm.polling());
        let t0 = Instant::now();
        wm.pointer((1000.0, 500.0), None, t0);
        assert_eq!(wm.hold.as_ref().unwrap().src.as_deref(), Some("0xb"));
        wm.pointer((0.0, 500.0), None, t0 + Duration::from_millis(100));
        wm.pointer((0.0, 500.0), None, t0 + Duration::from_millis(400));
        assert!(wm.pending.is_empty(), "no desktop before the first");
        wm.pointer((1919.0, 500.0), None, t0 + Duration::from_millis(500));
        wm.pointer((1919.0, 500.0), None, t0 + Duration::from_millis(1010));
        assert_eq!(wm.pending, vec!["movetoworkspace 2,address:0xb".to_string()]);
    }

    #[test]
    fn edges_do_not_create_workspaces() {
        let wins = [win("0xa", 3, (8, 48), (900, 900))];
        assert_eq!(edge_ws(&wins, 3, 1), None);
        assert_eq!(edge_ws(&wins, 3, -1), None);
    }
    #[test]
    fn key_names_are_short_and_whole() {
        assert_eq!(short_name("bitwarden"), "BITWRD");
        assert_eq!(short_name("Kitty"), "TERM");
        assert_eq!(short_name("gimp"), "GIMP");
        assert_eq!(short_name("org.kde.dolphin"), "ORG");
        assert_eq!(short_name("telegramdesktop"), "TLGRMD");
        assert!(short_name("something-long").chars().count() <= 6);
    }

    fn three() -> Vec<Win> {
        vec![
            win("0xb", 1, (900, 48), (900, 400)),
            win("0xa", 1, (8, 48), (880, 900)),
            win("0xc", 1, (900, 460), (900, 400)),
        ]
    }

    #[test]
    fn focus_mode_shelves_the_rest_in_reading_order() {
        let f = Focus::enter(1, "0xc", &three());
        assert_eq!(f.order, ["0xa", "0xb", "0xc"]);
        assert_eq!(f.shelf, ["0xa", "0xb"]);
        let cmds = f.enter_cmds();
        assert_eq!(cmds[0], "movetoworkspacesilent special:shelf-1,address:0xa");
        assert_eq!(cmds.last().unwrap(), "focuswindow address:0xc");
    }

    #[test]
    fn swapping_trades_places_with_the_shelf() {
        let mut f = Focus::enter(1, "0xc", &three());
        assert_eq!(f.swap_to("0xa").as_deref(), Some("0xc"));
        assert_eq!(f.current, "0xa");
        assert_eq!(f.shelf, ["0xc", "0xb"]);
        assert!(f.swap_to("0xzz").is_none());
        assert_eq!(f.swap_cmds("0xc")[1], "movetoworkspacesilent special:shelf-1,address:0xc");
    }

    #[test]
    fn leaving_restores_the_original_order() {
        let f = Focus::enter(1, "0xc", &three());
        let c = f.leave_cmds();
        assert_eq!(c[0], "movetoworkspacesilent special:shelf-1,address:0xc");
        let back: Vec<&str> =
            c.iter().filter(|x| x.starts_with("movetoworkspacesilent 1,")).map(String::as_str).collect();
        assert_eq!(back.len(), 3);
        assert!(back[0].ends_with("0xa") && back[2].ends_with("0xc"));
        // The first window needs no bounce.
        let f = Focus::enter(1, "0xa", &three());
        assert!(!f.leave_cmds()[0].contains("special"));
        assert_eq!(f.leave_cmds().iter().filter(|x| x.starts_with("movetoworkspacesilent 1,")).count(), 2);
    }

    #[test]
    fn closing_windows_in_focus_mode() {
        let mut f = Focus::enter(1, "0xc", &three());
        assert_eq!(f.closed("0xb"), Closed::Nothing);
        assert_eq!(f.closed("0xc"), Closed::Promote("0xa".into()));
        assert_eq!(f.current, "0xa");
        assert_eq!(f.closed("0xa"), Closed::Leave);
        let mut f = Focus::enter(1, "0xc", &three());
        f.adopt("0xd");
        assert_eq!((f.current.as_str(), f.shelf.len()), ("0xd", 3));
    }

    #[test]
    fn controls_wait_then_slide_and_leave_after_a_pause() {
        let mut wm = Wm::new();
        let t0 = Instant::now();
        let wins = vec![Win { floating: true, ..win("0x1", 1, (100, 100), (800, 600)) }];
        wm.apply(Fetch { wins, mon: Mon::default(), active: Some("0x1".into()), ws: 1 }, t0);
        assert_eq!(wm.cand.as_deref(), Some("0x1"));
        assert!(!wm.want);
        wm.pointer((200.0, 200.0), None, t0 + Duration::from_millis(200));
        assert!(wm.want);
        wm.pointer((1500.0, 900.0), None, t0 + Duration::from_millis(300));
        assert!(wm.want);
        wm.pointer((1500.0, 900.0), None, t0 + Duration::from_millis(1900));
        assert!(!wm.want);
        wm.pointer((300.0, 300.0), None, t0 + Duration::from_millis(2000));
        assert!(wm.want);
    }

    #[test]
    fn reads_hyprland_json() {
        let c = r#"[{"address":"0x1","mapped":true,"hidden":false,"at":[9,49],"size":[946,454],"workspace":{"id":1,"name":"1"},"floating":false,"class":"kitty","title":"t","fullscreen":1},
                    {"address":"0x2","mapped":true,"hidden":true,"at":[0,0],"size":[10,10],"workspace":{"id":-98,"name":"special:minimized"},"floating":false,"class":"x","title":"y","fullscreen":0}]"#;
        let w = parse_wins(c);
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].at, w[0].size, w[0].fullscreen), ((9, 49), (946, 454), 1));
        assert_eq!(maximise_cmd(&w[0]), "fullscreenstate 0 0");
        let m = parse_mon(
            r#"[{"x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"focused":true,"reserved":[0,40,0,104]}]"#,
        )
        .unwrap();
        assert_eq!(m.work(8.0), (1904.0, 920.0));
        assert_eq!(parse_cursor(r#"{"x":10.5,"y":20}"#), Some((10.5, 20.0)));
        assert_eq!(addr("7fcc"), "0x7fcc");
        assert_eq!(event_args("openwindow>>7f,2,kitty,a, b", 4), ["7f", "2", "kitty", "a, b"]);
    }
}
