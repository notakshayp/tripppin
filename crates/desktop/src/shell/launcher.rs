//! The app launcher (Super+D): a full-screen overlay with a FIND field and every installed app
//! in a list, our own first, the rest alphabetical under letter labels.
//!
//! Like the overview it is drawn by the running shell as one more layer surface;
//! `tripppin-desktop shell --apps` tells the shell to toggle it through the shell socket, and
//! when no shell is running the same overlay runs as a program of its own.

use super::dock::{self, Pin};
use super::hypr;
use crate::kit::{self, El};
use crate::spring::Spring;
use crate::theme::{Mode, Palette, label_bold, label_font, ui_bold};
use iced::widget::{Space, button, column, container, image, mouse_area, row, scrollable, svg, text};
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, Task, event, keyboard};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

const COLS: usize = 1;
const TILE_W: f32 = 480.0;
const TILE_H: f32 = 58.0;
const GAP: f32 = 0.0;
const LABEL_H: f32 = 26.0;
const GRID_W: f32 = COLS as f32 * TILE_W + (COLS as f32 - 1.0) * GAP;
const OURS_LABEL: &str = "TRIPPPIN";

/// Our own apps, always first: name, command, window class, dock label, glyph.
const OURS: [(&str, &str, &str, &str, &str); 6] = [
    ("Ask", "tripppin-desktop ask", "tripppin-ask", "ASK", "ask"),
    ("Trippers", "tripppin-desktop trippers", "tripppin-trippers", "TRIPRS", "trippers"),
    ("Files", "tripppin-desktop files", "tripppin-files", "FILES", "files"),
    ("Apps", "tripppin-desktop apps", "tripppin-apps", "STORE", "apps"),
    ("Settings", "tripppin-desktop settings", "tripppin-settings", "SET", "settings"),
    ("Terminal", "kitty", "kitty", "TERM", "terminal"),
];

// ---- the list of apps -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub name: String,
    pub exec: String,
    /// The window class it opens with (its launcher's file name, or `StartupWMClass`).
    pub class: String,
    pub icon: Option<PathBuf>,
    pub glyph: Option<String>,
    pub label: String,
    pub ours: bool,
    /// The launcher's file name without `.desktop`: what the hidden list names it by.
    pub id: String,
    /// Hidden from the grid unless SHOW HIDDEN is on: a system helper, or hidden by the owner.
    pub hidden: bool,
    /// Whether the system alone would hide it (before the owner's choices).
    pub system_hidden: bool,
}

/// Launchers that are plumbing, not apps; matched by file name prefix.
const HIDDEN_BY_DEFAULT: [&str; 21] = [
    "foot",
    "xterm",
    "uxterm",
    "avahi",
    "bssh",
    "bvnc",
    "nm-applet",
    "nm-connection-editor",
    "lstopo",
    "qv4l2",
    "qvidcap",
    "cups",
    "xdg-",
    "gcr-",
    "kbd-",
    "org.freedesktop.",
    "org.gtk.",
    "mimeinfo",
    "pavucontrol-qt",
    "blueman-",
    "lxqt-",
];

/// What a `.desktop` file says about showing itself.
#[derive(Debug, Default, PartialEq)]
pub struct Entry {
    pub nodisplay: bool,
    pub terminal: bool,
    /// `OnlyShowIn=`, when it names desktops.
    pub only_show_in: Option<Vec<String>>,
}

/// Whether a launcher is hidden without the owner asking: marked for no display or for other
/// desktops, a terminal helper, or on the small list of system plumbing.
pub fn hidden_by_default(id: &str, e: &Entry) -> bool {
    let id = id.to_lowercase();
    e.nodisplay
        || e.terminal
        || e.only_show_in.as_ref().is_some_and(|o| !o.iter().any(|d| d.eq_ignore_ascii_case("hyprland")))
        || HIDDEN_BY_DEFAULT.iter().any(|h| id.starts_with(h))
}

fn hidden_path() -> PathBuf {
    trip::paths::config_dir().join("hidden-apps.json")
}

/// The owner's choices from `hidden-apps.json`, a list of ids: `foo` hides it, `!foo` shows an
/// app that is hidden by default.
pub fn load_hidden() -> HashSet<String> {
    std::fs::read_to_string(hidden_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .map(|v| v.into_iter().map(|s| s.to_lowercase()).collect())
        .unwrap_or_default()
}

fn save_hidden(set: &HashSet<String>) {
    let mut v: Vec<&String> = set.iter().collect();
    v.sort();
    let _ = std::fs::create_dir_all(trip::paths::config_dir());
    if let Ok(s) = serde_json::to_string_pretty(&v) {
        let _ = std::fs::write(hidden_path(), s);
    }
}

/// Whether an app is hidden, given the system's view of it and the owner's choices.
pub fn is_hidden(id: &str, default: bool, owner: &HashSet<String>) -> bool {
    let id = id.to_lowercase();
    if owner.contains(&format!("!{id}")) { false } else { default || owner.contains(&id) }
}

impl App {
    pub fn pin(&self) -> Pin {
        Pin {
            name: self.name.clone(),
            exec: self.exec.clone(),
            class: self.class.clone(),
            label: self.label.clone(),
            glyph: self.glyph.clone(),
        }
    }
}

pub(super) fn dirs() -> Vec<PathBuf> {
    let mut d = vec![PathBuf::from("/usr/share"), PathBuf::from("/usr/local/share")];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        d.push(home.join(".local/share"));
        d.push(home.join(".local/share/flatpak/exports/share"));
    }
    d.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    d
}

/// The command of a launcher, without field codes (`%U`, and Flatpak's `@@u`).
pub fn clean_exec(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|w| !((w.len() == 2 && w.starts_with('%')) || w.starts_with("@@")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One `.desktop` file: `None` for entries that aren't apps or are `Hidden=true`.
#[allow(clippy::type_complexity)]
fn parse(text: &str) -> Option<(String, String, Option<String>, Option<String>, Entry)> {
    let (mut name, mut exec, mut app, mut gone, mut main) = (None, None, false, false, false);
    let mut e = Entry::default();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
        } else if main && let Some((k, v)) = line.split_once('=') {
            let v = v.trim();
            match k.trim() {
                "Name" => name = Some(v.to_string()),
                "Exec" => exec = Some(clean_exec(v)),
                "Type" => app = v == "Application",
                "Hidden" => gone |= v == "true",
                "NoDisplay" => e.nodisplay = v == "true",
                "Terminal" => e.terminal = v == "true",
                "OnlyShowIn" => {
                    e.only_show_in = Some(v.split(';').filter(|d| !d.is_empty()).map(str::to_string).collect());
                }
                _ => {}
            }
        }
    }
    let (icon, wm) = dock::icon_of(text);
    (app && !gone).then_some(())?;
    Some((name?, exec.filter(|x| !x.is_empty())?, icon, wm, e))
}

/// Our apps, then every installed app (desktop entries, Flatpak included) alphabetically.
pub fn scan() -> Vec<App> {
    let ours = OURS.iter().map(|(name, exec, class, label, glyph)| App {
        name: (*name).into(),
        exec: (*exec).into(),
        class: (*class).into(),
        icon: None,
        glyph: Some((*glyph).into()),
        label: (*label).into(),
        ours: true,
        id: (*class).into(),
        hidden: false,
        system_hidden: false,
    });
    let owner = load_hidden();
    let mut found: Vec<App> = Vec::new();
    for share in dirs() {
        let Ok(files) = std::fs::read_dir(share.join("applications")) else { continue };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let Some((name, exec, icon, wm, entry)) = std::fs::read_to_string(&path).ok().and_then(|t| parse(&t))
            else {
                continue;
            };
            let icon = icon.and_then(|i| icon_in(&i));
            let system_hidden = hidden_by_default(&id, &entry);
            let hidden = is_hidden(&id, system_hidden, &owner);
            let class = wm.unwrap_or_else(|| id.clone());
            found.push(App {
                label: short(&name),
                name,
                exec,
                class,
                icon,
                glyph: None,
                ours: false,
                id,
                hidden,
                system_hidden,
            });
        }
    }
    arrange(ours.collect(), found)
}

/// The icon file for an icon name, looking in every place apps install them.
fn icon_in(name: &str) -> Option<PathBuf> {
    if name.starts_with('/') {
        return Path::new(name).exists().then(|| PathBuf::from(name));
    }
    dirs().iter().find_map(|share| dock::find_icon_in(share, name))
}

fn short(s: &str) -> String {
    super::wm::short_name(s)
}

/// Ours first (in their order), the rest by name; one entry per name, and none that duplicates ours.
pub fn arrange(ours: Vec<App>, mut found: Vec<App>) -> Vec<App> {
    found.sort_by_key(|a| (a.name.to_lowercase(), a.class.to_lowercase()));
    found.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    found.retain(|a| {
        !ours.iter().any(|o| {
            o.name.eq_ignore_ascii_case(&a.name) || o.exec.split_whitespace().next() == a.exec.split_whitespace().next()
        })
    });
    let mut all = ours;
    all.extend(found);
    all
}

/// The apps `query` finds, as indices into `apps`: names (or classes) containing it, names
/// that start with it first. All of them, in order, when it is empty.
pub fn visible(apps: &[App], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return (0..apps.len()).collect();
    }
    let rank = |a: &App| {
        let n = a.name.to_lowercase();
        if n.starts_with(&q) {
            Some(0)
        } else if n.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) {
            Some(1)
        } else if n.contains(&q) || a.class.to_lowercase().contains(&q) {
            Some(2)
        } else {
            None
        }
    };
    let mut hits: Vec<(u8, usize)> = apps.iter().enumerate().filter_map(|(i, a)| Some((rank(a)?, i))).collect();
    hits.sort_by_key(|(r, i)| (*r, *i));
    hits.into_iter().map(|(_, i)| i).collect()
}

/// What is drawn: a label, or a row of tiles (positions in the visible list).
#[derive(Debug, PartialEq)]
pub enum Item {
    Label(String),
    Headers(Vec<(String, usize)>),
    Row(Vec<usize>),
}

/// The visible apps in sections: ours, then letter groups packed onto shared rows when short;
/// one plain grid when searching.
pub fn sections(apps: &[App], shown: &[usize], searching: bool, cols: usize) -> Vec<Item> {
    let mut out = Vec::new();
    let cols = cols.max(1);
    if searching {
        let positions: Vec<usize> = (0..shown.len()).collect();
        for c in positions.chunks(cols) {
            out.push(Item::Row(c.to_vec()));
        }
        return out;
    }

    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (pos, &i) in shown.iter().enumerate() {
        let key = if apps[i].ours {
            OURS_LABEL.to_string()
        } else {
            match apps[i].name.chars().next().filter(|c| c.is_alphabetic()) {
                Some(c) => c.to_uppercase().to_string(),
                None => "#".into(),
            }
        };
        if let Some((last_key, list)) = groups.last_mut()
            && *last_key == key
        {
            list.push(pos);
        } else {
            groups.push((key, vec![pos]));
        }
    }

    let mut hdrs: Vec<(String, usize)> = Vec::new();
    let mut row_pos: Vec<usize> = Vec::new();
    let flush_packed = |out: &mut Vec<Item>, hdrs: &mut Vec<(String, usize)>, row_pos: &mut Vec<usize>| {
        if hdrs.is_empty() {
            return;
        }
        if hdrs.len() == 1 {
            out.push(Item::Label(hdrs[0].0.clone()));
        } else {
            out.push(Item::Headers(std::mem::take(hdrs)));
        }
        hdrs.clear();
        out.push(Item::Row(std::mem::take(row_pos)));
    };

    for (key, list) in groups {
        // TRIPPPIN or multi-row sections get their own full section header and wrapped rows.
        if key == OURS_LABEL || list.len() > cols {
            flush_packed(&mut out, &mut hdrs, &mut row_pos);
            out.push(Item::Label(key));
            for c in list.chunks(cols) {
                out.push(Item::Row(c.to_vec()));
            }
            continue;
        }
        if !row_pos.is_empty() && row_pos.len() + list.len() > cols {
            flush_packed(&mut out, &mut hdrs, &mut row_pos);
        }
        hdrs.push((key, list.len()));
        row_pos.extend(list);
    }
    flush_packed(&mut out, &mut hdrs, &mut row_pos);
    out
}

/// Where the selection goes on an arrow key: left/right by one, up/down by a row.
pub fn step(items: &[Item], pos: usize, dx: i32, dy: i32, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    if dx != 0 {
        return (pos as i32 + dx).clamp(0, count as i32 - 1) as usize;
    }
    let rows: Vec<&Vec<usize>> =
        items.iter().filter_map(|i| if let Item::Row(r) = i { Some(r) } else { None }).collect();
    let Some(r) = rows.iter().position(|r| r.contains(&pos)) else { return pos };
    let col = rows[r].iter().position(|p| *p == pos).unwrap_or(0);
    let to = (r as i32 + dy).clamp(0, rows.len() as i32 - 1) as usize;
    let target = rows[to];
    target[col.min(target.len() - 1)]
}

/// How far down the grid a visible app's row starts.
fn row_y(items: &[Item], pos: usize) -> f32 {
    let mut y = 0.0;
    for it in items {
        match it {
            Item::Label(_) | Item::Headers(_) => y += LABEL_H,
            Item::Row(r) => {
                if r.contains(&pos) {
                    return y;
                }
                y += TILE_H + GAP;
            }
        }
    }
    y
}

/// A shell argument in single quotes.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The command that opens the store on `query`.
pub fn store_command(query: &str) -> String {
    let q = query.trim();
    if q.is_empty() { "tripppin-desktop apps".into() } else { format!("tripppin-desktop apps {}", quoted(q)) }
}

// ---- state ------------------------------------------------------------------------------

pub struct Launcher {
    pub mode: Mode,
    apps: Vec<App>,
    query: String,
    /// The selected app, as a position in the visible list.
    sel: usize,
    /// The tile whose right-click menu is open (an index into `apps`).
    menu: Option<usize>,
    pinned: HashSet<String>,
    enter: Spring,
    /// SHOW HIDDEN: hidden apps are in the grid too (and can be unhidden).
    show_hidden: bool,
}

#[derive(Clone, Debug)]
pub enum Ev {
    Frame(Instant),
    Apps(Vec<App>),
    Key(keyboard::Event),
    /// A tile was clicked (an index into `apps`).
    Launch(usize),
    /// A tile was right-clicked.
    Menu(usize),
    Pin(usize),
    /// HIDE FROM APPS (or UNHIDE) for a tile.
    Hide(usize),
    ToggleHidden,
    Store,
    Close,
}

#[derive(PartialEq, Debug)]
pub enum Act {
    None,
    Close,
    /// The pin list changed: the dock should read it again.
    Pinned,
}

fn pin_names() -> HashSet<String> {
    dock::load_pins().into_iter().flat_map(|p| [p.name.to_lowercase(), p.class.to_lowercase()]).collect()
}

impl Launcher {
    pub fn new(mode: Mode) -> Self {
        let mut enter = Spring::new(0.0);
        enter.to(1.0);
        Launcher {
            mode,
            apps: Vec::new(),
            query: String::new(),
            sel: 0,
            menu: None,
            pinned: pin_names(),
            enter,
            show_hidden: false,
        }
    }

    /// Reads the installed apps off the main thread.
    pub fn load() -> Task<Ev> {
        Task::perform(async { scan() }, Ev::Apps)
    }

    pub fn moving(&self) -> bool {
        self.enter.moving()
    }

    fn shown(&self) -> Vec<usize> {
        let mut v = visible(&self.apps, &self.query);
        if !self.show_hidden {
            v.retain(|&i| !self.apps[i].hidden);
        }
        v
    }

    fn hidden_count(&self) -> usize {
        self.apps.iter().filter(|a| a.hidden && !a.ours).count()
    }

    fn is_pinned(&self, a: &App) -> bool {
        self.pinned.contains(&a.name.to_lowercase()) || self.pinned.contains(&a.class.to_lowercase())
    }

    fn launch(&self, i: usize) {
        if let Some(a) = self.apps.get(i) {
            let (exec, class) = (a.exec.clone(), a.class.clone());
            std::thread::spawn(move || hypr::open_or_focus(&exec, &class));
        }
    }

    fn store(&self) {
        let cmd = store_command(&self.query);
        std::thread::spawn(move || hypr::dispatch(&format!("exec {cmd}")));
    }

    pub fn update(&mut self, ev: Ev) -> Act {
        match ev {
            Ev::Frame(now) => self.enter.tick(now),
            Ev::Apps(a) => self.apps = a,
            Ev::Launch(i) => {
                self.launch(i);
                return Act::Close;
            }
            Ev::Menu(i) => self.menu = if self.menu == Some(i) { None } else { Some(i) },
            Ev::Pin(i) => {
                self.menu = None;
                if let Some(a) = self.apps.get(i) {
                    dock::toggle_pin(a.pin());
                    self.pinned = pin_names();
                    return Act::Pinned;
                }
            }
            Ev::Hide(i) => {
                self.menu = None;
                if let Some(a) = self.apps.get_mut(i).filter(|a| !a.ours) {
                    let mut set = load_hidden();
                    let id = a.id.to_lowercase();
                    set.remove(&id);
                    set.remove(&format!("!{id}"));
                    a.hidden = !a.hidden;
                    if a.hidden && !a.system_hidden {
                        set.insert(id);
                    } else if !a.hidden && a.system_hidden {
                        set.insert(format!("!{id}"));
                    }
                    save_hidden(&set);
                    self.sel = 0;
                }
            }
            Ev::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                self.sel = 0;
            }
            Ev::Store => {
                self.store();
                return Act::Close;
            }
            Ev::Close => return Act::Close,
            Ev::Key(keyboard::Event::KeyPressed { key, text, modifiers, .. }) => {
                use keyboard::key::Named;
                let shown = self.shown();
                let items = sections(&self.apps, &shown, !self.query.trim().is_empty(), COLS);
                let go = |me: &Self, dx, dy| step(&items, me.sel, dx, dy, shown.len());
                match key.as_ref() {
                    keyboard::Key::Named(Named::Escape) => {
                        if self.menu.take().is_none() {
                            return Act::Close;
                        }
                    }
                    keyboard::Key::Named(Named::Enter) => {
                        if let Some(&i) = shown.get(self.sel) {
                            self.launch(i);
                            return Act::Close;
                        } else if !self.query.trim().is_empty() {
                            self.store();
                            return Act::Close;
                        }
                    }
                    keyboard::Key::Named(Named::ArrowLeft) => self.sel = go(self, -1, 0),
                    keyboard::Key::Named(Named::ArrowRight) => self.sel = go(self, 1, 0),
                    keyboard::Key::Named(Named::ArrowUp) => self.sel = go(self, 0, -1),
                    keyboard::Key::Named(Named::ArrowDown) => self.sel = go(self, 0, 1),
                    keyboard::Key::Named(Named::Backspace) => {
                        self.query.pop();
                        self.sel = 0;
                    }
                    _ if modifiers.control() || modifiers.logo() || modifiers.alt() => {}
                    _ => {
                        if let Some(t) = text {
                            let before = self.query.len();
                            self.query.extend(t.chars().filter(|c| !c.is_control()).take(40));
                            if self.query.len() != before {
                                self.sel = 0;
                                self.menu = None;
                            }
                        }
                    }
                }
            }
            Ev::Key(_) => {}
        }
        Act::None
    }

    /// Scrolls the grid so the selected app is in view.
    pub fn follow(&self) -> Task<Ev> {
        let shown = self.shown();
        let items = sections(&self.apps, &shown, !self.query.trim().is_empty(), COLS);
        let y = (row_y(&items, self.sel) - TILE_H).max(0.0);
        iced::widget::operation::scroll_to(scroll_id(), scrollable::AbsoluteOffset { x: None, y: Some(y) })
    }
}

const SCROLL_ID: &str = "tripppin-launcher-grid";

fn scroll_id() -> &'static str {
    SCROLL_ID
}

/// What the launcher listens for while it is open.
pub fn subscription(l: &Launcher, frames: bool) -> Subscription<Ev> {
    let mut subs = vec![event::listen_with(|e, _, _| match e {
        iced::Event::Keyboard(k) => Some(Ev::Key(k)),
        _ => None,
    })];
    if frames && l.moving() {
        subs.push(iced::window::frames().map(Ev::Frame));
    }
    Subscription::batch(subs)
}

// ---- drawing ----------------------------------------------------------------------------

fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a.clamp(0.0, 1.0), ..c }
}

fn outline(c: Color) -> Border {
    Border { color: c, width: 1.0, radius: 0.0.into() }
}

fn art<'a>(a: &App, p: &'static Palette, t: f32) -> El<'a, Ev> {
    let size = 38.0;
    let key = a.glyph.as_deref().unwrap_or(&a.name).to_lowercase();
    if key == "ask" {
        return container(svg(kit::logo(p)).width(25).height(30).opacity(t)).center(size).into();
    }
    if key == "trippers" {
        return container(kit::icon(kit::Icon::Trippers, 27., fade(p.text, t))).center(size).into();
    }
    let art = match key.as_str() {
        "files" | "org.gnome.nautilus" | "org.xfce.thunar" => Some((
            "#eaf1f7",
            "#4b7da9",
            "<path d=\"M10 15h11l3 3h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V17a2 2 0 0 1 2-2\" fill=\"#74a9d2\"/><path d=\"M8 21h32l-3 12a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2z\" fill=\"#94c1e2\"/>",
        )),
        "settings" => Some((
            "#eeeff4",
            "#666e8a",
            "<path d=\"m24 9 3 1 3-2 4 4-2 3 1 3 3 2v6l-3 1-1 3 2 3-4 4-3-2-3 1-2 3h-6l-1-3-3-1-3 2-4-4 2-3-1-3-3-2v-6l3-1 1-3-2-3 4-4 3 2 3-1 2-3h6z\" fill=\"#8891ab\" transform=\"translate(3 0) scale(.88)\"/><circle cx=\"24\" cy=\"24\" r=\"6\" fill=\"#f7f7fa\"/>",
        )),
        "terminal" | "kitty" | "org.gnome.terminal" => Some((
            "#272c31",
            "#f4f5f1",
            "<path d=\"m13 16 7 6-7 6m10 0h9\" fill=\"none\" stroke=\"#9cdbb5\" stroke-width=\"3\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
        )),
        _ if key.contains("chrom") || key.contains("chrome") => Some((
            "#f5f5f3",
            "#507fca",
            "<circle cx=\"24\" cy=\"24\" r=\"17\" fill=\"#e75d52\"/><path d=\"M9 15h18l9 15H19z\" fill=\"#e7c84d\"/><path d=\"M9 15a17 17 0 0 0 15 26l9-11-6-10H18z\" fill=\"#54a66b\"/><circle cx=\"24\" cy=\"24\" r=\"8\" fill=\"#5689d6\" stroke=\"white\" stroke-width=\"3\"/>",
        )),
        _ if key.contains("firefox") => Some((
            "#fff0e6",
            "#d96734",
            "<path d=\"M37 13c-2 4-5 5-8 5 3-4 3-8 0-12 0 5-5 6-7 10-2-3-2-6-1-9-8 6-13 13-11 22 2 9 12 13 21 8 8-5 10-16 6-24z\" fill=\"#ef8b42\"/><path d=\"M16 29c3-7 10-8 15-5 3 2 4 6 2 9-4 7-15 6-17-4z\" fill=\"#8b5bbb\"/>",
        )),
        _ if key.contains("code") || key.contains("vscode") => Some((
            "#e9f1f8",
            "#407cac",
            "<path d=\"m31 9 9 4v22l-9 4-16-12-5 4-4-3 8-8-8-8 4-3 5 4z\" fill=\"#397fb2\"/><path d=\"m31 15-12 9 12 9z\" fill=\"#75b8e2\"/>",
        )),
        "apps" => Some((
            "#eef3ee",
            "#527d5e",
            "<rect x=\"10\" y=\"10\" width=\"12\" height=\"12\" rx=\"3\" fill=\"#76a584\"/><rect x=\"26\" y=\"10\" width=\"12\" height=\"12\" rx=\"3\" fill=\"#a9c3a9\"/><rect x=\"10\" y=\"26\" width=\"12\" height=\"12\" rx=\"3\" fill=\"#a9c3a9\"/><rect x=\"26\" y=\"26\" width=\"12\" height=\"12\" rx=\"3\" fill=\"#76a584\"/>",
        )),
        _ => None,
    };
    if let Some((bg, _, shape)) = art {
        let markup = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 48 48\"><rect x=\"1\" y=\"1\" width=\"46\" height=\"46\" rx=\"14\" fill=\"{bg}\"/>{shape}</svg>"
        );
        return svg(svg::Handle::from_memory(markup.into_bytes())).width(size).height(size).opacity(t).into();
    }
    match &a.icon {
        Some(path) if path.extension().is_some_and(|e| e == "svg") => {
            svg(svg::Handle::from_path(path)).width(size).height(size).opacity(t).into()
        }
        Some(path) => image(image::Handle::from_path(path)).width(size).height(size).opacity(t).into(),
        None => {
            let c = fade(p.line_strong, t);
            let initial = a.name.chars().next().unwrap_or('?').to_uppercase().to_string();
            container(text(crate::theme::shown(initial)).font(label_bold()).size(15).color(fade(p.muted, t)))
                .width(size)
                .height(size)
                .center(Length::Shrink)
                .style(move |_| container::Style { border: outline(c), ..Default::default() })
                .into()
        }
    }
}

fn tile<'a>(l: &'a Launcher, p: &'static Palette, i: usize, selected: bool, t: f32) -> El<'a, Ev> {
    let a = &l.apps[i];
    let body: El<'a, Ev> = if l.menu == Some(i) {
        let pin = if l.is_pinned(a) { "Unpin" } else { "Pin to dock" };
        let mut col = row![action(pin, p, Ev::Pin(i), p.text), kit::vrule(p.line)];
        if !a.ours {
            col = col
                .push(action(if a.hidden { "Unhide" } else { "Hide from apps" }, p, Ev::Hide(i), p.muted))
                .push(kit::vrule(p.line));
        }
        col.push(action("Open", p, Ev::Launch(i), p.muted)).into()
    } else {
        let pinned = l.is_pinned(a);
        button(
            container(
                row![
                    container(art(a, p, t)).width(42).height(42).center(Length::Shrink),
                    text(crate::theme::shown(a.name.clone())).font(ui_bold()).size(15.0).color(fade(p.text, t)),
                    Space::new().width(Length::Fill),
                    text(if pinned { "Pinned" } else { "" }).font(label_font()).size(11.0).color(fade(p.dim, t))
                ]
                .spacing(13)
                .align_y(Alignment::Center),
            )
            .padding(Padding::from([7.0, 11.0]))
            .center_y(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(0)
        .style(move |_, st| button::Style {
            background: matches!(st, button::Status::Hovered | button::Status::Pressed)
                .then_some(Background::Color(fade(p.raised, t))),
            text_color: p.text,
            border: Border {
                color: if selected {
                    fade(p.signal, t)
                } else if matches!(st, button::Status::Hovered | button::Status::Pressed) {
                    fade(p.line, t)
                } else {
                    Color::TRANSPARENT
                },
                width: if selected { 1.5 } else { 1.0 },
                radius: 15.0.into(),
            },
            ..Default::default()
        })
        .on_press(Ev::Launch(i))
        .into()
    };
    mouse_area(container(body).width(Length::Fill).height(TILE_H)).on_right_press(Ev::Menu(i)).into()
}

fn action<'a>(label: &str, p: &'static Palette, on: Ev, c: Color) -> El<'a, Ev> {
    button(container(text(label.to_owned()).font(label_font()).size(12.0).color(c)).center(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(0)
        .style(move |_, st| button::Style {
            background: matches!(st, button::Status::Hovered | button::Status::Pressed)
                .then_some(Background::Color(p.raised)),
            text_color: p.text,
            ..Default::default()
        })
        .on_press(on)
        .into()
}

pub fn view(l: &Launcher) -> El<'_, Ev> {
    let p = l.mode.palette();
    let t = l.enter.value.clamp(0.0, 1.0);
    let shown = l.shown();
    let searching = !l.query.trim().is_empty();
    let items = sections(&l.apps, &shown, searching, COLS);

    let mut grid = column![].spacing(GAP);
    for it in items {
        match it {
            Item::Label(s) => {
                grid = grid.push(
                    container(
                        text(if s == OURS_LABEL { "Tripppin".to_owned() } else { s })
                            .font(ui_bold())
                            .size(11.0)
                            .color(fade(p.dim, t)),
                    )
                    .height(LABEL_H - GAP)
                    .align_y(Alignment::End),
                );
            }
            Item::Headers(segs) => {
                let mut hdrs = row![].spacing(GAP);
                for (s, span) in segs {
                    let w = span as f32 * TILE_W + span.saturating_sub(1) as f32 * GAP;
                    hdrs = hdrs.push(
                        container(text(s).font(ui_bold()).size(11.0).color(fade(p.dim, t)))
                            .width(w)
                            .height(LABEL_H - GAP)
                            .align_y(Alignment::End),
                    );
                }
                grid = grid.push(hdrs);
            }
            Item::Row(r) => {
                let mut tiles = row![].spacing(GAP).width(Length::Fill);
                for pos in r {
                    tiles = tiles.push(tile(l, p, shown[pos], pos == l.sel, t));
                }
                grid = grid.push(tiles);
            }
        }
    }
    let body: El<'_, Ev> = if shown.is_empty() {
        let msg = if l.apps.is_empty() { "LOOKING FOR APPS…" } else { "NOTHING INSTALLED MATCHES" };
        container(kit::mono(msg, 11.0, fade(p.dim, t))).padding(12).into()
    } else {
        crate::elastic::elastic(scrollable(grid).id(scroll_id()).width(Length::Fill).height(Length::Fill)).into()
    };

    let head = row![
        text("All apps").font(ui_bold()).size(28).color(fade(p.text, t)),
        Space::new().width(Length::Fill),
        text(crate::theme::shown("Type to search · Enter to open")).font(label_font()).size(12).color(fade(p.dim, t)),
    ]
    .align_y(Alignment::End);

    let caret = if t > 0.9 { "_" } else { "" };
    let find = container(
        row![
            kit::icon(crate::kit::Icon::Search, 17.0, fade(p.muted, t)),
            text(if l.query.is_empty() { "Find an app".to_string() } else { format!("{}{caret}", l.query) },)
                .font(label_font())
                .size(14.0)
                .color(fade(if l.query.is_empty() { p.dim } else { p.text }, t)),
            Space::new().width(Length::Fill),
            text(shown.len().to_string()).font(label_font()).size(12.0).color(fade(p.dim, t)),
        ]
        .spacing(16)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 14.0]))
    .height(48)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(fade(p.inset, t))),
        border: Border { color: fade(p.line, t), width: 1.0, radius: 14.0.into() },
        ..Default::default()
    });

    let store_label = if searching {
        format!("Search more apps for ‘{}’ →", l.query.trim())
    } else {
        "Browse more apps →".to_string()
    };
    let store = button(
        container(text(store_label).font(label_font()).size(12.0).color(fade(p.text, t)))
            .padding(Padding::from([0.0, 14.0]))
            .center_y(Length::Fill),
    )
    .width(Length::Fill)
    .height(40)
    .padding(0)
    .style(move |_, st| button::Style {
        background: Some(Background::Color(if matches!(st, button::Status::Hovered | button::Status::Pressed) {
            p.raised
        } else {
            fade(p.panel, t)
        })),
        text_color: p.text,
        border: Border { color: fade(p.line, t), width: 1.0, radius: 13.0.into() },
        ..Default::default()
    })
    .on_press(Ev::Store);

    let hidden_n = l.hidden_count();
    let toggle = button(
        container(
            text(if l.show_hidden { "Hide hidden apps".to_string() } else { format!("Show hidden ({hidden_n})") })
                .font(label_font())
                .size(11.0)
                .color(fade(p.muted, t)),
        )
        .padding(Padding::from([0.0, 14.0]))
        .center_y(Length::Fill),
    )
    .height(28)
    .padding(0)
    .style(move |_, st| button::Style {
        background: matches!(st, button::Status::Hovered | button::Status::Pressed)
            .then_some(Background::Color(fade(p.raised, t))),
        text_color: p.text,
        ..Default::default()
    })
    .on_press(Ev::ToggleHidden);
    let bottom = row![store, toggle].spacing(8).align_y(Alignment::Center);

    // It settles in: the content rises a little as it fades up.
    let rise = (1.0 - l.enter.value).clamp(0.0, 1.0) * 28.0;
    let content = column![head, find, body, bottom].spacing(12).width(GRID_W);
    mouse_area(
        container(
            container(content)
                .padding(Padding { top: 24.0 + rise, bottom: 24.0 - rise.min(20.0), left: 24.0, right: 24.0 })
                .style(move |_| container::Style {
                    background: Some(Background::Color(fade(p.panel, t))),
                    border: Border { color: fade(p.line, t), width: 1.0, radius: 24.0.into() },
                    ..Default::default()
                }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(fade(p.inset, 0.72 * t))),
            ..Default::default()
        }),
    )
    .on_press(Ev::Close)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, ours: bool) -> App {
        App {
            name: name.into(),
            exec: name.to_lowercase(),
            class: name.to_lowercase(),
            icon: None,
            glyph: None,
            label: short(name),
            ours,
            id: name.to_lowercase(),
            hidden: false,
            system_hidden: false,
        }
    }

    fn sample() -> Vec<App> {
        arrange(
            vec![app("Ask", true), app("Terminal", true)],
            vec![
                app("Zed", false),
                app("Firefox", false),
                app("Calculator", false),
                app("firefox", false),
                app("Files Pro", false),
            ],
        )
    }

    #[test]
    fn ours_first_then_alphabetical_without_duplicates() {
        let names: Vec<_> = sample().iter().map(|a| a.name.clone()).collect();
        assert_eq!(names, ["Ask", "Terminal", "Calculator", "Files Pro", "Firefox", "Zed"]);
    }

    #[test]
    fn typing_filters_and_prefixes_come_first() {
        let apps = sample();
        let names = |q: &str| visible(&apps, q).into_iter().map(|i| apps[i].name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("fi"), ["Files Pro", "Firefox"]);
        assert_eq!(names("pro"), ["Files Pro"]);
        assert_eq!(names("ox"), ["Firefox"]);
        assert_eq!(names("TERM"), ["Terminal"]);
        assert!(names("nothing").is_empty());
        assert_eq!(visible(&apps, "  ").len(), apps.len());
    }

    #[test]
    fn sections_put_ours_first_then_letters() {
        let apps = sample();
        let all: Vec<usize> = (0..apps.len()).collect();
        let items = sections(&apps, &all, false, 2);
        assert_eq!(
            items,
            vec![
                Item::Label("TRIPPPIN".into()),
                Item::Row(vec![0, 1]),
                Item::Label("C".into()),
                Item::Row(vec![2]),
                Item::Label("F".into()),
                Item::Row(vec![3, 4]),
                Item::Label("Z".into()),
                Item::Row(vec![5]),
            ]
        );
        // Searching shows one plain grid.
        assert_eq!(sections(&apps, &[2, 3, 4], true, 2), vec![Item::Row(vec![0, 1]), Item::Row(vec![2])]);
        // Wider rows pack sparse letter groups side by side instead of stacking one letter per row.
        assert_eq!(
            sections(&apps, &all, false, 4),
            vec![
                Item::Label("TRIPPPIN".into()),
                Item::Row(vec![0, 1]),
                Item::Headers(vec![("C".into(), 1), ("F".into(), 2), ("Z".into(), 1)]),
                Item::Row(vec![2, 3, 4, 5]),
            ]
        );
    }

    #[test]
    fn arrows_move_through_the_grid() {
        let apps = sample();
        let all: Vec<usize> = (0..apps.len()).collect();
        let items = sections(&apps, &all, false, 2);
        assert_eq!(step(&items, 0, 1, 0, 6), 1);
        assert_eq!(step(&items, 5, 1, 0, 6), 5);
        assert_eq!(step(&items, 1, 0, 1, 6), 2);
        assert_eq!(step(&items, 4, 0, 1, 6), 5);
        assert_eq!(step(&items, 4, 0, -1, 6), 2);
        assert_eq!(step(&items, 0, 0, -1, 6), 0);
    }

    #[test]
    fn launcher_entries_lose_field_codes() {
        assert_eq!(clean_exec("vlc --started-from-file %U"), "vlc --started-from-file");
        assert_eq!(clean_exec("/usr/bin/flatpak run org.x.App @@u %U @@"), "/usr/bin/flatpak run org.x.App");
        let t = "[Desktop Entry]\nType=Application\nName=VLC\nExec=vlc %U\nIcon=vlc\nStartupWMClass=vlc\n";
        let (name, exec, icon, wm, _) = parse(t).unwrap();
        assert_eq!(
            (name.as_str(), exec.as_str(), icon.as_deref(), wm.as_deref()),
            ("VLC", "vlc", Some("vlc"), Some("vlc"))
        );
        let hidden = parse("[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n").unwrap();
        assert!(hidden_by_default("x", &hidden.4));
        assert!(parse("[Desktop Entry]\nType=Application\nName=X\nExec=x\nHidden=true\n").is_none());
    }

    #[test]
    fn system_helpers_are_hidden_and_the_owner_decides_the_rest() {
        let plain = Entry::default();
        assert!(hidden_by_default("foot-server", &plain));
        assert!(hidden_by_default("footclient", &plain));
        assert!(hidden_by_default("avahi-discover", &plain));
        assert!(!hidden_by_default("firefox", &plain));
        assert!(hidden_by_default("htop", &Entry { terminal: true, ..Default::default() }));
        let kde = Entry { only_show_in: Some(vec!["KDE".into()]), ..Default::default() };
        assert!(hidden_by_default("kfoo", &kde));
        let ours = Entry { only_show_in: Some(vec!["Hyprland".into()]), ..Default::default() };
        assert!(!hidden_by_default("kfoo", &ours));
        let owner: HashSet<String> = ["firefox".to_string(), "!foot".to_string()].into();
        assert!(is_hidden("Firefox", false, &owner));
        assert!(!is_hidden("foot", true, &owner));
        assert!(is_hidden("foot-server", true, &owner));
        assert!(!is_hidden("vlc", false, &owner));
    }

    #[test]
    fn the_store_gets_what_was_typed() {
        assert_eq!(store_command(""), "tripppin-desktop apps");
        assert_eq!(store_command(" vlc "), "tripppin-desktop apps 'vlc'");
        assert_eq!(store_command("it's"), "tripppin-desktop apps 'it'\\''s'");
    }
}
