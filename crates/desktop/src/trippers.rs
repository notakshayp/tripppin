//! Trippers: the person's own agents, shown as printed ID badges. The grid has one card per
//! Tripper (its generated icon, name, purpose, schedule, last run and a RUN key); a card opens
//! its page, with the run history and each run's full trace (drawn by Ask's own rows), and a
//! form to make or change one. Runs happen in tripd (`trip::daemon::run_tripper`), so they
//! carry on when this window closes; this app only reads their files.

use crate::ask;
use crate::kit::{self, El, Key};
use crate::theme::{self, Caps, Mode, Palette, label_bold, label_font};
use iced::futures::channel::oneshot;
use iced::widget::{Space, button, canvas, column, container, row, scrollable, text, text_editor, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, Task, window};
use std::time::Duration;
use trip::trippers::{self, Glyph, RunInfo, Tripper};

const CARD_W: f32 = 300.0;
const CARD_H: f32 = 430.0;
const GAP: f32 = 20.0;
const SIDE_W: f32 = 380.0;

#[derive(Clone, Debug, PartialEq)]
enum Field {
    Name,
    Description,
    Schedule,
    Tools,
}

#[derive(Clone, Debug)]
enum Msg {
    Look(Mode),
    Ev(kit::WinEvent),
    Win(kit::Win),
    Tick,
    Open(String),
    Back,
    Run(String),
    Ran(String, Result<String, String>),
    New,
    Edit(String),
    Set(Field, String),
    Prompt(text_editor::Action),
    Save,
    Cancel,
    DeleteAsk,
    Delete(String),
    PickRun(usize),
    OpenInAsk(String),
    Trace(ask::Msg),
    Shot(window::Screenshot),
}

/// One card: the Tripper and its newest run.
struct Card {
    t: Tripper,
    last: Option<RunInfo>,
}

/// A Tripper's page.
struct Page {
    id: String,
    runs: Vec<RunInfo>,
    sel: usize,
    trace: Option<ask::Trace>,
    /// The size of the run file the trace was read from, to reread it as it grows.
    stamp: u64,
    confirm_delete: bool,
}

/// The form for a new Tripper or changes to one.
struct Draft {
    id: String,
    name: String,
    description: String,
    schedule: String,
    tools: String,
    prompt: text_editor::Content,
    error: String,
}

struct App {
    mode: Mode,
    cards: Vec<Card>,
    live: Vec<String>,
    page: Option<Page>,
    draft: Option<Draft>,
    status: String,
}

pub fn run(id: Option<String>) -> anyhow::Result<()> {
    iced::application(
        move || {
            let mut a = App {
                mode: Mode::load(),
                cards: Vec::new(),
                live: Vec::new(),
                page: None,
                draft: None,
                status: String::new(),
            };
            a.reload();
            if let Some(id) = &id
                && let Some(t) = trippers::find(id)
            {
                a.open(&t.id);
            }
            (a, crate::shot::take(Msg::Shot))
        },
        update,
        view,
    )
    .title("Trippers")
    .theme(|a: &App| theme::iced_theme(a.mode))
    .subscription(subscription)
    .font(theme::INTER_REGULAR)
    .font(theme::INTER_MEDIUM)
    .font(theme::INTER_SEMIBOLD)
    .font(theme::INTER_BOLD)
    .font(theme::MONO_REGULAR)
    .font(theme::MONO_MEDIUM)
    .font(theme::MONO_BOLD)
    .font(theme::MONO_EXTRABOLD)
    .default_font(theme::ui())
    .window_size(crate::shot::size((1280.0, 820.0)))
    .run()?;
    Ok(())
}

fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> impl std::future::Future<Output = T> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    async move { rx.await.expect("worker thread ended without a result") }
}

impl App {
    fn reload(&mut self) {
        self.live = trip::daemon::running();
        self.cards =
            trippers::list().into_iter().map(|t| Card { last: trippers::runs(&t).into_iter().next(), t }).collect();
        if let Some(pg) = &mut self.page {
            let Some(t) = trippers::load(&pg.id) else {
                self.page = None;
                return;
            };
            let runs = trippers::runs(&t);
            // Keep the chosen run chosen as new ones arrive on top.
            let chosen = pg.runs.get(pg.sel).map(|r| r.file.clone());
            pg.sel = chosen.and_then(|f| runs.iter().position(|r| r.file == f)).unwrap_or(0);
            pg.runs = runs;
            self.load_trace();
        }
    }

    fn open(&mut self, id: &str) {
        self.draft = None;
        self.page =
            Some(Page { id: id.into(), runs: Vec::new(), sel: 0, trace: None, stamp: u64::MAX, confirm_delete: false });
        self.reload();
    }

    /// Reads the chosen run's trace again when its file has changed.
    fn load_trace(&mut self) {
        let live = self.live.clone();
        let Some(pg) = &mut self.page else { return };
        let Some(r) = pg.runs.get(pg.sel) else {
            pg.trace = None;
            return;
        };
        let size = std::fs::metadata(&r.file).map_or(0, |m| m.len());
        if size == pg.stamp && pg.trace.is_some() {
            return;
        }
        pg.stamp = size;
        pg.trace = Some(ask::Trace::from_lines(&trippers::run_events(&r.file), live.contains(&r.session)));
    }

    fn card(&self, id: &str) -> Option<&Card> {
        self.cards.iter().find(|c| c.t.id == id)
    }

    fn running(&self, r: &RunInfo) -> bool {
        self.live.contains(&r.session)
    }
}

fn subscription(_a: &App) -> Subscription<Msg> {
    Subscription::batch([
        iced::time::every(Duration::from_secs(2)).map(|_| Msg::Tick),
        kit::win_events().map(Msg::Ev),
        theme::watch().map(Msg::Look),
    ])
}

fn update(a: &mut App, m: Msg) -> Task<Msg> {
    match m {
        Msg::Look(m) => a.mode = m,
        Msg::Ev(kit::WinEvent::Escape) => {
            if a.draft.is_some() {
                a.draft = None;
            } else {
                a.page = None;
            }
        }
        Msg::Ev(_) => {}
        Msg::Win(w) => return kit::win_task(w),
        Msg::Tick => a.reload(),
        Msg::Open(id) => a.open(&id),
        Msg::Back => {
            a.page = None;
            a.draft = None;
        }
        Msg::Run(id) => {
            a.status = "starting".into();
            let task = blocking({
                let id = id.clone();
                move || trip::daemon::run_tripper(&id).map_err(|e| format!("{e:#}"))
            });
            return Task::perform(task, move |r| Msg::Ran(id.clone(), r));
        }
        Msg::Ran(id, r) => {
            a.status = match r {
                Ok(_) => String::new(),
                Err(e) => e,
            };
            a.reload();
            if let Some(pg) = &mut a.page
                && pg.id == id
            {
                pg.sel = 0;
                pg.stamp = u64::MAX;
                a.load_trace();
            }
        }
        Msg::New => {
            a.draft = Some(Draft {
                id: String::new(),
                name: String::new(),
                description: String::new(),
                schedule: String::new(),
                tools: String::new(),
                prompt: text_editor::Content::new(),
                error: String::new(),
            });
        }
        Msg::Edit(id) => {
            if let Some(t) = trippers::load(&id) {
                a.draft = Some(Draft {
                    id: t.id.clone(),
                    name: t.name,
                    description: t.description,
                    schedule: t.schedule,
                    tools: t.tools.join(" "),
                    prompt: text_editor::Content::with_text(&t.prompt),
                    error: String::new(),
                });
            }
        }
        Msg::Set(f, v) => {
            if let Some(d) = &mut a.draft {
                match f {
                    Field::Name => d.name = v,
                    Field::Description => d.description = v,
                    Field::Schedule => d.schedule = v,
                    Field::Tools => d.tools = v,
                }
                d.error.clear();
            }
        }
        Msg::Prompt(action) => {
            if let Some(d) = &mut a.draft {
                d.prompt.perform(action);
            }
        }
        Msg::Save => {
            let Some(d) = &mut a.draft else { return Task::none() };
            let old = trippers::load(&d.id).unwrap_or_default();
            let mut t = Tripper {
                id: d.id.clone(),
                name: d.name.trim().to_string(),
                description: d.description.trim().to_string(),
                prompt: d.prompt.text().trim().to_string(),
                schedule: d.schedule.trim().to_string(),
                tools: d.tools.split([' ', ',']).filter(|w| !w.is_empty()).map(String::from).collect(),
                created: old.created,
            };
            match trippers::save(&mut t) {
                Ok(id) => {
                    a.draft = None;
                    a.open(&id);
                }
                Err(e) => d.error = format!("{e:#}"),
            }
        }
        Msg::Cancel => a.draft = None,
        Msg::DeleteAsk => {
            if let Some(pg) = &mut a.page {
                pg.confirm_delete = !pg.confirm_delete;
            }
        }
        Msg::Delete(id) => {
            if let Err(e) = trippers::remove(&id) {
                a.status = format!("{e:#}");
            }
            a.page = None;
            a.reload();
        }
        Msg::PickRun(i) => {
            if let Some(pg) = &mut a.page {
                pg.sel = i;
                pg.stamp = u64::MAX;
            }
            a.load_trace();
        }
        Msg::OpenInAsk(sid) => {
            let exe = std::env::current_exe().unwrap_or_else(|_| "tripppin-desktop".into());
            let _ = std::process::Command::new(exe)
                .args(["ask", "--chat", &sid])
                .stdin(std::process::Stdio::null())
                .spawn();
        }
        Msg::Trace(m) => {
            if let Some(t) = a.page.as_mut().and_then(|pg| pg.trace.as_mut()) {
                return t.update(m).map(Msg::Trace);
            }
        }
        Msg::Shot(s) => return crate::shot::save(s),
    }
    Task::none()
}

// ---- drawing -------------------------------------------------------------------------------

/// A Tripper's icon: its glyph on a square of inset, ink cells and one accent.
struct Badge {
    glyph: Glyph,
    ink: Color,
    accent: Color,
    ground: Color,
    line: Color,
}

impl<M> canvas::Program<M> for Badge {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        use canvas::{Frame, Path, Stroke};
        let mut f = Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height);
        f.fill_rectangle(iced::Point::ORIGIN, iced::Size::new(side, side), self.ground);
        f.stroke(
            &Path::rectangle(iced::Point::new(0.5, 0.5), iced::Size::new(side - 1.0, side - 1.0)),
            Stroke::default().with_color(self.line).with_width(1.0),
        );
        let n = self.glyph.n as f32;
        // A margin of one cell all round; cells keep a hairline gap so the grid reads.
        let cell = (side / (n + 2.0)).floor();
        let off = ((side - cell * n) / 2.0).floor();
        let gap = (cell * 0.08).max(1.0);
        for y in 0..self.glyph.n {
            for x in 0..self.glyph.n {
                let c = match self.glyph.at(x, y) {
                    1 => self.ink,
                    2 => self.accent,
                    _ => continue,
                };
                f.fill_rectangle(
                    iced::Point::new(off + x as f32 * cell + gap / 2.0, off + y as f32 * cell + gap / 2.0),
                    iced::Size::new(cell - gap, cell - gap),
                    c,
                );
            }
        }
        vec![f.into_geometry()]
    }
}

fn badge<'a>(id: &str, size: f32, p: &'static Palette) -> El<'a, Msg> {
    let b = Badge { glyph: Glyph::of(id), ink: p.text, accent: p.signal, ground: p.inset, line: p.line };
    canvas(b).width(size).height(size).into()
}

/// A printed bar code from the id: decoration, but the same id always prints the same bars.
struct Code {
    seed: u64,
    ink: Color,
}

impl<M> canvas::Program<M> for Code {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut f = canvas::Frame::new(renderer, bounds.size());
        let mut h = self.seed | 1;
        let mut x = 0.0;
        let mut dark = true;
        while x < bounds.width {
            h ^= h << 13;
            h ^= h >> 7;
            h ^= h << 17;
            let w = 1.0 + (h % 3) as f32;
            if dark {
                f.fill_rectangle(iced::Point::new(x, 0.0), iced::Size::new(w, bounds.height), self.ink);
            }
            x += w;
            dark = !dark;
        }
        vec![f.into_geometry()]
    }
}

fn code<'a>(id: &str, w: f32, h: f32, p: &'static Palette) -> El<'a, Msg> {
    canvas(Code { seed: trippers::fnv(id), ink: p.muted }).width(w).height(h).into()
}

fn status_color(status: &str, p: &'static Palette) -> Color {
    match status {
        "OK" => p.spark,
        "RUNNING" => p.text,
        "NEVER" => p.dim,
        _ => p.signal,
    }
}

/// A small boxed status word: OK, FAIL, RUNNING, NEEDS YOU.
fn chip<'a>(status: &str, p: &'static Palette) -> El<'a, Msg> {
    let c = status_color(status, p);
    let filled = status == "NEEDS YOU";
    container(text(status.caps()).font(label_bold()).size(theme::T_LABEL - 1.0).color(if filled {
        p.on_signal
    } else {
        c
    }))
    .padding(Padding::from([2, 6]))
    .style(move |_| container::Style {
        background: filled.then_some(Background::Color(c)),
        border: Border { color: c, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    })
    .into()
}

fn when(t: i64) -> String {
    trip::session::when(t.max(0) as u64, trip::session::now_secs())
}

fn last_line<'a>(a: &App, last: Option<&RunInfo>, p: &'static Palette) -> El<'a, Msg> {
    match last {
        Some(r) => row![
            text(theme::shown(when(r.started))).font(label_font()).size(theme::T_LABEL).color(p.text),
            Space::new().width(Length::Fill),
            chip(r.status(a.running(r)), p),
        ]
        .align_y(Alignment::Center)
        .into(),
        None => text(theme::shown("NEVER")).font(label_font()).size(theme::T_LABEL).color(p.dim).into(),
    }
}

fn spec<'a>(k: &str, v: El<'a, Msg>, p: &'static Palette) -> El<'a, Msg> {
    row![container(kit::label(k, p)).width(92), container(v).width(Length::Fill)]
        .align_y(Alignment::Center)
        .padding(Padding::from([9, 16]))
        .into()
}

/// One ID card.
fn card<'a>(a: &'a App, c: &'a Card, p: &'static Palette) -> El<'a, Msg> {
    let t = &c.t;
    let short = t.id.rsplit('-').next().unwrap_or("").to_uppercase();
    // The slot a lanyard clip goes through.
    let slot = container(Space::new().width(44).height(6)).style(move |_| container::Style {
        background: Some(Background::Color(p.ground)),
        border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    let top = row![
        kit::label_c("TRIPPER", p.spark),
        Space::new().width(Length::Fill),
        container(slot).center_x(Length::Shrink),
        Space::new().width(Length::Fill),
        kit::mono(format!("№ {short}"), theme::T_LABEL, p.muted),
    ]
    .align_y(Alignment::Center)
    .padding(Padding::from([12, 16]));
    let face = column![
        container(badge(&t.id, 128.0, p)).center_x(Length::Fill).padding(Padding::from([10, 0])),
        text(&t.name).font(theme::ui_bold()).size(theme::T_H1).color(p.text).wrapping(text::Wrapping::WordOrGlyph),
        text(kit::ellipsize(if t.description.is_empty() { &t.prompt } else { &t.description }, 90))
            .font(theme::ui())
            .size(theme::T_SMALL)
            .color(p.muted)
            .height(40),
    ]
    .spacing(6)
    .padding(Padding::from([0, 16]));
    let open = button(face).padding(0).style(move |_, s| button::Style {
        background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
        ..Default::default()
    });
    let specs = column![
        kit::rule(p.line),
        spec("SCHEDULE", kit::mono(trippers::describe_schedule(&t.schedule), theme::T_LABEL, p.text), p),
        kit::rule(p.line),
        spec("LAST RUN", last_line(a, c.last.as_ref(), p), p),
        kit::rule(p.line),
    ];
    let busy = c.last.as_ref().is_some_and(|r| a.running(r));
    let foot = row![
        kit::key(if busy { "Running" } else { "Run" }, Key::Signal, (!busy).then(|| Msg::Run(t.id.clone())), p),
        Space::new().width(Length::Fill),
        code(&t.id, 96.0, 22.0, p),
    ]
    .align_y(Alignment::Center)
    .padding(Padding::from([12, 16]));
    let body = column![
        top,
        kit::rule(p.line),
        open.on_press(Msg::Open(t.id.clone())),
        Space::new().height(Length::Fill),
        specs,
        foot
    ];
    container(body)
        .width(CARD_W)
        .height(CARD_H)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.raised)),
            border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .into()
}

/// The empty card that makes a new one.
fn new_card<'a>(p: &'static Palette) -> El<'a, Msg> {
    let face = column![
        kit::icon(kit::Icon::Plus, 28.0, p.muted),
        kit::label("New tripper", p),
        text("An agent of your own: give it a name, instructions and a schedule.")
            .font(theme::ui())
            .size(theme::T_SMALL)
            .color(p.dim)
            .align_x(Alignment::Center),
    ]
    .spacing(12)
    .align_x(Alignment::Center)
    .padding(32);
    button(container(face).center(Length::Fill))
        .width(CARD_W)
        .height(CARD_H)
        .padding(0)
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .on_press(Msg::New)
        .into()
}

fn header<'a>(title: &str, count: String, back: bool, a: &App, p: &'static Palette) -> El<'a, Msg> {
    let mut r = row![].spacing(16).align_y(Alignment::Center);
    if back {
        r = r.push(kit::ikey(kit::Icon::Back, "", Key::Ghost, Some(Msg::Back), p));
    }
    r = r
        .push(text(title.caps()).font(label_bold()).size(theme::T_H2).color(p.text))
        .push(kit::mono(count, theme::T_LABEL, p.muted))
        .push(Space::new().width(Length::Fill));
    if !a.status.is_empty() {
        r = r.push(kit::label_c(kit::ellipsize(&a.status, 80), p.signal));
    }
    if !back {
        r = r.push(kit::ikey(kit::Icon::Plus, "New", Key::Solid, Some(Msg::New), p));
    }
    // The window strip slides down over the top right corner: keep it clear.
    r = r.push(kit::strip_room());
    column![container(r).padding(Padding::from([14, 22])), kit::rule(p.line_strong)].into()
}

fn grid<'a>(a: &'a App, p: &'static Palette) -> El<'a, Msg> {
    let n = a.cards.len();
    let scheduled = a.cards.iter().filter(|c| !matches!(c.t.schedule(), trippers::Schedule::Manual)).count();
    let head = header("Trippers", format!("{n} AGENTS · {scheduled} SCHEDULED"), false, a, p);
    let body = iced::widget::responsive(move |size| {
        let cols = (((size.width - GAP) / (CARD_W + GAP)).floor() as usize).max(1);
        let mut cards: Vec<El<'a, Msg>> = a.cards.iter().map(|c| card(a, c, p)).collect();
        cards.push(new_card(p));
        let mut col = column![].spacing(GAP).padding(GAP);
        let mut it = cards.into_iter().peekable();
        while it.peek().is_some() {
            let mut r = row![].spacing(GAP);
            for _ in 0..cols {
                if let Some(c) = it.next() {
                    r = r.push(c);
                }
            }
            col = col.push(r);
        }
        scrollable(col).width(Length::Fill).height(Length::Fill).into()
    });
    column![head, body].into()
}

fn page<'a>(a: &'a App, pg: &'a Page, p: &'static Palette) -> El<'a, Msg> {
    let Some(c) = a.card(&pg.id) else { return grid(a, p) };
    let t = &c.t;
    let busy = pg.runs.first().is_some_and(|r| a.running(r));
    let head = header(&t.name, format!("{} RUNS", pg.runs.len()), true, a, p);
    let tools = if t.tools.is_empty() { "EVERY TOOL".to_string() } else { t.tools.join(" ").to_uppercase() };
    let mut keys = row![
        kit::key(if busy { "Running" } else { "Run now" }, Key::Signal, (!busy).then(|| Msg::Run(t.id.clone())), p),
        kit::key("Edit", Key::Ghost, Some(Msg::Edit(t.id.clone())), p),
        kit::key("Delete", Key::Ghost, Some(Msg::DeleteAsk), p),
    ]
    .spacing(8);
    if pg.confirm_delete {
        keys = row![
            kit::label_c("Delete it and its runs?", p.signal),
            Space::new().width(Length::Fill),
            kit::key("Delete", Key::Signal, Some(Msg::Delete(t.id.clone())), p),
            kit::key("Keep", Key::Ghost, Some(Msg::DeleteAsk), p),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
    }
    let id_line = row![
        kit::label_c("TRIPPER", p.spark),
        Space::new().width(Length::Fill),
        kit::mono(format!("№ {}", t.id.to_uppercase()), theme::T_LABEL, p.muted)
    ];
    let side_top = column![
        id_line,
        container(badge(&t.id, 168.0, p)).center_x(Length::Fill).padding(Padding::from([6, 0])),
        text(&t.name).font(theme::ui_bold()).size(theme::T_H1).color(p.text),
        text(&t.description).font(theme::ui()).size(theme::T_SMALL).color(p.muted),
        code(&t.id, SIDE_W - 44.0, 18.0, p),
    ]
    .spacing(10)
    .padding(Padding::from([18, 22]));
    let mut hist = column![];
    for (i, r) in pg.runs.iter().enumerate() {
        let on = i == pg.sel;
        let line = row![
            kit::mono(format!("{:02}", pg.runs.len() - i), theme::T_LABEL, p.dim),
            text(theme::shown(when(r.started))).font(label_font()).size(theme::T_LABEL).color(p.text).width(110),
            text(theme::shown(kit::ellipsize(&r.trigger, 22)))
                .font(label_font())
                .size(theme::T_LABEL)
                .color(p.muted)
                .width(Length::Fill),
            chip(r.status(a.running(r)), p),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        hist = hist.push(
            button(container(line).padding(Padding::from([9, 22])))
                .padding(0)
                .width(Length::Fill)
                .style(move |_, s| button::Style {
                    background: if on {
                        Some(Background::Color(p.inset))
                    } else {
                        matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised))
                    },
                    border: Border {
                        color: if on { p.signal } else { Color::TRANSPARENT },
                        width: 0.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                })
                .on_press(Msg::PickRun(i)),
        );
        hist = hist.push(kit::rule(p.line));
    }
    if pg.runs.is_empty() {
        hist = hist.push(container(kit::label("No runs yet", p)).padding(22));
    }
    let side = column![
        side_top,
        kit::rule(p.line),
        spec("SCHEDULE", kit::mono(trippers::describe_schedule(&t.schedule), theme::T_LABEL, p.text), p),
        kit::rule(p.line),
        spec("TOOLS", kit::mono(kit::ellipsize(&tools, 34), theme::T_LABEL, p.text), p),
        kit::rule(p.line),
        container(keys).padding(Padding::from([14, 16])),
        kit::rule(p.line_strong),
        container(kit::label("Run history", p)).padding(Padding::from([12, 22])),
        kit::rule(p.line),
        scrollable(hist).height(Length::Fill),
    ]
    .width(SIDE_W);
    let right: El<'a, Msg> = match (pg.runs.get(pg.sel), &pg.trace) {
        (Some(r), Some(trace)) => {
            let status = r.status(a.running(r));
            let bar = row![
                kit::label(format!("Run {:02}", pg.runs.len() - pg.sel), p),
                kit::mono(theme::shown(format!("{} · {}", when(r.started), r.trigger)), theme::T_LABEL, p.muted),
                chip(status, p),
                Space::new().width(Length::Fill),
                kit::key(
                    if status == "NEEDS YOU" { "Review in Ask" } else { "Open in Ask" },
                    if status == "NEEDS YOU" { Key::Signal } else { Key::Ghost },
                    Some(Msg::OpenInAsk(r.session.clone())),
                    p
                ),
            ]
            .spacing(14)
            .align_y(Alignment::Center);
            column![
                container(bar).padding(Padding::from([12, 22])),
                kit::rule(p.line),
                container(trace.view(p).map(Msg::Trace)).padding(Padding::from([18, 22])).height(Length::Fill),
            ]
            .into()
        }
        _ => container(kit::label("Run it to see its steps here", p)).center(Length::Fill).into(),
    };
    column![head, row![side, kit::vrule(p.line_strong), right].height(Length::Fill)].into()
}

fn input<'a>(label: &str, hint: &str, value: &str, f: Field, p: &'static Palette) -> El<'a, Msg> {
    let field = text_input(hint, value)
        .on_input(move |v| Msg::Set(f.clone(), v))
        .font(theme::ui())
        .size(theme::T_BODY)
        .padding(Padding::from([10, 12]))
        .style(move |_, _| text_input::Style {
            background: Background::Color(p.inset),
            border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
            icon: p.muted,
            placeholder: p.dim,
            value: p.text,
            selection: Color { a: 0.35, ..p.signal },
        });
    column![kit::label(label, p), field].spacing(8).into()
}

fn form<'a>(a: &'a App, d: &'a Draft, p: &'static Palette) -> El<'a, Msg> {
    let title = if d.id.is_empty() { "New tripper" } else { "Edit tripper" };
    let head = header(title, if d.id.is_empty() { String::new() } else { d.id.to_uppercase() }, true, a, p);
    let presets = ["", "every 2m", "every 1h", "daily 09:00", "weekdays 08:30"].map(|s| {
        let label = if s.is_empty() { "By hand" } else { s };
        let on = d.schedule.trim() == s;
        kit::key(label, if on { Key::Solid } else { Key::Ghost }, Some(Msg::Set(Field::Schedule, s.into())), p)
    });
    let schedule_ok = trippers::parse_schedule(&d.schedule);
    let prompt = text_editor(&d.prompt)
        .on_action(Msg::Prompt)
        .placeholder("What it does, step by step. It runs on its own, so say what to report.")
        .font(theme::ui())
        .size(theme::T_BODY)
        .height(220)
        .padding(12)
        .style(move |_, _| text_editor::Style {
            background: Background::Color(p.inset),
            border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
            placeholder: p.dim,
            value: p.text,
            selection: Color { a: 0.35, ..p.signal },
        });
    let preview_id = if d.id.is_empty() { format!("{}-preview", d.name) } else { d.id.clone() };
    let left = column![
        input("Name", "Morning brief", &d.name, Field::Name, p),
        input("Description", "One line: what it is for", &d.description, Field::Description, p),
        column![
            kit::label("Schedule", p),
            row(presets).spacing(6).wrap(),
            input(
                "",
                "by hand · every 2m · daily 09:00 · weekdays 08:30 · cron 0 9 * * 1-5 · when battery<20",
                &d.schedule,
                Field::Schedule,
                p
            ),
            match &schedule_ok {
                Ok(_) => kit::label_c(trippers::describe_schedule(&d.schedule), p.spark),
                Err(e) => kit::label_c(e, p.signal),
            },
        ]
        .spacing(8),
        input("Tools", "blank: every tool · or e.g. web_search web_read spawn_agent", &d.tools, Field::Tools, p),
        column![kit::label("Instructions", p), prompt].spacing(8),
        row![
            kit::key("Save", Key::Signal, Some(Msg::Save), p),
            kit::key("Cancel", Key::Ghost, Some(Msg::Cancel), p),
            kit::label_c(&d.error, p.signal),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(20)
    .max_width(720);
    let preview = column![
        kit::label("Badge", p),
        badge(&preview_id, 168.0, p),
        kit::label_c(if d.id.is_empty() { "Drawn from its id when saved" } else { "Drawn from its id" }, p.dim),
    ]
    .spacing(12);
    column![head, scrollable(row![left, preview].spacing(48).padding(Padding::from([24, 28]))).height(Length::Fill)]
        .into()
}

fn view(a: &App) -> El<'_, Msg> {
    let p = a.mode.palette();
    let body = iced::widget::responsive(move |size| {
        if kit::is_tiny(size) {
            return kit::tiny(kit::Icon::Spark, "Trippers", Msg::Win, p);
        }
        match (&a.draft, &a.page) {
            (Some(d), _) => form(a, d, p),
            (None, Some(pg)) => page(a, pg, p),
            _ => grid(a, p),
        }
    });
    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.panel)), ..Default::default() })
        .into()
}
