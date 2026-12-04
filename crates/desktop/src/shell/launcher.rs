//! The app launcher (Super+D): a full-screen overlay with a FIND field and every installed app
//! in a grid, our own first, the rest alphabetical under letter labels.
//!
//! Like the overview it is drawn by the running shell as one more layer surface;
//! `tripppin-desktop shell --apps` tells the shell to toggle it through the shell socket, and
//! when no shell is running the same overlay runs as a program of its own.

use super::dock::{self, Pin};
use super::hypr;
use crate::kit::{self, El};
use crate::spring::Spring;
use crate::theme::{LABEL, LABEL_BOLD, Mode, Palette, UI_BOLD};
use iced::widget::{Space, button, column, container, image, mouse_area, row, scrollable, svg, text};
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, Task, event, keyboard};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

const COLS: usize = 7;
const TILE_W: f32 = 130.0;
const TILE_H: f32 = 104.0;
const GAP: f32 = 8.0;
const LABEL_H: f32 = 30.0;
const GRID_W: f32 = COLS as f32 * TILE_W + (COLS as f32 - 1.0) * GAP;
const OURS_LABEL: &str = "TRIPPPIN";

/// Our own apps, always first: name, command, window class, dock label, glyph.
const OURS: [(&str, &str, &str, &str, &str); 5] = [
    ("Ask", "tripppin-desktop ask", "tripppin-ask", "ASK", "AI"),
    ("Files", "tripppin-desktop files", "tripppin-files", "FILES", "[=]"),
    ("Apps", "tripppin-desktop apps", "tripppin-apps", "STORE", "[+]"),
    ("Settings", "tripppin-desktop settings", "tripppin-settings", "SET", "(*)"),
    ("Terminal", "kitty", "kitty", "TERM", ">_"),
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

fn dirs() -> Vec<PathBuf> {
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
        .filter(|w| !(w.len() == 2 && w.starts_with('%')) && !w.starts_with("@@"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One `.desktop` file: `None` for hidden entries and anything that isn't an app.
fn parse(id: &str, text: &str) -> Option<(String, String, Option<String>, Option<String>)> {
    let (mut name, mut exec, mut app, mut hidden, mut main) = (None, None, false, false, false);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
        } else if main && let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "Name" => name = Some(v.trim().to_string()),
                "Exec" => exec = Some(clean_exec(v)),
                "Type" => app = v.trim() == "Application",
                "NoDisplay" | "Hidden" => hidden |= v.trim() == "true",
                _ => {}
            }
        }
    }
    let (icon, wm) = dock::icon_of(text);
    let _ = id;
    (app && !hidden).then_some(())?;
    Some((name?, exec.filter(|e| !e.is_empty())?, icon, wm))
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
    });
    let mut found: Vec<App> = Vec::new();
    for share in dirs() {
        let Ok(files) = std::fs::read_dir(share.join("applications")) else { continue };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let Some((name, exec, icon, wm)) = std::fs::read_to_string(&path).ok().and_then(|t| parse(&id, &t)) else {
                continue;
            };
            let icon = icon.and_then(|i| icon_in(&i));
            let class = wm.unwrap_or(id);
            found.push(App { label: short(&name), name, exec, class, icon, glyph: None, ours: false });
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
    s.chars().filter(|c| c.is_alphanumeric()).take(6).collect::<String>().to_uppercase()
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
    Row(Vec<usize>),
}

/// The visible apps in sections: ours, then a letter at a time; one plain grid when searching.
pub fn sections(apps: &[App], shown: &[usize], searching: bool, cols: usize) -> Vec<Item> {
    let mut out = Vec::new();
    let mut group: Vec<usize> = Vec::new();
    let mut current: Option<String> = None;
    let flush = |out: &mut Vec<Item>, group: &mut Vec<usize>| {
        for c in group.chunks(cols) {
            out.push(Item::Row(c.to_vec()));
        }
        group.clear();
    };
    for (pos, &i) in shown.iter().enumerate() {
        if !searching {
            let key = if apps[i].ours {
                OURS_LABEL.to_string()
            } else {
                match apps[i].name.chars().next().filter(|c| c.is_alphabetic()) {
                    Some(c) => c.to_uppercase().to_string(),
                    None => "#".into(),
                }
            };
            if current.as_ref() != Some(&key) {
                flush(&mut out, &mut group);
                out.push(Item::Label(key.clone()));
                current = Some(key);
            }
        }
        group.push(pos);
    }
    flush(&mut out, &mut group);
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
            Item::Label(_) => y += LABEL_H,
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
        Launcher { mode, apps: Vec::new(), query: String::new(), sel: 0, menu: None, pinned: pin_names(), enter }
    }

    /// Reads the installed apps off the main thread.
    pub fn load() -> Task<Ev> {
        Task::perform(async { scan() }, Ev::Apps)
    }

    pub fn moving(&self) -> bool {
        self.enter.moving()
    }

    fn shown(&self) -> Vec<usize> {
        visible(&self.apps, &self.query)
    }

    fn is_pinned(&self, a: &App) -> bool {
        self.pinned.contains(&a.name.to_lowercase()) || self.pinned.contains(&a.class.to_lowercase())
    }

    fn launch(&self, i: usize) {
        if let Some(a) = self.apps.get(i) {
            let exec = a.exec.clone();
            std::thread::spawn(move || hypr::dispatch(&format!("exec {exec}")));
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
    let size = 44.0;
    if let Some(g) = &a.glyph {
        let c = fade(p.text, t);
        return container(text(g.clone()).font(LABEL_BOLD).size(15).color(c))
            .width(size)
            .height(size)
            .center(Length::Shrink)
            .style(move |_| container::Style { border: outline(c), ..Default::default() })
            .into();
    }
    match &a.icon {
        Some(path) if path.extension().is_some_and(|e| e == "svg") => {
            svg(svg::Handle::from_path(path)).width(size).height(size).opacity(t).into()
        }
        Some(path) => image(image::Handle::from_path(path)).width(size).height(size).opacity(t).into(),
        None => {
            let c = fade(p.line_strong, t);
            let initial = a.name.chars().next().unwrap_or('?').to_uppercase().to_string();
            container(text(initial).font(LABEL_BOLD).size(15).color(fade(p.muted, t)))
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
        let pin = if l.is_pinned(a) { "UNPIN" } else { "PIN TO DOCK" };
        column![action(pin, p, Ev::Pin(i), p.text), kit::rule(p.line), action("OPEN", p, Ev::Launch(i), p.muted),]
            .into()
    } else {
        let name: String = a.name.to_uppercase().chars().take(15).collect();
        let pinned = l.is_pinned(a);
        button(
            container(
                column![art(a, p, t), kit::mono(name, 10.0, fade(if selected { p.signal } else { p.muted }, t))]
                    .spacing(10)
                    .align_x(Alignment::Center),
            )
            .center(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(0)
        .style(move |_, st| button::Style {
            background: (selected || matches!(st, button::Status::Hovered | button::Status::Pressed))
                .then_some(Background::Color(p.raised)),
            text_color: p.text,
            border: Border {
                color: if selected {
                    p.signal
                } else if pinned {
                    p.line_strong
                } else {
                    Color::TRANSPARENT
                },
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .on_press(Ev::Launch(i))
        .into()
    };
    mouse_area(
        container(body)
            .width(TILE_W)
            .height(TILE_H)
            .style(move |_| container::Style { border: outline(fade(p.line, t)), ..Default::default() }),
    )
    .on_right_press(Ev::Menu(i))
    .into()
}

fn action<'a>(label: &str, p: &'static Palette, on: Ev, c: Color) -> El<'a, Ev> {
    button(container(kit::mono(label, 10.0, c)).center(Length::Fill))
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
                grid = grid
                    .push(container(kit::mono(s, 11.0, fade(p.dim, t))).height(LABEL_H - GAP).align_y(Alignment::End));
            }
            Item::Row(r) => {
                let mut tiles = row![].spacing(GAP);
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
        scrollable(grid).id(scroll_id()).width(Length::Fill).height(Length::Fill).into()
    };

    let head = row![
        text("Apps").font(UI_BOLD).size(34).color(fade(p.text, t)),
        Space::new().width(Length::Fill),
        text("TYPE TO FIND · ENTER OPENS · RIGHT-CLICK TO PIN · ESC TO CLOSE")
            .font(LABEL)
            .size(11)
            .color(fade(p.dim, t)),
    ]
    .align_y(Alignment::End);

    let caret = if t > 0.9 { "_" } else { "" };
    let find = container(
        row![
            kit::mono("FIND", 11.0, fade(p.signal, t)),
            kit::mono(format!("{}{caret}", l.query), 14.0, fade(p.text, t)),
            Space::new().width(Length::Fill),
            kit::mono(format!("{} APPS", shown.len()), 11.0, fade(p.dim, t)),
        ]
        .spacing(16)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 14.0]))
    .height(44)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(fade(p.panel, t))),
        border: outline(fade(p.line_strong, t)),
        ..Default::default()
    });

    let store_label = if searching {
        format!("NOT INSTALLED? FIND \"{}\" IN APPS →", l.query.trim().to_uppercase())
    } else {
        "NOT INSTALLED? FIND IT IN APPS →".to_string()
    };
    let store = button(
        container(kit::mono(store_label, 11.0, fade(p.text, t)))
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
        border: outline(fade(p.line_strong, t)),
        ..Default::default()
    })
    .on_press(Ev::Store);

    // It settles in: the content rises a little as it fades up.
    let rise = (1.0 - l.enter.value).clamp(0.0, 1.0) * 28.0;
    let content = column![head, kit::rule(fade(p.line, t)), find, body, store].spacing(14).width(GRID_W + 16.0);
    mouse_area(
        container(container(content).padding(Padding {
            top: 36.0 + rise,
            bottom: 40.0 - rise.min(28.0),
            ..Padding::ZERO
        }))
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(fade(p.inset, 0.97 * t))),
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
        let (name, exec, icon, wm) = parse("vlc", t).unwrap();
        assert_eq!(
            (name.as_str(), exec.as_str(), icon.as_deref(), wm.as_deref()),
            ("VLC", "vlc", Some("vlc"), Some("vlc"))
        );
        assert!(parse("x", "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n").is_none());
    }

    #[test]
    fn the_store_gets_what_was_typed() {
        assert_eq!(store_command(""), "tripppin-desktop apps");
        assert_eq!(store_command(" vlc "), "tripppin-desktop apps 'vlc'");
        assert_eq!(store_command("it's"), "tripppin-desktop apps 'it'\\''s'");
    }
}
