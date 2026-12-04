//! The widgets on the desktop: one full-screen layer surface under the windows that draws every
//! widget from its data, and an arrange mode where they can be dragged (snapping to a 40 px
//! grid) and resized in grid units. Data runs off the UI thread, on each widget's interval.

use crate::kit::{self, El};
use crate::spring::Spring;
use crate::theme::{LABEL, LABEL_BOLD, Palette, UI};
use iced::widget::{Space, column, container, mouse_area, row, stack, text};
use iced::{Alignment, Background, Border, Length, Padding, Point, Shadow, Subscription, Task, Vector};
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};
use trip::widgetdata::{self, Content, Tone};
use trip::widgets::{self, CELL, Layout, MAX_H, MAX_W, MIN_H, MIN_W, Runner, Widget};

const CELLF: f32 = CELL as f32;
/// The strip at the top of a widget.
const HEAD: f32 = 31.0;
/// A data command gets this long.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The bar is the top cell row; nothing is dropped over it.
const TOP_CELL: i32 = 1;

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Vec<Widget>),
    Data(String, Content),
    Frame(Instant),
    Pointer(Point),
    Grab(usize, bool),
    Release,
    /// Turn arrange mode on or off (the shell moves the surface between layers).
    Arrange(bool),
    Toggle,
    /// The pointer is over a widget (hover shows its handles) or left it.
    Hover(usize),
    HoverEnd(usize),
    /// The pointer moved over widget `i`, relative to its corner.
    PointerIn(usize, Point),
    /// The × on a widget.
    Remove(usize),
    /// The + key: the shell opens Ask in widget mode.
    Add,
}

/// What is being dragged: the widget, whether by its corner, and where it was grabbed.
struct Drag {
    idx: usize,
    resize: bool,
    grab: Vector,
    /// Where it would land: x, y, w, h in cells.
    snap: (i32, i32, u32, u32),
}

/// A widget's drawn rectangle, in pixels, each edge a spring.
struct Vis {
    x: Spring,
    y: Spring,
    w: Spring,
    h: Spring,
}

impl Vis {
    fn at(w: &Widget) -> Vis {
        Vis {
            x: Spring::new(w.x as f32 * CELLF),
            y: Spring::new(w.y as f32 * CELLF),
            w: Spring::new(w.w as f32 * CELLF),
            h: Spring::new(w.h as f32 * CELLF),
        }
    }

    fn home(&mut self, w: &Widget) {
        self.x.to(w.x as f32 * CELLF);
        self.y.to(w.y as f32 * CELLF);
        self.w.to(w.w as f32 * CELLF);
        self.h.to(w.h as f32 * CELLF);
    }

    fn springs(&mut self) -> [&mut Spring; 4] {
        [&mut self.x, &mut self.y, &mut self.w, &mut self.h]
    }
}

#[derive(Default)]
pub struct Desk {
    widgets: Vec<Widget>,
    vis: HashMap<String, Vis>,
    content: HashMap<String, Content>,
    runner: Runner,
    pub arranging: bool,
    drag: Option<Drag>,
    pointer: Point,
    /// The widget under the pointer, outside arrange mode too.
    hover: Option<usize>,
    stamp: Option<(usize, SystemTime)>,
}

/// Runs `f` on its own thread and delivers its result as a message.
fn work<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    Task::future(async move { rx.await.ok() }).then(|v| match v {
        Some(v) => Task::done(v),
        None => Task::none(),
    })
}

/// How many widget files there are and the newest change, to notice edits from elsewhere.
fn stamp() -> Option<(usize, SystemTime)> {
    let mut n = 0;
    let mut newest = SystemTime::UNIX_EPOCH;
    for e in std::fs::read_dir(widgets::dir()).ok()?.flatten() {
        if e.path().extension().is_some_and(|x| x == "json") {
            n += 1;
            if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
                newest = newest.max(t);
            }
        }
    }
    Some((n, newest))
}

impl Desk {
    /// The first load: the built-in widgets the first time, then everything, placed.
    pub fn start() -> Task<Msg> {
        work(|| {
            widgets::ensure_builtins();
            widgets::load_placed()
        })
        .map(Msg::Loaded)
    }

    /// On the shell's tick: notice changed widget files and start the data commands that are due.
    pub fn refresh(&mut self) -> Task<Msg> {
        let mut tasks = Vec::new();
        if !self.arranging && self.drag.is_none() {
            let now = stamp();
            if now != self.stamp {
                self.stamp = now;
                tasks.push(work(widgets::load_placed).map(Msg::Loaded));
            }
        }
        for w in self.runner.due(&self.widgets, Instant::now()) {
            let name = w.name.clone();
            tasks.push(
                work(move || {
                    let out = widgets::run_raw(&w.command, TIMEOUT).unwrap_or_default();
                    widgetdata::parse(w.layout, &out)
                })
                .map(move |c| Msg::Data(name.clone(), c)),
            );
        }
        Task::batch(tasks)
    }

    pub fn subscription(&self) -> Subscription<Msg> {
        if any_moving(&self.vis) { iced::window::frames().map(Msg::Frame) } else { Subscription::none() }
    }

    pub fn update(&mut self, m: Msg) -> Task<Msg> {
        match m {
            Msg::Loaded(l) => {
                self.stamp = stamp();
                self.vis.retain(|id, _| l.iter().any(|w| &w.id == id));
                for w in &l {
                    match self.vis.get_mut(&w.id) {
                        Some(v) => {
                            if self.drag.as_ref().is_none_or(|d| self.widgets.get(d.idx).map(|x| &x.id) != Some(&w.id))
                            {
                                v.home(w);
                            }
                        }
                        None => {
                            self.vis.insert(w.id.clone(), Vis::at(w));
                        }
                    }
                }
                self.widgets = l;
                self.drag = None;
                // Keep the last data of widgets that remain, and run everything that changed.
                self.content.retain(|n, _| self.widgets.iter().any(|w| &w.name == n));
                self.runner.states.retain(|n, _| self.widgets.iter().any(|w| &w.name == n));
                return self.refresh();
            }
            Msg::Data(name, c) => {
                self.runner.finished(&name, String::new(), String::new());
                self.content.insert(name, c);
            }
            Msg::Frame(now) => {
                for v in self.vis.values_mut() {
                    for s in v.springs() {
                        s.tick(now);
                    }
                }
            }
            Msg::Pointer(p) => {
                self.pointer = p;
                self.follow();
            }
            Msg::Grab(i, resize) => {
                let Some(w) = self.widgets.get(i) else { return Task::none() };
                let Some(v) = self.vis.get(&w.id) else { return Task::none() };
                let (x, y, wd, ht) = (v.x.value, v.y.value, v.w.value, v.h.value);
                let grab = if resize {
                    Vector::new(x + wd - self.pointer.x, y + ht - self.pointer.y)
                } else {
                    Vector::new(self.pointer.x - x, self.pointer.y - y)
                };
                self.drag = Some(Drag { idx: i, resize, grab, snap: (w.x, w.y, w.w, w.h) });
            }
            Msg::Release => return self.drop(),
            Msg::Arrange(on) => {
                self.arranging = on;
                if !on {
                    return self.drop();
                }
            }
            Msg::Toggle | Msg::Add => {}
            Msg::Hover(i) => self.hover = Some(i),
            Msg::HoverEnd(i) => {
                if self.hover == Some(i) {
                    self.hover = None;
                }
            }
            Msg::PointerIn(i, rel) => {
                if let Some(v) = self.widgets.get(i).and_then(|w| self.vis.get(&w.id)) {
                    self.pointer = Point::new(v.x.value + rel.x, v.y.value + rel.y);
                    self.follow();
                }
            }
            Msg::Remove(i) => {
                if i < self.widgets.len() {
                    let gone = self.widgets.remove(i);
                    self.vis.remove(&gone.id);
                    self.content.remove(&gone.name);
                    self.hover = None;
                    self.drag = None;
                    return work(move || {
                        let _ = widgets::remove(&gone.id);
                    })
                    .discard();
                }
            }
        }
        Task::none()
    }

    /// While dragging: the widget chases the pointer, and the snap target follows the grid.
    fn follow(&mut self) {
        let Some(d) = &mut self.drag else { return };
        let Some(w) = self.widgets.get(d.idx) else { return };
        let Some(v) = self.vis.get_mut(&w.id) else { return };
        if d.resize {
            let px_w = (self.pointer.x + d.grab.x - v.x.target()).max(MIN_W as f32 * CELLF);
            let px_h = (self.pointer.y + d.grab.y - v.y.target()).max(MIN_H as f32 * CELLF);
            v.w.to(px_w.min(MAX_W as f32 * CELLF));
            v.h.to(px_h.min(MAX_H as f32 * CELLF));
            d.snap = (
                w.x,
                w.y,
                widgets::snap(px_w, MIN_W as i32).min(MAX_W as i32) as u32,
                widgets::snap(px_h, MIN_H as i32).min(MAX_H as i32) as u32,
            );
        } else {
            let (left, top) = (self.pointer.x - d.grab.x, self.pointer.y - d.grab.y);
            v.x.to(left);
            v.y.to(top);
            d.snap = (widgets::snap(left, 0), widgets::snap(top, TOP_CELL), w.w, w.h);
        }
    }

    /// Lets go: it springs onto the grid and is saved, unless it would sit on another widget.
    fn drop(&mut self) -> Task<Msg> {
        match self.settle() {
            Some(saved) => work(move || {
                let _ = widgets::save(&saved);
            })
            .discard(),
            None => Task::none(),
        }
    }

    /// Ends a drag; returns the widget to save when it moved or changed size.
    fn settle(&mut self) -> Option<Widget> {
        let d = self.drag.take()?;
        let w = self.widgets.get(d.idx).cloned()?;
        let (x, y, cw, ch) = d.snap;
        let clear = !self.widgets.iter().enumerate().any(|(i, o)| i != d.idx && covers(o, x, y, cw, ch));
        let target = &mut self.widgets[d.idx];
        if clear && (x, y, cw, ch) != (w.x, w.y, w.w, w.h) {
            (target.x, target.y, target.w, target.h) = (x, y, cw, ch);
            let saved = target.clone();
            if let Some(v) = self.vis.get_mut(&saved.id) {
                v.home(&saved);
            }
            return Some(saved);
        }
        if let Some(v) = self.vis.get_mut(&w.id) {
            v.home(&w);
        }
        None
    }
}

fn any_moving(vis: &HashMap<String, Vis>) -> bool {
    vis.values().any(|v| [v.x, v.y, v.w, v.h].iter().any(Spring::moving))
}

fn covers(o: &Widget, x: i32, y: i32, w: u32, h: u32) -> bool {
    x < o.x + o.w as i32 && o.x < x + w as i32 && y < o.y + o.h as i32 && o.y < y + h as i32
}

// ---- drawing -----------------------------------------------------------------------------

pub fn view<'a>(d: &'a Desk, p: &'static Palette) -> El<'a, Msg> {
    let dragged = d.drag.as_ref().map(|x| x.idx);
    let mut layers: Vec<El<'a, Msg>> = Vec::new();
    // The dragged widget is drawn last, so it passes over the others.
    let order = (0..d.widgets.len()).filter(|i| Some(*i) != dragged).chain(dragged);
    for i in order {
        let w = &d.widgets[i];
        let Some(v) = d.vis.get(&w.id) else { continue };
        let lifted = dragged == Some(i);
        let lift = if lifted { 6.0 } else { 0.0 };
        let (x, y) = (v.x.value - lift, v.y.value - lift);
        let (wd, ht) = (v.w.value.max(CELLF), v.h.value.max(CELLF));
        if let (true, Some(drag)) = (lifted, &d.drag) {
            layers.push(snap_target(drag, p));
        }
        layers.push(at(widget_view(d, i, w, wd, ht, lifted, p), x, y));
    }
    if d.arranging {
        layers.push(banner(p));
    }
    layers.push(add_key(p));
    let base = stack(layers).width(Length::Fill).height(Length::Fill);
    // The same widget in both modes; the pointer is only followed while something is dragged.
    let mut m = mouse_area(base);
    if d.arranging || d.drag.is_some() {
        m = m.on_move(Msg::Pointer).on_release(Msg::Release);
    }
    m.into()
}

/// The + key at the top right of the widget area: asks for a new widget.
fn add_key<'a>(p: &'static Palette) -> El<'a, Msg> {
    let key = iced::widget::button(
        container(kit::mono("+", 18.0, p.text))
            .width(30)
            .height(30)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .padding(0)
    .style(move |_, st| iced::widget::button::Style {
        background: Some(Background::Color(if matches!(st, iced::widget::button::Status::Hovered) {
            p.raised
        } else {
            p.panel
        })),
        text_color: p.text,
        border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    })
    .on_press(Msg::Add);
    container(key)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .padding(Padding { top: 48.0, right: 16.0, ..Padding::ZERO })
        .into()
}

/// Places `el` at pixel (x, y) of the surface.
fn at<'a>(el: El<'a, Msg>, x: f32, y: f32) -> El<'a, Msg> {
    container(el)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding { top: y.max(0.0), left: x.max(0.0), right: 0.0, bottom: 0.0 })
        .into()
}

fn widget_view<'a>(
    d: &'a Desk,
    i: usize,
    w: &'a Widget,
    wd: f32,
    ht: f32,
    lifted: bool,
    p: &'static Palette,
) -> El<'a, Msg> {
    let edge = if d.arranging { p.signal } else { p.line_strong };
    let ink = if d.arranging { p.signal } else { p.muted };
    let head = container(
        row![
            kit::label_c(format!("W{:02} {}", i + 1, w.name), ink),
            Space::new().width(Length::Fill),
            kit::label_c(format!("{}×{}", w.w, w.h), ink),
        ]
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([9.0, 10.0]))
    .width(Length::Fill)
    .height(HEAD - 1.0);
    let body_h = ht - HEAD - 2.0;
    let body = container(content_view(d.content.get(&w.name), w.layout, wd - 2.0, body_h, p))
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true);
    let frame =
        container(column![head, kit::rule(p.line), body]).width(wd).height(ht).style(move |_| container::Style {
            background: Some(Background::Color(p.panel)),
            border: Border { color: edge, width: 1.0, radius: 0.0.into() },
            shadow: if lifted {
                Shadow { color: p.shadow, offset: Vector::new(10.0, 10.0), blur_radius: 0.0 }
            } else {
                Shadow::default()
            },
            ..Default::default()
        });
    let hovered = d.hover == Some(i) && d.drag.as_ref().is_none_or(|x| x.idx == i);
    if !d.arranging {
        let mut layers: Vec<El<'a, Msg>> = vec![frame.into()];
        if hovered {
            layers.push(corner_handles(i, wd, ht, p));
        }
        let mut m = mouse_area(stack(layers).width(wd).height(ht)).on_enter(Msg::Hover(i)).on_exit(Msg::HoverEnd(i));
        if hovered {
            m = m.on_move(move |pt| Msg::PointerIn(i, pt));
        }
        return m.into();
    }
    let handle = |at: Alignment, resize: bool| -> El<'a, Msg> {
        let sq = container(Space::new().width(11).height(11))
            .style(move |_| container::Style { background: Some(Background::Color(p.signal)), ..Default::default() });
        let hit: El<'a, Msg> = if resize {
            mouse_area(sq)
                .on_press(Msg::Grab(i, true))
                .interaction(iced::mouse::Interaction::ResizingDiagonallyDown)
                .into()
        } else {
            sq.into()
        };
        container(hit).width(wd).height(ht).align_x(at).align_y(at).into()
    };
    stack![
        mouse_area(frame).on_press(Msg::Grab(i, false)).interaction(iced::mouse::Interaction::Grab),
        handle(Alignment::Start, false),
        handle(Alignment::End, true),
        remove_key(i, wd, p),
    ]
    .width(wd)
    .height(ht)
    .into()
}

/// The × (top right) and the resize corner (bottom right) a widget shows while hovered.
fn corner_handles<'a>(i: usize, wd: f32, ht: f32, p: &'static Palette) -> El<'a, Msg> {
    let grip = container(Space::new().width(14).height(14)).style(move |_| container::Style {
        background: Some(Background::Color(p.text)),
        border: Border { color: p.panel, width: 2.0, radius: 0.0.into() },
        ..Default::default()
    });
    let grip =
        mouse_area(grip).on_press(Msg::Grab(i, true)).interaction(iced::mouse::Interaction::ResizingDiagonallyDown);
    let resize = container(grip).width(wd).height(ht).align_x(Alignment::End).align_y(Alignment::End);
    stack![resize, remove_key(i, wd, p)].width(wd).height(ht).into()
}

fn remove_key<'a>(i: usize, wd: f32, p: &'static Palette) -> El<'a, Msg> {
    let key = iced::widget::button(
        container(kit::mono("×", 15.0, p.text))
            .width(24)
            .height(24)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .padding(0)
    .style(move |_, st| iced::widget::button::Style {
        background: Some(Background::Color(if matches!(st, iced::widget::button::Status::Hovered) {
            p.signal
        } else {
            p.inset
        })),
        text_color: p.text,
        border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    })
    .on_press(Msg::Remove(i));
    container(key).width(wd).align_x(Alignment::End).padding(3).into()
}

fn content_view<'a>(c: Option<&'a Content>, layout: Layout, w: f32, h: f32, p: &'static Palette) -> El<'a, Msg> {
    let quiet =
        |s: &str| -> El<'a, Msg> { container(kit::label_c(s, p.dim)).padding(Padding::from([12.0, 14.0])).into() };
    let Some(c) = c else { return quiet("...") };
    if c.is_empty() {
        return quiet(if layout == Layout::Text { "no output" } else { "no data" });
    }
    match c {
        Content::Big { value, caption } => {
            let chars = value.chars().count().max(1) as f32;
            let size = (h - 34.0).min((w - 28.0) / (chars * 0.5)).clamp(18.0, 72.0);
            column![text(value.as_str()).font(UI).size(size).color(p.text), kit::label_c(caption, p.muted),]
                .spacing(2)
                .padding(Padding::from([8.0, 14.0]))
                .into()
        }
        Content::List(rows) => {
            let fit = ((h / 34.0) as usize).max(1);
            let mut col = column![];
            for r in rows.iter().take(fit) {
                let value_color = match r.tone {
                    Tone::Plain => p.text,
                    Tone::Ok => p.spark,
                    Tone::Warn | Tone::Bad => p.signal,
                };
                let vfont = if r.tone == Tone::Bad { LABEL_BOLD } else { LABEL };
                col = col.push(
                    container(
                        row![
                            text(r.label.as_str()).font(UI).size(12.5).color(p.text).width(Length::Fill),
                            text(r.value.as_str()).font(vfont).size(11.5).color(value_color),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .padding(Padding::from([9.0, 10.0]))
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        border: Border { color: p.line, width: 0.0, radius: 0.0.into() },
                        ..Default::default()
                    }),
                );
                col = col.push(kit::rule(p.line));
            }
            col.into()
        }
        Content::Bars { values, caption } => {
            let fit = (((w - 28.0) / 21.0) as usize).max(1);
            let shown = &values[values.len().saturating_sub(fit)..];
            let top = shown.iter().cloned().fold(f32::MIN, f32::max).max(f32::EPSILON);
            let low = shown.iter().cloned().fold(f32::MAX, f32::min).min(0.0);
            let mut r = row![].spacing(3).height(Length::Fill);
            for v in shown {
                let f = ((v - low) / (top - low)).clamp(0.0, 1.0);
                let part = (f * 1000.0) as u16;
                r = r.push(
                    column![
                        Space::new().height(Length::FillPortion(1000 - part + 1)),
                        container(Space::new().width(Length::Fill).height(Length::Fill))
                            .height(Length::FillPortion(part + 1))
                            .style(move |_| container::Style {
                                background: Some(Background::Color(p.text)),
                                ..Default::default()
                            }),
                    ]
                    .width(18),
                );
            }
            column![r, kit::label_c(caption, p.muted)].spacing(8).padding(14).into()
        }
        Content::Meter(cells) => {
            let fit = (((h - 12.0) / 24.0) as usize).max(1);
            let mut col = column![].spacing(12).padding(Padding::from([12.0, 14.0]));
            for c in cells.iter().take(fit) {
                let fill = if c.label.eq_ignore_ascii_case("model") {
                    p.spark
                } else if c.pct >= 90.0 {
                    p.signal
                } else {
                    p.text
                };
                let part = (c.pct * 10.0) as u16;
                let bar = container(row![
                    container(Space::new().width(Length::Fill).height(8)).width(Length::FillPortion(part)).style(
                        move |_| container::Style { background: Some(Background::Color(fill)), ..Default::default() }
                    ),
                    Space::new().width(Length::FillPortion(1000 - part)).height(8),
                ])
                .width(Length::Fill)
                .style(move |_| container::Style { background: Some(Background::Color(p.line)), ..Default::default() });
                col = col.push(
                    row![
                        container(kit::mono(c.label.to_uppercase(), 11.0, p.muted)).width(54),
                        bar,
                        container(kit::mono(c.text.to_uppercase(), 11.0, p.text)).width(54).align_x(Alignment::End),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            col.into()
        }
        Content::Text(t) => container(text(t.as_str()).font(UI).size(13).color(p.text).width(Length::Fill))
            .padding(Padding::from([10.0, 14.0]))
            .into(),
    }
}

/// The dashed outline where a dragged widget will land, and where that is.
fn snap_target<'a>(d: &Drag, p: &'static Palette) -> El<'a, Msg> {
    let (x, y, w, h) = d.snap;
    let (wp, hp) = (w as f32 * CELLF, h as f32 * CELLF);
    let dashes = move |horizontal: bool, len: f32| -> El<'a, Msg> {
        let n = (len / 10.0).floor().max(1.0) as usize;
        let seg = |_: usize| -> El<'a, Msg> {
            let (sw, sh) = if horizontal { (6.0, 1.0) } else { (1.0, 6.0) };
            container(Space::new().width(sw).height(sh))
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.signal)),
                    ..Default::default()
                })
                .into()
        };
        if horizontal { row((0..n).map(seg)).spacing(4).into() } else { column((0..n).map(seg)).spacing(4).into() }
    };
    let outline = container(
        column![
            dashes(true, wp),
            row![dashes(false, hp), Space::new().width(Length::Fill), dashes(false, hp)].height(Length::Fill),
            dashes(true, wp),
        ]
        .height(Length::Fill),
    )
    .width(wp)
    .height(hp);
    let tag = kit::label_c(format!("SNAP → X {} Y {}", x as u32 * CELL, y as u32 * CELL), p.signal);
    at(column![outline, Space::new().height(8), tag].into(), x as f32 * CELLF, y as f32 * CELLF)
}

/// The note at the top while arranging.
fn banner<'a>(p: &'static Palette) -> El<'a, Msg> {
    let body = kit::floating(
        row![
            kit::led(p.signal, 6.0),
            kit::label_c("Arranging widgets", p.text),
            kit::label_c("drag to move · corner to resize · esc to finish", p.muted),
            kit::key("Done", kit::Key::Signal, Some(Msg::Arrange(false)), p),
        ]
        .spacing(14)
        .align_y(Alignment::Center)
        .padding(Padding::from([8.0, 14.0])),
        p,
    );
    container(body).width(Length::Fill).center_x(Length::Fill).padding(Padding { top: 56.0, ..Padding::ZERO }).into()
}

// ---- arrange from a key ------------------------------------------------------------------

/// Super+W (and Settings) switch Hyprland to a submap called "arrange" and straight back; the
/// event it sends is how this process hears about it.
pub fn is_arrange_event(line: &str) -> bool {
    line.trim() == "submap>>arrange"
}

pub fn arrange_events() -> impl iced::futures::Stream<Item = Msg> {
    use iced::futures::{SinkExt, StreamExt};
    iced::stream::channel(4, async |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<()>();
        std::thread::spawn(move || {
            use std::io::BufRead;
            loop {
                if let Some(path) = super::hypr::socket(".socket2.sock")
                    && let Ok(s) = std::os::unix::net::UnixStream::connect(path)
                {
                    for line in std::io::BufReader::new(s).lines().map_while(Result::ok) {
                        if is_arrange_event(&line) && tx.unbounded_send(()).is_err() {
                            return;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        while rx.next().await.is_some() {
            if out.send(Msg::Toggle).await.is_err() {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_arrange_submap_counts() {
        assert!(super::is_arrange_event("submap>>arrange"));
        assert!(!super::is_arrange_event("submap>>"));
        assert!(!super::is_arrange_event("activewindow>>x"));
    }

    use super::*;

    fn w(x: i32, y: i32, cw: u32, ch: u32) -> Widget {
        let mut w = Widget::new("a", Layout::Text, "true", 10);
        (w.x, w.y, w.w, w.h) = (x, y, cw, ch);
        w
    }

    #[test]
    fn overlap_is_by_cells() {
        let o = w(2, 2, 4, 3);
        assert!(covers(&o, 5, 4, 3, 3));
        assert!(!covers(&o, 6, 2, 3, 3), "touching edges do not overlap");
        assert!(!covers(&o, 2, 5, 3, 3));
    }

    #[test]
    fn dragging_snaps_to_the_grid_and_keeps_off_the_bar() {
        let mut d = Desk { widgets: vec![w(2, 2, 8, 4)], ..Desk::default() };
        d.vis.insert(d.widgets[0].id.clone(), Vis::at(&d.widgets[0]));
        d.arranging = true;
        d.pointer = Point::new(100.0, 100.0);
        let _ = d.update(Msg::Grab(0, false));
        let _ = d.update(Msg::Pointer(Point::new(423.0, 3.0)));
        // Grabbed 20 px in from the left and 20 px down: left 403 -> cell 10, top -17 -> bar row.
        assert_eq!(d.drag.as_ref().unwrap().snap, (10, TOP_CELL, 8, 4));
        let saved = d.settle().expect("it moved");
        assert_eq!((saved.x, saved.y), (10, TOP_CELL));
        assert_eq!((d.widgets[0].x, d.widgets[0].y), (10, TOP_CELL));
    }

    #[test]
    fn resizing_is_in_cells_within_limits() {
        let mut d = Desk { widgets: vec![w(2, 2, 8, 4)], ..Desk::default() };
        d.vis.insert(d.widgets[0].id.clone(), Vis::at(&d.widgets[0]));
        d.arranging = true;
        // The corner is at (400, 240); grab it dead on.
        d.pointer = Point::new(400.0, 240.0);
        let _ = d.update(Msg::Grab(0, true));
        let _ = d.update(Msg::Pointer(Point::new(520.0, 120.0)));
        assert_eq!(d.drag.as_ref().unwrap().snap, (2, 2, 11, MIN_H));
        let _ = d.update(Msg::Pointer(Point::new(5000.0, 5000.0)));
        assert_eq!(d.drag.as_ref().unwrap().snap, (2, 2, MAX_W, MAX_H));
    }

    #[test]
    fn a_drop_on_another_widget_goes_back() {
        let mut d = Desk { widgets: vec![w(2, 2, 8, 4)], ..Desk::default() };
        let (a, mut b) = (w(2, 2, 4, 3), w(10, 2, 4, 3));
        b.id = "b".into();
        d.widgets = vec![a, b];
        for x in &d.widgets {
            d.vis.insert(x.id.clone(), Vis::at(x));
        }
        d.pointer = Point::new(90.0, 90.0);
        let _ = d.update(Msg::Grab(0, false));
        let _ = d.update(Msg::Pointer(Point::new(450.0, 100.0)));
        assert!(d.settle().is_none());
        assert_eq!((d.widgets[0].x, d.widgets[0].y), (2, 2));
    }
}
