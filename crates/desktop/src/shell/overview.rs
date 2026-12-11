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
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Point, Size, Subscription, event, keyboard, mouse,
};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const DEFAULT_NAMES: [&str; 9] = ["WORK", "RESEARCH", "MUSIC", "MAIL", "CHAT", "NOTES", "PLAY", "READ", "SPARE"];
const CARD_H: f32 = 200.0;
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
    pub thumb: Option<PathBuf>,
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
    /// The focused monitor's size in logical pixels.
    pub monitor: (f32, f32),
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
        .filter(|w| !w.class.is_empty() && w.workspace > 0)
        .collect()
}

/// A window's last capture and when it was taken, by stable id.
static THUMBS: std::sync::Mutex<Vec<(String, Instant, PathBuf)>> = std::sync::Mutex::new(Vec::new());
static SHOTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Gives every window a live picture of itself, taken with `grim -T` (the compositor's own toplevel
/// capture, so it works for our windows, for ones on other desktops and under the overlay).
/// A picture is reused for 2 s; a fresh one gets a new file name so the image cache never serves a stale one.
fn capture(wins: &mut [Win]) {
    let dir =
        std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from).join("tripppin-thumbs");
    let _ = std::fs::create_dir_all(&dir);
    let now = Instant::now();
    let old = THUMBS.lock().map(|t| t.clone()).unwrap_or_default();
    let mut at = vec![now; wins.len()];
    std::thread::scope(|s| {
        for (w, at) in wins.iter_mut().zip(at.iter_mut()).filter(|(w, _)| !w.stable.is_empty()) {
            if let Some((_, t, p)) =
                old.iter().find(|(id, t, _)| *id == w.stable && now.duration_since(*t) < Duration::from_secs(2))
            {
                (w.thumb, *at) = (Some(p.clone()), *t);
                continue;
            }
            let n = SHOTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = dir.join(format!("{}-{n}.jpg", w.stable));
            s.spawn(move || {
                let ok = std::process::Command::new("grim")
                    .args(["-T", &w.stable, "-s", "0.75", "-t", "jpeg", "-q", "80"])
                    .arg(&path)
                    .status()
                    .is_ok_and(|s| s.success());
                w.thumb = ok.then_some(path);
            });
        }
    });
    let keep: Vec<_> = wins.iter().zip(at).filter_map(|(w, t)| Some((w.stable.clone(), t, w.thumb.clone()?))).collect();
    for (_, _, p) in old.iter().filter(|(_, _, p)| !keep.iter().any(|k| k.2 == *p)) {
        let _ = std::fs::remove_file(p);
    }
    if let Ok(mut t) = THUMBS.lock() {
        *t = keep;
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

/// Asks Hyprland; `None` when it isn't running.
pub fn fetch() -> Option<Data> {
    let mut wins = parse_wins(&hypr::request("j/clients").ok()?);
    capture(&mut wins);
    let workspaces = hypr::parse_workspaces(&hypr::request("j/workspaces").ok()?);
    let current = hypr::parse_active_workspace(&hypr::request("j/activeworkspace").ok()?);
    let monitor = parse_monitor(&hypr::request("j/monitors").ok()?);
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
    Some(Data { wins, workspaces, current, monitor, focused, icons })
}

/// Where each of `n` windows goes inside a `w` by `h` area: their real places on the monitor
/// when known, otherwise equal columns.
pub fn place(wins: &[&Win], monitor: (f32, f32), w: f32, h: f32) -> Vec<(f32, f32, f32, f32)> {
    let n = wins.len().max(1) as f32;
    let known = monitor.0 > 0.0 && monitor.1 > 0.0 && wins.iter().all(|c| c.w > 0.0 && c.h > 0.0);
    wins.iter()
        .enumerate()
        .map(|(i, c)| {
            if known {
                (c.x / monitor.0 * w, c.y / monitor.1 * h, c.w / monitor.0 * w, c.h / monitor.1 * h)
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
        let t = if dir > 0 {
            ids.clone().filter(|&w| w > d.from_ws).min().unwrap_or(d.from_ws.max(ids.max().unwrap_or(0)) + 1)
        } else {
            ids.filter(|&w| w < d.from_ws).max().or((d.from_ws > 1).then_some(d.from_ws - 1))?
        };
        Some(t)
    }

    fn move_to(&mut self, addr: &str, target: i64) {
        if let Some(w) = self.data.wins.iter_mut().find(|w| w.address == addr) {
            w.workspace = target;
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
    pub mode: Mode,
    data: Data,
    names: Vec<String>,
    /// 0 to 1 as the cards come in.
    enter: Spring,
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
        let mut enter = Spring::new(0.0);
        enter.to(1.0);
        Overview {
            mode,
            data: Data::default(),
            names: load_names(),
            enter,
            rename: None,
            last_label_click: None,
            cursor: Point::ORIGIN,
            drag: None,
        }
    }

    pub fn moving(&self) -> bool {
        self.enter.moving()
    }

    pub fn update(&mut self, ev: Ev) -> Act {
        match ev {
            Ev::Frame(now) => self.enter.tick(now),
            Ev::Data(Some(d)) => self.data = d,
            Ev::Data(None) => {}
            Ev::Go(n) => {
                if self.drag.as_ref().is_some_and(|d| d.active) {
                    return Act::None;
                }
                std::thread::spawn(move || hypr::dispatch(&format!("workspace {n}")));
                return Act::Close;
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
                    return Act::Close;
                }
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
                        self.rename = Some((id, name_of(&self.names, id)));
                        self.last_label_click = None;
                    }
                    _ => self.last_label_click = Some((id, now)),
                }
            }
            Ev::Key(keyboard::Event::KeyPressed { key, text, .. }) => {
                use keyboard::key::Named;
                match (&mut self.rename, key.as_ref()) {
                    (None, keyboard::Key::Named(Named::Escape)) => return Act::Close,
                    (Some(_), keyboard::Key::Named(Named::Escape)) => self.rename = None,
                    (Some((id, buf)), keyboard::Key::Named(Named::Enter)) => {
                        let (id, name) = (*id, buf.trim().caps());
                        let i = (id - 1).max(0) as usize;
                        if self.names.len() <= i {
                            let want = i + 1;
                            let have = self.names.len();
                            self.names.extend((have..want).map(|j| name_of(&[], j as i64 + 1)));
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

/// A window's picture, scaled to fit its tile with its own proportions (letterboxed).
fn live<'a, M: 'a>(path: &PathBuf, a: f32) -> El<'a, M> {
    image(image::Handle::from_path(path))
        .width(Length::Fill)
        .height(Length::Fill)
        .content_fit(iced::ContentFit::Contain)
        .opacity(a)
        .into()
}

pub fn view(o: &Overview) -> El<'_, Ev> {
    let p = o.mode.palette();
    let d = &o.data;

    // The cards: every desktop that exists, the current one if it is empty, then a new one.
    let mut ids = d.workspaces.clone();
    if !ids.contains(&d.current) {
        ids.push(d.current);
    }
    ids.sort_unstable();
    ids.dedup();
    let new_id = ids.last().copied().unwrap_or(0) + 1;
    let n = ids.len() + 1;
    let cards = ids.iter().map(|&id| (id, false)).chain(std::iter::once((new_id, true)));
    let mut strip = row![].spacing(24);
    for (i, (id, new)) in cards.enumerate() {
        // Each card starts a little after the one before it.
        let t = (o.enter.value * (1.0 + 0.12 * n as f32) - 0.12 * i as f32).clamp(0.0, 1.0);
        strip = strip.push(card(o, p, id, new, t));
    }

    let active_drag = o.drag.as_ref().filter(|d| d.active);
    let hint = match active_drag {
        Some(d) => match d.hover_ws.filter(|&w| w != d.from_ws) {
            Some(ws) => format!("DROP TO MOVE {} → DESKTOP {ws:02}", d.label),
            None => format!("DRAGGING {} · DROP ON A DESKTOP CARD", d.label),
        },
        None => "SUPER TAB · DRAG TILE TO A DESKTOP · DOUBLE-CLICK NAME TO RENAME · ESC".into(),
    };
    let hint_c = if active_drag.is_some() { p.signal } else { p.dim };
    let head = row![
        text("Desktops").font(ui_bold()).size(34).color(fade(p.text, o.enter.value)),
        Space::new().width(Length::Fill),
        text(crate::theme::shown(hint)).font(label_font()).size(11).color(fade(hint_c, o.enter.value)),
    ]
    .align_y(Alignment::End);

    let big = responsive(move |size| big_view(o, p, size));
    let page = container(
        column![
            head,
            kit::rule(fade(p.line, o.enter.value)),
            Space::new().height(8),
            strip,
            Space::new().height(8),
            container(big)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style { border: outline(p.line), ..Default::default() })
        ]
        .spacing(14),
    )
    .padding(Padding { top: 36.0, right: 40.0, bottom: 40.0, left: 40.0 })
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| fill(p.inset));

    let mut layers = stack![page];
    if let Some(d) = active_drag {
        if let Some(t) = o.edge_ws(d) {
            let left = d.cursor.x <= 3.0;
            let bar = container(Space::new()).width(6.0).height(Length::Fill).style(move |_| container::Style {
                background: Some(Background::Color(p.signal)),
                ..Default::default()
            });
            let bar = container(bar).width(Length::Fill).align_x(if left { Alignment::Start } else { Alignment::End });
            layers = layers.push(bar);
            let _ = t;
        }
        let pill_txt = match d.hover_ws.filter(|&w| w != d.from_ws) {
            Some(ws) => format!("MOVE {} → {ws:02}", d.label),
            None => format!("MOVE {}", d.label),
        };
        let badge = container(text(crate::theme::shown(pill_txt)).font(label_bold()).size(11).color(p.on_signal))
            .padding(Padding::from([6.0, 10.0]))
            .style(move |_| container::Style {
                background: Some(Background::Color(p.signal)),
                border: outline(p.text),
                ..Default::default()
            });
        layers = layers.push(
            pin(badge)
                .x((d.cursor.x + 14.0).max(0.0))
                .y((d.cursor.y + 14.0).max(0.0))
                .width(Length::Fill)
                .height(Length::Fill),
        );
    }
    layers.into()
}

fn card<'a>(o: &'a Overview, p: &'static Palette, id: i64, new: bool, t: f32) -> El<'a, Ev> {
    let d = &o.data;
    let here = id == d.current;
    let wins: Vec<&Win> = d.wins.iter().filter(|w| w.workspace == id).collect();
    let tone = if here { p.signal } else { p.text };
    let name = match &o.rename {
        Some((r, buf)) if *r == id => format!("{buf}_"),
        _ if new => "NEW".into(),
        _ => name_of(&o.names, id),
    };
    let label_c = if matches!(&o.rename, Some((r, _)) if *r == id) { p.signal } else { tone };
    let dropping = o.drag.as_ref().is_some_and(|dr| dr.active && dr.from_ws != id && dr.hover_ws == Some(id));
    let count = if dropping {
        format!("DROP → {id:02}")
    } else if wins.is_empty() {
        "+ NEW".to_string()
    } else {
        format!("{} WIN", wins.len())
    };
    let count_c = if dropping { p.signal } else { p.dim };
    let label = mouse_area(
        row![
            text(crate::theme::shown(format!("{id:02} / {name}"))).font(label_font()).size(11).color(fade(label_c, t)),
            Space::new().width(Length::Fill),
            text(crate::theme::shown(count)).font(label_font()).size(11).color(fade(count_c, t)),
        ]
        .width(Length::Fill),
    )
    .on_press(Ev::Label(id));

    let minis = responsive(move |size| {
        let (w, h) = (size.width - 16.0, size.height - 16.0);
        let spots = place(&wins, d.monitor, w, h);
        let mut layers = stack![Space::new().width(Length::Fill).height(Length::Fill)];
        for (c, (x, y, ww, hh)) in wins.iter().zip(spots) {
            let ic = d.icons.get(&c.class.to_lowercase()).and_then(|i| i.as_ref());
            let label =
                row![icon(ic, 14.0, t), text(c.class.caps()).font(label_font()).size(9).color(fade(p.muted, t))]
                    .spacing(6)
                    .align_y(Alignment::Center);
            let mini = container(match &c.thumb {
                Some(path) => Element::from(live(path, t)),
                None => label.into(),
            })
            .padding(if c.thumb.is_some() { 0 } else { 6 })
            .width((ww - 4.0).max(8.0))
            .height((hh - 4.0).max(8.0))
            .clip(true)
            .style(move |_| container::Style {
                background: Some(Background::Color(fade(p.raised, t))),
                border: outline(fade(p.line_strong, t)),
                ..Default::default()
            });
            layers = layers.push(container(mini).padding(Padding {
                left: 8.0 + x + 2.0,
                top: 8.0 + y + 2.0,
                right: 0.0,
                bottom: 0.0,
            }));
        }
        layers.into()
    });
    let border_w = if dropping { 2.0 } else { 1.0 };
    let border_c = fade(if here || dropping { p.signal } else { p.line }, t);
    let body = container(minis).width(Length::Fill).height(CARD_H).style(move |_| container::Style {
        background: Some(Background::Color(fade(
            if dropping {
                p.raised
            } else if new {
                p.ground
            } else {
                p.panel
            },
            t,
        ))),
        border: Border { color: border_c, width: border_w, radius: 0.0.into() },
        ..Default::default()
    });
    let go = button(body).padding(0).width(Length::Fill).on_press(Ev::Go(id)).style(|_, _| button::Style::default());
    let drop_target = mouse_area(column![label, go].spacing(10).width(Length::Fill))
        .on_enter(Ev::HoverWs(Some(id)))
        .on_exit(Ev::HoverWs(None));
    // The card rises into place as it fades in.
    container(drop_target).width(Length::Fill).padding(Padding { top: 24.0 * (1.0 - t), ..Padding::ZERO }).into()
}

/// The current desktop's windows, large.
fn big_view<'a>(o: &'a Overview, p: &'static Palette, size: Size) -> El<'a, Ev> {
    let d = &o.data;
    let a = o.enter.value;
    let wins: Vec<&Win> = d.wins.iter().filter(|w| w.workspace == d.current).collect();
    if wins.is_empty() {
        return container(
            text(crate::theme::shown("EMPTY DESKTOP — OPEN SOMETHING, OR PICK ANOTHER"))
                .font(label_font())
                .size(11)
                .color(fade(p.dim, a)),
        )
        .center(Length::Fill)
        .into();
    }
    let (w, h) = (size.width - 16.0, size.height - 16.0);
    let spots = place(&wins, d.monitor, w, h);
    let mut layers = stack![Space::new().width(Length::Fill).height(Length::Fill)];
    for (i, (c, (x, y, ww, hh))) in wins.iter().zip(spots).enumerate() {
        let ic = d.icons.get(&c.class.to_lowercase()).and_then(|i| i.as_ref());
        let lifted = o.drag.as_ref().is_some_and(|dr| dr.active && dr.addr == c.address);
        let tile_a = if lifted { a * 0.4 } else { a };
        let (bg, fg, edge) =
            if c.address == d.focused { (p.signal, p.on_signal, p.signal) } else { (p.raised, p.text, p.line_strong) };
        let short = c.class.caps();
        let strip = container(
            row![
                icon(ic, 14.0, tile_a),
                text(crate::theme::shown(format!("W.{:02} {short}", i + 1)))
                    .font(label_bold())
                    .size(10.5)
                    .color(fade(fg, tile_a))
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0.0, 8.0]))
        .height(26)
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .style(move |_| fill(fade(bg, tile_a)));
        let body: El<'_, Ev> = match &c.thumb {
            Some(path) => live(path, tile_a),
            None => container(
                text(crate::theme::shown(c.title.clone())).font(label_font()).size(10.5).color(fade(p.muted, tile_a)),
            )
            .padding(10)
            .into(),
        };
        let zone = o.drag.as_ref().filter(|dr| dr.active && dr.addr != c.address).and_then(|dr| dr.hover_win.as_ref());
        let zone = zone.filter(|(a, _)| *a == c.address).map(|(_, z)| *z);
        let (tw, th) = ((ww - 8.0).max(20.0), (hh - 8.0).max(20.0));
        let body: El<'_, Ev> = match zone {
            Some(z) => {
                let (bh, bw) = (th - 26.0, tw);
                let (zx, zy, zw, zh) = match z {
                    Zone::Swap => (0.0, 0.0, bw, bh),
                    Zone::Left => (0.0, 0.0, bw / 2.0, bh),
                    Zone::Right => (bw / 2.0, 0.0, bw / 2.0, bh),
                    Zone::Up => (0.0, 0.0, bw, bh / 2.0),
                    Zone::Down => (0.0, bh / 2.0, bw, bh / 2.0),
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
                stack![body, container(half).padding(Padding { left: zx, top: zy, right: 0.0, bottom: 0.0 })].into()
            }
            None => body,
        };
        let aim = o.drag.as_ref().is_some_and(|dr| dr.active && dr.addr != c.address);
        let addr = c.address.clone();
        let mut win =
            mouse_area(container(column![strip, body]).width((ww - 8.0).max(20.0)).height((hh - 8.0).max(20.0)).style(
                move |_| container::Style {
                    background: Some(Background::Color(fade(p.panel, tile_a))),
                    border: outline(fade(edge, tile_a)),
                    ..Default::default()
                },
            ))
            .interaction(if lifted { mouse::Interaction::Grabbing } else { mouse::Interaction::Grab })
            .on_press(Ev::PressWin { addr: c.address.clone(), label: short, from_ws: c.workspace });
        if aim {
            win = win
                .on_move(move |pt| {
                    Ev::HoverWin(Some((
                        addr.clone(),
                        Zone::at(pt.x / tw, (pt.y - 26.0).max(0.0) / (th - 26.0).max(1.0)),
                    )))
                })
                .on_exit(Ev::HoverWin(None));
        }
        layers = layers.push(container(win).padding(Padding {
            left: 8.0 + x + 4.0,
            top: 8.0 + y + 4.0,
            right: 0.0,
            bottom: 0.0,
        }));
    }
    layers.into()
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
    fn windows_scale_into_a_card_or_fall_back_to_columns() {
        let a = Win { w: 720.0, h: 900.0, ..Default::default() };
        let b = Win { x: 720.0, w: 720.0, h: 900.0, ..Default::default() };
        let spots = place(&[&a, &b], (1440.0, 900.0), 200.0, 100.0);
        assert_eq!(spots, vec![(0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 100.0, 100.0)]);
        let blank = Win::default();
        assert_eq!(place(&[&blank, &blank], (0.0, 0.0), 200.0, 100.0)[1], (100.0, 0.0, 100.0, 100.0));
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
        assert_eq!(o.update(Ev::Key(esc)), Act::Close);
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

        // Small press/release below drag threshold focuses the window and closes overview.
        o.update(Ev::Move(Point::new(200.0, 400.0)));
        o.update(Ev::PressWin { addr: "0x1".into(), label: "KITTY".into(), from_ws: 2 });
        o.update(Ev::Move(Point::new(202.0, 401.0)));
        assert_eq!(o.update(Ev::Drop), Act::Close);
    }
}
