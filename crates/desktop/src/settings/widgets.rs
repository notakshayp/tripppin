//! 07 Widgets: the widgets on the desk, arranging them, and removing them.

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::{Length, Task};
use trip::webwidget::{self as widgets, WebWidget as Widget};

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
    Arrange,
    Arranged(String),
    New,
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
        ui::muted(if s.loaded { "no widgets yet · ask the ai to add one" } else { "reading..." }, p)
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
                    ui::line(vec![
                        ui::cell(ui::name(&w.title, &cmd, p), Length::Fill),
                        ui::cell(ui::muted(format!("web · {}×{}", w.w, w.h), p), 130),
                        ui::cell(ui::muted(w.id.clone(), p), 100),
                        kit::key("Remove", Key::Ghost, Some(Msg::Remove(w.id.clone())), p),
                    ])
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
        vec![ui::spec("Arrange", arrange, p), ui::spec(&format!("On the desk · {}", s.list.len()), list, p)],
        p,
    )
}
