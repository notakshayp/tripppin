//! Files: tabs of folders, places down the left, a grid or list, and a details pane.

use crate::kit::{self, El, Key};
use crate::theme::{self, Mode, Palette};
use iced::keyboard::{self, Key as K, key::Named};
use iced::widget::image::Handle;
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, text, text_input};
use iced::{Alignment, Background, Border, Color, ContentFit, Length, Padding, Subscription, Task};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const THUMB: u32 = 320;
const THUMBS_AT_ONCE: usize = 4;
const GAP: f32 = 12.0;
const SIDEBAR: f32 = 200.0;
const RAIL: f32 = 44.0;
const DETAILS: f32 = 300.0;

/// Widths of the places column and the details pane for a window `w` px wide: the places
/// shrink to an icon rail under 640 px, the details pane hides under 1000 px.
fn panes(w: f32) -> (f32, f32) {
    (if w < 640.0 { RAIL } else { SIDEBAR }, if w < 1000.0 { 0.0 } else { DETAILS })
}

#[derive(Clone, Debug)]
pub enum Msg {
    Go(PathBuf),
    Back,
    Forward,
    Up,
    NewTab,
    CloseTab(usize),
    Tab(usize),
    Find(String),
    View(usize),
    Select(PathBuf),
    Open(PathBuf),
    OpenSelected,
    Share,
    Ask,
    Thumb(PathBuf, Option<Handle>),
    Key(keyboard::Event),
    Resized(f32),
    Input(String),
    Submit,
    Cancel,
    NewFolder,
    Rename,
    Trash,
    Copy,
    Paste,
    AskEmpty,
    EmptyTrash,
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
    /// The block drawn where a thumbnail would be.
    fn glyph(self) -> &'static str {
        match self {
            Kind::Folder => "DIR",
            Kind::Image => "IMG",
            Kind::Document => "DOC",
            Kind::Audio => "AUD",
            Kind::Video => "VID",
            Kind::Archive => "ZIP",
            Kind::Code => "SRC",
            Kind::Other => "FILE",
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
            out.push((format!("/{}", n.to_string_lossy().to_uppercase()), acc.clone()));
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

// ------------------------------------------------------------------ the state

#[derive(Clone)]
struct Entry {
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
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    entries: Vec<Entry>,
    sel: Option<PathBuf>,
}

impl Tab {
    fn new(path: PathBuf) -> Tab {
        Tab { entries: list_dir(&path), path, back: vec![], forward: vec![], sel: None }
    }
    fn name(&self) -> String {
        if self.path == home() {
            return "HOME".into();
        }
        self.path.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_else(|| "/".into())
    }
}

#[derive(Clone, PartialEq)]
enum Mode_ {
    Browse,
    Rename(PathBuf, String),
    NewFolder(String),
    ConfirmEmpty,
}

pub struct Files {
    mode: Mode,
    tabs: Vec<Tab>,
    active: usize,
    find: String,
    list_view: bool,
    win_w: f32,
    focused: bool,
    edit: Mode_,
    note: String,
    clip: Option<PathBuf>,
    thumbs: HashMap<PathBuf, Handle>,
    requested: HashSet<PathBuf>,
    queue: VecDeque<PathBuf>,
    inflight: usize,
    dims: Option<(PathBuf, (u32, u32))>,
    places: Vec<(&'static str, PathBuf, usize)>,
    devices: Vec<(String, PathBuf)>,
}

pub fn run(path: Option<&str>) -> anyhow::Result<()> {
    let start = path.map(trip::paths::expand).filter(|p| p.is_dir()).unwrap_or_else(home);
    iced::application(
        move || {
            let mut f = Files {
                mode: Mode::load(),
                tabs: vec![Tab::new(start.clone())],
                active: 0,
                find: String::new(),
                list_view: false,
                win_w: 1280.0,
                focused: true,
                edit: Mode_::Browse,
                note: String::new(),
                clip: None,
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
            let size = iced::window::latest().and_then(iced::window::size).map(|sz| Msg::Resized(sz.width));
            (f, Task::batch([t, size, crate::shot::take(Msg::Shot)]))
        },
        update,
        view,
    )
    .title("Files")
    .theme(|s: &Files| theme::iced_theme(s.mode))
    .font(theme::INTER)
    .font(theme::MONO)
    .default_font(theme::UI)
    .subscription(|_| {
        Subscription::batch([
            keyboard::listen().map(Msg::Key),
            iced::window::resize_events().map(|(_, size)| Msg::Resized(size.width)),
            kit::win_events().map(Msg::Ev),
        ])
    })
    .window_size(crate::shot::size((1280.0, 800.0)))
    .run()?;
    Ok(())
}

impl Files {
    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn refresh_places(&mut self) {
        let h = home();
        let pics = h.join("Pictures");
        self.places = vec![
            ("Home", h.clone(), 0),
            ("Desktop", h.join("Desktop"), 0),
            ("Documents", h.join("Documents"), 0),
            ("Downloads", h.join("Downloads"), 0),
            ("Photos", pics, 0),
            ("Music", h.join("Music"), 0),
            ("Trash", trash_dir().join("files"), 0),
        ];
        for p in &mut self.places {
            p.2 = if p.0 == "Home" { 0 } else { count(&p.1) };
        }
        self.devices = devices();
    }

    /// The entries the current tab shows, after the search.
    fn visible(&self) -> Vec<&Entry> {
        self.tab()
            .entries
            .iter()
            .filter(|e| self.find.trim().is_empty() || matches(&e.name, e.kind, &self.find))
            .collect()
    }

    fn cols(&self) -> usize {
        if self.list_view {
            return 1;
        }
        let (side, det) = panes(self.win_w);
        let w = self.win_w - side - det - 60.0;
        (((w + GAP) / (150.0 + GAP)) as usize).max(1)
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
        if record {
            t.back.push(t.path.clone());
            t.forward.clear();
        }
        t.entries = list_dir(&to);
        t.path = to;
        t.sel = None;
        self.edit = Mode_::Browse;
        self.note.clear();
        self.after_load()
    }

    fn reload(&mut self) -> Task<Msg> {
        let t = &mut self.tabs[self.active];
        t.entries = list_dir(&t.path);
        if let Some(s) = &t.sel
            && !s.exists()
        {
            t.sel = None;
        }
        self.refresh_places();
        self.after_load()
    }

    fn select(&mut self, p: PathBuf) {
        self.dims = None;
        if kind_of(&p.to_string_lossy(), false) == Kind::Image
            && let Ok(d) = image::image_dimensions(&p)
        {
            self.dims = Some((p.clone(), d));
        }
        self.tabs[self.active].sel = Some(p);
    }

    fn open(&mut self, p: PathBuf) -> Task<Msg> {
        if p.is_dir() {
            return self.go(p, true);
        }
        let _ = std::process::Command::new("xdg-open")
            .arg(&p)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| self.note = "NO APP TO OPEN THAT WITH".into());
        Task::none()
    }

    /// What the details pane and the keys act on: the selection, else the folder.
    fn target(&self) -> PathBuf {
        self.tab().sel.clone().unwrap_or_else(|| self.tab().path.clone())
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
        let Some(p) = self.tab().sel.clone() else { return };
        if self.in_trash() {
            self.note = "ALREADY IN THE TRASH".into();
            return;
        }
        self.note = match move_to_trash(&p) {
            Ok(()) => "MOVED TO TRASH".into(),
            Err(e) => format!("COULDN'T TRASH: {}", e.to_uppercase()),
        };
        self.tabs[self.active].sel = None;
    }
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
    match m {
        Msg::Go(p) => return s.go(p, true),
        Msg::Back => {
            let t = &mut s.tabs[s.active];
            if let Some(p) = t.back.pop() {
                t.forward.push(t.path.clone());
                return s.go(p, false);
            }
        }
        Msg::Forward => {
            let t = &mut s.tabs[s.active];
            if let Some(p) = t.forward.pop() {
                t.back.push(t.path.clone());
                return s.go(p, false);
            }
        }
        Msg::Up => {
            if let Some(p) = s.tab().path.parent().map(Path::to_path_buf) {
                return s.go(p, true);
            }
        }
        Msg::NewTab => {
            s.tabs.push(Tab::new(home()));
            s.active = s.tabs.len() - 1;
            return s.after_load();
        }
        Msg::CloseTab(i) => {
            if s.tabs.len() == 1 {
                return iced::exit();
            }
            s.tabs.remove(i);
            s.active = s.active.min(s.tabs.len() - 1);
            s.edit = Mode_::Browse;
            return s.after_load();
        }
        Msg::Tab(i) => {
            s.active = i;
            s.edit = Mode_::Browse;
            return s.after_load();
        }
        Msg::Find(t) => s.find = t,
        Msg::View(i) => s.list_view = i == 1,
        Msg::Select(p) => s.select(p),
        Msg::Open(p) => return s.open(p),
        Msg::OpenSelected => {
            if let Some(p) = s.tab().sel.clone() {
                return s.open(p);
            }
        }
        Msg::Share => {
            let p = s.target();
            use std::io::Write;
            let child = std::process::Command::new("wl-copy").stdin(std::process::Stdio::piped()).spawn();
            if let Ok(mut c) = child {
                if let Some(mut i) = c.stdin.take() {
                    let _ = i.write_all(p.to_string_lossy().as_bytes());
                }
                s.note = "PATH COPIED".into();
            }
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
        Msg::Resized(w) => s.win_w = w,
        Msg::Key(e) => return on_key(s, e),
        Msg::Input(t) => match &mut s.edit {
            Mode_::Rename(_, v) | Mode_::NewFolder(v) => *v = t,
            _ => {}
        },
        Msg::Submit => return submit(s),
        Msg::Cancel => s.edit = Mode_::Browse,
        Msg::NewFolder => {
            s.edit = Mode_::NewFolder("untitled folder".into());
            return focus_edit();
        }
        Msg::Rename => {
            if let Some(p) = s.tab().sel.clone() {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                s.edit = Mode_::Rename(p, name);
                return focus_edit();
            }
        }
        Msg::Trash => {
            s.trash();
            return s.reload();
        }
        Msg::Copy => {
            if let Some(p) = s.tab().sel.clone() {
                s.clip = Some(p.clone());
                s.note = "COPIED".into();
                let _ = std::process::Command::new("wl-copy")
                    .arg(p.to_string_lossy().as_ref())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
        }
        Msg::Paste => {
            if let Some(src) = s.clip.clone() {
                let dir = s.tab().path.clone();
                let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let name = unique_name(&name, &|n| dir.join(n).exists());
                s.note = match copy_all(&src, &dir.join(&name)) {
                    Ok(()) => "PASTED".into(),
                    Err(e) => format!("COULDN'T PASTE: {}", e.to_string().to_uppercase()),
                };
                return s.reload();
            }
        }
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
            return s.reload();
        }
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
                    Err(e) => s.note = format!("COULDN'T MAKE IT: {}", e.to_string().to_uppercase()),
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
                    Err(e) => s.note = format!("COULDN'T RENAME: {}", e.to_string().to_uppercase()),
                }
            }
        }
        _ => {}
    }
    s.reload()
}

fn on_key(s: &mut Files, e: keyboard::Event) -> Task<Msg> {
    let keyboard::Event::KeyPressed { key, modifiers, .. } = e else { return Task::none() };
    let cols = s.cols() as isize;
    if modifiers.command() {
        if let K::Character(c) = &key {
            return match (c.as_str(), modifiers.shift()) {
                ("t", _) => update(s, Msg::NewTab),
                ("w", _) => update(s, Msg::CloseTab(s.active)),
                ("c", _) => update(s, Msg::Copy),
                ("v", _) => update(s, Msg::Paste),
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
            _ => Task::none(),
        };
    }
    match key {
        K::Named(Named::Escape) => {
            s.edit = Mode_::Browse;
            s.find.clear();
        }
        K::Named(Named::ArrowLeft) => s.step(-1),
        K::Named(Named::ArrowRight) => s.step(1),
        K::Named(Named::ArrowUp) => s.step(-cols),
        K::Named(Named::ArrowDown) => s.step(cols),
        K::Named(Named::Enter) => return update(s, Msg::OpenSelected),
        K::Named(Named::F2) => return update(s, Msg::Rename),
        K::Named(Named::Delete) => return update(s, Msg::Trash),
        K::Named(Named::Backspace) => return update(s, Msg::Up),
        _ => {}
    }
    Task::none()
}

// ----------------------------------------------------------------------- view

fn bare_input(p: &'static Palette) -> impl Fn(&iced::Theme, text_input::Status) -> text_input::Style {
    move |_, _| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: p.muted,
        placeholder: p.dim,
        value: p.text,
        selection: Color { a: 0.35, ..p.signal },
    }
}

fn flat(
    content: impl Into<El<'static, Msg>>,
    bg: Option<Color>,
    hover: Color,
    msg: Option<Msg>,
) -> iced::widget::Button<'static, Msg> {
    button(content).padding(0).style(move |_, st| button::Style {
        background: if matches!(st, button::Status::Hovered) && msg.is_some() {
            Some(Background::Color(hover))
        } else {
            bg.map(Background::Color)
        },
        ..Default::default()
    })
}

fn view(s: &Files) -> El<'_, Msg> {
    let p = s.mode.palette();
    iced::widget::responsive(move |size| {
        if kit::is_tiny(size) { kit::tiny(kit::Icon::Folder, "Files", Msg::Win, p) } else { full_view(s) }
    })
    .into()
}

fn full_view(s: &Files) -> El<'_, Msg> {
    let p = s.mode.palette();
    let (_, det) = panes(s.win_w);
    let narrow = s.win_w < 760.0;
    kit::set_layout(s.win_w < 900.0, narrow);
    let mut body = row![sidebar(s, p), kit::vrule(p.line), content(s, p)];
    if det > 0.0 {
        body = body.push(kit::vrule(p.line)).push(details(s, p));
    }
    container(column![
        kit::title_strip(2, "Files", s.focused, Msg::Win, p),
        tabs(s, p),
        toolbar(s, p),
        kit::rule(p.line),
        body.height(Length::Fill)
    ])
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
            text(format!("{:02}", i + 1)).font(theme::LABEL).size(crate::theme::T_LABEL).color(p.dim),
            text(ellipsize(&t.name(), if s.win_w < 760.0 { 10 } else { 18 }))
                .font(theme::LABEL)
                .size(crate::theme::T_LABEL)
                .color(if on { p.text } else { p.muted }),
        ]
        .spacing(8);
        let cell = row![
            flat(
                container(label).padding(Padding { top: 0.0, bottom: 0.0, left: 16.0, right: 8.0 }).center_y(38),
                None,
                p.raised,
                Some(Msg::Tab(i))
            ),
            kit::tip(
                flat(
                    container(kit::icon(kit::Icon::Close, 11.0, p.muted)).center(32).height(38),
                    None,
                    p.raised,
                    Some(Msg::CloseTab(i))
                ),
                "Close tab",
                p
            ),
        ];
        let cell = container(cell).style(move |_| container::Style {
            background: on.then_some(Background::Color(p.panel)),
            ..Default::default()
        });
        r = r.push(cell).push(kit::vrule(p.line));
    }
    let plus = flat(
        container(kit::icon(kit::Icon::Plus, 12.0, p.text)).center(40).height(38),
        None,
        p.raised,
        Some(Msg::NewTab),
    );
    r = r.push(kit::tip(plus, "New tab", p));
    column![
        container(r.height(38))
            .width(Length::Fill)
            .style(move |_| container::Style { background: Some(Background::Color(p.inset)), ..Default::default() }),
        kit::rule(p.line)
    ]
    .into()
}

fn toolbar<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let t = s.tab();
    let narrow = s.win_w < 760.0;
    let arrow = |i: kit::Icon, label: &'static str, on: bool, m: Msg| {
        kit::tip(
            flat(
                container(kit::icon(i, 15.0, if on { p.text } else { p.dim })).center(44).height(44),
                None,
                p.raised,
                on.then_some(m),
            ),
            label,
            p,
        )
    };
    let mut crumbs = breadcrumb(&t.path);
    let keep = if narrow { 2 } else { 4 };
    if crumbs.len() > keep {
        crumbs.drain(..crumbs.len() - keep);
    }
    let mut path = row![].align_y(Alignment::Center);
    let n = crumbs.len();
    for (i, (name, to)) in crumbs.into_iter().enumerate() {
        let last = i + 1 == n;
        path = path.push(flat(
            text(ellipsize(&name, 18)).font(theme::LABEL).size(12).color(if last { p.text } else { p.muted }),
            None,
            p.raised,
            Some(Msg::Go(to)),
        ));
    }
    let find = row![
        kit::icon(kit::Icon::Search, 14.0, p.spark),
        text_input("name or kind: photos, pdf, music", &s.find)
            .id(iced::widget::Id::new("files-find"))
            .on_input(Msg::Find)
            .font(theme::LABEL)
            .size(12)
            .padding(0)
            .style(bare_input(p)),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .padding(Padding::from([0, 14]));
    let seg = |label: &'static str, on: bool, i: usize| {
        flat(
            container(text(label).font(theme::LABEL).size(12).color(if on { p.text } else { p.muted }))
                .padding(Padding::from([0, if narrow { 4 } else { 14 }]))
                .center_y(44),
            on.then_some(p.raised),
            p.raised,
            Some(Msg::View(i)),
        )
    };
    let mut top = row![
        arrow(kit::Icon::Back, "Back", !t.back.is_empty(), Msg::Back),
        kit::vrule(p.line),
        arrow(kit::Icon::Forward, "Forward", !t.forward.is_empty(), Msg::Forward),
        kit::vrule(p.line),
        container(path).padding(Padding::from([0, 8])).center_y(44).width(Length::Fill).clip(true),
    ];
    let mut below = None;
    if !narrow {
        top = top.push(kit::vrule(p.line)).push(container(find).width(340).center_y(44));
    } else {
        below = Some(find);
    }
    top = top.push(kit::vrule(p.line));
    top = top.push(seg("GRID", !s.list_view, 0)).push(kit::vrule(p.line)).push(seg("LIST", s.list_view, 1));
    let top = top.height(44).align_y(Alignment::Center);
    match below {
        Some(find) => {
            column![top, kit::rule(p.line), container(find).height(36).width(Length::Fill).center_y(36)].into()
        }
        None => top.into(),
    }
}

fn sidebar<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    if panes(s.win_w).0 == RAIL {
        return sidebar_rail(s, p);
    }
    let mut col = column![];
    for (name, path, n) in &s.places {
        let on = s.tab().path == *path;
        let count = if *n > 0 || *name == "Trash" { n.to_string() } else { String::new() };
        let count = if *n >= 1000 { format!("{:.1}K", *n as f32 / 1000.0) } else { count };
        let item = row![
            text(name.to_uppercase()).font(theme::LABEL).size(crate::theme::T_LABEL).color(if on {
                p.text
            } else {
                p.muted
            }),
            Space::new().width(Length::Fill),
            text(count).font(theme::LABEL).size(crate::theme::T_LABEL).color(p.dim),
        ];
        let marker = container(Space::new().width(2).height(Length::Fill)).style(move |_| container::Style {
            background: on.then_some(Background::Color(p.signal)),
            ..Default::default()
        });
        col = col.push(column![
            row![
                marker,
                flat(
                    container(item)
                        .padding(Padding { top: 9.0, bottom: 9.0, left: 12.0, right: 14.0 })
                        .width(Length::Fill),
                    on.then_some(p.raised),
                    p.raised,
                    Some(Msg::Go(path.clone()))
                )
                .width(Length::Fill)
            ]
            .height(38),
            kit::rule(p.line)
        ]);
    }
    col = col.push(container(kit::mono("DEVICES", crate::theme::T_LABEL, p.dim)).padding(Padding {
        top: 16.0,
        bottom: 6.0,
        left: 14.0,
        right: 14.0,
    }));
    if s.devices.is_empty() {
        col = col.push(
            container(kit::mono("NONE PLUGGED IN", crate::theme::T_LABEL, p.dim)).padding(Padding::from([6, 14])),
        );
    }
    for (name, path) in &s.devices {
        let on = s.tab().path == *path;
        col = col.push(
            flat(
                container(
                    row![
                        kit::led(p.spark, 6.0),
                        text(ellipsize(&name.to_uppercase(), 20))
                            .font(theme::LABEL)
                            .size(crate::theme::T_LABEL)
                            .color(if on { p.text } else { p.muted })
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([11, 16]))
                .width(Length::Fill),
                on.then_some(p.raised),
                p.raised,
                Some(Msg::Go(path.clone())),
            )
            .width(Length::Fill),
        );
    }
    container(scrollable(col)).width(SIDEBAR).height(Length::Fill).into()
}

/// The places as a column of icons, each with a tooltip.
fn sidebar_rail<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let mut col = column![];
    for (name, path, _) in &s.places {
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
            container(kit::icon(i, 16.0, if on { p.text } else { p.muted })).center(Length::Fill),
            on.then_some(p.raised),
            p.raised,
            Some(Msg::Go(path.clone())),
        )
        .width(Length::Fill)
        .height(42);
        col = col.push(kit::tip(b, *name, p));
    }
    for (name, path) in &s.devices {
        let b = flat(
            container(kit::icon(kit::Icon::Folder, 16.0, p.spark)).center(Length::Fill),
            None,
            p.raised,
            Some(Msg::Go(path.clone())),
        )
        .width(Length::Fill)
        .height(42);
        col = col.push(kit::tip(b, name.clone(), p));
    }
    container(scrollable(col)).width(RAIL).height(Length::Fill).into()
}

fn glyph_block(kind: Kind, ext: &str, size: f32, big: bool, p: &'static Palette) -> El<'static, Msg> {
    let g = text(kind.glyph()).font(theme::LABEL_BOLD).size(if big { 40 } else { 22 }).color(if kind == Kind::Folder {
        p.signal
    } else {
        p.muted
    });
    let mut c = column![g].align_x(Alignment::Center).spacing(6);
    if !ext.is_empty() {
        c = c.push(kit::mono(ext.to_uppercase(), if big { 12.0 } else { 10.5 }, p.dim));
    }
    container(c)
        .center(Length::Fill)
        .width(size)
        .height(size * 0.75)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.inset)),
            border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .into()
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
            glyph_block(e.kind, &ext_of(&e.name), w, big, p)
        }
    }
}

fn content<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let vis = s.visible();
    let q = s.find.trim();
    let status = if q.is_empty() {
        format!("{} ITEMS · ON THIS COMPUTER", vis.len())
    } else {
        format!("{} MATCHES · FOUND BY NAME OR KIND · ON THIS COMPUTER", vis.len())
    };
    let mut words = column![kit::mono(status, crate::theme::T_LABEL, p.muted)].spacing(2);
    if !s.note.is_empty() {
        words = words.push(kit::mono(format!("· {}", s.note), crate::theme::T_LABEL, p.spark));
    }
    let mut head = row![container(words).width(Length::Fill)].align_y(Alignment::Center).spacing(8);
    let small = |i: kit::Icon, label: &'static str, m: Option<Msg>| kit::ikey(i, label, Key::Ghost, m, p);
    // With the details pane hidden, rename and trash live here.
    if panes(s.win_w).1 == 0.0 {
        let has = s.tab().sel.is_some();
        head = head.push(small(kit::Icon::File, "Rename", has.then_some(Msg::Rename))).push(small(
            kit::Icon::Trash,
            "Trash",
            has.then_some(Msg::Trash),
        ));
    }
    if s.in_trash() {
        head = head.push(small(kit::Icon::Trash, "Empty trash", Some(Msg::AskEmpty)));
    } else {
        head = head.push(small(kit::Icon::Plus, "New folder", Some(Msg::NewFolder)));
    }

    let mut col = column![head].spacing(18);
    match &s.edit {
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
                            .font(theme::LABEL)
                            .size(12)
                            .padding(0)
                            .style(bare_input(p)),
                        kit::ikey(kit::Icon::Check, "OK", Key::Solid, Some(Msg::Submit), p),
                        kit::ikey(kit::Icon::Close, "Cancel", Key::Ghost, Some(Msg::Cancel), p),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([8, 14]))
                .style(move |_| container::Style {
                    border: Border { color: p.signal, width: 1.0, radius: 0.0.into() },
                    ..Default::default()
                }),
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
                        kit::ikey(kit::Icon::Trash, "Empty trash", Key::Signal, Some(Msg::EmptyTrash), p),
                        kit::ikey(kit::Icon::Close, "Cancel", Key::Ghost, Some(Msg::Cancel), p),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([8, 14]))
                .style(move |_| container::Style {
                    border: Border { color: p.signal, width: 1.0, radius: 0.0.into() },
                    ..Default::default()
                }),
            );
        }
        Mode_::Browse => {}
    }

    let sel = s.tab().sel.as_ref();
    let list: El<'_, Msg> = if vis.is_empty() {
        container(kit::label(if q.is_empty() { "This folder is empty" } else { "Nothing matches" }, p))
            .padding(20)
            .into()
    } else if s.list_view {
        list_rows(s, &vis, sel, p)
    } else {
        grid(s, &vis, sel, p)
    };
    col = col.push(scrollable(list).height(Length::Fill).width(Length::Fill));
    container(col.padding(if s.win_w < 760.0 { Padding::from([12, 12]) } else { Padding::from([18, 20]) }))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn grid<'a>(s: &'a Files, vis: &[&'a Entry], sel: Option<&PathBuf>, p: &'static Palette) -> El<'a, Msg> {
    let cols = s.cols();
    let (side, det) = panes(s.win_w);
    let w = s.win_w - side - det - 60.0;
    let tile = ((w - GAP * (cols as f32 - 1.0)) / cols as f32).floor().max(80.0) - 4.0;
    let mut rows = column![].spacing(GAP);
    for chunk in vis.chunks(cols) {
        let mut r = row![].spacing(GAP);
        for e in chunk {
            let on = sel == Some(&e.path);
            let art = container(thumb_or_glyph(s, e, tile - 4.0, (tile - 4.0) * 0.75, false, p)).padding(2).style(
                move |_| container::Style {
                    border: Border {
                        color: if on { p.signal } else { Color::TRANSPARENT },
                        width: 1.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                },
            );
            let t = column![
                art,
                text(ellipsize(&e.name, ((tile / 6.6) as usize).max(8)))
                    .font(theme::LABEL)
                    .size(crate::theme::T_LABEL)
                    .color(if on { p.text } else { p.muted })
            ]
            .spacing(6)
            .width(tile + 4.0);
            r = r.push(mouse_area(t).on_press(Msg::Select(e.path.clone())).on_double_click(Msg::Open(e.path.clone())));
        }
        rows = rows.push(r);
    }
    rows.into()
}

fn list_rows<'a>(s: &'a Files, vis: &[&'a Entry], sel: Option<&PathBuf>, p: &'static Palette) -> El<'a, Msg> {
    let cell =
        |t: String, w: Length, c: Color| text(t).font(theme::LABEL).size(crate::theme::T_LABEL).color(c).width(w);
    let narrow = s.win_w < 760.0;
    let mut head =
        row![cell("NAME".into(), Length::FillPortion(5), p.dim), cell("SIZE".into(), Length::FillPortion(2), p.dim),];
    if !narrow {
        head = head.push(cell("MODIFIED".into(), Length::FillPortion(2), p.dim)).push(cell(
            "KIND".into(),
            Length::FillPortion(2),
            p.dim,
        ));
    }
    let mut col = column![head.padding(Padding::from([8, 12])), kit::rule(p.line_strong)];
    for e in vis {
        let on = sel == Some(&e.path);
        let fg = if on { p.text } else { p.muted };
        let mut r = row![
            container(cell(e.name.clone(), Length::Fill, p.text).wrapping(text::Wrapping::None))
                .clip(true)
                .width(Length::FillPortion(5)),
            cell(if e.is_dir { "-".into() } else { human(e.size) }, Length::FillPortion(2), fg),
        ];
        if !narrow {
            r = r.push(cell(e.modified.map(date).unwrap_or_default(), Length::FillPortion(2), fg)).push(cell(
                e.kind.name().to_uppercase(),
                Length::FillPortion(2),
                fg,
            ));
        }
        let r = r.padding(Padding::from([10, 14]));
        let r = container(r).style(move |_| container::Style {
            background: on.then_some(Background::Color(p.raised)),
            border: Border { color: if on { p.signal } else { Color::TRANSPARENT }, width: 0.0, radius: 0.0.into() },
            ..Default::default()
        });
        let marker = container(Space::new().width(2).height(Length::Fill)).style(move |_| container::Style {
            background: on.then_some(Background::Color(p.signal)),
            ..Default::default()
        });
        col = col.push(column![
            mouse_area(row![marker, r].height(40))
                .on_press(Msg::Select(e.path.clone()))
                .on_double_click(Msg::Open(e.path.clone())),
            kit::rule(p.line)
        ]);
    }
    col.into()
}

fn details<'a>(s: &'a Files, p: &'static Palette) -> El<'a, Msg> {
    let t = s.tab();
    let entry = t.sel.as_ref().and_then(|sel| t.entries.iter().find(|e| &e.path == sel));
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
                text(ellipsize(&v, 28)).font(theme::LABEL).size(crate::theme::T_LABEL).color(p.text)
            ]
            .padding(Padding::from([11, 16])),
            kit::rule(p.line)
        ]);
    }
    let act = |label: &'static str, fg: Color, bg: Option<Color>, bold: bool, m: Msg| {
        flat(
            container(
                text(label)
                    .font(if bold { theme::LABEL_BOLD } else { theme::LABEL })
                    .size(crate::theme::T_LABEL)
                    .color(fg),
            )
            .center(Length::Fill),
            bg,
            p.raised,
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
    let tools = row![
        kit::ikey(kit::Icon::File, "Rename", Key::Ghost, entry.map(|_| Msg::Rename), p),
        kit::ikey(kit::Icon::Trash, "Trash", Key::Ghost, entry.map(|_| Msg::Trash), p),
    ]
    .spacing(8)
    .padding(Padding::from([10, 14]));
    column![preview, dl, tools, Space::new().height(Length::Fill), kit::rule(p.line), acts].width(DETAILS).into()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(names, ["/HOME", "/ANN", "/PHOTOS"]);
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

    #[test]
    fn mounts() {
        let m = "/dev/sda1 /media/trip/USB\\040STICK vfat rw 0 0\n/dev/sdb1 / ext4 rw 0 0\n";
        let d = parse_devices(m);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0, "USB STICK");
    }
}
