//! The desktops overview (Super+Tab): a full-screen overlay with a card per desktop, each
//! showing its windows in miniature, and the current desktop's windows laid out large below.
//!
//! It is drawn by the running shell as one more layer surface. `tripppin-desktop shell --overview`
//! tells the shell to toggle it through a small unix socket (`$XDG_RUNTIME_DIR/tripppin-shell.sock`);
//! when no shell is running the same overlay runs as a program of its own.
//!
//! The state, drawing and Hyprland calls are plain code; only putting it on screen is Linux-only.

use super::hypr;
use super::wm::{self, Zone};
use crate::kit::{self, El};
use crate::spring::Spring;
use crate::theme::Caps;
use crate::theme::{Mode, Palette, label_bold, label_font, ui_bold};
use iced::futures::{SinkExt, StreamExt};
use iced::widget::{Space, button, column, container, image, mouse_area, pin, responsive, row, stack, svg, text};
use iced::{Alignment, Background, Border, Color, Length, Padding, Point, Size, Subscription, event, keyboard, mouse};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const DEFAULT_NAMES: [&str; 9] = ["WORK", "RESEARCH", "MUSIC", "MAIL", "CHAT", "NOTES", "PLAY", "READ", "SPARE"];
/// Two clicks on a label within this long rename the desktop.
const DOUBLE: Duration = Duration::from_millis(450);
/// Cursor distance before a press on a window tile becomes a drag-to-desktop.
const DRAG_THRESHOLD: f32 = 6.0;

// ---- data -------------------------------------------------------------------------------

/// One window, with where it sits on its monitor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Win {
    pub address: String,
    pub class: String,
    pub title: String,
    pub workspace: i64,
    /// Hyprland's stable id, which `grim -T` takes to capture the window.
    pub stable: String,
    pub thumb: Option<image::Handle>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Everything the overview needs from Hyprland, fetched in one go.
#[derive(Clone, Debug, Default)]
pub struct Data {
    pub wins: Vec<Win>,
    pub workspaces: Vec<i64>,
    pub current: i64,
    /// An unused compositor ID for the new desktop card.
    pub next_id: Option<i64>,
    /// The focused monitor's size in logical pixels.
    pub monitor: (f32, f32),
    /// Where that monitor starts in global coordinates.
    pub origin: (f32, f32),
    /// The address of the window with focus.
    pub focused: String,
    pub icons: HashMap<String, Option<PathBuf>>,
}

pub fn parse_wins(s: &str) -> Vec<Win> {
    let v: Value = serde_json::from_str(s).unwrap_or(Value::Null);
    let n = |c: &Value, k: &str, i: usize| c[k][i].as_f64().unwrap_or(0.0) as f32;
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["mapped"].as_bool().unwrap_or(true))
        .map(|c| {
            let title = c["title"].as_str().unwrap_or_default();
            let class = super::hypr::canon_class(c["class"].as_str().unwrap_or_default(), title);
            Win {
                address: c["address"].as_str().unwrap_or_default().into(),
                class,
                title: title.into(),
                workspace: c["workspace"]["id"].as_i64().unwrap_or(0),
                stable: c["stableId"].as_str().unwrap_or_default().into(),
                thumb: None,
                x: n(c, "at", 0),
                y: n(c, "at", 1),
                w: n(c, "size", 0),
                h: n(c, "size", 1),
            }
        })
        .filter(|w| !w.class.is_empty() && w.workspace > 0 && !w.class.to_lowercase().starts_with("tripppin-widgets"))
        .collect()
}

/// A frame belongs to one surface at one size. A move can resize siblings
/// without changing their stable IDs or sending another window event.
fn same_frame(a: &Win, b: &Win) -> bool {
    !a.stable.is_empty()
        && a.stable == b.stable
        && a.address == b.address
        && (a.workspace, a.w, a.h) == (b.workspace, b.w, b.h)
}

/// Keep captures in the open overview only. Reusing a handle for identical
/// bytes avoids decoding and uploading a static window on every refresh.
fn grab(w: &Win, old: Option<&image::Handle>) -> Option<image::Handle> {
    if w.stable.is_empty() {
        return None;
    }
    let out = std::process::Command::new("timeout")
        .args(["1", "grim", "-T", &w.stable, "-s", "0.75", "-t", "jpeg", "-q", "80", "-"])
        .output()
        .ok()?;
    if !out.status.success() || !out.stdout.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    if let Some(handle @ image::Handle::Bytes(_, bytes)) = old
        && bytes.as_ref() == out.stdout.as_slice()
    {
        return Some(handle.clone());
    }
    Some(image::Handle::from_bytes(out.stdout))
}

fn capture(wins: &mut [Win], current: i64, previous: &[Win], live: bool) {
    // Bound the number of concurrent compositor requests on a crowded desktop.
    for batch in wins.chunks_mut(4) {
        std::thread::scope(|scope| {
            for w in batch {
                let old = previous.iter().find(|v| same_frame(v, w));
                let frame = old.and_then(|v| v.thumb.as_ref());
                if frame.is_some() && !(live && w.workspace == current) && old.is_some_and(|v| v.title == w.title) {
                    w.thumb = frame.cloned();
                    continue;
                }
                scope.spawn(move || {
                    w.thumb = grab(w, frame).or_else(|| frame.cloned());
                });
            }
        });
    }
}

/// The focused monitor's logical size (pixels divided by its scale).
pub fn parse_monitor(s: &str) -> (f32, f32) {
    let v: Value = serde_json::from_str(s).unwrap_or(Value::Null);
    let all = v.as_array().cloned().unwrap_or_default();
    let m = all.iter().find(|m| m["focused"].as_bool().unwrap_or(false)).or_else(|| all.first());
    m.map_or((0.0, 0.0), |m| {
        let scale = m["scale"].as_f64().unwrap_or(1.0).max(0.1) as f32;
        (m["width"].as_f64().unwrap_or(0.0) as f32 / scale, m["height"].as_f64().unwrap_or(0.0) as f32 / scale)
    })
}

/// Where the focused monitor starts, in global logical pixels.
pub fn parse_origin(s: &str) -> (f32, f32) {
    let v: Value = serde_json::from_str(s).unwrap_or(Value::Null);
    let all = v.as_array().cloned().unwrap_or_default();
    let m = all.iter().find(|m| m["focused"].as_bool().unwrap_or(false)).or_else(|| all.first());
    m.map_or((0.0, 0.0), |m| (m["x"].as_f64().unwrap_or(0.0) as f32, m["y"].as_f64().unwrap_or(0.0) as f32))
}

/// Asks Hyprland; `None` when it isn't running.
pub fn fetch() -> Option<Data> {
    snapshot(&[], true)
}

fn snapshot(previous: &[Win], live: bool) -> Option<Data> {
    if crate::lock::is_locked() {
        return None;
    }
    let raw = hypr::request("j/clients").ok()?;
    let mut wins = parse_wins(&raw);
    let mut workspaces = hypr::client_desktops(&hypr::parse_clients(&raw));
    workspaces.extend(hypr::pinned_desktops());
    workspaces.sort_unstable();
    workspaces.dedup();
    let current = hypr::parse_active_workspace(&hypr::request("j/activeworkspace").ok()?);
    capture(&mut wins, current, previous, live);
    let mut occupied = workspaces.clone();
    occupied.push(current);
    let next_id = hypr::next_unused_id(&occupied, &hypr::request("j/workspaces").ok()?);
    let mons = hypr::request("j/monitors").ok()?;
    let (monitor, origin) = (parse_monitor(&mons), parse_origin(&mons));
    let focused = serde_json::from_str::<Value>(&hypr::request("j/activewindow").ok()?)
        .ok()
        .and_then(|v| v["address"].as_str().map(String::from))
        .unwrap_or_default();
    let mut icons = HashMap::new();
    for w in &wins {
        icons.entry(w.class.to_lowercase()).or_insert_with(|| {
            let name = super::dock::icon_name(&w.class, "").unwrap_or_else(|| w.class.to_lowercase());
            super::dock::find_icon(&name)
        });
    }
    Some(Data { wins, workspaces, current, next_id, monitor, origin, focused, icons })
}

/// Where each of `n` windows goes inside a `w` by `h` area: their real places on the monitor
/// when known, otherwise equal columns.
pub fn place(wins: &[&Win], monitor: (f32, f32), origin: (f32, f32), w: f32, h: f32) -> Vec<(f32, f32, f32, f32)> {
    let n = wins.len().max(1) as f32;
    let known = monitor.0 > 0.0 && monitor.1 > 0.0 && wins.iter().all(|c| c.w > 0.0 && c.h > 0.0);
    wins.iter()
        .enumerate()
        .map(|(i, c)| {
            if known {
                (
                    (c.x - origin.0) / monitor.0 * w,
                    (c.y - origin.1) / monitor.1 * h,
                    c.w / monitor.0 * w,
                    c.h / monitor.1 * h,
                )
            } else {
                (i as f32 * w / n, 0.0, w / n, h)
            }
        })
        .collect()
}

// ---- desktop names ----------------------------------------------------------------------

fn names_path() -> PathBuf {
    trip::paths::config_dir().join("desktops.json")
}

/// `desktops.json` is a list of names, the first for desktop 1.
pub fn parse_names(s: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(s).unwrap_or_default()
}

pub fn load_names() -> Vec<String> {
    std::fs::read_to_string(names_path()).map(|s| parse_names(&s)).unwrap_or_default()
}

pub(super) fn name_of(names: &[String], id: i64) -> String {
    let i = (id - 1).max(0) as usize;
    names
        .get(i)
        .filter(|n| !n.is_empty())
        .cloned()
        .or_else(|| DEFAULT_NAMES.get(i).map(|n| n.to_string()))
        .unwrap_or_else(|| format!("DESKTOP {id}"))
}

/// Custom names stay attached to the compositor ID as display numbers change.
fn display_name(names: &[String], id: i64, number: usize) -> String {
    names
        .get((id - 1).max(0) as usize)
        .filter(|n| !n.is_empty())
        .cloned()
        .unwrap_or_else(|| name_of(&[], number as i64))
}

pub(super) fn save_names(names: &[String]) {
    let path = names_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(s) = serde_json::to_string_pretty(names) {
        let _ = std::fs::write(path, s);
    }
}

// ---- the socket -------------------------------------------------------------------------

/// `$XDG_RUNTIME_DIR/<name>.sock`.
pub fn sock_path(name: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(format!("{name}.sock")))
}

/// Sends one line to whoever listens on `name`; false when nobody does.
pub fn signal(name: &str, line: &str) -> bool {
    let Some(path) = sock_path(name) else { return false };
    UnixStream::connect(path).and_then(|mut s| s.write_all(format!("{line}\n").as_bytes())).is_ok()
}

/// Whether something is listening on the socket `name` (connects and sends nothing).
pub fn is_listening(name: &str) -> bool {
    sock_path(name).is_some_and(|p| UnixStream::connect(p).is_ok())
}

/// Lines sent to the socket `name`, as a stream (a thread accepts, this forwards).
pub fn requests(name: &'static str) -> impl iced::futures::Stream<Item = String> {
    iced::stream::channel(4, async move |mut out: iced::futures::channel::mpsc::Sender<String>| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<String>();
        if let Some(path) = sock_path(name) {
            let _ = std::fs::remove_file(&path);
            if let Ok(l) = UnixListener::bind(&path) {
                std::thread::spawn(move || {
                    for conn in l.incoming().flatten() {
                        let mut line = String::new();
                        // A bare connect (`is_listening`) sends nothing: not a request.
                        if BufReader::new(conn).read_line(&mut line).is_ok_and(|n| n > 0)
                            && tx.unbounded_send(line.trim().into()).is_err()
                        {
                            break;
                        }
                    }
                });
            }
        }
        while let Some(line) = rx.next().await {
            if out.send(line).await.is_err() {
                break;
            }
        }
    })
}

// ---- state ------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub addr: String,
    pub label: String,
    pub from_ws: i64,
    pub origin: Point,
    pub cursor: Point,
    pub active: bool,
    pub hover_ws: Option<i64>,
    /// The big tile under the cursor and the drop zone it would use.
    pub hover_win: Option<(String, Zone)>,
}

impl Overview {
    /// The desktop a drop on the left or right screen edge goes to: the next or previous one,
    /// or a new one past the last.
    fn edge_ws(&self, d: &Drag) -> Option<i64> {
        let dir = if d.cursor.x <= 3.0 {
            -1
        } else if d.cursor.x >= self.data.monitor.0 - 4.0 {
            1
        } else {
            return None;
        };
        let ids = self.data.workspaces.iter().copied().filter(|&w| w > 0);
        let t = if dir > 0 { ids.filter(|&w| w > d.from_ws).min()? } else { ids.filter(|&w| w < d.from_ws).max()? };
        Some(t)
    }

    fn move_to(&mut self, addr: &str, target: i64) {
        if let Some(w) = self.data.wins.iter_mut().find(|w| w.address == addr) {
            w.workspace = target;
            w.thumb = None;
        }
        if !self.data.workspaces.contains(&target) {
            self.data.workspaces.push(target);
            self.data.workspaces.sort_unstable();
        }
        let addr = addr.to_string();
        std::thread::spawn(move || {
            hypr::dispatch(&format!("movetoworkspacesilent {target},address:{addr}"));
        });
    }
}

pub struct Overview {
    snap_radius: f32,
    pub mode: Mode,
    data: Data,
    names: Vec<String>,
    /// 0 to 1 as windows fly from their real places into the overview; back to 0 on the way out.
    enter: Spring,
    /// Leaving, for this desktop: its windows fly home and then the overview closes.
    closing: Option<i64>,
    /// The first data has come (until then nothing is drawn, so nothing can jump).
    ready: bool,
    fetching: bool,
    pending: bool,
    // Re-sample after applications commit buffers for a changed layout.
    settle: u8,
    /// The desktop being renamed, and what is typed so far.
    rename: Option<(i64, String)>,
    last_label_click: Option<(i64, Instant)>,
    cursor: Point,
    drag: Option<Drag>,
}

#[derive(Clone, Debug)]
pub enum Ev {
    Frame(Instant),
    Data(Option<Data>),
    Refresh,
    /// A card was clicked: go there.
    Go(i64),
    /// Left press started on a window tile (becomes click-to-focus or drag-to-desktop).
    PressWin {
        addr: String,
        label: String,
        from_ws: i64,
    },
    Move(Point),
    HoverWs(Option<i64>),
    HoverWin(Option<(String, Zone)>),
    Drop,
    /// A click on the empty backdrop.
    Dismiss,
    /// A card's label was clicked (twice renames).
    Label(i64),
    Key(keyboard::Event),
}

/// What the host should do after an event.
#[derive(PartialEq, Debug)]
pub enum Act {
    None,
    Close,
}

impl Overview {
    pub fn new(mode: Mode) -> Self {
        Overview {
            snap_radius: crate::settings::windows::Cfg::load().snap.center_radius(),
            mode,
            data: Data::default(),
            names: load_names(),
            enter: Spring::with(0.0, 0.42, 0.86),
            closing: None,
            ready: false,
            fetching: false,
            pending: false,
            settle: 0,
            rename: None,
            last_label_click: None,
            cursor: Point::ORIGIN,
            drag: None,
        }
    }

    /// Coalesce compositor event bursts while a capture is in flight.
    pub fn refresh(&mut self, live: bool) -> iced::Task<Ev> {
        if self.closing.is_some() {
            return iced::Task::none();
        }
        if self.fetching {
            self.pending = true;
            return iced::Task::none();
        }
        self.fetching = true;
        self.pending = false;
        let previous = self.data.wins.clone();
        crate::picker::work(move || snapshot(&previous, live)).map(Ev::Data)
    }

    pub fn follow_up(&mut self) -> iced::Task<Ev> {
        if self.pending && !self.fetching { self.refresh(false) } else { iced::Task::none() }
    }

    pub fn moving(&self) -> bool {
        self.enter.moving()
    }

    /// Starts leaving for desktop `ws` (the windows fly home first).
    fn leave(&mut self, ws: i64) {
        self.closing = Some(ws);
        self.drag = None;
        self.rename = None;
        self.enter.to(0.0);
    }

    /// Super+Tab again: leaves, or comes back if it was already leaving (mid-flight is fine).
    pub fn toggle(&mut self) {
        if self.closing.take().is_some() {
            self.enter.to(1.0);
        } else {
            self.leave(self.data.current);
        }
    }

    pub fn update(&mut self, ev: Ev) -> Act {
        match ev {
            Ev::Frame(now) => {
                self.enter.tick(now);
                if self.closing.is_some() && self.enter.value <= 0.004 {
                    return Act::Close;
                }
            }
            Ev::Refresh => {
                self.settle = self.settle.saturating_sub(1);
            }
            Ev::Data(d) => {
                self.fetching = false;
                if let Some(d) = d {
                    // While leaving, keep the picture still: the windows are on their way home.
                    if self.closing.is_none() || !self.ready {
                        if self.ready
                            && d.wins
                                .iter()
                                .any(|w| !w.stable.is_empty() && !self.data.wins.iter().any(|v| same_frame(v, w)))
                        {
                            self.settle = 2;
                        }
                        self.data = d;
                    }
                } else if !self.ready {
                    // No Hyprland: there is nothing to fly, so just close.
                    return Act::Close;
                }
                if !self.ready {
                    self.ready = true;
                    self.enter.to(1.0);
                }
            }
            Ev::Go(n) => {
                if self.drag.as_ref().is_some_and(|d| d.active) || self.closing.is_some() {
                    return Act::None;
                }
                std::thread::spawn(move || hypr::dispatch(&format!("workspace {n}")));
                self.leave(n);
            }
            Ev::Dismiss => {
                if self.closing.is_none() && !self.drag.as_ref().is_some_and(|d| d.active) {
                    self.leave(self.data.current);
                }
            }
            Ev::PressWin { addr, label, from_ws } => {
                self.drag = Some(Drag {
                    addr,
                    label,
                    from_ws,
                    origin: self.cursor,
                    cursor: self.cursor,
                    active: false,
                    hover_ws: None,
                    hover_win: None,
                });
            }
            Ev::Move(pos) => {
                self.cursor = pos;
                if let Some(d) = &mut self.drag {
                    d.cursor = pos;
                    if !d.active && (pos.x - d.origin.x).hypot(pos.y - d.origin.y) >= DRAG_THRESHOLD {
                        d.active = true;
                    }
                }
            }
            Ev::HoverWs(ws) => {
                if let Some(d) = &mut self.drag {
                    d.hover_ws = ws;
                }
            }
            Ev::HoverWin(h) => {
                if let Some(d) = &mut self.drag {
                    d.hover_win = h;
                }
            }
            Ev::Drop => {
                let Some(d) = self.drag.take() else { return Act::None };
                if !d.active {
                    let addr = d.addr;
                    std::thread::spawn(move || hypr::dispatch(&format!("focuswindow address:{addr}")));
                    self.leave(d.from_ws);
                    return Act::None;
                }
                self.settle = 3;
                if let Some(target) = self.edge_ws(&d) {
                    self.move_to(&d.addr, target);
                    return Act::None;
                }
                if let Some((t, zone)) = d.hover_win.clone().filter(|(t, _)| *t != d.addr) {
                    let ws = self.data.current;
                    let cmds = wm::drop_cmds(&d.addr, &t, zone, ws);
                    std::thread::spawn(move || wm::dispatch_all(&cmds));
                    return Act::None;
                }
                if let Some(target) = d.hover_ws.filter(|&w| w != d.from_ws) {
                    self.move_to(&d.addr, target);
                }
            }
            Ev::Label(id) => {
                let now = Instant::now();
                match self.last_label_click {
                    Some((last, at)) if last == id && now.duration_since(at) < DOUBLE => {
                        let number = hypr::desktop_number(&card_ids(&self.data), id).unwrap_or(1);
                        self.rename = Some((id, display_name(&self.names, id, number)));
                        self.last_label_click = None;
                    }
                    _ => self.last_label_click = Some((id, now)),
                }
            }
            Ev::Key(keyboard::Event::KeyPressed { key, text, .. }) => {
                use keyboard::key::Named;
                match (&mut self.rename, key.as_ref()) {
                    (None, keyboard::Key::Named(Named::Escape)) => self.leave(self.data.current),
                    (Some(_), keyboard::Key::Named(Named::Escape)) => self.rename = None,
                    (Some((id, buf)), keyboard::Key::Named(Named::Enter)) => {
                        let (id, name) = (*id, buf.trim().caps());
                        let i = (id - 1).max(0) as usize;
                        if self.names.len() <= i {
                            let want = i + 1;
                            self.names.resize(want, String::new());
                        }
                        self.names[i] = name;
                        save_names(&self.names);
                        self.rename = None;
                    }
                    (Some((_, buf)), keyboard::Key::Named(Named::Backspace)) => {
                        buf.pop();
                    }
                    (Some((_, buf)), _) => {
                        if let Some(t) = text {
                            buf.extend(t.chars().filter(|c| !c.is_control()).take(14usize.saturating_sub(buf.len())));
                        }
                    }
                    _ => {}
                }
            }
            Ev::Key(_) => {}
        }
        Act::None
    }
}

/// What the overview listens for while it is open.
pub fn subscription(o: &Overview, frames: bool) -> Subscription<Ev> {
    let mut subs = vec![event::listen_with(|e, _, _| match e {
        iced::Event::Keyboard(k) => Some(Ev::Key(k)),
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Ev::Move(position)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Ev::Drop),
        _ => None,
    })];
    if o.ready && o.closing.is_none() && o.data.wins.iter().any(|w| !w.stable.is_empty()) {
        let interval = if o.settle > 0 { 80 } else { 750 };
        subs.push(iced::time::every(Duration::from_millis(interval)).map(|_| Ev::Refresh));
    }
    if frames && o.moving() {
        subs.push(iced::window::frames().map(Ev::Frame));
    }
    Subscription::batch(subs)
}

// ---- drawing ----------------------------------------------------------------------------

fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a.clamp(0.0, 1.0), ..c }
}

fn fill(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(c)), ..Default::default() }
}

fn outline(c: Color) -> Border {
    Border { color: c, width: 1.0, radius: 0.0.into() }
}

fn icon<'a, M: 'a>(path: Option<&PathBuf>, size: f32, a: f32) -> El<'a, M> {
    match path {
        Some(p) if p.extension().is_some_and(|e| e == "svg") => {
            svg(svg::Handle::from_path(p)).width(size).height(size).opacity(a).into()
        }
        Some(p) => image(image::Handle::from_path(p)).width(size).height(size).opacity(a).into(),
        None => Space::new().width(size).height(size).into(),
    }
}

/// Preserve proportions even if the app has not committed its resized buffer yet.
fn live<'a, M: 'a>(frame: &image::Handle, a: f32) -> El<'a, M> {
    image(frame.clone())
        .width(Length::Fill)
        .height(Length::Fill)
        .content_fit(iced::ContentFit::Contain)
        .opacity(a)
        .into()
}

/// A rectangle in surface pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    fn lerp(a: R, b: R, t: f32) -> R {
        let l = |a: f32, b: f32| a + (b - a) * t;
        R { x: l(a.x, b.x), y: l(a.y, b.y), w: l(a.w, b.w).max(1.0), h: l(a.h, b.h).max(1.0) }
    }
}

/// Where the overview puts things on a `screen`: a card per desktop along the top, each the
/// monitor's shape, centred as a row; and the current desktop large below, the same shape.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub cards: Vec<R>,
    pub big: R,
}

/// The 8-pt grid: outer margin, the gap between cards, the label above a card.
const SIDE: f32 = 40.0;
const TOP: f32 = 32.0;
const HEAD: f32 = 48.0;
const GAP: f32 = 24.0;
const LABEL: f32 = 24.0;

pub fn layout(screen: Size, n: usize, mon: (f32, f32)) -> Layout {
    let aspect = if mon.0 > 0.0 && mon.1 > 0.0 { mon.0 / mon.1 } else { 1.6 };
    let n = n.max(1);
    let avail = (screen.width - 2.0 * SIDE).max(64.0);
    let mut ch = (screen.height * 0.16).clamp(80.0, 184.0);
    let mut cw = ch * aspect;
    let gaps = (n - 1) as f32 * GAP;
    if n as f32 * cw + gaps > avail {
        cw = ((avail - gaps) / n as f32).max(24.0);
        ch = cw / aspect;
    }
    let row = n as f32 * cw + gaps;
    let x0 = ((screen.width - row) / 2.0).max(0.0);
    let cy = TOP + HEAD + 16.0 + LABEL;
    let cards = (0..n).map(|i| R { x: x0 + i as f32 * (cw + GAP), y: cy, w: cw, h: ch }).collect();
    let by = cy + ch + 32.0;
    let (aw, ah) = (avail, (screen.height - by - SIDE).max(32.0));
    let bw = aw.min(ah * aspect);
    let bh = bw / aspect;
    Layout { cards, big: R { x: (screen.width - bw) / 2.0, y: by + (ah - bh) / 2.0, w: bw, h: bh } }
}

/// Windows at their real places on the monitor, scaled into `r`.
fn spots(wins: &[&Win], d: &Data, r: R) -> Vec<R> {
    place(wins, d.monitor, d.origin, r.w, r.h)
        .into_iter()
        .map(|(x, y, w, h)| R { x: r.x + x, y: r.y + y, w: w.max(2.0), h: h.max(2.0) })
        .collect()
}

/// Where a window really is, on the overview's surface.
fn real(c: &Win, d: &Data) -> R {
    R { x: c.x - d.origin.0, y: c.y - d.origin.1, w: c.w.max(1.0), h: c.h.max(1.0) }
}

/// The desktops shown as cards: every one that exists and the current one, then a new one.
fn card_ids(d: &Data) -> Vec<i64> {
    let mut ids = hypr::visible_desktops(d.workspaces.clone(), d.current);
    let last = ids.last().copied().unwrap_or(0);
    if let Some(next) = d.next_id.filter(|&n| n > last).or_else(|| last.checked_add(1)) {
        ids.push(next);
    }
    ids
}

fn at<'a>(e: impl Into<El<'a, Ev>>, r: R) -> El<'a, Ev> {
    pin(e).x(r.x).y(r.y).width(Length::Fill).height(Length::Fill).into()
}

/// A desktop's windows, the focused one last so it draws on top.
fn wins_on(d: &Data, ws: i64) -> Vec<&Win> {
    let mut v: Vec<&Win> = d.wins.iter().filter(|w| w.workspace == ws).collect();
    v.sort_by_key(|w| w.address == d.focused);
    v
}

pub fn view(o: &Overview) -> El<'_, Ev> {
    responsive(move |size| scene(o, size)).into()
}

fn scene(o: &Overview, size: Size) -> El<'_, Ev> {
    let p = o.mode.palette();
    let d = &o.data;
    let e = o.enter.value;
    // The backdrop comes in quickly and leaves late, so real windows never show through it.
    let a = (e * 1.6).clamp(0.0, 1.0);
    let ids = card_ids(d);
    let lay = layout(size, ids.len(), d.monitor);
    let fly = o.closing.unwrap_or(d.current);

    let back = mouse_area(
        container(Space::new()).width(Length::Fill).height(Length::Fill).style(move |_| fill(fade(p.inset, a))),
    )
    .on_press(Ev::Dismiss);
    let mut layers = stack![back];

    let active_drag = o.drag.as_ref().filter(|d| d.active);
    let hint = match active_drag {
        Some(d) => match d.hover_ws.filter(|&w| w != d.from_ws) {
            Some(ws) => {
                let number = hypr::desktop_number(&ids, ws).unwrap_or(1);
                format!("DROP TO MOVE {} → DESKTOP {number:02}", d.label)
            }
            None => format!("DRAGGING {} · DROP ON A DESKTOP CARD", d.label),
        },
        None => "SUPER TAB · DRAG A WINDOW TO A DESKTOP · DOUBLE-CLICK A NAME TO RENAME · ESC".into(),
    };
    let hint_c = if active_drag.is_some() { p.signal } else { p.dim };
    let head = column![
        row![
            text("Desktops").font(ui_bold()).size(32).color(fade(p.text, a)),
            Space::new().width(Length::Fill),
            text(crate::theme::shown(hint)).font(label_font()).size(11).color(fade(hint_c, a)),
        ]
        .align_y(Alignment::End),
        kit::rule(fade(p.line, a)),
    ]
    .spacing(8)
    .width((size.width - 2.0 * SIDE).max(1.0));
    // The heading drops in from just above.
    layers = layers.push(at(head, R { x: SIDE, y: TOP - 16.0 * (1.0 - e), w: 0.0, h: 0.0 }));

    // The current desktop, large: a frame the monitor's shape.
    let frame = container(Space::new()).width(lay.big.w).height(lay.big.h).style(move |_| container::Style {
        border: outline(fade(p.line, a)),
        background: Some(Background::Color(fade(p.ground, a))),
        ..Default::default()
    });
    layers = layers.push(at(frame, lay.big));
    if !d.wins.iter().any(|w| w.workspace == d.current) {
        let empty = container(
            text(crate::theme::shown("EMPTY DESKTOP — OPEN SOMETHING, OR PICK ANOTHER"))
                .font(label_font())
                .size(11)
                .color(fade(p.dim, a)),
        )
        .center_x(lay.big.w)
        .center_y(lay.big.h);
        layers = layers.push(at(empty, lay.big));
    }

    let n = ids.len();
    for (i, (&id, &r)) in ids.iter().zip(&lay.cards).enumerate() {
        // Each card starts a little after the one before it, and rises into place.
        let t = (e * (1.0 + 0.08 * n as f32) - 0.08 * i as f32).clamp(0.0, 1.0);
        let new = i + 1 == n;
        let r = R { y: r.y + 16.0 * (1.0 - t), ..r };
        layers = layers.push(at(card_label(o, p, id, new, t, r.w), R { y: r.y - LABEL, ..r }));
        layers = layers.push(at(card(o, p, id, new, t, r), r));
        // The desktops' windows sit in their cards (the one flying home is drawn below).
        if id != fly || id == d.current {
            let wins = wins_on(d, id);
            for (c, s) in wins.iter().zip(spots(&wins, d, r)) {
                layers = layers.push(at(mini(o, p, c, s, t), s));
            }
        }
    }

    // The windows of the desktop in view, large and draggable.
    let here = wins_on(d, d.current);
    for (c, s) in here.iter().zip(spots(&here, d, lay.big)) {
        if c.workspace == fly {
            // Flies between its real place and here.
            let r = R::lerp(real(c, d), s, e);
            layers = layers.push(at(tile(o, p, c, r, e), r));
        } else {
            layers = layers.push(at(tile(o, p, c, s, a), s));
        }
    }
    if fly != d.current {
        // Going to another desktop: its windows leave their card for their real places.
        let idx = ids.iter().position(|&w| w == fly).unwrap_or(0);
        let card_r = lay.cards.get(idx).copied().unwrap_or(lay.big);
        let there = wins_on(d, fly);
        for (c, s) in there.iter().zip(spots(&there, d, card_r)) {
            let r = R::lerp(real(c, d), s, e);
            layers = layers.push(at(mini(o, p, c, r, 1.0), r));
        }
    }

    if let Some(d) = active_drag {
        if o.edge_ws(d).is_some() {
            let left = d.cursor.x <= 3.0;
            let bar = container(Space::new()).width(6.0).height(Length::Fill).style(move |_| fill(p.signal));
            layers = layers.push(container(bar).width(Length::Fill).align_x(if left {
                Alignment::Start
            } else {
                Alignment::End
            }));
        }
        let pill_txt = match d.hover_ws.filter(|&w| w != d.from_ws) {
            Some(ws) => {
                let number = hypr::desktop_number(&ids, ws).unwrap_or(1);
                format!("MOVE {} → {number:02}", d.label)
            }
            None => format!("MOVE {}", d.label),
        };
        let badge = container(text(crate::theme::shown(pill_txt)).font(label_bold()).size(11).color(p.on_signal))
            .padding(Padding::from([8.0, 12.0]))
            .style(move |_| container::Style {
                background: Some(Background::Color(p.signal)),
                border: outline(p.text),
                ..Default::default()
            });
        let r = R { x: (d.cursor.x + 16.0).max(0.0), y: (d.cursor.y + 16.0).max(0.0), w: 0.0, h: 0.0 };
        layers = layers.push(at(badge, r));
    }
    layers.width(Length::Fill).height(Length::Fill).into()
}

fn card_label<'a>(o: &'a Overview, p: &'static Palette, id: i64, new: bool, t: f32, w: f32) -> El<'a, Ev> {
    let d = &o.data;
    let here = id == d.current;
    let count = d.wins.iter().filter(|w| w.workspace == id).count();
    let number = hypr::desktop_number(&card_ids(d), id).unwrap_or(1);
    let name = match &o.rename {
        Some((r, buf)) if *r == id => format!("{buf}_"),
        _ if new => "NEW".into(),
        _ => display_name(&o.names, id, number),
    };
    let renaming = matches!(&o.rename, Some((r, _)) if *r == id);
    let label_c = if renaming || here { p.signal } else { p.text };
    let dropping = o.drag.as_ref().is_some_and(|dr| dr.active && dr.from_ws != id && dr.hover_ws == Some(id));
    let count = if dropping {
        format!("DROP → {number:02}")
    } else if count == 0 {
        "+ NEW".to_string()
    } else {
        format!("{count} WIN")
    };
    let count_c = if dropping { p.signal } else { p.dim };
    mouse_area(
        row![
            text(crate::theme::shown(format!("{number:02} / {name}")))
                .font(label_font())
                .size(11)
                .color(fade(label_c, t)),
            Space::new().width(Length::Fill),
            text(crate::theme::shown(count)).font(label_font()).size(11).color(fade(count_c, t)),
        ]
        .width(w)
        .height(16),
    )
    .on_press(Ev::Label(id))
    .into()
}

fn card<'a>(o: &'a Overview, p: &'static Palette, id: i64, new: bool, t: f32, r: R) -> El<'a, Ev> {
    let here = id == o.data.current;
    let dropping = o.drag.as_ref().is_some_and(|dr| dr.active && dr.from_ws != id && dr.hover_ws == Some(id));
    let border_w = if dropping { 2.0 } else { 1.0 };
    let border_c = fade(if here || dropping { p.signal } else { p.line }, t);
    let bg = if dropping {
        p.raised
    } else if new {
        p.ground
    } else {
        p.panel
    };
    let plus: El<'_, Ev> =
        if new { text("+").font(label_font()).size(32).color(fade(p.dim, t)).into() } else { Space::new().into() };
    let body = container(plus).center_x(r.w).center_y(r.h).style(move |_| container::Style {
        background: Some(Background::Color(fade(bg, t))),
        border: Border { color: border_c, width: border_w, radius: 0.0.into() },
        ..Default::default()
    });
    let go = button(body).padding(0).on_press(Ev::Go(id)).style(|_, _| button::Style::default());
    mouse_area(go).on_enter(Ev::HoverWs(Some(id))).on_exit(Ev::HoverWs(None)).into()
}

/// The same frame also appears in its desktop miniature.
fn mini<'a>(o: &'a Overview, p: &'static Palette, c: &'a Win, r: R, t: f32) -> El<'a, Ev> {
    let ic = o.data.icons.get(&c.class.to_lowercase()).and_then(|i| i.as_ref());
    let body: El<'_, Ev> = match &c.thumb {
        Some(path) => live(path, t),
        None => container(icon(ic, (r.h * 0.4).clamp(8.0, 24.0), t)).center(Length::Fill).into(),
    };
    container(body)
        .width(r.w)
        .height(r.h)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(Background::Color(fade(p.raised, t))),
            border: outline(fade(p.line_strong, t)),
            ..Default::default()
        })
        .into()
}

/// Show the whole application surface without a second title bar.
fn tile<'a>(o: &'a Overview, p: &'static Palette, c: &'a Win, r: R, a: f32) -> El<'a, Ev> {
    let d = &o.data;
    let ic = d.icons.get(&c.class.to_lowercase()).and_then(|i| i.as_ref());
    let lifted = o.drag.as_ref().is_some_and(|dr| dr.active && dr.addr == c.address);
    let tile_a = if lifted { 0.4 } else { 1.0 };
    let short = c.class.caps();
    let sa = (a * tile_a).clamp(0.0, 1.0);
    let body: El<'_, Ev> = match &c.thumb {
        Some(path) => live(path, tile_a),
        None => container(
            column![
                icon(ic, 28., tile_a),
                text(wm::short_name(&c.class)).font(label_font()).size(13).color(fade(p.muted, tile_a)),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .center(Length::Fill)
        .into(),
    };
    let zone = o.drag.as_ref().filter(|dr| dr.active && dr.addr != c.address).and_then(|dr| dr.hover_win.as_ref());
    let zone = zone.filter(|(a, _)| *a == c.address).map(|(_, z)| *z);
    let (tw, th) = (r.w, r.h);
    let snap_radius = o.snap_radius;
    let mut layers = stack![body];
    if let Some(z) = zone {
        let (zx, zy, zw, zh) = match z {
            Zone::Swap => (0.0, 0.0, tw, th),
            Zone::Left => (0.0, 0.0, tw / 2.0, th),
            Zone::Right => (tw / 2.0, 0.0, tw / 2.0, th),
            Zone::Up => (0.0, 0.0, tw, th / 2.0),
            Zone::Down => (0.0, th / 2.0, tw, th / 2.0),
        };
        let sig = p.signal;
        let half = container(
            container(text(z.word()).font(label_bold()).size(10.5).color(p.on_signal))
                .padding(Padding::from([4.0, 8.0]))
                .style(move |_| fill(sig)),
        )
        .width(zw)
        .height(zh)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(Color { a: 0.35, ..sig })),
            border: outline(sig),
            ..Default::default()
        });
        layers = layers.push(pin(half).x(zx).y(zy));
    }
    let aim = o.drag.as_ref().is_some_and(|dr| dr.active && dr.addr != c.address);
    let addr = c.address.clone();
    let mut win = mouse_area(container(layers).width(tw).height(th).clip(true).style(move |_| container::Style {
        background: Some(Background::Color(fade(p.panel, tile_a))),
        border: outline(fade(p.line, sa)),
        ..Default::default()
    }))
    .interaction(if lifted { mouse::Interaction::Grabbing } else { mouse::Interaction::Grab })
    .on_press(Ev::PressWin { addr: c.address.clone(), label: short, from_ws: c.workspace });
    if aim {
        win = win
            .on_move(move |pt| {
                Ev::HoverWin(Some((addr.clone(), Zone::at(pt.x / tw.max(1.0), pt.y / th.max(1.0), snap_radius))))
            })
            .on_exit(Ev::HoverWin(None));
    }
    win.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_windows_with_their_places() {
        let s = r#"[
            {"address":"0xa","mapped":true,"class":"firefox","title":"x","workspace":{"id":2},"at":[8,48],"size":[940,732]},
            {"address":"0xb","mapped":true,"class":"","title":"y","workspace":{"id":2},"at":[0,0],"size":[1,1]},
            {"address":"0xc","mapped":true,"class":"code","title":"z","workspace":{"id":-99},"at":[0,0],"size":[1,1]},
            {"address":"0xd","mapped":true,"class":"","title":"Settings","workspace":{"id":1},"at":[8,48],"size":[940,732]},
            {"address":"0xe","mapped":true,"class":"","title":"Ask","workspace":{"id":1},"at":[956,48],"size":[940,732]}
        ]"#;
        let w = parse_wins(s);
        assert_eq!(w.len(), 3);
        assert_eq!((w[0].address.as_str(), w[0].workspace, w[0].w), ("0xa", 2, 940.0));
        assert_eq!((w[1].address.as_str(), w[1].class.as_str()), ("0xd", "tripppin-settings"));
        assert_eq!((w[2].address.as_str(), w[2].class.as_str()), ("0xe", "tripppin-ask"));
        assert_eq!(parse_monitor(r#"[{"width":2880,"height":1800,"scale":2.0,"focused":true}]"#), (1440.0, 900.0));
    }

    #[test]
    fn moving_a_sibling_invalidates_resized_frames_and_requests_follow_up_frames() {
        for count in [3, 4] {
            let mut o = Overview::new(Mode::Light);
            let mut wins: Vec<_> = (0..count)
                .map(|i| Win {
                    address: format!("0x{i}"),
                    stable: format!("{i}"),
                    workspace: 1,
                    w: 720.0,
                    h: 450.0,
                    ..Default::default()
                })
                .collect();
            o.update(Ev::Data(Some(Data { wins: wins.clone(), current: 1, ..Default::default() })));
            wins[0].workspace = 2;
            wins[1].h *= 2.0;
            assert!(!same_frame(&wins[0], &o.data.wins[0]));
            assert!(!same_frame(&wins[1], &o.data.wins[1]));
            assert!(same_frame(&wins[2], &o.data.wins[2]));
            o.update(Ev::Data(Some(Data { wins, current: 1, ..Default::default() })));
            assert_eq!(o.settle, 2);
            o.update(Ev::Refresh);
            assert_eq!(o.settle, 1);
        }
    }

    #[test]
    fn windows_scale_into_a_card_or_fall_back_to_columns() {
        let a = Win { w: 720.0, h: 900.0, ..Default::default() };
        let b = Win { x: 720.0, w: 720.0, h: 900.0, ..Default::default() };
        let spots = place(&[&a, &b], (1440.0, 900.0), (0.0, 0.0), 200.0, 100.0);
        assert_eq!(spots, vec![(0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 100.0, 100.0)]);
        let blank = Win::default();
        assert_eq!(place(&[&blank, &blank], (0.0, 0.0), (0.0, 0.0), 200.0, 100.0)[1], (100.0, 0.0, 100.0, 100.0));
    }

    #[test]
    fn displayed_names_follow_numbers_and_keep_custom_names_on_ids() {
        assert_eq!(display_name(&[], 9, 2), "RESEARCH");
        assert_eq!(display_name(&["".into(), "".into(), "CUSTOM".into()], 3, 2), "CUSTOM");
    }

    #[test]
    fn names_come_from_the_file_then_the_defaults() {
        let names = parse_names(r#"["HOME",""]"#);
        assert_eq!(name_of(&names, 1), "HOME");
        assert_eq!(name_of(&names, 2), "RESEARCH");
        assert_eq!(name_of(&names, 12), "DESKTOP 12");
        assert!(parse_names("nope").is_empty());
    }

    #[test]
    fn a_second_click_on_a_label_renames_and_enter_saves_nothing_when_escaped() {
        let mut o = Overview::new(Mode::Dark);
        o.update(Ev::Label(1));
        assert!(o.rename.is_none());
        o.update(Ev::Label(1));
        assert_eq!(o.rename.as_ref().map(|r| r.1.as_str()), Some("WORK"));
        let esc = keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            modified_key: keyboard::Key::Named(keyboard::key::Named::Escape),
            physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::default(),
            text: None,
            repeat: false,
        };
        assert_eq!(o.update(Ev::Key(esc.clone())), Act::None);
        assert!(o.rename.is_none());
        // The second one leaves: the windows fly home, then it closes.
        assert_eq!(o.update(Ev::Key(esc)), Act::None);
        assert_eq!(o.closing, Some(0));
        assert_eq!(settle(&mut o), Act::Close);
    }

    fn settle(o: &mut Overview) -> Act {
        let start = Instant::now();
        for i in 1..=200 {
            if o.update(Ev::Frame(start + Duration::from_millis(i * 8))) == Act::Close {
                return Act::Close;
            }
        }
        Act::None
    }

    #[test]
    fn opens_when_data_comes_and_toggling_mid_flight_turns_it_around() {
        let mut o = Overview::new(Mode::Dark);
        assert_eq!(o.enter.target(), 0.0);
        o.update(Ev::Data(Some(Data { current: 1, workspaces: vec![1], ..Default::default() })));
        assert_eq!(o.enter.target(), 1.0);
        let start = Instant::now();
        for i in 1..=6 {
            o.update(Ev::Frame(start + Duration::from_millis(i * 8)));
        }
        o.toggle();
        assert_eq!((o.closing, o.enter.target()), (Some(1), 0.0));
        o.toggle();
        assert_eq!((o.closing, o.enter.target()), (None, 1.0));
        assert_eq!(settle(&mut o), Act::None);
    }

    #[test]
    fn cards_take_the_monitors_shape_and_the_big_view_too() {
        let l = layout(Size::new(1440.0, 900.0), 4, (1440.0, 900.0));
        assert_eq!(l.cards.len(), 4);
        for c in &l.cards {
            assert!((c.w / c.h - 1.6).abs() < 0.01);
        }
        assert!((l.big.w / l.big.h - 1.6).abs() < 0.01);
        // Centred, on the grid's gaps, and the big view sits below the cards.
        assert!((l.cards[0].x - (1440.0 - l.cards[3].x - l.cards[3].w)).abs() < 0.5);
        assert!((l.cards[1].x - l.cards[0].x - l.cards[0].w - GAP).abs() < 0.01);
        assert!(l.big.y > l.cards[0].y + l.cards[0].h);
        // Many desktops shrink the cards to fit.
        let l = layout(Size::new(1440.0, 900.0), 12, (1440.0, 900.0));
        assert!(l.cards[11].x + l.cards[11].w <= 1440.0 - SIDE + 0.5);
    }

    #[test]
    fn dragging_a_tile_moves_it_without_closing_and_short_click_focuses() {
        let mut o = Overview::new(Mode::Dark);
        o.update(Ev::Data(Some(Data {
            wins: vec![Win {
                address: "0x1".into(),
                class: "kitty".into(),
                title: "term".into(),
                workspace: 1,
                w: 700.0,
                h: 900.0,
                ..Default::default()
            }],
            workspaces: vec![1],
            current: 1,
            monitor: (1440.0, 900.0),
            focused: "0x1".into(),
            icons: HashMap::new(),
            ..Default::default()
        })));

        // Drag onto desktop 2: moves the tile cleanly and keeps overview open.
        o.update(Ev::Move(Point::new(100.0, 400.0)));
        o.update(Ev::PressWin { addr: "0x1".into(), label: "KITTY".into(), from_ws: 1 });
        o.update(Ev::Move(Point::new(350.0, 140.0)));
        assert!(o.drag.as_ref().is_some_and(|d| d.active));
        o.update(Ev::HoverWs(Some(2)));
        assert_eq!(o.update(Ev::Drop), Act::None);
        assert_eq!(o.data.wins[0].workspace, 2);
        assert_eq!(o.data.workspaces, vec![1, 2]);

        // A small press and release focuses the window and leaves the overview.
        o.update(Ev::Move(Point::new(200.0, 400.0)));
        o.update(Ev::PressWin { addr: "0x1".into(), label: "KITTY".into(), from_ws: 2 });
        o.update(Ev::Move(Point::new(202.0, 401.0)));
        assert_eq!(o.update(Ev::Drop), Act::None);
        assert_eq!(o.closing, Some(2));
    }
}
