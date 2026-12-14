//! 08 AI and models: what answers now (with a light for whether it works), then two tabs: LOCAL
//! models (download, use, delete) and CLOUD providers (key, test, use, and a searchable list of
//! the provider's models), then web search.

use super::ui::{self, Dl, work};
use crate::kit::{self, El, Icon, Key};
use crate::picker;
use crate::theme::Palette;
use iced::widget::{column, row, text};
use iced::{Alignment, Length, Task};
use trip::models::{self, LocalModel};
use trip::providers::{self, PROVIDERS, Provider, RemoteModel};
use trip::{model, web};

const SEARCH: [(&str, &str); 4] =
    [("", "DuckDuckGo"), ("brave", "Brave"), ("searxng", "SearXNG"), ("tavily", "Tavily")];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tab {
    #[default]
    Local,
    Cloud,
}

/// The cloud model answering now (never carries the key).
#[derive(Clone, Debug, PartialEq)]
pub struct InUse {
    pub url: String,
    pub provider: String,
    pub model: String,
    pub context: usize,
    /// How the last test or answer went: `None` unknown, `Some(None)` worked, `Some(Some(why))` failed.
    pub status: Option<Option<String>>,
}

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub label: (String, bool),
    pub models: Vec<LocalModel>,
    pub error: Option<String>,
    pub connected: Vec<String>,
    pub in_use: Option<InUse>,
    /// `.gguf` files found on USB sticks and in Downloads.
    pub found: Vec<String>,
}

#[derive(Default)]
pub struct State {
    data: Data,
    loaded: bool,
    dl: Option<Dl>,
    /// Path typed into the import field.
    import_path: String,
    busy: bool,
    msg: String,
    tab: Tab,
    /// The person (or the saved choice) has settled the tab; the first load must not override it.
    tab_set: bool,
    // cloud
    pick: Option<usize>,
    key: String,
    url: String,
    testing: bool,
    /// The model a successful test found.
    tested: Option<String>,
    search: web::SearchConfig,
    /// Key fields show their text (secure when false).
    reveal: bool,
    /// The picked provider's models, and the search over them.
    models: Vec<RemoteModel>,
    listing: bool,
    query: String,
}

/// Which field a paste goes to.
#[derive(Clone, Copy, Debug)]
pub enum Slot {
    Key,
    Url,
    Search,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    Use(String),
    Download(String),
    ImportPath(String),
    /// Copies a `.gguf` (from a USB stick or anywhere) into the models folder.
    Import(String),
    Cancel,
    Delete(String),
    Finished(Result<(), String>),
    Done(String),
    Tab(usize),
    Provider(usize),
    Key(String),
    Url(String),
    Test,
    Tested(Result<(String, Vec<RemoteModel>), String>),
    Listed(String, Result<Vec<RemoteModel>, String>),
    Refresh,
    Query(String),
    /// A sort or filter key in the model list.
    Pref(picker::Pref),
    /// Makes this model of the picked provider the one in use.
    UseModel(String),
    /// Turns a connected provider's saved key on (its last model).
    UseSaved,
    UseCloud,
    UseLocal,
    Search(usize),
    SearchKey(String),
    SaveSearch,
    /// Reads the clipboard into a field.
    Paste(Slot),
    Pasted(Slot, Option<String>),
    Reveal,
}

impl State {
    pub fn busy(&self) -> bool {
        self.dl.is_some()
    }
}

fn tab_file() -> std::path::PathBuf {
    trip::paths::config_dir().join("ai-tab")
}

fn remembered_tab() -> Option<Tab> {
    match std::fs::read_to_string(tab_file()).ok()?.trim() {
        "local" => Some(Tab::Local),
        "cloud" => Some(Tab::Cloud),
        _ => None,
    }
}

fn remember_tab(t: Tab) {
    let file = tab_file();
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(file, if t == Tab::Cloud { "cloud" } else { "local" });
}

fn load() -> Data {
    let (models, error) = match models::list() {
        Ok(m) => (m, None),
        Err(e) => (Vec::new(), Some(ui::one_line(&format!("{e:#}")))),
    };
    let endpoint = model::endpoint();
    let in_use = endpoint.as_ref().map(|e| InUse {
        url: e.url.clone(),
        provider: providers::for_url(&e.url).name.split(" (").next().unwrap_or("").to_string(),
        model: e.model.clone(),
        context: e.tokens(),
        status: model::last_status(e),
    });
    let connected = providers::saved().into_iter().map(|s| s.url).chain(endpoint.map(|e| e.url)).collect();
    models::forget_label();
    let found = models::find_importable().iter().map(|p| p.display().to_string()).collect();
    Data { label: models::model_label(), models, error, connected, in_use, found }
}

pub fn open() -> Task<Msg> {
    work(load).map(Msg::Loaded)
}

fn tier(s: &State, id: &str) -> Option<hwdetect::Tier> {
    s.data.models.iter().find(|m| m.tier.id == id).map(|m| m.tier.clone())
}

fn failed(e: &anyhow::Error) -> String {
    ui::one_line(&format!("{e:#}"))
}

fn endpoint_for(
    p: &Provider,
    key: &str,
    url: &str,
    model: &str,
    m: Option<&providers::RemoteModel>,
) -> model::Endpoint {
    let url = if p.url.is_empty() { url.trim().trim_end_matches('/') } else { p.url };
    let mut e = model::Endpoint {
        url: url.to_string(),
        model: model.to_string(),
        key: key.trim().to_string(),
        ..Default::default()
    };
    if let Some(m) = m {
        m.apply(&mut e);
    }
    e
}

/// The address the picked provider is reached at (the typed one for "your own server").
fn pick_url(s: &State) -> Option<String> {
    let p = &PROVIDERS[s.pick?];
    let url = if p.url.is_empty() { s.url.trim().trim_end_matches('/').to_string() } else { p.url.to_string() };
    (!url.is_empty()).then_some(url)
}

fn connected(s: &State, url: &str) -> bool {
    s.data.connected.iter().any(|u| u == url)
}

/// A model as the picker knows it (`None` when the list isn't loaded).
fn model_of<'a>(s: &'a State, id: &str) -> Option<&'a providers::RemoteModel> {
    s.models.iter().find(|m| m.id == id)
}

fn list_task(url: String, fresh: bool) -> Task<Msg> {
    let u = url.clone();
    picker::work(move || picker::load(u, fresh)).map(move |r| Msg::Listed(url.clone(), r))
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            if s.search == web::SearchConfig::default() {
                s.search = web::load_config();
            }
            s.data = d;
            s.loaded = true;
            s.busy = false;
            let mut tasks = Vec::new();
            if !s.tab_set {
                s.tab_set = true;
                s.tab = remembered_tab().unwrap_or(if s.data.label.1 { Tab::Local } else { Tab::Cloud });
            }
            // Open ready to switch: the provider in use is picked and its models listed.
            if s.pick.is_none()
                && let Some(u) = s.data.in_use.clone()
                && let Some(i) = PROVIDERS.iter().position(|p| p.id == providers::for_url(&u.url).id)
            {
                tasks.push(update(s, Msg::Provider(i)));
                if PROVIDERS[i].url.is_empty() {
                    s.url = u.url;
                }
            }
            Task::batch(tasks)
        }
        Msg::Tab(i) => {
            s.tab = if i == 1 { Tab::Cloud } else { Tab::Local };
            remember_tab(s.tab);
            Task::none()
        }
        Msg::Use(id) => {
            let Some(t) = tier(s, &id) else { return Task::none() };
            s.busy = true;
            s.msg = "switching: loading the model".into();
            work(move || match models::activate(&t).and_then(|()| model::set_endpoint(None)) {
                Ok(()) => format!("now using {}", t.model),
                Err(e) => failed(&e),
            })
            .map(Msg::Done)
        }
        Msg::Download(id) => {
            let Some(t) = tier(s, &id) else { return Task::none() };
            if s.dl.is_some() {
                return Task::none();
            }
            let (dl, task) = Dl::start(&id, move |cancel, on| models::download(&t, cancel, on));
            s.dl = Some(dl);
            s.msg.clear();
            task.map(Msg::Finished)
        }
        Msg::ImportPath(p) => {
            s.import_path = p;
            Task::none()
        }
        Msg::Import(path) => {
            let path = path.trim().trim_matches('\'').to_string();
            if s.dl.is_some() || path.is_empty() {
                return Task::none();
            }
            let (dl, task) = Dl::start("import", move |cancel, on| {
                models::import(std::path::Path::new(&path), cancel, on).map(|_| ())
            });
            s.dl = Some(dl);
            s.msg.clear();
            task.map(Msg::Finished)
        }
        Msg::Cancel => {
            if let Some(d) = &s.dl {
                d.stop();
            }
            Task::none()
        }
        Msg::Delete(id) => {
            let Some(t) = tier(s, &id) else { return Task::none() };
            s.busy = true;
            work(move || match models::delete(&t) {
                Ok(()) => format!("deleted {}", t.model),
                Err(e) => failed(&e),
            })
            .map(Msg::Done)
        }
        Msg::Finished(r) => {
            let imported = s.dl.as_ref().is_some_and(|d| d.id == "import");
            s.dl = None;
            s.msg = match r {
                Ok(()) if imported => {
                    s.import_path.clear();
                    "imported · press use to switch to it".into()
                }
                Ok(()) => "downloaded · press use to switch to it".into(),
                Err(e) => e,
            };
            open()
        }
        Msg::Done(t) => {
            s.msg = t;
            open()
        }
        Msg::Provider(i) => {
            s.pick = Some(i);
            s.tested = None;
            s.models.clear();
            s.query.clear();
            s.msg.clear();
            s.url.clear();
            let p = &PROVIDERS[i];
            let saved = if p.url.is_empty() {
                // Your own server: the saved one, when there is one.
                providers::saved().into_iter().find(|k| providers::for_url(&k.url).id == "own")
            } else {
                providers::saved_for(p.url)
            };
            s.key = saved.as_ref().map(|k| k.key.clone()).unwrap_or_default();
            if p.url.is_empty()
                && let Some(k) = &saved
            {
                s.url = k.url.clone();
            }
            match pick_url(s).filter(|u| connected(s, u)) {
                Some(url) => {
                    s.listing = true;
                    list_task(url, false)
                }
                None => Task::none(),
            }
        }
        Msg::Listed(url, r) => {
            // An answer for a provider that is no longer the picked one is stale.
            if pick_url(s).as_deref() != Some(url.as_str()) {
                return Task::none();
            }
            s.listing = false;
            match r {
                Ok(m) => s.models = m,
                Err(e) => {
                    s.models.clear();
                    s.msg = ui::one_line(&e);
                }
            }
            Task::none()
        }
        Msg::Refresh => {
            let Some(url) = pick_url(s) else { return Task::none() };
            s.listing = true;
            list_task(url, true)
        }
        Msg::Query(q) => {
            s.query = q;
            Task::none()
        }
        Msg::Pref(pref) => {
            picker::apply(pref);
            Task::none()
        }
        Msg::Paste(slot) => iced::clipboard::read().map(move |t| Msg::Pasted(slot, t)),
        Msg::Pasted(slot, text) => {
            // Text copied from a browser often carries a newline or spaces at its ends.
            let Some(t) = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) else {
                s.msg = "nothing to paste".into();
                return Task::none();
            };
            s.msg.clear();
            update(
                s,
                match slot {
                    Slot::Key => Msg::Key(t),
                    Slot::Url => Msg::Url(t),
                    Slot::Search => Msg::SearchKey(t),
                },
            )
        }
        Msg::Reveal => {
            s.reveal = !s.reveal;
            Task::none()
        }
        Msg::Key(k) => {
            let k = k.trim().to_string();
            s.key = k;
            s.tested = None;
            Task::none()
        }
        Msg::Url(u) => {
            s.url = u.trim().to_string();
            s.tested = None;
            Task::none()
        }
        Msg::Test => {
            let Some(i) = s.pick else { return Task::none() };
            let (p, key, url) = (&PROVIDERS[i], s.key.clone(), s.url.clone());
            s.testing = true;
            s.msg = "testing the key".into();
            work(move || {
                providers::validate_key(p, &key)?;
                let probe = endpoint_for(p, &key, &url, "", None);
                let models = providers::list_models(&probe).map_err(|e| failed(&e))?;
                let at = providers::default_model(p, &models).ok_or("that account lists no chat models")?;
                let e = endpoint_for(p, &key, &url, &models[at].id, Some(&models[at]));
                model::test_endpoint(&e).map_err(|e| failed(&e))?;
                Ok((models[at].id.clone(), models))
            })
            .map(Msg::Tested)
        }
        Msg::Tested(r) => {
            s.testing = false;
            match r {
                Ok((model, models)) => {
                    s.msg = format!("key works · {} models", models.len());
                    s.tested = Some(model);
                    s.models = models;
                }
                Err(e) => {
                    s.msg = e;
                    s.tested = None;
                }
            }
            Task::none()
        }
        Msg::UseCloud => match s.tested.clone() {
            Some(model) => update(s, Msg::UseModel(model)),
            None => Task::none(),
        },
        Msg::UseSaved => {
            let Some(i) = s.pick else { return Task::none() };
            let Some(url) = pick_url(s) else { return Task::none() };
            let saved = providers::saved_for(&url).map(|k| k.model).filter(|m| !m.is_empty());
            let by_default = providers::default_model(&PROVIDERS[i], &s.models).map(|at| s.models[at].id.clone());
            match saved.or(by_default) {
                Some(id) => update(s, Msg::UseModel(id)),
                None => {
                    s.msg = "pick a model from the list below".into();
                    Task::none()
                }
            }
        }
        Msg::UseModel(id) => {
            let Some(i) = s.pick else { return Task::none() };
            let e = endpoint_for(&PROVIDERS[i], &s.key, &s.url, &id, model_of(s, &id));
            s.busy = true;
            s.msg = format!("switching to {id}");
            work(move || {
                if let Err(err) = model::set_endpoint(Some(&e)).and_then(|()| providers::save(&e).map_err(Into::into)) {
                    return failed(&err);
                }
                // A light request, so the light says whether this model works for this key.
                match model::test_endpoint(&e) {
                    Ok(()) => format!("now using {}", e.model),
                    Err(err) => format!("using {} but it didn't answer: {}", e.model, failed(&err)),
                }
            })
            .map(Msg::Done)
        }
        Msg::UseLocal => {
            s.busy = true;
            work(|| match model::set_endpoint(None) {
                Ok(()) => "back to the model on this computer".to_string(),
                Err(e) => failed(&e),
            })
            .map(Msg::Done)
        }
        Msg::Search(i) => {
            s.search.provider = SEARCH[i].0.to_string();
            let _ = web::save_config(&s.search);
            Task::none()
        }
        Msg::SearchKey(k) => {
            let k = k.trim().to_string();
            if s.search.provider == "searxng" {
                s.search.url = k;
            } else {
                s.search.key = k;
            }
            Task::none()
        }
        Msg::SaveSearch => {
            s.msg = match web::save_config(&s.search) {
                Ok(()) => "search saved".into(),
                Err(e) => format!("couldn't save: {e}"),
            };
            Task::none()
        }
    }
}

fn local_table<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let lines: Vec<El<'a, Msg>> = s
        .data
        .models
        .iter()
        .map(|m| {
            let id = m.tier.id.clone();
            let title = if m.recommended { format!("{} · recommended", m.tier.model) } else { m.tier.model.clone() };
            let sub = if m.tier.about.is_empty() { m.needs() } else { m.tier.about.clone() };
            let downloading = s.dl.as_ref().filter(|d| d.id == id);
            let state: El<'a, Msg> = match downloading {
                Some(d) => ui::progress(d, p),
                None => ui::status(
                    m.active,
                    if m.active {
                        "in use"
                    } else if m.installed {
                        "ready"
                    } else if m.partial.is_some() {
                        "partial"
                    } else {
                        "not downloaded"
                    },
                    p,
                ),
            };
            let fit = row![
                kit::led(if m.fits { p.spark } else { p.signal }, 8.0),
                kit::mono(if m.fits { "FITS" } else { "TOO BIG" }, crate::theme::T_LABEL, p.muted)
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            let mut keys: Vec<El<'a, Msg>> = Vec::new();
            let idle = !s.busy && s.dl.is_none();
            if downloading.is_some() {
                keys.push(kit::ikey(Icon::Stop, "Pause", Key::Ghost, Some(Msg::Cancel), p));
            } else if m.installed {
                if !m.active {
                    keys.push(kit::ikey(Icon::Check, "Use", Key::Solid, idle.then(|| Msg::Use(id.clone())), p));
                }
                keys.push(kit::ikey(Icon::Trash, "Delete", Key::Ghost, idle.then(|| Msg::Delete(id.clone())), p));
            } else {
                keys.push(kit::ikey(
                    Icon::Download,
                    if m.partial.is_some() { "Resume" } else { "Download" },
                    Key::Ghost,
                    idle.then(|| Msg::Download(id.clone())),
                    p,
                ));
                if m.partial.is_some() {
                    keys.push(kit::ikey(Icon::Trash, "Delete", Key::Ghost, idle.then(|| Msg::Delete(id.clone())), p));
                }
            }
            let keys = row(keys).spacing(8);
            if kit::stacked() {
                column![
                    ui::name(&title, &sub, p),
                    row![ui::muted(ui::human(m.tier.size_bytes), p), fit].spacing(14),
                    state,
                    keys
                ]
                .spacing(8)
                .into()
            } else {
                ui::line(vec![
                    ui::cell(ui::name(&title, &sub, p), Length::Fill),
                    ui::cell(ui::muted(ui::human(m.tier.size_bytes), p), 70),
                    ui::cell(fit, 80),
                    ui::cell(state, 260),
                    keys.into(),
                ])
            }
        })
        .collect();
    if lines.is_empty() {
        let why = s
            .data
            .error
            .clone()
            .unwrap_or_else(|| if s.loaded { "no models listed".into() } else { "reading...".into() });
        return ui::muted(why, p);
    }
    let mut c = column![ui::table(lines, p)].spacing(10);
    if s.dl.is_some() {
        c = c.push(ui::muted("a download is running: pause it to switch or delete models (it resumes later)", p));
    }
    let idle = !s.busy && s.dl.is_none();
    let importing = s.dl.as_ref().filter(|d| d.id == "import");
    c = c.push(ui::muted("Import a .gguf from a USB stick or a file", p));
    c = c.push(ui::wrap_row(vec![
        ui::field(
            "/media/usb/model.gguf",
            &s.import_path,
            false,
            Msg::ImportPath,
            Some(Msg::Import(s.import_path.clone())),
            p,
        ),
        kit::ikey(
            Icon::Download,
            "Import",
            Key::Ghost,
            (idle && !s.import_path.trim().is_empty()).then(|| Msg::Import(s.import_path.clone())),
            p,
        ),
    ]));
    if let Some(d) = importing {
        c = c.push(
            row![ui::progress(d, p), kit::ikey(Icon::Stop, "Cancel", Key::Ghost, Some(Msg::Cancel), p)].spacing(10),
        );
    }
    for f in &s.data.found {
        c = c.push(
            row![
                ui::muted(f.clone(), p),
                kit::ikey(Icon::Download, "Import", Key::Ghost, idle.then(|| Msg::Import(f.clone())), p)
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
    }
    c.into()
}

fn cloud<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let using_id = s.data.in_use.as_ref().map(|u| providers::for_url(&u.url).id);
    let lines: Vec<El<'a, Msg>> = PROVIDERS
        .iter()
        .enumerate()
        .map(|(i, pr)| {
            let on = if pr.url.is_empty() {
                s.data.connected.iter().any(|u| providers::for_url(u).id == "own")
            } else {
                connected(s, pr.url)
            };
            let using = using_id == Some(pr.id);
            let chosen = s.pick == Some(i);
            let open = kit::ikey(
                Icon::Forward,
                if chosen {
                    "Chosen"
                } else if on {
                    "Models"
                } else {
                    "Connect"
                },
                if chosen { Key::Solid } else { Key::Ghost },
                Some(Msg::Provider(i)),
                p,
            );
            let state = ui::status(
                using,
                if using {
                    "in use"
                } else if on {
                    "connected"
                } else {
                    "no key"
                },
                p,
            );
            if kit::stacked() {
                column![
                    row![picker::provider_mark(pr.id, 23., p), ui::name(pr.name, pr.about, p)]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    ui::muted(pr.tag.label(), p),
                    row![state, open].spacing(14).align_y(Alignment::Center)
                ]
                .spacing(8)
                .into()
            } else {
                // Full-width row: name and note take what is left, the rest keep their size.
                ui::line(vec![
                    picker::provider_mark(pr.id, 23., p),
                    ui::cell(ui::name(pr.name, pr.about, p), Length::Fill),
                    ui::cell(ui::muted(pr.tag.label(), p), Length::Shrink),
                    ui::cell(state, 130),
                    open,
                ])
            }
        })
        .collect();
    let table = ui::table(lines, p);
    let mut c = column![].spacing(14);
    if let Some(i) = s.pick {
        let pr = &PROVIDERS[i];
        let url = pick_url(s);
        let is_connected = url.as_deref().is_some_and(|u| connected(s, u));
        let using = s.data.in_use.as_ref().filter(|u| Some(&u.url) == url.as_ref());
        let mut detail = column![kit::label(pr.name, p)].spacing(10);
        if is_connected {
            // "Key saved" is not enough: say whether it answers now, and give the switch.
            let line: El<'a, Msg> = match using {
                Some(u) => ui::wrap_row(vec![
                    ui::status(true, "in use", p),
                    ui::muted(
                        format!("{} · {} context", kit::ellipsize(&u.model, 40), providers::context_label(u.context)),
                        p,
                    ),
                    kit::ikey(Icon::Stop, "Stop using", Key::Ghost, (!s.busy).then_some(Msg::UseLocal), p),
                ]),
                None => ui::wrap_row(vec![
                    ui::status(false, "key saved · not in use", p),
                    kit::ikey(Icon::Check, "Use", Key::Signal, (!s.busy).then_some(Msg::UseSaved), p),
                ]),
            };
            detail = detail.push(line);
        }
        if !pr.keys.is_empty() {
            detail = detail.push(
                row![
                    ui::muted("get a key", p),
                    text(crate::theme::shown(pr.keys))
                        .font(crate::theme::label_font())
                        .size(crate::theme::T_LABEL)
                        .color(p.text)
                ]
                .spacing(14)
                .wrap(),
            );
        }
        if pr.url.is_empty() {
            detail = detail.push(ui::wrap_row(vec![
                ui::field("http://192.168.1.20:8080/v1", &s.url, false, Msg::Url, None, p),
                kit::ikey(Icon::Paste, "Paste", Key::Ghost, Some(Msg::Paste(Slot::Url)), p),
            ]));
        }
        let go = ui::wrap_row(vec![
            ui::field(
                if pr.url.is_empty() {
                    "key (if it needs one)"
                } else if is_connected {
                    "paste a new key to replace it"
                } else {
                    "paste the key"
                },
                &s.key,
                !s.reveal,
                Msg::Key,
                Some(Msg::Test),
                p,
            ),
            kit::ikey(Icon::Paste, "Paste", Key::Ghost, Some(Msg::Paste(Slot::Key)), p),
            kit::ikey(Icon::Eye, if s.reveal { "Hide" } else { "Show" }, Key::Ghost, Some(Msg::Reveal), p),
            kit::ikey(
                Icon::Update,
                if s.testing { "Testing..." } else { "Test" },
                Key::Ghost,
                (!s.testing).then_some(Msg::Test),
                p,
            ),
            kit::ikey(Icon::Check, "Use key", Key::Signal, (s.tested.is_some() && !s.busy).then_some(Msg::UseCloud), p),
        ]);
        detail = detail.push(go);
        if s.tested.is_none() && !s.testing && !is_connected {
            detail = detail.push(ui::muted("test the key first; Use turns on once it works", p));
        }
        if !s.msg.is_empty() {
            detail = detail.push(ui::note(&s.msg, p));
        }
        if s.listing {
            detail = detail.push(ui::muted("loading models...", p));
        } else if !s.models.is_empty() {
            let current = using.map(|u| u.model.as_str()).unwrap_or("");
            detail = detail.push(
                row![
                    ui::muted(format!("{} models", s.models.len()), p),
                    kit::ikey(Icon::Update, "Refresh list", Key::Ghost, Some(Msg::Refresh), p)
                ]
                .spacing(14)
                .align_y(Alignment::Center)
                .wrap(),
            );
            detail = detail.push(picker::list(
                &s.models,
                &s.query,
                current,
                if kit::stacked() { 300.0 } else { 380.0 },
                Msg::Query,
                Msg::UseModel,
                Msg::Pref,
                p,
            ));
        }
        c = c.push(kit::panel(detail.padding(14), p.inset, p.line));
    }
    c = c.push(table);
    c.into()
}

/// The top line: what answers now, whether it works, and the way back to local.
fn in_use<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    if !s.loaded {
        return ui::muted("reading...", p);
    }
    let (name, local) = &s.data.label;
    let mut c = column![].spacing(10);
    match &s.data.in_use {
        Some(u) => {
            let (led, why) = match &u.status {
                Some(None) => (p.spark, None),
                Some(Some(why)) => (p.signal, Some(why.clone())),
                None => (p.spark, None),
            };
            let provider = if u.provider.is_empty() { name.as_str() } else { u.provider.as_str() };
            let words = format!(
                "{provider} · {} · {} context · {} harness · cloud",
                kit::ellipsize(&u.model, 32),
                providers::context_label(u.context),
                trip::model::tier_label().to_lowercase()
            );
            c = c.push(
                row![
                    kit::led(led, 10.0),
                    ui::value(words, p),
                    kit::ikey(Icon::Stop, "Stop using", Key::Ghost, (!s.busy).then_some(Msg::UseLocal), p),
                ]
                .spacing(14)
                .align_y(Alignment::Center)
                .wrap(),
            );
            if let Some(why) = why {
                c = c.push(ui::note(&format!("last answer failed: {why}"), p));
            }
        }
        None => {
            let ok = *local && name != "no model";
            let words = if ok { format!("{name} · on this computer") } else { "no model yet".to_string() };
            c = c.push(
                row![kit::led(if ok { p.spark } else { p.signal }, 10.0), ui::value(words, p)]
                    .spacing(14)
                    .align_y(Alignment::Center)
                    .wrap(),
            );
        }
    }
    c.into()
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let cur = SEARCH.iter().position(|x| x.0 == s.search.provider).unwrap_or(0);
    let mut search = column![kit::segmented(&SEARCH.map(|x| x.1), cur, Msg::Search, p)].spacing(12);
    if cur != 0 {
        let (hint, v) = if cur == 2 { ("your server's address", &s.search.url) } else { ("api key", &s.search.key) };
        search = search.push(ui::wrap_row(vec![
            ui::field(hint, v, cur != 2 && !s.reveal, Msg::SearchKey, Some(Msg::SaveSearch), p),
            kit::ikey(Icon::Paste, "Paste", Key::Ghost, Some(Msg::Paste(Slot::Search)), p),
            kit::ikey(
                Icon::Eye,
                if s.reveal { "Hide" } else { "Show" },
                Key::Ghost,
                (cur != 2).then_some(Msg::Reveal),
                p,
            ),
            kit::ikey(Icon::Check, "Save", Key::Ghost, Some(Msg::SaveSearch), p),
        ]));
    }
    let tabs = kit::segmented(&["LOCAL", "CLOUD"], usize::from(s.tab == Tab::Cloud), Msg::Tab, p);
    let body = match s.tab {
        Tab::Local => ui::block("Local models", local_table(s, p), p),
        Tab::Cloud => ui::block("Cloud", cloud(s, p), p),
    };

    ui::page(
        &s.msg,
        vec![ui::spec("In use", in_use(s, p), p), ui::spec("Run it", tabs, p), body, ui::spec("Web search", search, p)],
        p,
    )
}
