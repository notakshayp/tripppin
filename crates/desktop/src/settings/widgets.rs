//! 07 Widgets: the widgets on the desk, arranging them, hiding them, and adding hidden or
//! built-in ones back (the only place a widget is deleted for good, after a confirm).

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::{column, container, row, text};
use iced::{Alignment, Length, Task};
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

fn widget_row<'a>(id: &str, title: &str, detail: &str, action: El<'a, Msg>, p: &'static Palette) -> El<'a, Msg> {
    let mut desc = column![
        text(title.to_owned())
            .font(crate::theme::ui_bold())
            .size(15)
            .color(p.text)
            .wrapping(text::Wrapping::WordOrGlyph)
    ]
    .spacing(3)
    .width(Length::Fill);
    if !detail.is_empty() {
        desc = desc.push(ui::muted(detail, p));
    }
    let identity = row![kit::widget_mark(id, p), desc].spacing(12).align_y(Alignment::Center);
    if kit::stacked() && description(id).is_empty() {
        column![identity, container(action).padding(iced::Padding { left: 48., ..iced::Padding::ZERO })]
            .spacing(5)
            .into()
    } else {
        row![identity, action].spacing(10).align_y(Alignment::Center).into()
    }
}
fn description(id: &str) -> &'static str {
    match id {
        "year-in-view" => "Days left this year",
        "calendar" => "Today and progress through the week",
        "clock" => "Local time and date",
        "system" => "Live processor activity",
        "trippers" => "Upcoming agent schedules",
        "weather" => "Current conditions",
        "memory" => "Memory usage and available capacity",
        "battery" => "Charge level and power status",
        "disk-space" => "Free storage on this computer",
        _ => "",
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let list: El<'_, Msg> = if s.list.is_empty() {
        ui::muted(if s.loaded { "Your desktop has no widgets yet." } else { "Loading widgets…" }, p)
    } else {
        ui::table(
            s.list
                .iter()
                .map(|w| {
                    let mut detail = String::new();
                    if !w.permissions.commands.is_empty() {
                        detail.push_str(&format!("{} permitted commands", w.permissions.commands.len()));
                    }
                    if !w.permissions.net.is_empty() {
                        if !detail.is_empty() {
                            detail.push_str(" · ");
                        }
                        detail.push_str(&w.permissions.net.join(", "));
                    }
                    widget_row(
                        &w.id,
                        &w.title,
                        &detail,
                        kit::key("Hide", Key::Ghost, Some(Msg::Hide(w.id.clone())), p),
                        p,
                    )
                })
                .collect(),
            p,
        )
    };
    let addable: El<'_, Msg> = if s.catalog.is_empty() {
        ui::muted(if s.loaded { "No widgets available to add." } else { "Loading catalog…" }, p)
    } else {
        ui::table(
            s.catalog
                .iter()
                .map(|e| {
                    let detail = description(&e.id);
                    let mut actions =
                        vec![kit::icon_button(kit::Icon::Plus, "Add widget", Some(Msg::Add(e.id.clone())), p)];
                    if e.hidden {
                        if s.confirm.as_deref() == Some(e.id.as_str()) {
                            actions.push(kit::key(
                                "Delete permanently",
                                Key::Solid,
                                Some(Msg::Delete(e.id.clone())),
                                p,
                            ));
                            actions.push(kit::key("Cancel", Key::Ghost, Some(Msg::CancelDelete), p));
                        } else {
                            actions.push(kit::key("Delete", Key::Ghost, Some(Msg::AskDelete(e.id.clone())), p));
                        }
                    }
                    widget_row(&e.id, &e.title, detail, ui::wrap_row(actions), p)
                })
                .collect(),
            p,
        )
    };
    ui::page(
        &s.msg,
        vec![
            ui::block(&format!("On the desktop · {}", s.list.len()), list, p),
            ui::block("Widget library", addable, p),
        ],
        p,
    )
}

pub fn toolbar(p: &'static Palette, side: f32) -> El<'static, Msg> {
    iced::widget::container(ui::wrap_row(vec![
        kit::key("Arrange", Key::Signal, Some(Msg::Arrange), p),
        kit::key("New widget", Key::Ghost, Some(Msg::New), p),
    ]))
    .padding(iced::Padding { left: side, right: side, top: 0., bottom: 16. })
    .width(iced::Length::Fill)
    .into()
}
