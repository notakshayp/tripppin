//! 08 AI and models: the model in use, local models (download, use, delete), a cloud provider
//! (key, test, use) and web search.

use super::ui::{self, Dl, work};
use crate::kit::{self, El, Icon, Key};
use crate::theme::Palette;
use iced::widget::{column, row, text};
use iced::{Alignment, Length, Task};
use trip::models::{self, LocalModel};
use trip::providers::{self, PROVIDERS, Provider};
use trip::{model, web};

const SEARCH: [(&str, &str); 4] =
    [("", "DuckDuckGo"), ("brave", "Brave"), ("searxng", "SearXNG"), ("tavily", "Tavily")];

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub label: (String, bool),
    pub models: Vec<LocalModel>,
    pub error: Option<String>,
    pub connected: Vec<String>,
}

#[derive(Default)]
pub struct State {
    data: Data,
    loaded: bool,
    dl: Option<Dl>,
    busy: bool,
    msg: String,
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
    Cancel,
    Delete(String),
    Finished(Result<(), String>),
    Done(String),
    Provider(usize),
    Key(String),
    Url(String),
    Test,
    Tested(Result<String, String>),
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

fn load() -> Data {
    let (models, error) = match models::list() {
        Ok(m) => (m, None),
        Err(e) => (Vec::new(), Some(ui::one_line(&format!("{e:#}")))),
    };
    let current = model::endpoint().map(|e| e.url);
    let connected = providers::saved().into_iter().map(|s| s.url).chain(current).collect();
    models::forget_label();
    Data { label: models::model_label(), models, error, connected }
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

fn endpoint_for(p: &Provider, key: &str, url: &str, model: &str) -> model::Endpoint {
    let url = if p.url.is_empty() { url.trim().trim_end_matches('/') } else { p.url };
    model::Endpoint { url: url.to_string(), model: model.to_string(), key: key.trim().to_string() }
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
            s.dl = None;
            s.msg = match r {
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
            s.url.clear();
            let p = &PROVIDERS[i];
            s.key = providers::saved_for(p.url).map(|k| k.key).unwrap_or_default();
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
                let probe = endpoint_for(p, &key, &url, "");
                let models = providers::list_models(&probe).map_err(|e| failed(&e))?;
                let at = providers::default_model(p, &models).ok_or("that account lists no chat models")?;
                let e = endpoint_for(p, &key, &url, &models[at].id);
                model::test_endpoint(&e).map_err(|e| failed(&e))?;
                Ok(models[at].id.clone())
            })
            .map(Msg::Tested)
        }
        Msg::Tested(r) => {
            s.testing = false;
            match r {
                Ok(model) => {
                    s.msg = format!("key works · {model}");
                    s.tested = Some(model);
                }
                Err(e) => {
                    s.msg = e;
                    s.tested = None;
                }
            }
            Task::none()
        }
        Msg::UseCloud => {
            let (Some(i), Some(model)) = (s.pick, s.tested.clone()) else { return Task::none() };
            let e = endpoint_for(&PROVIDERS[i], &s.key, &s.url, &model);
            s.busy = true;
            work(move || match model::set_endpoint(Some(&e)).and_then(|()| providers::save(&e).map_err(Into::into)) {
                Ok(()) => format!("now using {}", e.model),
                Err(e) => failed(&e),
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
                keys.push(kit::ikey(Icon::Stop, "Cancel", Key::Ghost, Some(Msg::Cancel), p));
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
        c = c.push(ui::muted("a download is running: cancel it to switch or delete models", p));
    }
    c.into()
}

fn cloud<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let lines: Vec<El<'a, Msg>> = PROVIDERS
        .iter()
        .enumerate()
        .map(|(i, pr)| {
            let on = !pr.url.is_empty() && s.data.connected.iter().any(|u| u == pr.url);
            let chosen = s.pick == Some(i);
            let connect = kit::ikey(
                Icon::Forward,
                if chosen { "Chosen" } else { "Connect" },
                if chosen { Key::Solid } else { Key::Ghost },
                Some(Msg::Provider(i)),
                p,
            );
            let saved = ui::status(on, if on { "key saved" } else { "no key" }, p);
            if kit::stacked() {
                column![
                    ui::name(pr.name, pr.about, p),
                    ui::muted(pr.tag.label(), p),
                    row![saved, connect].spacing(14).align_y(Alignment::Center)
                ]
                .spacing(8)
                .into()
            } else {
                // Full-width row: name and note take what is left, the rest keep their size.
                ui::line(vec![
                    ui::cell(ui::name(pr.name, pr.about, p), Length::Fill),
                    ui::cell(ui::muted(pr.tag.label(), p), Length::Shrink),
                    ui::cell(saved, Length::Shrink),
                    connect,
                ])
            }
        })
        .collect();
    let mut c = column![ui::table(lines, p)].spacing(14);
    if let Some(i) = s.pick {
        let pr = &PROVIDERS[i];
        let mut detail = column![].spacing(10);
        if !pr.keys.is_empty() {
            detail = detail.push(
                row![
                    ui::muted("get a key", p),
                    text(pr.keys).font(crate::theme::LABEL).size(crate::theme::T_LABEL).color(p.text)
                ]
                .spacing(14),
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
                if pr.url.is_empty() { "key (if it needs one)" } else { "paste the key" },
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
            kit::ikey(Icon::Check, "Use", Key::Signal, (s.tested.is_some() && !s.busy).then_some(Msg::UseCloud), p),
        ]);
        detail = detail.push(go);
        if s.tested.is_none() && !s.testing {
            detail = detail.push(ui::muted("test the key first; Use turns on once it works", p));
        }
        if !s.msg.is_empty() {
            detail = detail.push(ui::note(&s.msg, p));
        }
        if let Some(m) = &s.tested {
            detail = detail.push(ui::muted(format!("model: {m}"), p));
        }
        c = c.push(kit::panel(detail.padding(14), p.inset, p.line));
    }
    c.into()
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let (name, local) = &s.data.label;
    let now = row![
        kit::led(p.spark, 10.0),
        ui::value(if s.loaded { name.as_str() } else { "reading..." }, p),
        ui::muted(
            if !s.loaded {
                ""
            } else if *local {
                "on this computer"
            } else {
                "cloud"
            },
            p
        ),
        if *local || !s.loaded {
            ui::muted("", p)
        } else {
            kit::ikey(Icon::Home, "Use local", Key::Ghost, (!s.busy).then_some(Msg::UseLocal), p)
        },
    ]
    .spacing(14)
    .align_y(Alignment::Center)
    .wrap();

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

    ui::page(
        &s.msg,
        vec![
            ui::spec("In use", now, p),
            ui::block("Local models", local_table(s, p), p),
            ui::block("Cloud", cloud(s, p), p),
            ui::spec("Web search", search, p),
        ],
        p,
    )
}
