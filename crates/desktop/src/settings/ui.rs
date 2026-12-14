//! Helpers shared by the Settings pages: background work, rows, fields, faders, downloads.

use crate::kit::{self, El};
use crate::theme::Caps;
use crate::theme::{self, Palette};
use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Task};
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

/// A definition-list row whose value spans the page: LABEL | controls.
pub fn spec<'a, M: 'a>(k: &str, v: impl Into<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    let body: El<'a, M> = if kit::stacked() {
        column![kit::label(k, p), v.into()].spacing(10).width(Length::Fill).into()
    } else {
        row![container(kit::label(k, p)).width(190), container(v).width(Length::Fill),]
            .spacing(20)
            .align_y(Alignment::Center)
            .into()
    };
    container(body)
        .width(Length::Fill)
        .padding(Padding::from(if kit::stacked() { [12, 12] } else { [16, 20] }))
        .style(move |_| container::Style {
            background: Some(Background::Color(p.panel)),
            border: Border { color: p.line, width: 1.0, radius: 16.0.into() },
            ..Default::default()
        })
        .into()
}

/// A full-width section: its label on top, the content under it across the whole page.
pub fn block<'a, M: 'a>(k: &str, v: impl Into<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    container(column![kit::label(k, p), v.into()].spacing(12).width(Length::Fill))
        .width(Length::Fill)
        .padding(Padding::from(if kit::stacked() { [12, 12] } else { [16, 20] }))
        .style(move |_| container::Style {
            background: Some(Background::Color(p.panel)),
            border: Border { color: p.line, width: 1.0, radius: 16.0.into() },
            ..Default::default()
        })
        .into()
}

/// Controls side by side that wrap onto the next line when there is no room.
pub fn wrap_row<'a, M: 'a>(items: Vec<El<'a, M>>) -> El<'a, M> {
    row(items).spacing(12).align_y(Alignment::Center).wrap().into()
}

/// A status line in the signal colour that wraps, for a result the person must see.
pub fn note<'a, M: 'a>(msg: &str, p: &'static Palette) -> El<'a, M> {
    text(msg.caps()).font(theme::label_font()).size(crate::theme::T_LABEL).color(p.signal).into()
}

/// One line of a list: its cells side by side.
pub fn line<'a, M: 'a>(cells: Vec<El<'a, M>>) -> El<'a, M> {
    row(cells).spacing(12).align_y(Alignment::Center).wrap().into()
}

/// Lines with hairlines between.
pub fn table<'a, M: 'a>(lines: Vec<El<'a, M>>, p: &'static Palette) -> El<'a, M> {
    let mut c = column![].width(Length::Fill);
    for l in lines {
        c = c.push(
            container(l)
                .width(Length::Fill)
                .padding(Padding::from(if kit::stacked() { [8, 10] } else { [10, 12] }))
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.panel)),
                    border: Border { color: p.line, width: 1.0, radius: 14.0.into() },
                    ..Default::default()
                }),
        );
    }
    column![c].spacing(8).into()
}

/// A cell of a given width.
pub fn cell<'a, M: 'a>(e: impl Into<El<'a, M>>, w: impl Into<Length>) -> El<'a, M> {
    container(e).width(w).into()
}

/// A name with a muted second line under it.
pub fn name<'a, M: 'a>(title: &str, sub: &str, p: &'static Palette) -> El<'a, M> {
    let mut c =
        column![text(title.to_string()).width(Length::Fill).font(theme::ui()).size(crate::theme::T_BODY).color(p.text)]
            .spacing(3)
            .width(Length::Fill);
    if !sub.is_empty() {
        c = c.push(
            text(crate::theme::shown(sub))
                .width(Length::Fill)
                .font(theme::label_font())
                .size(crate::theme::T_LABEL)
                .color(p.muted),
        );
    }
    c.into()
}

/// A plain mono value in the text colour.
pub fn value<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(crate::theme::shown(s.to_string())).font(theme::ui()).size(crate::theme::T_LABEL).color(p.text).into()
}

pub fn muted<'a, M: 'a>(s: impl ToString, p: &'static Palette) -> El<'a, M> {
    text(crate::theme::shown(s.to_string())).font(theme::ui()).size(crate::theme::T_LABEL).color(p.muted).into()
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
    let mut c = column![].width(Length::Fill).spacing(8);
    if !msg.is_empty() {
        let side = if kit::stacked() { 16.0 } else { 32.0 };
        c = c.push(container(note(msg, p)).padding(Padding { top: 8.0, bottom: 8.0, left: side, right: side }));
    }
    for r in rows {
        c = c.push(r);
    }
    c.into()
}

/// A plain text field with a quiet underline.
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
        .font(theme::label_font())
        .size(12)
        .padding(Padding::from([10, 2]))
        .secure(secure)
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border { color: p.line, width: 0.0, radius: 0.0.into() },
            icon: p.muted,
            placeholder: p.dim,
            value: p.text,
            selection: Color { a: 0.35, ..p.signal },
        });
    if let Some(m) = submit {
        t = t.on_submit(m);
    }
    container(t).width(Length::Fill).max_width(340).into()
}

/// A fader of 20 cells you click: the cell clicked sets that percentage.
pub fn fader<'a, M: Clone + 'a>(pct: u8, on: impl Fn(u8) -> M, lit: Color, p: &'static Palette) -> El<'a, M> {
    const N: usize = 20;
    let filled = (usize::from(pct.min(100)) * N + 50) / 100;
    let mut r = row![].spacing(2);
    for i in 0..N {
        let c = if i < filled { lit } else { p.line };
        r =
            r.push(
                button(Space::new().width(Length::Fill).height(16))
                    .width(Length::Fill)
                    .padding(0)
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) && i >= filled { p.line_strong } else { c },
                        )),
                        ..Default::default()
                    })
                    .on_press(on(((i + 1) * 100 / N) as u8)),
            );
    }
    row![container(r).width(Length::Fill).max_width(360), kit::mono(format!("{pct}%"), crate::theme::T_LABEL, p.text)]
        .spacing(16)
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
