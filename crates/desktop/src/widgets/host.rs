//! The native widget host (`tripppin-desktop widgets`): one process, one bottom-layer surface per
//! widget, drawn with iced in the Industrial look. Declarative widgets are drawn from their spec;
//! script widgets from what their sandboxed `render` returns. Data comes from `sched`; nothing
//! here waits on a command, a fetch or a script.
//!
//! Arrange mode (Super+W, or Settings) raises the widgets over a backdrop with a full-screen
//! canvas of frames; hovering a widget also shows a strip (drag to move, x to hide) and a corner
//! (drag to resize), as the web host did. Removing only hides; the ADD WIDGET panel brings
//! widgets back and is the one place a widget is deleted for good.

use super::arrange::{self, Ar, Frame};
use super::chart;
use super::legacy::Legacy;
use super::render::{self, Do, W};
use super::sched::{Ev, Sched, Tx};
use crate::kit::{self, El};
use crate::shell::{hypr, overview};
use crate::theme::Caps;
use crate::theme::{self, Mode, Palette, label_bold, ui};
use iced::futures::{SinkExt, StreamExt};
use iced::widget::{Space, canvas, column, container, mouse_area, pin, row, stack, text};
use iced::window::Id;
use iced::{Alignment, Background, Border, Color, Length, Subscription, Task, event, keyboard, window};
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
use trip::widgetgrid::{Cells, Zone};
use trip::widgetjs::Sandbox;
use trip::widgetspec::{self, Declarative, Out, Scope, Source};

static RX: Mutex<Option<iced::futures::channel::mpsc::UnboundedReceiver<Ev>>> = Mutex::new(None);

pub fn run() -> anyhow::Result<()> {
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
    hover: bool,
}

type Stamp = Vec<(String, Option<SystemTime>)>;

#[derive(Clone, Copy, PartialEq)]
enum Kind2 {
    Widget,
    Overlay,
}

struct Drag {
    id: String,
    zone: Zone,
    start: Cells,
    from: (f64, f64),
}

struct Arranging {
    overlay: Id,
    frames: Vec<Frame>,
    panel: bool,
    catalog: Vec<builtins::Entry>,
    confirm: Option<String>,
    /// Widgets moved or resized since arrange began (saved again on the way out).
    touched: Vec<String>,
}

struct Host {
    mode: Mode,
    signal: usize,
    bounds: Bounds,
    live: HashMap<String, Live>,
    surfaces: HashMap<Id, (Kind2, String)>,
    sched: Sched,
    tx: Tx,
    legacy: Legacy,
    arranging: Option<Arranging>,
    drag: Option<Drag>,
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
    W(String, W),
    Hit(String, chart::Hit),
    Hover(String, bool),
    Scroll(i32),
    /// A frame while the rubber band springs home.
    Band(std::time::Instant),
    Covered(bool),
    DragStart(String, Zone),
    DragPoll,
    DragEnd,
    Hide(String),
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
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        if let Ok(mut g) = RX.lock() {
            *g = Some(rx);
        }
        let mut h = Host {
            mode: Mode::load(),
            signal: theme::load_signal(),
            bounds: webwidget::desktop_bounds(),
            live: HashMap::new(),
            surfaces: HashMap::new(),
            sched: Sched::start(tx.clone()),
            tx,
            legacy: Legacy::default(),
            arranging: None,
            drag: None,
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
        c.clamp_in(b.cols as i32, b.top_cell, b.bottom_cell)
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
        let shown = !self.covered || self.arranging.is_some();
        let want: Vec<WebWidget> = all.into_iter().filter(|w| shown && w.kind != Kind::Web && !w.hidden).collect();
        let mut tasks = Vec::new();
        let gone: Vec<String> = self.live.keys().filter(|id| !want.iter().any(|w| &w.id == *id)).cloned().collect();
        for id in gone {
            if let Some(l) = self.live.remove(&id) {
                self.surfaces.remove(&l.win);
                self.sched.drop_widget(&id);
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
            data: Map::new(),
            state: Map::new(),
            errors: Map::new(),
            stamp,
            hover: false,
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
            let hover = l.hover;
            l.meta = meta;
            l.stamp = stamp;
            l.data.clear();
            l.errors.clear();
            load(l);
            l.hover = hover;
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
        let catalog = builtins::catalog();
        if let Some(a) = &mut self.arranging {
            a.frames = frames;
            a.catalog = catalog;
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
        let Some(a) = self.arranging.take() else { return Task::none() };
        // Whatever a frame shows is what is kept, even if its drop was never seen.
        for f in &a.frames {
            if a.touched.contains(&f.id) && webwidget::read(&f.id).is_some_and(|m| cells(&m) != f.cells) {
                self.save_cells(&f.id, f.cells);
            }
        }
        self.surfaces.remove(&a.overlay);
        window::close(a.overlay)
    }

    /// Saves a widget's place and size (any kind: the web host reads the same file).
    fn save_cells(&mut self, id: &str, c: Cells) {
        if let Some(l) = self.live.get_mut(id) {
            (l.meta.x, l.meta.y, l.meta.w, l.meta.h) = (c.x, c.y, c.w, c.h);
            if webwidget::save(&l.meta).is_ok() {
                l.stamp = stamp_of(id);
            }
        } else if let Some(mut m) = webwidget::read(id) {
            (m.x, m.y, m.w, m.h) = (c.x, c.y, c.w, c.h);
            let _ = webwidget::save(&m);
        }
    }

    fn pointer_drag(&mut self, cursor: (f64, f64)) -> Task<Msg> {
        let Some(d) = &self.drag else { return Task::none() };
        let (dx, dy) = (cursor.0 - d.from.0, cursor.1 - d.from.1);
        let b = self.room();
        let target = match d.zone {
            Zone::Corner => trip::widgetgrid::resized_in(d.start, dx, dy, b.cols as i32, b.bottom_cell),
            _ => trip::widgetgrid::moved_in(d.start, dx, dy, b.cols as i32, b.top_cell, b.bottom_cell),
        };
        let id = d.id.clone();
        let others = self.live.values().filter(|l| l.meta.id != id).map(|l| cells(&l.meta));
        let blocked = others.into_iter().any(|o| o.overlaps(target));
        let Some(l) = self.live.get_mut(&id) else { return Task::none() };
        if blocked || cells(&l.meta) == target {
            return Task::none();
        }
        (l.meta.x, l.meta.y, l.meta.w, l.meta.h) = (target.x, target.y, target.w, target.h);
        let win = l.win;
        self.place(win, target)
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
            if h.arranging.as_ref().is_some_and(|a| a.panel) {
                if let Some(a) = &mut h.arranging {
                    a.panel = false;
                }
            } else {
                return h.leave_arrange();
            }
        }
        Msg::Scroll(dy) => return h.scroll_by(dy),
        Msg::Band(now) => return h.band_frame(now),
        Msg::Hover(id, on) => {
            if let Some(l) = h.live.get_mut(&id) {
                l.hover = on;
            }
        }
        Msg::W(id, w) => return on_widget(h, &id, w),
        Msg::Hit(id, hit) => return on_hit(h, &id, hit),
        Msg::Hide(id) => {
            webwidget::remove(&id);
            return h.sync();
        }
        Msg::DragStart(id, zone) => {
            let Some(cursor) = cursor() else { return Task::none() };
            let Some(l) = h.live.get(&id) else { return Task::none() };
            h.drag = Some(Drag { id, zone, start: cells(&l.meta), from: cursor });
            return Task::done(Msg::LayerChange { id: l.win, layer: Layer::Top });
        }
        Msg::DragPoll => {
            if let Some(c) = cursor() {
                return h.pointer_drag(c);
            }
        }
        Msg::DragEnd => {
            let Some(d) = h.drag.take() else { return Task::none() };
            let c = h.live.get(&d.id).map(|l| cells(&l.meta));
            if let Some(c) = c {
                h.save_cells(&d.id, c);
            }
            let layer = h.layer();
            return h.live.get(&d.id).map_or(Task::none(), |l| Task::done(Msg::LayerChange { id: l.win, layer }));
        }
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
            if let Some(ar) = &mut h.arranging {
                ar.panel = open;
                ar.confirm = None;
            }
        }
        Ar::Scroll(dy) => return h.scroll_by(dy),
        Ar::Drag(i, target) => {
            let Some(ar) = &mut h.arranging else { return Task::none() };
            let busy = ar.frames.iter().enumerate().any(|(j, f)| j != i && f.cells.overlaps(target));
            if !busy && let Some(f) = ar.frames.get_mut(i) {
                f.cells = target;
                if !ar.touched.contains(&f.id) {
                    ar.touched.push(f.id.clone());
                }
            }
        }
        Ar::Drop(i) => {
            let Some(f) = h.arranging.as_ref().and_then(|ar| ar.frames.get(i)).cloned() else { return Task::none() };
            h.save_cells(&f.id, f.cells);
            if let Some(l) = h.live.get(&f.id) {
                return h.place(l.win, f.cells);
            }
        }
        Ar::Hide(i) => {
            if let Some(f) = h.arranging.as_ref().and_then(|ar| ar.frames.get(i)).cloned() {
                webwidget::remove(&f.id);
                return h.sync();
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

/// The pointer's place on the screen, from Hyprland (the strip's own surface moves while dragged).
fn cursor() -> Option<(f64, f64)> {
    let c = hypr::request("j/cursorpos").ok().and_then(|c| crate::shell::cursor_pos(&c))?;
    Some((f64::from(c.0), f64::from(c.1)))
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
        Some((Kind2::Widget, wid)) => h.live.get(wid).map_or_else(|| Space::new().into(), |l| widget_view(h, l, p)),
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
    for f in &a.frames {
        let (x, y, w, hh) = f.cells.px();
        let inner: El<'_, Msg> = match h.live.get(&f.id) {
            Some(l) => card(l, p, false).into(),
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
        layers
            .push(pin(container(inner).width(w as f32).height(hh as f32)).x(x as f32).y((y - h.scroll) as f32).into());
    }
    let frames = canvas(arrange::Program { frames: &a.frames, bounds: h.room(), scroll: h.scroll, p })
        .width(Length::Fill)
        .height(Length::Fill);
    layers.push(frames.into());
    layers.push(arrange::banner(p));
    if a.panel {
        layers.push(arrange::panel(&a.catalog, a.confirm.as_deref(), p));
    }
    El::from(stack(layers)).map(Msg::Ar)
}

/// The widget's card: title, content and the last source errors, in a hairline panel.
fn card<'a>(l: &'a Live, p: &'static Palette, title: bool) -> container::Container<'a, Msg> {
    let wid = l.meta.id.clone();
    let content: El<'a, Msg> = match &l.body {
        Body::Bad(e) => text(format!("This widget cannot run: {e}")).font(ui()).size(12.0).color(chart::BAD).into(),
        Body::Tree(d) => {
            let sc = Scope { data: &l.data, state: &l.state, item: None };
            let w2 = wid.clone();
            render::node(&d.ui, &sc, p).map(move |w| Msg::W(w2.clone(), w))
        }
        Body::Script { out: None } => kit::mono("...", 12.0, p.dim),
        Body::Script { out: Some(Err(e)) } => {
            text(format!("Script error: {e}")).font(ui()).size(12.0).color(chart::BAD).into()
        }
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
    let mut body = column![].spacing(12);
    if title {
        body = body.push(kit::label(&l.meta.title, p));
    }
    body = body.push(content);
    if let Some((name, e)) = l.errors.iter().next() {
        body = body.push(text(format!("{name}: {}", widgetspec::show(e))).font(ui()).size(11.0).color(chart::BAD));
    }
    container(body).padding(16).width(Length::Fill).height(Length::Fill).style(move |_| container::Style {
        background: Some(Background::Color(p.panel)),
        border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    })
}

fn widget_view<'a>(h: &'a Host, l: &'a Live, p: &'static Palette) -> El<'a, Msg> {
    let wid = l.meta.id.clone();
    let card = card(l, p, true);
    let dragging = h.drag.as_ref().is_some_and(|d| d.id == l.meta.id);
    let mut layers: Vec<El<'a, Msg>> = vec![card.into()];
    if (l.hover || dragging) && h.arranging.is_none() {
        let id = l.meta.id.clone();
        let strip = mouse_area(
            container(
                row![
                    text(l.meta.title.caps()).font(label_bold()).size(10.0).color(p.on_signal),
                    Space::new().width(Length::Fill),
                    mouse_area(text("\u{d7}").font(label_bold()).size(14.0).color(p.on_signal))
                        .on_press(Msg::Hide(id.clone())),
                ]
                .align_y(Alignment::Center),
            )
            .padding([0, 8])
            .width(Length::Fill)
            .height(18)
            .style(move |_| container::Style { background: Some(Background::Color(p.signal)), ..Default::default() }),
        )
        .on_press(Msg::DragStart(id.clone(), Zone::Body));
        let grip =
            mouse_area(container(Space::new()).width(14).height(14).style(move |_| container::Style {
                background: Some(Background::Color(p.signal)),
                ..Default::default()
            }))
            .on_press(Msg::DragStart(id, Zone::Corner));
        layers.push(
            column![strip, Space::new().height(Length::Fill), row![Space::new().width(Length::Fill), grip]].into(),
        );
    }
    mouse_area(stack(layers))
        .on_enter(Msg::Hover(wid.clone(), true))
        .on_exit(Msg::Hover(wid, false))
        .on_scroll(|d| Msg::Scroll(-arrange::scroll_px(d)))
        .into()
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
    if h.drag.is_some() {
        subs.push(iced::time::every(Duration::from_millis(16)).map(|_| Msg::DragPoll));
        subs.push(event::listen_with(|e, _, _| match e {
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => Some(Msg::DragEnd),
            _ => None,
        }));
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
