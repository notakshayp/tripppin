//! The installer: the live ISO's first screen. Numbered steps (01 DISK to 06 INSTALL) down a
//! rail, big readable choices, a confirmation that names the disk, a progress view that follows
//! the backend (`trip-install`) and a DONE page with RESTART. Everything the old text wizard
//! checked is still checked here; the pure rules live in `trip::install`, the step order and
//! gating in [`Wizard`], and the screen only draws it.
//!
//! `TRIPPPIN_INSTALL_DEMO=1` runs it on fake disks and a fake installer (for previews on a
//! Mac); `TRIPPPIN_INSTALL_AT=<step>` opens a demo on that step.

use crate::kit::{self, El, Key};
use crate::spring::Spring;
use crate::theme::Caps;
use crate::theme::{self, Mode, Palette, label_bold, label_font, ui, ui_bold};
use iced::futures::channel::{mpsc, oneshot};
use iced::widget::{Space, button, column, container, row, scrollable, svg, text, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, Task, keyboard, window};
use std::io::{BufRead, Write};
use std::process::Stdio;
use std::time::{Duration, Instant};
use trip::install::{self, Disk, Line, Plan, StepState, Zone};
use trip::sysx::{self, Network};

const LOG_PATH: &str = "/tmp/trip-install.log";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

impl Step {
    /// The number on the rail.
    fn number(self) -> Option<usize> {
        Some(match self {
            Step::Disk => 1,
            Step::Wifi => 2,
            Step::Region => 3,
            Step::You => 4,
            Step::Confirm => 5,
            Step::Install => 6,
            _ => return None,
        })
    }
}

const RAIL: [(Step, &str); 6] = [
    (Step::Disk, "Disk"),
    (Step::Wifi, "Network"),
    (Step::Region, "Region"),
    (Step::You, "You"),
    (Step::Confirm, "Check"),
    (Step::Install, "Install"),
];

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

/// Things the screen does on the wizard's behalf.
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

/// The installer running (or having run).
pub struct Run {
    pub steps: [StepState; 5],
    pub target: u8,
    pub shown: f32,
    pub info: String,
    pub started: Instant,
    pub error: Option<String>,
    pub done: bool,
    pub finished_at: Option<Instant>,
    pub log: Vec<String>,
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
            error: None,
            done: false,
            finished_at: None,
            log: Vec::new(),
        }
    }

    pub fn apply(&mut self, l: Line) {
        match l {
            Line::Step(n) => {
                self.log.push(format!("STEP {n}"));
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
            Line::Progress(n) => {
                self.log.push(format!("PROGRESS {n}"));
                self.target = self.target.max(n);
            }
            Line::Info(t) => {
                self.log.push(t.clone());
                self.info = t;
            }
            Line::Error(e) => {
                self.log.push(format!("ERROR {e}"));
                self.error = Some(e);
            }
            Line::Done => {
                self.log.push("DONE".into());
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

    /// The backend ended without saying DONE or ERROR.
    pub fn exited(&mut self, code: Option<i32>) {
        if !self.done && self.error.is_none() {
            self.error = Some(format!(
                "the installer stopped unexpectedly (exit {})",
                code.map_or("?".into(), |c| c.to_string())
            ));
        }
    }
}

/// All the choices, and the rules about what may happen next. No drawing in here.
pub struct Wizard {
    pub step: Step,
    pub arrived: Instant,
    pub uefi: bool,
    pub disks: Vec<Disk>,
    pub disk_sel: usize,
    pub wifi_skipped: bool,
    pub nets: Vec<Network>,
    pub scanning: bool,
    pub net_sel: usize,
    pub net_pw: String,
    pub net_pw_focus: bool,
    pub net: NetState,
    pub zones: Vec<Zone>,
    pub tz: usize,
    pub tz_filter: String,
    pub kb: usize,
    pub kb_filter: String,
    pub region_focus: usize,
    pub region_touched: bool,
    pub guess: Guess,
    pub name: String,
    pub user: String,
    pub pass: String,
    pub pass2: String,
    pub host: String,
    pub user_edited: bool,
    pub run: Option<Run>,
}

impl Wizard {
    pub fn new() -> Wizard {
        Wizard {
            step: Step::Welcome,
            arrived: Instant::now(),
            uefi: true,
            disks: Vec::new(),
            disk_sel: 0,
            wifi_skipped: false,
            nets: Vec::new(),
            scanning: false,
            net_sel: 0,
            net_pw: String::new(),
            net_pw_focus: false,
            net: NetState::Idle,
            zones: Vec::new(),
            tz: 0,
            tz_filter: String::new(),
            kb: 0,
            kb_filter: String::new(),
            region_focus: 0,
            region_touched: false,
            guess: Guess::Idle,
            name: String::new(),
            user: String::new(),
            pass: String::new(),
            pass2: String::new(),
            host: "tripppin".into(),
            user_edited: false,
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
        self.tz = zones.iter().position(|z| z.name == "UTC").unwrap_or(0);
        self.zones = zones;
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

    pub fn next_step(&self) -> Option<Step> {
        Some(match self.step {
            Step::Welcome => Step::Disk,
            Step::Disk if self.wifi_skipped => Step::Region,
            Step::Disk => Step::Wifi,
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
            Step::Region if self.wifi_skipped => Step::Disk,
            Step::Region => Step::Wifi,
            Step::You => Step::Region,
            Step::Confirm => Step::You,
            // After a failure the way back is to the start of "you" (the password is not kept).
            Step::Install => Step::You,
        })
    }

    /// Back works everywhere except the first and last pages, and once the disk is being written.
    pub fn can_back(&self) -> bool {
        match self.step {
            Step::Welcome | Step::Done => false,
            Step::Install => self.run.as_ref().is_some_and(|r| r.error.is_some()),
            _ => true,
        }
    }

    pub fn user_problem(&self) -> Option<&'static str> {
        install::check_user(&self.user).err()
    }

    pub fn host_problem(&self) -> Option<&'static str> {
        install::check_host(&self.host).err()
    }

    pub fn pass_problem(&self) -> Option<&'static str> {
        if let Some(why) = install::password_problem(&self.pass) {
            Some(why)
        } else if self.pass != self.pass2 {
            Some("the two passwords differ")
        } else {
            None
        }
    }

    pub fn name_ok(&self) -> bool {
        !self.name.trim().is_empty()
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

    fn goto(&mut self, s: Step) {
        self.step = s;
        self.arrived = Instant::now();
    }

    /// Next, if allowed. `online` says whether the computer already has internet (the Wi-Fi
    /// step is skipped then, and when there is no Wi-Fi adapter).
    pub fn advance(&mut self, online: bool, has_wifi: bool) -> Eff {
        if !self.can_next() {
            return Eff::None;
        }
        let from = self.step;
        let Some(to) = self.next_step() else { return Eff::None };
        match (from, to) {
            (Step::Disk, _) => {
                self.wifi_skipped = online || !has_wifi;
                if self.wifi_skipped {
                    self.goto(Step::Region);
                    return self.enter_region(online);
                }
                self.goto(Step::Wifi);
                return Eff::Scan;
            }
            (Step::Wifi, Step::Region) => {
                self.goto(Step::Region);
                return self.enter_region(online || matches!(self.net, NetState::Connected(_)));
            }
            _ => {}
        }
        self.goto(to);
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
                self.pass.clear();
                self.pass2.clear();
                self.run = None;
            }
            self.goto(p);
        }
    }

    /// The time zone a look-up found: used unless the person already chose.
    pub fn guessed(&mut self, tz: Option<String>) {
        match tz {
            Some(z) => {
                if !self.region_touched
                    && let Some(i) = self.zones.iter().position(|x| x.name == z)
                {
                    self.tz = i;
                    let l = install::layout_for_country(&self.zones[i].country);
                    if let Some(k) = install::KEYBOARDS.iter().position(|k| k.0 == l) {
                        self.kb = k;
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
            hostname: self.host.trim().to_string(),
            user: self.user.clone(),
            full_name: self.name.trim().to_string(),
            keyboard: self.kb_layout().to_string(),
            timezone: self.zone_name().to_string(),
            copy_wifi: true,
        })
    }

    pub fn name_changed(&mut self) {
        if !self.user_edited {
            self.user = install::username_from(&self.name);
        }
    }

    /// Starts the install. Only from the confirmation page, and only with a disk chosen.
    pub fn erase(&mut self) -> Eff {
        if self.step != Step::Confirm || self.plan().is_none() {
            return Eff::None;
        }
        self.run = Some(Run::new());
        self.goto(Step::Install);
        Eff::Run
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
            self.net_pw_focus = false;
            return Eff::None;
        }
        if n.secured {
            self.net_pw_focus = true;
            self.net_pw.clear();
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
        Eff::Connect(n.name, self.net_pw.clone())
    }

    pub fn nets_found(&mut self, nets: Vec<Network>) {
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
                let low = e.to_lowercase();
                let e = if e.is_empty() || low.contains("operation failed") || low.contains("not") {
                    "could not connect; check the password".to_string()
                } else {
                    e
                };
                self.net = NetState::Failed(e);
                self.net_pw_focus = self.nets.get(self.net_sel).is_some_and(|n| n.secured);
            }
        }
    }

    /// Moves the chosen disk, network, time zone or keyboard by one. Returns the keyboard effect.
    pub fn nudge(&mut self, down: bool) -> Eff {
        match self.step {
            Step::Disk => {
                self.disk_sel = step_by(self.disk_sel, self.disks.len(), down);
            }
            Step::Wifi => {
                self.net_sel = step_by(self.net_sel, self.nets.len(), down);
            }
            Step::Region => {
                self.region_touched = true;
                if self.region_focus == 0 {
                    let list = install::filter_zones(&self.zones, &self.tz_filter);
                    if let Some(n) = step_in(&list, self.tz, down) {
                        self.tz = n;
                    }
                } else {
                    let list = install::filter_keyboards(&self.kb_filter);
                    if let Some(n) = step_in(&list, self.kb, down) {
                        self.kb = n;
                        return Eff::Keyboard(self.kb_layout().to_string());
                    }
                }
            }
            _ => {}
        }
        Eff::None
    }

    /// After typing in a filter, keep the selection inside what it shows.
    pub fn filter_changed(&mut self) -> Eff {
        self.region_touched = true;
        if self.region_focus == 0 {
            let list = install::filter_zones(&self.zones, &self.tz_filter);
            if !list.contains(&self.tz)
                && let Some(f) = list.first()
            {
                self.tz = *f;
            }
        } else {
            let list = install::filter_keyboards(&self.kb_filter);
            if !list.contains(&self.kb)
                && let Some(f) = list.first()
            {
                self.kb = *f;
                return Eff::Keyboard(self.kb_layout().to_string());
            }
        }
        Eff::None
    }

    pub fn busy(&self) -> bool {
        self.scanning
            || matches!(self.net, NetState::Connecting(_))
            || self.guess == Guess::Looking
            || self.run.as_ref().is_some_and(|r| !r.done && r.error.is_none())
    }
}

impl Default for Wizard {
    fn default() -> Self {
        Self::new()
    }
}

fn step_by(cur: usize, len: usize, down: bool) -> usize {
    if down { (cur + 1).min(len.saturating_sub(1)) } else { cur.saturating_sub(1) }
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

/// "12 min 04 s".
fn duration_words(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 { format!("{s} s") } else { format!("{} min {:02} s", s / 60, s % 60) }
}

// ---------------------------------------------------------------- the app

#[derive(Clone, Copy, Debug)]
pub enum Hot {
    Enter,
    Esc,
    Up,
    Down,
    Tab(bool),
    Char(char),
}

#[derive(Clone, Debug)]
pub enum Msg {
    Look(Mode),
    Start,
    Try,
    Back,
    Next,
    Disk(usize),
    Scan,
    Nets(Vec<Network>),
    Net(usize),
    NetPw(String),
    Connect,
    Connected(String, Result<(), String>),
    Guessed(Option<String>),
    Zone(usize),
    Kb(usize),
    TzFilter(String),
    KbFilter(String),
    Name(String),
    User(String),
    Pass(String),
    Pass2(String),
    Host(String),
    Erase,
    Restart,
    ToggleLog,
    Line(Line),
    Exit(Option<i32>),
    Frame(Instant),
    Hot(Hot, bool),
    Shot(window::Screenshot),
}

struct App {
    mode: Mode,
    w: Wizard,
    slide: Spring,
    dir: f32,
    log_open: bool,
    demo: bool,
    last: Option<Instant>,
}

const ZONE_LIST: &str = "zones";
const KB_LIST: &str = "keyboards";
const NAME: &str = "inst-name";
const USER: &str = "inst-user";
const NETPW: &str = "inst-netpw";
const TZ_FILTER: &str = "inst-tz";
const KB_FILTER: &str = "inst-kb";
const ROW_H: f32 = 34.0;

fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> impl std::future::Future<Output = T> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    async move { rx.await.expect("worker thread ended without a result") }
}

pub fn run() -> anyhow::Result<()> {
    let demo = std::env::var_os("TRIPPPIN_INSTALL_DEMO").is_some();
    iced::application(
        move || {
            let mut app = App::new(demo);
            let first = app.open();
            (app, Task::batch([first, crate::shot::take(Msg::Shot)]))
        },
        update,
        view,
    )
    .subscription(subscription)
    .title("Install Tripppin")
    .theme(|a: &App| theme::iced_theme(a.mode))
    .font(theme::INTER_REGULAR)
    .font(theme::INTER_MEDIUM)
    .font(theme::INTER_SEMIBOLD)
    .font(theme::INTER_BOLD)
    .font(theme::MONO_REGULAR)
    .font(theme::MONO_MEDIUM)
    .font(theme::MONO_BOLD)
    .font(theme::MONO_EXTRABOLD)
    .default_font(theme::ui())
    .window_size((1280.0, 800.0))
    .run()?;
    Ok(())
}

impl App {
    fn new(demo: bool) -> App {
        let mut slide = Spring::new(1.0);
        slide.to(1.0);
        App { mode: Mode::load(), w: Wizard::new(), slide, dir: 1.0, log_open: false, demo, last: None }
    }

    /// Reads the disks and zones, and (in a demo) jumps to the step asked for.
    fn open(&mut self) -> Task<Msg> {
        if self.demo {
            self.w.load_disks(demo_disks(), true);
            self.w.nets = demo_nets();
            self.w.net_sel = 1;
        } else {
            let uefi = install::booted_uefi();
            self.w.load_disks(install::discover_here(), uefi);
        }
        self.w.load_zones(install::zones());
        if self.demo {
            self.demo_at(&std::env::var("TRIPPPIN_INSTALL_AT").unwrap_or_default());
        }
        Task::none()
    }

    fn demo_at(&mut self, at: &str) {
        let w = &mut self.w;
        let to = match at {
            "disk" => Step::Disk,
            "wifi" => Step::Wifi,
            "region" => Step::Region,
            "you" => Step::You,
            "confirm" => Step::Confirm,
            "install" => Step::Install,
            "done" => Step::Done,
            _ => return,
        };
        w.name = "Ann Lee".into();
        w.user = "ann".into();
        w.pass = "hunter22".into();
        w.pass2 = "hunter22".into();
        w.net = NetState::Connected("home-5g".into());
        if let Some(i) = w.zones.iter().position(|z| z.name == "Europe/Berlin") {
            w.tz = i;
        }
        w.step = to;
        if to == Step::Install {
            let mut r = Run::new();
            for l in
                [Line::Step("system".into()), Line::Progress(52), Line::Info("unpacking 112 of 214 packages".into())]
            {
                r.apply(l);
            }
            r.shown = 52.0;
            self.log_open = at == "install" && std::env::var_os("TRIPPPIN_INSTALL_LOG").is_some();
            w.run = Some(r);
        }
    }

    fn go(&mut self, dir: f32) {
        self.dir = dir;
        self.slide = Spring::new(0.0);
        self.slide.to(1.0);
    }

    fn animating(&self) -> bool {
        self.slide.moving() || self.w.busy() || self.w.run.as_ref().is_some_and(|r| r.done && r.finished_at.is_some())
    }

    /// Carries out what the wizard asked for.
    fn eff(&mut self, e: Eff) -> Task<Msg> {
        match e {
            Eff::None => Task::none(),
            Eff::Scan => {
                self.w.scanning = true;
                let demo = self.demo;
                Task::future(blocking(move || if demo { demo_nets() } else { sysx::wifi_networks() })).map(Msg::Nets)
            }
            Eff::Guess => {
                let demo = self.demo;
                Task::future(blocking(
                    move || if demo { Some("Europe/Berlin".into()) } else { install::guess_timezone() },
                ))
                .map(Msg::Guessed)
            }
            Eff::Connect(ssid, pw) => {
                let demo = self.demo;
                Task::future(blocking(move || {
                    let r = if demo { Ok(()) } else { sysx::wifi_connect(&ssid, Some(&pw)) };
                    (ssid, r)
                }))
                .map(|(s, r)| Msg::Connected(s, r))
            }
            Eff::Keyboard(l) => {
                if !self.demo {
                    std::thread::spawn(move || {
                        let (layout, variant) = install::xkb(&l);
                        for (k, v) in [("input:kb_layout", layout), ("input:kb_variant", variant)] {
                            let _ = std::process::Command::new("hyprctl")
                                .args(["keyword", k, v])
                                .stdin(Stdio::null())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .status();
                        }
                    });
                }
                Task::none()
            }
            // TRY IT: close the installer; the desktop behind it is already running.
            Eff::Try => iced::exit(),
            Eff::Restart => {
                if !self.demo {
                    std::thread::spawn(|| {
                        let _ =
                            trip::rootcmd::command(&["reboot"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
                    });
                }
                Task::none()
            }
            Eff::Run => self.start_install(),
        }
    }

    fn start_install(&mut self) -> Task<Msg> {
        let Some(plan) = self.w.plan() else { return Task::none() };
        // The password goes down a pipe, never onto a command line or into a file, and is not
        // kept here afterwards.
        let mut password = std::mem::take(&mut self.w.pass);
        self.w.pass2.clear();
        let (tx, rx) = mpsc::unbounded::<Msg>();
        let demo = self.demo;
        std::thread::spawn(move || {
            if demo {
                demo_install(&tx);
                return;
            }
            let bin = std::env::var("TRIP_INSTALL_CMD").unwrap_or_else(|_| "/usr/bin/trip-install".into());
            let mut cmd = trip::quiet::root(&bin);
            cmd.args(plan.args()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.unbounded_send(Msg::Line(Line::Error(format!("could not start the installer: {e}"))));
                    let _ = tx.unbounded_send(Msg::Exit(None));
                    return;
                }
            };
            if let Some(mut si) = child.stdin.take() {
                let _ = writeln!(si, "{password}");
            }
            password.clear();
            if let Some(out) = child.stdout.take() {
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(line) = install::parse_line(&l)
                        && tx.unbounded_send(Msg::Line(line)).is_err()
                    {
                        return;
                    }
                }
            }
            let code = child.wait().ok().and_then(|s| s.code());
            let _ = tx.unbounded_send(Msg::Exit(code));
        });
        Task::run(rx, |m| m)
    }

    fn online(&self) -> bool {
        !self.demo && install::online()
    }

    fn has_wifi(&self) -> bool {
        self.demo || sysx::wifi_device().is_some()
    }

    fn advance(&mut self) -> Task<Msg> {
        let before = self.w.step;
        let e = self.w.advance(self.online(), self.has_wifi());
        self.after_move(before, 1.0, e)
    }

    fn back(&mut self) -> Task<Msg> {
        let before = self.w.step;
        self.w.back();
        self.after_move(before, -1.0, Eff::None)
    }

    fn after_move(&mut self, before: Step, dir: f32, e: Eff) -> Task<Msg> {
        let mut tasks = vec![self.eff(e)];
        if self.w.step != before {
            self.go(dir);
            tasks.push(match self.w.step {
                Step::You => iced::widget::operation::focus(NAME),
                _ => Task::none(),
            });
        }
        Task::batch(tasks)
    }
}

fn update(a: &mut App, m: Msg) -> Task<Msg> {
    match m {
        Msg::Look(m) => a.mode = m,
        Msg::Start => {
            a.w.goto(Step::Disk);
            a.go(1.0);
        }
        Msg::Try => return a.eff(Eff::Try),
        Msg::Back => return a.back(),
        Msg::Next => return a.advance(),
        Msg::Disk(i) => a.w.disk_sel = i.min(a.w.disks.len().saturating_sub(1)),
        Msg::Scan => {
            let e = a.w.rescan();
            return a.eff(e);
        }
        Msg::Nets(n) => a.w.nets_found(n),
        Msg::Net(i) => {
            let e = a.w.pick_net(i);
            let focus = if a.w.net_pw_focus { iced::widget::operation::focus(NETPW) } else { Task::none() };
            return Task::batch([a.eff(e), focus]);
        }
        Msg::NetPw(t) => a.w.net_pw = t,
        Msg::Connect => {
            let e = a.w.connect();
            return a.eff(e);
        }
        Msg::Connected(s, r) => a.w.connect_done(s, r),
        Msg::Guessed(z) => a.w.guessed(z),
        Msg::Zone(i) => {
            a.w.tz = i;
            a.w.region_touched = true;
            a.w.region_focus = 0;
        }
        Msg::Kb(i) => {
            a.w.kb = i;
            a.w.region_touched = true;
            a.w.region_focus = 1;
            let l = a.w.kb_layout().to_string();
            return a.eff(Eff::Keyboard(l));
        }
        Msg::TzFilter(t) => {
            a.w.tz_filter = t;
            a.w.region_focus = 0;
            let e = a.w.filter_changed();
            return a.eff(e);
        }
        Msg::KbFilter(t) => {
            a.w.kb_filter = t;
            a.w.region_focus = 1;
            let e = a.w.filter_changed();
            return a.eff(e);
        }
        Msg::Name(t) => {
            a.w.name = t;
            a.w.name_changed();
        }
        Msg::User(t) => {
            a.w.user = t;
            a.w.user_edited = true;
        }
        Msg::Pass(t) => a.w.pass = t,
        Msg::Pass2(t) => a.w.pass2 = t,
        Msg::Host(t) => a.w.host = t,
        Msg::Erase => {
            let before = a.w.step;
            let e = a.w.erase();
            return a.after_move(before, 1.0, e);
        }
        Msg::Restart => return a.eff(Eff::Restart),
        Msg::ToggleLog => a.log_open = !a.log_open,
        Msg::Line(l) => {
            if let Some(r) = &mut a.w.run {
                r.apply(l);
            }
        }
        Msg::Exit(c) => {
            if let Some(r) = &mut a.w.run {
                r.exited(c);
            }
        }
        Msg::Frame(now) => {
            let dt = a.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f32()).min(0.5);
            a.last = Some(now);
            if a.slide.moving() {
                a.slide.tick(now);
            }
            if let Some(r) = &mut a.w.run {
                r.ease(dt);
                if r.done && r.shown >= 99.5 {
                    let at = *r.finished_at.get_or_insert(now);
                    if now.duration_since(at) > Duration::from_millis(700) && a.w.step == Step::Install {
                        a.w.run = None;
                        a.w.goto(Step::Done);
                        a.go(1.0);
                    }
                }
            }
        }
        Msg::Hot(h, captured) => return hot(a, h, captured),
        Msg::Shot(s) => return crate::shot::save(s),
    }
    Task::none()
}

/// A key that is not typing into a field (or, for Enter, a field's own submit).
fn hot(a: &mut App, h: Hot, captured: bool) -> Task<Msg> {
    let step = a.w.step;
    match h {
        Hot::Esc => {
            if step == Step::Wifi && a.w.net_pw_focus {
                a.w.net_pw_focus = false;
                return Task::none();
            }
            return a.back();
        }
        Hot::Tab(shift) => {
            if step == Step::Region {
                a.w.region_focus = 1 - a.w.region_focus;
                return iced::widget::operation::focus(if a.w.region_focus == 0 { TZ_FILTER } else { KB_FILTER });
            }
            if step == Step::You {
                return if shift {
                    iced::widget::operation::focus_previous()
                } else {
                    iced::widget::operation::focus_next()
                };
            }
        }
        Hot::Up | Hot::Down => {
            if captured && step != Step::Region {
                return Task::none();
            }
            let e = a.w.nudge(matches!(h, Hot::Down));
            let scroll = match step {
                Step::Region if a.w.region_focus == 0 => {
                    let list = install::filter_zones(&a.w.zones, &a.w.tz_filter);
                    scroll_to(ZONE_LIST, &list, a.w.tz)
                }
                Step::Region => {
                    let list = install::filter_keyboards(&a.w.kb_filter);
                    scroll_to(KB_LIST, &list, a.w.kb)
                }
                _ => Task::none(),
            };
            return Task::batch([a.eff(e), scroll]);
        }
        Hot::Enter => match step {
            Step::Welcome => return update(a, Msg::Start),
            Step::Wifi => {
                if a.w.net_pw_focus {
                    return update(a, Msg::Connect);
                }
                let here = a.w.nets.get(a.w.net_sel).is_none_or(|n| n.connected);
                if matches!(a.w.net, NetState::Connected(_)) && here {
                    return a.advance();
                }
                return update(a, Msg::Net(a.w.net_sel));
            }
            Step::You => {
                if a.w.can_next() {
                    return a.advance();
                }
                return iced::widget::operation::focus_next();
            }
            // A deliberate Enter: not one that is still part of typing the last field.
            Step::Confirm if a.w.arrived.elapsed() > Duration::from_millis(500) => return update(a, Msg::Erase),
            Step::Install if a.w.can_back() => return a.back(),
            Step::Done => return update(a, Msg::Restart),
            Step::Disk | Step::Region => return a.advance(),
            _ => {}
        },
        Hot::Char(c) if !captured => match (step, c) {
            (Step::Welcome, 't') => return update(a, Msg::Try),
            (Step::Welcome, 'i') => return update(a, Msg::Start),
            (Step::Wifi, 'r') if !a.w.net_pw_focus => return update(a, Msg::Scan),
            (Step::Wifi, 's') if !a.w.net_pw_focus => return a.advance(),
            _ => {}
        },
        Hot::Char(_) => {}
    }
    Task::none()
}

fn scroll_to(id: &'static str, list: &[usize], sel: usize) -> Task<Msg> {
    let pos = list.iter().position(|i| *i == sel).unwrap_or(0);
    let y = (pos as f32 - 3.0).max(0.0) * ROW_H;
    iced::widget::operation::scroll_to(id, scrollable::AbsoluteOffset { x: None, y: Some(y) })
}

fn subscription(a: &App) -> Subscription<Msg> {
    let keys = iced::event::listen_with(|e, status, _| {
        let captured = status == iced::event::Status::Captured;
        match e {
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                use keyboard::Key as K;
                use keyboard::key::Named as N;
                let h = match key.as_ref() {
                    K::Named(N::Enter) => Hot::Enter,
                    K::Named(N::Escape) => Hot::Esc,
                    K::Named(N::ArrowUp) => Hot::Up,
                    K::Named(N::ArrowDown) => Hot::Down,
                    K::Named(N::Tab) => Hot::Tab(modifiers.shift()),
                    K::Character(c) if !modifiers.control() && !modifiers.alt() => Hot::Char(c.chars().next()?),
                    _ => return None,
                };
                Some(Msg::Hot(h, captured))
            }
            _ => None,
        }
    });
    let keys = Subscription::batch([keys, theme::watch().map(Msg::Look)]);
    if a.animating() { Subscription::batch([keys, window::frames().map(Msg::Frame)]) } else { keys }
}

// ---------------------------------------------------------------- demo data

fn demo_disks() -> Vec<Disk> {
    vec![
        Disk {
            name: "nvme0n1".into(),
            model: "Samsung SSD 980".into(),
            bytes: 512_110_190_592,
            contents: "Windows (ntfs) · 2 partitions".into(),
        },
        Disk { name: "sda".into(), model: "ATA WDC WD10".into(), bytes: 1_000_204_886_016, contents: "empty".into() },
    ]
}

fn demo_nets() -> Vec<Network> {
    let n = |name: &str, secured, bars, connected| Network { name: name.into(), secured, bars, connected };
    vec![n("home-5g", true, 4, false), n("cafe", false, 3, false), n("neighbour", true, 1, false)]
}

fn demo_install(tx: &mpsc::UnboundedSender<Msg>) {
    let send = |l: Line| tx.unbounded_send(Msg::Line(l)).is_ok();
    for (i, (name, _, _)) in install::STEPS.iter().enumerate() {
        if !send(Line::Step((*name).into())) {
            return;
        }
        for k in 0..10u8 {
            send(Line::Progress((i as u8 * 20 + k * 2).min(99)));
            send(Line::Info(format!("{} {}", install::STEPS[i].1, k + 1)));
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    send(Line::Done);
    let _ = tx.unbounded_send(Msg::Exit(Some(0)));
}

// ---------------------------------------------------------------- drawing

fn hex(c: Color) -> String {
    let [r, g, b, _] = c.into_rgba8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn logo(p: &Palette) -> svg::Handle {
    svg::Handle::from_memory(
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="27 12 146 175"><path d="M58.32 70.84 A60 60 0 1 0 141.68 70.84" fill="none" stroke="{}" stroke-width="22"/><path d="M100 14 106.11 43.89 136 50 106.11 56.11 100 86 93.89 56.11 64 50 93.89 43.89Z" fill="{}"/><path d="M58.32 70.84 A60 60 0 1 0 141.68 70.84" fill="none" stroke="{}" stroke-width=".6" stroke-dasharray="1 2"/></svg>"##,
            hex(p.text),
            hex(p.spark),
            hex(p.ground)
        )
        .into_bytes(),
    )
}

fn view(a: &App) -> El<'_, Msg> {
    let p = a.mode.palette();
    let w = &a.w;
    let body: El<'_, Msg> = match w.step {
        Step::Welcome => welcome(a, p),
        Step::Done => done(w, p),
        _ => stepped(a, p),
    };
    // The page slides in a few dozen pixels as it arrives.
    let off = ((1.0 - a.slide.value) * a.dir * 56.0).clamp(-80.0, 80.0);
    let pad = Padding { left: off.max(0.0), right: (-off).max(0.0), ..Padding::ZERO };
    container(
        column![
            top_bar(a, p),
            kit::rule(p.line),
            container(body).padding(pad).width(Length::Fill).height(Length::Fill).clip(true)
        ]
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
    .into()
}

fn top_bar<'a>(a: &'a App, p: &'static Palette) -> El<'a, Msg> {
    let boot = if a.w.uefi { "UEFI" } else { "BIOS" };
    container(
        row![
            svg(logo(p)).width(14).height(17),
            kit::label_c("TRIPPPIN — INSTALL", p.text),
            Space::new().width(Length::Fill),
            kit::label(format!("LIVE · {boot} · {}", std::env::consts::ARCH), p),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([12, 24]))
    .into()
}

fn spec<'a>(k: &str, v: impl ToString, c: Color, p: &'static Palette) -> El<'a, Msg> {
    kit::spec_row(k, kit::mono(v.to_string().caps(), 12.5, c), p)
}

fn big_key<'a>(s: &str, kind: Key, on: Option<Msg>, p: &'static Palette) -> El<'a, Msg> {
    let (bg, fg, line) = match kind {
        Key::Solid => (p.text, p.inset, p.text),
        Key::Signal => (p.signal, p.on_signal, p.signal),
        Key::Ghost => (Color::TRANSPARENT, p.text, p.line_strong),
    };
    button(text(s.caps()).font(label_bold()).size(crate::theme::T_SMALL).color(fg))
        .padding(Padding::from([16, 28]))
        .style(move |_, st| {
            let hover = matches!(st, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if hover && kind == Key::Ghost { p.raised } else { bg })),
                text_color: fg,
                border: Border { color: if hover { p.text } else { line }, width: 1.0, radius: 0.0.into() },
                ..Default::default()
            }
        })
        .on_press_maybe(on)
        .into()
}

fn welcome<'a>(a: &'a App, p: &'static Palette) -> El<'a, Msg> {
    let w = &a.w;
    let mark = column![
        kit::label("FIG. 01 — POWER, WITH INTELLIGENCE INSIDE", p),
        container(svg(logo(p)).height(Length::Fill).width(Length::Fill).content_fit(iced::ContentFit::Contain))
            .padding(40)
            .height(Length::Fill)
            .style(move |_| container::Style {
                border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
                ..Default::default()
            }),
        kit::label("R60 · STROKE 22 · GAP 44° · SPARK 4PT", p),
    ]
    .spacing(12);

    let light = iced::Font { weight: iced::font::Weight::Light, ..ui() };
    let line = |k: &str, v: String, c: Color| -> El<'a, Msg> {
        column![
            row![container(kit::label(k, p)).width(120), kit::mono(v.caps(), 12.5, c)].padding(Padding::from([10, 0])),
            kit::rule(p.line)
        ]
        .into()
    };
    let mut readout = column![
        kit::rule(p.line),
        line("System", "Live · nothing is installed yet".into(), p.text),
        line("Disks", format!("{} found", w.disks.len()), p.text),
        line("Boot", if w.uefi { "UEFI" } else { "Legacy BIOS" }.into(), if w.uefi { p.text } else { p.signal }),
    ];
    if !w.uefi {
        readout = readout.push(
            text("This computer started in legacy (BIOS) mode. Tripppin needs UEFI to start from its disk. Restart, open the boot menu (often F12, F10 or Esc), pick the UEFI entry for this USB stick, then come back.")
                .size(crate::theme::T_SMALL)
                .color(p.signal),
        );
    }
    let right = column![
        kit::label_c("Welcome to tripppin", p.spark),
        text("Tell your computer what you want. It does it.").font(light).size(52).color(p.text),
        readout,
        row![
            big_key("Install tripppin", Key::Signal, Some(Msg::Start), p),
            big_key("Try it first", Key::Ghost, Some(Msg::Try), p),
        ]
        .spacing(0),
        kit::label("ENTER OR I TO INSTALL · T TO TRY WITHOUT INSTALLING", p),
    ]
    .spacing(28)
    .align_x(Alignment::Start);

    row![
        container(mark).width(Length::FillPortion(5)),
        container(right).width(Length::FillPortion(6)).center_y(Length::Fill)
    ]
    .spacing(64)
    .padding(Padding::from([32, 56]))
    .into()
}

fn rail<'a>(w: &'a Wizard, p: &'static Palette) -> El<'a, Msg> {
    let cur = w.step.number().unwrap_or(0);
    let mut col = column![container(kit::label("Install", p)).padding(Padding::from([18, 20])), kit::rule(p.line)];
    for (s, name) in RAIL {
        let n = s.number().unwrap_or(0);
        let skipped = s == Step::Wifi && w.wifi_skipped && cur > n;
        let on = n == cur;
        let done = n < cur;
        let c = if on {
            p.text
        } else if done {
            p.muted
        } else {
            p.dim
        };
        let mark: El<'_, Msg> = if skipped {
            kit::label("—", p)
        } else if done {
            kit::led(p.spark, 8.0)
        } else {
            kit::led(if on { p.signal } else { p.line_strong }, 8.0)
        };
        let bar = container(Space::new().width(2).height(Length::Fill)).height(44).style(move |_| container::Style {
            background: Some(Background::Color(if on { p.signal } else { Color::TRANSPARENT })),
            ..Default::default()
        });
        col = col.push(column![
            row![
                bar,
                container(
                    row![
                        text(crate::theme::shown(format!("{n:02}")))
                            .font(label_font())
                            .size(crate::theme::T_LABEL)
                            .color(p.dim)
                            .width(30),
                        text(name.caps()).font(label_font()).size(12).color(c).width(Length::Fill),
                        mark,
                    ]
                    .align_y(Alignment::Center)
                )
                .padding(Padding::from([0, 18]))
                .center_y(Length::Fill)
                .width(Length::Fill),
            ]
            .height(44),
            kit::rule(p.line)
        ]);
    }
    container(col).width(260).height(Length::Fill).into()
}

fn titles(s: Step) -> (&'static str, &'static str) {
    match s {
        Step::Disk => ("Where should tripppin live?", "Pick the disk. Everything on it will be erased."),
        Step::Wifi => ("Connect to the internet", "Optional: tripppin installs without it, and remembers the network."),
        Step::Region => ("Where are you?", "Time zone and keyboard. Type to search either list."),
        Step::You => ("Who are you?", "Your account on this computer."),
        Step::Confirm => ("Check, then erase and install", "Nothing is written until you press the key below."),
        _ => ("Installing", "This can't be cancelled: the disk is being written."),
    }
}

fn stepped<'a>(a: &'a App, p: &'static Palette) -> El<'a, Msg> {
    let w = &a.w;
    let (title, sub) = titles(w.step);
    let head = row![
        text(crate::theme::shown(format!("{:02}", w.step.number().unwrap_or(0))))
            .font(label_font())
            .size(12)
            .color(p.dim),
        column![
            text(title).font(ui_bold()).size(32).color(p.text),
            text(sub).size(crate::theme::T_BODY).color(p.muted)
        ]
        .spacing(4),
    ]
    .spacing(16)
    .align_y(Alignment::End)
    .padding(Padding::from([22, 32]));
    let content: El<'a, Msg> = match w.step {
        Step::Disk => disk_page(w, p),
        Step::Wifi => wifi_page(w, p),
        Step::Region => region_page(w, p),
        Step::You => you_page(w, p),
        Step::Confirm => confirm_page(w, p),
        _ => install_page(a, p),
    };
    let main = column![
        head,
        kit::rule(p.line),
        container(content).width(Length::Fill).height(Length::Fill),
        kit::rule(p.line),
        footer(w, p)
    ];
    row![rail(w, p), kit::vrule(p.line), main.width(Length::Fill)].height(Length::Fill).into()
}

fn footer<'a>(w: &'a Wizard, p: &'static Palette) -> El<'a, Msg> {
    let back: El<'a, Msg> =
        if w.can_back() { kit::key("Back", Key::Ghost, Some(Msg::Back), p) } else { Space::new().into() };
    let mut r = row![back, Space::new().width(Length::Fill)].align_y(Alignment::Center).spacing(12);
    match w.step {
        Step::Confirm => r = r.push(big_key("Erase and install", Key::Signal, Some(Msg::Erase), p)),
        Step::Install => {}
        step => {
            let label = if step == Step::Wifi && !matches!(w.net, NetState::Connected(_)) { "Skip" } else { "Next" };
            r = r.push(big_key(label, Key::Signal, w.can_next().then_some(Msg::Next), p));
        }
    }
    container(r).padding(Padding::from([14, 32])).into()
}

fn choice<'a>(on: bool, msg: Msg, inner: impl Into<El<'a, Msg>>, p: &'static Palette) -> El<'a, Msg> {
    let box_ = container(Space::new().width(10).height(10)).style(move |_| container::Style {
        background: Some(Background::Color(if on { p.signal } else { Color::TRANSPARENT })),
        border: Border { color: if on { p.signal } else { p.line_strong }, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    button(row![box_, inner.into()].spacing(18).align_y(Alignment::Center))
        .width(Length::Fill)
        .padding(Padding::from([18, 20]))
        .style(move |_, st| button::Style {
            background: Some(Background::Color(if on || matches!(st, button::Status::Hovered) {
                p.raised
            } else {
                p.panel
            })),
            text_color: p.text,
            border: Border { color: if on { p.signal } else { p.line }, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .on_press(msg)
        .into()
}

fn disk_page<'a>(w: &'a Wizard, p: &'static Palette) -> El<'a, Msg> {
    let mut col = column![].spacing(10);
    if !w.uefi {
        col = col.push(
            text("This computer started in legacy (BIOS) mode. Tripppin needs UEFI to start from its disk. Restart, open the boot menu (often F12, F10 or Esc), pick the UEFI entry for this USB stick, then come back.")
                .size(crate::theme::T_BODY)
                .color(p.signal),
        );
    }
    if w.disks.is_empty() {
        col = col.push(text("No internal disk of at least 8 GB was found.").size(18).color(p.signal));
        col = col.push(kit::label("THE USB STICK YOU STARTED FROM IS NEVER OFFERED", p));
    }
    for (i, d) in w.disks.iter().enumerate() {
        let on = i == w.disk_sel;
        let info = column![
            text(d.model.clone()).font(ui_bold()).size(20).color(p.text),
            kit::label(format!("/dev/{} · holds: {}", d.name, d.contents), p),
            if on { kit::label_c("Everything on it is erased", p.signal) } else { kit::label("", p) },
        ]
        .spacing(4)
        .width(Length::Fill);
        col = col.push(choice(
            on,
            Msg::Disk(i),
            row![info, kit::mono(format!("{} GB", d.gb()), 22.0, p.text)].align_y(Alignment::Center),
            p,
        ));
    }
    col = col.push(kit::label("THE USB STICK YOU STARTED FROM IS NEVER LISTED · UP / DOWN THEN ENTER", p));
    scrollable(col.padding(Padding::from([24, 32]))).into()
}

#[allow(clippy::too_many_arguments)]
fn field<'a>(
    id: &'static str,
    label: &str,
    hint: &str,
    value: &str,
    secret: bool,
    note: Option<(String, Color)>,
    on: impl Fn(String) -> Msg + 'a,
    p: &'static Palette,
) -> El<'a, Msg> {
    let input = text_input(hint, value)
        .id(id)
        .on_input(on)
        .on_submit(Msg::Hot(Hot::Enter, false))
        .secure(secret)
        .size(15)
        .padding(Padding::from([0, 14]))
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: p.muted,
            placeholder: p.dim,
            value: p.text,
            selection: Color { a: 0.35, ..p.signal },
        });
    let boxed = container(input).height(44).align_y(Alignment::Center).style(move |_| container::Style {
        background: Some(Background::Color(p.inset)),
        border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    let note = match note {
        Some((t, c)) => kit::label_c(t, c),
        None => kit::label("", p),
    };
    column![row![kit::label(label, p), Space::new().width(Length::Fill), note], boxed]
        .spacing(6)
        .width(Length::Fill)
        .into()
}

fn you_page<'a>(w: &'a Wizard, p: &'static Palette) -> El<'a, Msg> {
    let bad = |s: Option<&'static str>, show: bool| if show { s.map(|t| (t.to_string(), p.signal)) } else { None };
    let (score, word) = install::password_strength(&w.pass);
    let strength = row![
        container(kit::cells(4, score as usize, if score >= 3 { p.spark } else { p.signal }, p)).width(160),
        kit::label(word, p)
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    let p2note = if w.pass2.is_empty() {
        None
    } else if w.pass == w.pass2 {
        Some(("matches".to_string(), p.spark))
    } else {
        Some(("not the same yet".to_string(), p.signal))
    };
    let col = column![
        row![
            field(NAME, "Your name", "Ann Lee", &w.name, false, None, Msg::Name, p),
            field(USER, "User name", "ann", &w.user, false, bad(w.user_problem(), !w.user.is_empty()), Msg::User, p),
        ]
        .spacing(24),
        row![
            column![
                field(
                    "inst-pass",
                    "Password",
                    "",
                    &w.pass,
                    true,
                    bad(install::password_problem(&w.pass), w.pass.chars().count() >= install::MIN_PASSWORD),
                    Msg::Pass,
                    p
                ),
                strength
            ]
            .spacing(8)
            .width(Length::Fill),
            field("inst-pass2", "Again", "", &w.pass2, true, p2note, Msg::Pass2, p),
        ]
        .spacing(24),
        field("inst-host", "Computer name", "tripppin", &w.host, false, bad(w.host_problem(), true), Msg::Host, p),
        kit::label("THE COMPUTER NAME IS HOW IT SHOWS UP ON YOUR NETWORK · TAB MOVES BETWEEN FIELDS", p),
    ]
    .spacing(22)
    .width(Length::Fill)
    .padding(Padding::from([24, 32]));
    scrollable(col).into()
}

fn wifi_page<'a>(w: &'a Wizard, p: &'static Palette) -> El<'a, Msg> {
    let (status, c) = match &w.net {
        NetState::Connected(s) => (format!("Connected to {s}; the installed system will remember it"), p.spark),
        NetState::Connecting(s) => (format!("Connecting to {s}…"), p.signal),
        NetState::Failed(e) => (e.clone(), p.signal),
        NetState::Idle => ("You can skip this: tripppin installs without internet".to_string(), p.muted),
    };
    let scan =
        kit::key(if w.scanning { "Looking…" } else { "Scan again" }, Key::Ghost, (!w.scanning).then_some(Msg::Scan), p);
    let mut col =
        column![row![kit::label_c(status, c), Space::new().width(Length::Fill), scan].align_y(Alignment::Center)]
            .spacing(10);
    if w.nets.is_empty() {
        col = col.push(kit::label(if w.scanning { "Searching for networks…" } else { "No networks found" }, p));
    }
    for (i, n) in w.nets.iter().enumerate() {
        let bars = row((0..4).map(|b| kit::led(if b < n.bars { p.text } else { p.line_strong }, 6.0))).spacing(3);
        let tag = if n.connected {
            kit::label_c("Connected", p.spark)
        } else if n.secured {
            kit::label("Secured", p)
        } else {
            kit::label("Open", p)
        };
        col = col.push(choice(
            i == w.net_sel,
            Msg::Net(i),
            row![
                text(n.name.clone()).font(ui_bold()).size(18).color(p.text),
                Space::new().width(Length::Fill),
                tag,
                bars
            ]
            .spacing(18)
            .align_y(Alignment::Center),
            p,
        ));
    }
    if w.net_pw_focus {
        col = col.push(
            row![
                container(field(NETPW, "Wi-Fi password", "", &w.net_pw, true, None, Msg::NetPw, p)).width(Length::Fill),
                container(big_key("Connect", Key::Signal, (!w.net_pw.is_empty()).then_some(Msg::Connect), p))
                    .align_y(Alignment::End),
            ]
            .spacing(12),
        );
    }
    scrollable(col.padding(Padding::from([24, 32]))).into()
}

fn region_page<'a>(w: &'a Wizard, p: &'static Palette) -> El<'a, Msg> {
    let (g, gc) = match &w.guess {
        Guess::Looking => ("Looking up where you are…".to_string(), p.signal),
        Guess::Found(z) => (format!("Guessed from your connection: {z}"), p.spark),
        Guess::Failed => ("Could not guess; choose below".to_string(), p.muted),
        Guess::Idle => ("Start typing to search either list".to_string(), p.muted),
    };
    let zl = install::filter_zones(&w.zones, &w.tz_filter);
    let kl = install::filter_keyboards(&w.kb_filter);
    let list = |id: &'static str, items: Vec<(usize, String)>, sel: usize, mk: fn(usize) -> Msg| -> El<'a, Msg> {
        let mut c = column![];
        if items.is_empty() {
            c = c.push(container(kit::label("Nothing matches", p)).padding(12));
        }
        for (i, name) in items {
            let on = i == sel;
            c = c.push(
                button(text(name).size(crate::theme::T_BODY).color(if on { p.on_signal } else { p.text }))
                    .width(Length::Fill)
                    .height(ROW_H)
                    .padding(Padding::from([8, 12]))
                    .style(move |_, st| button::Style {
                        background: Some(Background::Color(if on {
                            p.signal
                        } else if matches!(st, button::Status::Hovered) {
                            p.raised
                        } else {
                            Color::TRANSPARENT
                        })),
                        text_color: p.text,
                        ..Default::default()
                    })
                    .on_press(mk(i)),
            );
        }
        container(scrollable(c).id(id))
            .height(Length::Fill)
            .style(move |_| container::Style {
                border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
                background: Some(Background::Color(p.panel)),
                ..Default::default()
            })
            .into()
    };
    let zones: Vec<_> = zl.iter().map(|&i| (i, w.zones[i].name.replace('_', " "))).collect();
    let kbs: Vec<_> = kl.iter().map(|&i| (i, install::KEYBOARDS[i].1.to_string())).collect();
    let col =
        |title: &str, id: &'static str, val: &str, f: fn(String) -> Msg, l: El<'a, Msg>, on: bool| -> El<'a, Msg> {
            column![
                field(id, title, "search", val, false, on.then(|| ("selected list".to_string(), p.signal)), f, p),
                l
            ]
            .spacing(10)
            .width(Length::Fill)
            .into()
        };
    column![
        kit::label_c(g, gc),
        row![
            col(
                "Time zone",
                TZ_FILTER,
                &w.tz_filter,
                Msg::TzFilter,
                list(ZONE_LIST, zones, w.tz, Msg::Zone),
                w.region_focus == 0
            ),
            col(
                "Keyboard",
                KB_FILTER,
                &w.kb_filter,
                Msg::KbFilter,
                list(KB_LIST, kbs, w.kb, Msg::Kb),
                w.region_focus == 1
            ),
        ]
        .spacing(24)
        .height(Length::Fill),
    ]
    .spacing(14)
    .padding(Padding::from([20, 32]))
    .into()
}

fn confirm_page<'a>(w: &'a Wizard, p: &'static Palette) -> El<'a, Msg> {
    let mut col = column![].spacing(16);
    if let Some(d) = w.disk() {
        col = col.push(
            container(
                column![
                    text(format!("Everything on {} {} GB will be erased.", d.model, d.gb()))
                        .font(ui_bold())
                        .size(24)
                        .color(p.signal),
                    kit::label(format!("It holds: {}", d.contents), p),
                ]
                .spacing(6),
            )
            .padding(20)
            .width(Length::Fill)
            .style(move |_| container::Style {
                border: Border { color: p.signal, width: 1.0, radius: 0.0.into() },
                background: Some(Background::Color(p.panel)),
                ..Default::default()
            }),
        );
    }
    let net = match &w.net {
        NetState::Connected(s) => format!("Wi-Fi: {s} (kept)"),
        _ => "none set up".into(),
    };
    let kb = install::KEYBOARDS[w.kb.min(install::KEYBOARDS.len() - 1)].1;
    col = col.push(column![
        spec("Account", format!("{} ({})", w.name.trim(), w.user), p.text, p),
        spec("Computer", w.host.trim(), p.text, p),
        spec("Time zone", w.zone_name().replace('_', " "), p.text, p),
        spec("Keyboard", kb, p.text, p),
        spec("Network", net, p.text, p),
    ]);
    scrollable(col.padding(Padding::from([24, 32]))).into()
}

fn install_page<'a>(a: &'a App, p: &'static Palette) -> El<'a, Msg> {
    let Some(r) = &a.w.run else { return Space::new().into() };
    if let Some(e) = &r.error {
        let panel = column![
            text(format!("Something went wrong: {e}")).font(ui_bold()).size(20).color(p.signal),
            kit::label("Your disk may be half written; nothing else was touched", p),
            kit::label(format!("Details: {LOG_PATH}"), p),
            row![big_key("Back and try again", Key::Signal, Some(Msg::Back), p)],
        ]
        .spacing(14);
        return container(panel).padding(32).into();
    }
    let n = r.shown.round() as usize;
    let mut steps = column![].spacing(0);
    for (i, (_, name, what)) in install::STEPS.iter().enumerate() {
        let (c, mark) = match r.steps[i] {
            StepState::Done => (p.muted, kit::led(p.spark, 8.0)),
            StepState::Running => (p.text, kit::led(p.signal, 8.0)),
            StepState::Waiting => (p.dim, kit::led(p.line_strong, 8.0)),
        };
        steps = steps.push(column![
            row![
                text(crate::theme::shown(format!("{:02}", i + 1)))
                    .font(label_font())
                    .size(crate::theme::T_LABEL)
                    .color(p.dim)
                    .width(30),
                mark,
                text(name.caps()).font(label_font()).size(12).color(c).width(220),
                text(*what).size(crate::theme::T_SMALL).color(p.muted),
            ]
            .spacing(14)
            .align_y(Alignment::Center)
            .padding(Padding::from([12, 0])),
            kit::rule(p.line)
        ]);
    }
    let now = r.steps.iter().position(|s| *s == StepState::Running).map_or("", |i| install::STEPS[i].1);
    let info = if r.info.is_empty() { now.to_string() } else { format!("{now} · {}", r.info) };
    let log_key = kit::key(if a.log_open { "Hide log" } else { "Show log" }, Key::Ghost, Some(Msg::ToggleLog), p);
    let mut col = column![
        row![
            kit::mono(format!("{n}%"), 56.0, p.text),
            Space::new().width(Length::Fill),
            kit::label(format!("Elapsed {}", duration_words(r.started.elapsed())), p)
        ]
        .align_y(Alignment::End),
        kit::cells(50, n / 2, p.signal, p),
        row![
            kit::label_c("STEP", p.spark),
            kit::mono(info.caps(), 12.5, p.text),
            Space::new().width(Length::Fill),
            log_key
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        steps,
    ]
    .spacing(18);
    if a.log_open {
        let lines = r
            .log
            .iter()
            .rev()
            .take(200)
            .rev()
            .fold(column![], |c, l| c.push(kit::mono(l.clone(), crate::theme::T_LABEL, p.muted)));
        col = col.push(container(scrollable(lines.padding(12)).anchor_bottom().height(200).width(Length::Fill)).style(
            move |_| container::Style {
                background: Some(Background::Color(p.inset)),
                border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
                ..Default::default()
            },
        ));
    }
    scrollable(col.padding(Padding::from([24, 32]))).into()
}

fn done<'a>(w: &'a Wizard, p: &'static Palette) -> El<'a, Msg> {
    let c = column![
        svg(logo(p)).width(90).height(108),
        kit::label_c("06 — Done", p.spark),
        text("Tripppin is installed").font(ui_bold()).size(44).color(p.text),
        text("Take out the USB stick, then restart.").size(20).color(p.text),
        kit::label(
            format!(
                "You will land on your own home screen, signed in as {} · no password needed at the console",
                w.user
            ),
            p
        ),
        big_key("Restart", Key::Signal, Some(Msg::Restart), p),
    ]
    .spacing(22)
    .align_x(Alignment::Center);
    container(c).center(Length::Fill).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wiz() -> Wizard {
        let mut w = Wizard::new();
        w.load_disks(demo_disks(), true);
        w.load_zones(vec![
            Zone { name: "Asia/Kolkata".into(), country: "IN".into() },
            Zone { name: "Europe/Berlin".into(), country: "DE".into() },
            Zone { name: "UTC".into(), country: "ZZ".into() },
        ]);
        w
    }

    fn fill(w: &mut Wizard) {
        w.name = "Ann Lee".into();
        w.name_changed();
        w.pass = "hunter22".into();
        w.pass2 = "hunter22".into();
    }

    #[test]
    fn steps_run_in_order_and_wifi_is_skipped_when_online() {
        let mut w = wiz();
        w.goto(Step::Disk);
        assert_eq!(w.advance(false, true), Eff::Scan);
        assert_eq!(w.step, Step::Wifi);
        assert_eq!(w.advance(false, true), Eff::None);
        assert_eq!(w.step, Step::Region);
        w.back();
        assert_eq!(w.step, Step::Wifi);
        let mut w = wiz();
        w.goto(Step::Disk);
        assert_eq!(w.advance(true, true), Eff::Guess);
        assert_eq!(w.step, Step::Region);
        w.back();
        assert_eq!(w.step, Step::Disk);
        let mut w = wiz();
        w.goto(Step::Disk);
        w.advance(false, false);
        assert_eq!(w.step, Step::Region);
    }

    #[test]
    fn legacy_bios_blocks_the_disk_step() {
        let mut w = wiz();
        w.uefi = false;
        w.goto(Step::Disk);
        assert!(!w.can_next());
        assert_eq!(w.advance(true, true), Eff::None);
        assert_eq!(w.step, Step::Disk);
    }

    #[test]
    fn you_needs_valid_name_user_host_and_matching_password() {
        let mut w = wiz();
        w.goto(Step::You);
        assert!(!w.can_next());
        fill(&mut w);
        assert_eq!(w.user, "ann");
        assert!(w.can_next());
        w.pass2 = "different".into();
        assert!(!w.can_next());
        // The live ISO's public password can't carry over to the installed system.
        (w.pass, w.pass2) = ("tripppin".into(), "tripppin".into());
        assert!(!w.can_next());
        w.pass = "hunter22".into();
        w.pass2 = w.pass.clone();
        w.user = "Root!".into();
        assert!(!w.can_next());
        w.user = "ann".into();
        w.host = "-bad".into();
        assert!(!w.can_next());
    }

    #[test]
    fn erase_only_from_confirm_and_back_after_failure_drops_the_password() {
        let mut w = wiz();
        fill(&mut w);
        w.goto(Step::You);
        assert_eq!(w.erase(), Eff::None);
        w.goto(Step::Confirm);
        assert!(!w.can_back() || w.step == Step::Confirm);
        assert_eq!(w.erase(), Eff::Run);
        assert_eq!(w.step, Step::Install);
        // Mid-write there is no way back.
        assert!(!w.can_back());
        w.back();
        assert_eq!(w.step, Step::Install);
        w.run.as_mut().unwrap().apply(Line::Error("disk too small".into()));
        assert!(w.can_back());
        w.pass = "x".into();
        w.back();
        assert_eq!(w.step, Step::You);
        assert!(w.pass.is_empty() && w.run.is_none());
    }

    #[test]
    fn plan_carries_the_choices() {
        let mut w = wiz();
        fill(&mut w);
        w.host = " box ".into();
        let p = w.plan().unwrap();
        assert_eq!(p.disk, "/dev/nvme0n1");
        assert_eq!(p.hostname, "box");
        assert_eq!(p.user, "ann");
        assert_eq!(p.timezone, "UTC");
        assert!(p.args().contains(&"--password-stdin".to_string()));
        w.disks.clear();
        assert!(w.plan().is_none());
    }

    #[test]
    fn a_guess_sets_zone_and_keyboard_unless_the_person_chose() {
        let mut w = wiz();
        w.guessed(Some("Europe/Berlin".into()));
        assert_eq!(w.zone_name(), "Europe/Berlin");
        assert_eq!(w.kb_layout(), "de");
        let mut w = wiz();
        w.region_touched = true;
        w.guessed(Some("Europe/Berlin".into()));
        assert_eq!(w.zone_name(), "UTC");
        assert_eq!(w.guess, Guess::Found("Europe/Berlin".into()));
    }

    #[test]
    fn networks_open_secured_and_connected() {
        let mut w = wiz();
        w.nets_found(demo_nets());
        assert_eq!(w.pick_net(1), Eff::Connect("cafe".into(), String::new()));
        assert_eq!(w.pick_net(0), Eff::None);
        assert!(w.net_pw_focus);
        assert_eq!(w.connect(), Eff::None);
        w.net_pw = "secret99".into();
        assert_eq!(w.connect(), Eff::Connect("home-5g".into(), "secret99".into()));
        w.connect_done("home-5g".into(), Err("Operation failed".into()));
        assert!(matches!(w.net, NetState::Failed(_)));
        w.connect_done("home-5g".into(), Ok(()));
        assert_eq!(w.net, NetState::Connected("home-5g".into()));
    }

    #[test]
    fn the_run_follows_the_backend() {
        let mut r = Run::new();
        r.apply(Line::Step("format".into()));
        assert_eq!(r.steps[0], StepState::Done);
        assert_eq!(r.steps[1], StepState::Running);
        r.apply(Line::Progress(40));
        r.apply(Line::Progress(10));
        assert_eq!(r.target, 40);
        r.exited(Some(1));
        assert!(r.error.as_deref().unwrap().contains("exit 1"));
        let mut r = Run::new();
        r.apply(Line::Done);
        r.exited(Some(0));
        assert!(r.error.is_none() && r.done);
    }

    #[test]
    fn lists_step_inside_the_filter() {
        assert_eq!(step_in(&[2, 5, 9], 5, true), Some(9));
        assert_eq!(step_in(&[2, 5, 9], 9, true), None);
        assert_eq!(step_in(&[2, 5, 9], 2, false), None);
        assert_eq!(step_in(&[2, 5, 9], 0, true), Some(2));
        assert_eq!(step_by(0, 2, false), 0);
        assert_eq!(step_by(1, 2, true), 1);
        assert_eq!(duration_words(Duration::from_secs(125)), "2 min 05 s");
    }
}
