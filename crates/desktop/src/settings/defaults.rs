//! Per-user handlers advertised by installed desktop applications.
use super::ui::{self, work};
use crate::{
    kit::{self, El, Key},
    theme::Palette,
};
use iced::{
    Task,
    widget::{column, text},
};
use trip::quiet::{self, Limited};

const TYPES: &[(&str, &str)] = &[
    ("Secure links", "x-scheme-handler/https"),
    ("HTTP links", "x-scheme-handler/http"),
    ("Email", "x-scheme-handler/mailto"),
    ("Folders", "inode/directory"),
    ("Text files", "text/plain"),
    ("PDF documents", "application/pdf"),
    ("PNG images", "image/png"),
    ("JPEG images", "image/jpeg"),
    ("MP3 audio", "audio/mpeg"),
    ("MP4 video", "video/mp4"),
];

#[derive(Clone, Debug, Default)]
pub struct State {
    rows: Vec<(String, Vec<String>)>,
    error: bool,
    saving: bool,
}
#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(State),
    Retry,
    Set(usize, String),
}

fn parse(raw: &str) -> (String, Vec<String>) {
    let mut lines = raw.lines();
    let default = lines.next().and_then(|l| l.rsplit_once(": ")).map_or("", |(_, id)| id);
    let mut ids = Vec::new();
    for id in std::iter::once(default).chain(lines.map(str::trim)) {
        if id.ends_with(".desktop") && !id.starts_with('-') && !id.contains('/') && !ids.iter().any(|x| x == id) {
            ids.push(id.to_owned());
        }
    }
    (default.to_owned(), ids)
}

fn load(mut error: bool) -> Msg {
    let rows = TYPES
        .iter()
        .map(|(_, mime)| match quiet::command("gio").env("LC_ALL", "C").args(["mime", mime]).out_for(3) {
            Ok(o) if o.status.success() => parse(&String::from_utf8_lossy(&o.stdout)),
            _ => {
                error = true;
                Default::default()
            }
        })
        .collect();
    Msg::Loaded(State { rows, error, saving: false })
}
pub fn open() -> Task<Msg> {
    work(|| load(false))
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(state) => *s = state,
        Msg::Retry if !s.saving => {
            *s = State { saving: true, ..State::default() };
            return open();
        }
        Msg::Set(i, id) if !s.saving && s.rows.get(i).is_some_and(|r| r.1.contains(&id)) => {
            s.saving = true;
            return work(move || {
                let ok =
                    quiet::command("gio").args(["mime", TYPES[i].1, &id]).out_for(3).is_ok_and(|o| o.status.success());
                load(!ok)
            });
        }
        _ => {}
    }
    Task::none()
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let mut body = column![].spacing(20);
    if s.rows.is_empty() {
        return text("Finding installed apps…").color(p.muted).into();
    }
    let empty = s.rows.iter().all(|(_, apps)| apps.is_empty());
    if s.error || empty {
        let message = match (empty, s.error) {
            (true, true) => "Couldn’t read your default apps.",
            (true, false) => "No installed apps handle these file types yet.",
            _ => "Some app preferences couldn’t be read or saved.",
        };
        body = body.push(ui::setting(
            message,
            "",
            kit::key("Try again", Key::Solid, (!s.saving).then_some(Msg::Retry), p),
            p,
        ));
        if empty {
            return body.into();
        }
    }
    for (i, (current, apps)) in s.rows.iter().enumerate() {
        let options: El<'a, Msg> = if apps.is_empty() {
            text("No compatible app").size(14).color(p.muted).into()
        } else {
            ui::wrap_row(
                apps.iter()
                    .map(|id| {
                        let name = id.trim_end_matches(".desktop").rsplit('.').next().unwrap_or(id).replace('-', " ");
                        let selected = id == current;
                        kit::key(
                            if selected { format!("✓ {name}") } else { name },
                            if selected { Key::Solid } else { Key::Ghost },
                            (!s.saving && !selected).then(|| Msg::Set(i, id.clone())),
                            p,
                        )
                    })
                    .collect(),
            )
        };
        body = body.push(ui::setting(TYPES[i].0, "", options, p));
    }
    body.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gio_lists_each_handler_once() {
        let (selected, apps) = parse(
            "Default application for “text/plain”: a.desktop\nRegistered applications:\n b.desktop\n a.desktop\nRecommended applications:\n b.desktop\n /tmp/bad.desktop\n -oops.desktop",
        );
        assert_eq!(selected, "a.desktop");
        assert_eq!(apps, ["a.desktop", "b.desktop"]);
        assert!(parse("No default applications for text/plain").1.is_empty());
    }
}
