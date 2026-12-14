//! 07 Widgets: the widgets on the desk, arranging them, hiding them, and adding hidden or
//! built-in ones back (the only place a widget is deleted for good, after a confirm).

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::{Length, Task};
use trip::builtins::{self, Entry};
use trip::webwidget::{self as widgets, WebWidget as Widget};

#[derive(Default)]
pub struct State {
    list: Vec<Widget>,
    catalog: Vec<Entry>,
    loaded: bool,
    msg: String,
    confirm: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Vec<Widget>, Vec<Entry>),
    Hide(String),
    Add(String),
    AskDelete(String),
    CancelDelete,
    Delete(String),
    Done(String),
    Arrange,
    Arranged(String),
    New,
}

pub fn open() -> Task<Msg> {
    work(|| (widgets::visible(), builtins::catalog())).map(|(l, c)| Msg::Loaded(l, c))
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(l, c) => {
            s.list = l;
            s.catalog = c;
            s.loaded = true;
            Task::none()
        }
        Msg::Hide(name) => work(move || {
            if widgets::remove(&name) {
                format!("hid {name}; it is kept, add it back below")
            } else {
                format!("couldn't hide {name}")
            }
        })
        .map(Msg::Done),
        Msg::Add(id) => {
            s.confirm = None;
            work(move || {
                if builtins::add(&id, widgets::desktop_bounds()) {
                    format!("added {id} to the desktop")
                } else {
                    format!("couldn't add {id}")
                }
            })
            .map(Msg::Done)
        }
        Msg::AskDelete(id) => {
            s.confirm = Some(id);
            Task::none()
        }
        Msg::CancelDelete => {
            s.confirm = None;
            Task::none()
        }
        Msg::Delete(id) => {
            s.confirm = None;
            work(move || if widgets::delete(&id) { format!("deleted {id}") } else { format!("couldn't delete {id}") })
                .map(Msg::Done)
        }
        Msg::Done(t) => {
            s.msg = t;
            open()
        }
        Msg::Arrange => work(|| {
            use trip::quiet::{self, Limited};
            match quiet::command("sh").args(["-c", crate::shell::ARRANGE_CMD]).out() {
                Ok(o) if o.status.success() => String::new(),
                _ => "arranging works inside the Tripppin desktop session".to_string(),
            }
        })
        .map(Msg::Arranged),
        Msg::New => {
            if let Ok(me) = std::env::current_exe() {
                let _ = std::process::Command::new(me).args(["ask", "--widget"]).spawn();
            }
            Task::none()
        }
        Msg::Arranged(t) => {
            s.msg = t;
            Task::none()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let list: El<'_, Msg> = if s.list.is_empty() {
        ui::muted(if s.loaded { "no widgets on the desk · add one below or ask the ai" } else { "reading..." }, p)
    } else {
        ui::table(
            s.list
                .iter()
                .map(|w| {
                    let cmd: String = format!(
                        "{} command(s) · net: {}",
                        w.permissions.commands.len(),
                        if w.permissions.net.is_empty() { "none".to_string() } else { w.permissions.net.join(", ") }
                    );
                    let title = ui::cell(
                        ui::name(
                            &kit::ellipsize(&w.title, if kit::stacked() { 22 } else { 38 }),
                            &kit::ellipsize(&cmd, if kit::stacked() { 34 } else { 52 }),
                            p,
                        ),
                        Length::Fill,
                    );
                    let meta = ui::cell(ui::muted(format!("{} · {}×{}", w.kind.name(), w.w, w.h), p), 150);
                    let id = ui::cell(ui::muted(kit::ellipsize(&w.id, 18), p), 100);
                    let hide = kit::key("Hide", Key::Ghost, Some(Msg::Hide(w.id.clone())), p);
                    if kit::stacked() {
                        iced::widget::column![title, ui::line(vec![meta, id]), hide]
                            .spacing(8)
                            .width(Length::Fill)
                            .into()
                    } else {
                        ui::line(vec![title, meta, id, hide])
                    }
                })
                .collect(),
            p,
        )
    };
    let addable: El<'_, Msg> = if s.catalog.is_empty() {
        ui::muted("nothing hidden · every built-in widget is on the desk", p)
    } else {
        ui::table(
            s.catalog
                .iter()
                .map(|e| {
                    let how = if e.hidden { "hidden" } else { "built in" };
                    let title = ui::cell(
                        ui::name(&kit::ellipsize(&e.title, if kit::stacked() { 22 } else { 38 }), how, p),
                        Length::Fill,
                    );
                    let meta = ui::cell(ui::muted(format!("{} · {}×{}", e.kind, e.w, e.h), p), 150);
                    let add = kit::key("Add", Key::Signal, Some(Msg::Add(e.id.clone())), p);
                    let mut actions = vec![add];
                    if e.hidden {
                        if s.confirm.as_deref() == Some(e.id.as_str()) {
                            actions.push(kit::key("Delete for good?", Key::Solid, Some(Msg::Delete(e.id.clone())), p));
                            actions.push(kit::key("No", Key::Ghost, Some(Msg::CancelDelete), p));
                        } else {
                            actions.push(kit::key("Trash", Key::Ghost, Some(Msg::AskDelete(e.id.clone())), p));
                        }
                    }
                    if kit::stacked() {
                        iced::widget::column![title, meta, ui::line(actions)].spacing(8).width(Length::Fill).into()
                    } else {
                        let mut cells = vec![title, meta];
                        cells.extend(actions);
                        ui::line(cells)
                    }
                })
                .collect(),
            p,
        )
    };
    let arrange: El<'_, Msg> = iced::widget::row![
        kit::key("Arrange", Key::Signal, Some(Msg::Arrange), p),
        kit::key("+ New widget", Key::Ghost, Some(Msg::New), p),
        ui::muted("drag widgets on the desktop · snaps to a 40 px grid · corner resizes · Super+W", p),
    ]
    .spacing(16)
    .align_y(iced::Alignment::Center)
    .into();
    ui::page(
        &s.msg,
        vec![
            ui::spec("Arrange", arrange, p),
            ui::spec(&format!("On the desk · {}", s.list.len()), list, p),
            ui::spec(&format!("Add a widget · {}", s.catalog.len()), addable, p),
        ],
        p,
    )
}
