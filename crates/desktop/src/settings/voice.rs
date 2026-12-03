//! 09 Voice: the speech models dictation can use.

use super::ui::{self, Dl, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::{Length, Task};
use trip::voice;

#[derive(Clone, Debug)]
pub struct Row {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub languages: &'static str,
    pub size: u64,
    pub installed: bool,
    pub partial: bool,
    pub chosen: bool,
    pub recommended: bool,
}

#[derive(Default)]
pub struct State {
    rows: Vec<Row>,
    loaded: bool,
    dl: Option<Dl>,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Vec<Row>),
    Use(&'static str),
    Download(&'static str),
    Cancel,
    Delete(&'static str),
    Finished(Result<(), String>),
    Done(String),
}

impl State {
    pub fn busy(&self) -> bool {
        self.dl.is_some()
    }
}

fn find(id: &str) -> Option<&'static voice::Voice> {
    voice::VOICES.iter().find(|v| v.id == id)
}

fn load() -> Vec<Row> {
    voice::list()
        .into_iter()
        .map(|r| Row {
            id: r.voice.id,
            label: r.voice.label,
            note: r.voice.note,
            languages: r.voice.languages,
            size: r.voice.size_bytes,
            installed: r.installed,
            partial: r.partial.is_some(),
            chosen: r.chosen,
            recommended: r.recommended,
        })
        .collect()
}

pub fn open() -> Task<Msg> {
    work(load).map(Msg::Loaded)
}

fn result(r: Result<(), String>, ok: &str) -> String {
    match r {
        Ok(()) => ok.into(),
        Err(e) => e,
    }
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(r) => {
            s.rows = r;
            s.loaded = true;
            Task::none()
        }
        Msg::Use(id) => match find(id) {
            Some(v) => work(move || {
                result(voice::choose(v).map_err(|e| ui::one_line(&format!("{e:#}"))), "speech model chosen")
            })
            .map(Msg::Done),
            None => Task::none(),
        },
        Msg::Download(id) => match find(id) {
            Some(v) if s.dl.is_none() => {
                let (dl, task) = Dl::start(id, move |cancel, on| voice::download(v, cancel, on));
                s.dl = Some(dl);
                s.msg.clear();
                task.map(Msg::Finished)
            }
            _ => Task::none(),
        },
        Msg::Cancel => {
            if let Some(d) = &s.dl {
                d.stop();
            }
            Task::none()
        }
        Msg::Delete(id) => match find(id) {
            Some(v) => work(move || result(voice::delete(v).map_err(|e| ui::one_line(&format!("{e:#}"))), "deleted"))
                .map(Msg::Done),
            None => Task::none(),
        },
        Msg::Finished(r) => {
            s.dl = None;
            s.msg = result(r, "downloaded, and in use");
            open()
        }
        Msg::Done(t) => {
            s.msg = t;
            open()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let lines: Vec<El<'_, Msg>> = s
        .rows
        .iter()
        .map(|r| {
            let sub = format!("{} · {} · {}", r.note, r.languages, ui::human(r.size));
            let title = if r.recommended { format!("{} · recommended", r.label) } else { r.label.to_string() };
            let downloading = s.dl.as_ref().filter(|d| d.id == r.id);
            let state: El<'_, Msg> = match downloading {
                Some(d) => ui::progress(d, p),
                None => ui::status(
                    r.chosen,
                    if r.chosen {
                        "in use"
                    } else if r.installed {
                        "ready"
                    } else if r.partial {
                        "partial"
                    } else {
                        "not downloaded"
                    },
                    p,
                ),
            };
            let mut cells = vec![ui::cell(ui::name(&title, &sub, p), Length::Fill), ui::cell(state, 300)];
            if downloading.is_some() {
                cells.push(kit::key("Cancel", Key::Ghost, Some(Msg::Cancel), p));
            } else if r.installed {
                if !r.chosen {
                    cells.push(kit::key("Use", Key::Solid, Some(Msg::Use(r.id)), p));
                }
                cells.push(kit::key("Delete", Key::Ghost, Some(Msg::Delete(r.id)), p));
            } else {
                cells.push(kit::key(
                    if r.partial { "Resume" } else { "Download" },
                    Key::Ghost,
                    s.dl.is_none().then_some(Msg::Download(r.id)),
                    p,
                ));
            }
            ui::line(cells)
        })
        .collect();
    let list: El<'_, Msg> = if lines.is_empty() {
        ui::muted(if s.loaded { "no speech models listed" } else { "reading..." }, p)
    } else {
        ui::table(lines, p)
    };
    ui::page(
        &s.msg,
        vec![ui::spec("Dictation", ui::value("super + m starts and stops", p), p), ui::spec("Speech models", list, p)],
        p,
    )
}
