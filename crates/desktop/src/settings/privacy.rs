//! 10 Privacy and permissions: what the AI asks about first, and clearing what it keeps.

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::row;
use iced::{Alignment, Length, Task};
use trip::{permissions, session, tools};

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub sessions: usize,
    pub log_bytes: u64,
    pub access: String,
}

#[derive(Default)]
pub struct State {
    ask: Vec<String>,
    data: Data,
    loaded: bool,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    Ask(usize),
    ClearLog,
    ClearHistory,
    Cleared(String),
}

fn log_file() -> std::path::PathBuf {
    trip::paths::cache_dir().join("trip.log")
}

fn load() -> Data {
    let sessions = std::fs::read_dir(session::dir()).map_or(0, |d| d.flatten().count());
    let log_bytes = std::fs::metadata(log_file()).map_or(0, |m| m.len());
    Data { sessions, log_bytes, access: permissions::summary() }
}

pub fn open() -> Task<Msg> {
    work(load).map(Msg::Loaded)
}

/// Flips `kind` in the list of kinds that ask first.
pub fn toggled(mut now: Vec<String>, kind: &str) -> Vec<String> {
    if now.iter().any(|k| k == kind) {
        now.retain(|k| k != kind);
    } else {
        now.push(kind.to_string());
    }
    now
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            s.ask = tools::ask_before();
            s.data = d;
            s.loaded = true;
            Task::none()
        }
        Msg::Ask(i) => {
            s.ask = toggled(tools::ask_before(), tools::KINDS[i].0);
            tools::set_ask_before(&s.ask);
            Task::none()
        }
        Msg::ClearLog => work(|| match std::fs::remove_file(log_file()) {
            Ok(()) => "model log cleared".to_string(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "the log was already empty".into(),
            Err(e) => format!("couldn't clear it: {e}"),
        })
        .map(Msg::Cleared),
        Msg::ClearHistory => work(|| {
            let dir = session::dir();
            let n = std::fs::read_dir(&dir)
                .map_or(0, |d| d.flatten().filter(|e| std::fs::remove_file(e.path()).is_ok()).count());
            format!("cleared {n} saved conversations")
        })
        .map(Msg::Cleared),
        Msg::Cleared(t) => {
            s.msg = t;
            open()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let lines = tools::KINDS
        .iter()
        .enumerate()
        .map(|(i, (id, words))| {
            let on = s.ask.iter().any(|k| k == id);
            row![
                kit::toggle(on, Msg::Ask(i), p),
                ui::cell(ui::name(&format!("Ask before {words}"), "", p), Length::Fill),
                ui::muted(if on { "asks" } else { "just does it" }, p),
            ]
            .spacing(16)
            .align_y(Alignment::Center)
            .into()
        })
        .collect();
    let keep = |what: &str, size: String, key: &str, m: Msg| {
        ui::line(vec![ui::cell(ui::name(what, &size, p), Length::Fill), kit::key(key, Key::Ghost, Some(m), p)])
    };
    let kept = ui::table(
        vec![
            keep("Model log", ui::human(s.data.log_bytes), "Clear", Msg::ClearLog),
            keep("Conversation history", format!("{} saved", s.data.sessions), "Clear", Msg::ClearHistory),
        ],
        p,
    );
    ui::page(
        &s.msg,
        vec![
            ui::spec("The AI asks before", ui::table(lines, p), p),
            ui::spec("System access", ui::value(if s.loaded { s.data.access.as_str() } else { "reading..." }, p), p),
            ui::spec("What it keeps", kept, p),
        ],
        p,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_adds_and_removes() {
        let a = toggled(vec!["installs".into()], "deletes");
        assert_eq!(a, vec!["installs", "deletes"]);
        assert_eq!(toggled(a, "installs"), vec!["deletes"]);
    }
}
