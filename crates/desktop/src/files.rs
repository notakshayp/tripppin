//! Files: tabs of folders, places down the left, a grid or list, and a details pane.

use crate::kit::{self, El, Key};
use crate::theme::Caps;
use crate::theme::{self, Mode, Palette};
use iced::keyboard::{self, Key as K, key::Named};
use iced::widget::image::Handle;
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, text, text_input};
use iced::{Alignment, Background, Color, ContentFit, Length, Padding, Subscription, Task};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const THUMB: u32 = 320;
const THUMBS_AT_ONCE: usize = 4;
const GAP: f32 = 12.0;
const GRID_ART: f32 = 76.;
const LIST_ROW: f32 = 38.;
const SIDEBAR: f32 = 200.0;
const RAIL: f32 = 44.0;
const DETAILS: f32 = 300.0;

/// Widths of the places column and the details pane for a window `w` px wide: the places
/// shrink to an icon rail under 900 px, the details pane hides under 1000 px.
fn panes(w: f32) -> (f32, f32) {
    (if w < 900.0 { RAIL } else { SIDEBAR }, if w < 1000.0 { 0.0 } else { DETAILS })
}

#[derive(Clone, Debug)]
pub enum Msg {
    Look(Mode),
    Go(PathBuf),
    /// A place in the sidebar: made first if it is missing.
    Place(PathBuf),
    Back,
    Forward,
    Up,
    NewTab,
    CloseTab(usize),
    Tab(usize),
    Find(String),
    View(usize),
    Scrolled(f32, f32),
    Sort(SortKey),
    Select(PathBuf),
    Context(PathBuf),
    CloseMenu,
    Open(PathBuf),
    OpenSelected,
    Share,
    Ask,
    Thumb(PathBuf, Option<Handle>),
    /// A key press, and whether a text field already took it.
    Key(keyboard::Event, bool),
    Resized(iced::Size),
    Input(String),
    Submit,
    Cancel,
    NewFolder,
    Rename,
    Trash,
    Restore,
    Copy,
    Cut,
    Paste,
    SelectAll,
    Terminal,
    Props,
    PathEdit,
    PathInput(String),
    PathPick(PathBuf),
    PathSubmit,
    Reload,
    AskEmpty,
    EmptyTrash,
    DropOn(PathBuf),
    DragEnd,
    DragClear,
    Win(kit::Win),
    Ev(kit::WinEvent),
    Shot(iced::window::Screenshot),
}

// ---------------------------------------------------------------- pure helpers

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Image,
    Document,
    Audio,
    Video,
    Archive,
    Code,
    Other,
}

impl Kind {
    /// What the kind is called in the list.
    fn name(self) -> &'static str {
        match self {
            Kind::Folder => "Folder",
            Kind::Image => "Image",
            Kind::Document => "Document",
            Kind::Audio => "Audio",
            Kind::Video => "Video",
            Kind::Archive => "Archive",
            Kind::Code => "Source",
            Kind::Other => "File",
        }
    }
    /// A flat fallback when there is no thumbnail.
    fn glyph(self) -> kit::Icon {
        match self {
            Kind::Folder => kit::Icon::Folder,
            Kind::Image | Kind::Video => kit::Icon::Image,
            Kind::Audio => kit::Icon::Music,
            Kind::Code => kit::Icon::Terminal,
            Kind::Archive | Kind::Document | Kind::Other => kit::Icon::File,
        }
    }
    /// Words a search can use for this kind ("photos", "music").
    fn words(self) -> &'static [&'static str] {
        match self {
            Kind::Folder => &["folder", "folders", "directory"],
            Kind::Image => &["image", "images", "photo", "photos", "picture", "pictures"],
            Kind::Document => &["document", "documents", "doc", "docs", "text"],
            Kind::Audio => &["audio", "music", "song", "songs", "sound"],
            Kind::Video => &["video", "videos", "movie", "movies", "film"],
            Kind::Archive => &["archive", "archives", "zip"],
            Kind::Code => &["code", "source", "script"],
            Kind::Other => &["file", "files"],
        }
    }
}

pub fn kind_of(name: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    let ext = ext_of(name);
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "heic" | "tif" | "tiff" | "avif" => Kind::Image,
        "pdf" | "txt" | "md" | "doc" | "docx" | "odt" | "rtf" | "epub" | "csv" | "xls" | "xlsx" | "ods" | "ppt"
        | "pptx" => Kind::Document,
        "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" | "aac" => Kind::Audio,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => Kind::Video,
        "zip" | "tar" | "gz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "iso" => Kind::Archive,
        "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "go" | "sh" | "toml" | "json" | "yaml" | "yml" | "html"
        | "css" => Kind::Code,
        _ => Kind::Other,
    }
}

fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() => e.to_lowercase(),
        _ => String::new(),
    }
}

/// Does `q` (words, all of which must match) fit this entry's name, extension or kind?
pub fn matches(name: &str, kind: Kind, q: &str) -> bool {
    let name = name.to_lowercase();
    let ext = ext_of(&name);
    q.to_lowercase().split_whitespace().all(|t| {
        name.contains(t) || ext == t || (t.len() >= 3 && kind.words().iter().any(|w| *w == t || w.starts_with(t)))
    })
}

/// `/home/ann/Photos` as clickable pieces: ("/HOME", /home), ("/ANN", /home/ann), ...
pub fn breadcrumb(path: &Path) -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    let mut acc = PathBuf::from("/");
    for c in path.components() {
        if let std::path::Component::Normal(n) = c {
            acc.push(n);
            out.push((format!("/{}", n.to_string_lossy().caps()), acc.clone()));
        }
    }
    if out.is_empty() {
        out.push(("/".into(), PathBuf::from("/")));
    }
    out
}

/// A name that `taken` doesn't know yet: "a.txt", "a.2.txt", "a.3.txt".
pub fn unique_name(name: &str, taken: &dyn Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (2..).map(|n| format!("{stem}.{n}{ext}")).find(|c| !taken(c)).unwrap_or_else(|| name.to_string())
}

/// The path as the trash's `.trashinfo` wants it: percent-encoded, slashes kept.
pub fn encode_trash_path(p: &str) -> String {
    let mut s = String::new();
    for b in p.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => s.push(b as char),
            _ => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

fn human(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1000.0 && i < 4 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", U[i]) }
}

/// DD.MM.YYYY (UTC) from seconds since 1970.
fn date(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}.{m:02}.{y}")
}

fn ellipsize(s: &str, n: usize) -> String {
    kit::ellipsize(s, n)
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn trash_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".local/share"))
        .join("Trash")
}

/// Removable drives: mounts under /media or /run/media, as (name, path).
fn devices() -> Vec<(String, PathBuf)> {
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    parse_devices(&mounts)
}

pub fn parse_devices(mounts: &str) -> Vec<(String, PathBuf)> {
    mounts
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|m| m.replace("\\040", " "))
        .filter(|m| m.starts_with("/media/") || m.starts_with("/run/media/"))
        .map(|m| {
            let p = PathBuf::from(&m);
            (p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(m), p)
        })
        .collect()
}

// ------------------------------------------------------------ navigation helpers

/// Back and forward stacks for one tab.
#[derive(Default, Clone, Debug)]
pub struct History {
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl History {
    /// Leaves `cur` for a new place: it becomes the thing Back returns to.
    pub fn visit(&mut self, cur: &Path) {
        self.back.push(cur.to_path_buf());
        self.forward.clear();
    }
    pub fn back(&mut self, cur: &Path) -> Option<PathBuf> {
        let p = self.back.pop()?;
        self.forward.push(cur.to_path_buf());
        Some(p)
    }
    pub fn forward(&mut self, cur: &Path) -> Option<PathBuf> {
        let p = self.forward.pop()?;
        self.back.push(cur.to_path_buf());
        Some(p)
    }
    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

/// `~` and `~/x` to the home folder.
pub fn expand_tilde(s: &str, home: &Path) -> PathBuf {
    match s.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if s == "~" => home.to_path_buf(),
        None => PathBuf::from(s),
    }
}

/// Child folders that complete what has been typed: `/home/a/Do` gives `/home/a/Documents`,
/// `/home/a/Downloads`. A trailing slash lists every child. Hidden folders only show when the
/// typed name starts with a dot.
pub fn complete(input: &str, home: &Path) -> Vec<PathBuf> {
    let full = expand_tilde(input, home);
    let s = full.to_string_lossy().to_string();
    let (dir, prefix) = match s.rfind('/') {
        Some(0) => (PathBuf::from("/"), s[1..].to_string()),
        Some(i) => (PathBuf::from(&s[..i]), s[i + 1..].to_string()),
        None => return vec![],
    };
    let pl = prefix.to_lowercase();
    let mut out: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.starts_with(&pl) && (!n.starts_with('.') || pl.starts_with('.'))
        })
        .map(|e| e.path())
        .collect();
    out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    out.truncate(12);
    out
}

/// The longest start every path shares ("/h/Do" for "/h/Documents" and "/h/Downloads").
pub fn common_prefix(paths: &[PathBuf]) -> String {
    let strs: Vec<String> = paths.iter().map(|p| p.to_string_lossy().to_string()).collect();
    let Some(first) = strs.first() else { return String::new() };
    let mut n = first.len();
    for s in &strs[1..] {
        n = n.min(first.chars().zip(s.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum());
    }
    first[..n].to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Kind,
}

/// Folders first, then by the chosen column; `asc` false reverses within each group.
pub fn sort_entries(v: &mut [&Entry], key: SortKey, asc: bool) {
    v.sort_by(|a, b| {
        let by = match key {
            SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortKey::Size => a.size.cmp(&b.size).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            SortKey::Modified => {
                a.modified.cmp(&b.modified).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            }
            SortKey::Kind => {
                a.kind.name().cmp(b.kind.name()).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            }
        };
        b.is_dir.cmp(&a.is_dir).then(if asc { by } else { by.reverse() })
    });
}

/// `XDG_DESKTOP_DIR="$HOME/Desktop"` lines from user-dirs.dirs, as (key, path).
pub fn parse_user_dirs(text: &str, home: &Path) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let (k, v) = l.split_once('=')?;
            if !k.starts_with("XDG_") || !k.ends_with("_DIR") {
                return None;
            }
            let v = v.trim().trim_matches('"');
            let v = match v.strip_prefix("$HOME") {
                Some(rest) => format!("{}{rest}", home.display()),
                None => v.to_string(),
            };
            Some((k.to_string(), PathBuf::from(v)))
        })
        .collect()
}

/// A named user folder: the one in user-dirs.dirs, else `~/<fallback>`.
fn user_dir(key: &str, fallback: &str) -> PathBuf {
    let h = home();
    let text = std::fs::read_to_string(h.join(".config/user-dirs.dirs")).unwrap_or_default();
    parse_user_dirs(&text, &h)
        .into_iter()
        .find(|(k, p)| k == key && *p != h)
        .map(|(_, p)| p)
        .unwrap_or_else(|| h.join(fallback))
}

/// Percent-decodes a `.trashinfo` path.
pub fn decode_trash_path(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn view_file() -> PathBuf {
    home().join(".config/tripppin/files-view")
}

/// (list view?, sort key, ascending) as last left.
fn load_view() -> (bool, SortKey, bool) {
    let t = std::fs::read_to_string(view_file()).unwrap_or_default();
    let mut w = t.split_whitespace();
    let list = if t.trim().is_empty() { true } else { w.next() == Some("list") };
    let key = match w.next() {
        Some("size") => SortKey::Size,
        Some("modified") => SortKey::Modified,
        Some("kind") => SortKey::Kind,
        _ => SortKey::Name,
    };
    (list, key, w.next() != Some("desc"))
}

fn save_view(list: bool, key: SortKey, asc: bool) {
    let k = match key {
        SortKey::Name => "name",
        SortKey::Size => "size",
        SortKey::Modified => "modified",
        SortKey::Kind => "kind",
    };
    let f = view_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ =
        std::fs::write(f, format!("{} {k} {}\n", if list { "list" } else { "grid" }, if asc { "asc" } else { "desc" }));
}

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
/// The pointer and the modifier keys, kept by the event listener without waking the UI.
static CURSOR: (AtomicU32, AtomicU32) = (AtomicU32::new(0), AtomicU32::new(0));
static MODS: AtomicU8 = AtomicU8::new(0);

fn cursor() -> (f32, f32) {
    (f32::from_bits(CURSOR.0.load(Ordering::Relaxed)), f32::from_bits(CURSOR.1.load(Ordering::Relaxed)))
}

fn mods() -> keyboard::Modifiers {
    let m = MODS.load(Ordering::Relaxed);
    let mut r = keyboard::Modifiers::empty();
    if m & 1 != 0 {
        r |= keyboard::Modifiers::SHIFT;
    }
    if m & 2 != 0 {
        r |= keyboard::Modifiers::CTRL;
    }
    r
}

// ------------------------------------------------------------------ the state

#[derive(Clone)]
pub struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    size: u64,
    modified: Option<u64>,
    kind: Kind,
}

fn list_dir(dir: &Path) -> Vec<Entry> {
    let mut v: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                return None;
            }
            let meta = e.metadata().ok()?;
            let is_dir = e.path().is_dir();
            Some(Entry {
                kind: kind_of(&name, is_dir),
                path: e.path(),
                name,
                is_dir,
                size: meta.len(),
                modified: meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs()),
            })
        })
        .collect();
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v
}

fn count(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|r| r.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).count())
        .unwrap_or(0)
}

struct Tab {
    path: PathBuf,
    hist: History,
    entries: Vec<Entry>,
    /// The item the details pane shows (the last one clicked).
    sel: Option<PathBuf>,
    /// Everything selected, `sel` included.
    picked: Vec<PathBuf>,
}

impl Tab {
    fn new(path: PathBuf) -> Tab {
        Tab { entries: list_dir(&path), path, hist: History::default(), sel: None, picked: vec![] }
    }
    fn name(&self) -> String {
        if self.path == home() {
            return "HOME".into();
        }
        self.path.file_name().map(|n| n.to_string_lossy().caps()).unwrap_or_else(|| "/".into())
    }
}

#[derive(Clone, PartialEq)]
enum Mode_ {
    Browse,
    Rename(PathBuf, String),
    NewFolder(String),
    ConfirmEmpty,
    /// The typed path, its completions, the highlighted one, and whether it was refused.
    Path {
        text: String,
        comps: Vec<PathBuf>,
        hi: Option<usize>,
        err: bool,
    },
    Props(Vec<(String, String)>),
}

struct Place {
    name: &'static str,
    path: PathBuf,
    count: usize,
    exists: bool,
}

pub struct Files {
    mode: Mode,
    tabs: Vec<Tab>,
    active: usize,
    find: String,
    list_view: bool,
    sort: SortKey,
    asc: bool,
    win_w: f32,
    win_h: f32,
    viewport: (f32, f32),
    focused: bool,
    edit: Mode_,
    note: String,
    /// What Copy or Cut took, and whether it is a cut.
    clip: Option<(Vec<PathBuf>, bool)>,
    /// The context menu's top-left corner while it is open.
    menu: Option<(f32, f32)>,
    /// Items being dragged and where the press began.
    drag: Option<(Vec<PathBuf>, (f32, f32))>,
    thumbs: HashMap<PathBuf, Handle>,
    requested: HashSet<PathBuf>,
    queue: VecDeque<PathBuf>,
    inflight: usize,
    dims: Option<(PathBuf, (u32, u32))>,
    places: Vec<Place>,
    devices: Vec<(String, PathBuf)>,
}

pub fn run(path: Option<&str>) -> anyhow::Result<()> {
    let start = path.map(trip::paths::expand).filter(|p| p.is_dir()).unwrap_or_else(home);
    iced::application(
        move || {
            let (list_view, sort, asc) = load_view();
            let mut f = Files {
                mode: Mode::load(),
                tabs: vec![Tab::new(start.clone())],
                active: 0,
                find: String::new(),
                list_view,
                sort,
                asc,
                win_w: 1280.0,
                win_h: 800.0,
                viewport: (0., 0.),
                focused: true,
                edit: Mode_::Browse,
                note: String::new(),
                clip: None,
                menu: None,
                drag: None,
                thumbs: HashMap::new(),
                requested: HashSet::new(),
                queue: VecDeque::new(),
                inflight: 0,
                dims: None,
                places: vec![],
                devices: vec![],
            };
            f.refresh_places();
            let t = f.after_load();
            let size = iced::window::latest().and_then(iced::window::size).map(Msg::Resized);
            (f, Task::batch([t, size, crate::shot::take(Msg::Shot)]))
        },
        update,
        view,
    )
    .title("Files")
    .theme(|s: &Files| theme::iced_theme(s.mode))
    .font(theme::INTER_REGULAR)
    .font(theme::INTER_MEDIUM)
    .font(theme::INTER_SEMIBOLD)
    .font(theme::INTER_BOLD)
    .font(theme::MONO_REGULAR)
    .font(theme::MONO_MEDIUM)
    .font(theme::MONO_BOLD)
    .font(theme::MONO_EXTRABOLD)
    .default_font(theme::ui())
    .subscription(|_| {
        Subscription::batch([
            iced::event::listen_with(events),
            iced::window::resize_events().map(|(_, size)| Msg::Resized(size)),
            kit::win_events().map(Msg::Ev),
            theme::watch().map(Msg::Look),
        ])
    })
    .window_size(crate::shot::size((1280.0, 800.0)))
    .run()?;
    Ok(())
}

/// Keys go to the app with whether a text field already used them; the pointer and the
/// modifiers are only remembered (no redraw per mouse move).
fn events(e: iced::Event, status: iced::event::Status, _: iced::window::Id) -> Option<Msg> {
    let remember = |m: keyboard::Modifiers| {
        MODS.store(u8::from(m.shift()) | (u8::from(m.control()) << 1), Ordering::Relaxed);
    };
    match e {
        iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
            CURSOR.0.store(position.x.to_bits(), Ordering::Relaxed);
            CURSOR.1.store(position.y.to_bits(), Ordering::Relaxed);
            None
        }
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => Some(Msg::DragEnd),
        iced::Event::Keyboard(k) => {
            match &k {
                keyboard::Event::ModifiersChanged(m) => remember(*m),
                keyboard::Event::KeyPressed { modifiers, .. } | keyboard::Event::KeyReleased { modifiers, .. } => {
                    remember(*modifiers)
                }
            }
            matches!(k, keyboard::Event::KeyPressed { .. })
                .then(|| Msg::Key(k, status == iced::event::Status::Captured))
        }
        _ => None,
    }
}

impl Files {
    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn refresh_places(&mut self) {
        let h = home();
        let v = [
            ("Home", h.clone()),
            ("Desktop", user_dir("XDG_DESKTOP_DIR", "Desktop")),
            ("Documents", user_dir("XDG_DOCUMENTS_DIR", "Documents")),
            ("Downloads", user_dir("XDG_DOWNLOAD_DIR", "Downloads")),
            ("Photos", user_dir("XDG_PICTURES_DIR", "Pictures")),
            ("Music", user_dir("XDG_MUSIC_DIR", "Music")),
            ("Trash", trash_dir().join("files")),
        ];
        self.places = v
            .into_iter()
            .map(|(name, path)| {
                let exists = path.is_dir();
                Place { name, count: if name == "Home" || !exists { 0 } else { count(&path) }, exists, path }
            })
            .collect();
        self.devices = devices();
    }

    /// The entries the current tab shows, after the search and the sort.
    fn visible(&self) -> Vec<&Entry> {
        let mut v: Vec<&Entry> = self
            .tab()
            .entries
            .iter()
            .filter(|e| self.find.trim().is_empty() || matches(&e.name, e.kind, &self.find))
            .collect();
        sort_entries(&mut v, self.sort, self.asc);
        v
    }

    fn cols(&self) -> usize {
        if self.list_view {
            return 1;
        }
        let (side, det) = panes(self.win_w);
        let w = self.win_w - side - det - 60.0;
        (((w + GAP) / (150.0 + GAP)) as usize).max(1)
    }

    fn tile_width(&self) -> f32 {
        let (side, det) = visible_panes(self);
        let w = self.win_w - side - det - 60.;
        let cols = self.cols() as f32;
        ((w - GAP * (cols - 1.)) / cols).floor().max(80.) - 4.
    }

    fn pitches(&self) -> (f32, f32) {
        if self.list_view { (32., LIST_ROW + 1.) } else { (0., GRID_ART + 4. + 6. + 16. + 4. + GAP) }
    }

    fn in_trash(&self) -> bool {
        self.tab().path == trash_dir().join("files")
    }

    /// Queues thumbnails for the images in view and starts loading.
    fn after_load(&mut self) -> Task<Msg> {
        let imgs: Vec<PathBuf> = self
            .tab()
            .entries
            .iter()
            .filter(|e| e.kind == Kind::Image && e.size < 64_000_000 && ext_of(&e.name) != "svg")
            .map(|e| e.path.clone())
            .filter(|p| !self.thumbs.contains_key(p) && !self.requested.contains(p))
            .collect();
        for p in imgs {
            self.requested.insert(p.clone());
            self.queue.push_back(p);
        }
        self.pump()
    }

    fn pump(&mut self) -> Task<Msg> {
        let mut tasks = vec![];
        while self.inflight < THUMBS_AT_ONCE
            && let Some(p) = self.queue.pop_front()
        {
            self.inflight += 1;
            tasks.push(Task::perform(load_thumb(p.clone()), move |h| Msg::Thumb(p.clone(), h)));
        }
        Task::batch(tasks)
    }

    fn go(&mut self, to: PathBuf, record: bool) -> Task<Msg> {
        if !to.is_dir() {
            self.note = "THAT FOLDER ISN'T THERE".into();
            return Task::none();
        }
        let t = &mut self.tabs[self.active];
        if record && t.path != to {
            let cur = t.path.clone();
            t.hist.visit(&cur);
        }
        t.entries = list_dir(&to);
        t.path = to;
        t.sel = None;
        t.picked.clear();
        self.edit = Mode_::Browse;
        self.note.clear();
        self.find.clear();
        self.after_load()
    }

    fn reload(&mut self) -> Task<Msg> {
        let t = &mut self.tabs[self.active];
        t.entries = list_dir(&t.path);
        t.picked.retain(|p| p.exists());
        if let Some(s) = &t.sel
            && !s.exists()
        {
            t.sel = t.picked.last().cloned();
        }
        self.refresh_places();
        self.after_load()
    }

    /// Selects just `p`.
    fn select(&mut self, p: PathBuf) {
        self.dims = None;
        if kind_of(&p.to_string_lossy(), false) == Kind::Image
            && let Ok(d) = image::image_dimensions(&p)
        {
            self.dims = Some((p.clone(), d));
        }
        let t = &mut self.tabs[self.active];
        t.picked = vec![p.clone()];
        t.sel = Some(p);
    }

    /// A click on `p`: Ctrl toggles it, Shift extends from the last one, else just it.
    fn click(&mut self, p: PathBuf) {
        let m = mods();
        if m.control() {
            let t = &mut self.tabs[self.active];
            if let Some(i) = t.picked.iter().position(|x| *x == p) {
                t.picked.remove(i);
                t.sel = t.picked.last().cloned();
            } else {
                t.picked.push(p.clone());
                t.sel = Some(p);
            }
        } else if m.shift()
            && let Some(anchor) = self.tab().sel.clone()
        {
            let vis: Vec<PathBuf> = self.visible().iter().map(|e| e.path.clone()).collect();
            if let (Some(a), Some(b)) = (vis.iter().position(|x| *x == anchor), vis.iter().position(|x| *x == p)) {
                let (lo, hi) = (a.min(b), a.max(b));
                let t = &mut self.tabs[self.active];
                t.picked = vis[lo..=hi].to_vec();
                t.sel = Some(p);
            }
        } else {
            self.select(p);
        }
    }

    fn open(&mut self, p: PathBuf) -> Task<Msg> {
        self.drag = None;
        if p.is_dir() {
            return self.go(p, true);
        }
        let name = p.file_name().map(|n| n.to_string_lossy().caps()).unwrap_or_default();
        match std::process::Command::new("xdg-open")
            .arg(&p)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => self.note = format!("OPENING {}", ellipsize(&name, 30)),
            Err(_) => self.note = "NO APP TO OPEN THAT WITH".into(),
        }
        Task::none()
    }

    /// What the details pane and the keys act on: the selection, else the folder.
    fn target(&self) -> PathBuf {
        self.tab().sel.clone().unwrap_or_else(|| self.tab().path.clone())
    }

    fn picked(&self) -> Vec<PathBuf> {
        self.tab().picked.clone()
    }

    fn clear_selection(&mut self) {
        let t = &mut self.tabs[self.active];
        t.sel = None;
        t.picked.clear();
    }

    fn step(&mut self, delta: isize) {
        let vis: Vec<PathBuf> = self.visible().iter().map(|e| e.path.clone()).collect();
        if vis.is_empty() {
            return;
        }
        let cur = self.tab().sel.as_ref().and_then(|s| vis.iter().position(|p| p == s));
        let next = match cur {
            None => 0,
            Some(i) => (i as isize + delta).clamp(0, vis.len() as isize - 1) as usize,
        };
        self.select(vis[next].clone());
    }

    fn trash(&mut self) {
        let items = self.picked();
        if items.is_empty() {
            self.note = "SELECT SOMETHING FIRST".into();
            return;
        }
        if self.in_trash() {
            self.note = "ALREADY IN THE TRASH".into();
            return;
        }
        let mut err = None;
        for p in &items {
            if let Err(e) = move_to_trash(p) {
                err = Some(e);
                break;
            }
        }
        self.note = match err {
            None => "MOVED TO TRASH".into(),
            Some(e) => format!("COULDN'T TRASH: {}", e.caps()),
        };
        self.clear_selection();
    }

    fn restore(&mut self) {
        let items = self.picked();
        if items.is_empty() {
            self.note = "SELECT SOMETHING TO RESTORE".into();
            return;
        }
        let mut n = 0;
        let mut err = None;
        for p in &items {
            match restore_one(p) {
                Ok(()) => n += 1,
                Err(e) => err = Some(e),
            }
        }
        self.note = match err {
            None => format!("RESTORED {n}"),
            Some(e) => format!("COULDN'T RESTORE: {}", e.caps()),
        };
        self.clear_selection();
    }

    fn copy_cut(&mut self, cut: bool) -> Task<Msg> {
        let items = self.picked();
        if items.is_empty() {
            self.note = "SELECT SOMETHING FIRST".into();
            return Task::none();
        }
        self.note = if cut { "CUT, PASTE TO MOVE" } else { "COPIED" }.into();
        let first = items[0].to_string_lossy().to_string();
        self.clip = Some((items, cut));
        iced::clipboard::write(first)
    }

    fn paste(&mut self) {
        let Some((srcs, cut)) = self.clip.clone() else {
            self.note = "NOTHING TO PASTE".into();
            return;
        };
        if self.in_trash() {
            self.note = "CAN'T PASTE INTO THE TRASH".into();
            return;
        }
        let dir = self.tab().path.clone();
        let mut done = 0;
        for src in &srcs {
            let r = if cut { move_into(src, &dir) } else { copy_into(src, &dir) };
            match r {
                Ok(()) => done += 1,
                Err(e) => {
                    self.note = format!("COULDN'T PASTE: {}", e.caps());
                    return;
                }
            }
        }
        if cut {
            self.clip = None;
        }
        self.note = format!("PASTED {done}");
    }

    fn properties(&mut self) {
        let p = self.target();
        let mut v = vec![("PATH".to_string(), p.display().to_string())];
        if let Ok(m) = std::fs::metadata(&p) {
            v.push(("SIZE".into(), if m.is_dir() { format!("{} ITEMS", count(&p)) } else { human(m.len()) }));
            if let Some(t) = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()) {
                v.push(("MODIFIED".into(), date(t.as_secs())));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                v.push(("MODE".into(), format!("{:o}", m.permissions().mode() & 0o7777)));
            }
            v.push(("KIND".into(), kind_of(&p.to_string_lossy(), m.is_dir()).name().into()));
        }
        self.edit = Mode_::Props(v);
    }

    /// Opens the path bar on the current folder.
    fn path_edit(&mut self) -> Task<Msg> {
        let mut text = self.tab().path.display().to_string();
        if !text.ends_with('/') {
            text.push('/');
        }
        let comps = complete(&text, &home());
        self.edit = Mode_::Path { text, comps, hi: None, err: false };
        Task::batch([
            iced::widget::operation::focus(iced::widget::Id::new("files-path")),
            iced::widget::operation::select_all(iced::widget::Id::new("files-path")),
        ])
    }

    fn path_input(&mut self, t: String) {
        let comps = complete(&t, &home());
        self.edit = Mode_::Path { text: t, comps, hi: None, err: false };
    }

    /// Tab: finish what is certain, the start every completion shares.
    fn path_tab(&mut self) -> Task<Msg> {
        let Mode_::Path { text, comps, hi, .. } = &self.edit else { return Task::none() };
        let pick = hi.and_then(|i| comps.get(i)).cloned();
        let next = match (pick, comps.len()) {
            (Some(p), _) => format!("{}/", p.display()),
            (None, 1) => format!("{}/", comps[0].display()),
            (None, 0) => text.clone(),
            (None, _) => {
                let c = common_prefix(comps);
                if c.len() > expand_tilde(text, &home()).to_string_lossy().len() { c } else { text.clone() }
            }
        };
        self.path_input(next);
        iced::widget::operation::move_cursor_to_end(iced::widget::Id::new("files-path"))
    }

    fn path_move(&mut self, d: isize) {
        if let Mode_::Path { comps, hi, .. } = &mut self.edit
            && !comps.is_empty()
        {
            let n = comps.len() as isize;
            *hi = Some(match *hi {
                None if d > 0 => 0,
                None => (n - 1) as usize,
                Some(i) => (i as isize + d).rem_euclid(n) as usize,
            });
        }
    }

    fn path_submit(&mut self) -> Task<Msg> {
        let Mode_::Path { text, comps, hi, .. } = &self.edit else { return Task::none() };
        let target = match hi.and_then(|i| comps.get(i)) {
            Some(p) => p.clone(),
            None => expand_tilde(text.trim(), &home()),
        };
        if target.is_dir() {
            return self.go(target, true);
        }
        if target.is_file()
            && let Some(parent) = target.parent().map(Path::to_path_buf)
        {
            let t = self.go(parent, true);
            self.select(target);
            return t;
        }
        if let Mode_::Path { err, .. } = &mut self.edit {
            *err = true;
        }
        Task::none()
    }

    fn terminal_here(&mut self) {
        let dir =
            if self.tab().sel.as_ref().is_some_and(|p| p.is_dir()) { self.target() } else { self.tab().path.clone() };
        self.note = match std::process::Command::new("kitty")
            .arg("--directory")
            .arg(&dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => "TERMINAL OPENED".into(),
            Err(_) => "NO TERMINAL INSTALLED".into(),
        };
    }

    /// Drops the dragged items onto folder `dir`.
    fn drop_on(&mut self, dir: PathBuf) {
        let Some((items, start)) = self.drag.take() else { return };
        let (x, y) = cursor();
        if (x - start.0).hypot(y - start.1) < 8.0 || self.in_trash() || !dir.is_dir() {
            return;
        }
        let items: Vec<PathBuf> = items
            .into_iter()
            .filter(|i| *i != dir && i.parent() != Some(dir.as_path()) && !dir.starts_with(i))
            .collect();
        if items.is_empty() {
            return;
        }
        let mut done = 0;
        for i in &items {
            match move_into(i, &dir) {
                Ok(()) => done += 1,
                Err(e) => {
                    self.note = format!("COULDN'T MOVE: {}", e.caps());
                    return;
                }
            }
        }
        let to = dir.file_name().map(|n| n.to_string_lossy().caps()).unwrap_or_default();
        self.note = format!("MOVED {done} TO {to}");
        self.clear_selection();
    }
}

/// Puts a trashed item back where its `.trashinfo` says it came from.
fn restore_one(p: &Path) -> Result<(), String> {
    let name = p.file_name().ok_or("no name")?.to_string_lossy().to_string();
    let info = trash_dir().join("info").join(format!("{name}.trashinfo"));
    let text = std::fs::read_to_string(&info).map_err(|_| "no record of where it came from".to_string())?;
    let orig = text
        .lines()
        .find_map(|l| l.strip_prefix("Path="))
        .map(|v| PathBuf::from(decode_trash_path(v.trim())))
        .ok_or("no record of where it came from")?;
    let dir = orig.parent().ok_or("no folder")?.to_path_buf();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let leaf = orig.file_name().ok_or("no name")?.to_string_lossy().to_string();
    let leaf = unique_name(&leaf, &|n| dir.join(n).exists());
    move_path(p, &dir.join(leaf))?;
    let _ = std::fs::remove_file(info);
    Ok(())
}

/// Renames `from` to `to`, copying and removing when they are on different drives.
fn move_path(from: &Path, to: &Path) -> Result<(), String> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            copy_all(from, to).map_err(|e| e.to_string())?;
            if from.is_dir() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) }
                .map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Moves `src` into folder `dir` under a name that is free there.
fn move_into(src: &Path, dir: &Path) -> Result<(), String> {
    if dir.starts_with(src) {
        return Err("can't move a folder into itself".into());
    }
    if src.parent() == Some(dir) {
        return Ok(());
    }
    let name = src.file_name().ok_or("no name")?.to_string_lossy().to_string();
    let name = unique_name(&name, &|n| dir.join(n).exists());
    move_path(src, &dir.join(name))
}

fn copy_into(src: &Path, dir: &Path) -> Result<(), String> {
    if dir.starts_with(src) {
        return Err("can't copy a folder into itself".into());
    }
    let name = src.file_name().ok_or("no name")?.to_string_lossy().to_string();
    let name = unique_name(&name, &|n| dir.join(n).exists());
    copy_all(src, &dir.join(name)).map_err(|e| e.to_string())
}

/// Moves `p` into the freedesktop trash with its `.trashinfo`. Never deletes.
fn move_to_trash(p: &Path) -> Result<(), String> {
    let t = trash_dir();
    let (files, info) = (t.join("files"), t.join("info"));
    std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
    let name = p.file_name().ok_or("no name")?.to_string_lossy().to_string();
    let abs = std::fs::canonicalize(p).map_err(|e| e.to_string())?;
    let name = unique_name(&name, &|n| files.join(n).exists() || info.join(format!("{n}.trashinfo")).exists());
    let record =
        format!("[Trash Info]\nPath={}\nDeletionDate={}\n", encode_trash_path(&abs.to_string_lossy()), iso_now());
    std::fs::write(info.join(format!("{name}.trashinfo")), record).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(&abs, files.join(&name)) {
        let _ = std::fs::remove_file(info.join(format!("{name}.trashinfo")));
        return Err(if e.raw_os_error() == Some(18) { "it's on another drive".into() } else { e.to_string() });
    }
    Ok(())
}

fn iso_now() -> String {
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let d = date(secs); // DD.MM.YYYY
    let (dd, mm, yy) = (&d[0..2], &d[3..5], &d[6..]);
    let s = secs % 86_400;
    format!("{yy}-{mm}-{dd}T{:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(from)?.flatten() {
            copy_all(&e.path(), &to.join(e.file_name()))?;
        }
    } else {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

async fn load_thumb(p: PathBuf) -> Option<Handle> {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let h = image::open(&p).ok().map(|img| {
            let t = img.thumbnail(THUMB, THUMB).to_rgba8();
            Handle::from_rgba(t.width(), t.height(), t.into_raw())
        });
        let _ = tx.send(h);
    });
    rx.await.ok().flatten()
}

fn update(s: &mut Files, m: Msg) -> Task<Msg> {
    // Anything but background work closes the context menu.
    if !matches!(
        m,
        Msg::Thumb(..)
            | Msg::Resized(_)
            | Msg::Look(_)
            | Msg::Shot(_)
            | Msg::Ev(_)
            | Msg::Context(_)
            | Msg::DragEnd
            | Msg::DragClear
            | Msg::Key(..)
    ) {
        s.menu = None;
    }
    match m {
        Msg::Look(m) => s.mode = m,
        Msg::Go(p) => return s.go(p, true),
        Msg::Place(p) => {
            if !p.is_dir()
                && let Err(e) = std::fs::create_dir_all(&p)
            {
                s.note = format!("COULDN'T MAKE IT: {}", e.to_string().caps());
                return Task::none();
            }
            let t = s.go(p, true);
            s.refresh_places();
            return t;
        }
        Msg::Back => {
            let t = &mut s.tabs[s.active];
            let cur = t.path.clone();
            if let Some(p) = t.hist.back(&cur) {
                return s.go(p, false);
            }
        }
        Msg::Forward => {
            let t = &mut s.tabs[s.active];
            let cur = t.path.clone();
            if let Some(p) = t.hist.forward(&cur) {
                return s.go(p, false);
            }
        }
        Msg::Up => {
            if let Some(p) = s.tab().path.parent().map(Path::to_path_buf) {
                return s.go(p, true);
            }
        }
        Msg::NewTab => {
            let here = s.tab().path.clone();
            s.tabs.push(Tab::new(here));
            s.active = s.tabs.len() - 1;
            s.edit = Mode_::Browse;
            return s.after_load();
        }
        Msg::CloseTab(i) => {
            if s.tabs.len() == 1 {
                return iced::exit();
            }
            s.tabs.remove(i);
            if i < s.active {
                s.active -= 1;
            }
            s.active = s.active.min(s.tabs.len() - 1);
            s.edit = Mode_::Browse;
            return s.after_load();
        }
        Msg::Tab(i) => {
            s.active = i.min(s.tabs.len() - 1);
            s.edit = Mode_::Browse;
            return s.after_load();
        }
        Msg::Find(t) => s.find = t,
        Msg::Scrolled(y, height) => s.viewport = (y, height),
        Msg::View(i) => {
            if s.list_view == (i == 1) {
                return Task::none();
            }
            let (top, height) = s.viewport;
            let (head, pitch) = s.pitches();
            let cols = s.cols();
            let selected = s.tab().sel.as_ref().and_then(|path| s.visible().iter().position(|e| e.path == *path));
            let (index, fraction) = view_anchor(top, height, head, pitch, cols, selected);
            s.list_view = i == 1;
            save_view(s.list_view, s.sort, s.asc);
            let (head, pitch) = s.pitches();
            let y = if index == 0 {
                0.
            } else {
                (head + (index / s.cols()) as f32 * pitch - fraction * (height - pitch).max(0.)).max(0.)
            };
            s.viewport.0 = y;
            return iced::widget::operation::scroll_to(
                "folder-items",
                scrollable::AbsoluteOffset { x: None, y: Some(y) },
            );
        }
        Msg::Sort(k) => {
            if s.sort == k {
                s.asc = !s.asc;
            } else {
                s.sort = k;
                s.asc = true;
            }
            save_view(s.list_view, s.sort, s.asc);
        }
        Msg::Select(p) => {
            let m = mods();
            if !(s.tab().picked.contains(&p) && !m.control() && !m.shift()) {
                s.click(p.clone());
            }
            let items = if s.tab().picked.contains(&p) { s.picked() } else { vec![p] };
            s.drag = Some((items, cursor()));
        }
        Msg::Context(p) => {
            if !s.tab().picked.contains(&p) {
                s.select(p);
            }
            s.drag = None;
            let (x, y) = cursor();
            s.menu = Some((x.min(s.win_w - 230.0).max(0.0), y.min(s.win_h - 330.0).max(0.0)));
        }
        Msg::Open(p) => return s.open(p),
        Msg::OpenSelected => match s.tab().sel.clone() {
            Some(p) => return s.open(p),
            None => s.note = "SELECT SOMETHING FIRST".into(),
        },
        Msg::Share => {
            let p = s.target();
            s.note = "PATH COPIED".into();
            return iced::clipboard::write(p.to_string_lossy().to_string());
        }
        Msg::Ask => {
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("tripppin-desktop"));
            let _ = std::process::Command::new(exe)
                .args(["ask", "--prompt", &format!("About {}: ", s.target().display())])
                .spawn();
        }
        Msg::Thumb(p, h) => {
            s.inflight = s.inflight.saturating_sub(1);
            if let Some(h) = h {
                s.thumbs.insert(p, h);
            }
            return s.pump();
        }
        Msg::Resized(sz) => {
            s.win_w = sz.width;
            s.win_h = sz.height;
        }
        Msg::Key(e, captured) => return on_key(s, e, captured),
        Msg::Input(t) => {
            if let Mode_::Rename(_, v) | Mode_::NewFolder(v) = &mut s.edit {
                *v = t;
            }
        }
        Msg::Submit => return submit(s),
        Msg::Cancel => s.edit = Mode_::Browse,
        Msg::CloseMenu => {}
        Msg::NewFolder => {
            if s.in_trash() {
                s.note = "CAN'T MAKE A FOLDER IN THE TRASH".into();
                return Task::none();
            }
            s.edit = Mode_::NewFolder("untitled folder".into());
            return focus_edit();
        }
        Msg::Rename => match s.tab().sel.clone() {
            Some(p) => {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                s.edit = Mode_::Rename(p, name);
                return focus_edit();
            }
            None => s.note = "SELECT SOMETHING TO RENAME".into(),
        },
        Msg::Trash => {
            s.trash();
            return s.reload();
        }
        Msg::Restore => {
            s.restore();
            return s.reload();
        }
        Msg::Copy => return s.copy_cut(false),
        Msg::Cut => return s.copy_cut(true),
        Msg::Paste => {
            s.paste();
            return s.reload();
        }
        Msg::SelectAll => {
            let all: Vec<PathBuf> = s.visible().iter().map(|e| e.path.clone()).collect();
            let t = &mut s.tabs[s.active];
            t.sel = all.last().cloned();
            t.picked = all;
        }
        Msg::Terminal => s.terminal_here(),
        Msg::Props => s.properties(),
        Msg::PathEdit => return s.path_edit(),
        Msg::PathInput(t) => s.path_input(t),
        Msg::PathPick(p) => return s.go(p, true),
        Msg::PathSubmit => return s.path_submit(),
        Msg::Reload => return s.reload(),
        Msg::AskEmpty => s.edit = Mode_::ConfirmEmpty,
        Msg::EmptyTrash => {
            let t = trash_dir();
            for sub in ["files", "info"] {
                for e in std::fs::read_dir(t.join(sub)).into_iter().flatten().flatten() {
                    let p = e.path();
                    let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                }
            }
            s.edit = Mode_::Browse;
            s.note = "TRASH EMPTIED".into();
            s.clear_selection();
            return s.reload();
        }
        Msg::DropOn(dir) => {
            s.drop_on(dir);
            return s.reload();
        }
        // The release reaches the app both from the item under the pointer (a drop) and from
        // the window; let the drop go first, then forget the drag.
        Msg::DragEnd => {
            return Task::perform(
                async {
                    let (tx, rx) = iced::futures::channel::oneshot::channel();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(80));
                        let _ = tx.send(());
                    });
                    let _ = rx.await;
                },
                |_| Msg::DragClear,
            );
        }
        Msg::DragClear => s.drag = None,
        Msg::Win(w) => return kit::win_task(w),
        Msg::Ev(kit::WinEvent::Focus(f)) => s.focused = f,
        Msg::Ev(kit::WinEvent::Escape) => return kit::win_task(kit::Win::Escape),
        Msg::Shot(sh) => return crate::shot::save(sh),
    }
    Task::none()
}

fn focus_edit() -> Task<Msg> {
    Task::batch([
        iced::widget::operation::focus(iced::widget::Id::new("files-edit")),
        iced::widget::operation::select_all(iced::widget::Id::new("files-edit")),
    ])
}

fn submit(s: &mut Files) -> Task<Msg> {
    let dir = s.tab().path.clone();
    let edit = std::mem::replace(&mut s.edit, Mode_::Browse);
    let bad = |n: &str| n.is_empty() || n.contains('/') || n == "." || n == "..";
    match edit {
        Mode_::NewFolder(name) => {
            let name = name.trim().to_string();
            if bad(&name) {
                s.note = "THAT NAME WON'T WORK".into();
            } else {
                let name = unique_name(&name, &|n| dir.join(n).exists());
                match std::fs::create_dir(dir.join(&name)) {
                    Ok(()) => {
                        s.note = "FOLDER MADE".into();
                        s.select(dir.join(name));
                    }
                    Err(e) => s.note = format!("COULDN'T MAKE IT: {}", e.to_string().caps()),
                }
            }
        }
        Mode_::Rename(from, name) => {
            let name = name.trim().to_string();
            let to = from.with_file_name(&name);
            if bad(&name) || (to != from && to.exists()) {
                s.note = "THAT NAME WON'T WORK".into();
            } else if to != from {
                match std::fs::rename(&from, &to) {
                    Ok(()) => {
                        s.note = "RENAMED".into();
                        s.select(to);
                    }
                    Err(e) => s.note = format!("COULDN'T RENAME: {}", e.to_string().caps()),
                }
            }
        }
        _ => {}
    }
    s.reload()
}

fn on_key(s: &mut Files, e: keyboard::Event, captured: bool) -> Task<Msg> {
    let keyboard::Event::KeyPressed { key, modifiers, .. } = e else { return Task::none() };
    // The path bar owns these keys while it is open, whether or not the text field took them.
    if matches!(s.edit, Mode_::Path { .. }) {
        match &key {
            K::Named(Named::Escape) => {
                s.edit = Mode_::Browse;
                return Task::none();
            }
            K::Named(Named::ArrowDown) => {
                s.path_move(1);
                return Task::none();
            }
            K::Named(Named::ArrowUp) => {
                s.path_move(-1);
                return Task::none();
            }
            K::Named(Named::Tab) => return s.path_tab(),
            _ => {}
        }
    }
    if matches!(key, K::Named(Named::Escape)) {
        s.menu = None;
        s.edit = Mode_::Browse;
        s.find.clear();
        return Task::none();
    }
    let cols = s.cols() as isize;
    if modifiers.command() {
        if let K::Character(c) = &key {
            // Ctrl+C and friends belong to a focused text field.
            if captured && matches!(c.as_str(), "c" | "v" | "x" | "a") {
                return Task::none();
            }
            return match (c.as_str(), modifiers.shift()) {
                ("t", _) => update(s, Msg::NewTab),
                ("w", _) => update(s, Msg::CloseTab(s.active)),
                ("c", _) => update(s, Msg::Copy),
                ("x", _) => update(s, Msg::Cut),
                ("v", _) => update(s, Msg::Paste),
                ("a", _) => update(s, Msg::SelectAll),
                ("l", _) => update(s, Msg::PathEdit),
                ("n", true) => update(s, Msg::NewFolder),
                ("f", _) => iced::widget::operation::focus(iced::widget::Id::new("files-find")),
                _ => Task::none(),
            };
        }
        return Task::none();
    }
    if modifiers.alt() {
        return match key {
            K::Named(Named::ArrowLeft) => update(s, Msg::Back),
            K::Named(Named::ArrowRight) => update(s, Msg::Forward),
            K::Named(Named::ArrowUp) => update(s, Msg::Up),
            K::Named(Named::Home) => update(s, Msg::Go(home())),
            _ => Task::none(),
        };
    }
    if captured {
        return Task::none();
    }
    match key {
        K::Named(Named::ArrowLeft) => s.step(-1),
        K::Named(Named::ArrowRight) => s.step(1),
        K::Named(Named::ArrowUp) => s.step(-cols),
        K::Named(Named::ArrowDown) => s.step(cols),
        K::Named(Named::Enter) => return update(s, Msg::OpenSelected),
        K::Named(Named::F2) => return update(s, Msg::Rename),
        K::Named(Named::F5) => return update(s, Msg::Reload),
        K::Named(Named::Delete) => return update(s, Msg::Trash),
        K::Named(Named::Backspace) => return update(s, Msg::Up),
        _ => {}
    }
    Task::none()
}

// ----------------------------------------------------------------------- view

fn flat(
    content: impl Into<El<'static, Msg>>,
    bg: Option<Color>,
    hover: Color,
    msg: Option<Msg>,
) -> iced::widget::Button<'static, Msg> {
    let live = msg.is_some();
    button(content)
        .padding(0)
        .style(move |_, st| button::Style {
            background: if matches!(st, button::Status::Hovered | button::Status::Pressed) && live {
                Some(Background::Color(bg.unwrap_or(hover)))
            } else {
                bg.map(Background::Color)
            },
            border: iced::border::rounded(theme::CONTROL_RADIUS),
            ..Default::default()
        })
        .on_press_maybe(msg)
}

fn view(s: &Files) -> El<'_, Msg> {
    let p = s.mode.palette();
    kit::frame("Files", kit::Icon::Folder, app_content(s), Msg::Win, p)
}

fn app_content(s: &Files) -> El<'_, Msg> {
    let p = s.mode.palette();
    let base: El<'_, Msg> = iced::widget::responsive(move |size| {
        if kit::is_tiny(size) { kit::tiny(kit::Icon::Folder, "Files", Msg::Win, p) } else { full_view(s) }
    })
    .into();
    match s.menu {
        Some((x, y)) => iced::widget::stack![
            base,
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Msg::CloseMenu)
                .on_right_press(Msg::CloseMenu),
            container(context_menu(s, p)).padding(Padding { top: y, left: x, right: 0.0, bottom: 0.0 })
        ]
        .into(),
        None => base,
    }
}

fn context_menu(s: &Files, p: &'static Palette) -> El<'static, Msg> {
    let in_trash = s.in_trash();
    let item = |label: &'static str, m: Msg| {
        flat(
            container(
                text(crate::theme::shown(label)).font(theme::label_font()).size(crate::theme::T_LABEL).color(p.text),
            )
            .padding(Padding::from([9, 16]))
            .width(Length::Fill),
            None,
            Color { a: 0.05, ..p.text },
            Some(m),
        )
        .width(Length::Fill)
    };
    let mut c = column![item("OPEN", Msg::OpenSelected)];
    if in_trash {
        c = c.push(item("RESTORE", Msg::Restore));
    } else {
        c = c
            .push(item("OPEN WITH TERMINAL HERE", Msg::Terminal))
            .push(kit::rule(p.line))
            .push(item("RENAME", Msg::Rename))
            .push(item("COPY", Msg::Copy))
            .push(item("CUT", Msg::Cut))
            .push(item("PASTE", Msg::Paste))
            .push(kit::rule(p.line))
            .push(item("MOVE TO TRASH", Msg::Trash));
    }
    c = c.push(kit::rule(p.line)).push(item("COPY PATH", Msg::Share)).push(item("PROPERTIES", Msg::Props));
    kit::floating(c, p).width(260).into()
}

// Keep the grid stable under the pointer when an item is selected.
fn visible_panes(s: &Files) -> (f32, f32) {
    let (side, detail) = panes(s.win_w);
    (side, if s.list_view && s.tab().sel.is_none() { 0. } else { detail })
}

fn full_view(s: &Files) -> El<'_, Msg> {
    let p = s.mode.palette();
    let (_, det) = visible_panes(s);
    let narrow = s.win_w < 760.0;
    kit::set_layout(s.win_w < 900.0, narrow);
    let mut body = row![sidebar(s, p), kit::vrule(p.line), content(s, p)];
    if det > 0.0 {
        body = body.push(kit::vrule(p.line)).push(details(s, p));
    }
    container(column![tabs(s, p), toolbar(s, p), kit::rule(p.line), body.height(Length::Fill)])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.panel)), ..Default::default() })
        .into()
}

fn tabs<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let mut r = row![];
    for (i, t) in s.tabs.iter().enumerate() {
        let on = i == s.active;
        let label = row![
            kit::icon(kit::Icon::Folder, 16., if on { p.signal } else { p.muted }),
            text(crate::theme::shown(ellipsize(&t.name(), if s.win_w < 760.0 { 10 } else { 18 })))
                .font(theme::label_font())
                .size(crate::theme::T_LABEL)
                .color(if on { p.text } else { p.muted }),
        ]
        .spacing(8);
        let cell = row![
            flat(
                container(label).padding(Padding { top: 0.0, bottom: 0.0, left: 16.0, right: 8.0 }).center_y(38),
                None,
                Color { a: 0.05, ..p.text },
                Some(Msg::Tab(i))
            ),
            kit::tip(
                flat(
                    container(kit::icon(kit::Icon::Close, 11.0, p.muted)).center(32).height(38),
                    None,
                    Color { a: 0.05, ..p.text },
                    Some(Msg::CloseTab(i))
                ),
                "Close tab",
                p
            ),
        ];
        let cell = container(cell).style(move |_| container::Style {
            background: (on && s.tabs.len() > 1).then_some(Background::Color(p.selected())),
            border: iced::border::rounded(9),
            ..Default::default()
        });
        r = r.push(cell).push(Space::new().width(4));
    }
    let plus = flat(
        container(kit::icon(kit::Icon::Plus, 12.0, p.text)).center(40).height(38),
        None,
        Color { a: 0.05, ..p.text },
        Some(Msg::NewTab),
    );
    r = r.push(kit::tip(plus, "New tab", p));
    column![
        container(
            crate::kit::scroll(r.height(38))
                .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(3).scroller_width(3)))
                .width(Length::Fill)
        )
        .width(Length::Fill),
        kit::rule(p.line)
    ]
    .into()
}

/// Keep a visible selection near the same place, otherwise follow the first visible row.
fn view_anchor(top: f32, height: f32, head: f32, pitch: f32, cols: usize, selected: Option<usize>) -> (usize, f32) {
    if let Some(i) = selected {
        let y = head + (i / cols) as f32 * pitch - top;
        if y + pitch > 0. && (y < height || height == 0.) {
            return (i, if height > pitch { (y / (height - pitch)).clamp(0., 1.) } else { 0.5 });
        }
    }
    ((((top - head).max(0.) / pitch).floor() as usize) * cols, 0.)
}

/// The 40 px targets touch. The inset faces keep the switch clear of the tab bar.
fn view_switch(p: &'static Palette, list: bool) -> El<'static, Msg> {
    let choice = |i, glyph, name| {
        let active = list == (i == 1);
        let mark = kit::icon(glyph, 18., if active { p.selected_ink() } else { p.muted });
        let face = container(mark).center_x(36).center_y(30).style(move |_| container::Style {
            background: active.then_some(Background::Color(p.selected())),
            border: iced::border::rounded(8),
            ..Default::default()
        });
        let key = button(face)
            .padding([5, 2])
            .style(move |_, status| button::Style {
                background: (!active && matches!(status, button::Status::Hovered | button::Status::Pressed))
                    .then_some(Background::Color(p.raised)),
                border: iced::border::rounded(10),
                ..Default::default()
            })
            .on_press(Msg::View(i));
        kit::tip(key, name, p)
    };
    row![choice(0, kit::Icon::GridView, "Grid view"), choice(1, kit::Icon::ListView, "List view")]
        .align_y(Alignment::Center)
        .into()
}

fn toolbar<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let t = s.tab();
    let (side, detail) = visible_panes(s);
    let narrow = s.win_w - side - detail < 600.0;
    let stack_search = s.win_w - side - panes(s.win_w).1 < 760.0;
    let arrow = |i: kit::Icon, label: &'static str, on: bool, m: Msg| {
        kit::tip(
            flat(
                container(kit::icon(i, 15.0, if on { p.text } else { p.dim }))
                    .width(if narrow { 30 } else { 44 })
                    .center_y(44)
                    .align_x(Alignment::Center),
                None,
                Color { a: 0.05, ..p.text },
                on.then_some(m),
            ),
            label,
            p,
        )
    };
    let mut crumbs = breadcrumb(&t.path);
    let keep = if stack_search { 1 } else { 4 };
    if crumbs.len() > keep {
        crumbs.drain(..crumbs.len() - keep);
    }
    let mut path = row![].align_y(Alignment::Center);
    let n = crumbs.len();
    for (i, (name, to)) in crumbs.into_iter().enumerate() {
        let last = i + 1 == n;
        path = path.push(flat(
            container(
                text(crate::theme::shown(ellipsize(&name, 18))).font(theme::label_font()).size(14).color(if last {
                    p.text
                } else {
                    p.muted
                }),
            )
            .padding(Padding::from([0, 4]))
            .center_y(44),
            None,
            Color { a: 0.05, ..p.text },
            Some(Msg::Go(to)),
        ));
    }
    // The empty end of the bar opens the typed path.
    path = path.push(
        flat(
            container(
                text(crate::theme::shown(if stack_search { "" } else { "Type a path" }))
                    .font(theme::label_font())
                    .size(13)
                    .color(p.dim),
            )
            .padding(Padding::from([0, 12]))
            .width(Length::Fill)
            .center_y(44),
            None,
            Color { a: 0.05, ..p.text },
            Some(Msg::PathEdit),
        )
        .width(Length::Fill),
    );
    let path: El<'a, Msg> = if let Mode_::Path { text: typed, err, .. } = &s.edit {
        row![
            kit::label_c("Go to", if *err { p.spark } else { p.signal }),
            text_input("/home/you/Documents", typed)
                .id(iced::widget::Id::new("files-path"))
                .on_input(Msg::PathInput)
                .on_submit(Msg::PathSubmit)
                .font(theme::label_font())
                .size(14)
                .padding(Padding::from([8, 1]))
                .style(move |_, status| kit::field_style(p, status)),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    } else {
        path.into()
    };
    let find = row![
        kit::icon(kit::Icon::Search, 14.0, p.muted),
        text_input("Search files", &s.find)
            .id(iced::widget::Id::new("files-find"))
            .on_input(Msg::Find)
            .font(theme::label_font())
            .size(14)
            .padding(Padding::from([8, 1]))
            .style(move |_, status| kit::field_style(p, status)),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .padding(Padding::from([0, 14]));
    let mut top = row![
        arrow(kit::Icon::Back, "Back", t.hist.can_back(), Msg::Back),
        Space::new().width(4),
        arrow(kit::Icon::Forward, "Forward", t.hist.can_forward(), Msg::Forward),
        Space::new().width(4),
        arrow(kit::Icon::Up, "Up", t.path.parent().is_some(), Msg::Up),
        Space::new().width(4),
        container(path).padding(Padding::from([0, 8])).center_y(44).width(Length::Fill).clip(true),
    ];
    let mut below = None;
    if !stack_search {
        top = top.push(Space::new().width(4)).push(container(find).width(340).center_y(44));
    } else {
        below = Some(find);
    }
    let top = top
        .push(Space::new().width(if narrow { 4 } else { 14 }))
        .push(view_switch(p, s.list_view))
        .push(Space::new().width(if narrow { 6 } else { 16 }))
        .height(44)
        .align_y(Alignment::Center);
    match below {
        Some(find) => {
            column![top, kit::rule(p.line), container(find).height(36).width(Length::Fill).center_y(36)].into()
        }
        None => top.into(),
    }
}

fn sidebar<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    if visible_panes(s).0 == RAIL {
        return sidebar_rail(s, p);
    }
    let mut col = column![container(text("Places").font(theme::ui()).size(13).color(p.muted)).padding(Padding {
        top: 10.0,
        bottom: 8.0,
        left: 14.0,
        right: 14.0
    }),];
    for pl in &s.places {
        let (name, path, n) = (&pl.name, &pl.path, &pl.count);
        let on = s.tab().path == *path;
        let count = if *n > 0 || *name == "Trash" { n.to_string() } else { String::new() };
        let count = if *n >= 1000 { format!("{:.1}K", *n as f32 / 1000.0) } else { count };
        let count = if pl.exists { count } else { "Create".into() };
        let glyph = match *name {
            "Home" => kit::Icon::Home,
            "Desktop" => kit::Icon::Display,
            "Documents" => kit::Icon::File,
            "Downloads" => kit::Icon::Download,
            "Photos" => kit::Icon::Image,
            "Music" => kit::Icon::Music,
            _ => kit::Icon::Trash,
        };
        let item = row![
            kit::icon(glyph, 16.0, if on { p.signal } else { p.muted }),
            container(text(name.to_string()).font(theme::ui()).size(14).wrapping(text::Wrapping::None).color(if on {
                p.text
            } else if pl.exists {
                p.muted
            } else {
                p.dim
            }))
            .width(Length::Fill)
            .clip(true),
            text(crate::theme::shown(count))
                .font(theme::label_font())
                .size(crate::theme::T_LABEL)
                .wrapping(text::Wrapping::None)
                .color(p.dim),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let marker = container(Space::new().width(2).height(Length::Fill)).style(move |_| container::Style {
            background: on.then_some(Background::Color(p.signal)),
            ..Default::default()
        });
        col = col.push(column![
            row![
                marker,
                mouse_area(
                    flat(
                        container(item)
                            .padding(Padding { top: 9.0, bottom: 9.0, left: 12.0, right: 14.0 })
                            .width(Length::Fill),
                        on.then_some(p.selected()),
                        Color { a: 0.05, ..p.text },
                        Some(Msg::Place(path.clone()))
                    )
                    .width(Length::Fill)
                )
                .on_release(Msg::DropOn(path.clone()))
            ]
            .height(38),
        ]);
    }
    if !s.devices.is_empty() {
        col = col.push(container(text("Devices").font(theme::ui()).size(13).color(p.muted)).padding(Padding {
            top: 16.,
            bottom: 6.,
            left: 14.,
            right: 14.,
        }));
    }
    for (name, path) in &s.devices {
        let on = s.tab().path == *path;
        col = col.push(
            flat(
                container(
                    row![
                        kit::led(p.spark, 6.0),
                        text(ellipsize(&name.caps(), 20))
                            .font(theme::label_font())
                            .size(crate::theme::T_LABEL)
                            .color(if on { p.text } else { p.muted })
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([11, 16]))
                .width(Length::Fill),
                on.then_some(p.selected()),
                Color { a: 0.05, ..p.text },
                Some(Msg::Go(path.clone())),
            )
            .width(Length::Fill),
        );
    }
    container(crate::kit::scroll(col)).width(SIDEBAR).height(Length::Fill).into()
}

/// The places as a column of icons, each with a tooltip.
fn sidebar_rail<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let mut col = column![];
    for pl in &s.places {
        let (name, path) = (&pl.name, &pl.path);
        let on = s.tab().path == *path;
        let i = match *name {
            "Home" => kit::Icon::Home,
            "Desktop" => kit::Icon::Display,
            "Documents" => kit::Icon::File,
            "Downloads" => kit::Icon::Download,
            "Photos" => kit::Icon::Image,
            "Music" => kit::Icon::Music,
            _ => kit::Icon::Trash,
        };
        let b = flat(
            container(kit::icon(
                i,
                16.0,
                if on {
                    p.text
                } else if pl.exists {
                    p.muted
                } else {
                    p.dim
                },
            ))
            .center(Length::Fill),
            on.then_some(p.selected()),
            Color { a: 0.05, ..p.text },
            Some(Msg::Place(path.clone())),
        )
        .width(Length::Fill)
        .height(42);
        col = col.push(kit::tip(mouse_area(b).on_release(Msg::DropOn(path.clone())), *name, p));
    }
    for (name, path) in &s.devices {
        let b = flat(
            container(kit::icon(kit::Icon::Folder, 16.0, p.spark)).center(Length::Fill),
            None,
            Color { a: 0.05, ..p.text },
            Some(Msg::Go(path.clone())),
        )
        .width(Length::Fill)
        .height(42);
        col = col.push(kit::tip(b, name.clone(), p));
    }
    container(crate::kit::scroll(col)).width(RAIL).height(Length::Fill).into()
}

fn glyph_block(kind: Kind, ext: &str, size: f32, big: bool, p: &'static Palette) -> El<'static, Msg> {
    let g = kit::icon(kind.glyph(), if big { 44.0 } else { 34.0 }, if kind == Kind::Folder { p.spark } else { p.text });
    let mut c = column![g].align_x(Alignment::Center).spacing(6);
    if big && !ext.is_empty() {
        c = c.push(kit::mono(ext.caps(), 12., p.dim));
    }
    container(c).center(Length::Fill).width(size).height(if big { size * 0.75 } else { GRID_ART }).into()
}

fn thumb_or_glyph<'a>(s: &Files, e: &Entry, w: f32, h: f32, big: bool, p: &'static Palette) -> El<'a, Msg> {
    match s.thumbs.get(&e.path) {
        Some(handle) => {
            container(iced::widget::image(handle.clone()).content_fit(ContentFit::Cover).width(w).height(h))
                .width(w)
                .height(h)
                .clip(true)
                .into()
        }
        None => {
            let _ = h;
            let ext = if e.is_dir { String::new() } else { ext_of(&e.name) };
            glyph_block(e.kind, &ext, w, big, p)
        }
    }
}

fn content<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let vis = s.visible();
    let q = s.find.trim();
    let title = text(s.tab().name())
        .font(theme::ui_bold())
        .size(crate::theme::T_H1)
        .color(p.text)
        .wrapping(text::Wrapping::None);
    let mut words = column![container(title).width(Length::Fill).clip(true)].spacing(4);
    if !s.note.is_empty() {
        words = words.push(kit::mono(format!("· {}", s.note), crate::theme::T_LABEL, p.spark));
    }
    let mut actions = row![].align_y(Alignment::Center).spacing(4);
    let has_selection = !s.tab().picked.is_empty();
    let has_clipboard = s.clip.is_some();
    let small = |i: kit::Icon, label: &'static str, m: Msg| kit::icon_button(i, label, Some(m), p);
    if s.in_trash() {
        actions = actions
            .push(kit::ikey(kit::Icon::Update, "Restore", Key::Solid, has_selection.then_some(Msg::Restore), p))
            .push(kit::ikey(kit::Icon::Trash, "Empty trash", Key::Ghost, Some(Msg::AskEmpty), p));
    } else {
        if has_selection {
            actions = actions
                .push(small(kit::Icon::Edit, "Rename (F2)", Msg::Rename))
                .push(small(kit::Icon::Copy, "Copy (Ctrl+C)", Msg::Copy))
                .push(small(kit::Icon::Cut, "Cut (Ctrl+X)", Msg::Cut))
                .push(small(kit::Icon::Trash, "Move to trash (Del)", Msg::Trash));
        }
        if has_clipboard {
            actions = actions.push(small(kit::Icon::Paste, "Paste (Ctrl+V)", Msg::Paste));
        }
        actions = actions.push(kit::ikey(kit::Icon::Plus, "New folder", Key::Signal, Some(Msg::NewFolder), p));
    }

    let (side, detail) = visible_panes(s);
    let action_room = if has_selection || s.in_trash() { if kit::compact() { 430. } else { 550. } } else { 290. };
    let head: El<'_, Msg> = if s.win_w - side - detail < action_room {
        column![words, actions.wrap()].spacing(8).into()
    } else {
        row![container(words).width(Length::Fill), actions].align_y(Alignment::Center).spacing(8).into()
    };

    let mut col = column![head].spacing(12);
    match &s.edit {
        Mode_::Path { comps, hi, err, text: typed } => {
            let mut list = column![];
            if *err {
                list = list.push(
                    container(kit::label_c("No such folder. Fix the path, or press Esc.", p.spark))
                        .padding(Padding::from([8, 14])),
                );
            }
            if comps.is_empty() && !*err {
                list = list.push(
                    container(kit::label(
                        if typed.trim().is_empty() { "Type a folder" } else { "No folders start with that" },
                        p,
                    ))
                    .padding(Padding::from([8, 14])),
                );
            }
            for (i, c) in comps.iter().enumerate() {
                let on = *hi == Some(i);
                list = list.push(
                    flat(
                        container(
                            text(crate::theme::shown(c.display().to_string()))
                                .font(theme::label_font())
                                .size(14)
                                .color(if on { p.text } else { p.muted }),
                        )
                        .padding(Padding::from([8, 14]))
                        .width(Length::Fill),
                        on.then_some(p.selected()),
                        Color { a: 0.05, ..p.text },
                        Some(Msg::PathPick(c.clone())),
                    )
                    .width(Length::Fill),
                );
            }
            col = col.push(container(list).width(Length::Fill));
        }
        Mode_::Props(rows) => {
            let mut c = column![];
            for (k, v) in rows {
                c = c.push(
                    row![container(kit::mono(k.clone(), crate::theme::T_LABEL, p.muted)).width(90), kit::label(v, p)]
                        .padding(Padding::from([5, 14])),
                );
            }
            col = col.push(
                container(row![
                    container(c).width(Length::Fill),
                    kit::ikey(kit::Icon::Close, "Close", Key::Ghost, Some(Msg::Cancel), p)
                ])
                .padding(Padding::from([8, 0])),
            );
        }
        Mode_::Rename(_, v) | Mode_::NewFolder(v) => {
            let what = if matches!(s.edit, Mode_::Rename(..)) { "Rename" } else { "New folder" };
            col = col.push(
                container(
                    row![
                        kit::label_c(what, p.signal),
                        text_input("name", v)
                            .id(iced::widget::Id::new("files-edit"))
                            .on_input(Msg::Input)
                            .on_submit(Msg::Submit)
                            .font(theme::label_font())
                            .size(14)
                            .padding(Padding::from([8, 1]))
                            .style(move |_, status| kit::field_style(p, status)),
                        kit::ikey(kit::Icon::Check, "OK", Key::Solid, Some(Msg::Submit), p),
                        kit::ikey(kit::Icon::Close, "Cancel", Key::Ghost, Some(Msg::Cancel), p),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([8, 14])),
            );
        }
        Mode_::ConfirmEmpty => {
            col = col.push(
                container(
                    row![
                        container(kit::label_c(
                            format!("Delete {} items forever?", count(&trash_dir().join("files"))),
                            p.signal
                        ))
                        .width(Length::Fill),
                        kit::ikey(kit::Icon::Trash, "Empty trash", Key::Danger, Some(Msg::EmptyTrash), p),
                        kit::ikey(kit::Icon::Close, "Cancel", Key::Ghost, Some(Msg::Cancel), p),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([8, 14])),
            );
        }
        Mode_::Browse => {}
    }

    let sel: &[PathBuf] = &s.tab().picked;
    let list: El<'_, Msg> = if vis.is_empty() {
        container(kit::label(if q.is_empty() { "This folder is empty" } else { "Nothing matches" }, p))
            .padding(20)
            .into()
    } else if s.list_view {
        list_rows(s, &vis, sel, p)
    } else {
        grid(s, &vis, sel, p)
    };
    col = col.push(crate::elastic::elastic(
        crate::kit::scroll(list)
            .id("folder-items")
            .on_scroll(|v| Msg::Scrolled(v.absolute_offset().y, v.bounds().height))
            .height(Length::Fill)
            .width(Length::Fill),
    ));
    container(col.padding(if s.win_w < 760.0 { Padding::from([12, 12]) } else { Padding::from([22, 26]) }))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Makes a tile or row respond to the pointer: click selects, double-click opens, right-click
/// opens the menu, and releasing a drag on a folder drops into it.
fn item_area<'a>(content: impl Into<El<'a, Msg>>, e: &Entry) -> El<'a, Msg> {
    let a = mouse_area(content)
        .on_press(Msg::Select(e.path.clone()))
        .on_double_click(Msg::Open(e.path.clone()))
        .on_right_press(Msg::Context(e.path.clone()));
    if e.is_dir { a.on_release(Msg::DropOn(e.path.clone())).into() } else { a.into() }
}

fn grid<'a>(s: &'a Files, vis: &[&'a Entry], sel: &[PathBuf], p: &'static Palette) -> El<'a, Msg> {
    let cols = s.cols();
    let tile = s.tile_width();
    let mut rows = column![].spacing(GAP);
    for chunk in vis.chunks(cols) {
        let mut r = row![].spacing(GAP);
        for e in chunk {
            let on = sel.contains(&e.path);
            let art = container(thumb_or_glyph(s, e, tile - 4.0, GRID_ART, false, p)).padding(2);
            let t = column![
                art,
                text(ellipsize(&e.name, ((tile / 6.6) as usize).max(8)))
                    .font(theme::label_font())
                    .size(crate::theme::T_LABEL)
                    .height(16)
                    .width(Length::Fill)
                    .align_x(Alignment::Center)
                    .wrapping(text::Wrapping::None)
                    .color(if on { p.text } else { p.muted })
            ]
            .spacing(6)
            .width(tile + 4.0);
            let tile_body = container(t).clip(true).padding(2).style(move |_| container::Style {
                background: on.then_some(Background::Color(p.selected())),
                border: iced::border::rounded(10),
                ..Default::default()
            });
            r = r.push(item_area(tile_body, e));
        }
        rows = rows.push(r);
    }
    rows.into()
}

fn list_rows<'a>(s: &'a Files, vis: &[&'a Entry], sel: &[PathBuf], p: &'static Palette) -> El<'a, Msg> {
    let cell = |t: String, w: Length, c: Color| {
        text(crate::theme::shown(t)).font(theme::label_font()).size(crate::theme::T_LABEL).color(c).width(w)
    };
    let (side, detail) = visible_panes(s);
    let narrow = s.win_w - side - detail < 600.0;
    // Column titles sort: click once to order by it, again to reverse.
    let title = |label: &'static str, key: SortKey, w: u16| {
        let on = s.sort == key;
        let arrow = if !on {
            ""
        } else if s.asc {
            " ↑"
        } else {
            " ↓"
        };
        flat(
            container(
                text(crate::theme::shown(format!("{label}{arrow}")))
                    .font(theme::label_font())
                    .size(crate::theme::T_LABEL)
                    .color(if on { p.text } else { p.dim }),
            )
            .padding(Padding::from([8, 0]))
            .width(Length::Fill),
            None,
            Color { a: 0.05, ..p.text },
            Some(Msg::Sort(key)),
        )
        .width(Length::FillPortion(w))
    };
    let mut head = row![title("Name", SortKey::Name, 5), title("Size", SortKey::Size, 2)];
    if !narrow {
        head = head.push(title("Modified", SortKey::Modified, 2)).push(title("Kind", SortKey::Kind, 2));
    }
    let mut col = column![head.padding(Padding { top: 0.0, bottom: 0.0, left: 10.0, right: 10.0 }), kit::rule(p.line)];
    for e in vis {
        let on = sel.contains(&e.path);
        let fg = if on { p.text } else { p.muted };
        let mut r = row![
            container(
                row![
                    container(kit::icon(e.kind.glyph(), 19.0, if e.is_dir { p.signal } else { p.muted }))
                        .width(22)
                        .height(32)
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center),
                    container(cell(e.name.clone(), Length::Fill, p.text).wrapping(text::Wrapping::None))
                        .width(Length::Fill)
                        .clip(true)
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            )
            .clip(true)
            .width(Length::FillPortion(5)),
            cell(if e.is_dir { "-".into() } else { human(e.size) }, Length::FillPortion(2), fg),
        ];
        if !narrow {
            r = r.push(cell(e.modified.map(date).unwrap_or_default(), Length::FillPortion(2), fg)).push(cell(
                e.kind.name().to_string(),
                Length::FillPortion(2),
                fg,
            ));
        }
        let r = r.padding(Padding { top: 3., bottom: 3., left: 8., right: 10. });
        let r = container(r).style(move |_| container::Style {
            background: on.then_some(Background::Color(p.selected())),
            border: iced::border::rounded(8),
            ..Default::default()
        });
        let marker = container(Space::new().width(2).height(Length::Fill)).style(move |_| container::Style {
            background: on.then_some(Background::Color(p.signal)),
            ..Default::default()
        });
        col = col.push(column![item_area(row![marker, r].height(LIST_ROW), e), kit::rule(p.line)]);
    }
    col.into()
}

fn details<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let t = s.tab();
    let entry = t.sel.as_ref().and_then(|sel| t.entries.iter().find(|e| &e.path == sel));
    if entry.is_none() {
        return container(
            column![
                kit::icon(kit::Icon::Folder, 30.0, p.muted),
                text(format!("{} items", t.entries.len())).font(theme::ui_bold()).size(18).color(p.text),
                text(format!("{} folders", t.entries.iter().filter(|e| e.is_dir).count()))
                    .font(theme::ui())
                    .size(14)
                    .color(p.muted)
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .width(DETAILS)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into();
    }
    let (preview, rows): (El<'_, Msg>, Vec<(&str, String)>) = match entry {
        Some(e) => {
            let mut v = vec![("NAME", e.name.clone())];
            let size = if e.is_dir { format!("{} ITEMS", count(&e.path)) } else { human(e.size) };
            let size = match &s.dims {
                Some((dp, (w, h))) if *dp == e.path => format!("{size} · {w}×{h}"),
                _ => size,
            };
            v.push(("SIZE", size));
            v.push(("MODIFIED", e.modified.map(date).unwrap_or_else(|| "—".into())));
            v.push(("KIND", e.kind.name().to_string()));
            (thumb_or_glyph(s, e, DETAILS - 1.0, (DETAILS - 1.0) * 0.75, true, p), v)
        }
        None => {
            let name = t.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "/".into());
            (
                glyph_block(Kind::Folder, "", DETAILS - 1.0, true, p),
                vec![("NAME", name), ("SIZE", format!("{} ITEMS", t.entries.len())), ("KIND", "Folder".into())],
            )
        }
    };
    let mut dl = column![];
    for (k, v) in rows {
        dl = dl.push(column![
            row![
                container(kit::mono(k, crate::theme::T_LABEL, p.muted)).width(90),
                text(crate::theme::shown(ellipsize(&v, 28)))
                    .font(theme::label_font())
                    .size(crate::theme::T_LABEL)
                    .color(p.text)
            ]
            .padding(Padding::from([11, 16])),
            kit::rule(p.line)
        ]);
    }
    let act = |label: &'static str, fg: Color, bg: Option<Color>, bold: bool, m: Msg| {
        flat(
            container(
                text(crate::theme::shown(label))
                    .font(if bold { theme::label_bold() } else { theme::label_font() })
                    .size(crate::theme::T_LABEL)
                    .color(fg),
            )
            .center(Length::Fill),
            bg,
            Color { a: 0.05, ..p.text },
            Some(m),
        )
        .width(Length::FillPortion(1))
        .height(44)
    };
    let acts = row![
        act("OPEN", p.inset, Some(p.text), true, Msg::OpenSelected),
        kit::vrule(p.line),
        act("SHARE", p.text, None, false, Msg::Share),
        kit::vrule(p.line),
        act("ASK", p.spark, None, false, Msg::Ask),
    ]
    .height(44);
    let info = crate::kit::scroll(column![preview, dl]).height(Length::Fill).width(Length::Fill);
    column![info, kit::rule(p.line), acts].height(Length::Fill).width(DETAILS).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_views_uses_the_visible_selection_or_first_row() {
        let (index, fraction) = view_anchor(442., 451., 32., 41., 1, Some(15));
        assert_eq!(index, 15);
        assert!((fraction - 0.5).abs() < 0.001);
        assert_eq!(view_anchor(442., 451., 32., 41., 1, Some(5)), (10, 0.));
        assert_eq!(view_anchor(343., 451., 0., 170., 3, None), (6, 0.));
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("a.JPG", false), Kind::Image);
        assert_eq!(kind_of("a.pdf", false), Kind::Document);
        assert_eq!(kind_of("song.flac", false), Kind::Audio);
        assert_eq!(kind_of("Pictures", true), Kind::Folder);
        assert_eq!(kind_of(".bashrc", false), Kind::Other);
    }

    #[test]
    fn find_by_name_or_kind() {
        assert!(matches("goa-sunset.jpg", Kind::Image, "goa"));
        assert!(matches("goa-sunset.jpg", Kind::Image, "photos"));
        assert!(matches("goa-sunset.jpg", Kind::Image, "goa photos"));
        assert!(!matches("notes.txt", Kind::Document, "photos"));
        assert!(matches("report.pdf", Kind::Document, "pdf"));
        assert!(matches("a.mp3", Kind::Audio, "music"));
    }

    #[test]
    fn crumbs() {
        let c = breadcrumb(Path::new("/home/ann/Photos"));
        let names: Vec<&str> = c.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["/home", "/ann", "/Photos"]);
        assert_eq!(c[1].1, PathBuf::from("/home/ann"));
        assert_eq!(breadcrumb(Path::new("/"))[0].0, "/");
    }

    #[test]
    fn trash_naming() {
        let taken = |n: &str| n == "a.txt" || n == "a.2.txt";
        assert_eq!(unique_name("b.txt", &taken), "b.txt");
        assert_eq!(unique_name("a.txt", &taken), "a.3.txt");
        assert_eq!(unique_name("dir", &|n| n == "dir"), "dir.2");
        assert_eq!(encode_trash_path("/home/a b/ü.txt"), "/home/a%20b/%C3%BC.txt");
    }

    #[test]
    fn dates_and_sizes() {
        assert_eq!(date(0), "01.01.1970");
        assert_eq!(date(1_786_000_000), "06.08.2026");
        assert_eq!(human(4_200_000), "4.2 MB");
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trip-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn history() {
        let mut h = History::default();
        let (a, b, c) = (PathBuf::from("/a"), PathBuf::from("/b"), PathBuf::from("/c"));
        assert!(!h.can_back() && !h.can_forward());
        h.visit(&a); // a -> b
        h.visit(&b); // b -> c
        assert_eq!(h.back(&c), Some(b.clone()));
        assert_eq!(h.back(&b), Some(a.clone()));
        assert_eq!(h.back(&a), None);
        assert_eq!(h.forward(&a), Some(b.clone()));
        h.visit(&b); // a new place drops the forward stack
        assert!(!h.can_forward());
    }

    #[test]
    fn path_completion() {
        let d = scratch("complete");
        for n in ["Documents", "Downloads", "Music", ".hidden"] {
            std::fs::create_dir(d.join(n)).unwrap();
        }
        std::fs::write(d.join("Doc.txt"), "x").unwrap();
        let home = d.clone();
        let names = |v: Vec<PathBuf>| {
            v.iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect::<Vec<_>>()
        };
        let typed = format!("{}/Do", d.display());
        let c = complete(&typed, &home);
        assert_eq!(names(c.clone()), ["Documents", "Downloads"]);
        assert_eq!(common_prefix(&c), format!("{}/Do", d.display()));
        assert_eq!(names(complete(&format!("{}/Doc", d.display()), &home)), ["Documents"]);
        assert_eq!(names(complete("~/", &home)), ["Documents", "Downloads", "Music"]);
        assert_eq!(names(complete("~/.", &home)), [".hidden"]);
        assert!(complete(&format!("{}/Nope/", d.display()), &home).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn tilde() {
        let h = Path::new("/home/a");
        assert_eq!(expand_tilde("~", h), PathBuf::from("/home/a"));
        assert_eq!(expand_tilde("~/x", h), PathBuf::from("/home/a/x"));
        assert_eq!(expand_tilde("/x", h), PathBuf::from("/x"));
    }

    fn entry(name: &str, dir: bool, size: u64, modified: u64) -> Entry {
        Entry {
            path: PathBuf::from(name),
            name: name.into(),
            is_dir: dir,
            size,
            modified: Some(modified),
            kind: kind_of(name, dir),
        }
    }

    #[test]
    fn sorting() {
        let es = [entry("b.txt", false, 5, 30), entry("a.png", false, 9, 10), entry("Zed", true, 0, 20)];
        let order = |key, asc| {
            let mut v: Vec<&Entry> = es.iter().collect();
            sort_entries(&mut v, key, asc);
            v.iter().map(|e| e.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(order(SortKey::Name, true), ["Zed", "a.png", "b.txt"]);
        assert_eq!(order(SortKey::Name, false), ["Zed", "b.txt", "a.png"]);
        assert_eq!(order(SortKey::Size, true), ["Zed", "b.txt", "a.png"]);
        assert_eq!(order(SortKey::Modified, false), ["Zed", "b.txt", "a.png"]);
        assert_eq!(order(SortKey::Kind, true), ["Zed", "b.txt", "a.png"]);
    }

    #[test]
    fn user_dirs_and_trash_paths() {
        let h = Path::new("/home/a");
        let t = "# c\nXDG_DESKTOP_DIR=\"$HOME/Skrivbord\"\nXDG_MUSIC_DIR=\"/data/music\"\nFOO=1\n";
        let d = parse_user_dirs(t, h);
        assert_eq!(d[0], ("XDG_DESKTOP_DIR".to_string(), PathBuf::from("/home/a/Skrivbord")));
        assert_eq!(d[1].1, PathBuf::from("/data/music"));
        assert_eq!(d.len(), 2);
        assert_eq!(decode_trash_path("/home/a%20b/%C3%BC.txt"), "/home/a b/ü.txt");
        assert_eq!(decode_trash_path(&encode_trash_path("/x y/100%.txt")), "/x y/100%.txt");
    }

    #[test]
    fn move_and_restore() {
        let d = scratch("move");
        std::fs::create_dir(d.join("dst")).unwrap();
        std::fs::write(d.join("a.txt"), "1").unwrap();
        std::fs::write(d.join("dst/a.txt"), "2").unwrap();
        move_into(&d.join("a.txt"), &d.join("dst")).unwrap();
        assert!(d.join("dst/a.2.txt").exists() && !d.join("a.txt").exists());
        assert!(move_into(&d.join("dst"), &d.join("dst")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn mounts() {
        let m = "/dev/sda1 /media/trip/USB\\040STICK vfat rw 0 0\n/dev/sdb1 / ext4 rw 0 0\n";
        let d = parse_devices(m);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0, "USB STICK");
    }
}
