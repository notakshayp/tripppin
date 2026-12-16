//! Helpers shared by the Settings pages: background work, rows, fields, faders, downloads.

use crate::kit::{self, El};
use crate::theme::Caps;
use crate::theme::{self, Palette};
use iced::widget::{column, container, row, text, text_input};
use iced::{Alignment, Background, Color, Length, Padding, Task};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use trip::models::Progress;

/// Runs `f` on its own thread and delivers its result as a message, so the window never waits.
pub fn work<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    Task::future(async move { rx.await.ok() }).then(|v| match v {
        Some(v) => Task::done(v),
        None => Task::none(),
    })
}

/// The first useful line of some output, short enough for one status line.
pub fn one_line(s: &str) -> String {
    let l = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it didn't say why");
    l.chars().take(110).collect::<String>()
}

/// `hyprctl keyword name value`: changes the running desktop. Fails plainly elsewhere.
pub fn hypr(name: &str, value: &str) -> Result<(), String> {
    use trip::quiet::{self, Limited};
    match quiet::command("hyprctl").args(["keyword", name, value]).out() {
        Ok(o) if o.status.success() && !String::from_utf8_lossy(&o.stdout).contains("error") => Ok(()),
        Ok(o) => Err(one_line(&String::from_utf8_lossy(&o.stdout))),
        Err(_) => Err("saved; it applies when the Tripppin desktop session runs".into()),
    }
}

/// `hyprctl reload`: re-reads the config, settings.conf included.
pub fn reload() -> Result<(), String> {
    use trip::quiet::{self, Limited};
    match quiet::command("hyprctl").arg("reload").out() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(one_line(&String::from_utf8_lossy(&o.stdout))),
        Err(_) => Err("saved; it applies when the Tripppin desktop session runs".into()),
    }
}

/// A setting with its heading above the controls.
pub fn spec<'a, M: 'a>(k: &str, v: impl Into<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    block(k, v, p)
}

/// A full-width section with its heading above the controls.
pub fn block<'a, M: 'a>(k: &str, v: impl Into<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    let heading =
        text(k.to_owned()).font(theme::ui_bold()).size(18).color(p.text).wrapping(text::Wrapping::WordOrGlyph);
    column![heading, v.into()].spacing(8).width(Length::Fill).into()
}

/// A compact setting with its description and control on opposite sides.
pub fn setting<'a, M: 'a>(title: &str, sub: &str, control: impl Into<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    let identity = name(title, sub, p);
    let control = control.into();
    if kit::stacked() {
        return column![identity, control].spacing(8).width(Length::Fill).into();
    }
    row![container(identity).width(Length::FillPortion(2)), container(control).width(Length::FillPortion(3)),]
        .spacing(20)
        .align_y(Alignment::Center)
        .into()
}

/// A preference row with its action at the trailing edge on wide pages.
pub fn preference<'a, M: 'a>(
    title: &str,
    detail: &str,
    control: impl Into<El<'a, M>>,
    p: &'static Palette,
) -> El<'a, M> {
    let title = name(title, detail, p);
    let control = control.into();
    if kit::stacked() {
        column![title, control].spacing(8).width(Length::Fill).into()
    } else {
        row![title, control].spacing(20).align_y(Alignment::Center).into()
    }
}

/// Choice buttons that can move to a second line in a narrow pane.
pub fn segments<'a, M: Clone + 'a>(
    options: &[&str],
    chosen: usize,
    on: impl Fn(usize) -> M,
    p: &'static Palette,
) -> El<'a, M> {
    kit::segmented(options, chosen, on, p)
}

/// Controls side by side that wrap onto the next line when there is no room.
pub fn wrap_row<'a, M: 'a>(items: Vec<El<'a, M>>) -> El<'a, M> {
    row(items).spacing(12).align_y(Alignment::Center).wrap().into()
}

/// A status line in the signal colour that wraps, for a result the person must see.
pub fn note<'a, M: 'a>(msg: &str, p: &'static Palette) -> El<'a, M> {
    text(msg.caps())
        .font(theme::label_font())
        .size(crate::theme::T_LABEL)
        .color(p.signal)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

/// One line of a list: its cells side by side.
pub fn line<'a, M: 'a>(cells: Vec<El<'a, M>>) -> El<'a, M> {
    row(cells).spacing(12).align_y(Alignment::Center).wrap().into()
}

/// A list with hairlines between its rows.
pub fn table<'a, M: 'a>(lines: Vec<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    let mut c = column![].width(Length::Fill);
    for (i, l) in lines.into_iter().enumerate() {
        if i > 0 {
            c = c.push(kit::rule(p.line));
        }
        c = c.push(container(l).width(Length::Fill).padding(Padding::from([10, 0])));
    }
    c.into()
}

/// A cell of a given width.
pub fn cell<'a, M: 'a>(e: impl Into<El<'a, M>>, w: impl Into<Length>) -> El<'a, M> {
    container(e).width(w).into()
}

/// A name with a muted second line under it.
pub fn name<'a, M: 'a>(title: &str, sub: &str, p: &'static Palette) -> El<'a, M> {
    let mut c = column![
        text(title.to_string())
            .width(Length::Fill)
            .font(theme::ui())
            .size(crate::theme::T_BODY)
            .color(p.text)
            .wrapping(text::Wrapping::WordOrGlyph)
    ]
    .spacing(3)
    .width(Length::Fill);
    if !sub.is_empty() {
        c = c.push(
            text(crate::theme::shown(sub))
                .width(Length::Fill)
                .font(theme::ui())
                .size(crate::theme::T_LABEL)
                .color(p.muted)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    c.into()
}

/// A device row with a compact icon and an action or selection indicator.
pub fn device<'a, M: 'a>(
    icon: kit::Icon,
    title: &str,
    sub: &str,
    selected: bool,
    action: impl Into<El<'a, M>>,
    p: &'static Palette,
) -> El<'a, M> {
    let emblem = container(kit::icon(icon, 19.0, if selected { p.signal } else { p.muted })).center(28);
    let identity =
        row![emblem, container(name(title, sub, p)).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
    let content: El<'a, M> = if kit::stacked() {
        column![identity, action.into()].spacing(8).width(Length::Fill).into()
    } else {
        row![container(identity).width(Length::Fill), action.into()].spacing(12).align_y(Alignment::Center).into()
    };
    container(content)
        .width(Length::Fill)
        .padding(Padding::from([8, 2]))
        .style(move |_| container::Style {
            background: Some(Background::Color(if selected {
                Color { a: 0.08, ..p.signal }
            } else {
                Color::TRANSPARENT
            })),
            border: iced::border::rounded(8),
            ..Default::default()
        })
        .into()
}

/// A plain mono value in the text colour.
pub fn value<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(crate::theme::shown(s.to_string()))
        .font(theme::ui())
        .size(crate::theme::T_BODY)
        .color(p.text)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

pub fn muted<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(crate::theme::shown(s.to_string()))
        .font(theme::ui())
        .size(crate::theme::T_LABEL)
        .color(p.muted)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

/// A square light and a word: "● CONNECTED".
pub fn status<'a, M: 'a>(on: bool, word: &str, p: &'static Palette) -> El<'a, M> {
    row![
        kit::led(if on { p.spark } else { p.dim }, 8.0),
        text(word.to_owned()).font(theme::ui()).size(crate::theme::T_LABEL).color(p.text)
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// The whole page body: an optional status line on top, then the rows.
pub fn page<'a, M: 'a>(msg: &str, rows: Vec<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    let mut c = column![].width(Length::Fill).spacing(24);
    if !msg.is_empty() {
        let side = 0.0;
        c = c.push(container(note(msg, p)).padding(Padding { top: 8.0, bottom: 8.0, left: side, right: side }));
    }
    for r in rows {
        c = c.push(r);
    }
    c.into()
}

/// Editing adds weight to the baseline without filling the field.
pub fn field<'a, M: Clone + 'a>(
    hint: &str,
    v: &str,
    secure: bool,
    on_input: impl Fn(String) -> M + 'a,
    submit: Option<M>,
    p: &'static Palette,
) -> El<'a, M> {
    let mut t = text_input(hint, v)
        .on_input(on_input)
        .font(theme::ui())
        .size(14)
        .padding(Padding::from([10, 1]))
        .secure(secure)
        .style(move |_, status| kit::field_style(p, status));
    if let Some(m) = submit {
        t = t.on_submit(m);
    }
    container(t).width(Length::Fill).max_width(340).into()
}

/// A continuous drag target with predictable five-point steps.
pub fn fader<'a, M: Clone + 'a>(pct: u8, on: impl Fn(u8) -> M + 'a, lit: Color, p: &'static Palette) -> El<'a, M> {
    use iced::widget::slider;
    let track = slider(0..=100, pct.min(100), on).step(5).height(28).style(move |_, status| {
        let active = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
        slider::Style {
            rail: slider::Rail {
                backgrounds: (lit.into(), p.line.into()),
                width: 5.,
                border: iced::border::rounded(3),
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: if active { 9. } else { 7. } },
                background: lit.into(),
                border_width: 2.,
                border_color: p.ground,
            },
        }
    });
    row![
        container(track).width(Length::Fill).max_width(360),
        text(format!("{pct}%")).font(theme::ui()).size(14).width(46).align_x(Alignment::End).color(p.muted)
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

/// "1.4 GB", "820 MB".
pub fn human(bytes: u64) -> String {
    let (gb, mb) = (bytes as f64 / 1e9, bytes as f64 / 1e6);
    if gb >= 1.0 { format!("{gb:.1} GB") } else { format!("{mb:.0} MB") }
}

/// A download running on a worker thread, with its progress shared for the view to read.
#[derive(Clone)]
pub struct Dl {
    pub id: String,
    state: Arc<Mutex<Option<Progress>>>,
    cancel: Arc<AtomicBool>,
}

impl Dl {
    /// Starts `job` on a worker thread; the task delivers how it ended.
    pub fn start(
        id: &str,
        job: impl FnOnce(&AtomicBool, &mut dyn FnMut(Progress)) -> anyhow::Result<()> + Send + 'static,
    ) -> (Dl, Task<Result<(), String>>) {
        let dl = Dl { id: id.into(), state: Arc::default(), cancel: Arc::default() };
        let (state, cancel) = (dl.state.clone(), dl.cancel.clone());
        let task = work(move || {
            job(&cancel, &mut |p| {
                if let Ok(mut s) = state.lock() {
                    *s = Some(p);
                }
            })
            .map_err(|e| {
                if e.downcast_ref::<trip::models::Cancelled>().is_some() {
                    "download cancelled".to_string()
                } else {
                    one_line(&format!("{e:#}"))
                }
            })
        });
        (dl, task)
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn progress(&self) -> Option<Progress> {
        self.state.lock().ok().and_then(|s| *s)
    }
}

/// The cells and numbers of a running download.
pub fn progress<'a, M: 'a>(dl: &Dl, p: &'static Palette) -> El<'a, M> {
    let (frac, words) = match dl.progress() {
        Some(Progress::Downloading(done, total, bps)) => {
            let f = if total > 0 { done as f64 / total as f64 } else { 0.0 };
            (f, format!("{:.0}% · {}/S", f * 100.0, human(bps as u64)))
        }
        Some(Progress::Checking) => (1.0, "checking".to_string()),
        None => (0.0, "starting".to_string()),
    };
    row![
        container(kit::cells(20, (frac * 20.0).round() as usize, p.signal, p)).width(Length::Fill).max_width(200),
        muted(words, p)
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_takes_the_first_real_line() {
        assert_eq!(one_line("\n  \n  denied by policy\nmore"), "denied by policy");
        assert_eq!(one_line(""), "it didn't say why");
        assert_eq!(one_line(&"x".repeat(300)).len(), 110);
    }

    #[test]
    fn sizes_read_plainly() {
        assert_eq!(human(2_500_000_000), "2.5 GB");
        assert_eq!(human(487_000_000), "487 MB");
    }
}
