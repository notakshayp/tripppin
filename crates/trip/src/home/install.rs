//! The installer: a short wizard inside `trip home`, shown when we booted from the live USB stick
//! or ISO. Welcome, disk, Wi-Fi, region, you, a red confirmation, a live progress screen, done.
//!
//! The wizard is plain state ([`Wizard`]) that the keyboard, the mouse and the background threads
//! (Wi-Fi scan and connect, the time-zone look-up, the installer itself) all change through
//! [`Eff`]ects the app carries out, so it can be tested without a terminal. Steps slide in over
//! about 180 ms; every field answers as you type.

use super::input::Input;
use super::ui::*;
use super::{App, Msg};
use crate::braille::{self, Ink};
use crate::install::{self, Disk, Line, Plan, StepState, Zone};
use crate::sysx::{self, Network};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const SLIDE_MS: u128 = 180;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    Welcome,
    Disk,
    Wifi,
    Region,
    You,
    Confirm,
    Install,
    Done,
}

/// The steps that get a dot at the top, in order.
const DOTS: [(Step, &str); 5] = [
    (Step::Disk, "disk"),
    (Step::Wifi, "wi-fi"),
    (Step::Region, "region"),
    (Step::You, "you"),
    (Step::Confirm, "confirm"),
];

/// What a click in the installer does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IA {
    Install,
    Try,
    Back,
    Next,
    Disk(usize),
    Net(usize),
    NetScan,
    NetConnect,
    Zone(usize),
    Kb(usize),
    Field(usize),
    Erase,
    Restart,
    Retry,
}

/// Things the app does on the wizard's behalf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Eff {
    None,
    Scan,
    Guess,
    Connect(String, String),
    Run,
    Try,
    Restart,
    Keyboard(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetState {
    Idle,
    Connecting(String),
    Connected(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Guess {
    Idle,
    Looking,
    Found(String),
    Failed,
}

pub struct Run {
    pub steps: [StepState; 5],
    pub target: u8,
    pub shown: f32,
    pub info: String,
    pub started: Instant,
    pub last: Instant,
    pub error: Option<String>,
    pub done: bool,
    pub finished_at: Option<Instant>,
}

impl Run {
    fn new() -> Run {
        let mut steps = [StepState::Waiting; 5];
        steps[0] = StepState::Running;
        Run {
            steps,
            target: 0,
            shown: 0.0,
            info: String::new(),
            started: Instant::now(),
            last: Instant::now(),
            error: None,
            done: false,
            finished_at: None,
        }
    }

    pub fn apply(&mut self, l: Line) {
        match l {
            Line::Step(n) => {
                if let Some(i) = install::step_index(&n) {
                    for (j, s) in self.steps.iter_mut().enumerate() {
                        *s = match j.cmp(&i) {
                            std::cmp::Ordering::Less => StepState::Done,
                            std::cmp::Ordering::Equal => StepState::Running,
                            std::cmp::Ordering::Greater => StepState::Waiting,
                        };
                    }
                }
            }
            Line::Progress(n) => self.target = self.target.max(n),
            Line::Info(t) => self.info = t,
            Line::Error(e) => self.error = Some(e),
            Line::Done => {
                self.steps = [StepState::Done; 5];
                self.target = 100;
                self.done = true;
            }
        }
    }

    /// Eases the drawn bar toward the real progress. Returns whether it moved.
    pub fn ease(&mut self, dt: f32) -> bool {
        let goal = f32::from(self.target);
        if (goal - self.shown).abs() < 0.05 {
            let moved = self.shown != goal;
            self.shown = goal;
            return moved;
        }
        self.shown += (goal - self.shown) * (1.0 - (-dt * 5.0).exp()).clamp(0.0, 1.0);
        true
    }
}

pub struct Wizard {
    pub step: Step,
    /// Slide direction (+1 forward, -1 back) and when it started.
    pub slide: Option<(Instant, i8)>,
    pub arrived: Instant,
    pub welcome_focus: usize,
    pub uefi: bool,
    pub disks: Vec<Disk>,
    pub disk_sel: usize,
    pub wifi_skipped: bool,
    pub has_wifi: bool,
    pub nets: Vec<Network>,
    pub scanning: bool,
    pub net_sel: usize,
    pub net_pw: Input,
    pub net_pw_focus: bool,
    pub net: NetState,
    pub zones: Vec<Zone>,
    pub tz: usize,
    pub tz_filter: Input,
    pub kb: usize,
    pub kb_filter: Input,
    pub region_focus: usize,
    pub region_touched: bool,
    pub guess: Guess,
    pub name: Input,
    pub user: Input,
    pub pass: Input,
    pub pass2: Input,
    pub host: Input,
    pub user_edited: bool,
    pub you_focus: usize,
    pub run: Option<Run>,
}

impl Wizard {
    pub fn new() -> Wizard {
        Wizard {
            step: Step::Welcome,
            slide: None,
            arrived: Instant::now(),
            welcome_focus: 0,
            uefi: true,
            disks: Vec::new(),
            disk_sel: 0,
            wifi_skipped: false,
            has_wifi: false,
            nets: Vec::new(),
            scanning: false,
            net_sel: 0,
            net_pw: Input::secret(),
            net_pw_focus: false,
            net: NetState::Idle,
            zones: Vec::new(),
            tz: 0,
            tz_filter: Input::default(),
            kb: 0,
            kb_filter: Input::default(),
            region_focus: 0,
            region_touched: false,
            guess: Guess::Idle,
            name: Input::default(),
            user: Input::default(),
            pass: Input::secret(),
            pass2: Input::secret(),
            host: Input::new("tripppin"),
            user_edited: false,
            you_focus: 0,
            run: None,
        }
    }

    pub fn load_disks(&mut self, disks: Vec<Disk>, uefi: bool) {
        self.uefi = uefi;
        // The largest internal disk is first, and pre-selected.
        self.disks = disks;
        self.disk_sel = 0;
    }

    pub fn load_zones(&mut self, zones: Vec<Zone>) {
        let at = zones.iter().position(|z| z.name == "UTC").unwrap_or(0);
        self.zones = zones;
        self.tz = at;
    }

    pub fn disk(&self) -> Option<&Disk> {
        self.disks.get(self.disk_sel)
    }

    pub fn zone_name(&self) -> &str {
        self.zones.get(self.tz).map_or("UTC", |z| z.name.as_str())
    }

    pub fn kb_layout(&self) -> &'static str {
        install::KEYBOARDS[self.kb.min(install::KEYBOARDS.len() - 1)].0
    }

    // ---- the state machine --------------------------------------------------------------

    pub fn next_step(&self) -> Option<Step> {
        Some(match self.step {
            Step::Welcome => Step::Disk,
            Step::Disk => {
                if self.wifi_skipped {
                    Step::Region
                } else {
                    Step::Wifi
                }
            }
            Step::Wifi => Step::Region,
            Step::Region => Step::You,
            Step::You => Step::Confirm,
            Step::Confirm => Step::Install,
            Step::Install => Step::Done,
            Step::Done => return None,
        })
    }

    pub fn prev_step(&self) -> Option<Step> {
        Some(match self.step {
            Step::Welcome | Step::Done => return None,
            Step::Disk => Step::Welcome,
            Step::Wifi => Step::Disk,
            Step::Region => {
                if self.wifi_skipped {
                    Step::Disk
                } else {
                    Step::Wifi
                }
            }
            Step::You => Step::Region,
            Step::Confirm => Step::You,
            // After a failure the way back is to the start of "you" (the password is not kept).
            Step::Install => Step::You,
        })
    }

    /// Whether Back/Esc works: not on the first screens, and not once the disk is being written.
    pub fn can_back(&self) -> bool {
        match self.step {
            Step::Welcome | Step::Done => false,
            Step::Install => self.run.as_ref().is_some_and(|r| r.error.is_some()),
            _ => true,
        }
    }

    pub fn user_problem(&self) -> Option<&'static str> {
        install::check_user(&self.user.text).err()
    }

    pub fn host_problem(&self) -> Option<&'static str> {
        install::check_host(&self.host.text).err()
    }

    pub fn pass_problem(&self) -> Option<&'static str> {
        if self.pass.text.chars().count() < install::MIN_PASSWORD {
            Some("a few more characters")
        } else if self.pass.text != self.pass2.text {
            Some("the two passwords differ")
        } else {
            None
        }
    }

    pub fn name_ok(&self) -> bool {
        !self.name.text.trim().is_empty()
    }

    pub fn can_next(&self) -> bool {
        match self.step {
            Step::Disk => self.uefi && self.disk().is_some(),
            Step::You => {
                self.name_ok()
                    && self.user_problem().is_none()
                    && self.host_problem().is_none()
                    && self.pass_problem().is_none()
            }
            Step::Welcome | Step::Confirm | Step::Install | Step::Done => false,
            Step::Wifi | Step::Region => true,
        }
    }

    fn goto(&mut self, s: Step, dir: i8) {
        self.step = s;
        self.arrived = Instant::now();
        self.slide = Some((Instant::now(), dir));
    }

    /// Next, if it is allowed. `online` says whether the computer already has internet (the
    /// Wi-Fi step is skipped then).
    pub fn advance(&mut self, online: bool, has_wifi: bool) -> Eff {
        if !self.can_next() {
            return Eff::None;
        }
        let from = self.step;
        let Some(to) = self.next_step() else { return Eff::None };
        match (from, to) {
            (Step::Disk, Step::Wifi) | (Step::Disk, Step::Region) => {
                self.wifi_skipped = online || !has_wifi;
                self.has_wifi = has_wifi;
                if self.wifi_skipped {
                    self.goto(Step::Region, 1);
                    return self.enter_region(online);
                }
                self.goto(Step::Wifi, 1);
                return Eff::Scan;
            }
            (Step::Wifi, Step::Region) => {
                self.goto(Step::Region, 1);
                return self.enter_region(online || matches!(self.net, NetState::Connected(_)));
            }
            _ => {}
        }
        self.goto(to, 1);
        Eff::None
    }

    fn enter_region(&mut self, online: bool) -> Eff {
        if online && self.guess == Guess::Idle {
            self.guess = Guess::Looking;
            return Eff::Guess;
        }
        Eff::None
    }

    pub fn back(&mut self) {
        if !self.can_back() {
            return;
        }
        if let Some(p) = self.prev_step() {
            if self.step == Step::Install {
                self.pass.take();
                self.pass2.take();
                self.run = None;
            }
            self.goto(p, -1);
        }
    }

    /// The time zone a look-up found: used unless the person already chose.
    pub fn guessed(&mut self, tz: Option<String>) {
        match tz {
            Some(z) => {
                if !self.region_touched {
                    #[allow(clippy::collapsible_if)]
                    if let Some(i) = self.zones.iter().position(|x| x.name == z) {
                        self.tz = i;
                        let cc = &self.zones[i].country;
                        let l = install::layout_for_country(cc);
                        if let Some(k) = install::KEYBOARDS.iter().position(|k| k.0 == l) {
                            self.kb = k;
                        }
                    }
                }
                self.guess = Guess::Found(z);
            }
            None => self.guess = Guess::Failed,
        }
    }

    pub fn plan(&self) -> Option<Plan> {
        Some(Plan {
            disk: self.disk()?.dev(),
            hostname: self.host.text.trim().to_string(),
            user: self.user.text.clone(),
            full_name: self.name.text.trim().to_string(),
            keyboard: self.kb_layout().to_string(),
            timezone: self.zone_name().to_string(),
            copy_wifi: true,
        })
    }

    pub fn name_changed(&mut self) {
        if !self.user_edited {
            self.user = Input::new(&install::username_from(&self.name.text));
        }
    }

    pub fn sliding(&self) -> Option<f32> {
        let (t, _) = self.slide?;
        let ms = t.elapsed().as_millis();
        (ms < SLIDE_MS).then(|| ms as f32 / SLIDE_MS as f32)
    }

    pub fn busy(&self) -> bool {
        self.scanning
            || matches!(self.net, NetState::Connecting(_))
            || self.guess == Guess::Looking
            || self.run.as_ref().is_some_and(|r| !r.done && r.error.is_none())
    }

    // ---- keys ---------------------------------------------------------------------------

    pub fn key(&mut self, k: KeyEvent, online: bool, has_wifi: bool) -> Eff {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match self.step {
            Step::Welcome => match k.code {
                KeyCode::Tab | KeyCode::Left | KeyCode::Right | KeyCode::BackTab => {
                    self.welcome_focus = 1 - self.welcome_focus;
                    Eff::None
                }
                KeyCode::Char('t') => Eff::Try,
                KeyCode::Char('i') => self.start(),
                KeyCode::Enter => {
                    if self.welcome_focus == 0 {
                        self.start()
                    } else {
                        Eff::Try
                    }
                }
                _ => Eff::None,
            },
            Step::Disk => match k.code {
                KeyCode::Up => {
                    self.disk_sel = self.disk_sel.saturating_sub(1);
                    Eff::None
                }
                KeyCode::Down => {
                    self.disk_sel = (self.disk_sel + 1).min(self.disks.len().saturating_sub(1));
                    Eff::None
                }
                KeyCode::Enter => self.advance(online, has_wifi),
                KeyCode::Esc => {
                    self.back();
                    Eff::None
                }
                _ => Eff::None,
            },
            Step::Wifi => self.key_wifi(k, online, has_wifi),
            Step::Region => self.key_region(k, online, has_wifi),
            Step::You => self.key_you(k, online, has_wifi),
            Step::Confirm => match k.code {
                KeyCode::Esc => {
                    self.back();
                    Eff::None
                }
                // A deliberate Enter: not one that is still part of typing the last field.
                KeyCode::Enter if self.arrived.elapsed() > Duration::from_millis(500) => self.erase(),
                _ => Eff::None,
            },
            Step::Install => match k.code {
                KeyCode::Esc | KeyCode::Enter if self.can_back() => {
                    self.back();
                    Eff::None
                }
                _ => Eff::None,
            },
            Step::Done => match k.code {
                KeyCode::Enter => Eff::Restart,
                _ => {
                    let _ = ctrl;
                    Eff::None
                }
            },
        }
    }

    fn start(&mut self) -> Eff {
        self.goto(Step::Disk, 1);
        Eff::None
    }

    pub fn erase(&mut self) -> Eff {
        if self.step != Step::Confirm || self.plan().is_none() {
            return Eff::None;
        }
        self.run = Some(Run::new());
        self.goto(Step::Install, 1);
        Eff::Run
    }

    fn key_wifi(&mut self, k: KeyEvent, online: bool, has_wifi: bool) -> Eff {
        if self.net_pw_focus {
            match k.code {
                KeyCode::Esc => self.net_pw_focus = false,
                KeyCode::Enter => return self.connect(),
                _ => {
                    self.net_pw.key(k);
                }
            }
            return Eff::None;
        }
        match k.code {
            KeyCode::Up => self.net_sel = self.net_sel.saturating_sub(1),
            KeyCode::Down => self.net_sel = (self.net_sel + 1).min(self.nets.len().saturating_sub(1)),
            KeyCode::Char('r') => return self.rescan(),
            KeyCode::Char('s') => return self.advance(online, has_wifi),
            KeyCode::Esc => self.back(),
            KeyCode::Enter => {
                if matches!(self.net, NetState::Connected(_)) && self.nets.get(self.net_sel).is_none_or(|n| n.connected)
                {
                    return self.advance(online, has_wifi);
                }
                return self.pick_net(self.net_sel);
            }
            _ => {}
        }
        Eff::None
    }

    pub fn rescan(&mut self) -> Eff {
        if self.scanning {
            return Eff::None;
        }
        self.scanning = true;
        Eff::Scan
    }

    pub fn pick_net(&mut self, i: usize) -> Eff {
        let Some(n) = self.nets.get(i).cloned() else { return Eff::None };
        self.net_sel = i;
        if n.connected {
            self.net = NetState::Connected(n.name);
            return Eff::None;
        }
        if n.secured {
            self.net_pw_focus = true;
            self.net_pw = Input::secret();
            self.net = NetState::Idle;
            Eff::None
        } else {
            self.net = NetState::Connecting(n.name.clone());
            Eff::Connect(n.name, String::new())
        }
    }

    pub fn connect(&mut self) -> Eff {
        let Some(n) = self.nets.get(self.net_sel).cloned() else { return Eff::None };
        if n.secured && self.net_pw.is_empty() {
            return Eff::None;
        }
        self.net = NetState::Connecting(n.name.clone());
        self.net_pw_focus = false;
        Eff::Connect(n.name, self.net_pw.text.clone())
    }

    fn key_region(&mut self, k: KeyEvent, online: bool, has_wifi: bool) -> Eff {
        match k.code {
            KeyCode::Tab | KeyCode::BackTab => self.region_focus = 1 - self.region_focus,
            KeyCode::Esc => self.back(),
            KeyCode::Enter => return self.advance(online, has_wifi),
            KeyCode::Up | KeyCode::Down => {
                let down = k.code == KeyCode::Down;
                self.region_touched = true;
                if self.region_focus == 0 {
                    let list = install::filter_zones(&self.zones, &self.tz_filter.text);
                    if let Some(n) = step_in(&list, self.tz, down) {
                        self.tz = n;
                    }
                } else {
                    let list = install::filter_keyboards(&self.kb_filter.text);
                    if let Some(n) = step_in(&list, self.kb, down) {
                        self.kb = n;
                        return Eff::Keyboard(self.kb_layout().to_string());
                    }
                }
            }
            _ => {
                let f = if self.region_focus == 0 { &mut self.tz_filter } else { &mut self.kb_filter };
                if f.key(k) {
                    self.region_touched = true;
                    // Keep the selection inside what the filter shows.
                    if self.region_focus == 0 {
                        let list = install::filter_zones(&self.zones, &self.tz_filter.text);
                        if !list.contains(&self.tz)
                            && let Some(f) = list.first()
                        {
                            self.tz = *f;
                        }
                    } else {
                        let list = install::filter_keyboards(&self.kb_filter.text);
                        if !list.contains(&self.kb)
                            && let Some(f) = list.first()
                        {
                            self.kb = *f;
                            return Eff::Keyboard(self.kb_layout().to_string());
                        }
                    }
                }
            }
        }
        Eff::None
    }

    fn you_input(&mut self, i: usize) -> &mut Input {
        match i {
            0 => &mut self.name,
            1 => &mut self.user,
            2 => &mut self.pass,
            3 => &mut self.pass2,
            _ => &mut self.host,
        }
    }

    fn key_you(&mut self, k: KeyEvent, online: bool, has_wifi: bool) -> Eff {
        match k.code {
            KeyCode::Esc => self.back(),
            KeyCode::Tab | KeyCode::Down => self.you_focus = (self.you_focus + 1) % 5,
            KeyCode::BackTab | KeyCode::Up => self.you_focus = (self.you_focus + 4) % 5,
            KeyCode::Enter => {
                if self.can_next() {
                    return self.advance(online, has_wifi);
                }
                self.you_focus = (self.you_focus + 1) % 5;
            }
            _ => {
                let f = self.you_focus;
                if self.you_input(f).key(k) {
                    match f {
                        0 => self.name_changed(),
                        1 => self.user_edited = true,
                        _ => {}
                    }
                }
            }
        }
        Eff::None
    }

    /// Paste into the focused text field.
    pub fn paste(&mut self, t: &str) {
        match self.step {
            Step::Wifi if self.net_pw_focus => self.net_pw.insert(t),
            Step::Region => {
                if self.region_focus == 0 {
                    self.tz_filter.insert(t)
                } else {
                    self.kb_filter.insert(t)
                }
            }
            Step::You => {
                let f = self.you_focus;
                self.you_input(f).insert(t);
                match f {
                    0 => self.name_changed(),
                    1 => self.user_edited = true,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// A click.
    pub fn click(&mut self, a: IA, online: bool, has_wifi: bool) -> Eff {
        match a {
            IA::Install => self.start(),
            IA::Try => Eff::Try,
            IA::Back => {
                self.back();
                Eff::None
            }
            IA::Next => self.advance(online, has_wifi),
            IA::Disk(i) => {
                self.disk_sel = i.min(self.disks.len().saturating_sub(1));
                Eff::None
            }
            IA::Net(i) => self.pick_net(i),
            IA::NetScan => self.rescan(),
            IA::NetConnect => self.connect(),
            IA::Zone(i) => {
                self.tz = i;
                self.region_touched = true;
                self.region_focus = 0;
                Eff::None
            }
            IA::Kb(i) => {
                self.kb = i;
                self.region_touched = true;
                self.region_focus = 1;
                Eff::Keyboard(self.kb_layout().to_string())
            }
            IA::Field(i) => {
                match self.step {
                    Step::You => self.you_focus = i,
                    Step::Region => self.region_focus = i.min(1),
                    Step::Wifi => self.net_pw_focus = true,
                    _ => {}
                }
                Eff::None
            }
            IA::Erase => self.erase(),
            IA::Restart => Eff::Restart,
            IA::Retry => {
                self.back();
                Eff::None
            }
        }
    }

    pub fn net_event(&mut self, nets: Vec<Network>) {
        self.scanning = false;
        // Keep the highlighted network highlighted if it is still there.
        let keep = self.nets.get(self.net_sel).map(|n| n.name.clone());
        self.nets = nets;
        self.net_sel = keep.and_then(|k| self.nets.iter().position(|n| n.name == k)).unwrap_or(0);
        if let Some(n) = self.nets.iter().find(|n| n.connected) {
            self.net = NetState::Connected(n.name.clone());
        }
    }

    pub fn connect_done(&mut self, ssid: String, r: Result<(), String>) {
        match r {
            Ok(()) => {
                for n in &mut self.nets {
                    n.connected = n.name == ssid;
                }
                self.net = NetState::Connected(ssid);
                self.net_pw_focus = false;
            }
            Err(e) => {
                let e = e.lines().last().unwrap_or("").trim().to_string();
                let e = if e.is_empty()
                    || e.to_lowercase().contains("operation failed")
                    || e.to_lowercase().contains("not")
                {
                    "could not connect; check the password".to_string()
                } else {
                    e
                };
                self.net = NetState::Failed(e);
                self.net_pw_focus = self.nets.get(self.net_sel).is_some_and(|n| n.secured);
            }
        }
    }
}

impl Default for Wizard {
    fn default() -> Self {
        Self::new()
    }
}

/// The next (or previous) entry of `list` after `cur`.
fn step_in(list: &[usize], cur: usize, down: bool) -> Option<usize> {
    let at = list.iter().position(|i| *i == cur);
    match (at, down) {
        (None, _) => list.first().copied(),
        (Some(i), true) => list.get(i + 1).copied(),
        (Some(i), false) => i.checked_sub(1).and_then(|j| list.get(j).copied()),
    }
}

/// First visible row so that `sel` is shown, roughly centred.
pub fn scroll_start(sel: usize, len: usize, visible: usize) -> usize {
    if len <= visible {
        return 0;
    }
    sel.saturating_sub(visible / 2).min(len - visible)
}

/// Mix `c` toward the background, `t` = 0 (all background) to 1 (unchanged).
fn dim(c: Color, t: f32) -> Color {
    let rgb = |c: Color| match c {
        Color::Rgb(r, g, b) => (f32::from(r), f32::from(g), f32::from(b)),
        _ => (207.0, 216.0, 211.0),
    };
    let (a, b) = (rgb(c), rgb(BG));
    let m = |x: f32, y: f32| (y + (x - y) * t).round() as u8;
    Color::Rgb(m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

// ---- drawing ---------------------------------------------------------------------------------

/// Where the parts of a step sit inside the content area.
pub struct Layout {
    pub dots_y: u16,
    pub pane: Rect,
    pub nav_y: u16,
}

impl Wizard {
    fn pane_height(&self) -> u16 {
        match self.step {
            Step::Disk => 4 + (self.disks.len().clamp(1, 5) as u16) * 3 + 2,
            Step::Wifi => 20,
            Step::Region => 22,
            Step::You => 17,
            Step::Confirm => 16,
            Step::Install => 17,
            Step::Done => 11,
            Step::Welcome => 0,
        }
    }

    pub fn layout(&self, area: Rect) -> Layout {
        if self.step == Step::Welcome {
            return Layout { dots_y: area.y, pane: area, nav_y: area.y + area.height };
        }
        let avail = area.height.saturating_sub(5);
        let h = self.pane_height().min(avail).max(6);
        let w = area.width.min(80);
        let pane = Rect::new(area.x + (area.width - w) / 2, area.y + 2, w, h);
        Layout { dots_y: area.y, pane, nav_y: pane.y + pane.height + 1 }
    }

    pub fn draw_dots(&self, p: &mut Painter, area: Rect) {
        if matches!(self.step, Step::Welcome) {
            return;
        }
        let cur = match self.step {
            Step::Install | Step::Done => DOTS.len(),
            s => DOTS.iter().position(|d| d.0 == s).unwrap_or(0),
        };
        let skip = |i: usize| DOTS[i].0 == Step::Wifi && self.wifi_skipped;
        let total: usize = DOTS.iter().map(|d| d.1.chars().count() + 2 + 3).sum::<usize>() - 3;
        let mut x = area.x + (area.width.saturating_sub(total as u16)) / 2;
        for (i, (_, name)) in DOTS.iter().enumerate() {
            let (dot, col, tcol) = if i < cur {
                ("●", GREEN, MUTED)
            } else if i == cur {
                ("●", GREEN, BRIGHT)
            } else {
                ("○", MUTED, MUTED)
            };
            let (dot, col) = if skip(i) { ("·", BORDER) } else { (dot, col) };
            x += p.text(x, area.y, dot, fg(col)) + 1;
            let st = if i == cur { fg(tcol).add_modifier(Modifier::BOLD) } else { fg(tcol) };
            x += p.text(x, area.y, name, st);
            if i + 1 < DOTS.len() {
                x += p.text(x, area.y, " ── ", fg(if i < cur { GREEN } else { BORDER })).max(4);
            }
        }
    }

    pub fn draw_nav(&self, p: &mut Painter, lay: &Layout) {
        let r = lay.pane;
        let y = lay.nav_y;
        if matches!(self.step, Step::Welcome | Step::Done) || y >= p.area.y + p.area.height {
            return;
        }
        if self.can_back() {
            p.button(r.x, y, "back", Act::Inst(IA::Back), false);
            p.text(r.x + 10, y, "esc", fg(MUTED));
        } else if self.step == Step::Install {
            p.text(r.x, y, "no turning back once the disk is being written", fg(MUTED));
        }
        let label = match self.step {
            Step::Wifi if !matches!(self.net, NetState::Connected(_)) => Some("skip"),
            Step::Disk | Step::Wifi | Step::Region | Step::You => Some("next"),
            _ => None,
        };
        if let Some(l) = label {
            let w = (l.chars().count() + 4) as u16;
            let x = r.x + r.width - w;
            if self.can_next() {
                p.button(x, y, l, Act::Inst(IA::Next), true);
                p.text(x.saturating_sub(6), y, "enter", fg(MUTED));
            } else {
                p.text(x, y, &format!("[ {l} ]"), fg(BORDER));
            }
        }
    }

    /// Draws the step's pane (or the welcome screen). Returns where the text cursor goes.
    pub fn draw_body(&self, p: &mut Painter, lay: &Layout, ms: u128) -> Option<(u16, u16)> {
        let r = lay.pane;
        match self.step {
            Step::Welcome => {
                self.draw_welcome(p, r);
                None
            }
            Step::Disk => self.pane(p, r, "where to install", None, |p, i| self.draw_disk(p, i)),
            Step::Wifi => self.pane(p, r, "wi-fi", None, |p, i| self.draw_wifi(p, i, ms)),
            Step::Region => self.pane(p, r, "region and keyboard", None, |p, i| self.draw_region(p, i, ms)),
            Step::You => self.pane(p, r, "about you", None, |p, i| self.draw_you(p, i)),
            Step::Confirm => self.pane(p, r, "ready to install", Some(RED), |p, i| self.draw_confirm(p, i)),
            Step::Install => {
                let c = if self.run.as_ref().is_some_and(|r| r.error.is_some()) { Some(RED) } else { None };
                self.pane(p, r, "installing tripppin", c, |p, i| self.draw_progress(p, i, ms))
            }
            Step::Done => self.pane(p, r, "all done", Some(GREEN), |p, i| self.draw_done(p, i)),
        }
    }

    fn pane(
        &self,
        p: &mut Painter,
        r: Rect,
        title: &str,
        color: Option<Color>,
        body: impl FnOnce(&mut Painter, Rect) -> Option<(u16, u16)>,
    ) -> Option<(u16, u16)> {
        let inner = p.pane(r, title, true, color, None, None, 1.0)?;
        body(p, inner)
    }

    fn draw_welcome(&self, p: &mut Painter, a: Rect) {
        let cols = ((a.height as usize).saturating_sub(14) * 2).clamp(14, 30).min(a.width as usize / 2);
        let logo = braille::braille(cols, 1.0, 1.0);
        let content_h = logo.len() as u16 + 10;
        let top = a.y + a.height.saturating_sub(content_h) / 2;
        let left = a.x + a.width.saturating_sub(cols as u16) / 2;
        for (r, line) in logo.iter().enumerate() {
            for (c, (ch, ink)) in line.iter().enumerate() {
                let color = match ink {
                    Ink::Spark => GREEN,
                    Ink::Ring => BRIGHT,
                    Ink::Blank => continue,
                };
                p.text(left + c as u16, top + r as u16, &ch.to_string(), fg(color));
            }
        }
        let mut y = top + logo.len() as u16 + 1;
        let centre = |s: &str| a.x + a.width.saturating_sub(s.chars().count() as u16) / 2;
        let t = "welcome to tripppin";
        p.text(centre(t), y, t, fg(BRIGHT).add_modifier(Modifier::BOLD));
        y += 1;
        let t = "tell your computer what you want. it does it.";
        p.text(centre(t), y, t, fg(MUTED));
        y += 2;
        let bw = 24u16;
        let gap = 4u16;
        let x0 = a.x + a.width.saturating_sub(bw * 2 + gap) / 2;
        for (i, (label, act)) in [("install tripppin", IA::Install), ("try it first", IA::Try)].into_iter().enumerate()
        {
            let r = Rect::new(x0 + i as u16 * (bw + gap), y, bw, 3);
            let act = Act::Inst(act);
            let lit = self.welcome_focus == i || p.is_hover(&act) || p.is_pressed(&act);
            let color = if lit { GREEN } else { BORDER };
            p.fill(r, if lit { SELECT } else { BG });
            let _ = p.pane(r, "", lit, Some(color), None, None, 1.0);
            let text = format!("[ {label} ]");
            let tw = text.chars().count() as u16;
            let st = if lit { on(BRIGHT, SELECT).add_modifier(Modifier::BOLD) } else { fg(TEXT) };
            p.text(r.x + (r.width - tw) / 2, r.y + 1, &text, st);
            p.hit(r, act);
        }
        let hint = "enter to choose   tab to switch   t to try";
        p.text(centre(hint), y + 4, hint, fg(MUTED));
    }

    fn draw_disk(&self, p: &mut Painter, a: Rect) -> Option<(u16, u16)> {
        let mut y = a.y;
        if !self.uefi {
            p.text(a.x, y, "this computer started in legacy (BIOS) mode", fg(RED).add_modifier(Modifier::BOLD));
            for (i, l) in wrap(
                "tripppin needs UEFI to start from its disk. restart, open the boot menu (often F12, F10 or Esc) and pick the UEFI entry for this USB stick, then come back.",
                a.width as usize,
            )
            .iter()
            .enumerate()
            {
                p.text(a.x, y + 2 + i as u16, l, fg(TEXT));
            }
            return None;
        }
        p.text(a.x, y, "pick the disk tripppin will live on", fg(TEXT));
        y += 2;
        if self.disks.is_empty() {
            p.text(a.x, y, "no internal disk of at least 8 GB was found", fg(AMBER));
            p.text(a.x, y + 1, "the USB stick you started from is never offered", fg(MUTED));
            return None;
        }
        for (i, d) in self.disks.iter().enumerate().take(((a.height.saturating_sub(4)) / 3) as usize) {
            let act = Act::Inst(IA::Disk(i));
            let sel = i == self.disk_sel;
            let row = Rect::new(a.x, y, a.width, 2);
            p.row(row, act, sel);
            p.text(a.x + 1, y, if sel { "●" } else { "○" }, fg(if sel { GREEN } else { MUTED }));
            let st = if sel { on(BRIGHT, SELECT).add_modifier(Modifier::BOLD) } else { fg(TEXT) };
            let w = p.text(a.x + 3, y, &d.model, if sel { st } else { fg(TEXT) });
            p.text(a.x + 3 + w + 2, y, &format!("{} GB", d.gb()), fg(if sel { GREEN } else { MUTED }));
            let c = if d.contents == "empty" { fg(MUTED) } else { fg(AMBER) };
            p.text(a.x + 3, y + 1, &d.contents, if sel { c.bg(SELECT) } else { c });
            y += 3;
        }
        let ny = a.y + a.height - 1;
        p.text(a.x, ny, "the USB stick you started from is never listed", fg(MUTED));
        None
    }

    fn draw_wifi(&self, p: &mut Painter, a: Rect, ms: u128) -> Option<(u16, u16)> {
        let mut y = a.y;
        p.text(a.x, y, "connect to the internet (optional)", fg(TEXT));
        let scan = if self.scanning { format!("{} looking", spinner(ms)) } else { "[ scan again ]".to_string() };
        let sx = a.x + a.width.saturating_sub(scan.chars().count() as u16);
        if self.scanning {
            p.text(sx, y, &scan, fg(AMBER));
        } else {
            p.button(sx, y, "scan again", Act::Inst(IA::NetScan), false);
        }
        y += 2;
        let rows = (a.height.saturating_sub(7)) as usize;
        if self.nets.is_empty() {
            p.text(a.x, y, if self.scanning { "searching for networks…" } else { "no networks found" }, fg(MUTED));
        }
        let start = scroll_start(self.net_sel, self.nets.len(), rows);
        for (k, n) in self.nets.iter().enumerate().skip(start).take(rows) {
            let sel = k == self.net_sel;
            let act = Act::Inst(IA::Net(k));
            p.row(Rect::new(a.x, y, a.width, 1), act, sel);
            let bg = if sel { SELECT } else { BG };
            p.text(a.x + 1, y, &signal(n.bars), on(GREEN, bg));
            p.text(a.x + 6, y, &n.name, on(if sel { BRIGHT } else { TEXT }, bg));
            let tag = match &self.net {
                NetState::Connected(s) if *s == n.name => Some(("✓ connected".to_string(), GREEN)),
                NetState::Connecting(s) if *s == n.name => Some((format!("{} connecting", spinner(ms)), AMBER)),
                _ if n.secured => Some(("secured".to_string(), MUTED)),
                _ => Some(("open".to_string(), MUTED)),
            };
            if let Some((t, c)) = tag {
                let tx = a.x + a.width.saturating_sub(t.chars().count() as u16 + 1);
                p.text(tx, y, &t, on(c, bg));
            }
            y += 1;
        }
        // The password line, right under the list.
        let by = (y + 1).min(a.y + a.height - 3);
        let mut cursor = None;
        if let Some(n) = self.nets.get(self.net_sel)
            && n.secured
            && !matches!(&self.net, NetState::Connected(s) if *s == n.name)
        {
            cursor = field(p, a.x, by, a.width.saturating_sub(14), "password", &self.net_pw, self.net_pw_focus, 0);
            if !self.net_pw.is_empty() {
                p.button(a.x + a.width - 12, by, "connect", Act::Inst(IA::NetConnect), true);
            }
        }
        let (msg, col) = match &self.net {
            NetState::Connected(s) => (format!("✓ connected to {s}; the installed system will remember it"), GREEN),
            NetState::Connecting(s) => (format!("{} connecting to {s}…", spinner(ms)), AMBER),
            NetState::Failed(e) => (format!("✗ {e}"), RED),
            NetState::Idle => ("you can skip this: tripppin installs without internet".to_string(), MUTED),
        };
        p.text(a.x, a.y + a.height - 1, &msg, fg(col));
        cursor
    }

    fn draw_region(&self, p: &mut Painter, a: Rect, ms: u128) -> Option<(u16, u16)> {
        let note = match &self.guess {
            Guess::Looking => (format!("{} looking up where you are…", spinner(ms)), AMBER),
            Guess::Found(z) => (format!("✓ guessed from your connection: {z}"), GREEN),
            Guess::Failed => ("could not guess; choose below".to_string(), MUTED),
            Guess::Idle => ("start typing to search either list".to_string(), MUTED),
        };
        p.text(a.x, a.y, &note.0, fg(note.1));
        let cw = a.width.saturating_sub(3) / 2;
        let mut cursor = None;
        let rows = a.height.saturating_sub(5) as usize;
        for col in 0..2usize {
            let x = a.x + col as u16 * (cw + 3);
            let focus = self.region_focus == col;
            let (title, filter) = if col == 0 { ("time zone", &self.tz_filter) } else { ("keyboard", &self.kb_filter) };
            p.text(x, a.y + 2, title, fg(if focus { BRIGHT } else { MUTED }).add_modifier(Modifier::BOLD));
            let fy = a.y + 3;
            p.fill(Rect::new(x, fy, cw, 1), if focus { HOVER } else { BAR });
            p.text(x, fy, "⌕", on(MUTED, if focus { HOVER } else { BAR }));
            let shown: String = filter
                .text
                .chars()
                .rev()
                .take(cw.saturating_sub(3) as usize)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            p.text(x + 2, fy, &shown, on(BRIGHT, if focus { HOVER } else { BAR }));
            p.hit(Rect::new(x, fy, cw, 1), Act::Inst(IA::Field(col)));
            if focus {
                cursor = Some((x + 2 + shown.chars().count() as u16, fy));
            }
            let (list, sel): (Vec<usize>, usize) = if col == 0 {
                (install::filter_zones(&self.zones, &filter.text), self.tz)
            } else {
                (install::filter_keyboards(&filter.text), self.kb)
            };
            let at = list.iter().position(|i| *i == sel).unwrap_or(0);
            let start = scroll_start(at, list.len(), rows);
            for (k, idx) in list.iter().enumerate().skip(start).take(rows) {
                let y = fy + 1 + (k - start) as u16;
                let selected = *idx == sel;
                let act = Act::Inst(if col == 0 { IA::Zone(*idx) } else { IA::Kb(*idx) });
                p.row(Rect::new(x, y, cw, 1), act, selected);
                let label = if col == 0 {
                    self.zones[*idx].name.replace('_', " ")
                } else {
                    format!("{}  {}", install::KEYBOARDS[*idx].1, install::KEYBOARDS[*idx].0)
                };
                let bg = if selected { SELECT } else { BG };
                p.text(x, y, if selected { "▌" } else { " " }, on(GREEN, bg));
                p.text(x + 2, y, &label, on(if selected { BRIGHT } else { TEXT }, bg));
            }
            if list.is_empty() {
                p.text(x, fy + 1, "nothing matches", fg(MUTED));
            }
        }
        cursor
    }

    fn draw_you(&self, p: &mut Painter, a: Rect) -> Option<(u16, u16)> {
        let mut cursor = None;
        let w = a.width;
        #[allow(clippy::type_complexity)]
        let rows: [(&str, &Input, Option<(String, Color)>); 5] = [
            ("your name", &self.name, None),
            (
                "user name",
                &self.user,
                Some(match self.user_problem() {
                    None => ("✓".into(), GREEN),
                    Some(_) if self.user.is_empty() && !self.user_edited && self.name.is_empty() => {
                        (String::new(), MUTED)
                    }
                    Some(e) => (format!("✗ {e}"), AMBER),
                }),
            ),
            ("password", &self.pass, None),
            (
                "again",
                &self.pass2,
                if self.pass2.is_empty() {
                    None
                } else if self.pass.text == self.pass2.text {
                    Some(("✓ matches".into(), GREEN))
                } else {
                    Some(("✗ not the same yet".into(), AMBER))
                },
            ),
            (
                "computer name",
                &self.host,
                Some(match self.host_problem() {
                    None => ("✓".into(), GREEN),
                    Some(e) => (format!("✗ {e}"), AMBER),
                }),
            ),
        ];
        let fw = w.saturating_sub(24).min(34);
        let mut y = a.y + 1;
        for (i, (label, input, status)) in rows.iter().enumerate() {
            let c = field(p, a.x, y, fw + 16, label, input, self.you_focus == i, i);
            if self.you_focus == i {
                cursor = c;
            }
            if let Some((t, col)) = status {
                p.text(a.x + fw + 18, y, t, fg(*col));
            }
            if i == 2 {
                // Strength, live.
                let (s, word) = install::password_strength(&self.pass.text);
                let bx = a.x + 16;
                p.bar(bx, y + 1, 12, f32::from(s) / 4.0, [MUTED, RED, AMBER, GREEN, GREEN][s as usize]);
                p.text(bx + 14, y + 1, word, fg([MUTED, RED, AMBER, GREEN, GREEN][s as usize]));
                y += 1;
            }
            y += 2;
        }
        let note = "the computer name is how it shows up on your network";
        p.text(a.x, a.y + a.height - 1, note, fg(MUTED));
        cursor
    }

    fn draw_confirm(&self, p: &mut Painter, a: Rect) -> Option<(u16, u16)> {
        let d = self.disk()?;
        let mut y = a.y + 1;
        let t = format!("Everything on {} {} GB will be erased.", d.model, d.gb());
        for l in wrap(&t, a.width as usize) {
            p.text(a.x, y, &l, fg(RED).add_modifier(Modifier::BOLD));
            y += 1;
        }
        if d.contents != "empty" {
            p.text(a.x, y, &format!("it holds: {}", d.contents), fg(AMBER));
        }
        y += 2;
        let rows = [
            ("you", format!("{} ({})", self.name.text.trim(), self.user.text)),
            ("computer", self.host.text.clone()),
            ("time zone", self.zone_name().replace('_', " ")),
            ("keyboard", install::KEYBOARDS[self.kb].1.to_string()),
        ];
        for (k, v) in rows {
            p.text(a.x, y, k, fg(MUTED));
            p.text(a.x + 12, y, &v, fg(TEXT));
            y += 1;
        }
        let act = Act::Inst(IA::Erase);
        let label = "erase and install";
        let w = label.len() as u16 + 4;
        let bx = a.x + (a.width.saturating_sub(w)) / 2;
        let by = a.y + a.height - 1;
        let st = if p.is_pressed(&act) {
            on(BG, RED).add_modifier(Modifier::BOLD)
        } else if p.is_hover(&act) {
            on(BRIGHT, RED).add_modifier(Modifier::BOLD)
        } else {
            fg(RED).add_modifier(Modifier::BOLD)
        };
        p.text(bx, by, &format!("[ {label} ]"), st);
        p.hit(Rect::new(bx, by, w, 1), act);
        p.text(a.x, by, "enter", fg(MUTED));
        None
    }

    fn draw_progress(&self, p: &mut Painter, a: Rect, ms: u128) -> Option<(u16, u16)> {
        let run = self.run.as_ref()?;
        let mut y = a.y;
        for (i, (_, label, _)) in install::STEPS.iter().enumerate() {
            let (mark, col) = match run.steps[i] {
                StepState::Done => ("[x]", GREEN),
                StepState::Running => ("[~]", AMBER),
                StepState::Waiting => ("[ ]", MUTED),
            };
            p.text(a.x, y, mark, fg(col));
            let tcol = match run.steps[i] {
                StepState::Waiting => MUTED,
                StepState::Running => BRIGHT,
                StepState::Done => TEXT,
            };
            let w = p.text(a.x + 4, y, label, fg(tcol));
            if run.steps[i] == StepState::Running {
                if i == 2 {
                    p.text(
                        a.x + 5 + w,
                        y,
                        &format!("{}%", install::system_percent(run.shown.round() as u8)),
                        fg(AMBER),
                    );
                } else {
                    p.text(a.x + 5 + w, y, spinner(ms), fg(AMBER));
                }
            }
            y += 1;
        }
        y += 1;
        let pct = format!("{:>3}%", run.shown.round() as u8);
        let bw = a.width.saturating_sub(6);
        p.bar(a.x, y, bw, run.shown / 100.0, if run.error.is_some() { RED } else { GREEN });
        p.text(a.x + bw + 2, y, &pct, fg(BRIGHT));
        y += 2;
        if let Some(e) = &run.error {
            for l in wrap(&format!("something went wrong: {e}"), a.width as usize).into_iter().take(3) {
                p.text(a.x, y, &l, fg(RED));
                y += 1;
            }
            p.text(a.x, y, "your disk may be half written; nothing else was touched", fg(MUTED));
            let bx = a.x;
            p.button(bx, a.y + a.height - 1, "back and try again", Act::Inst(IA::Retry), true);
            p.text(bx + 24, a.y + a.height - 1, "details: /tmp/trip-install.log", fg(MUTED));
            return None;
        }
        let cur = run.steps.iter().position(|s| *s == StepState::Running).unwrap_or(0);
        p.text(a.x, y, install::STEPS[cur].2, fg(TEXT));
        if !run.info.is_empty() {
            p.text(a.x, y + 1, &run.info, fg(MUTED));
        }
        p.text(
            a.x,
            a.y + a.height - 1,
            &format!("{}   this can't be cancelled: the disk is being written", duration_words(run.started.elapsed())),
            fg(MUTED),
        );
        None
    }

    fn draw_done(&self, p: &mut Painter, a: Rect) -> Option<(u16, u16)> {
        p.text(a.x, a.y + 1, "✓ tripppin is installed", fg(GREEN).add_modifier(Modifier::BOLD));
        p.text(a.x, a.y + 3, "Take out the USB stick, then restart.", fg(BRIGHT));
        p.text(a.x, a.y + 4, "you will land on your own home screen, signed in as", fg(MUTED));
        p.text(a.x, a.y + 5, &format!("{} · no password needed at the console.", self.user.text), fg(MUTED));
        let act = Act::Inst(IA::Restart);
        let lit = p.is_hover(&act) || p.is_pressed(&act);
        let st = if lit { on(BG, GREEN) } else { on(GREEN, SELECT) }.add_modifier(Modifier::BOLD);
        let w = 13u16;
        p.text(a.x, a.y + a.height - 1, "[ restart ]", st);
        p.hit(Rect::new(a.x, a.y + a.height - 1, w - 2, 1), act);
        p.text(a.x + 14, a.y + a.height - 1, "enter", fg(MUTED));
        None
    }
}

/// A labelled one-line field. Returns where the cursor goes.
#[allow(clippy::too_many_arguments)]
fn field(
    p: &mut Painter,
    x: u16,
    y: u16,
    w: u16,
    label: &str,
    inp: &Input,
    focus: bool,
    idx: usize,
) -> Option<(u16, u16)> {
    let lw = 16u16;
    p.text(x, y, label, fg(if focus { BRIGHT } else { MUTED }));
    let bw = w.saturating_sub(lw).max(4);
    let bg = if focus { HOVER } else { BAR };
    let r = Rect::new(x + lw, y, bw, 1);
    p.fill(r, bg);
    let shown = inp.shown();
    let n = shown.chars().count();
    let keep = bw.saturating_sub(1) as usize;
    let tail: String = shown.chars().skip(n.saturating_sub(keep)).collect();
    p.text(r.x + 1, y, &tail, on(BRIGHT, bg));
    p.hit(Rect::new(x, y, lw + bw, 1), Act::Inst(IA::Field(idx)));
    focus.then(|| (r.x + 1 + tail.chars().count() as u16, y))
}

/// Copies `src` into `dst` inside `r`, shifted `dx` columns and faded to `t`.
pub fn composite(dst: &mut Buffer, src: &Buffer, r: Rect, dx: i32, t: f32) {
    for y in r.y..r.y + r.height {
        for x in r.x..r.x + r.width {
            let sx = i32::from(x) - dx;
            let Some(d) = dst.cell_mut((x, y)) else { continue };
            if sx < i32::from(r.x) || sx >= i32::from(r.x + r.width) {
                d.reset();
                d.set_bg(BG);
                continue;
            }
            if let Some(s) = src.cell((sx as u16, y)) {
                *d = s.clone();
                d.set_fg(dim(s.fg, t));
                if s.bg != BG && s.bg != Color::Reset {
                    d.set_bg(dim(s.bg, t.max(0.0)));
                }
            }
        }
    }
}

// ---- the app side --------------------------------------------------------------------------

fn root_cmd(bin: &str) -> Command {
    crate::quiet::root(bin)
}

impl App {
    fn inst_online(&self) -> bool {
        install::online()
    }

    /// Entering the installer view: look at the disks.
    pub fn inst_open(&mut self) {
        if self.inst.disks.is_empty() && matches!(self.inst.step, Step::Welcome | Step::Disk) {
            self.inst_reload();
        }
        if self.inst.zones.is_empty() {
            self.inst.load_zones(install::zones());
        }
    }

    pub fn inst_reload(&mut self) {
        let uefi = install::booted_uefi() || std::env::var_os("TRIP_INSTALLER").is_some();
        self.inst.load_disks(install::discover_here(), uefi);
    }

    pub fn inst_key(&mut self, k: KeyEvent) {
        let (online, has_wifi) = (self.inst_online(), sysx::wifi_device().is_some());
        let eff = self.inst.key(k, online, has_wifi);
        self.inst_eff(eff);
    }

    pub fn inst_click(&mut self, a: IA) {
        let (online, has_wifi) = (self.inst_online(), sysx::wifi_device().is_some());
        let eff = self.inst.click(a, online, has_wifi);
        self.inst_eff(eff);
    }

    fn inst_eff(&mut self, eff: Eff) {
        match eff {
            Eff::None => {}
            Eff::Scan => {
                self.inst.scanning = true;
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(Msg::InstNets(sysx::wifi_networks()));
                });
            }
            Eff::Guess => {
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(Msg::InstZone(install::guess_timezone()));
                });
            }
            Eff::Connect(ssid, pw) => {
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let r = sysx::wifi_connect(&ssid, Some(&pw));
                    let _ = tx.send(Msg::InstConnect(ssid, r));
                });
            }
            Eff::Keyboard(l) => {
                std::thread::spawn(move || {
                    let (layout, variant) = install::xkb(&l);
                    let _ = Command::new("swaymsg")
                        .stdin(Stdio::null())
                        .args(["input", "type:keyboard", "xkb_layout", layout, "xkb_variant", variant])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                });
            }
            Eff::Try => self.go(View::Home),
            Eff::Restart => {
                std::thread::spawn(|| {
                    let _ = root_cmd("/sbin/reboot").stdout(Stdio::null()).stderr(Stdio::null()).status();
                });
            }
            Eff::Run => self.inst_run(),
        }
        self.dirty = true;
    }

    fn inst_run(&mut self) {
        let Some(plan) = self.inst.plan() else { return };
        let mut password = self.inst.pass.take();
        self.inst.pass2.take();
        if cfg!(test) {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let bin = std::env::var("TRIP_INSTALL_CMD").unwrap_or_else(|_| "/usr/bin/trip-install".into());
            let mut cmd = root_cmd(&bin);
            cmd.args(plan.args()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send(Msg::InstLine(Line::Error(format!("could not start the installer: {e}"))));
                    let _ = tx.send(Msg::InstExit(None));
                    return;
                }
            };
            // The password goes down a pipe, never onto a command line or into a file.
            if let Some(mut si) = child.stdin.take() {
                let _ = writeln!(si, "{password}");
            }
            password.clear();
            if let Some(out) = child.stdout.take() {
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(line) = install::parse_line(&l)
                        && tx.send(Msg::InstLine(line)).is_err()
                    {
                        return;
                    }
                }
            }
            let code = child.wait().ok().and_then(|s| s.code());
            let _ = tx.send(Msg::InstExit(code));
        });
    }

    pub fn inst_msg_line(&mut self, l: Line) {
        if let Some(r) = &mut self.inst.run {
            r.apply(l);
        }
        self.dirty = true;
    }

    pub fn inst_msg_exit(&mut self, code: Option<i32>) {
        if let Some(r) = &mut self.inst.run
            && !r.done
            && r.error.is_none()
        {
            r.error = Some(format!(
                "the installer stopped unexpectedly (exit {})",
                code.map_or("?".into(), |c| c.to_string())
            ));
        }
        self.dirty = true;
    }

    /// Smooth the bar and move on once it reaches the end.
    pub fn inst_tick(&mut self) {
        let Some(r) = &mut self.inst.run else { return };
        let now = Instant::now();
        let dt = now.duration_since(r.last).as_secs_f32().min(0.5);
        r.last = now;
        if r.ease(dt) {
            self.dirty = true;
        }
        if r.done && r.shown >= 99.5 {
            let at = *r.finished_at.get_or_insert(now);
            if now.duration_since(at) > Duration::from_millis(700) && self.inst.step == Step::Install {
                self.inst.run = None;
                self.inst.goto(Step::Done, 1);
                self.dirty = true;
            }
        }
    }

    pub fn inst_animating(&self) -> Option<Duration> {
        if self.view != View::Install {
            return None;
        }
        if self.inst.sliding().is_some() {
            return Some(Duration::from_millis(16));
        }
        if self.inst.busy() {
            return Some(Duration::from_millis(33));
        }
        None
    }

    pub fn draw_install(&mut self, p: &mut Painter, area: Rect) {
        let lay = self.inst.layout(area);
        let ms = self.started.elapsed().as_millis();
        self.inst.draw_dots(p, area);
        let mut cursor = None;
        if let Some(t) = self.inst.sliding() {
            let e = ease_out(t);
            let dir = self.inst.slide.map_or(1, |s| i32::from(s.1));
            let full = p.area;
            let mut scratch = Buffer::empty(full);
            scratch.set_style(full, fg(TEXT));
            let mut hits = Vec::new();
            let mut sp = Painter { buf: &mut scratch, hits: &mut hits, hover: None, pressed: None, area: full };
            let _ = self.inst.draw_body(&mut sp, &lay, ms);
            let dx = dir * ((1.0 - e) * 16.0).round() as i32;
            composite(p.buf, &scratch, lay.pane, dx, 0.25 + 0.75 * e);
        } else {
            cursor = self.inst.draw_body(p, &lay, ms);
        }
        self.inst.draw_nav(p, &lay);
        self.cursor = cursor;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::{App, Msg, buffer_text};
    use crossterm::event::{Event, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
    use std::sync::mpsc::channel;

    fn disks() -> Vec<Disk> {
        vec![
            Disk {
                name: "nvme0n1".into(),
                model: "Samsung SSD 980".into(),
                bytes: 512_110_190_592,
                contents: "Windows (ntfs) · 2 partitions".into(),
            },
            Disk {
                name: "sda".into(),
                model: "ATA WDC WD10".into(),
                bytes: 1_000_204_886_016,
                contents: "empty".into(),
            },
        ]
    }

    fn app() -> App {
        let (tx, _rx) = channel();
        let mut a = App::new(tx, (120, 34));
        a.boot = None;
        a.live = true;
        a.inst.load_disks(disks(), true);
        a.inst.load_zones(vec![
            Zone { name: "Asia/Kolkata".into(), country: "IN".into() },
            Zone { name: "Europe/Berlin".into(), country: "DE".into() },
            Zone { name: "UTC".into(), country: "ZZ".into() },
        ]);
        a.view = View::Install;
        a.inst.slide = None;
        a
    }

    /// Every step must draw at any window size and any number of disks without panicking:
    /// a crash here sends the person back to a bare terminal in the middle of installing.
    #[test]
    fn every_step_draws_at_every_size() {
        let long = Disk {
            name: "nvme1n1".into(),
            model: "A Very Long Vendor Name With Many Words Solid State Drive 9000 Pro Max".into(),
            bytes: 4_000_000_000_000,
            contents: "Linux (ext4) · Windows (ntfs) · something else · 9 partitions".into(),
        };
        let sets: Vec<Vec<Disk>> = vec![vec![], disks()[..1].to_vec(), disks(), vec![long.clone(); 8]];
        let steps =
            [Step::Welcome, Step::Disk, Step::Wifi, Step::Region, Step::You, Step::Confirm, Step::Install, Step::Done];
        let widths = [1u16, 2, 5, 10, 20, 30, 40, 59, 60, 61, 79, 80, 81, 100, 120, 160, 200, 300];
        let heights = [1u16, 2, 4, 8, 12, 15, 16, 17, 20, 24, 30, 40, 60, 100];
        for set in &sets {
            for step in steps {
                for &w in &widths {
                    for &h in &heights {
                        let mut a = app();
                        a.inst.load_disks(set.clone(), true);
                        a.inst.step = step;
                        a.inst.slide = None;
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let _ = a.render(w, h);
                        }));
                        assert!(r.is_ok(), "{step:?} with {} disks panicked at {w}x{h}", set.len());
                    }
                }
            }
        }
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn shot(a: &mut App) -> String {
        a.inst.slide = None;
        buffer_text(&a.render(120, 34))
    }

    fn dump(name: &str, body: &str) {
        if let Some(dir) = std::env::var_os("TRIP_DUMP_DIR") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(std::path::Path::new(&dir).join(name), body);
        }
    }

    fn center(a: &App, act: &Act) -> (u16, u16) {
        let h = a.hits.iter().rev().find(|h| &h.act == act).unwrap_or_else(|| panic!("no hit for {act:?}"));
        (h.rect.x + h.rect.width / 2, h.rect.y)
    }

    fn click(a: &mut App, act: IA) {
        a.inst.slide = None;
        a.render(120, 34);
        let (x, y) = center(a, &Act::Inst(act));
        let ev = |kind| Msg::Term(Event::Mouse(MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE }));
        a.on_msg(ev(MouseEventKind::Down(MouseButton::Left)));
        a.render(120, 34);
        a.on_msg(ev(MouseEventKind::Up(MouseButton::Left)));
    }

    fn type_text(a: &mut App, s: &str) {
        for c in s.chars() {
            a.on_msg(Msg::Term(Event::Key(key(KeyCode::Char(c)))));
        }
    }

    #[test]
    fn welcome_has_logo_and_two_big_buttons() {
        let mut a = app();
        let t = shot(&mut a);
        dump("1-welcome.txt", &t);
        for want in ["welcome to tripppin", "[ install tripppin ]", "[ try it first ]", "install"] {
            assert!(t.contains(want), "missing {want:?}\n{t}");
        }
        assert!(t.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c)));
        // Try goes to the normal home: no install tab on top, just a button in the status line.
        click(&mut a, IA::Try);
        assert_eq!(a.view, View::Home);
        let t = shot(&mut a);
        assert!(!t.lines().next().unwrap().contains("install"));
        assert!(t.lines().last().unwrap().contains("[ install ]"));
        // The button comes back to the wizard.
        a.act(Act::View(View::Install));
        assert_eq!(a.view, View::Install);
        assert_eq!(a.inst.step, Step::Welcome);
    }

    #[test]
    fn walks_the_whole_wizard_with_the_mouse_and_keyboard() {
        let mut a = app();
        click(&mut a, IA::Install);
        assert_eq!(a.inst.step, Step::Disk);
        let t = shot(&mut a);
        dump("2-disk.txt", &t);
        for want in [
            "┤ where to install ├",
            "Samsung SSD 980",
            "512 GB",
            "Windows (ntfs) · 2 partitions",
            "empty",
            "1000 GB",
            "[ next ]",
            "[ back ]",
        ] {
            assert!(t.contains(want), "missing {want:?}\n{t}");
        }
        // The first (largest-first order is the caller's) disk is selected; click the second.
        click(&mut a, IA::Disk(1));
        assert_eq!(a.inst.disk_sel, 1);
        // Next: no Wi-Fi device in the test machine, so the Wi-Fi step is skipped.
        a.inst.wifi_skipped = true;
        click(&mut a, IA::Next);
        assert_eq!(a.inst.step, Step::Region);
        let t = shot(&mut a);
        dump("4-region.txt", &t);
        for want in ["┤ region and keyboard ├", "time zone", "keyboard", "Europe/Berlin", "English (US)"] {
            assert!(t.contains(want), "missing {want:?}\n{t}");
        }
        // Typing searches the focused list and moves the selection.
        type_text(&mut a, "berl");
        assert_eq!(a.inst.zone_name(), "Europe/Berlin");
        a.on_msg(Msg::Term(Event::Key(key(KeyCode::Tab))));
        type_text(&mut a, "german");
        assert_eq!(a.inst.kb_layout(), "de");
        a.on_msg(Msg::Term(Event::Key(key(KeyCode::Enter))));
        assert_eq!(a.inst.step, Step::You);
        // The user name follows the full name until edited.
        type_text(&mut a, "Ann Lee");
        assert_eq!(a.inst.user.text, "ann");
        assert!(!a.inst.can_next());
        let t = shot(&mut a);
        dump("5-you.txt", &t);
        for want in ["┤ about you ├", "your name", "Ann Lee", "user name", "✓", "tripppin"] {
            assert!(t.contains(want), "missing {want:?}\n{t}");
        }
        a.on_msg(Msg::Term(Event::Key(key(KeyCode::Tab))));
        a.on_msg(Msg::Term(Event::Key(key(KeyCode::Tab))));
        type_text(&mut a, "hunter22");
        a.on_msg(Msg::Term(Event::Key(key(KeyCode::Tab))));
        type_text(&mut a, "hunter2");
        let t = shot(&mut a);
        assert!(t.contains("not the same yet"), "{t}");
        assert!(!a.inst.can_next());
        type_text(&mut a, "2");
        let t = shot(&mut a);
        dump("5-you-valid.txt", &t);
        assert!(t.contains("✓ matches") && t.contains("okay"), "{t}");
        assert!(!t.contains("hunter"), "passwords are masked");
        assert!(a.inst.can_next());
        click(&mut a, IA::Next);
        assert_eq!(a.inst.step, Step::Confirm);
        let t = shot(&mut a);
        dump("6-confirm.txt", &t);
        for want in [
            "Everything on ATA WDC WD10 1000 GB will be erased.",
            "[ erase and install ]",
            "Ann Lee (ann)",
            "Europe/Berlin",
            "German",
        ] {
            assert!(t.contains(want), "missing {want:?}\n{t}");
        }
        // Enter right after arriving is ignored; the click is deliberate.
        a.on_msg(Msg::Term(Event::Key(key(KeyCode::Enter))));
        assert_eq!(a.inst.step, Step::Confirm);
        click(&mut a, IA::Erase);
        assert_eq!(a.inst.step, Step::Install);
        // The password is gone from the wizard once it is on its way.
        assert!(a.inst.pass.is_empty() && a.inst.pass2.is_empty());
    }

    #[test]
    fn state_machine_orders_and_skips() {
        let mut w = Wizard::new();
        w.load_disks(disks(), true);
        w.load_zones(vec![Zone { name: "UTC".into(), country: "ZZ".into() }]);
        assert_eq!(w.step, Step::Welcome);
        assert!(w.prev_step().is_none() && !w.can_back());
        assert_eq!(w.click(IA::Install, false, true), Eff::None);
        assert_eq!(w.step, Step::Disk);
        // Offline with a Wi-Fi adapter: the Wi-Fi step, with a scan.
        assert_eq!(w.advance(false, true), Eff::Scan);
        assert_eq!(w.step, Step::Wifi);
        assert_eq!(w.advance(false, true), Eff::None);
        assert_eq!(w.step, Step::Region);
        w.back();
        assert_eq!(w.step, Step::Wifi);
        w.back();
        assert_eq!(w.step, Step::Disk);
        // Online: Wi-Fi is skipped, and the time zone is looked up.
        assert_eq!(w.advance(true, true), Eff::Guess);
        assert_eq!(w.step, Step::Region);
        w.back();
        assert_eq!(w.step, Step::Disk, "back skips the skipped step too");
        // No disk, no way on.
        let mut e = Wizard::new();
        e.load_disks(vec![], true);
        e.step = Step::Disk;
        assert!(!e.can_next());
        let mut b = Wizard::new();
        b.load_disks(disks(), false);
        b.step = Step::Disk;
        assert!(!b.can_next(), "not UEFI");
    }

    #[test]
    fn region_guess_applies_unless_the_person_chose() {
        let mut w = Wizard::new();
        w.load_zones(vec![
            Zone { name: "Europe/Berlin".into(), country: "DE".into() },
            Zone { name: "UTC".into(), country: "ZZ".into() },
        ]);
        w.guess = Guess::Looking;
        w.guessed(Some("Europe/Berlin".into()));
        assert_eq!(w.zone_name(), "Europe/Berlin");
        assert_eq!(w.kb_layout(), "de");
        assert_eq!(w.guess, Guess::Found("Europe/Berlin".into()));
        let mut w2 = Wizard::new();
        w2.load_zones(vec![
            Zone { name: "Europe/Berlin".into(), country: "DE".into() },
            Zone { name: "UTC".into(), country: "ZZ".into() },
        ]);
        w2.region_touched = true;
        w2.guessed(Some("Europe/Berlin".into()));
        assert_eq!(w2.zone_name(), "UTC");
        let mut w3 = Wizard::new();
        w3.guessed(None);
        assert_eq!(w3.guess, Guess::Failed);
    }

    #[test]
    fn wifi_screen_scans_connects_and_shows_state() {
        let mut a = app();
        a.inst.step = Step::Wifi;
        a.inst.has_wifi = true;
        a.inst.scanning = true;
        let t = shot(&mut a);
        assert!(t.contains("looking") && t.contains("searching for networks"), "{t}");
        a.on_msg(Msg::InstNets(vec![
            Network { name: "home-5g".into(), secured: true, bars: 4, connected: false },
            Network { name: "cafe".into(), secured: false, bars: 2, connected: false },
        ]));
        let t = shot(&mut a);
        dump("3-wifi.txt", &t);
        for want in ["┤ wi-fi ├", "home-5g", "secured", "cafe", "open", "[ skip ]", "[ scan again ]"] {
            assert!(t.contains(want), "missing {want:?}\n{t}");
        }
        // Picking a secured network asks for the password; typing is masked.
        click(&mut a, IA::Net(0));
        assert!(a.inst.net_pw_focus);
        type_text(&mut a, "secret99");
        let t = shot(&mut a);
        assert!(t.contains("password  ") && t.contains("••••••••") && t.contains("[ connect ]"), "{t}");
        assert!(!t.contains("secret99"));
        let eff = a.inst.key(key(KeyCode::Enter), false, true);
        assert_eq!(eff, Eff::Connect("home-5g".into(), "secret99".into()));
        let t = shot(&mut a);
        assert!(t.contains("connecting"), "{t}");
        // A wrong password says so and keeps the field.
        a.on_msg(Msg::InstConnect("home-5g".into(), Err("Operation failed".into())));
        let t = shot(&mut a);
        assert!(t.contains("✗ could not connect; check the password"), "{t}");
        assert!(a.inst.net_pw_focus);
        // Success.
        a.on_msg(Msg::InstConnect("home-5g".into(), Ok(())));
        let t = shot(&mut a);
        dump("3-wifi-connected.txt", &t);
        assert!(t.contains("✓ connected to home-5g") && t.contains("[ next ]"), "{t}");
        // An open network connects at once.
        let eff = a.inst.pick_net(1);
        assert_eq!(eff, Eff::Connect("cafe".into(), String::new()));
    }

    #[test]
    fn progress_screen_ticks_through_the_steps() {
        let mut a = app();
        a.inst.step = Step::Install;
        a.inst.run = Some(Run::new());
        a.inst.user = Input::new("ann");
        let t = shot(&mut a);
        assert!(t.contains("[~] partition the disk") && t.contains("[ ] copy system"), "{t}");
        let r = a.inst.run.as_mut().unwrap();
        for l in [
            "STEP partition",
            "PROGRESS 5",
            "STEP format",
            "PROGRESS 15",
            "STEP system",
            "PROGRESS 50",
            "INFO (115/230) Installing mesa",
        ] {
            r.apply(install::parse_line(l).unwrap());
        }
        r.shown = 50.0;
        let t = shot(&mut a);
        dump("7-progress.txt", &t);
        for want in [
            "┤ installing tripppin ├",
            "[x] partition the disk",
            "[x] format",
            "[~] copy system 50%",
            "[ ] bootloader",
            "[ ] your account",
            " 50%",
            "unpacking tripppin onto the disk",
            "(115/230) Installing mesa",
            "can't be cancelled",
        ] {
            assert!(t.contains(want), "missing {want:?}\n{t}");
        }
        assert!(t.contains('▌') || t.contains('█'));
        // No Back while writing.
        assert!(!a.inst.can_back());
        a.on_msg(Msg::Term(Event::Key(key(KeyCode::Esc))));
        assert_eq!(a.inst.step, Step::Install);
        // The bar eases rather than jumping.
        let r = a.inst.run.as_mut().unwrap();
        r.target = 80;
        assert!(r.ease(0.05));
        assert!(r.shown > 50.0 && r.shown < 80.0);
        for _ in 0..100 {
            r.ease(0.1);
        }
        assert_eq!(r.shown, 80.0);
        // Finishing moves on to the done screen.
        a.on_msg(Msg::InstLine(Line::Done));
        a.inst.run.as_mut().unwrap().shown = 100.0;
        a.inst.run.as_mut().unwrap().finished_at = Some(Instant::now() - Duration::from_secs(2));
        a.inst_tick();
        assert_eq!(a.inst.step, Step::Done);
        let t = shot(&mut a);
        dump("8-done.txt", &t);
        for want in ["all done", "Take out the USB stick", "[ restart ]", "ann"] {
            assert!(t.contains(want), "missing {want:?}\n{t}");
        }
    }

    #[test]
    fn a_failed_install_says_so_and_offers_a_way_back() {
        let mut a = app();
        a.inst.step = Step::Install;
        a.inst.run = Some(Run::new());
        a.on_msg(Msg::InstLine(Line::Error("the disk is smaller than 8 GB".into())));
        a.on_msg(Msg::InstExit(Some(1)));
        let t = shot(&mut a);
        dump("7-failed.txt", &t);
        assert!(
            t.contains("something went wrong: the disk is smaller than 8 GB") && t.contains("[ back and try again ]"),
            "{t}"
        );
        assert!(a.inst.can_back());
        click(&mut a, IA::Retry);
        assert_eq!(a.inst.step, Step::You);
        // A crash with no message is reported too.
        let mut b = app();
        b.inst.step = Step::Install;
        b.inst.run = Some(Run::new());
        b.on_msg(Msg::InstExit(Some(137)));
        assert!(b.inst.run.as_ref().unwrap().error.as_ref().unwrap().contains("137"));
    }

    #[test]
    fn not_uefi_is_explained() {
        let mut a = app();
        a.inst.load_disks(disks(), false);
        a.inst.step = Step::Disk;
        let t = shot(&mut a);
        dump("2-disk-bios.txt", &t);
        assert!(t.contains("legacy (BIOS) mode") && t.contains("UEFI"), "{t}");
        assert!(!a.hits.iter().any(|h| h.act == Act::Inst(IA::Next)));
    }

    #[test]
    fn steps_slide_in_and_settle() {
        let mut a = app();
        click(&mut a, IA::Install);
        assert!(a.inst.sliding().is_some());
        assert!(a.inst_animating().is_some());
        a.render(120, 34);
        let moving = buffer_text(&a.render(120, 34));
        a.inst.slide = Some((Instant::now() - Duration::from_secs(1), 1));
        assert!(a.inst.sliding().is_none());
        let settled = buffer_text(&a.render(120, 34));
        assert_ne!(moving, settled, "mid-slide frame differs from the settled one");
        assert!(settled.contains("┤ where to install ├"));
    }

    #[test]
    fn easing_and_scrolling_helpers() {
        assert_eq!(scroll_start(0, 100, 10), 0);
        assert_eq!(scroll_start(50, 100, 10), 45);
        assert_eq!(scroll_start(99, 100, 10), 90);
        assert_eq!(scroll_start(3, 5, 10), 0);
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.5) > 0.5);
        assert_eq!(step_in(&[2, 5, 9], 5, true), Some(9));
        assert_eq!(step_in(&[2, 5, 9], 9, true), None);
        assert_eq!(step_in(&[2, 5, 9], 2, false), None);
        assert_eq!(step_in(&[2, 5, 9], 7, true), Some(2));
    }
}
