//! The native widget host (`tripppin-desktop widgets`): one process, one bottom-layer surface per
//! widget, drawn with iced using the desktop palette. Declarative widgets are drawn from their spec;
//! script widgets from what their sandboxed `render` returns. Data comes from `sched`; nothing
//! here waits on a command, a fetch or a script.
//!
//! Arrange mode (Super+W, or Settings) raises the widgets over a backdrop with a full-screen
//! canvas of frames. Editing is confined to this mode. The ADD WIDGET panel brings
//! widgets back and is the one place a widget is deleted for good.

use super::arrange::{self, Ar, Frame};
use super::chart;
use super::legacy::Legacy;
use super::render::{self, Do, W};
use super::sched::{Ev, Sched, Tx};
use crate::kit::{self, El};
use crate::shell::{hypr, overview};
use crate::theme::{self, Mode, Palette};
use iced::futures::{SinkExt, StreamExt};
use iced::widget::{Space, canvas, column, container, mouse_area, pin, stack};
use iced::window::Id;
use iced::{Background, Border, Color, Length, Subscription, Task, event, keyboard, window};
use iced_layershell::build_pattern::daemon;
use iced_layershell::reexport::{Anchor, KeyboardInteractivity, Layer, NewLayerShellSettings};
use iced_layershell::settings::{LayerShellSettings, Settings, StartMode};
use iced_layershell::to_layer_message;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use trip::builtins;
use trip::webwidget::{self, Bounds, Kind, WebWidget};
use trip::widgetgrid::{self as grid, Cells, Zone};
use trip::widgetjs::Sandbox;
use trip::widgetspec::{self, Declarative, Out, Scope, Source};

static RX: Mutex<Option<iced::futures::channel::mpsc::UnboundedReceiver<Ev>>> = Mutex::new(None);

pub fn run() -> anyhow::Result<()> {
    let run = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| anyhow::anyhow!("No desktop runtime directory"))?;
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(std::path::Path::new(&run).join("tripppin-native-widgets.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    daemon(Host::boot, || "tripppin-widgets".to_string(), update, view)
        .subscription(subscription)
        .theme(|h: &Host, _| Some(theme::iced_theme_for(h.mode, h.signal)))
        .style(|h: &Host, _| iced::theme::Style { background_color: Color::TRANSPARENT, text_color: h.p().text })
        .settings(Settings {
            layer_settings: LayerShellSettings { start_mode: StartMode::Background, ..Default::default() },
            default_font: theme::ui(),
            ..Default::default()
        })
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(theme::MONO_REGULAR)
        .font(theme::MONO_MEDIUM)
        .font(theme::MONO_BOLD)
        .font(theme::MONO_EXTRABOLD)
        .run()?;
    Ok(())
}

// ---- state ------------------------------------------------------------------------------

/// What a widget shows.
enum Body {
    Bad(String),
    /// A declarative widget's tree.
    Tree(Declarative),
    /// A script widget: the last answer of `render`.
    Script {
        out: Option<Result<Out, String>>,
    },
}

struct Script {
    sb: Sandbox,
    seq: u64,
    busy: bool,
    dirty: bool,
}

struct Live {
    meta: WebWidget,
    win: Id,
    body: Body,
    sources: Vec<Source>,
    script: Option<Script>,
    data: Map<String, Value>,
    state: Map<String, Value>,
    /// Source name to the last error.
    errors: Map<String, Value>,
    stamp: Stamp,
}

type Stamp = Vec<(String, Option<SystemTime>)>;

#[derive(Clone, Copy, PartialEq)]
enum Kind2 {
    Widget,
    Overlay,
}

struct Arranging {
    overlay: Id,
    frames: Vec<Frame>,
    panel: bool,
    catalog: Vec<builtins::Entry>,
    confirm: Option<String>,
    drag: Option<(String, Option<Cells>)>,
    edge: Option<(usize, Zone, i32)>,
    moving: Option<usize>,
    /// Widgets moved or resized since the last drop.
    touched: Vec<String>,
}

struct Host {
    mode: Mode,
    signal: usize,
    bounds: Bounds,
    live: HashMap<String, Live>,
    // Retain the last successful reading while covered. No timers, web views
    // or script sandboxes need to stay active behind other windows.
    readings: HashMap<String, (Stamp, Map<String, Value>)>,
    surfaces: HashMap<Id, (Kind2, String)>,
    sched: Sched,
    tx: Tx,
    legacy: Legacy,
    arranging: Option<Arranging>,
    /// How far the canvas is scrolled up, in pixels.
    scroll: i32,
    /// How far the wheel went past an end, and the rubber band that shows it springing home.
    over: f32,
    band: crate::spring::Spring,
    over_at: Option<std::time::Instant>,
    /// The lowest row a web widget (drawn by `tripppin-widgets`) reaches.
    web_low: i32,
    /// Windows cover the focused desktop: the widgets are closed until it is empty again.
    covered: bool,
}

#[to_layer_message(multi)]
#[derive(Debug, Clone)]
enum Msg {
    Bg(Ev),
    /// The widgets folder changed.
    Poll,
    Look,
    Bounds(Bounds),
    Arrange,
    Repair(String),
    W(String, W),
    Hit(String, chart::Hit),
    Scroll(i32),
    /// A frame while the rubber band springs home.
    Band(std::time::Instant),
    DragTick,
    Covered(bool),
    Ar(Ar),
    Esc,
}

fn trip_web_scroll_file() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|r| std::path::Path::new(&r).join("tripppin-widgets-scroll"))
}

fn cells(w: &WebWidget) -> Cells {
    Cells { x: w.x, y: w.y, w: w.w, h: w.h }
}

impl Host {
    fn boot() -> (Host, Task<Msg>) {
        builtins::ensure();
        builtins::place_defaults(webwidget::desktop_bounds());
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        if let Ok(mut g) = RX.lock() {
            *g = Some(rx);
        }
        let mut h = Host {
            mode: Mode::load(),
            signal: theme::load_signal(),
            bounds: webwidget::desktop_bounds(),
            live: HashMap::new(),
            readings: HashMap::new(),
            surfaces: HashMap::new(),
            sched: Sched::start(tx.clone()),
            tx,
            legacy: Legacy::default(),
            arranging: None,
            scroll: 0,
            over: 0.0,
            band: crate::spring::Spring::with(0.0, 0.4, 1.0),
            over_at: None,
            web_low: 0,
            covered: webwidget::desktop_covered(),
        };
        let t = h.sync();
        (h, t)
    }

    fn p(&self) -> &'static Palette {
        self.mode.palette_for(self.signal)
    }

    fn clamp(&self, c: Cells) -> Cells {
        let b = self.room();
        // A saved row may be far below the fold before the first surface opens.
        c.clamp_in(b.cols as i32, b.top_cell, b.bottom_cell.max(c.y.saturating_add(c.h as i32)))
    }

    /// The lowest cell row any widget reaches.
    fn lowest(&self) -> i32 {
        let live = self.live.values().map(|l| l.meta.y + l.meta.h as i32);
        let frames = self.arranging.iter().flat_map(|a| a.frames.iter().map(|f| f.cells.y + f.cells.h as i32));
        live.chain(frames).chain([self.web_low]).max().unwrap_or(0)
    }

    /// The screen's bounds, grown to hold the widgets and a few spare rows to drop one lower.
    fn room(&self) -> Bounds {
        let b = self.bounds;
        Bounds { bottom_cell: b.bottom_cell.max(self.lowest() + 8), ..b }
    }

    /// How far the canvas may scroll: the lowest widget stays on screen with a row of room under it
    /// (eight while arranging, to drop one lower). Never below 0, so the top stops at the bar.
    fn max_scroll(&self) -> i32 {
        let (low, bottom) = (self.lowest(), self.bounds.bottom_cell);
        let rows = if self.arranging.is_some() {
            low + 8 - bottom
        } else if low > bottom {
            low + 1 - bottom
        } else {
            0
        };
        rows.max(0) * webwidget::CELL as i32
    }

    /// Moves the canvas by `dy` pixels (within its length) and puts the widgets where it shows them.
    fn scroll_by(&mut self, dy: i32) -> Task<Msg> {
        if self.covered {
            return Task::none();
        }
        let max = self.max_scroll();
        if dy != 0
            && let Some(over) = crate::elastic::take(self.over, dy as f32, self.scroll <= 0, self.scroll >= max)
        {
            // Past an end: the canvas gives a little, less the further it goes, then springs back.
            let was = self.shown();
            self.over = over;
            let screen = (self.bounds.bottom_cell.max(4) * webwidget::CELL as i32) as f32;
            self.band.set(crate::spring::rubber(over, screen));
            self.over_at = Some(std::time::Instant::now());
            return if self.shown() == was { Task::none() } else { self.replace() };
        }
        let to = (self.scroll + dy).clamp(0, max);
        if to == self.scroll {
            return Task::none();
        }
        self.scroll = to;
        self.replace()
    }

    /// A frame of the band springing home.
    fn band_frame(&mut self, now: std::time::Instant) -> Task<Msg> {
        let was = self.shown();
        if self.over != 0.0 && self.over_at.is_some_and(|t| now.duration_since(t) >= Duration::from_millis(110)) {
            self.over = 0.0;
            self.band.to(0.0);
        }
        self.band.tick(now);
        if self.shown() == was { Task::none() } else { self.replace() }
    }

    /// Where the canvas shows: its scroll plus whatever the rubber band adds.
    fn shown(&self) -> i32 {
        self.scroll + self.band.value.round() as i32
    }

    /// Puts every widget where the canvas now shows it.
    fn replace(&self) -> Task<Msg> {
        self.tell_web();
        Task::batch(self.live.values().map(|l| self.place(l.win, cells(&l.meta))))
    }

    /// Hands the scroll offset to the web widget host, which draws its own surfaces.
    fn tell_web(&self) {
        if let Some(p) = trip_web_scroll_file() {
            let _ = std::fs::write(p, self.shown().to_string());
        }
        // Web widgets first, then the shell's background: both just re-place, so they land together.
        crate::shell::signal_widgets_web("scroll");
        crate::shell::signal_shell(&format!("desk-scroll {}", self.shown()));
    }

    fn layer(&self) -> Layer {
        Layer::Bottom
    }

    /// Reads the widgets folder: opens, updates and closes surfaces to match.
    fn sync(&mut self) -> Task<Msg> {
        let all = webwidget::load_placed_in(self.bounds);
        self.legacy.want(all.iter().any(|w| w.kind == Kind::Web && !w.hidden));
        self.web_low =
            all.iter().filter(|w| w.kind == Kind::Web && !w.hidden).map(|w| w.y + w.h as i32).max().unwrap_or(0);
        self.readings.retain(|id, _| all.iter().any(|w| w.id == *id && !w.hidden && w.kind != Kind::Web));
        let shown = !self.covered || self.arranging.is_some();
        let want: Vec<WebWidget> = all.into_iter().filter(|w| shown && w.kind != Kind::Web && !w.hidden).collect();
        let mut tasks = Vec::new();
        let gone: Vec<String> = self.live.keys().filter(|id| !want.iter().any(|w| &w.id == *id)).cloned().collect();
        for id in gone {
            if let Some(l) = self.live.remove(&id) {
                self.surfaces.remove(&l.win);
                self.sched.drop_widget(&id);
                if !shown {
                    self.readings.insert(id, (l.stamp, l.data));
                }
                tasks.push(window::close(l.win));
            }
        }
        for w in want {
            let stamp = stamp_of(&w.id);
            match self.live.get(&w.id) {
                None => tasks.push(self.open(w, stamp)),
                Some(l) if l.stamp != stamp => {
                    let win = l.win;
                    let c = self.clamp(cells(&w));
                    tasks.push(self.reload(w, stamp));
                    tasks.push(self.place(win, c));
                }
                Some(l) => {
                    // Only the place changed (arrange from another process, or a bounds change).
                    let c = self.clamp(cells(&w));
                    if cells(&l.meta) != c {
                        let win = l.win;
                        if let Some(l) = self.live.get_mut(&w.id) {
                            (l.meta.x, l.meta.y, l.meta.w, l.meta.h) = (c.x, c.y, c.w, c.h);
                        }
                        tasks.push(self.place(win, c));
                    }
                }
            }
        }
        if self.arranging.is_some() {
            self.rebuild_frames();
        }
        tasks.push(self.scroll_by(0));
        Task::batch(tasks)
    }

    fn place(&self, win: Id, c: Cells) -> Task<Msg> {
        let (x, y, w, h) = c.px();
        Task::batch([
            Task::done(Msg::MarginChange { id: win, margin: (y - self.shown(), 0, 0, x) }),
            Task::done(Msg::SizeChange { id: win, size: (w as u32, h as u32) }),
        ])
    }

    fn open(&mut self, meta: WebWidget, stamp: Stamp) -> Task<Msg> {
        let id = Id::unique();
        let c = self.clamp(cells(&meta));
        let (x, y, w, h) = c.px();
        let wid = meta.id.clone();
        self.surfaces.insert(id, (Kind2::Widget, wid.clone()));
        let mut l = Live {
            meta,
            win: id,
            body: Body::Bad(String::new()),
            sources: Vec::new(),
            script: None,
            data: self.readings.remove(&wid).filter(|(old, _)| *old == stamp).map(|(_, data)| data).unwrap_or_default(),
            state: Map::new(),
            errors: Map::new(),
            stamp,
        };
        load(&mut l);
        self.live.insert(wid.clone(), l);
        self.start(&wid);
        Task::done(Msg::NewLayerShell {
            settings: NewLayerShellSettings {
                size: Some((w as u32, h as u32)),
                layer: self.layer(),
                anchor: Anchor::Top | Anchor::Left,
                exclusive_zone: Some(-1),
                margin: Some((y - self.shown(), 0, 0, x)),
                keyboard_interactivity: KeyboardInteractivity::OnDemand,
                namespace: Some("tripppin-widget".into()),
                ..Default::default()
            },
            id,
        })
    }

    /// The widget's files changed: load it again (keeping its surface).
    fn reload(&mut self, meta: WebWidget, stamp: Stamp) -> Task<Msg> {
        let wid = meta.id.clone();
        if let Some(l) = self.live.get_mut(&wid) {
            let reset = l.meta.permissions != meta.permissions || l.meta.kind != meta.kind;
            let old_sources = std::mem::take(&mut l.sources);
            l.meta = meta;
            l.stamp = stamp;
            load(l);
            if reset {
                l.data.clear();
                l.errors.clear();
                self.sched.drop_widget(&wid);
            } else {
                super::sched::retain_readings(&mut l.data, &old_sources, &l.sources);
                super::sched::retain_readings(&mut l.errors, &old_sources, &l.sources);
            }
        }
        self.start(&wid);
        Task::none()
    }

    /// Hands a loaded widget's sources to the scheduler and asks its script for a first render.
    fn start(&mut self, wid: &str) {
        let Some(l) = self.live.get_mut(wid) else { return };
        self.sched.set(wid, l.sources.clone(), l.meta.permissions.net.clone());
        render_script(l, &self.tx);
    }

    fn rebuild_frames(&mut self) {
        let all = webwidget::load_placed_in(self.bounds);
        self.web_low =
            all.iter().filter(|w| w.kind == Kind::Web && !w.hidden).map(|w| w.y + w.h as i32).max().unwrap_or(0);
        let shown: Vec<WebWidget> = all.into_iter().filter(|w| !w.hidden).collect();
        let old = self.arranging.as_mut().map(|a| std::mem::take(&mut a.frames)).unwrap_or_default();
        // Frames keep their order and the place the pointer left them (the folder watch must not
        // shuffle them under a drag: a frame is found by index while it is held).
        let mut frames: Vec<Frame> = old
            .into_iter()
            .filter_map(|f| shown.iter().find(|w| w.id == f.id).map(|w| Frame { title: w.title.clone(), ..f }))
            .collect();
        for w in &shown {
            if !frames.iter().any(|f| f.id == w.id) {
                frames.push(Frame { id: w.id.clone(), title: w.title.clone(), cells: self.clamp(cells(w)) });
            }
        }
        if let Some(a) = &mut self.arranging {
            a.frames = frames;
        }
    }

    /// Arrange mode is one opaque full-screen surface (the software renderer cannot do see-through
    /// surfaces): the grid, the live widgets drawn at their places, and a frame over each.
    fn enter_arrange(&mut self) -> Task<Msg> {
        let overlay = Id::unique();
        self.surfaces.insert(overlay, (Kind2::Overlay, String::new()));
        self.arranging = Some(Arranging {
            overlay,
            frames: Vec::new(),
            panel: false,
            catalog: Vec::new(),
            confirm: None,
            drag: None,
            edge: None,
            moving: None,
            touched: Vec::new(),
        });
        self.rebuild_frames();
        Task::done(Msg::NewLayerShell {
            settings: NewLayerShellSettings {
                size: Some((0, 0)),
                layer: Layer::Overlay,
                anchor: Anchor::all(),
                exclusive_zone: Some(-1),
                keyboard_interactivity: KeyboardInteractivity::Exclusive,
                namespace: Some("tripppin-widgets-arrange".into()),
                ..Default::default()
            },
            id: overlay,
        })
    }

    fn leave_arrange(&mut self) -> Task<Msg> {
        if let Some(i) = self.arranging.as_ref().and_then(|a| a.moving) {
            self.finish_drop(i);
        }
        let Some(a) = self.arranging.take() else { return Task::none() };
        // Whatever a frame shows is what is kept, even if its drop was never seen.
        for f in &a.frames {
            if a.touched.contains(&f.id) && webwidget::read(&f.id).is_some_and(|m| cells(&m) != f.cells) {
                self.save_cells(&f.id, f.cells);
            }
        }
        self.surfaces.remove(&a.overlay);
        Task::batch([window::close(a.overlay), self.sync()])
    }

    fn finish_drop(&mut self, i: usize) {
        let room = self.room();
        let Some(ar) = &mut self.arranging else { return };
        ar.edge = None;
        ar.moving = None;
        let rects = ar.frames.iter().map(|f| f.cells).collect();
        let settled = arrange::settle_drop(rects, i, self.bounds, room);
        let mut saves = Vec::new();
        for (f, c) in ar.frames.iter_mut().zip(settled) {
            if f.cells != c || ar.touched.contains(&f.id) {
                f.cells = c;
                saves.push((f.id.clone(), c));
            }
        }
        ar.touched.clear();
        for (id, c) in saves {
            self.save_cells(&id, c);
        }
    }

    /// Saves a widget's place and size (any kind: the web host reads the same file).
    fn save_cells(&mut self, id: &str, c: Cells) {
        if let Some(l) = self.live.get_mut(id) {
            // Keep the mapped surface's geometry until sync issues its move/resize.
            // Updating it here made the real desktop lag behind the Arrange preview.
            let mut next = l.meta.clone();
            (next.x, next.y, next.w, next.h) = (c.x, c.y, c.w, c.h);
            if webwidget::save(&next).is_ok() {
                l.stamp = stamp_of(id);
            }
        } else if let Some(mut m) = webwidget::read(id) {
            (m.x, m.y, m.w, m.h) = (c.x, c.y, c.w, c.h);
            let _ = webwidget::save(&m);
        }
    }
}

/// Reads the widget's spec, state and script into `l`.
fn load(l: &mut Live) {
    let m = &l.meta;
    l.script = None;
    l.sources = Vec::new();
    match m.kind {
        Kind::Declarative => {
            match Declarative::parse(m.sources.as_ref(), m.state.as_ref(), m.ui.as_ref(), &m.permissions) {
                Ok(d) => {
                    l.sources = d.sources.clone();
                    l.state = d.state.clone();
                    l.body = Body::Tree(d);
                }
                Err(e) => l.body = Body::Bad(e),
            }
        }
        Kind::Script => {
            let code = std::fs::read_to_string(webwidget::dir_of(&m.id).join("main.js")).unwrap_or_default();
            match widgetspec::parse_data(m.sources.as_ref(), m.state.as_ref(), &m.permissions) {
                Err(e) => l.body = Body::Bad(e),
                Ok((sources, state)) => match Sandbox::start(&code) {
                    Err(e) => l.body = Body::Bad(e),
                    Ok(sb) => {
                        l.sources = sources;
                        l.state = state;
                        l.script = Some(Script { sb, seq: 0, busy: false, dirty: false });
                        l.body = Body::Script { out: None };
                    }
                },
            }
        }
        Kind::Web => l.body = Body::Bad("web widgets run in the web host".into()),
    }
    if let Body::Bad(e) = &l.body {
        webwidget::log_error(&l.meta.id, "load", e);
    }
}

/// Asks a script widget for a render (one at a time; changes while it runs ask once more).
fn render_script(l: &mut Live, tx: &Tx) {
    let Some(s) = &mut l.script else { return };
    if s.busy {
        s.dirty = true;
        return;
    }
    s.busy = true;
    s.seq += 1;
    let (wid, seq, tx) = (l.meta.id.clone(), s.seq, tx.clone());
    s.sb.call_with("render", Value::Object(l.state.clone()), Value::Object(l.data.clone()), move |res| {
        let _ = tx.unbounded_send(Ev::Render { wid, seq, res });
    });
}

fn stamp_of(id: &str) -> Stamp {
    let mut out: Stamp = std::fs::read_dir(webwidget::dir_of(id))
        .map(|d| {
            d.flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| (e.file_name().to_string_lossy().into_owned(), e.metadata().and_then(|m| m.modified()).ok()))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

// ---- update -----------------------------------------------------------------------------

fn update(h: &mut Host, m: Msg) -> Task<Msg> {
    match m {
        Msg::Bg(ev) => return background(h, ev),
        Msg::Poll => return h.sync(),
        Msg::Covered(c) => {
            if c != h.covered {
                h.covered = c;
                return h.sync();
            }
        }
        Msg::Look => {
            h.mode = Mode::load();
            h.signal = theme::load_signal();
        }
        Msg::Bounds(b) => {
            if b != h.bounds {
                h.bounds = b;
                return h.sync();
            }
        }
        Msg::Arrange => {
            return if h.arranging.is_some() { h.leave_arrange() } else { h.enter_arrange() };
        }
        Msg::Esc => {
            if let Some(a) = &mut h.arranging
                && a.drag.take().is_some()
            {
                a.panel = true;
                a.edge = None;
            } else if h.arranging.as_ref().is_some_and(|a| a.panel) {
                if let Some(a) = &mut h.arranging {
                    a.panel = false;
                }
            } else {
                return h.leave_arrange();
            }
        }
        Msg::Scroll(dy) => return h.scroll_by(dy),
        Msg::Band(now) => return h.band_frame(now),
        Msg::DragTick => {
            let Some((i, zone, direction)) = h.arranging.as_ref().and_then(|a| a.edge) else {
                return Task::none();
            };
            let old_scroll = h.scroll;
            let to = (old_scroll + direction * webwidget::CELL as i32).clamp(0, h.max_scroll());
            let delta = (to - old_scroll) / webwidget::CELL as i32;
            if delta == 0 {
                return Task::none();
            }
            h.scroll = to;
            let room = h.room();
            if let Some(a) = &mut h.arranging
                && let Some(f) = a.frames.get_mut(i)
            {
                f.cells = match zone {
                    Zone::Body => Cells { y: f.cells.y + delta, ..f.cells }.clamp_in(
                        room.cols as i32,
                        room.top_cell,
                        room.bottom_cell,
                    ),
                    Zone::Corner => {
                        grid::resized_in(f.cells, 0.0, f64::from(to - old_scroll), room.cols as i32, room.bottom_cell)
                    }
                    Zone::Close => f.cells,
                };
                if !a.touched.contains(&f.id) {
                    a.touched.push(f.id.clone());
                }
            }
            return h.replace();
        }
        Msg::Repair(id) => {
            if h.live.contains_key(&id) && webwidget::valid_id(&id) {
                // Only pass a stable ID. Neither logs nor widget text belong in the draft.
                std::thread::spawn(move || {
                    use std::{
                        io::Write,
                        process::{Command, Stdio},
                    };
                    let Ok(exe) = std::env::current_exe() else { return };
                    if let Ok(mut child) =
                        Command::new(exe).args(["ask", "--widget", "--draft-stdin"]).stdin(Stdio::piped()).spawn()
                    {
                        if let Some(mut input) = child.stdin.take() {
                            let _ = write!(input, "Repair widget {id} without changing permissions.");
                        }
                        let _ = child.wait();
                    }
                });
            }
        }
        Msg::W(id, w) => return on_widget(h, &id, w),
        Msg::Hit(id, hit) => return on_hit(h, &id, hit),
        Msg::Ar(a) => return on_arrange(h, a),
        _ => {}
    }
    Task::none()
}

fn background(h: &mut Host, ev: Ev) -> Task<Msg> {
    match ev {
        Ev::Data { wid, name, res } => {
            let Some(l) = h.live.get_mut(&wid) else { return Task::none() };
            match res {
                Ok(v) => {
                    l.errors.remove(&name);
                    if l.data.get(&name) != Some(&v) {
                        l.data.insert(name, v);
                        render_script(l, &h.tx);
                    }
                }
                Err(e) => {
                    webwidget::log_error(&wid, &format!("source {name}"), &e);
                    l.errors.insert(name, Value::String(e));
                }
            }
        }
        Ev::Render { wid, seq, res } => {
            let Some(l) = h.live.get_mut(&wid) else { return Task::none() };
            let Some(s) = &mut l.script else { return Task::none() };
            if s.seq == seq {
                s.busy = false;
                let again = std::mem::take(&mut s.dirty);
                let out = res.and_then(|v| widgetspec::parse_out(&v, &l.sources, &l.state, &l.meta.permissions));
                if let Err(e) = &out {
                    webwidget::log_error(&wid, "render", e);
                }
                l.body = Body::Script { out: Some(out) };
                if again {
                    render_script(l, &h.tx);
                }
            }
        }
        Ev::Update { wid, res } => {
            let Some(l) = h.live.get_mut(&wid) else { return Task::none() };
            match res {
                Ok(Value::Object(st)) => {
                    l.state = st;
                    render_script(l, &h.tx);
                }
                Ok(_) => {}
                Err(e) => {
                    webwidget::log_error(&wid, "update", &e);
                    l.body = Body::Script { out: Some(Err(e)) };
                }
            }
        }
    }
    Task::none()
}

fn on_widget(h: &mut Host, id: &str, w: W) -> Task<Msg> {
    let Some(l) = h.live.get_mut(id) else { return Task::none() };
    match w {
        W::Set(k, v) => {
            l.state.insert(k, Value::String(v));
            render_script(l, &h.tx);
        }
        W::Do(Do::SetState(k, v)) => {
            l.state.insert(k, v);
            render_script(l, &h.tx);
        }
        W::Do(Do::Refresh(name)) => h.sched.refresh(id, name.as_deref()),
        W::Do(Do::Run { command, refresh }) => {
            let cmd =
                l.meta.permissions.commands.iter().find(|c| c.name == command).map(|c| c.cmd.clone()).or_else(|| {
                    l.sources.iter().find(|s| s.name == command).and_then(|s| match &s.how {
                        widgetspec::How::Cmd(c) => Some(c.clone()),
                        _ => None,
                    })
                });
            if let Some(cmd) = cmd {
                h.sched.run(id, cmd, refresh);
            }
        }
        W::Do(Do::Open(target)) => open(&target),
    }
    Task::none()
}

fn on_hit(h: &mut Host, id: &str, hit: chart::Hit) -> Task<Msg> {
    let Some(l) = h.live.get_mut(id) else { return Task::none() };
    let Some(s) = &l.script else { return Task::none() };
    let ev =
        serde_json::json!({"type": if hit.click { "click" } else { "hover" }, "id": hit.id, "x": hit.x, "y": hit.y});
    let (wid, tx) = (id.to_string(), h.tx.clone());
    s.sb.call_with("update", Value::Object(l.state.clone()), ev, move |res| {
        let _ = tx.unbounded_send(Ev::Update { wid, res });
    });
    Task::none()
}

fn on_arrange(h: &mut Host, a: Ar) -> Task<Msg> {
    match a {
        Ar::Noop => {}
        Ar::Done => return h.leave_arrange(),
        Ar::OpenPanel | Ar::ClosePanel => {
            let open = matches!(a, Ar::OpenPanel);
            h.rebuild_frames();
            let catalog = open.then(builtins::catalog);
            if let Some(ar) = &mut h.arranging {
                ar.panel = open;
                ar.confirm = None;
                if let Some(catalog) = catalog {
                    ar.catalog = catalog;
                }
            }
        }
        Ar::Scroll(dy) => return h.scroll_by(dy),
        Ar::Drag(i, target, zone, screen_y) => {
            let bottom = (h.bounds.bottom_cell * webwidget::CELL as i32) as f32;
            let edge = if screen_y < 72.0 && h.scroll > 0 {
                Some((i, zone, -1))
            } else if screen_y > bottom - 48.0 {
                Some((i, zone, 1))
            } else {
                None
            };
            let Some(ar) = &mut h.arranging else { return Task::none() };
            ar.edge = edge;
            ar.moving = Some(i);
            if let Some(f) = ar.frames.get_mut(i) {
                f.cells = target;
                if !ar.touched.contains(&f.id) {
                    ar.touched.push(f.id.clone());
                }
            }
        }
        Ar::Drop(i) => {
            h.finish_drop(i);
            return h.sync();
        }
        Ar::Hide(i) => {
            if let Some(f) = h.arranging.as_ref().and_then(|ar| ar.frames.get(i)).cloned() {
                webwidget::remove(&f.id);
                return h.sync();
            }
        }
        Ar::StartAdd(id) => {
            if let Some(a) = &mut h.arranging
                && a.catalog.iter().any(|e| e.id == id)
            {
                a.drag = Some((id, None));
                a.panel = false;
                a.confirm = None;
            }
        }
        Ar::Pointer(point) => {
            let Some(a) = &h.arranging else { return Task::none() };
            let Some((id, _)) = &a.drag else { return Task::none() };
            let candidate = a.catalog.iter().find(|e| &e.id == id).and_then(|e| {
                let cell = webwidget::CELL as f32;
                let cols = h.bounds.cols as i32;
                let w = e.w as i32;
                let height = e.h as i32;
                let top = h.bounds.top_cell.max((h.scroll as f32 / cell).ceil() as i32 + h.bounds.top_cell);
                let bottom = (h.bounds.bottom_cell as f32 + h.scroll as f32 / cell).floor() as i32;
                if w > cols
                    || height > bottom - top
                    || point.x < 0.0
                    || point.x >= (cols as f32 * cell)
                    || point.y < h.bounds.top_cell as f32 * cell
                    || point.y >= h.bounds.bottom_cell as f32 * cell
                {
                    return None;
                }
                let c = Cells {
                    x: ((point.x / cell - w as f32 / 2.0).round() as i32).clamp(0, cols - w),
                    y: (((point.y + h.scroll as f32) / cell - height as f32 / 2.0).round() as i32)
                        .clamp(top, bottom - height),
                    w: e.w,
                    h: e.h,
                };
                // The visible widget frames include web widgets as well as native ones.
                (!a.frames.iter().any(|f| f.cells.overlaps(c))).then_some(c)
            });
            if let Some(a) = &mut h.arranging
                && let Some((_, preview)) = &mut a.drag
            {
                *preview = candidate;
            }
        }
        Ar::CancelDrag => {
            if let Some(a) = &mut h.arranging {
                a.drag = None;
                a.panel = true;
            }
        }
        Ar::Release => {
            let Some(a) = &mut h.arranging else { return Task::none() };
            let Some((id, target)) = a.drag.take() else { return Task::none() };
            a.panel = true;
            if let Some(c) = target {
                // Recheck live disk placements before changing anything.
                let free = !webwidget::list().iter().any(|w| !w.hidden && cells(w).overlaps(c));
                if free
                    && !a.frames.iter().any(|f| f.cells.overlaps(c))
                    && builtins::add(&id, h.bounds)
                    && let Some(mut w) = webwidget::read(&id)
                {
                    (w.x, w.y, w.w, w.h) = (c.x, c.y, c.w, c.h);
                    let _ = webwidget::save(&w);
                    return h.sync();
                }
            }
        }
        Ar::Add(id) => {
            builtins::add(&id, h.bounds);
            if let Some(ar) = &mut h.arranging {
                ar.confirm = None;
            }
            return h.sync();
        }
        Ar::AskDelete(id) => {
            if let Some(ar) = &mut h.arranging {
                ar.confirm = Some(id);
            }
        }
        Ar::CancelDelete => {
            if let Some(ar) = &mut h.arranging {
                ar.confirm = None;
            }
        }
        Ar::Delete(id) => {
            webwidget::delete(&id);
            if let Some(ar) = &mut h.arranging {
                ar.confirm = None;
            }
            return h.sync();
        }
    }
    Task::none()
}

/// Opens an address in the browser, or an app by name.
fn open(target: &str) {
    let t = target.trim().to_string();
    if t.is_empty() || t.len() > 500 {
        return;
    }
    std::thread::spawn(move || {
        if t.starts_with("https://") || t.starts_with("http://") {
            let _ = std::process::Command::new("xdg-open")
                .arg(&t)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        } else if let Ok(app) = trip::apps::find(&t) {
            let _ = trip::apps::open(&app);
        }
    });
}

// ---- view -------------------------------------------------------------------------------

fn view(h: &Host, id: Id) -> El<'_, Msg> {
    let p = h.p();
    match h.surfaces.get(&id) {
        Some((Kind2::Widget, wid)) => h.live.get(wid).map_or_else(|| Space::new().into(), |l| widget_view(l, p)),
        Some((Kind2::Overlay, _)) => overlay_view(h, p),
        None => Space::new().into(),
    }
}

fn overlay_view<'a>(h: &'a Host, p: &'static Palette) -> El<'a, Msg> {
    let Some(a) = &h.arranging else { return Space::new().into() };
    let ground = container(Space::new())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() });
    // The live widgets at their (possibly being dragged) places, then the grid and frames over them.
    let mut layers: Vec<El<'_, Ar>> = vec![
        ground.into(),
        canvas(arrange::Grid { p, scroll: h.scroll }).width(Length::Fill).height(Length::Fill).into(),
    ];
    let mut ordered: Vec<_> = a.frames.iter().enumerate().collect();
    ordered.sort_by_key(|(i, _)| Some(*i) == a.moving);
    for (index, f) in ordered {
        let (x, y, w, hh) = f.cells.px();
        let inner: El<'_, Msg> = match h.live.get(&f.id) {
            Some(l) => card(l, p).into(),
            None => container(kit::label(format!("{} (web)", f.title), p))
                .padding(16)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.panel)),
                    border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
                    ..Default::default()
                })
                .into(),
        };
        let inner: El<'_, Ar> = inner.map(|_| Ar::Noop);
        let mut tile = container(inner).width(w as f32).height(hh as f32).clip(true);
        if a.moving == Some(index) {
            tile = tile.style(move |_| container::Style {
                background: Some(Background::Color(p.ground)),
                ..Default::default()
            });
        }
        layers.push(pin(tile).x(x as f32).y((y - h.scroll) as f32).into());
    }
    let frames = canvas(arrange::Program { frames: &a.frames, bounds: h.room(), scroll: h.scroll, p })
        .width(Length::Fill)
        .height(Length::Fill);
    layers.push(frames.into());
    if let Some((id, Some(c))) = &a.drag {
        let (x, y, w, height) = c.px();
        let preview = container(kit::widget_mark(id, p))
            .width(w as f32)
            .height(height as f32)
            .align_x(iced::Alignment::Center)
            .align_y(iced::Alignment::Center)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.panel)),
                border: Border { color: p.signal, width: 2.0, radius: 10.0.into() },
                ..Default::default()
            });
        layers.push(pin(preview).x(x as f32).y((y - h.scroll) as f32).into());
    }
    layers.push(arrange::banner(p));
    if a.panel {
        layers.push(arrange::panel(&a.catalog, a.confirm.as_deref(), p));
    }
    El::from(stack(layers)).map(Msg::Ar)
}

/// Keep diagnostic details in widget_logs. A repair always starts with a reviewable draft.
fn card<'a>(l: &'a Live, p: &'static Palette) -> container::Container<'a, Msg> {
    let wid = l.meta.id.clone();
    let repair = || kit::key("Repair in Ask", kit::Key::Solid, Some(Msg::Repair(wid.clone())), p);
    let unavailable = || -> El<'a, Msg> {
        column![kit::heading(kit::ellipsize(&l.meta.title, 26), 15., p), kit::label("Widget unavailable", p), repair()]
            .spacing(7)
            .into()
    };
    let source_failed = !l.errors.is_empty();
    if source_failed && l.data.is_empty() {
        return container(unavailable()).padding(12).width(Length::Fill).height(Length::Fill).clip(true);
    }
    let content: El<'a, Msg> = match &l.body {
        Body::Bad(_) => unavailable(),
        Body::Tree(d) => {
            let sc = Scope { data: &l.data, state: &l.state, item: None };
            let w2 = wid.clone();
            render::node(&d.ui, &sc, p).map(move |w| Msg::W(w2.clone(), w))
        }
        Body::Script { out: None } => kit::mono("...", 12.0, p.dim),
        Body::Script { out: Some(Err(_)) } => unavailable(),
        Body::Script { out: Some(Ok(Out::Tree(n))) } => {
            let sc = Scope { data: &l.data, state: &l.state, item: None };
            let w2 = wid.clone();
            render::node(n, &sc, p).map(move |w| Msg::W(w2.clone(), w))
        }
        Body::Script { out: Some(Ok(Out::Canvas(c))) } => {
            let w2 = wid.clone();
            El::from(canvas(chart::Script { canvas: c, p }).width(Length::Fill).height(Length::Fill))
                .map(move |hit| Msg::Hit(w2.clone(), hit))
        }
    };
    let mut body = column![].spacing(8);
    if source_failed && !matches!(&l.body, Body::Bad(_) | Body::Script { out: Some(Err(_)) }) {
        body = body.push(
            iced::widget::row![kit::label("Update failed", p), repair()]
                .align_y(iced::Alignment::Center)
                .spacing(6)
                .wrap(),
        );
    }
    body = body.push(content);
    let body = render::builtin_heading(&l.meta.id, &l.meta.title, &l.data, body.into(), p);
    container(body).padding([12, 14]).width(Length::Fill).height(Length::Fill).clip(true)
}

fn widget_view<'a>(l: &'a Live, p: &'static Palette) -> El<'a, Msg> {
    // Keep the reading directly on the desk, with a gutter even when tiles touch.
    let tile = card(l, p);
    // Some layer-shell backends composite transparent pixels as opaque black.
    let ground = container(tile)
        .padding(5)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() });
    mouse_area(ground).on_scroll(|d| Msg::Scroll(-arrange::scroll_px(d))).into()
}

// ---- subscriptions ----------------------------------------------------------------------

fn subscription(h: &Host) -> Subscription<Msg> {
    let mut subs = vec![
        Subscription::run(bg_events),
        theme::watch().map(|_| Msg::Look),
        Subscription::run(folder_events),
        Subscription::run(|| {
            iced::futures::StreamExt::map(overview::requests("tripppin-widgets"), |line| match line.as_str() {
                "look" => Msg::Look,
                l if l.starts_with("scroll ") => Msg::Scroll(l[7..].trim().parse().unwrap_or(0)),
                _ => Msg::Arrange,
            })
        }),
        Subscription::run(hypr_events),
    ];
    if h.over != 0.0 || h.band.moving() {
        subs.push(iced::time::every(Duration::from_millis(16)).map(Msg::Band));
    }
    if h.arranging.as_ref().is_some_and(|a| a.drag.is_some()) {
        subs.push(event::listen_with(|e, _, _| match e {
            iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => Some(Msg::Ar(Ar::Pointer(position))),
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                Some(Msg::Ar(Ar::Release))
            }
            iced::Event::Mouse(iced::mouse::Event::CursorLeft) => Some(Msg::Ar(Ar::CancelDrag)),
            _ => None,
        }));
    }
    if h.arranging.as_ref().is_some_and(|a| a.edge.is_some()) {
        subs.push(iced::time::every(Duration::from_millis(180)).map(|_| Msg::DragTick));
    }
    if h.arranging.is_some() {
        subs.push(event::listen_with(|e, _, _| match e {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => Some(Msg::Esc),
            _ => None,
        }));
    }
    Subscription::batch(subs)
}

fn bg_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(32, async |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let rx = RX.lock().ok().and_then(|mut g| g.take());
        if let Some(mut rx) = rx {
            while let Some(ev) = rx.next().await {
                if out.send(Msg::Bg(ev)).await.is_err() {
                    break;
                }
            }
        }
    })
}

/// A thread looks at the widgets folder every couple of seconds and only wakes the host when a
/// widget file changed.
fn folder_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(4, async |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<()>();
        std::thread::spawn(move || {
            let snap = || -> Vec<(String, Stamp)> {
                let mut v: Vec<(String, Stamp)> = std::fs::read_dir(webwidget::dir())
                    .map(|d| {
                        d.flatten()
                            .filter(|e| e.path().is_dir())
                            .map(|e| {
                                let id = e.file_name().to_string_lossy().into_owned();
                                let s = stamp_of(&id);
                                (id, s)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                v.sort_by(|a, b| a.0.cmp(&b.0));
                v
            };
            let mut last = snap();
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let now = snap();
                if now != last {
                    last = now;
                    if tx.unbounded_send(()).is_err() {
                        break;
                    }
                }
            }
        });
        while rx.next().await.is_some() {
            if out.send(Msg::Poll).await.is_err() {
                break;
            }
        }
    })
}

/// Hyprland's events: monitor changes update the work area; the `arrange` submap toggles arrange mode.
fn hypr_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(8, async |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<Msg>();
        std::thread::spawn(move || {
            let mut covered = webwidget::desktop_covered();
            hypr::listen_lines(|line| {
                let t = line.trim();
                let m = if t == "submap>>arrange" {
                    Some(Msg::Arrange)
                } else if webwidget::desktop_event(t) {
                    let now = webwidget::desktop_covered();
                    (now != covered).then(|| {
                        covered = now;
                        Msg::Covered(now)
                    })
                } else if t.starts_with("monitor") || t == "configreloaded>>" {
                    Some(Msg::Bounds(webwidget::desktop_bounds()))
                } else {
                    None
                };
                m.is_none_or(|m| tx.unbounded_send(m).is_ok())
            });
        });
        while let Some(m) = rx.next().await {
            if out.send(m).await.is_err() {
                break;
            }
        }
    })
}
