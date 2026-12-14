//! The shell's surfaces and what they show: the bar (the first surface), the dock, and, while
//! open, quick settings with the log under it, or the Tripppin menu, each over a catcher
//! surface that closes them on an outside click.

use super::dictate::{self, Dictation};
use super::launcher::{self, Launcher};
use super::notify::{self, Note};
use super::wm::{self, Ev as WmEv};
use super::wmui;
use super::{assist, desk, dock, hypr, overview, short_date, status, systheme};
use crate::kit::{self, El};
use crate::spring::Spring;
use crate::theme::Caps;
use crate::theme::{self, Mode, Palette, label_bold, label_font, ui};
use iced::futures::{SinkExt, StreamExt};
use iced::widget::{
    Space, button, column, container, image, mouse_area, responsive, row, scrollable, stack, svg, text,
};
use iced::window::Id;
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, Task, event, keyboard, window};
use iced_layershell::build_pattern::daemon;
use iced_layershell::reexport::{Anchor, KeyboardInteractivity, Layer, NewLayerShellSettings};
use iced_layershell::settings::{LayerShellSettings, Settings, StartMode};
use iced_layershell::to_layer_message;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};
use trip::diag;
use trip::timex::{Clock, Local};

const BAR_H: u32 = 40;
const DOCK_W: u32 = 640;
const DOCK_H: u32 = 72;
/// The dock's surface: the keys, a 4 px frame, room below.
const DOCK_SURFACE: (u32, u32) = (DOCK_W + 16, DOCK_H + 12);
const KEY_W: f32 = 64.0;
/// A desktop key in the bar: a square.
const DESK_KEY: f32 = 27.0;

const PANEL_W: f32 = 440.0;
const PANEL_H: u32 = 376;
/// The row POWER opens under the panel.
const POWER_ROW: u32 = 48;
/// Room on the right of a panel for the gap to the screen edge, and the hard shadow.
const GAP: u32 = 8;
const SHADOW: u32 = 10;
const PANEL_TOP: i32 = 48;
/// The slider track's width: panel less the icon, percentage, padding and gaps.
const FADER_W: f32 = PANEL_W - 2.0 - 40.0 - 28.0 - 36.0 - 20.0;
const NOTE_H: f32 = 128.0;
const MENU_W: u32 = 200;
const MENU_ROW: u32 = 36;
const MENU_ITEMS: usize = 6;
/// Between the pinned apps and the other running ones in the dock.
const SEP_W: f32 = 8.0;

/// How long a tick is: the bar's clock, the files it polls and the status all hang off it.
const TICK: std::time::Duration = std::time::Duration::from_secs(2);
const STATUS_EVERY: u32 = 5;
const MINUTE: u32 = 30;
/// Updates are looked for a minute after start, then every six hours.
const UPDATES_EVERY: u32 = 360;

pub fn run() -> anyhow::Result<()> {
    super::notify::serve();
    daemon(Shell::new, || "tripppin-bar".to_string(), update, view)
        .subscription(subscription)
        .theme(|s: &Shell, _| Some(theme::iced_theme_for(s.mode, s.signal)))
        .style(|s: &Shell, _| iced::theme::Style { background_color: Color::TRANSPARENT, text_color: s.p().text })
        .settings(Settings {
            layer_settings: LayerShellSettings {
                anchor: Anchor::Top | Anchor::Left | Anchor::Right,
                layer: Layer::Top,
                exclusive_zone: BAR_H as i32,
                size: Some((0, BAR_H)),
                keyboard_interactivity: KeyboardInteractivity::None,
                start_mode: StartMode::Active,
                ..Default::default()
            },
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Dock,
    /// The widgets: under the windows, or over them while arranging.
    Desk,
    /// Full-screen overlay holding both the outside-click catcher and whichever panel is open.
    Panel,
    /// The dictation pill.
    Dictate,
    /// The desktops overview, full screen.
    Overview,
    /// Shortcut assist: the list of Super combos, shown while Super is held.
    Assist,
    /// The app launcher, full screen.
    Launcher,
    /// The strip of controls on the focused window.
    Ctl,
    /// The orange square a drag shows over the tile it would swap with.
    Drop,
    /// Focus mode's shelf.
    Shelf,
    /// Minimised windows.
    Tray,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Switch {
    Wifi,
    Bluetooth,
    Dark,
    Mic,
    Saver,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PanelKind {
    QuickLog,
    Menu,
    Dock { left: i32 },
    Ws { left: i32 },
}

/// Which panel is open, on a single full-screen overlay surface with its outside-click catcher.
struct Open {
    panel: Id,
    kind: PanelKind,
}

struct Shell {
    mode: Mode,
    signal: usize,
    look_mtime: Option<SystemTime>,
    clock: Clock,
    now: Local,
    unix: i64,
    ticks: u32,

    snap: hypr::Snapshot,
    /// How far the widget host has scrolled the widget screen, and the canvas drawn for it.
    desk_scroll: i32,
    desk_cache: iced::widget::canvas::Cache,
    /// The desk background chosen in Settings → Appearance, and how far its terrain has evolved.
    desk_style: theme::Desk,
    /// How far the topography has evolved, in seconds since the shell started.
    desk_secs: f32,
    desk_t0: Instant,
    desk_frames: (u32, Instant),
    /// The lock screen is up: the desk animation stops.
    locked: bool,
    snap_busy: bool,
    snap_again: bool,
    pins: Vec<dock::Pin>,
    keys: Vec<dock::Key>,
    /// Icon file per window class (lower case), looked up once.
    icons: HashMap<String, Option<PathBuf>>,
    hover: Option<usize>,
    scales: Vec<Spring>,
    /// 0 to 1 as a panel slides out from the bar or the dock.
    panel_in: Spring,

    st: status::Status,
    updates: usize,
    notified: usize,
    /// An automatic update is running (#110).
    auto_busy: bool,
    notes: Vec<Note>,
    tail: notify::Tail,

    surfaces: HashMap<Id, Kind>,
    open: Option<Open>,
    power: bool,
    dict: Dictation,
    dict_id: Option<Id>,

    /// The desktops overview, while it is open: its surface and state.
    ov: Option<(Id, overview::Overview)>,
    /// The app launcher, while it is open.
    apps: Option<(Id, Launcher)>,
    /// Shortcut assist: Super is down and the hold timer runs; its surface and list once shown.
    assist_wait: Option<(Instant, std::time::Duration)>,
    assist: Option<(Id, Vec<assist::Group>, Instant)>,
    /// The dock surface when visible (`None` when hidden in Settings -> Desktop).
    dock_id: Option<Id>,
    /// The dock key whose menu is open.
    dock_menu: Option<usize>,
    /// Window controls, drag, focus mode and the tile limit.
    wm: wm::Wm,
    /// The controls' surface and where it sits (monitor pixels).
    ctl: Option<(Id, (i32, i32))>,
    drop_id: Option<Id>,
    shelf_id: Option<Id>,
    /// The tray's surface and what it was sized for: windows, and the whole list open.
    tray: Option<(Id, (usize, bool))>,
    /// Which apps have a launcher, and when the launcher folders last changed.
    installed: dock::Installed,
    apps_stamp: u64,
    /// The last mode and signal colour the rest of the system was told about.
    applied: (Mode, usize),
    /// Desktop names, shared with the overview.
    ws_names: Vec<String>,
    /// User-added desktops kept visible in the bar even when empty.
    pinned_ws: Vec<i64>,
    /// The desktop key whose menu is open, and the name being typed when it is RENAME.
    ws_menu: Option<i64>,
    ws_rename: Option<(i64, String)>,
    /// A short line under quick settings when a control's command failed.
    qerr: Option<String>,
    /// The fader being dragged and where the pointer last was in each.
    fader_drag: Option<usize>,
    fader_x: [f32; 2],
}

impl Shell {
    fn new() -> (Self, Task<Msg>) {
        crate::settings::ensure_conf();
        let mut clock = Clock::new();
        let now = clock.now();
        let mut tail = notify::Tail::default();
        let mut notes = tail.poll();
        notes.reverse();
        notes.truncate(notify::KEEP);
        let dock_enabled = crate::settings::dock_enabled();
        let dock_id = dock_enabled.then(Id::unique);
        let desk_id = Id::unique();
        let mut surfaces = HashMap::from([(desk_id, Kind::Desk)]);
        if let Some(id) = dock_id {
            surfaces.insert(id, Kind::Dock);
        }
        let signal = theme::load_signal();
        let mut s = Shell {
            mode: Mode::load(),
            signal,
            look_mtime: look_mtime(),
            clock,
            now,
            unix: trip::timex::unix_now(),
            ticks: 0,
            snap: hypr::Snapshot::default(),
            desk_scroll: 0,
            desk_cache: iced::widget::canvas::Cache::new(),
            desk_style: theme::load_desk(),
            desk_secs: 0.0,
            desk_t0: Instant::now(),
            desk_frames: (0, Instant::now()),
            locked: false,
            snap_busy: true,
            snap_again: false,
            pins: dock::load_pins(),
            keys: Vec::new(),
            icons: HashMap::new(),
            hover: None,
            scales: vec![Spring::new(1.0); dock::MAX + 1],
            panel_in: Spring::with(1.0, 0.3, 0.88),
            st: status::Status::default(),
            updates: 0,
            notified: 0,
            auto_busy: false,
            notes,
            tail,
            surfaces,
            open: None,
            power: false,
            dict: Dictation::default(),
            dict_id: None,
            ov: None,
            apps: None,
            assist_wait: None,
            assist: None,
            dock_id,
            dock_menu: None,
            wm: wm::Wm::new(),
            ctl: None,
            drop_id: None,
            shelf_id: None,
            tray: None,
            installed: dock::Installed::scan(),
            apps_stamp: dock::apps_stamp(),
            applied: (Mode::load(), signal),
            ws_names: overview::load_names(),
            pinned_ws: Vec::new(),
            ws_menu: None,
            ws_rename: None,
            qerr: None,
            fader_drag: None,
            fader_x: [0.0; 2],
        };
        s.rebuild_keys();
        let dock = match dock_id {
            None => Task::none(),
            Some(id) => Task::done(Msg::NewLayerShell { settings: dock_settings(), id }),
        };
        let widgets = Task::done(Msg::NewLayerShell {
            settings: NewLayerShellSettings {
                size: Some((0, 0)),
                layer: Layer::Background,
                anchor: Anchor::all(),
                exclusive_zone: Some(-1),
                keyboard_interactivity: KeyboardInteractivity::None,
                namespace: Some("tripppin-desk".into()),
                ..Default::default()
            },
            id: desk_id,
        });
        let snapshot = Task::perform(async { hypr::snapshot() }, Msg::Hypr);
        let windows = Task::perform(async { wm::fetch() }, |f| Msg::Wm(WmEv::Fetched(f.map(Box::new))));
        let st = Task::perform(async { status::read(&status::Status::default(), true) }, Msg::Status);
        // Restore saved brightness/volume/Bluetooth and apply theme/signal at session start.
        let mode = s.mode;
        let theme = Task::perform(async move { systheme::apply(mode) }, |()| Msg::Noop);
        let restore = Task::perform(async { crate::settings::restore_runtime() }, |()| Msg::Noop);
        (s, Task::batch([dock, widgets, snapshot, windows, st, theme, restore]))
    }

    fn p(&self) -> &'static Palette {
        self.mode.palette_for(self.signal)
    }

    /// The dock's keys from the pins and the open windows, with icons for any new class.
    fn rebuild_keys(&mut self) {
        let focused = self.snap.active.as_ref().map_or("", |a| a.0.as_str());
        self.keys = dock::merge(&self.pins, &self.snap.clients, focused, &self.installed);
        for k in self.keys.iter().filter(|k| k.glyph.is_none()) {
            self.icons.entry(k.class.to_lowercase()).or_insert_with(|| {
                let name = dock::icon_name(&k.class, &k.exec).unwrap_or_else(|| k.class.to_lowercase());
                dock::find_icon(&name)
            });
        }
    }

    fn is_panel(k: &Kind) -> bool {
        matches!(k, Kind::Panel)
    }

    fn has_panel(&self) -> bool {
        self.open.is_some() || self.surfaces.values().any(Self::is_panel)
    }

    /// Opens one full-screen overlay layer surface holding both the outside-click catcher and the
    /// active popup panel (`QuickLog`, `Menu`, `Dock`, or `Ws`), so Hyprland cannot split pointer
    /// focus between separate overlay surfaces.
    fn open_overlay_panel(&mut self, kind: PanelKind) -> Task<Msg> {
        let pre = if self.has_panel() { self.close_panel() } else { Task::none() };
        let panel = Id::unique();
        self.surfaces.insert(panel, Kind::Panel);
        self.panel_in.set(0.0);
        self.panel_in.to(1.0);
        self.open = Some(Open { panel, kind });
        diag::log("shell", "PANEL", "open", &format!("id={panel:?} kind={kind:?}"));
        let settings = NewLayerShellSettings {
            size: Some((0, 0)),
            layer: Layer::Overlay,
            anchor: Anchor::all(),
            exclusive_zone: Some(-1),
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            namespace: Some("tripppin-panel".into()),
            ..Default::default()
        };
        pre.chain(Task::done(Msg::NewLayerShell { settings, id: panel }))
    }

    fn open_panel(&mut self, menu: bool) -> Task<Msg> {
        if menu {
            self.open_overlay_panel(PanelKind::Menu)
        } else {
            self.power = false;
            let open = self.open_overlay_panel(PanelKind::QuickLog);
            let prev = self.st.clone();
            Task::batch([open, Task::perform(async move { status::read(&prev, true) }, Msg::Status)])
        }
    }

    fn close_panel(&mut self) -> Task<Msg> {
        self.power = false;
        self.ws_menu = None;
        self.ws_rename = None;
        self.qerr = None;
        let mut ids: Vec<Id> = self.open.take().map_or_else(Vec::new, |o| vec![o.panel]);
        for (&id, k) in &self.surfaces {
            if Self::is_panel(k) && !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Task::none();
        }
        diag::log("shell", "PANEL", "close", &format!("ids={ids:?}"));
        Task::batch(ids.into_iter().map(window::close))
    }

    fn quick_height(&self) -> u32 {
        PANEL_H + if self.power { POWER_ROW } else { 0 }
    }
}

/// How often the contours move: the terrain changes slowly, so a dozen frames a second is smooth.
const DESK_FRAME: std::time::Duration = std::time::Duration::from_micros(1_000_000 / desk::FPS);

impl Shell {
    /// Windows cover the desktop in view: the desk shows nothing and stays still.
    fn desk_covered(&self) -> bool {
        self.snap.clients.iter().any(|c| c.workspace == self.snap.workspace)
    }

    fn desk_animating(&self) -> bool {
        !crate::spring::reduced() && self.desk_style == theme::Desk::Topography && !self.locked && !self.desk_covered()
    }

    /// The look changed: redraw the ground in the new colours.
    fn reload_desk(&mut self) {
        self.desk_style = theme::load_desk();
        self.desk_cache.clear();
    }

    /// Moves the terrain on to where the clock says it is now.
    fn tick_desk(&mut self) {
        self.desk_secs = self.desk_t0.elapsed().as_secs_f32();
        let (n, since) = &mut self.desk_frames;
        *n += 1;
        if since.elapsed().as_secs() >= 10 {
            diag::log("shell", "DESK", "fps", &format!("{:.1}", *n as f32 / since.elapsed().as_secs_f32()));
            *n = 0;
            *since = Instant::now();
        }
    }
}

fn look_mtime() -> Option<SystemTime> {
    std::fs::metadata(trip::paths::config_dir().join("appearance.json")).and_then(|m| m.modified()).ok()
}

fn resolve_spawn_cmd(cmd: &str, exe: Option<&std::path::Path>) -> String {
    match (cmd.strip_prefix("tripppin-desktop"), exe) {
        // Prefer the installed binary at current_exe when it exists; otherwise fall back to PATH.
        (Some(rest), Some(exe)) => {
            let trimmed = exe.display().to_string();
            let path = trimmed.trim_end_matches(" (deleted)");
            if std::path::Path::new(path).exists() { format!("{path}{rest}") } else { cmd.to_string() }
        }
        _ => cmd.to_string(),
    }
}

/// Runs a shell command detached, with `tripppin-desktop` meaning this very program.
fn spawn(cmd: &str) {
    let resolved = resolve_spawn_cmd(cmd, std::env::current_exe().ok().as_deref());
    std::thread::spawn(move || {
        match std::process::Command::new("sh")
            .args(["-c", &resolved])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(mut c) => {
                if let Ok(status) = c.wait()
                    && !status.success()
                {
                    diag::log("shell", "SPAWN", "exit", &format!("{resolved}: {status}"));
                }
            }
            Err(e) => diag::log("shell", "SPAWN", "err", &format!("{resolved}: {e}")),
        }
    });
}

// ---- messages ---------------------------------------------------------------------------

#[to_layer_message(multi)]
#[derive(Debug, Clone)]
enum Msg {
    Tick,
    Frame(Instant),
    Hypr(Option<hypr::Snapshot>),
    HyprEvent,
    Status(status::Status),
    Updates(Option<usize>),
    /// An automatic update finished: what changed, or why it failed. `None`: it wasn't due.
    AutoUpdated(Option<Result<Vec<String>, String>>),
    Noop,
    WindowClosed(Id),
    OpenQuick,
    OpenMenu,
    ClosePanel,
    Hover(Option<usize>),
    DockClick(usize),
    Workspace(i64),
    /// The bar's + key: a new desktop, and go to it.
    WsAdd,
    /// A right-click on a desktop key.
    WsMenu(i64),
    WsAct(WsAct),
    /// A key pressed while a desktop is being renamed.
    WsKey(keyboard::Key, Option<String>),
    /// The launcher folders changed: which apps are installed now.
    Installed(u64, dock::Installed),
    /// A quick settings control finished: `Some` is what went wrong.
    QuickDone(Option<String>),
    /// RESTART or SHUT DOWN: the command, and what to call it if it fails.
    Power(&'static str, &'static str),
    /// Run a command (and close whatever panel is open).
    Run(String),
    Toggle(Switch),
    Bright(u8),
    Volume(u8),
    /// A fader (0 display, 1 sound) was pressed, dragged (x in the bar) or let go.
    FaderPress(usize),
    FaderAt(usize, f32),
    FaderRelease,
    PowerRow,
    DismissNote(Note),
    ClearLog,
    Dict(dictate::Event),
    DictTick(Instant),
    Desk(desk::Msg),
    /// `tripppin-desktop shell --overview` was run: open the overview, or close it.
    OvToggle,
    Ov(overview::Ev),
    /// `tripppin-desktop shell --apps` (or the dock's last key): open the launcher, or close it.
    AppsToggle,
    /// Super went down or up (from Hyprland), the hold elapsed, or something else ended the list.
    AssistDown,
    AssistUp,
    AssistShow,
    AssistHide,
    Apps(launcher::Ev),
    /// A right-click on a dock key.
    DockMenu(usize),
    DockAct(DockAct),
    /// Show or hide the dock live (from Settings -> Desktop and windows).
    DockSet(bool),
    /// Re-read theme mode and signal colour immediately.
    RefreshLook,
    /// The widget host scrolled the widget screen.
    DeskScroll(i32),
    /// Time for the next topography frame.
    DeskFrame,
    Wm(WmEv),
}

fn dock_settings() -> NewLayerShellSettings {
    NewLayerShellSettings {
        size: Some(DOCK_SURFACE),
        layer: Layer::Top,
        anchor: Anchor::Bottom,
        exclusive_zone: Some(DOCK_SURFACE.1 as i32),
        keyboard_interactivity: KeyboardInteractivity::None,
        namespace: Some("tripppin-dock".into()),
        ..Default::default()
    }
}

#[derive(Debug, Clone, Copy)]
enum WsAct {
    Close(i64),
    Rename(i64),
}

#[derive(Debug, Clone, Copy)]
enum DockAct {
    TogglePin(usize),
    Close(usize),
}

/// The overview's messages are handled here; everything else is `update_main`.
fn update(s: &mut Shell, m: Msg) -> Task<Msg> {
    let _span = diag::Span::start("shell", "update", format!("{m:?}").chars().take(64).collect::<String>(), 10);
    match m {
        Msg::Wm(WmEv::HoldStart) => return Task::batch([update(s, Msg::AssistHide), wm_update(s, WmEv::HoldStart)]),
        Msg::Wm(ev) => return wm_update(s, ev),
        Msg::OvToggle => return ov_toggle(s),
        Msg::AppsToggle => return apps_toggle(s),
        Msg::AssistDown => {
            if s.assist.is_none() && s.ov.is_none() && s.apps.is_none() && s.wm.drag.is_none() && s.wm.hold.is_none() {
                s.assist_wait = assist::hold().map(|delay| (Instant::now(), delay));
            }
            return Task::none();
        }
        Msg::AssistUp | Msg::AssistHide => {
            s.assist_wait = None;
            return s.assist.take().map_or_else(Task::none, |(id, ..)| window::close(id));
        }
        Msg::AssistShow => {
            if !s.assist_wait.is_some_and(|(start, delay)| start.elapsed() >= delay) || s.assist.is_some() {
                return Task::none();
            }
            let id = Id::unique();
            s.assist_wait = None;
            s.surfaces.insert(id, Kind::Assist);
            s.assist = Some((id, assist::load(), Instant::now()));
            let settings = NewLayerShellSettings {
                size: Some((0, 0)),
                layer: Layer::Overlay,
                anchor: Anchor::all(),
                exclusive_zone: Some(-1),
                keyboard_interactivity: KeyboardInteractivity::Exclusive,
                namespace: Some("tripppin-assist".into()),
                ..Default::default()
            };
            return Task::done(Msg::NewLayerShell { settings, id });
        }
        Msg::HyprEvent if s.assist_wait.is_some() => {
            s.assist_wait = None;
            return update_main(s, Msg::HyprEvent);
        }
        Msg::HyprEvent if s.assist.as_ref().is_some_and(|a| a.2.elapsed() > std::time::Duration::from_millis(300)) => {
            return Task::batch([update_main(s, Msg::HyprEvent), update(s, Msg::AssistHide)]);
        }
        Msg::Apps(ev) => {
            let Some((id, l)) = &mut s.apps else { return Task::none() };
            let id = *id;
            let moved = matches!(ev, launcher::Ev::Key(_));
            match l.update(ev) {
                launcher::Act::Close => {
                    s.apps = None;
                    return window::close(id);
                }
                launcher::Act::Pinned => {
                    s.pins = dock::load_pins();
                    s.rebuild_keys();
                }
                launcher::Act::None => {}
            }
            if moved && let Some((_, l)) = &s.apps {
                return l.follow().map(Msg::Apps);
            }
            return Task::none();
        }
        Msg::DockMenu(i) => return open_dock_menu(s, i),
        Msg::DockAct(a) => {
            let t = dock_act(s, a);
            return Task::batch([t, s.close_panel()]);
        }
        Msg::DockSet(on) => {
            if on && s.dock_id.is_none() {
                let id = Id::unique();
                s.surfaces.insert(id, Kind::Dock);
                s.dock_id = Some(id);
                return Task::done(Msg::NewLayerShell { settings: dock_settings(), id });
            } else if !on && let Some(id) = s.dock_id.take() {
                s.dock_menu = None;
                return window::close(id);
            }
            return Task::none();
        }
        Msg::DeskScroll(n) => {
            // Handled here only: update_main has no arm for it (falling through crashed the shell, #107).
            if n != s.desk_scroll {
                s.desk_scroll = n;
                s.desk_cache.clear();
            }
            return Task::none();
        }
        Msg::DeskFrame => {
            s.tick_desk();
            return Task::none();
        }
        Msg::RefreshLook => {
            s.look_mtime = look_mtime();
            s.mode = Mode::load();
            s.signal = theme::load_signal();
            s.reload_desk();
            if (s.mode, s.signal) != s.applied {
                s.applied = (s.mode, s.signal);
                let mode = s.mode;
                return Task::perform(async move { systheme::apply(mode) }, |()| Msg::Noop);
            }
            return Task::none();
        }
        Msg::Ov(ev) => {
            let Some((id, o)) = &mut s.ov else { return Task::none() };
            let id = *id;
            if o.update(ev) == overview::Act::Close {
                s.ov = None;
                return window::close(id);
            }
            return Task::none();
        }
        Msg::HyprEvent if s.ov.is_some() => {
            return Task::batch([update_main(s, Msg::HyprEvent), ov_fetch()]);
        }
        _ => {}
    }
    update_main(s, m)
}

fn ov_fetch() -> Task<Msg> {
    Task::perform(async { overview::fetch() }, |d| Msg::Ov(overview::Ev::Data(d)))
}

fn apps_toggle(s: &mut Shell) -> Task<Msg> {
    if let Some((id, _)) = s.apps.take() {
        return window::close(id);
    }
    let mut closing = s.close_panel();
    if let Some((id, _)) = s.ov.take() {
        closing = Task::batch([closing, window::close(id)]);
    }
    let id = Id::unique();
    s.surfaces.insert(id, Kind::Launcher);
    s.apps = Some((id, Launcher::new(s.mode)));
    let settings = NewLayerShellSettings {
        size: Some((0, 0)),
        layer: Layer::Overlay,
        anchor: Anchor::all(),
        exclusive_zone: Some(-1),
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
        namespace: Some("tripppin-apps".into()),
        ..Default::default()
    };
    closing.chain(Task::done(Msg::NewLayerShell { settings, id })).chain(Launcher::load().map(Msg::Apps))
}

/// Where a dock key starts, from the left edge of the keys.
fn key_x(keys: &[dock::Key], i: usize) -> f32 {
    (0..i)
        .map(|j| {
            let sep = j + 1 < keys.len() && keys[j].pinned && !keys[j + 1].pinned;
            KEY_W + if sep { SEP_W } else { 1.0 }
        })
        .sum()
}

fn open_dock_menu(s: &mut Shell, i: usize) -> Task<Msg> {
    if s.has_panel() {
        return s.close_panel();
    }
    if s.keys.get(i).is_none() {
        return Task::none();
    }
    let width = hypr::monitor_width().unwrap_or(1920.0);
    let plate_left = (width - DOCK_SURFACE.0 as f32) / 2.0 + 8.0;
    let left = (plate_left + key_x(&s.keys, i) + KEY_W / 2.0 - MENU_W as f32 / 2.0).max(4.0) as i32;
    s.dock_menu = Some(i);
    s.open_overlay_panel(PanelKind::Dock { left })
}

/// The menu of a desktop key: under the bar, where the pointer is.
fn open_ws_menu(s: &mut Shell, n: i64) -> Task<Msg> {
    if s.has_panel() {
        return s.close_panel();
    }
    let x = hypr::request("j/cursorpos").ok().and_then(|c| super::wm::parse_cursor(&c)).map_or(200.0, |c| c.0);
    let left = (x - MENU_W as f32 / 2.0).max(4.0) as i32;
    s.ws_menu = Some(n);
    s.ws_rename = None;
    s.open_overlay_panel(PanelKind::Ws { left })
}

fn ws_menu(s: &Shell) -> El<'_, Msg> {
    let p = s.p();
    let Some(n) = s.ws_menu else { return Space::new().into() };
    let row_of = |label: String, c: Color, msg: Option<Msg>| -> El<'_, Msg> {
        flat(container(kit::mono(label, 11.0, c)).padding(Padding::from([0.0, 16.0])).center_y(Length::Fill), p, msg)
            .width(Length::Fill)
            .height(MENU_ROW)
            .into()
    };
    let mut all_ws = s.snap.workspaces.clone();
    for &w in &s.pinned_ws {
        if !all_ws.contains(&w) {
            all_ws.push(w);
        }
    }
    if !all_ws.contains(&s.snap.workspace) {
        all_ws.push(s.snap.workspace);
    }
    let only = all_ws.len() <= 1;
    let body = if let Some((_, name)) = &s.ws_rename {
        column![
            row_of(format!("NEW NAME  {name}_"), p.text, None),
            kit::rule(p.line),
            row_of("ENTER SAVES · ESC CANCELS".into(), p.dim, None),
        ]
    } else {
        column![
            row_of(
                if only { "CLOSE DESKTOP (LAST)".into() } else { "CLOSE DESKTOP".to_string() },
                if only { p.dim } else { p.signal },
                (!only).then_some(Msg::WsAct(WsAct::Close(n))),
            ),
            kit::rule(p.line),
            row_of("RENAME".into(), p.text, Some(Msg::WsAct(WsAct::Rename(n)))),
        ]
    };
    container(kit::floating(body, p).width(MENU_W as f32))
        .padding(Padding { right: SHADOW as f32, bottom: SHADOW as f32, ..Padding::ZERO })
        .into()
}

fn dock_act(s: &mut Shell, a: DockAct) -> Task<Msg> {
    match a {
        DockAct::TogglePin(i) => {
            let Some(k) = s.keys.get(i) else { return Task::none() };
            let pin = if k.pinned {
                dock::Pin {
                    name: k.name.clone(),
                    exec: k.exec.clone(),
                    class: k.class.clone(),
                    label: k.label.clone(),
                    glyph: k.glyph.clone(),
                }
            } else {
                // A running app that isn't pinned: its launcher says how to start it again.
                launcher::scan().into_iter().find(|a| a.class.eq_ignore_ascii_case(&k.class)).map_or_else(
                    || dock::Pin {
                        name: k.name.clone(),
                        exec: k.class.to_lowercase(),
                        class: k.class.clone(),
                        label: k.label.clone(),
                        glyph: None,
                    },
                    |a| a.pin(),
                )
            };
            dock::toggle_pin(pin);
            s.pins = dock::load_pins();
            s.rebuild_keys();
        }
        DockAct::Close(i) => {
            if let Some(k) = s.keys.get(i) {
                let class = k.class.clone();
                std::thread::spawn(move || hypr::dispatch(&format!("closewindow class:^({class})$")));
            }
        }
    }
    Task::none()
}

fn ov_toggle(s: &mut Shell) -> Task<Msg> {
    if let Some((_, o)) = &mut s.ov {
        // Leaves (or comes back, mid-flight); the last frame closes the surface.
        o.toggle();
        return Task::none();
    }
    let mut closing = s.close_panel();
    if let Some((id, _)) = s.apps.take() {
        closing = Task::batch([closing, window::close(id)]);
    }
    let id = Id::unique();
    s.surfaces.insert(id, Kind::Overview);
    s.ov = Some((id, overview::Overview::new(s.mode)));
    let settings = NewLayerShellSettings {
        size: Some((0, 0)),
        layer: Layer::Overlay,
        anchor: Anchor::all(),
        exclusive_zone: Some(-1),
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
        namespace: Some("tripppin-overview".into()),
        ..Default::default()
    };
    closing.chain(Task::done(Msg::NewLayerShell { settings, id })).chain(ov_fetch())
}

fn update_main(s: &mut Shell, m: Msg) -> Task<Msg> {
    match m {
        Msg::Tick => return tick(s),
        Msg::Dict(e) => {
            s.dict.on(e, Instant::now());
            return dict_sync(s);
        }
        Msg::DictTick(now) => {
            s.dict.tick(now);
            return dict_sync(s);
        }
        Msg::Frame(now) => {
            for sp in &mut s.scales {
                sp.tick(now);
            }
            s.dict.spring.tick(now);
            s.wm.reveal.tick(now);
            s.panel_in.tick(now);
            return Task::batch([dict_sync(s), wm_sync(s)]);
        }
        Msg::Hypr(snap) => {
            if let Some(snap) = snap {
                s.snap = snap;
            }
            s.rebuild_keys();
            s.snap_busy = false;
            // The dot lattice depends only on the palette, size and scroll, which clear the cache
            // themselves; clearing it on every Hyprland event re-drew ~12k dots on the CPU (#126).
            if std::mem::take(&mut s.snap_again) {
                s.snap_busy = true;
                return Task::perform(async { hypr::snapshot() }, Msg::Hypr);
            }
        }
        Msg::HyprEvent => {
            if s.snap_busy {
                s.snap_again = true;
            } else {
                s.snap_busy = true;
                return Task::perform(async { hypr::snapshot() }, Msg::Hypr);
            }
        }
        Msg::Status(st) => s.st = st,
        Msg::AutoUpdated(r) => {
            s.auto_busy = false;
            let Some(r) = r else { return Task::none() };
            let (body, tone) = match &r {
                Ok(changed) => (trip::autoupdate::summary(changed), "spark"),
                Err(e) => (format!("The automatic update didn't finish: {e}. It tries again later."), "signal"),
            };
            if r.as_ref().is_ok_and(|c| c.is_empty()) {
                return Task::none();
            }
            if r.as_ref().is_ok_and(|c| trip::autoupdate::changes_need_restart(c)) {
                notify::append(&notify::restart_note(s.unix));
            }
            notify::append(&Note {
                t: s.unix,
                src: "SYSTEM · UPDATES".into(),
                body,
                action: Some("OPEN UPDATES".into()),
                cmd: Some("tripppin-desktop settings updates".into()),
                tone: Some(tone.into()),
            });
            s.notified = 0;
            return Task::perform(async { status::check_updates() }, Msg::Updates);
        }
        Msg::Updates(n) => {
            if let Some(n) = n {
                s.updates = n;
                if n > 0 && n != s.notified {
                    s.notified = n;
                    notify::append_unique(&Note {
                        t: s.unix,
                        src: "SYSTEM · UPDATES".into(),
                        body: format!("{n} package{} can be updated.", if n == 1 { "" } else { "s" }),
                        action: Some("OPEN UPDATES".into()),
                        cmd: Some("tripppin-desktop settings updates".into()),
                        tone: Some("signal".into()),
                    });
                }
            }
        }
        Msg::WindowClosed(id) => {
            diag::trace("shell", "window_closed", &format!("id={id:?}"));
            s.surfaces.remove(&id);
            if s.drop_id == Some(id) {
                s.drop_id = None;
                s.wm.drag = None;
            }
            if s.dict_id == Some(id) {
                s.dict_id = None;
            }
            if s.dock_id == Some(id) {
                s.dock_id = None;
            }
            if s.assist.as_ref().is_some_and(|a| a.0 == id) {
                s.assist = None;
            }
            if s.open.as_ref().is_some_and(|o| o.panel == id) {
                s.open = None;
            }
        }
        Msg::OpenQuick | Msg::OpenMenu => {
            if !s.has_panel() {
                return s.open_panel(matches!(m, Msg::OpenMenu));
            }
            return s.close_panel();
        }
        Msg::ClosePanel => return s.close_panel(),
        Msg::Hover(h) => {
            if let Some(old) = s.hover {
                s.scales[old].to(1.0);
            }
            if let Some(i) = h {
                s.scales[i].to(1.14);
            }
            s.hover = h;
        }
        Msg::DockClick(i) => {
            if i >= s.keys.len() {
                return apps_toggle(s);
            }
            let Some(k) = s.keys.get(i) else { return Task::none() };
            if k.minimised
                && let Some(w) = s.wm.minimised().into_iter().find(|w| w.class.eq_ignore_ascii_case(&k.class))
            {
                let a = w.addr.clone();
                return wm_update(s, WmEv::Restore(a));
            }
            let (class, exec) = (k.class.clone(), k.exec.clone());
            // A little press: shrink, then spring back.
            s.scales[i].value = 0.82;
            s.scales[i].to(if s.hover == Some(i) { 1.14 } else { 1.0 });
            // Its window if it is open (on whichever desktop: the view follows), else start it.
            std::thread::spawn(move || hypr::open_or_focus(&exec, &class));
        }
        Msg::Workspace(n) => {
            std::thread::spawn(move || hypr::dispatch(&format!("workspace {n}")));
        }
        Msg::WsAdd => {
            let cur = s.snap.workspace;
            let n = cur.max(s.snap.workspaces.iter().chain(&s.pinned_ws).copied().max().unwrap_or(0)).saturating_add(1);
            diag::log("shell", "WS", "add", &format!("cur={cur} new={n}"));
            if !s.pinned_ws.contains(&cur) {
                s.pinned_ws.push(cur);
            }
            if !s.pinned_ws.contains(&n) {
                s.pinned_ws.push(n);
            }
            std::thread::spawn(move || {
                let _ = hypr::request(&format!("keyword workspace {cur},persistent:true"));
                let _ = hypr::request(&format!("keyword workspace {n},persistent:true"));
                hypr::dispatch(&format!("workspace {n}"));
            });
        }
        Msg::WsMenu(n) => return open_ws_menu(s, n),
        Msg::WsAct(WsAct::Close(n)) => {
            s.pinned_ws.retain(|&w| w != n);
            let mut ids = s.snap.workspaces.clone();
            for &w in &s.pinned_ws {
                if !ids.contains(&w) {
                    ids.push(w);
                }
            }
            ids.sort_unstable();
            let to = ids.iter().rev().find(|i| **i < n).or_else(|| ids.iter().find(|i| **i > n)).copied().unwrap_or(1);
            let mut cmds: Vec<String> =
                s.wm.f
                    .wins
                    .iter()
                    .filter(|w| w.ws == n)
                    .map(|w| format!("movetoworkspacesilent {to},address:{}", w.addr))
                    .collect();
            if s.snap.workspace == n {
                cmds.push(format!("workspace {to}"));
            }
            std::thread::spawn(move || {
                let _ = hypr::request(&format!("keyword workspace {n},persistent:false"));
            });
            return Task::batch([wm_run(cmds), s.close_panel()]);
        }
        Msg::WsAct(WsAct::Rename(n)) => {
            s.ws_rename = Some((n, String::new()));
        }
        Msg::WsKey(key, text) => {
            use keyboard::key::Named;
            let Some((n, name)) = &mut s.ws_rename else { return Task::none() };
            match key.as_ref() {
                keyboard::Key::Named(Named::Enter) => {
                    if name.trim().is_empty() {
                        return s.close_panel();
                    }
                    let n = *n;
                    let i = (n - 1).max(0) as usize;
                    let have = s.ws_names.len();
                    if have <= i {
                        s.ws_names.extend((have..=i).map(|j| overview::name_of(&[], j as i64 + 1)));
                    }
                    s.ws_names[i] = name.trim().caps();
                    overview::save_names(&s.ws_names);
                    return s.close_panel();
                }
                keyboard::Key::Named(Named::Backspace) => {
                    name.pop();
                }
                keyboard::Key::Named(Named::Escape) => {}
                _ => {
                    if let Some(t) = text {
                        name.extend(t.chars().filter(|c| !c.is_control()));
                        *name = name.chars().take(16).collect();
                    }
                }
            }
        }
        Msg::Installed(stamp, inst) => {
            s.apps_stamp = stamp;
            if inst != s.installed {
                s.installed = inst;
                s.rebuild_keys();
            }
        }
        Msg::QuickDone(err) => s.qerr = err,
        Msg::Power(cmd, name) => {
            return Task::perform(
                async move {
                    let ok = std::process::Command::new("sh")
                        .args(["-c", cmd])
                        .stdin(std::process::Stdio::null())
                        .output()
                        .is_ok_and(|o| o.status.success());
                    (!ok).then(|| format!("{name} WAS REFUSED (NEEDS ADMIN RIGHTS)"))
                },
                Msg::QuickDone,
            );
        }
        Msg::Run(cmd) => {
            diag::log("shell", "RUN", "spawn", &cmd);
            spawn(&cmd);
            return s.close_panel();
        }
        Msg::Toggle(sw) => return toggle(s, sw),
        Msg::Bright(p) => {
            s.st.bright = Some(p);
            crate::settings::save_brightness(p);
            return Task::perform(
                async move { (!trip::sysx::set_brightness(p)).then(|| "BRIGHTNESS: brightnessctl FAILED".to_string()) },
                Msg::QuickDone,
            );
        }
        Msg::FaderAt(k, x) => {
            s.fader_x[k.min(1)] = x;
            if s.fader_drag != Some(k) {
                return Task::none();
            }
            return fader_set(s, k);
        }
        Msg::FaderPress(k) => {
            s.fader_drag = Some(k);
            return fader_set(s, k);
        }
        Msg::FaderRelease => s.fader_drag = None,
        Msg::Volume(p) => {
            s.st.vol = Some((p, false));
            crate::settings::save_volume(Some(p), Some(false));
            return Task::perform(
                async move {
                    trip::sysx::set_mute(false);
                    let ok = trip::sysx::set_volume(p);
                    (!ok).then(|| "SOUND: wpctl FAILED".to_string())
                },
                Msg::QuickDone,
            );
        }
        Msg::PowerRow => {
            s.power = !s.power;
        }
        Msg::DismissNote(note) => {
            if let Some(i) = s.notes.iter().position(|n| n == &note)
                && notify::dismiss(&note)
            {
                s.notes.remove(i);
            }
        }
        Msg::ClearLog => {
            diag::log("shell", "LOG", "clear", "");
            notify::clear();
            s.notes.clear();
            s.tail = notify::Tail::default();
        }
        Msg::Desk(desk::Msg::Edit) => {
            spawn(super::ARRANGE_CMD);
            return Task::none();
        }
        Msg::Desk(desk::Msg::Ask) => {
            spawn("tripppin-desktop ask --quick");
            return Task::none();
        }
        Msg::Desk(desk::Msg::Add) => {
            spawn("tripppin-desktop ask --widget");
            return Task::none();
        }
        Msg::Desk(desk::Msg::Scroll(dy)) => {
            // The widget host owns the scroll offset; the wheel here is over bare desktop.
            if dy != 0 {
                std::thread::spawn(move || super::signal_widgets(&format!("scroll {dy}")));
            }
            return Task::none();
        }
        Msg::Noop => {}
        // Everything else is handled in `update`; a message that slips through is logged, never fatal.
        other => diag::log("shell", "UPDATE", "unhandled", &format!("{other:?}").chars().take(64).collect::<String>()),
    }
    Task::none()
}

/// Applies the pointer's place in fader `k`: 0 is display, 1 is sound.
fn fader_set(s: &mut Shell, k: usize) -> Task<Msg> {
    let pct = (s.fader_x[k.min(1)] / FADER_W * 100.0).round().clamp(0.0, 100.0) as u8;
    update_main(s, if k == 0 { Msg::Bright(pct.max(1)) } else { Msg::Volume(pct) })
}

fn tick(s: &mut Shell) -> Task<Msg> {
    let _span = diag::Span::start("shell", "tick", "", 15);
    s.ticks = s.ticks.wrapping_add(1);
    s.now = s.clock.now();
    s.unix = trip::timex::unix_now();
    let mut tasks = vec![];

    let m = look_mtime();
    if m != s.look_mtime {
        s.look_mtime = m;
        s.mode = Mode::load();
        s.signal = theme::load_signal();
        s.reload_desk();
    }
    s.locked = crate::lock::is_locked();
    // Light, dark, or signal colour, whoever changed it: the rest of the system follows.
    if (s.mode, s.signal) != s.applied {
        s.applied = (s.mode, s.signal);
        let mode = s.mode;
        diag::log("shell", "THEME", "apply", &format!("mode={mode:?} signal={}", s.signal));
        tasks.push(Task::perform(async move { systheme::apply(mode) }, |()| Msg::Noop));
    }
    s.ws_names = overview::load_names();
    let stamp = dock::apps_stamp();
    if stamp != s.apps_stamp {
        tasks.push(Task::perform(async move { (stamp, dock::Installed::scan()) }, |(a, i)| Msg::Installed(a, i)));
    }

    let new = s.tail.poll();
    if !new.is_empty() {
        for n in new {
            s.notes.insert(0, n);
        }
        s.notes.truncate(notify::KEEP);
    }

    if s.ticks.is_multiple_of(STATUS_EVERY) {
        tasks.push(Task::done(Msg::HyprEvent));
        let prev = s.st.clone();
        tasks.push(Task::perform(async move { status::read(&prev, false) }, Msg::Status));
    }
    let minutes = s.ticks / MINUTE;
    if s.ticks.is_multiple_of(MINUTE) && (minutes == 1 || minutes.is_multiple_of(UPDATES_EVERY)) {
        tasks.push(Task::perform(async { status::check_updates() }, Msg::Updates));
    }
    // Automatic updates: looked at every half hour after the first ten minutes; they run at
    // most once a day, on AC power and online, and never restart the computer.
    if s.ticks.is_multiple_of(MINUTE) && minutes >= 10 && minutes.is_multiple_of(30) && !s.auto_busy {
        s.auto_busy = true;
        let now = s.unix;
        tasks.push(
            crate::settings::ui::work(move || trip::autoupdate::should_run(now).then(|| trip::autoupdate::run(now)))
                .map(Msg::AutoUpdated),
        );
    }
    Task::batch(tasks)
}

fn toggle(s: &mut Shell, sw: Switch) -> Task<Msg> {
    diag::log("shell", "QUICK", "toggle", &format!("{sw:?}"));
    let mut prev = s.st.clone();
    match sw {
        Switch::Dark => {
            s.mode = if s.mode == Mode::Dark { Mode::Light } else { Mode::Dark };
            s.desk_cache.clear();
            let mode = s.mode;
            s.applied = (mode, s.signal);
            return Task::perform(
                async move {
                    status::set_mode(mode);
                    super::overview::signal("tripppin-widgets", "look");
                    systheme::apply(mode);
                },
                |()| Msg::Noop,
            );
        }
        Switch::Wifi => {
            s.st.wifi_on = !s.st.wifi_on;
            prev.wifi_on = s.st.wifi_on;
        }
        Switch::Bluetooth => {
            s.st.bt_on = !s.st.bt_on;
            prev.bt_on = s.st.bt_on;
        }
        Switch::Mic => {
            s.st.mic_muted = !s.st.mic_muted;
            prev.mic_muted = s.st.mic_muted;
        }
        Switch::Saver => {
            s.st.saver = !s.st.saver;
            prev.saver = s.st.saver;
        }
    }
    let want = s.st.clone();
    let label = match sw {
        Switch::Wifi => "WI-FI (IS THE ADAPTER THERE?)",
        Switch::Bluetooth => "BLUETOOTH",
        Switch::Mic => "MIC",
        Switch::Saver => "SAVER (NEEDS POWER-PROFILES)",
        Switch::Dark => "DARK",
    };
    Task::perform(
        async move {
            let ok = match sw {
                Switch::Wifi => status::set_wifi(want.wifi_on),
                Switch::Bluetooth => {
                    let ok = status::set_bluetooth(want.bt_on);
                    if ok {
                        crate::settings::save_bluetooth(want.bt_on);
                    }
                    ok
                }
                Switch::Mic => status::set_mic_mute(want.mic_muted),
                Switch::Saver => status::set_saver(want.saver),
                Switch::Dark => true,
            };
            (!ok).then(|| format!("{label}: COULD NOT CHANGE IT"))
        },
        Msg::QuickDone,
    )
    .chain(Task::perform(async move { status::read(&prev, true) }, Msg::Status))
}

// ---- subscriptions ----------------------------------------------------------------------

fn subscription(s: &Shell) -> Subscription<Msg> {
    let mut subs = vec![
        iced::time::every(TICK).map(|_| Msg::Tick),
        Subscription::run(hypr_events),
        window::close_events().map(Msg::WindowClosed),
        Subscription::run(wm_events),
        Subscription::run(|| {
            iced::futures::StreamExt::map(overview::requests("tripppin-shell"), |line| match line.as_str() {
                l if l.starts_with("grip ") => Msg::Wm(WmEv::Native(l[5..].trim().parse().unwrap_or(0), wm::Act::Grip)),
                l if l.starts_with("minimise ") => {
                    Msg::Wm(WmEv::Native(l[9..].trim().parse().unwrap_or(0), wm::Act::Minimise))
                }
                l if l.starts_with("zoom ") => {
                    Msg::Wm(WmEv::Native(l[5..].trim().parse().unwrap_or(0), wm::Act::Maximise))
                }
                l if l.starts_with("drop ") => Msg::Wm(WmEv::NativeDrop(l[5..].trim().parse().unwrap_or(0))),
                "apps" => Msg::AppsToggle,
                "focus" => Msg::Wm(WmEv::FocusToggle),
                "dock-on" => Msg::DockSet(true),
                "dock-off" => Msg::DockSet(false),
                "look" => Msg::RefreshLook,
                l if l.starts_with("desk-scroll ") => Msg::DeskScroll(l[12..].trim().parse().unwrap_or(0)),
                "assist-down" => Msg::AssistDown,
                "mdrag-down" => Msg::Wm(WmEv::HoldStart),
                "mdrag-up" => Msg::Wm(WmEv::HoldEnd),
                "assist-up" => Msg::AssistUp,
                _ => Msg::OvToggle,
            })
        }),
    ];
    if s.desk_animating() {
        subs.push(iced::time::every(DESK_FRAME).map(|_| Msg::DeskFrame));
    }
    if let Some((_, delay)) = s.assist_wait {
        subs.push(iced::time::every(delay).map(|_| Msg::AssistShow));
    }
    if s.assist.is_some() {
        // Release bindings can be lost on a seat change or a missed IPC event.
        subs.push(iced::time::every(std::time::Duration::from_secs(12)).map(|_| Msg::AssistHide));
    }
    if s.assist.is_some() || s.assist_wait.is_some() {
        subs.push(event::listen_with(|e, _, _| match e {
            iced::Event::Keyboard(keyboard::Event::KeyReleased {
                key: keyboard::Key::Named(keyboard::key::Named::Super | keyboard::key::Named::Meta),
                ..
            })
            | iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => Some(Msg::AssistHide),
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, repeat: false, .. })
                if !matches!(key, keyboard::Key::Named(keyboard::key::Named::Super | keyboard::key::Named::Meta)) =>
            {
                Some(Msg::AssistHide)
            }
            _ => None,
        }));
    }
    if let Some((_, o)) = &s.ov {
        subs.push(overview::subscription(o, true).map(Msg::Ov));
    }
    if let Some((_, l)) = &s.apps {
        subs.push(launcher::subscription(l, true).map(Msg::Apps));
    }
    if s.scales.iter().any(Spring::moving) || s.dict.spring.moving() || s.wm.reveal.moving() || s.panel_in.moving() {
        subs.push(window::frames().map(Msg::Frame));
    }
    subs.push(Subscription::run(dictate_events));
    if s.wm.polling() {
        subs.push(iced::time::every(s.wm.poll_every()).map(|_| Msg::Wm(WmEv::Poll)));
    }
    if s.wm.drag.is_some() {
        subs.push(event::listen_with(|e, _, _| match e {
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                Some(Msg::Wm(WmEv::DragEnd))
            }
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => Some(Msg::Wm(WmEv::Cancel)),
            _ => None,
        }));
    } else if s.wm.shelf_visible() {
        subs.push(event::listen_with(|e, _, _| match e {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => Some(Msg::Wm(WmEv::FocusToggle)),
            _ => None,
        }));
    }
    if s.dict.active() {
        subs.push(iced::time::every(std::time::Duration::from_millis(100)).map(Msg::DictTick));
    }
    if s.ws_rename.is_some() {
        subs.push(event::listen_with(|e, _, _| match e {
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, text, modifiers, .. })
                if !modifiers.control() && !modifiers.logo() && !modifiers.alt() =>
            {
                Some(Msg::WsKey(key, text.map(|t| t.to_string())))
            }
            _ => None,
        }));
    }
    if s.has_panel() {
        subs.push(event::listen_with(|e, _, _| match e {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => Some(Msg::ClosePanel),
            _ => None,
        }));
    }
    Subscription::batch(subs)
}

/// Dictation pills from `trip dictate`, as a stream: a thread owns the socket.
fn dictate_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(32, async |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<dictate::Event>();
        std::thread::spawn(move || dictate::listen(move |e| tx.unbounded_send(e).is_ok()));
        while let Some(e) = rx.next().await {
            if out.send(Msg::Dict(e)).await.is_err() {
                break;
            }
        }
    })
}

/// Opens the dictation pill's surface when there is something to show, closes it when it has
/// slid away.
fn dict_sync(s: &mut Shell) -> Task<Msg> {
    match (s.dict.active(), s.dict_id) {
        (true, None) => {
            let id = Id::unique();
            s.dict_id = Some(id);
            s.surfaces.insert(id, Kind::Dictate);
            Task::done(Msg::NewLayerShell {
                settings: NewLayerShellSettings {
                    size: Some(dictate::SURFACE),
                    layer: Layer::Overlay,
                    anchor: Anchor::Bottom,
                    exclusive_zone: Some(-1),
                    margin: Some((0, 0, 124, 0)),
                    keyboard_interactivity: KeyboardInteractivity::None,
                    namespace: Some("tripppin-dictate".into()),
                    ..Default::default()
                },
                id,
            })
        }
        (false, Some(id)) => {
            s.dict_id = None;
            window::close(id)
        }
        _ => Task::none(),
    }
}

/// Hyprland's events, as a stream: a thread reads the socket, this forwards what matters.
fn hypr_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(8, async |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<()>();
        std::thread::spawn(move || hypr::listen(|| tx.unbounded_send(()).is_ok()));
        while rx.next().await.is_some() {
            if out.send(Msg::HyprEvent).await.is_err() {
                break;
            }
        }
    })
}

// ---- window management ----------------------------------------------------------------------

/// Hyprland's raw events, as a stream, for the window controls, focus mode and tile limit.
fn wm_events() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(32, async |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<String>();
        std::thread::spawn(move || {
            hypr::listen_lines(|l| !wm::interesting(l) || tx.unbounded_send(l.to_string()).is_ok());
        });
        while let Some(l) = rx.next().await {
            if out.send(Msg::Wm(WmEv::Line(l))).await.is_err() {
                break;
            }
        }
    })
}

/// Runs Hyprland commands off the UI thread.
fn wm_run(cmds: Vec<String>) -> Task<Msg> {
    Task::perform(async move { wm::dispatch_all(&cmds) }, |()| Msg::Wm(WmEv::Noop))
}

fn wm_fetch(s: &mut Shell) -> Task<Msg> {
    if s.wm.fetch_busy {
        s.wm.fetch_again = true;
        return Task::none();
    }
    s.wm.fetch_busy = true;
    Task::perform(async { wm::fetch() }, |f| Msg::Wm(WmEv::Fetched(f.map(Box::new))))
}

fn ensure_icon(s: &mut Shell, class: &str) {
    s.icons.entry(class.to_lowercase()).or_insert_with(|| {
        let name = dock::icon_name(class, "").unwrap_or_else(|| class.to_lowercase());
        dock::find_icon(&name)
    });
}

fn wm_update(s: &mut Shell, ev: WmEv) -> Task<Msg> {
    let now = Instant::now();
    match ev {
        WmEv::Line(l) => {
            let name = l.split(">>").next().unwrap_or_default();
            let mut tasks = Vec::new();
            match name {
                "openwindow" => {
                    let a = wm::event_args(&l, 4);
                    if let [address, ws, ..] = a.as_slice() {
                        let address = wm::addr(address);
                        // On a desktop in focus mode a new window takes the focus; anywhere
                        // else the tile limit decides where it opens.
                        let in_focus = s.wm.focus.as_ref().is_some_and(|f| ws.parse::<i64>().ok() == Some(f.ws));
                        if in_focus {
                            if let Some(f) = &mut s.wm.focus
                                && let Some(old) = f.adopt(&address)
                            {
                                tasks.push(wm_run(f.adopt_cmds(&old)));
                            }
                        } else {
                            tasks.push(Task::perform(async move { wm::enforce_limit(&address) }, |r| {
                                Msg::Wm(WmEv::Full(r))
                            }));
                        }
                    }
                }
                "closewindow" => {
                    let address = wm::addr(&wm::event_args(&l, 1).concat());
                    s.wm.from_ws.remove(&address);
                    if let Some(f) = &mut s.wm.focus {
                        match f.closed(&address) {
                            wm::Closed::Nothing => {}
                            wm::Closed::Promote(_) => tasks.push(wm_run(f.promote_cmds())),
                            wm::Closed::Leave => s.wm.focus = None,
                        }
                    }
                }
                _ => {}
            }
            tasks.push(wm_fetch(s));
            Task::batch(tasks)
        }
        WmEv::Fetched(f) => {
            s.wm.fetch_busy = false;
            if let Some(f) = f {
                s.wm.apply(*f, now);
                let classes: Vec<String> =
                    s.wm.shelf().iter().chain(s.wm.minimised().iter()).map(|w| w.class.clone()).collect();
                for c in classes {
                    ensure_icon(s, &c);
                }
            }
            let again = std::mem::take(&mut s.wm.fetch_again);
            Task::batch([wm_sync(s), if again { wm_fetch(s) } else { Task::none() }])
        }
        WmEv::HoldStart => {
            s.wm.hold = Some(wm::Hold { started: Some(now), ..Default::default() });
            // Hyprland's own bind catches a release with Super still down; this one, only
            // while the drag lasts, catches it after Super is let go.
            let up = std::env::current_exe().map_or("tripppin-desktop".into(), |p| p.display().to_string());
            let bind = format!("keyword bindrn , mouse:272, exec, {up} shell --mdrag up");
            Task::perform(async move { hypr::request(&bind).ok() }, |_| Msg::Wm(WmEv::Poll))
        }
        WmEv::HoldEnd => {
            if s.wm.hold.take().is_none() {
                return Task::none();
            }
            Task::perform(async { hypr::request("keyword unbind , mouse:272").ok() }, |_| Msg::Wm(WmEv::Noop))
        }
        WmEv::Poll => {
            if s.wm.drag.as_ref().is_some_and(|d| d.started.elapsed() > std::time::Duration::from_secs(30)) {
                return wm_update(s, WmEv::Cancel);
            }
            if s.wm
                .hold
                .as_ref()
                .and_then(|h| h.started)
                .is_some_and(|t| t.elapsed() > std::time::Duration::from_secs(60))
            {
                // A release we never heard of: stop watching.
                return wm_update(s, WmEv::HoldEnd);
            }
            if s.wm.poll_busy {
                return Task::none();
            }
            s.wm.poll_busy = true;
            let (last, full) = (s.wm.cursor, s.wm.poll_full());
            if s.wm.drag.is_some() {
                return Task::perform(async { wm::cursor().map(|c| (c, None)) }, |p| Msg::Wm(WmEv::Pointer(p)));
            }
            Task::perform(async move { wm::poll(last, full) }, |p| Msg::Wm(WmEv::Pointer(p)))
        }
        WmEv::Pointer(p) => {
            s.wm.poll_busy = false;
            let mut run = Task::none();
            if let Some((c, geo)) = p {
                s.wm.pointer(c, geo, now);
                let cmds = std::mem::take(&mut s.wm.pending);
                if !cmds.is_empty() {
                    run = wm_run(cmds);
                }
            }
            Task::batch([run, wm_sync(s)])
        }
        WmEv::Hover(h) => {
            s.wm.hover = h;
            Task::none()
        }
        WmEv::NativeDrop(pid) => {
            if pid != 0 && s.wm.drag.as_ref().and_then(|d| s.wm.win(&d.src)).is_some_and(|w| w.pid == pid) {
                return wm_update(s, WmEv::DragEnd);
            }
            Task::none()
        }
        WmEv::Press(act) | WmEv::Native(_, act) => {
            let source = match ev {
                WmEv::Native(pid, _) => {
                    s.wm.f.wins.iter().find(|w| pid != 0 && w.pid == pid && w.ws == s.wm.f.ws && wm::framed(w))
                }
                _ => s.wm.cand_win(),
            };
            let Some(w) = source.cloned() else { return Task::none() };
            let focus = format!("focuswindow address:{}", w.addr);
            match act {
                wm::Act::Minimise => {
                    s.wm.from_ws.insert(w.addr.clone(), w.ws);
                    wm_run(vec![format!("movetoworkspacesilent {},address:{}", wm::MINIMISED, w.addr)])
                }
                wm::Act::Focus => wm_update(s, WmEv::FocusToggle),
                wm::Act::Maximise => wm_run(vec![focus, wm::maximise_cmd(&w)]),
                wm::Act::Close => wm_run(vec![format!("closewindow address:{}", w.addr)]),
                wm::Act::Grip => {
                    if s.wm.drag.is_some() || s.drop_id.is_some() {
                        return Task::none();
                    }
                    s.wm.drag = Some(wm::Drag::new(w.addr, s.wm.f.ws));
                    let id = Id::unique();
                    s.drop_id = Some(id);
                    s.surfaces.insert(id, Kind::Drop);
                    Task::done(Msg::NewLayerShell {
                        settings: NewLayerShellSettings {
                            size: Some((0, 0)),
                            layer: Layer::Overlay,
                            anchor: Anchor::all(),
                            exclusive_zone: Some(-1),
                            keyboard_interactivity: KeyboardInteractivity::Exclusive,
                            namespace: Some("tripppin-drop".into()),
                            ..Default::default()
                        },
                        id,
                    })
                }
            }
        }
        WmEv::Double => match s.wm.cand_win().cloned() {
            Some(w) => wm_run(vec![format!("focuswindow address:{}", w.addr), wm::maximise_cmd(&w)]),
            None => Task::none(),
        },
        WmEv::DragEnd | WmEv::Cancel => {
            let Some(d) = s.wm.drag.take() else { return Task::none() };
            let close = s.drop_id.take().map_or_else(Task::none, window::close);
            let end = matches!(ev, WmEv::DragEnd);
            let cmds = if end && d.edge != 0 && d.switched {
                // It already went there while held: drop it where it is.
                vec![format!("focuswindow address:{}", d.src)]
            } else if end {
                match d.target {
                    Some(t) if s.wm.win(&t).is_some_and(|w| w.ws == s.wm.f.ws) => {
                        wm::drop_cmds(&d.src, &t, d.zone, s.wm.f.ws)
                    }
                    _ => vec![format!("focuswindow address:{}", d.src)],
                }
            } else if d.from_ws != s.wm.f.ws {
                wm::edge_cmds(&d.src, d.from_ws)
            } else {
                Vec::new()
            };
            Task::batch([close, wm_run(cmds)])
        }
        WmEv::FocusToggle => {
            if let Some(f) = s.wm.focus.take() {
                return Task::batch([wm_run(f.leave_cmds()), wm_sync(s)]);
            }
            let Some(a) = s.wm.active_win().cloned() else { return Task::none() };
            if a.ws <= 0 {
                return Task::none();
            }
            // Alone on its desktop there is nothing to shelve: the window takes the whole
            // screen instead (and the key gives it back), so the key never does nothing.
            if s.wm.f.wins.iter().filter(|w| w.ws == a.ws).count() < 2 {
                return wm_run(vec![wm::maximise_cmd(&a)]);
            }
            let f = wm::Focus::enter(a.ws, &a.addr, &s.wm.f.wins);
            let cmds = f.enter_cmds();
            s.wm.focus = Some(f);
            Task::batch([wm_run(cmds), wm_sync(s)])
        }
        WmEv::ShelfSwap(to) => {
            let Some(f) = &mut s.wm.focus else { return Task::none() };
            match f.swap_to(&to) {
                Some(old) => wm_run(f.swap_cmds(&old)),
                None => Task::none(),
            }
        }
        WmEv::TrayMore => {
            s.wm.tray_more = !s.wm.tray_more;
            wm_sync(s)
        }
        WmEv::Restore(a) => {
            s.wm.tray_more = false;
            let home = s.wm.home_of(&a);
            wm_run(vec![format!("movetoworkspace {home},address:{a}"), format!("focuswindow address:{a}")])
        }
        WmEv::Full(Some((from, to))) => {
            notify::append(&Note {
                t: s.unix,
                src: "SYSTEM · DESKTOPS".into(),
                body: wm::full_message(from, to),
                action: None,
                cmd: None,
                tone: Some("signal".into()),
            });
            Task::none()
        }
        WmEv::Full(None) | WmEv::Noop => Task::none(),
    }
}

/// Opens, moves and closes the window management surfaces to match the state.
fn wm_sync(s: &mut Shell) -> Task<Msg> {
    let mut tasks = Vec::new();
    let new = |settings, id| Task::done(Msg::NewLayerShell { settings, id });

    // The controls on the focused window (hidden while a panel overlay is open).
    let want =
        s.wm.cand_win()
            .filter(|_| !s.has_panel() && (s.wm.want || s.wm.reveal.value > 0.01 || s.wm.drag.is_some()))
            .map(|w| s.wm.ctl_origin(w, wmui::CTL_W as i32));
    match (s.ctl, want) {
        (None, Some(o)) => {
            let id = Id::unique();
            s.surfaces.insert(id, Kind::Ctl);
            s.ctl = Some((id, o));
            tasks.push(new(
                NewLayerShellSettings {
                    size: Some((wmui::CTL_W, wmui::CTL_H)),
                    layer: Layer::Overlay,
                    anchor: Anchor::Top | Anchor::Left,
                    exclusive_zone: Some(-1),
                    margin: Some((o.1.max(0), 0, 0, o.0.max(0))),
                    keyboard_interactivity: KeyboardInteractivity::None,
                    namespace: Some("tripppin-window-controls".into()),
                    ..Default::default()
                },
                id,
            ));
        }
        (Some((id, _)), None) => {
            s.ctl = None;
            tasks.push(window::close(id));
        }
        (Some((id, at)), Some(o)) if at != o => {
            s.ctl = Some((id, o));
            tasks.push(Task::done(Msg::MarginChange { id, margin: (o.1.max(0), 0, 0, o.0.max(0)) }));
        }
        _ => {}
    }

    // The shelf, while focus mode is on for the desktop in view.
    match (s.shelf_id, s.wm.shelf_visible()) {
        (None, true) => {
            let id = Id::unique();
            s.surfaces.insert(id, Kind::Shelf);
            s.shelf_id = Some(id);
            tasks.push(new(
                NewLayerShellSettings {
                    size: Some((wmui::SHELF_W, 0)),
                    layer: Layer::Top,
                    anchor: Anchor::Top | Anchor::Bottom | Anchor::Right,
                    exclusive_zone: Some(wmui::SHELF_W as i32),
                    margin: Some((4, 4, 4, 0)),
                    keyboard_interactivity: KeyboardInteractivity::OnDemand,
                    namespace: Some("tripppin-shelf".into()),
                    ..Default::default()
                },
                id,
            ));
        }
        (Some(id), false) => {
            s.shelf_id = None;
            tasks.push(window::close(id));
        }
        _ => {}
    }

    // Minimised windows, bottom left.
    let n = s.wm.minimised().len();
    if n <= wmui::TRAY_KEYS {
        s.wm.tray_more = false;
    }
    let size_key = (n, s.wm.tray_more);
    match (s.tray, n) {
        (None, 1..) => {
            let id = Id::unique();
            s.surfaces.insert(id, Kind::Tray);
            s.tray = Some((id, size_key));
            tasks.push(new(
                NewLayerShellSettings {
                    size: Some(wmui::tray_size(n, s.wm.tray_more)),
                    layer: Layer::Top,
                    anchor: Anchor::Bottom | Anchor::Left,
                    exclusive_zone: Some(-1),
                    margin: Some((0, 0, 4, 8)),
                    keyboard_interactivity: KeyboardInteractivity::None,
                    namespace: Some("tripppin-tray".into()),
                    ..Default::default()
                },
                id,
            ));
        }
        (Some((id, _)), 0) => {
            s.tray = None;
            tasks.push(window::close(id));
        }
        (Some((id, was)), _) if was != size_key => {
            s.tray = Some((id, size_key));
            tasks.push(Task::done(Msg::SizeChange { id, size: wmui::tray_size(n, s.wm.tray_more) }));
        }
        _ => {}
    }
    Task::batch(tasks)
}

// ---- views ------------------------------------------------------------------------------

fn panel_view<'a>(s: &'a Shell) -> El<'a, Msg> {
    let catcher = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Msg::ClosePanel)
        .on_right_press(Msg::ClosePanel);
    let absorb = |w: El<'a, Msg>| -> El<'a, Msg> { mouse_area(w).on_press(Msg::Noop).on_right_press(Msg::Noop).into() };
    let Some(o) = &s.open else { return catcher.into() };
    // Panels slide out a little from the bar (or up from the dock) on a soft spring.
    let slide = (18.0 * (1.0 - s.panel_in.value)).max(0.0);
    let overlay: El<'_, Msg> = match o.kind {
        PanelKind::QuickLog => responsive(move |size| {
            let max_log_h =
                (size.height - PANEL_TOP as f32 - s.quick_height() as f32 - SHADOW as f32 - 8.0).max(NOTE_H + 44.0);
            let mut panels = column![quick(s)].align_x(Alignment::End);
            if !s.notes.is_empty() {
                panels = panels.push(log(s, max_log_h));
            }
            container(absorb(panels.into()))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::End)
                .align_y(Alignment::Start)
                .padding(Padding { top: (PANEL_TOP as f32 - slide).max(0.0), ..Padding::ZERO })
                .into()
        })
        .into(),
        PanelKind::Menu => container(absorb(menu(s)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Start)
            .align_y(Alignment::Start)
            .padding(Padding { top: (BAR_H as f32 - slide).max(0.0), ..Padding::ZERO })
            .into(),
        PanelKind::Dock { left } => container(absorb(dock_menu(s)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Start)
            .align_y(Alignment::End)
            .padding(Padding {
                bottom: ((DOCK_SURFACE.1 + 4) as f32 - slide).max(0.0),
                left: left as f32,
                ..Padding::ZERO
            })
            .into(),
        PanelKind::Ws { left } => container(absorb(ws_menu(s)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Start)
            .align_y(Alignment::Start)
            .padding(Padding { top: (BAR_H as f32 - slide).max(0.0), left: left as f32, ..Padding::ZERO })
            .into(),
    };
    stack![catcher, overlay].width(Length::Fill).height(Length::Fill).into()
}

fn view(s: &Shell, id: Id) -> El<'_, Msg> {
    match s.surfaces.get(&id) {
        None => bar(s),
        Some(Kind::Dock) => dock_view(s),
        Some(Kind::Desk) => {
            desk::view(s.p(), s.desk_scroll, s.desk_covered(), &s.desk_cache, s.desk_style, s.desk_secs).map(Msg::Desk)
        }
        Some(Kind::Panel) => panel_view(s),
        Some(Kind::Dictate) => dictate::view(&s.dict, s.p()),
        Some(Kind::Overview) => match &s.ov {
            Some((_, o)) => overview::view(o).map(Msg::Ov),
            None => Space::new().into(),
        },
        Some(Kind::Assist) => match &s.assist {
            Some((_, g, _)) => assist::view(g, s.p(), Msg::AssistHide),
            None => Space::new().into(),
        },
        Some(Kind::Launcher) => match &s.apps {
            Some((_, l)) => launcher::view(l).map(Msg::Apps),
            None => Space::new().into(),
        },
        Some(Kind::Ctl) => match s.wm.cand_win() {
            Some(w) => wmui::ctl_view(&s.wm, w, s.p()).map(Msg::Wm),
            None => Space::new().into(),
        },
        Some(Kind::Drop) => wmui::drop_view(&s.wm, s.p()).map(Msg::Wm),
        Some(Kind::Shelf) => wmui::shelf_view(&s.wm, &s.icons, s.p()).map(Msg::Wm),
        Some(Kind::Tray) => wmui::tray_view(&s.wm, &s.icons, s.p()).map(Msg::Wm),
    }
}

fn fill(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(c)), ..Default::default() }
}

fn line(c: Color) -> Border {
    Border { color: c, width: 1.0, radius: 10.0.into() }
}

/// A button with no look of its own but a lift on hover.
fn flat<'a>(content: impl Into<El<'a, Msg>>, p: &'static Palette, on: Option<Msg>) -> button::Button<'a, Msg> {
    button(content)
        .padding(0)
        .style(move |_, st| button::Style {
            background: matches!(st, button::Status::Hovered | button::Status::Pressed)
                .then_some(Background::Color(p.raised)),
            text_color: p.text,
            ..Default::default()
        })
        .on_press_maybe(on)
}

/// A compact bar cell with hover help supplied by callers where needed.
fn cell<'a>(content: impl Into<El<'a, Msg>>, pad: f32, _p: &'static Palette) -> El<'a, Msg> {
    container(content).padding(Padding::from([0.0, pad])).center_y(Length::Fill).into()
}

fn bar(s: &Shell) -> El<'_, Msg> {
    let p = s.p();

    // Just the mark, centred in a square cell.
    let menu = flat(container(svg(kit::logo(p)).width(16).height(19)).center(Length::Fill), p, Some(Msg::OpenMenu))
        .width(BAR_H as f32 - 1.)
        .height(Length::Fill);
    let ids = s.snap.workspaces.clone();
    let ids = hypr::visible_desktops(ids, s.snap.workspace);
    let key = |label: String, on: bool, bold: bool, msg: Msg, right: Option<Msg>| -> El<'_, Msg> {
        let (fg, bg) = if on { (p.on_signal, p.signal) } else { (p.muted, Color::TRANSPARENT) };
        let sq = container(
            text(crate::theme::shown(label.clone()))
                .font(if bold { label_bold() } else { label_font() })
                .size(12.5)
                .color(fg),
        )
        .width(DESK_KEY)
        .height(DESK_KEY)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: iced::border::rounded(9),
            ..Default::default()
        });
        let b = button(sq)
            .padding(0)
            .style(move |_, st| button::Style {
                background: if on || matches!(st, button::Status::Hovered | button::Status::Pressed) {
                    Some(Background::Color(if on { bg } else { p.panel }))
                } else {
                    None
                },
                border: iced::border::rounded(9),
                text_color: fg,
                ..Default::default()
            })
            .on_press(msg);
        let b: El<'_, Msg> = b.into();
        match right {
            Some(r) => mouse_area(b).on_right_press(r).into(),
            None => b,
        }
    };
    let mut squares = row![].spacing(4).align_y(Alignment::Center);
    for &n in &ids {
        let on = n == s.snap.workspace;
        squares =
            squares.push(key(if on { "●" } else { "○" }.to_owned(), on, on, Msg::Workspace(n), Some(Msg::WsMenu(n))));
    }
    squares = squares.push(key("+".into(), false, true, Msg::WsAdd, None));
    // A name the owner gave the desktop in view shows beside the keys.
    let named = s.ws_names.get((s.snap.workspace - 1).max(0) as usize).filter(|n| !n.is_empty());
    if let Some(n) = named {
        squares = squares.push(kit::mono(n.caps(), 10.5, p.dim));
    }

    let tool = |icon, _label: &'static str, msg| {
        flat(container(kit::icon(icon, 17., p.text)).center(Length::Fill), p, Some(msg)).width(36).height(36)
    };
    let mut tools = row![
        tool(kit::Icon::Apps, "Apps", Msg::AppsToggle),
        tool(kit::Icon::Widgets, "Arrange widgets · Super+W", Msg::Desk(desk::Msg::Edit)),
        tool(kit::Icon::Windows, "Window overview", Msg::OvToggle),
        tool(kit::Icon::Search, "Ask · Super+Space", Msg::Desk(desk::Msg::Ask))
    ]
    .align_y(Alignment::Center);
    if s.wm.focus.is_some() {
        tools = tools.push(kit::ikey(
            kit::Icon::Restore,
            "Exit focus",
            kit::Key::Ghost,
            Some(Msg::Wm(WmEv::FocusToggle)),
            p,
        ));
    }
    let mut status_row = row![].height(Length::Fill);
    if s.updates > 0 {
        status_row = status_row.push(cell(
            row![kit::led(p.signal, 6.0), kit::mono(format!("UPD {}", s.updates), 11.5, p.signal)]
                .spacing(8)
                .align_y(Alignment::Center),
            14.0,
            p,
        ));
    }
    status_row =
        status_row.push(cell(kit::icon(kit::Icon::Wifi, 16., if s.st.net.is_some() { p.text } else { p.dim }), 5., p));
    if let Some((_, muted)) = s.st.vol {
        status_row = status_row.push(cell(kit::icon(kit::Icon::Sound, 16., if muted { p.dim } else { p.text }), 5., p));
    }
    if let Some(b) = s.st.bat {
        status_row = status_row.push(cell(
            row![
                kit::icon(kit::Icon::Battery, 17., p.text),
                text(format!("{b}%")).font(label_font()).size(13).color(p.text)
            ]
            .spacing(5)
            .align_y(Alignment::Center),
            5.,
            p,
        ));
    }
    status_row = status_row.push(cell(text(s.now.hhmm()).font(label_bold()).size(14.).color(p.text), 10., p));
    let status_btn = flat(status_row, p, Some(Msg::OpenQuick)).height(Length::Fill);

    let content = row![
        menu,
        tools,
        cell(squares, 12., p),
        Space::new().width(Length::Fill),
        status_btn,
        tool(kit::Icon::Settings, "Settings", Msg::Run("tripppin-desktop settings".into())),
        tool(kit::Icon::Lock, "Lock", Msg::Run("tripppin-desktop lock || loginctl lock-session".into())),
    ]
    .height(Length::Fixed(BAR_H as f32 - 1.0))
    .align_y(Alignment::Center);
    // Opaque, so widgets scrolled up behind the bar do not show through it.
    container(content).padding([0, 10]).width(Length::Fill).style(move |_| fill(p.ground)).into()
}

fn dock_view(s: &Shell) -> El<'_, Msg> {
    let p = s.p();
    let mut keys = row![].height(Length::Fill);
    for (i, k) in s.keys.iter().enumerate() {
        if i > 0 {
            keys = keys.push(if k.pinned || !s.keys[i - 1].pinned {
                El::<Msg>::from(Space::new().width(1))
            } else {
                // A hairline between the pinned apps and the ones that are just running.
                container(container(Space::new().width(1).height(Length::Fill)).style(move |_| fill(p.line_strong)))
                    .width(SEP_W)
                    .height(Length::Fill)
                    .center_x(Length::Fill)
                    .padding(Padding::from([10.0, 0.0]))
                    .into()
            });
        }
        keys = keys.push(dock_key(s, i, k));
    }
    // The last key opens the launcher with every app.
    keys = keys.push(Space::new().width(1));
    keys = keys.push(all_apps_key(s, s.keys.len()));
    let plate = container(keys).width(DOCK_W as f32).height(DOCK_H as f32).style(move |_| container::Style {
        background: Some(Background::Color(p.panel)),
        border: line(p.line_strong),
        ..Default::default()
    });
    let frame = container(plate).padding(4);
    container(frame)
        .center_x(Length::Fill)
        .align_bottom(Length::Fill)
        .padding(Padding { bottom: 4.0, ..Padding::ZERO })
        .into()
}

fn dock_key<'a>(s: &'a Shell, i: usize, k: &'a dock::Key) -> El<'a, Msg> {
    let p = s.p();
    let scale = s.scales[i].value.max(0.0);
    let size = 34.0 * scale;
    let builtin = match k.class.as_str() {
        "tripppin-ask" => Some(kit::Icon::Spark),
        "tripppin-trippers" => Some(kit::Icon::Widgets),
        "tripppin-files" => Some(kit::Icon::Folder),
        "tripppin-settings" => Some(kit::Icon::Settings),
        "kitty" if k.glyph.is_some() => Some(kit::Icon::Terminal),
        _ => None,
    };
    let art: El<'a, Msg> = if let Some(icon) = builtin {
        kit::icon(icon, size, if k.class == "tripppin-ask" { p.spark } else { p.text })
    } else if let Some(g) = &k.glyph {
        // Just the glyph, as large as an icon.
        container(text(crate::theme::shown(g.clone())).font(label_bold()).size(24.0 * scale.max(0.5)).color(p.text))
            .width(size)
            .height(size)
            .center(Length::Shrink)
            .into()
    } else if let (Some(g), Some(None) | None) = (dock::own_glyph(&k.class), s.icons.get(&k.class.to_lowercase())) {
        container(text(crate::theme::shown(g)).font(label_bold()).size(24.0 * scale.max(0.5)).color(p.text))
            .width(size)
            .height(size)
            .center(Length::Shrink)
            .into()
    } else if let Some(Some(path)) = s.icons.get(&k.class.to_lowercase()) {
        if path.extension().is_some_and(|e| e == "svg") {
            svg(svg::Handle::from_path(path)).width(size).height(size).into()
        } else {
            image(image::Handle::from_path(path)).width(size).height(size).into()
        }
    } else {
        let initial = k.name.chars().next().unwrap_or('?').to_string().caps();
        container(text(crate::theme::shown(initial)).font(label_bold()).size(13.0 * scale.max(0.5)).color(p.muted))
            .width(size)
            .height(size)
            .center(Length::Shrink)
            .style(move |_| container::Style { border: line(p.line_strong), ..Default::default() })
            .into()
    };
    // The art sits in a fixed box so growing it never moves the label.
    let art = container(art).width(42).height(42).center(Length::Shrink);
    let led = if k.focused {
        p.signal
    } else if k.minimised {
        p.dim
    } else if k.running {
        p.text
    } else {
        p.line
    };
    let body = stack![
        container(
            column![
                art,
                kit::mono(if k.class == "tripppin-trippers" { "Trippers" } else { k.label.as_str() }, 10.5, p.muted)
            ]
            .spacing(2)
            .align_x(Alignment::Center)
        )
        .center(Length::Fill),
        container(kit::led(led, 5.0)).width(Length::Fill).align_x(Alignment::End).padding(7),
    ];
    let focused = k.focused;
    mouse_area(
        button(body)
            .width(KEY_W)
            .height(Length::Fill)
            .padding(0)
            .style(move |_, st| button::Style {
                background: (focused || matches!(st, button::Status::Hovered | button::Status::Pressed))
                    .then_some(Background::Color(p.raised)),
                text_color: p.text,
                ..Default::default()
            })
            .on_press(Msg::DockClick(i)),
    )
    .on_right_press(Msg::DockMenu(i))
    .on_enter(Msg::Hover(Some(i)))
    .on_exit(Msg::Hover(None))
    .into()
}

fn all_apps_key(s: &Shell, i: usize) -> El<'_, Msg> {
    let p = s.p();
    let scale = s.scales[i].value.max(0.0);
    let size = 34.0 * scale;
    let glyph = 24.0 * scale.max(0.5);
    static GRID: std::sync::OnceLock<svg::Handle> = std::sync::OnceLock::new();
    let handle = GRID.get_or_init(|| {
        svg::Handle::from_memory(
            b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='#fff'>\
              <rect x='3' y='3' width='4.5' height='4.5'/>\
              <rect x='9.75' y='3' width='4.5' height='4.5'/>\
              <rect x='16.5' y='3' width='4.5' height='4.5'/>\
              <rect x='3' y='9.75' width='4.5' height='4.5'/>\
              <rect x='9.75' y='9.75' width='4.5' height='4.5'/>\
              <rect x='16.5' y='9.75' width='4.5' height='4.5'/>\
              <rect x='3' y='16.5' width='4.5' height='4.5'/>\
              <rect x='9.75' y='16.5' width='4.5' height='4.5'/>\
              <rect x='16.5' y='16.5' width='4.5' height='4.5'/>\
              </svg>"
                .to_vec(),
        )
    });
    let icon = svg(handle.clone()).width(glyph).height(glyph).style(move |_, _| svg::Style { color: Some(p.text) });
    let art = container(icon).width(size).height(size).center(Length::Shrink);
    let art = container(art).width(42).height(42).center(Length::Shrink);
    let body = container(column![art, kit::mono("ALL", 9.0, p.muted)].spacing(2).align_x(Alignment::Center))
        .center(Length::Fill);
    mouse_area(
        button(body)
            .width(KEY_W)
            .height(Length::Fill)
            .padding(0)
            .style(move |_, st| button::Style {
                background: matches!(st, button::Status::Hovered | button::Status::Pressed)
                    .then_some(Background::Color(p.raised)),
                text_color: p.text,
                ..Default::default()
            })
            .on_press(Msg::DockClick(i)),
    )
    .on_enter(Msg::Hover(Some(i)))
    .on_exit(Msg::Hover(None))
    .into()
}

fn dock_menu(s: &Shell) -> El<'_, Msg> {
    let p = s.p();
    let Some((i, k)) = s.dock_menu.and_then(|i| Some((i, s.keys.get(i)?))) else { return Space::new().into() };
    let mut items = vec![(if k.pinned { "UNPIN" } else { "PIN TO DOCK" }, DockAct::TogglePin(i), p.text)];
    if k.running {
        items.push(("CLOSE", DockAct::Close(i), p.signal));
    }
    let mut col = column![];
    for (n, (name, act, c)) in items.into_iter().enumerate() {
        if n > 0 {
            col = col.push(kit::rule(p.line));
        }
        col = col.push(
            flat(
                container(kit::mono(name, 11.0, c)).padding(Padding::from([0.0, 16.0])).center_y(Length::Fill),
                p,
                Some(Msg::DockAct(act)),
            )
            .width(Length::Fill)
            .height(MENU_ROW),
        );
    }
    container(kit::floating(col, p).width(MENU_W as f32))
        .padding(Padding { right: SHADOW as f32, bottom: SHADOW as f32, ..Padding::ZERO })
        .into()
}

/// The panel's shell: a floating body with room right and below for the gap and shadow.
fn panel_frame<'a>(body: impl Into<El<'a, Msg>>, p: &'static Palette, shadow: bool) -> El<'a, Msg> {
    let body = body.into();
    let boxed: El<'a, Msg> = if shadow {
        kit::floating(body, p).width(PANEL_W).into()
    } else {
        kit::panel(body, p.inset, p.line_strong).width(PANEL_W).into()
    };
    container(boxed).padding(Padding { right: (GAP + SHADOW) as f32, bottom: SHADOW as f32, ..Padding::ZERO }).into()
}

fn quick(s: &Shell) -> El<'_, Msg> {
    let p = s.p();
    let st = &s.st;
    let net = st.net.as_deref().map_or("OFF".to_string(), |n| kit::ellipsize(&n.caps(), 14));
    let keys: [(kit::Icon, &str, String, bool, Option<Msg>); 6] = [
        (
            kit::Icon::Wifi,
            "Wi-Fi",
            if st.wifi_on || st.net.is_some() { net } else { "Off".into() },
            st.wifi_on || st.net.is_some(),
            Some(Msg::Toggle(Switch::Wifi)),
        ),
        (
            kit::Icon::Bluetooth,
            "Bluetooth",
            if st.bt_on { "On" } else { "Off" }.into(),
            st.bt_on,
            Some(Msg::Toggle(Switch::Bluetooth)),
        ),
        (kit::Icon::Windows, "Overview", "Windows".into(), false, Some(Msg::OvToggle)),
        (
            kit::Icon::Palette,
            "Dark theme",
            if s.mode == Mode::Dark { "On" } else { "Off" }.into(),
            s.mode == Mode::Dark,
            Some(Msg::Toggle(Switch::Dark)),
        ),
        (
            kit::Icon::Mic,
            "Microphone",
            if st.mic_muted { "Muted" } else { "Live" }.into(),
            !st.mic_muted,
            Some(Msg::Toggle(Switch::Mic)),
        ),
        (
            kit::Icon::Battery,
            "Battery saver",
            if st.saver { "On" } else { "Off" }.into(),
            st.saver,
            Some(Msg::Toggle(Switch::Saver)),
        ),
    ];
    let mut grid = column![].spacing(8);
    for chunk in keys.chunks(3) {
        let mut tiles = row![].spacing(8).height(54);
        for (icon, name, state, on, msg) in chunk {
            tiles = tiles.push(toggle_key(*icon, name, state, *on, msg.clone(), p));
        }
        grid = grid.push(tiles);
    }
    let grid = container(grid).padding(Padding::from([4.0, 16.0]));

    // A single hit area lets a press or drag anywhere on the track set its value.
    let fader = |k: usize, icon: kit::Icon, value: Option<u8>| {
        let pct = usize::from(value.unwrap_or(0).min(100));
        let mut track = row![].width(FADER_W).height(20).align_y(Alignment::Center);
        let filled = container(Space::new().width(Length::Fill).height(5)).style(move |_| rounded_fill(p.text, 4.0));
        let empty = container(Space::new().width(Length::Fill).height(5)).style(move |_| rounded_fill(p.line, 4.0));
        if pct == 0 {
            track = track.push(empty);
        } else if pct == 100 {
            track = track.push(filled);
        } else {
            track = track.push(container(filled).width(Length::FillPortion(pct as u16)));
            track = track.push(container(empty).width(Length::FillPortion((100 - pct) as u16)));
        }
        let bar: El<'_, Msg> = if value.is_some() {
            mouse_area(container(track).width(FADER_W).center_y(24))
                .on_move(move |pt| Msg::FaderAt(k, pt.x))
                .on_press(Msg::FaderPress(k))
                .on_release(Msg::FaderRelease)
                .on_exit(Msg::FaderRelease)
                .into()
        } else {
            track.into()
        };
        row![
            container(kit::icon(icon, 18.0, p.muted)).width(28).center_y(28),
            bar,
            container(kit::mono(value.map_or("—".into(), |v| format!("{v}%")), 10.5, p.muted))
                .width(36)
                .align_x(Alignment::End)
        ]
        .spacing(10)
        .align_y(Alignment::Center)
    };
    let faders = container(
        column![fader(1, kit::Icon::Sound, st.vol.map(|v| v.0)), fader(0, kit::Icon::Display, st.bright)].spacing(8),
    )
    .padding(Padding::from([10.0, 20.0]));

    let (model, ready) = &st.model;
    let model_row = container(
        row![
            kit::led(
                if s.qerr.is_some() {
                    p.signal
                } else if *ready {
                    p.spark
                } else {
                    p.dim
                },
                6.0
            ),
            match &s.qerr {
                Some(e) => kit::mono(e.clone(), 10.5, p.signal),
                None => text(kit::ellipsize(if model.is_empty() { "Choose a model" } else { model }, 28))
                    .font(label_font())
                    .size(13)
                    .color(p.text)
                    .into(),
            },
            Space::new().width(Length::Fill),
            flat(
                text("Change ›").font(label_font()).size(13).color(p.muted),
                p,
                Some(Msg::Run("tripppin-desktop settings ai".into()))
            )
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 16.0]))
    .height(40);

    let action = |name: &str, c: Color, msg: Msg| {
        button(container(text(name.to_owned()).font(label_bold()).size(13).color(c)).center(Length::Fill))
            .width(Length::Fill)
            .height(40)
            .padding(0)
            .style(move |_, state| button::Style {
                background: Some(Background::Color(
                    if matches!(state, button::Status::Hovered | button::Status::Pressed) { p.raised } else { p.inset },
                )),
                text_color: c,
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 9.0.into() },
                ..Default::default()
            })
            .on_press(msg)
    };
    let actions = row![
        action("Settings", p.muted, Msg::Run("tripppin-desktop settings".into())),
        action("Lock", p.text, Msg::Run("tripppin-desktop lock || loginctl lock-session".into())),
        action("Power", p.signal, Msg::PowerRow),
    ]
    .spacing(8)
    .height(40);

    let heading = container(
        row![
            text("Quick settings").font(label_bold()).size(17).color(p.text),
            Space::new().width(Length::Fill),
            text(short_date(&s.now)).font(label_font()).size(12).color(p.dim)
        ]
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 20.0]))
    .height(40);
    let mut all = column![heading, grid, faders, model_row, actions].spacing(4);
    if s.power {
        all = all.push(
            row![
                action("RESTART", p.signal, Msg::Power("doas -n /usr/bin/trip-root reboot", "RESTART")),
                action("SHUT DOWN", p.signal, Msg::Power("doas -n /usr/bin/trip-root poweroff", "SHUT DOWN")),
            ]
            .spacing(8)
            .height(40),
        );
    }
    panel_frame(
        container(all).padding(Padding::from([12.0, 0.0])).height(Length::Fixed(s.quick_height() as f32 - 2.0)),
        p,
        true,
    )
}

fn toggle_key<'a>(
    icon: kit::Icon,
    name: &str,
    state: &str,
    on: bool,
    msg: Option<Msg>,
    p: &'static Palette,
) -> El<'a, Msg> {
    let (bg, fg) = if on { (p.raised, p.text) } else { (p.inset, p.text) };
    let inert = msg.is_none();
    let body = row![
        container(kit::icon(icon, 17.0, if on { p.spark } else { fg })).width(18),
        column![
            text(name.to_owned()).font(label_bold()).size(12.0).color(if inert { p.dim } else { fg }),
            text(kit::ellipsize(state, 11)).font(label_font()).size(11.).color(p.muted).wrapping(text::Wrapping::None),
        ]
        .spacing(2),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .align_y(Alignment::Center)
    .spacing(7);
    button(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding::from([0.0, 10.0]))
        .style(move |_, st| button::Style {
            background: Some(Background::Color(if matches!(st, button::Status::Hovered | button::Status::Pressed) {
                p.raised
            } else {
                bg
            })),
            text_color: fg,
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 9.0.into() },
            ..Default::default()
        })
        .on_press_maybe(msg)
        .into()
}

fn rounded_fill(color: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(color)),
        border: Border { color: Color::TRANSPARENT, width: 0.0, radius: radius.into() },
        ..Default::default()
    }
}

fn log(s: &Shell, max_h: f32) -> El<'_, Msg> {
    let p = s.p();
    let n = s.notes.len();
    let head = container(
        row![
            text(format!("Notifications · {n}")).font(label_bold()).size(14).color(p.text),
            Space::new().width(Length::Fill),
            flat(text("Clear").font(label_font()).size(13).color(p.muted), p, (n > 0).then_some(Msg::ClearLog))
        ]
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 14.0]))
    .center_y(40);
    let mut col = column![head, kit::rule(p.line_strong)];
    {
        let mut entries = column![];
        for note in &s.notes {
            let tone = match note.tone.as_deref() {
                Some("spark") => p.spark,
                Some("signal") => p.signal,
                _ => p.text,
            };
            let close = flat(
                container(kit::icon(kit::Icon::Close, 14., p.muted)).center(Length::Fill),
                p,
                Some(Msg::DismissNote(note.clone())),
            )
            .width(30)
            .height(30);
            let header = row![
                text(kit::ellipsize(&note.src, 30)).font(label_bold()).size(13).color(tone).width(Length::Fill),
                text(notify::age(s.unix, note.t)).font(label_font()).size(12).color(p.muted),
                close
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            let preview = kit::ellipsize(&note.body.split_whitespace().collect::<Vec<_>>().join(" "), 134);
            let mut body = column![
                header,
                text(preview)
                    .font(ui())
                    .size(14)
                    .color(p.text)
                    .width(Length::Fill)
                    .wrapping(text::Wrapping::WordOrGlyph)
            ]
            .spacing(6);
            if let (Some(action), Some(cmd)) = (&note.action, &note.cmd) {
                body = body.push(kit::key(kit::ellipsize(action, 32), kit::Key::Ghost, Some(Msg::Run(cmd.clone())), p));
            }
            entries = entries.push(container(body).width(Length::Fill).padding(Padding {
                top: 6.,
                bottom: 12.,
                left: 16.,
                right: 24.,
            }));
            entries = entries.push(kit::rule(p.line));
        }
        col = col.push(container(scrollable(entries).height(Length::Shrink)).max_height((max_h - 42.0).max(NOTE_H)));
    }
    panel_frame(col, p, false)
}

fn menu(s: &Shell) -> El<'_, Msg> {
    let p = s.p();
    let items: [(&str, &str); MENU_ITEMS] = [
        ("ALL APPS", "tripppin-desktop shell --apps"),
        ("ABOUT", "tripppin-desktop settings about"),
        ("SETTINGS", "tripppin-desktop settings"),
        ("LOCK", "tripppin-desktop lock || loginctl lock-session"),
        ("RESTART", "doas -n /usr/bin/trip-root reboot"),
        ("SHUT DOWN", "doas -n /usr/bin/trip-root poweroff"),
    ];
    let mut col = column![];
    for (i, (name, cmd)) in items.iter().enumerate() {
        if i > 0 {
            col = col.push(kit::rule(p.line));
        }
        let c = if i >= 4 { p.signal } else { p.text };
        col = col.push(
            flat(
                container(kit::mono(name, 11.0, c)).padding(Padding::from([0.0, 16.0])).center_y(Length::Fill),
                p,
                Some(Msg::Run((*cmd).to_string())),
            )
            .width(Length::Fill)
            .height(MENU_ROW),
        );
    }
    container(kit::floating(col, p).width(MENU_W as f32))
        .padding(Padding { right: SHADOW as f32, bottom: SHADOW as f32, ..Padding::ZERO })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_spawn_uses_existing_exe_or_falls_back_to_path() {
        let missing = std::path::Path::new("/nonexistent/tripppin-desktop (deleted)");
        assert_eq!(resolve_spawn_cmd("tripppin-desktop settings", Some(missing)), "tripppin-desktop settings");
        assert_eq!(
            resolve_spawn_cmd("doas -n /usr/bin/trip-root reboot", Some(missing)),
            "doas -n /usr/bin/trip-root reboot"
        );
        if let Ok(cur) = std::env::current_exe() {
            let deleted = PathBuf::from(format!("{} (deleted)", cur.display()));
            assert_eq!(resolve_spawn_cmd("tripppin-desktop apps", Some(&deleted)), format!("{} apps", cur.display()));
        }
    }
}
