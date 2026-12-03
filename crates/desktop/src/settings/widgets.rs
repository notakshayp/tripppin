//! 07 Widgets: the widgets on the desk, and removing them.

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::{Length, Task};
use trip::widgets::{self, Widget};

#[derive(Default)]
pub struct State {
    list: Vec<Widget>,
    loaded: bool,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Vec<Widget>),
    Remove(String),
    Removed(String),
}

pub fn open() -> Task<Msg> {
    work(widgets::list).map(Msg::Loaded)
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(l) => {
            s.list = l;
            s.loaded = true;
            Task::none()
        }
        Msg::Remove(name) => {
            work(
                move || {
                    if widgets::remove(&name) { format!("removed {name}") } else { format!("couldn't remove {name}") }
                },
            )
            .map(Msg::Removed)
        }
        Msg::Removed(t) => {
            s.msg = t;
            open()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let list: El<'_, Msg> = if s.list.is_empty() {
        ui::muted(if s.loaded { "no widgets yet · ask the ai to add one" } else { "reading..." }, p)
    } else {
        ui::table(
            s.list
                .iter()
                .map(|w| {
                    let cmd: String = w.command.chars().take(70).collect();
                    ui::line(vec![
                        ui::cell(ui::name(&w.name, &cmd, p), Length::Fill),
                        ui::cell(ui::muted(format!("every {} s", w.every_secs), p), 110),
                        kit::key("Remove", Key::Ghost, Some(Msg::Remove(w.name.clone())), p),
                    ])
                })
                .collect(),
            p,
        )
    };
    ui::page(&s.msg, vec![ui::spec(&format!("On the desk · {}", s.list.len()), list, p)], p)
}
