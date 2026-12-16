//! Apps: one search across Alpine packages and Flathub, one key to get an app, and the app
//! opens when it's in. A parts list: icon | name and what it does | source | size | key.

use crate::kit::{self, El, Key};
use crate::theme::Caps;
use crate::theme::{self, Mode, Palette, ui_bold};
use iced::futures::channel::{mpsc, oneshot};
use iced::widget::{Space, button, column, container, image, row, svg, text, text_input};
use iced::{Alignment, Background, Color, Length, Padding, Subscription, Task};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use trip::apps::Entry;
use trip::quiet::Limited;
use trip::store::{self, Catalog};
use trip::{apk, quiet};

const FLATHUB_REPO: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";
const FIND: &str = "find";

// ---------------------------------------------------------------- model

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    Alpine,
    Flathub,
}

impl Source {
    fn word(self) -> &'static str {
        match self {
            Source::Alpine => "Alpine",
            Source::Flathub => "Flathub",
        }
    }
}

type RowId = (Source, String);

#[derive(Clone, Debug)]
enum Icon {
    Svg(svg::Handle),
    Raster(image::Handle),
    None,
}

#[derive(Clone, Debug)]
struct Row {
    source: Source,
    /// The package name (Alpine) or the application id (Flathub).
    key: String,
    name: String,
    desc: String,
    size: String,
    icon: Icon,
    /// How to launch it, when known (installed Alpine apps).
    entry: Option<Entry>,
}

impl Row {
    fn id(&self) -> RowId {
        (self.source, self.key.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Discover,
    Installed,
    Updates,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Install,
    Remove,
    Update,
    Open,
}

impl Action {
    fn word(self) -> &'static str {
        match self {
            Action::Install => "Installing",
            Action::Remove => "Removing",
            Action::Update => "Updating",
            Action::Open => "Opening",
        }
    }
}

/// A job that is waiting for its turn or running.
#[derive(Clone, Copy, Debug)]
struct Job {
    action: Action,
    queued: bool,
    /// 0.0 to 1.0 once the program has said how far it is.
    progress: Option<f32>,
}

#[derive(Clone, Debug)]
enum JobEvent {
    Progress(f32),
    Done(Result<(), String>),
}

#[derive(Clone, Debug, Default)]
struct Lists {
    installed: Vec<Row>,
    updates: Vec<Row>,
    pkgs: HashSet<String>,
    flats: HashSet<String>,
}

#[derive(Clone, Debug)]
struct InstalledData {
    installed: Vec<Row>,
    pkgs: HashSet<String>,
    flats: HashSet<String>,
    has_flats: bool,
}

#[derive(Clone, Debug)]
struct Boot {
    cat: Arc<Catalog>,
    curated: Vec<Row>,
    results: Vec<Row>,
    /// The catalogue was just fetched, so there's no point fetching again.
    fetched: bool,
}

#[derive(Clone, Debug)]
enum Msg {
    Look(Mode),
    Tab(Tab),
    Find(String),
    Boot(Box<Boot>),
    Curated(Vec<Row>, Vec<Row>),
    Installed(Box<InstalledData>),
    Updates(Vec<Row>),
    Results(u64, Vec<Row>),
    Act(RowId, Action),
    UpdateAll,
    Job(RowId, Action, JobEvent),
    Confirm(RowId),
    Tick,
    Win(kit::Win),
    Ev(kit::WinEvent),
    Shot(iced::window::Screenshot),
}

struct Apps {
    focused: bool,
    mode: Mode,
    tab: Tab,
    query: String,
    generation: u64,
    cat: Arc<Catalog>,
    curated: Vec<Row>,
    results: Vec<Row>,
    lists: Lists,
    loading_installed: bool,
    loading_updates: bool,
    jobs: HashMap<RowId, Job>,
    pending: VecDeque<(RowId, Action)>,
    errors: HashMap<RowId, String>,
    confirm: Option<RowId>,
    status: String,
    tick: u32,
}

// ---------------------------------------------------------------- entry point

pub fn run(query: Option<String>) -> anyhow::Result<()> {
    let query = query.unwrap_or_default();
    iced::application(
        move || {
            let app = Apps {
                focused: true,
                mode: Mode::load(),
                tab: Tab::Discover,
                query: query.clone(),
                generation: 0,
                cat: Arc::new(Catalog::default()),
                curated: Vec::new(),
                results: Vec::new(),
                lists: Lists::default(),
                loading_installed: true,
                loading_updates: true,
                jobs: HashMap::new(),
                pending: VecDeque::new(),
                errors: HashMap::new(),
                confirm: None,
                status: "reading the catalogues".into(),
                tick: 0,
            };
            let q = query.clone();
            let boot =
                Task::future(blocking(move || Msg::Boot(Box::new(boot(&q, None))))).chain(crate::shot::take(Msg::Shot));
            (app, Task::batch([iced::widget::operation::focus(FIND), boot]))
        },
        update,
        view,
    )
    .title("Apps")
    .theme(|s: &Apps| theme::iced_theme(s.mode))
    .subscription(subscription)
    .font(theme::INTER_REGULAR)
    .font(theme::INTER_MEDIUM)
    .font(theme::INTER_SEMIBOLD)
    .font(theme::INTER_BOLD)
    .font(theme::MONO_REGULAR)
    .font(theme::MONO_MEDIUM)
    .font(theme::MONO_BOLD)
    .font(theme::MONO_EXTRABOLD)
    .default_font(theme::ui())
    .window_size(crate::shot::size((1280.0, 800.0)))
    .run()?;
    Ok(())
}

/// Runs `f` on its own thread, so a slow command never stalls the window.
fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> impl std::future::Future<Output = T> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    async move { rx.await.expect("worker thread ended without a result") }
}

fn subscription(s: &Apps) -> Subscription<Msg> {
    let tick = if s.jobs.values().any(|j| !j.queued && j.progress.is_none()) {
        iced::time::every(std::time::Duration::from_millis(90)).map(|_| Msg::Tick)
    } else {
        Subscription::none()
    };
    Subscription::batch([tick, kit::win_events().map(Msg::Ev), theme::watch().map(Msg::Look)])
}

// ---------------------------------------------------------------- update

fn update(s: &mut Apps, m: Msg) -> Task<Msg> {
    match m {
        Msg::Look(m) => s.mode = m,
        Msg::Tab(t) => {
            s.tab = t;
            s.confirm = None;
        }
        Msg::Find(q) => {
            s.query = q.clone();
            s.generation += 1;
            let g = s.generation;
            if q.trim().is_empty() {
                s.results.clear();
                return Task::none();
            }
            let cat = s.cat.clone();
            return Task::future(blocking(move || Msg::Results(g, search_rows(&q, &cat))));
        }
        Msg::Boot(b) => {
            let b = *b;
            let first = s.cat.apps.is_empty();
            s.cat = b.cat;
            s.curated = b.curated;
            if s.query.trim().is_empty() || first {
                s.results = b.results;
            }
            let mut tasks = Vec::new();
            if first {
                let cat = s.cat.clone();
                let q = s.query.clone();
                tasks.push(Task::future(blocking(move || {
                    let curated = build_curated(&cat);
                    let results = if q.trim().is_empty() { Vec::new() } else { search_rows(&q, &cat) };
                    Msg::Curated(curated, results)
                })));
                let cat_inst = s.cat.clone();
                s.loading_installed = true;
                tasks.push(Task::future(blocking(move || Msg::Installed(Box::new(load_installed(&cat_inst))))));
            }
            // No Flathub catalogue yet: fetch it once so Flathub apps show up.
            if s.cat.apps.is_empty() && !b.fetched && apk::which("flatpak") && trip::install::online() {
                s.status = "fetching the Flathub catalogue".into();
                let q = s.query.clone();
                tasks.push(Task::future(blocking(move || {
                    let _ = ensure_remote();
                    let _ = quiet::command("flatpak")
                        .args(["update", "--user", "--appstream", "--noninteractive"])
                        .out_for(300);
                    Msg::Boot(Box::new(boot(&q, Some(true))))
                })));
            } else {
                s.status = if s.loading_installed {
                    "checking installed apps".into()
                } else if s.loading_updates {
                    "checking for updates".into()
                } else {
                    String::new()
                };
            }
            return Task::batch(tasks);
        }
        Msg::Curated(curated, results) => {
            if !curated.is_empty() {
                s.curated = curated;
            }
            if !s.query.trim().is_empty() && !results.is_empty() {
                s.results = results;
            }
        }
        Msg::Installed(data) => {
            let data = *data;
            let has_flats = data.has_flats;
            s.lists.installed = data.installed;
            s.lists.pkgs = data.pkgs;
            s.lists.flats = data.flats;
            s.loading_installed = false;
            s.loading_updates = true;
            s.status = "checking for updates".into();
            let installed = s.lists.installed.clone();
            return Task::future(blocking(move || Msg::Updates(load_updates(&installed, has_flats))));
        }
        Msg::Updates(updates) => {
            s.lists.updates = updates;
            s.loading_updates = false;
            s.status = String::new();
        }
        Msg::Results(g, rows) => {
            if g == s.generation {
                s.results = rows;
            }
        }
        Msg::Confirm(id) => s.confirm = Some(id),
        Msg::Act(id, action) => {
            s.confirm = None;
            s.errors.remove(&id);
            return enqueue(s, id, action);
        }
        Msg::UpdateAll => {
            let ids: Vec<RowId> = s.lists.updates.iter().map(Row::id).collect();
            let mut tasks = Vec::new();
            for id in ids {
                if !s.jobs.contains_key(&id) {
                    s.errors.remove(&id);
                    tasks.push(enqueue(s, id, Action::Update));
                }
            }
            return Task::batch(tasks);
        }
        Msg::Job(id, action, ev) => match ev {
            JobEvent::Progress(f) => {
                if let Some(j) = s.jobs.get_mut(&id) {
                    j.progress = Some(f.clamp(0.0, 1.0));
                }
            }
            JobEvent::Done(result) => {
                s.jobs.remove(&id);
                let mut tasks = Vec::new();
                match result {
                    Ok(()) => {
                        if action != Action::Open {
                            let cat = s.cat.clone();
                            s.loading_installed = true;
                            tasks.push(Task::future(blocking(move || Msg::Installed(Box::new(load_installed(&cat))))));
                        }
                        // Fluid: what you just got opens by itself.
                        if action == Action::Install {
                            tasks.push(enqueue(s, id, Action::Open));
                        }
                    }
                    Err(e) => {
                        s.errors.insert(id, e);
                    }
                }
                tasks.push(pump(s));
                return Task::batch(tasks);
            }
        },
        Msg::Tick => s.tick = s.tick.wrapping_add(1),
        Msg::Win(w) => return kit::win_task(w),
        Msg::Ev(kit::WinEvent::Focus(f)) => s.focused = f,
        Msg::Ev(kit::WinEvent::Escape) => return kit::win_task(kit::Win::Escape),
        Msg::Shot(sh) => return crate::shot::save(sh),
    }
    Task::none()
}

/// Queues a job and starts whatever can start.
fn enqueue(s: &mut Apps, id: RowId, action: Action) -> Task<Msg> {
    if s.jobs.contains_key(&id) {
        return Task::none();
    }
    s.jobs.insert(id.clone(), Job { action, queued: true, progress: None });
    s.pending.push_back((id, action));
    pump(s)
}

/// Starts queued jobs: one at a time per source (apk and flatpak each lock their own
/// database), opening an app never waits.
fn pump(s: &mut Apps) -> Task<Msg> {
    let running =
        |s: &Apps, src: Source| s.jobs.iter().any(|(id, j)| id.0 == src && !j.queued && j.action != Action::Open);
    let mut tasks = Vec::new();
    let mut i = 0;
    while i < s.pending.len() {
        let (id, action) = s.pending[i].clone();
        if action != Action::Open && running(s, id.0) {
            i += 1;
            continue;
        }
        s.pending.remove(i);
        if let Some(j) = s.jobs.get_mut(&id) {
            j.queued = false;
        }
        let entry =
            s.lists.installed.iter().chain(&s.lists.updates).find(|r| r.id() == id).and_then(|r| r.entry.clone());
        tasks.push(spawn_job(id, action, entry));
    }
    Task::batch(tasks)
}

fn spawn_job(id: RowId, action: Action, entry: Option<Entry>) -> Task<Msg> {
    let (tx, rx) = mpsc::unbounded::<JobEvent>();
    let job_id = id.clone();
    std::thread::spawn(move || {
        let result = run_job(&job_id, action, entry, &tx);
        let _ = tx.unbounded_send(JobEvent::Done(result));
    });
    Task::run(rx, move |ev| Msg::Job(id.clone(), action, ev))
}

// ---------------------------------------------------------------- running things

fn run_job(
    id: &RowId,
    action: Action,
    entry: Option<Entry>,
    tx: &mpsc::UnboundedSender<JobEvent>,
) -> Result<(), String> {
    let (source, key) = (id.0, id.1.as_str());
    if action == Action::Open {
        return open_app(source, key, entry);
    }
    let cmd = match source {
        Source::Alpine => {
            if !apk::valid_name(key) {
                return Err(format!("\"{key}\" isn't a package name"));
            }
            // Through the root helper: no password, and it takes only package names.
            let verb = match action {
                Action::Remove => "del",
                Action::Update => "update",
                _ => "add",
            };
            trip::rootcmd::parse(&[verb.to_string(), key.to_string()])?;
            trip::rootcmd::command(&[verb, key])
        }
        Source::Flathub => {
            store::check_id(key)?;
            let verb = match action {
                Action::Remove => "uninstall",
                Action::Update => "update",
                _ => "install",
            };
            if action == Action::Install {
                ensure_remote()?;
            }
            let mut words = vec!["flatpak", verb, "--user", "-y", "--noninteractive"];
            if action == Action::Install {
                words.push("flathub");
            }
            words.push(key);
            command_of(&words)
        }
    };
    let mut flat = store::Progress::default();
    let mut on_line = |line: &str| match source {
        Source::Flathub => store::parse_progress(line, &mut flat).then(|| flat.fraction() as f32),
        Source::Alpine => parse_apk_step(line),
    };
    stream(cmd, tx, &mut on_line)
}

fn command_of(words: &[&str]) -> std::process::Command {
    let mut c = quiet::command(words[0]);
    c.args(&words[1..]);
    c
}

/// Makes sure the person's own Flathub remote exists (nothing needs root).
fn ensure_remote() -> Result<(), String> {
    let out = quiet::command("flatpak")
        .args(["remote-add", "--user", "--if-not-exists", "flathub", FLATHUB_REPO])
        .out_for(60)
        .map_err(|e| format!("can't run flatpak: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(last_line(&String::from_utf8_lossy(&out.stderr), "couldn't add Flathub"))
    }
}

fn last_line(text: &str, fallback: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(fallback)
        .trim_start_matches("error: ")
        .trim_start_matches("ERROR: ")
        .to_string()
}

/// Runs a command, handing each line it prints (both streams; flatpak redraws with `\r`)
/// to `on_line`, which may turn it into progress.
fn stream(
    mut cmd: std::process::Command,
    tx: &mpsc::UnboundedSender<JobEvent>,
    on_line: &mut dyn FnMut(&str) -> Option<f32>,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Read};
    let program = format!("{:?}", cmd.get_program()).trim_matches('"').to_string();
    let mut child = cmd.spawn().map_err(|e| format!("can't run {program}: {e}"))?;
    let (ltx, lrx) = std::sync::mpsc::channel::<String>();
    let streams: [Box<dyn Read + Send>; 2] =
        [Box::new(child.stdout.take().ok_or("no output")?), Box::new(child.stderr.take().ok_or("no output")?)];
    let readers: Vec<_> = streams
        .into_iter()
        .map(|stream| {
            let ltx = ltx.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                let mut chunk = Vec::new();
                while r.read_until(b'\r', &mut chunk).is_ok_and(|n| n > 0) {
                    for line in String::from_utf8_lossy(&chunk).split('\n') {
                        if ltx.send(line.trim_matches('\r').to_string()).is_err() {
                            return;
                        }
                    }
                    chunk.clear();
                }
            })
        })
        .collect();
    drop(ltx);
    let mut last = String::new();
    for line in lrx {
        if let Some(f) = on_line(&line) {
            let _ = tx.unbounded_send(JobEvent::Progress(f));
        } else if !line.trim().is_empty() {
            last = line;
        }
    }
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(last_line(&last, &format!("{program} failed"))) }
}

/// apk's "(2/5) Installing foo" as how far through it is.
fn parse_apk_step(line: &str) -> Option<f32> {
    let inner = line.trim().strip_prefix('(')?.split_once(')')?.0;
    let (a, b) = inner.split_once('/')?;
    let (a, b): (f32, f32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (a >= 1.0 && a <= b).then(|| (a - 0.5) / b)
}

/// Opens an installed app and waits for its window.
fn open_app(source: Source, key: &str, entry: Option<Entry>) -> Result<(), String> {
    let entry = match (entry, source) {
        (Some(e), _) => e,
        (None, Source::Flathub) => Entry {
            id: key.to_string(),
            name: key.rsplit('.').next().unwrap_or(key).to_string(),
            exec: format!("flatpak run {key}"),
        },
        (None, Source::Alpine) => trip::apps::of_packages(&[key.to_string()])
            .into_iter()
            .next()
            .or_else(|| trip::apps::find(key).ok())
            .or_else(|| apk::desktop_exec(key).map(|exec| Entry { id: key.into(), name: key.into(), exec }))
            .ok_or_else(|| format!("{key} has no window to open"))?,
    };
    trip::apps::open(&entry).map(|_| ())
}

// ---------------------------------------------------------------- finding apps

/// A name people know and where it comes from here.
struct Pick {
    keys: &'static [&'static str],
    name: &'static str,
    desc: &'static str,
    alpine: Option<&'static str>,
    flathub: Option<&'static str>,
    prefer_alpine: bool,
    curated: bool,
}

const fn pick(
    keys: &'static [&'static str],
    name: &'static str,
    desc: &'static str,
    alpine: Option<&'static str>,
    flathub: Option<&'static str>,
    prefer_alpine: bool,
    curated: bool,
) -> Pick {
    Pick { keys, name, desc, alpine, flathub, prefer_alpine, curated }
}

/// Aliases (names Alpine doesn't use) and the Discover list, in the order shown.
const PICKS: &[Pick] = &[
    pick(
        &["chromium"],
        "Chromium",
        "The open browser Chrome is built on",
        Some("chromium"),
        Some("org.chromium.Chromium"),
        true,
        true,
    ),
    pick(&["firefox"], "Firefox", "Private, fast browser", Some("firefox"), Some("org.mozilla.firefox"), true, true),
    pick(&["bitwarden"], "Bitwarden", "Password manager", None, Some("com.bitwarden.desktop"), false, true),
    pick(
        &["code", "vscode", "vs code", "visual studio code", "code-oss"],
        "Code",
        "Code editor, open-source VS Code",
        Some("code-oss"),
        Some("com.visualstudio.code"),
        true,
        true,
    ),
    pick(&["spotify"], "Spotify", "Music streaming", None, Some("com.spotify.Client"), false, true),
    pick(&["obsidian"], "Obsidian", "Notes in plain files", None, Some("md.obsidian.Obsidian"), false, true),
    pick(
        &["libreoffice", "office", "word", "excel"],
        "LibreOffice",
        "Documents, sheets and slides",
        Some("libreoffice"),
        Some("org.libreoffice.LibreOffice"),
        true,
        true,
    ),
    pick(&["gimp"], "GIMP", "Edit photos and images", Some("gimp"), Some("org.gimp.GIMP"), true, true),
    pick(&["vlc"], "VLC", "Plays any video or audio file", Some("vlc"), Some("org.videolan.VLC"), true, true),
    pick(&["telegram"], "Telegram", "Fast, private messaging", None, Some("org.telegram.desktop"), false, true),
    pick(
        &["chrome", "google chrome", "google-chrome"],
        "Google Chrome",
        "Runs as Chromium here, same browser",
        Some("chromium"),
        None,
        true,
        false,
    ),
    pick(&["discord"], "Discord", "Chat, voice and video", None, Some("com.discordapp.Discord"), false, false),
];

/// The pick a search names: its key exactly, or at least three letters of one.
fn resolve_alias(query: &str) -> Option<&'static Pick> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    PICKS
        .iter()
        .find(|p| p.keys.contains(&q.as_str()))
        .or_else(|| PICKS.iter().find(|p| q.len() >= 3 && p.keys.iter().any(|k| k.starts_with(q.as_str()))))
}

/// Which tools are there to ask. With neither, nothing can be verified and the first choice
/// is shown as it is.
struct Ctx<'a> {
    cat: &'a Catalog,
    have_apk: bool,
    verify_apk: bool,
}

impl Ctx<'_> {
    fn flathub_has(&self, id: &str) -> bool {
        self.cat.get(id).is_some() || self.cat.apps.is_empty()
    }
}

fn pick_rows(p: &Pick, ctx: &Ctx, all: bool) -> Vec<Row> {
    let order = if p.prefer_alpine { [Source::Alpine, Source::Flathub] } else { [Source::Flathub, Source::Alpine] };
    let mut out = Vec::new();
    for src in order {
        let row = match (src, p.alpine, p.flathub) {
            (Source::Alpine, Some(pkg), _) => {
                let found = if ctx.verify_apk { apk_lookup(pkg) } else { None };
                (found.is_some() || !ctx.have_apk || !ctx.verify_apk).then(|| {
                    let mut row = pkg_row(pkg, p.desc, ctx);
                    row.size = found.and_then(|f| f.size).map(apk::size_words).unwrap_or_else(dash);
                    row
                })
            }
            (Source::Flathub, _, Some(id)) => ctx.flathub_has(id).then(|| flathub_row(id, ctx)),
            _ => None,
        };
        if let Some(mut row) = row {
            row.name = p.name.to_string();
            row.desc = p.desc.to_string();
            out.push(row);
            if !all {
                break;
            }
        }
    }
    out
}

fn dash() -> String {
    "-".into()
}

fn apk_lookup(pkg: &str) -> Option<apk::Pkg> {
    if !apk::which("apk") {
        return None;
    }
    let out = quiet::command("apk").args(["search", "-e", "-v", "-d", pkg]).out_for(30).ok()?;
    let mut p = apk::parse_search(&String::from_utf8_lossy(&out.stdout)).into_iter().find(|p| p.name == pkg)?;
    apk::fill_size(&mut p);
    Some(p)
}

fn pkg_row(pkg: &str, desc: &str, _ctx: &Ctx) -> Row {
    Row {
        source: Source::Alpine,
        key: pkg.to_string(),
        name: title_case(pkg),
        desc: sentence(desc),
        size: dash(),
        icon: theme_icon(pkg).map_or(Icon::None, |p| icon_of(&p)),
        entry: None,
    }
}

fn flathub_row(id: &str, ctx: &Ctx) -> Row {
    let app = ctx.cat.get(id);
    Row {
        source: Source::Flathub,
        key: id.to_string(),
        name: app.map_or_else(|| id.rsplit('.').next().unwrap_or(id).to_string(), |a| a.name.clone()),
        desc: app.map(|a| sentence(&a.summary)).unwrap_or_default(),
        size: app.and_then(|a| a.size).map(store::size_words).unwrap_or_else(dash),
        icon: app
            .and_then(|a| ctx.cat.icon_path(a))
            .or_else(|| store::installed_icon(id))
            .or_else(|| theme_icon(id))
            .map_or(Icon::None, |p| icon_of(&p)),
        entry: None,
    }
}

fn title_case(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// First letter up, as a short line of text.
fn sentence(s: &str) -> String {
    title_case(s.trim().trim_end_matches('.'))
}

/// Fast Discover list without blocking on apk lookups: shows cards immediately at boot.
fn build_curated_fast(cat: &Catalog) -> Vec<Row> {
    let ctx = Ctx { cat, have_apk: apk::which("apk"), verify_apk: false };
    PICKS.iter().filter(|p| p.curated).flat_map(|p| pick_rows(p, &ctx, false)).collect()
}

/// The Discover list: the curated names, from whichever source has each (checked in parallel).
fn build_curated(cat: &Catalog) -> Vec<Row> {
    let ctx = Ctx { cat, have_apk: apk::which("apk"), verify_apk: true };
    let curated_picks: Vec<&Pick> = PICKS.iter().filter(|p| p.curated).collect();
    std::thread::scope(|s| {
        let handles: Vec<_> = curated_picks.iter().map(|p| s.spawn(|| pick_rows(p, &ctx, false))).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// The suffixes of packages that are parts of an app, not apps.
const PARTS: &[&str] = &[
    "-doc",
    "-dev",
    "-lang",
    "-openrc",
    "-common",
    "-libs",
    "-static",
    "-dbg",
    "-bash-completion",
    "-zsh-completion",
    "-fish-completion",
    "-systemd",
    "-pyc",
    "-icons",
    "-data",
    "-lang",
];

fn search_rows(query: &str, cat: &Catalog) -> Vec<Row> {
    let ctx = Ctx { cat, have_apk: apk::which("apk"), verify_apk: true };
    let q = query.trim();
    let pinned = resolve_alias(q).map(|p| pick_rows(p, &ctx, true)).unwrap_or_default();
    // Alpine: apps with a window, plus a package with exactly this name.
    let lower = q.to_lowercase();
    let mut alpine: Vec<Row> = Vec::new();
    if ctx.have_apk {
        let mut pkgs: Vec<apk::Pkg> = apk::search(q)
            .into_iter()
            .filter(|p| p.name == lower || (p.gui && !PARTS.iter().any(|s| p.name.ends_with(s))))
            .collect();
        pkgs.truncate(6);
        for mut p in pkgs {
            apk::fill_size(&mut p);
            let mut row = pkg_row(&p.name, &p.desc, &ctx);
            row.size = p.size.map(apk::size_words).unwrap_or_else(dash);
            alpine.push(row);
        }
    }
    let flat: Vec<Row> = cat.search(q, 8).into_iter().map(|a| flathub_row(&a.id, &ctx)).collect();
    merge_rows(q, pinned, alpine, flat, 14)
}

/// One list: the pinned (alias) rows first, a row named exactly like the search next, then
/// the two sources taking turns. Nothing appears twice.
fn merge_rows(query: &str, pinned: Vec<Row>, alpine: Vec<Row>, flat: Vec<Row>, limit: usize) -> Vec<Row> {
    let q = query.trim().to_lowercase();
    let mut seen = HashSet::new();
    let mut out: Vec<Row> = Vec::new();
    let (mut a, mut f) = (alpine.into_iter(), flat.into_iter());
    let mut turns = Vec::new();
    loop {
        let (x, y) = (a.next(), f.next());
        if x.is_none() && y.is_none() {
            break;
        }
        turns.extend(x);
        turns.extend(y);
    }
    let pinned_n = pinned.len();
    for r in pinned.into_iter().chain(turns) {
        if seen.insert(r.id()) {
            out.push(r);
        }
    }
    let exact = |r: &Row| r.name.to_lowercase() == q || r.key.to_lowercase() == q;
    let at = pinned_n.min(out.len());
    out[at..].sort_by_key(|r| !exact(r));
    out.truncate(limit);
    out
}

// ---------------------------------------------------------------- icons

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

fn icon_of(path: &Path) -> Icon {
    if path.extension().is_some_and(|e| e == "svg") {
        Icon::Svg(svg::Handle::from_path(path))
    } else {
        Icon::Raster(image::Handle::from_path(path))
    }
}

/// An icon by name from the installed icon themes (Papirus, then hicolor), or by absolute path.
fn theme_icon(name: &str) -> Option<PathBuf> {
    if name.starts_with('/') {
        return Path::new(name).exists().then(|| PathBuf::from(name));
    }
    let roots = [
        PathBuf::from("/usr/share/icons/Papirus"),
        PathBuf::from("/usr/share/icons/hicolor"),
        home().join(".local/share/icons/hicolor"),
    ];
    let sizes = ["scalable", "512x512", "256x256", "128x128", "96x96", "64x64", "48x48"];
    for root in &roots {
        for size in sizes {
            for ext in ["svg", "png"] {
                let p = root.join(size).join("apps").join(format!("{name}.{ext}"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    ["svg", "png", "xpm"]
        .iter()
        .map(|e| PathBuf::from(format!("/usr/share/pixmaps/{name}.{e}")))
        .find(|p| p.exists() && p.extension().is_some_and(|e| e != "xpm"))
}

/// A field of a .desktop file's main section.
fn desktop_field(text: &str, field: &str) -> Option<String> {
    let mut main = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
        } else if main
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == field
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

// ---------------------------------------------------------------- what's installed

fn boot(query: &str, fetched: Option<bool>) -> Boot {
    let cat = Arc::new(Catalog::load());
    let curated = build_curated_fast(&cat);
    let results = if query.trim().is_empty() { Vec::new() } else { search_rows(query, &cat) };
    Boot { cat, curated, results, fetched: fetched.unwrap_or(false) }
}

fn load_installed(cat: &Catalog) -> InstalledData {
    let pkgs: HashSet<String> =
        if apk::which("apk") { apk::installed_names().into_iter().collect() } else { HashSet::new() };
    let mut installed = alpine_installed();
    let flat_out = quiet::text(
        quiet::command("flatpak").args(["list", "--user", "--app", "--columns=application,name,version,size"]),
        std::time::Duration::from_secs(30),
    );
    let flats_installed = store::parse_installed(&flat_out);
    let flats: HashSet<String> = flats_installed.iter().map(|i| i.id.clone()).collect();
    let has_flats = !flats.is_empty();
    let ctx = Ctx { cat, have_apk: true, verify_apk: false };
    let flat_rows: Vec<Row> = flats_installed
        .iter()
        .map(|i| {
            let mut r = flathub_row(&i.id, &ctx);
            r.name = i.name.clone();
            if r.desc.is_empty() {
                r.desc = if i.version.is_empty() { "Flathub app".into() } else { format!("Version {}", i.version) };
            }
            r.size = if i.size.is_empty() { dash() } else { i.size.caps() };
            r
        })
        .collect();
    installed.extend(flat_rows);
    installed.sort_by_key(|r| r.name.to_lowercase());
    InstalledData { installed, pkgs, flats, has_flats }
}

fn load_updates(installed: &[Row], has_flats: bool) -> Vec<Row> {
    let (alpine_up, flat_up) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            parse_upgrades(&quiet::text(
                quiet::command("apk").args(["version", "-l", "<"]),
                std::time::Duration::from_secs(60),
            ))
            .into_iter()
            .collect::<HashSet<String>>()
        });
        let f = s.spawn(|| {
            if !has_flats || !trip::install::reachable() {
                return HashSet::new();
            }
            quiet::text(
                quiet::command("flatpak").args(["remote-ls", "--user", "--updates", "--app", "--columns=application"]),
                std::time::Duration::from_secs(60),
            )
            .lines()
            .map(|l| l.trim().to_string())
            .collect::<HashSet<String>>()
        });
        (a.join().unwrap_or_default(), f.join().unwrap_or_default())
    });
    installed
        .iter()
        .filter(|r| match r.source {
            Source::Alpine => alpine_up.contains(&r.key),
            Source::Flathub => flat_up.contains(&r.key),
        })
        .cloned()
        .collect()
}

/// Alpine apps with a launcher: the .desktop files in /usr/share/applications, each tied to
/// the package that owns it (apk answers for all of them in one call).
fn alpine_installed() -> Vec<Row> {
    let dir = Path::new("/usr/share/applications");
    let mut found: Vec<(PathBuf, Entry, String)> = Vec::new();
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = f.path();
        if let Some(entry) = trip::apps::parse(&path)
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            found.push((path, entry, text));
        }
    }
    if found.is_empty() {
        return Vec::new();
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let mut args = vec!["info".to_string(), "-W".to_string()];
    args.extend(found.iter().map(|(p, ..)| p.to_string_lossy().into_owned()));
    let owners = parse_owners(&quiet::text(quiet::command("apk").args(&args), std::time::Duration::from_secs(60)));
    let mut seen = HashSet::new();
    let mut rows: Vec<Row> = Vec::new();
    for (path, entry, text) in found {
        let Some(pkg) = owners.get(&*path.to_string_lossy()).cloned() else { continue };
        if !seen.insert(pkg.clone()) {
            continue;
        }
        let icon = desktop_field(&text, "Icon").and_then(|n| theme_icon(&n)).map_or(Icon::None, |p| icon_of(&p));
        rows.push(Row {
            source: Source::Alpine,
            key: pkg,
            name: entry.name.clone(),
            desc: desktop_field(&text, "Comment").map(|c| sentence(&c)).unwrap_or_else(|| "Installed app".into()),
            size: dash(),
            icon,
            entry: Some(entry),
        });
    }
    let mut args = vec!["info".to_string(), "-s".to_string()];
    args.extend(rows.iter().map(|r| r.key.clone()));
    let sizes = parse_sizes(&quiet::text(quiet::command("apk").args(&args), std::time::Duration::from_secs(60)));
    for r in &mut rows {
        if let Some(b) = sizes.get(&r.key) {
            r.size = apk::size_words(*b);
        }
    }
    rows
}

/// `apk info -W` lines ("/usr/share/applications/a.desktop is owned by a-1.0-r0") as path to package.
fn parse_owners(out: &str) -> HashMap<String, String> {
    out.lines()
        .filter_map(|l| {
            let (path, nv) = l.split_once(" is owned by ")?;
            Some((path.trim().to_string(), apk::split_name_version(nv.trim()).0))
        })
        .collect()
}

/// `apk info -s` for several packages: "name-1.0-r0 installed size:" then "12 MiB".
fn parse_sizes(out: &str) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    let mut lines = out.lines();
    while let Some(l) = lines.next() {
        if let Some(nv) = l.trim().strip_suffix("installed size:")
            && let Some(value) = lines.next()
            && let Some(bytes) = apk::parse_size(value)
        {
            map.insert(apk::split_name_version(nv.trim()).0, bytes);
        }
    }
    map
}

/// `apk version -l '<'` lines ("chromium-120-r0 < 121-r0") as package names.
fn parse_upgrades(out: &str) -> Vec<String> {
    out.lines()
        .filter(|l| l.contains(" < "))
        .filter_map(|l| l.split_whitespace().next())
        .map(|nv| apk::split_name_version(nv).0)
        .collect()
}

// ---------------------------------------------------------------- view

/// How the list lays out for a window `w` px wide.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Layout {
    cols: usize,
    /// SOURCE and SIZE columns.
    meta: bool,
    /// Keys show icons only.
    compact: bool,
    /// Characters of description that fit.
    chars: usize,
}

fn layout(w: f32) -> Layout {
    let cols = if w >= 1100.0 { 2 } else { 1 };
    let col_w = w / cols as f32;
    let meta = col_w >= 620.0;
    let compact = col_w < 480.0;
    let action = if compact { 56.0 } else { 136.0 };
    let avail = col_w - 75.0 - 32.0 - action - if meta { 170.0 } else { 0.0 };
    Layout { cols, meta, compact, chars: (avail / 7.4).max(8.0) as usize }
}

fn view(s: &Apps) -> El<'_, Msg> {
    let p = s.mode.palette();
    kit::frame("Apps", kit::Icon::Apps, app_content(s), Msg::Win, p)
}

fn app_content(s: &Apps) -> El<'_, Msg> {
    let p = s.mode.palette();
    iced::widget::responsive(move |size| {
        if kit::is_tiny(size) { kit::tiny(kit::Icon::Apps, "Apps", Msg::Win, p) } else { full_view(s) }
    })
    .into()
}

fn full_view(s: &Apps) -> El<'_, Msg> {
    let p = s.mode.palette();
    let body = iced::widget::responsive(move |size| {
        let lay = layout(size.width);
        kit::set_layout(lay.compact, false);
        let rows = shown(s);
        let list: El<'_, Msg> = if rows.is_empty() {
            let words = match (s.tab, s.query.trim().is_empty()) {
                (Tab::Installed, true) if s.loading_installed => "Checking installed apps…",
                (Tab::Installed, true) => "No installed apps",
                (Tab::Updates, true) if s.loading_updates => "Checking for updates…",
                (Tab::Updates, true) => "Everything is up to date",
                (_, true) if !s.status.is_empty() => "Searching…",
                _ => "Nothing matches",
            };
            container(kit::label(words, p)).padding(32).into()
        } else {
            let mut col = column![];
            for group in rows.chunks(lay.cols) {
                let mut r = row![];
                for one in group {
                    r = r.push(cell(s, one, lay, p));
                }
                if lay.cols == 2 && group.len() == 1 {
                    r = r.push(Space::new().width(Length::Fill));
                }
                col = col.push(r.height(74));
                col = col.push(kit::rule(p.line));
            }
            crate::kit::scroll(container(col).width(Length::Fill).padding(Padding { right: 12., ..Padding::ZERO }))
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };
        column![
            tabs(s, size.width, p),
            kit::rule(p.line),
            container(list).width(Length::Fill).height(Length::Fill),
            footer(s, p)
        ]
        .into()
    });
    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.panel)), ..Default::default() })
        .into()
}

/// The rows of the chosen tab, narrowed by the search on Installed and Updates.
fn shown(s: &Apps) -> Vec<&Row> {
    let q = s.query.trim().to_lowercase();
    fn narrow<'a>(rows: &'a [Row], q: &str) -> Vec<&'a Row> {
        rows.iter()
            .filter(|r| q.is_empty() || r.name.to_lowercase().contains(q) || r.desc.to_lowercase().contains(q))
            .collect()
    }
    match s.tab {
        Tab::Discover if q.is_empty() => s.curated.iter().collect(),
        Tab::Discover => s.results.iter().collect(),
        Tab::Installed => narrow(&s.lists.installed, &q),
        Tab::Updates => narrow(&s.lists.updates, &q),
    }
}

fn is_installed(s: &Apps, r: &Row) -> bool {
    match r.source {
        Source::Alpine => s.lists.pkgs.contains(&r.key),
        Source::Flathub => s.lists.flats.contains(&r.key),
    }
}

fn tabs<'a>(s: &'a Apps, width: f32, p: &'static Palette) -> El<'a, Msg> {
    let narrow = width < 960.;
    let tab = |t: Tab, name: String, accent: bool| {
        let on = s.tab == t;
        let bg = if on { p.selected() } else { Color::TRANSPARENT };
        let fg = if accent && !on {
            p.signal
        } else if on {
            p.text
        } else {
            p.muted
        };
        row![
            button(
                container(
                    text(name)
                        .font(if on { theme::label_bold() } else { theme::label_font() })
                        .size(crate::theme::T_LABEL)
                )
                .height(Length::Fill)
                .align_y(Alignment::Center)
            )
            .padding(Padding::from([
                0,
                if width < 360. {
                    5
                } else if narrow {
                    10
                } else {
                    18
                }
            ]))
            .height(Length::Fill)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if !on && matches!(status, button::Status::Hovered | button::Status::Pressed) {
                        Color { a: 0.05, ..p.text }
                    } else {
                        bg
                    },
                )),
                border: iced::border::rounded(theme::CONTROL_RADIUS),
                text_color: fg,
                ..Default::default()
            })
            .on_press(Msg::Tab(t)),
            Space::new().width(4),
        ]
    };

    let n_up = s.lists.updates.len();
    let find = row![
        kit::icon(kit::Icon::Search, 14.0, p.muted),
        text_input("Search apps", &s.query)
            .id(FIND)
            .on_input(Msg::Find)
            .font(theme::label_font())
            .size(crate::theme::T_LABEL)
            .padding(Padding::from([8, 1]))
            .style(move |_, status| kit::field_style(p, status)),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .padding(Padding::from([0, 14]))
    .height(Length::Fill);
    let tab_row = |extra: Vec<El<'a, Msg>>| {
        let mut r = row![
            tab(Tab::Discover, "Discover".into(), false),
            tab(Tab::Installed, "Installed".into(), false),
            tab(
                Tab::Updates,
                if width < 415. || n_up == 0 { "Updates".into() } else { format!("Updates {n_up}") },
                n_up > 0
            ),
            Space::new().width(Length::Fill),
        ];
        for e in extra {
            r = r.push(e);
        }
        r.height(46)
    };
    if narrow {
        column![tab_row(vec![]), kit::rule(p.line), container(find.width(Length::Fill)).height(40).width(Length::Fill)]
            .into()
    } else {
        tab_row(vec![kit::vrule(p.line), container(find.width(460)).height(Length::Fill).into()]).into()
    }
}

fn footer<'a>(s: &'a Apps, p: &'static Palette) -> El<'a, Msg> {
    let can_update = s.tab == Tab::Updates && !s.lists.updates.is_empty();
    if s.status.is_empty() && !can_update {
        return Space::new().into();
    }
    let mut r = row![
        container(
            text(crate::theme::shown(s.status.clone()))
                .font(theme::label_font())
                .size(crate::theme::T_LABEL)
                .color(p.muted)
        )
        .width(Length::Fill)
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if can_update {
        let busy = s.lists.updates.iter().any(|u| s.jobs.contains_key(&u.id()));
        r = r.push(kit::ikey(kit::Icon::Update, "Update all", Key::Signal, (!busy).then_some(Msg::UpdateAll), p));
    }
    column![kit::rule(p.line), container(r).padding(Padding::from([14, 20]))].into()
}

fn icon_tile<'a>(r: &Row, p: &'static Palette) -> El<'a, Msg> {
    let art: El<'a, Msg> = match &r.icon {
        Icon::Svg(h) => svg(h.clone()).width(44).height(44).into(),
        Icon::Raster(h) => image(h.clone()).width(44).height(44).into(),
        Icon::None => {
            let letter = r.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            container(text(letter).font(ui_bold()).size(22).color(p.text))
                .width(44)
                .height(44)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .style(move |_| container::Style { background: None, ..Default::default() })
                .into()
        }
    };
    row![
        container(art)
            .width(75)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(move |_| container::Style { ..Default::default() }),
    ]
    .into()
}

fn remove_button<'a>(s: &Apps, id: &RowId, p: &'static Palette) -> El<'a, Msg> {
    let sure = s.confirm.as_ref() == Some(id);
    let msg = if sure { Msg::Act(id.clone(), Action::Remove) } else { Msg::Confirm(id.clone()) };
    button(
        text(crate::theme::shown(if sure { "Confirm remove" } else { "Remove" }))
            .wrapping(text::Wrapping::None)
            .font(theme::label_font())
            .size(crate::theme::T_LABEL)
            .color(if sure { p.danger } else { p.muted }),
    )
    .padding(Padding::from([4, 6]))
    .style(move |_, status| button::Style {
        background: matches!(status, button::Status::Hovered | button::Status::Pressed)
            .then_some(Background::Color(Color { a: 0.05, ..p.text })),
        border: iced::border::rounded(theme::CONTROL_RADIUS),
        ..Default::default()
    })
    .on_press(msg)
    .into()
}

fn cell<'a>(s: &'a Apps, r: &'a Row, lay: Layout, p: &'static Palette) -> El<'a, Msg> {
    let id = r.id();
    let shown_line = match s.errors.get(&id) {
        Some(e) => (kit::ellipsize(e, lay.chars), p.signal),
        None if !lay.meta => {
            // Identically named packages can come from different stores.
            let source = r.source.word();
            let detail = if r.desc.is_empty() || lay.chars < 18 {
                source.to_string()
            } else {
                format!("{source} · {}", r.desc)
            };
            (kit::ellipsize(&detail, lay.chars), p.muted)
        }
        None => (kit::ellipsize(&r.desc, lay.chars), p.muted),
    };
    let line: El<'a, Msg> = text(crate::theme::shown(shown_line.0))
        .font(theme::label_font())
        .size(crate::theme::T_LABEL)
        .color(shown_line.1)
        .wrapping(text::Wrapping::None)
        .into();
    let name = text(kit::ellipsize(&r.name, (lay.chars * 6 / 5).max(8)))
        .font(ui_bold())
        .size(crate::theme::T_H3)
        .color(p.text)
        .wrapping(text::Wrapping::None);
    let removable = s.tab == Tab::Installed && !s.jobs.contains_key(&id);
    let mut r_row = row![
        icon_tile(r, p),
        column![container(name).clip(true), container(line).clip(true)]
            .spacing(4)
            .width(Length::Fill)
            .padding(Padding::from([0, if lay.compact { 10 } else { 16 }])),
    ];
    if lay.meta {
        let source =
            text(r.source.word()).font(theme::label_font()).size(crate::theme::T_LABEL).color(p.muted).width(90);
        let size = column![
            text(crate::theme::shown(r.size.clone()))
                .font(theme::label_font())
                .size(crate::theme::T_LABEL)
                .color(p.muted)
        ]
        .spacing(6)
        .width(80);
        r_row = r_row.push(source).push(size);
    }
    let mut act = column![action_key(s, r, p)].spacing(4).align_x(Alignment::Center);
    if removable {
        act = act.push(remove_button(s, &id, p));
    }
    let width =
        if lay.compact && !removable && !s.jobs.contains_key(&id) { Length::Shrink } else { Length::Fixed(120.0) };
    r_row
        .push(container(act).width(width).padding(Padding { right: 16.0, ..Padding::ZERO }))
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

/// The key at the end of a row: GET, OPEN, UPDATE, or a bar while the job runs.
fn action_key<'a>(s: &'a Apps, r: &Row, p: &'static Palette) -> El<'a, Msg> {
    let id = r.id();
    if let Some(job) = s.jobs.get(&id) {
        return progress_key(job, s.tick, p);
    }
    let updating = s.tab == Tab::Updates;
    let key = if updating {
        kit::ikey(kit::Icon::Update, "Update", Key::Signal, Some(Msg::Act(id, Action::Update)), p)
    } else if is_installed(s, r) {
        kit::ikey(kit::Icon::Forward, "Open", Key::Solid, Some(Msg::Act(id, Action::Open)), p)
    } else {
        kit::ikey(kit::Icon::Download, "Get", Key::Ghost, Some(Msg::Act(id, Action::Install)), p)
    };
    if kit::compact() { key } else { container(key).width(Length::Fill).into() }
}

/// Job status with a determinate or animated progress line.
fn progress_key<'a>(job: &Job, tick: u32, p: &'static Palette) -> El<'a, Msg> {
    let label = match (job.queued, job.progress) {
        (true, _) => "Waiting".to_string(),
        (false, Some(f)) => format!("{} {}%", job.action.word(), (f * 100.0).round() as u32),
        (false, None) => job.action.word().to_string(),
    };
    let bar = |fill: u16, rest: u16, offset: u16| -> El<'a, Msg> {
        row![
            Space::new().width(Length::FillPortion(offset)).height(Length::Fill),
            container(Space::new().height(Length::Fill))
                .width(Length::FillPortion(fill.max(1)))
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.signal)),
                    ..Default::default()
                }),
            Space::new().width(Length::FillPortion(rest)).height(Length::Fill),
        ]
        .into()
    };
    let inside: El<'a, Msg> = match (job.queued, job.progress) {
        (true, _) => Space::new().into(),
        (false, Some(f)) => {
            let done = (f * 100.0).round() as u16;
            bar(done, 100 - done.min(100), 0)
        }
        (false, None) => {
            let at = ((tick % 28) * 4) as u16;
            let at = at.min(70);
            let offset = if (tick / 28).is_multiple_of(2) { at } else { 70 - at };
            bar(30, 70 - offset, offset)
        }
    };
    let text_el = container(
        text(crate::theme::shown(label))
            .font(theme::label_bold())
            .size(crate::theme::T_LABEL)
            .color(p.text)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(24)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .clip(true);
    let track = container(inside)
        .height(2)
        .width(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.line)), ..Default::default() });
    column![text_el, track].width(Length::Fill).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(source: Source, key: &str, name: &str) -> Row {
        Row {
            source,
            key: key.into(),
            name: name.into(),
            desc: String::new(),
            size: dash(),
            icon: Icon::None,
            entry: None,
        }
    }

    #[test]
    fn layout_follows_width() {
        let wide = layout(1400.0);
        assert_eq!((wide.cols, wide.meta, wide.compact), (2, true, false));
        let mid = layout(800.0);
        assert_eq!((mid.cols, mid.meta), (1, true));
        let tiny = layout(400.0);
        assert_eq!((tiny.cols, tiny.meta, tiny.compact), (1, false, true));
        assert!(tiny.chars >= 8);
    }

    #[test]
    fn aliases_resolve() {
        let p = resolve_alias("Google Chrome").unwrap();
        assert_eq!(p.alpine, Some("chromium"));
        assert_eq!(p.desc, "Runs as Chromium here, same browser");
        assert_eq!(resolve_alias("chrome").unwrap().alpine, Some("chromium"));
        assert_eq!(resolve_alias("bitwarden").unwrap().flathub, Some("com.bitwarden.desktop"));
        assert_eq!(resolve_alias("bitwarden").unwrap().alpine, None);
        assert_eq!(resolve_alias("VS Code").unwrap().flathub, Some("com.visualstudio.code"));
        assert_eq!(resolve_alias("vscode").unwrap().alpine, Some("code-oss"));
        assert_eq!(resolve_alias("spotify").unwrap().flathub, Some("com.spotify.Client"));
        assert_eq!(resolve_alias("obsidian").unwrap().flathub, Some("md.obsidian.Obsidian"));
        assert_eq!(resolve_alias("discord").unwrap().flathub, Some("com.discordapp.Discord"));
        assert_eq!(resolve_alias("bitw").unwrap().name, "Bitwarden");
        assert!(resolve_alias("zz").is_none());
        assert!(resolve_alias("").is_none());
    }

    #[test]
    fn every_pick_id_is_valid() {
        for p in PICKS {
            if let Some(id) = p.flathub {
                assert!(store::check_id(id).is_ok(), "{id}");
            }
            if let Some(n) = p.alpine {
                assert!(apk::valid_name(n), "{n}");
            }
        }
        assert_eq!(PICKS.iter().filter(|p| p.curated).count(), 10);
    }

    #[test]
    fn apk_steps_become_progress() {
        assert_eq!(parse_apk_step("(2/4) Installing foo (1.0-r0)"), Some(0.375));
        assert_eq!(parse_apk_step("(1/1) Installing bar"), Some(0.5));
        assert_eq!(parse_apk_step("OK: 12 MiB in 30 packages"), None);
        assert_eq!(parse_apk_step("fetch https://x/y.apk"), None);
        assert_eq!(parse_apk_step("(0/3) nonsense"), None);
    }

    #[test]
    fn flatpak_lines_become_progress() {
        let mut p = store::Progress::default();
        assert!(store::parse_progress("Installing 2/3…  ██████ 50%", &mut p));
        assert!((p.fraction() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn merges_rows_without_repeats() {
        let a = vec![row(Source::Alpine, "gimp", "Gimp"), row(Source::Alpine, "gimp-doc", "Gimp doc")];
        let f = vec![row(Source::Flathub, "org.gimp.GIMP", "GIMP"), row(Source::Flathub, "x.y", "Y")];
        let pinned = vec![row(Source::Alpine, "gimp", "GIMP")];
        let out = merge_rows("zzz", pinned, a, f, 10);
        let keys: Vec<&str> = out.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["gimp", "org.gimp.GIMP", "gimp-doc", "x.y"]);
        let out = merge_rows("zzz", vec![], vec![], vec![], 10);
        assert!(out.is_empty());
    }

    #[test]
    fn exact_name_comes_first_and_pinned_stays_on_top() {
        let a = vec![row(Source::Alpine, "vim-doc", "Vim doc"), row(Source::Alpine, "vim", "Vim")];
        let out = merge_rows("vim", vec![], a, vec![], 10);
        assert_eq!(out[0].key, "vim");
        let pinned = vec![row(Source::Flathub, "a.b", "Code")];
        let out = merge_rows("vim", pinned, vec![row(Source::Alpine, "vim", "Vim")], vec![], 10);
        assert_eq!(out[0].key, "a.b");
        let out =
            merge_rows("a", vec![], vec![row(Source::Alpine, "a1", "A1"), row(Source::Alpine, "a2", "A2")], vec![], 1);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn apk_output_parses() {
        let owners = parse_owners(
            "/usr/share/applications/chromium.desktop is owned by chromium-120.0-r0\n/usr/share/applications/x.desktop is owned by py3-foo-1.0-r2\n",
        );
        assert_eq!(owners["/usr/share/applications/chromium.desktop"], "chromium");
        assert_eq!(owners["/usr/share/applications/x.desktop"], "py3-foo");
        let sizes =
            parse_sizes("chromium-120.0-r0 installed size:\n108 MiB\n\nfirefox-128-r0 installed size:\n84 MiB\n\n");
        assert_eq!(sizes["chromium"], 108 * 1048576);
        assert_eq!(sizes["firefox"], 84 * 1048576);
        let up = parse_upgrades(
            "Installed:                                Available:\nchromium-120.0-r0                       < 121.0-r0\nfoo-1.0-r0 = 1.0-r0\n",
        );
        assert_eq!(up, ["chromium"]);
    }

    #[test]
    fn desktop_fields_come_from_the_main_section() {
        let t = "[Desktop Entry]\nName=Chromium\nIcon=chromium\n[Desktop Action new]\nIcon=other\n";
        assert_eq!(desktop_field(t, "Icon").as_deref(), Some("chromium"));
        assert_eq!(desktop_field(t, "Comment"), None);
    }

    #[test]
    fn words_are_tidied() {
        assert_eq!(sentence("web browser."), "Web browser");
        assert_eq!(title_case("gimp"), "Gimp");
    }

    #[test]
    fn curated_fast_populates_without_subprocess_waits() {
        let cat = Catalog::default();
        let rows = build_curated_fast(&cat);
        assert_eq!(rows.len(), PICKS.iter().filter(|p| p.curated).count());
    }
}
