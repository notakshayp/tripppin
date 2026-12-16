//! Trippers: the person's own agents, shown as a plain list. Each row shows purpose, schedule,
//! last run and actions; a row opens its page, with run history and each run's full trace, and a
//! form to make or change one. Runs happen in tripd (`trip::daemon::run_tripper`), so they
//! carry on when this window closes; this app only reads their files.

use crate::ask;
use crate::kit::{self, El, Key};
use crate::theme::{self, Mode, Palette, label_font};
use iced::futures::channel::oneshot;
use iced::widget::{Space, button, column, container, row, svg, text, text_editor, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, Task, window};
use std::time::Duration;
use trip::trippers::{self, RunInfo, Tripper};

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
    StepField(bool),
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
    PickRun(String),
    ShowRuns,
    OpenInAsk(String),
    Trace(ask::Msg),
    Shot(window::Screenshot),
}

/// One row: the Tripper and its newest run.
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
    show_runs: bool,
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
    invalid: Option<&'static str>,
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
            pg.sel = chosen.and_then(|f| runs.iter().position(|r| r.file == f)).unwrap_or_else(|| {
                pg.stamp = u64::MAX;
                0
            });
            pg.runs = runs;
            self.load_trace();
        }
    }

    fn open(&mut self, id: &str) {
        self.draft = None;
        self.page = Some(Page {
            id: id.into(),
            runs: Vec::new(),
            sel: 0,
            trace: None,
            stamp: u64::MAX,
            confirm_delete: false,
            show_runs: false,
        });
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
        kit::form_tabs().map(Msg::StepField),
        theme::watch().map(Msg::Look),
    ])
}

fn update(a: &mut App, m: Msg) -> Task<Msg> {
    match m {
        Msg::StepField(backward) => return kit::step_field(backward),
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
                pg.show_runs = false;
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
                invalid: None,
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
                    invalid: None,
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
                if action.is_edit() {
                    d.error.clear();
                }
                d.prompt.perform(action);
            }
        }
        Msg::Save => {
            let Some(d) = &mut a.draft else { return Task::none() };
            d.invalid = None;
            let missing_name = d.name.trim().is_empty();
            let bad_schedule = trippers::parse_schedule(&d.schedule).is_err();
            if missing_name || bad_schedule || d.prompt.text().trim().is_empty() {
                let (target, y) = if missing_name {
                    ("trip-name", 0.)
                } else if bad_schedule {
                    ("trip-schedule", 0.5)
                } else {
                    ("trip-instructions", 1.)
                };
                d.invalid = Some(target);
                return Task::batch([
                    iced::widget::operation::snap_to(
                        "trip-form",
                        iced::widget::scrollable::RelativeOffset { x: None, y: Some(y) },
                    ),
                    iced::widget::operation::focus(target),
                ]);
            }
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
        Msg::ShowRuns => {
            if let Some(pg) = &mut a.page {
                pg.show_runs = true;
            }
        }
        Msg::PickRun(sid) => {
            if let Some(pg) = &mut a.page
                && let Some(i) = pg.runs.iter().position(|r| r.session == sid)
            {
                pg.sel = i;
                pg.show_runs = false;
                pg.stamp = u64::MAX;
            }
            a.load_trace();
            if let Some(trace) = a.page.as_ref().and_then(|page| page.trace.as_ref()) {
                return trace.start_of_run().map(Msg::Trace);
            }
        }
        Msg::OpenInAsk(sid) => {
            let exe = std::env::current_exe().unwrap_or_else(|_| "tripppin-desktop".into());
            match std::process::Command::new(exe)
                .args(["ask", "--chat", &sid])
                .stdin(std::process::Stdio::null())
                .spawn()
            {
                Ok(mut child) => {
                    a.status.clear();
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                Err(e) => a.status = format!("Could not launch Ask · {e}"),
            }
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

/// The same pixel glyph follows a Tripper's ID through renames and edits.
fn badge<'a>(_name: &str, id: &str, size: f32, p: &'static Palette) -> El<'a, Msg> {
    let glyph = trippers::Glyph::of(id);
    let hex = |c: iced::Color| {
        let [r, g, b, _] = c.into_rgba8();
        format!("#{r:02x}{g:02x}{b:02x}")
    };
    let bg = hex(p.raised);
    let fg = hex(p.text);
    let accent = hex(p.signal);
    let n = glyph.n;
    let unit = 36.0 / n as f32;
    let offset = 6.0;
    let mut xml = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><rect width="48" height="48" rx="13" fill="{bg}"/>"##
    );
    for y in 0..n {
        for x in 0..n {
            let v = glyph.at(x, y);
            if v == 0 {
                continue;
            }
            let fill = if v == 2 { &accent } else { &fg };
            let px = offset + (x as f32 + 0.06) * unit;
            let py = offset + (y as f32 + 0.06) * unit;
            let side = unit * 0.88;
            let radius = unit * 0.16;
            xml.push_str(&format!(
                r##"<rect x="{px}" y="{py}" width="{side}" height="{side}" rx="{radius}" fill="{fill}"/>"##
            ));
        }
    }
    xml.push_str("</svg>");
    svg(svg::Handle::from_memory(xml.into_bytes())).width(size).height(size).into()
}

fn status_color(status: &str, p: &'static Palette) -> Color {
    match status {
        "OK" => p.spark,
        "RUNNING" => p.warning,
        "NEVER" => p.dim,
        _ => p.danger,
    }
}

/// A quiet status indicator.
fn chip<'a>(status: &str, p: &'static Palette) -> El<'a, Msg> {
    let c = status_color(status, p);
    let word = match status {
        "OK" => "Done",
        "FAIL" => "Failed",
        "NEEDS YOU" => "Needs review",
        "CUT OFF" => "Interrupted",
        "RUNNING" => "Running",
        _ => "No runs",
    };
    row![kit::led(c, 7.0), text(word).font(theme::ui()).size(theme::T_LABEL).color(c),]
        .spacing(7)
        .align_y(Alignment::Center)
        .into()
}

fn when(t: i64) -> String {
    trip::session::when(t.max(0) as u64, trip::session::now_secs())
}

fn spec<'a>(k: &str, v: El<'a, Msg>, p: &'static Palette) -> El<'a, Msg> {
    row![
        container(text(k.to_owned()).font(theme::ui()).size(theme::T_LABEL).color(p.muted)).width(92),
        container(v).width(Length::Fill)
    ]
    .align_y(Alignment::Center)
    .padding(Padding::from([9, 16]))
    .into()
}

/// The name opens details. Running a task always needs its own deliberate click.
fn entry<'a>(a: &'a App, c: &'a Card, p: &'static Palette) -> El<'a, Msg> {
    let t = &c.t;
    let busy = c.last.as_ref().is_some_and(|r| a.running(r));
    let schedule = if t.schedule.trim().is_empty() {
        "Manual".to_owned()
    } else {
        theme::shown(trippers::describe_schedule(&t.schedule))
    };
    let desc = t.description.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut label =
        column![text(&t.name).font(theme::ui_bold()).size(16).color(p.text).wrapping(text::Wrapping::WordOrGlyph)]
            .spacing(4)
            .width(Length::Fill);
    if kit::compact() {
        label = label.push(text(schedule.clone()).size(13).font(theme::ui()).color(p.muted));
    } else if !desc.is_empty() {
        label = label.push(
            text(kit::ellipsize(&desc, 54))
                .size(13)
                .font(theme::ui())
                .color(p.muted)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    let mut identity = row![badge(&t.name, &t.id, 36., p), label].spacing(14).align_y(Alignment::Center);
    if !kit::compact() {
        identity = identity.push(container(kit::body(schedule, p)).width(148));
    }
    if let Some(last) = c.last.as_ref() {
        let state = chip(last.status(busy), p);
        if kit::compact() {
            identity = identity.push(kit::tip(
                kit::led(status_color(last.status(busy), p), 8.),
                format!("{} · {}", last.status(busy), when(last.started)),
                p,
            ));
        } else {
            identity =
                identity.push(container(column![state, kit::label(when(last.started), p)].spacing(3)).width(128));
        }
    } else if !kit::compact() {
        identity = identity.push(Space::new().width(128));
    }
    let open = button(identity.width(Length::Fill))
        .padding([14, 8])
        .width(Length::Fill)
        .style(move |_, status| button::Style {
            background: matches!(status, button::Status::Hovered | button::Status::Pressed)
                .then_some(Background::Color(p.raised)),
            border: iced::border::rounded(8),
            ..Default::default()
        })
        .on_press(Msg::Open(t.id.clone()));
    row![
        open,
        kit::icon_button(kit::Icon::Edit, "Edit Tripper", Some(Msg::Edit(t.id.clone())), p),
        kit::icon_button(
            kit::Icon::Play,
            if busy { "Running" } else { "Run now" },
            (!busy).then(|| Msg::Run(t.id.clone())),
            p
        )
    ]
    .align_y(Alignment::Center)
    .spacing(4)
    .width(Length::Fill)
    .into()
}

fn viewport<'a>(body: impl Into<El<'a, Msg>>, p: &'static Palette) -> El<'a, Msg> {
    let padded = container(body).width(Length::Fill).padding(Padding { top: 10., ..Padding::ZERO });
    edge(kit::scroll(padded).height(Length::Fill).width(Length::Fill).into(), p)
}

/// Keep partial glyphs at the scroll boundary from touching the fixed heading.
/// This layer has no pointer interaction, so the first row remains clickable.
fn edge<'a>(body: El<'a, Msg>, p: &'static Palette) -> El<'a, Msg> {
    let top = container(Space::new()).width(Length::Fill).height(12).style(move |_| {
        let fade = iced::gradient::Linear::new(std::f32::consts::PI)
            .add_stop(0., p.ground)
            .add_stop(0.28, p.ground)
            .add_stop(1., Color { a: 0., ..p.ground });
        container::Style { background: Some(Background::Gradient(fade.into())), ..Default::default() }
    });
    iced::widget::stack![container(body).clip(true).width(Length::Fill).height(Length::Fill), top].into()
}

fn header<'a>(title: &str, count: String, back: bool, a: &App, p: &'static Palette) -> El<'a, Msg> {
    let mut r = row![].spacing(10).align_y(Alignment::Center);
    if back {
        r = r.push(kit::icon_button(
            kit::Icon::Back,
            "Back",
            Some(if a.draft.is_some() { Msg::Cancel } else { Msg::Back }),
            p,
        ));
    }
    let mut label = column![
        text(kit::ellipsize(title, if kit::compact() { 24 } else { 48 }))
            .font(theme::ui_bold())
            .size(theme::T_H1)
            .color(p.text)
    ]
    .spacing(3)
    .width(Length::Fill);
    if !count.is_empty() {
        label = label.push(text(count).font(theme::ui()).size(theme::T_LABEL).color(p.muted));
    }
    r = r.push(label);
    if !back && !a.cards.is_empty() {
        r = r.push(kit::ikey(kit::Icon::Plus, "New Tripper", Key::Signal, Some(Msg::New), p));
    }
    if a.draft.is_some() {
        r = r.push(kit::key("Save", Key::Signal, Some(Msg::Save), p));
    }
    let mut body = column![r].spacing(8);
    if let Some(d) = &a.draft
        && !d.error.is_empty()
    {
        body = body.push(feedback(&format!("Couldn’t save. {}", d.error), p));
    }
    if !a.status.is_empty() {
        body = body.push(kit::label_c(kit::ellipsize(&a.status, 80), p.signal));
    }
    container(body)
        .width(Length::Fill)
        .padding(if kit::compact() { Padding::from([14, 16]) } else { Padding::from([22, 26]) })
        .into()
}

fn grid<'a>(a: &'a App, p: &'static Palette) -> El<'a, Msg> {
    let scheduled = a.cards.iter().filter(|c| !matches!(c.t.schedule(), trippers::Schedule::Manual)).count();
    let head = container(header(
        "Trippers",
        if scheduled == 0 { String::new() } else { format!("{scheduled} scheduled") },
        false,
        a,
        p,
    ))
    .max_width(1168);
    if a.cards.is_empty() {
        let empty = column![
            kit::icon(kit::Icon::Trippers, 36., p.signal),
            kit::heading("Create your first Tripper", 24., p),
            text("Give it a task to run on demand or on a schedule.")
                .font(theme::ui())
                .size(16)
                .color(p.muted)
                .center(),
            kit::ikey(kit::Icon::Plus, "New Tripper", Key::Signal, Some(Msg::New), p)
        ]
        .spacing(18)
        .align_x(Alignment::Center);
        return column![head, container(empty).padding(24).center(Length::Fill)].into();
    }
    let mut list = column![].width(Length::Fill);
    for c in &a.cards {
        list = list.push(kit::rule(p.line)).push(entry(a, c, p));
    }
    let body = container(list).max_width(1168).padding(if kit::compact() { [0, 12] } else { [0, 24] });
    column![container(head).center_x(Length::Fill), viewport(container(body).center_x(Length::Fill), p)]
        .height(Length::Fill)
        .into()
}

fn run_button(id: &str, busy: bool, p: &'static Palette) -> El<'static, Msg> {
    kit::key(if busy { "Running…" } else { "Run now" }, Key::Solid, (!busy).then(|| Msg::Run(id.to_owned())), p)
}

fn page<'a>(a: &'a App, pg: &'a Page, p: &'static Palette) -> El<'a, Msg> {
    let Some(c) = a.card(&pg.id) else { return grid(a, p) };
    let t = &c.t;
    let narrow = kit::compact();
    let busy = pg.runs.first().is_some_and(|r| a.running(r));
    let head = header(
        &t.name,
        match pg.runs.len() {
            0 => String::new(),
            1 => "1 run".into(),
            n => format!("{n} runs"),
        },
        true,
        a,
        p,
    );
    let tools = if t.tools.is_empty() { "All tools".to_string() } else { t.tools.join(", ") };
    let mut keys = row![
        run_button(&t.id, busy, p),
        kit::key("Edit", Key::Ghost, Some(Msg::Edit(t.id.clone())), p),
        kit::key("Delete", Key::Ghost, Some(Msg::DeleteAsk), p),
    ]
    .spacing(6);
    if pg.confirm_delete {
        keys = row![
            kit::label_c("Delete it and its runs?", p.signal),
            Space::new().width(Length::Fill),
            kit::key("Delete", Key::Danger, Some(Msg::Delete(t.id.clone())), p),
            kit::key("Keep", Key::Ghost, Some(Msg::DeleteAsk), p),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
    }
    let side_top = row![
        badge(&t.name, &t.id, 48.0, p),
        text(if t.description.trim().is_empty() {
            kit::ellipsize(t.prompt.trim(), 160)
        } else {
            t.description.clone()
        })
        .font(theme::ui())
        .size(theme::T_BODY)
        .color(p.text)
        .wrapping(text::Wrapping::WordOrGlyph)
        .width(Length::Fill),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .padding(Padding::from([14, 16]));
    let mut hist = column![];
    for (i, r) in pg.runs.iter().enumerate() {
        let on = i == pg.sel;
        let line = row![
            kit::mono(format!("{:02}", pg.runs.len() - i), theme::T_LABEL, p.dim),
            text(theme::shown(when(r.started)))
                .font(theme::ui())
                .size(theme::T_LABEL)
                .color(p.text)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph),
            chip(r.status(a.running(r)), p),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        hist = hist.push(
            button(container(line).padding(Padding::from([10, 12])))
                .padding(0)
                .width(Length::Fill)
                .style(move |_, s| button::Style {
                    background: if on {
                        Some(Background::Color(p.selected()))
                    } else {
                        matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised))
                    },
                    border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 8.0.into() },
                    ..Default::default()
                })
                .on_press(Msg::PickRun(r.session.clone())),
        );
    }
    let overview = column![
        side_top,
        spec(
            "Schedule",
            kit::mono(
                if t.schedule.trim().is_empty() {
                    "Manual".to_string()
                } else {
                    trippers::describe_schedule(&t.schedule)
                },
                theme::T_LABEL,
                p.text
            ),
            p
        ),
        spec(
            "Tools",
            text(tools)
                .font(theme::ui())
                .size(theme::T_LABEL)
                .color(p.text)
                .wrapping(text::Wrapping::WordOrGlyph)
                .into(),
            p
        ),
        container(keys.wrap()).padding(Padding::from([14, 16])),
    ];
    if pg.runs.is_empty() {
        // Until the first run there's just one task to inspect. Avoid two
        // empty history panes and keep the actions with the task description.
        let body = container(overview).padding(Padding::from([0, if narrow { 0 } else { 26 }]));
        let sheet = container(column![head, viewport(body, p)]).max_width(720);
        return container(sheet).center_x(Length::Fill).height(Length::Fill).into();
    }
    let side = column![
        overview,
        kit::rule(p.line_strong),
        container(kit::label("History", p)).padding(Padding::from([12, 22])),
        kit::rule(p.line),
        container(hist.spacing(4)).padding(Padding::from([4, 10])),
    ]
    .width(if narrow { Length::Fill } else { Length::Fixed(SIDE_W) });
    if narrow && pg.show_runs {
        return column![head, viewport(side, p)].into();
    }
    let right: El<'a, Msg> = match (pg.runs.get(pg.sel), &pg.trace) {
        (Some(r), Some(trace)) => {
            let status = r.status(a.running(r));
            let mut bar = row![].spacing(10).align_y(Alignment::Center);
            if narrow {
                bar = bar.push(kit::key("Runs", Key::Ghost, Some(Msg::ShowRuns), p));
            }
            bar = bar.push(Space::new().width(Length::Fill)).push(kit::key(
                if status == "NEEDS YOU" { "Review in Ask" } else { "Open conversation" },
                if status == "NEEDS YOU" { Key::Signal } else { Key::Ghost },
                (!r.session.is_empty()).then(|| Msg::OpenInAsk(r.session.clone())),
                p,
            ));
            let meta = row![
                text(format!(
                    "Run {:02} · {} · {}",
                    pg.runs.len() - pg.sel,
                    when(r.started),
                    kit::ellipsize(&r.trigger, 32)
                ))
                .font(label_font())
                .size(theme::T_LABEL)
                .color(p.muted)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph),
                chip(status, p)
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            let meta: El<'_, Msg> = if narrow {
                column![
                    text(format!(
                        "Run {:02} · {} · {}",
                        pg.runs.len() - pg.sel,
                        when(r.started),
                        kit::ellipsize(&r.trigger, 32)
                    ))
                    .font(label_font())
                    .size(theme::T_LABEL)
                    .color(p.muted)
                    .wrapping(text::Wrapping::WordOrGlyph),
                    chip(status, p)
                ]
                .spacing(6)
                .into()
            } else {
                meta.into()
            };
            column![
                container(column![bar, meta].spacing(10)).padding(Padding::from([10, 16])),
                kit::rule(p.line),
                container(edge(trace.view(p).map(Msg::Trace), p)).padding(Padding::from([18, 22])).height(Length::Fill),
            ]
            .into()
        }
        _ => container(kit::label("Run this Tripper to see its results", p)).center(Length::Fill).into(),
    };
    if narrow {
        return column![head, right].into();
    }
    column![
        head,
        row![container(viewport(side, p)).width(SIDE_W), kit::vrule(p.line_strong), right].height(Length::Fill)
    ]
    .into()
}

fn feedback<'a>(message: &str, p: &'static Palette) -> El<'a, Msg> {
    row![
        kit::icon(kit::Icon::Info, 16., p.danger),
        text(message.to_owned())
            .font(theme::ui())
            .size(15)
            .color(p.text)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill)
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

fn input<'a>(label: &str, hint: &str, value: &str, f: Field, issue: Option<&str>, p: &'static Palette) -> El<'a, Msg> {
    let id = match f {
        Field::Name => "trip-name",
        Field::Schedule => "trip-schedule",
        Field::Description => "trip-description",
        Field::Tools => "trip-tools",
    };
    let invalid = issue.is_some();
    let field = text_input(hint, value)
        .id(id)
        .on_input(move |v| Msg::Set(f.clone(), v))
        .font(theme::ui())
        .size(theme::T_BODY)
        .padding(Padding::from([10, 1]))
        .style(move |_, status| {
            let mut style = kit::field_style(p, status);
            if invalid {
                style.background = kit::field_line(p.danger, true, 38.);
            }
            style
        });
    let mut body = column![field].width(Length::Fill);
    if id == "trip-name" || id == "trip-schedule" {
        let cue = match issue {
            Some(reason) => feedback(reason, p),
            None => Space::new().into(),
        };
        body = body.push(row![Space::new().height(26), container(cue).padding(Padding { top: 5., ..Padding::ZERO })]);
    }
    if label.is_empty() { body.into() } else { form_row(label, body, p) }
}

fn form_row<'a>(title: &str, control: impl Into<El<'a, Msg>>, p: &'static Palette) -> El<'a, Msg> {
    let mut label = row![text(title.to_owned()).size(14).font(theme::ui_bold()).color(p.text)]
        .align_y(Alignment::Center)
        .spacing(8);
    if matches!(title, "Name" | "Instructions") {
        label = label.push(text("Required").size(13).font(theme::ui()).color(p.dim));
    }
    if kit::compact() {
        column![label.wrap(), control.into()].spacing(3).width(Length::Fill).into()
    } else {
        row![
            container(label.wrap()).width(158).padding(Padding { top: 10., ..Padding::ZERO }),
            container(control).width(Length::Fill)
        ]
        .spacing(16)
        .width(Length::Fill)
        .into()
    }
}

fn form<'a>(a: &'a App, d: &'a Draft, p: &'static Palette) -> El<'a, Msg> {
    let title = if d.id.is_empty() { "New Tripper" } else { "Edit Tripper" };
    let head = header(title, String::new(), true, a, p);
    let presets = ["", "every 2m", "every 1h", "daily 09:00", "weekdays 08:30"].map(|s| {
        let label = match s {
            "" => "Manual",
            "every 2m" => "Every 2 min",
            "every 1h" => "Hourly",
            "daily 09:00" => "Daily at 9",
            "weekdays 08:30" => "Weekdays at 8:30",
            _ => s,
        };
        let on = d.schedule.trim() == s;
        kit::key(label, if on { Key::Solid } else { Key::Ghost }, Some(Msg::Set(Field::Schedule, s.into())), p)
    });
    let name_issue =
        (d.invalid == Some("trip-name") && d.name.trim().is_empty()).then_some("Give your Tripper a name.");
    let schedule_issue = trippers::parse_schedule(&d.schedule).err().filter(|_| d.invalid == Some("trip-schedule"));
    let missing_prompt = d.invalid == Some("trip-instructions") && d.prompt.text().trim().is_empty();
    let prompt = text_editor(&d.prompt)
        .id("trip-instructions")
        .on_action(Msg::Prompt)
        .placeholder(if missing_prompt {
            "Describe what this Tripper should do."
        } else {
            "What should this Tripper do and report?"
        })
        .font(theme::ui())
        .size(theme::T_BODY)
        .height(150)
        .padding(Padding::from([10, 1]))
        .style(move |_, status| text_editor::Style {
            background: if missing_prompt {
                kit::field_line(p.danger, true, 150.)
            } else {
                kit::writing_line(
                    p,
                    matches!(status, text_editor::Status::Focused { .. }),
                    matches!(status, text_editor::Status::Hovered),
                    150.,
                )
            },
            border: Border::default(),
            placeholder: if missing_prompt { p.danger } else { p.dim },
            value: p.text,
            selection: Color { a: 0.35, ..p.signal },
        });

    let instructions = prompt;
    let name = input(
        "Name",
        if name_issue.is_some() { "" } else { "e.g. Morning brief" },
        &d.name,
        Field::Name,
        name_issue,
        p,
    );
    let name = if d.id.is_empty() {
        name
    } else {
        row![name, badge(&d.name, &d.id, 36., p)].spacing(16).align_y(Alignment::Center).into()
    };
    let left = column![
        name,
        input("Description", "What does it do?", &d.description, Field::Description, None, p),
        Space::new().height(22),
        form_row(
            "Schedule",
            column![
                row(presets).spacing(6).wrap(),
                input(
                    "",
                    "Custom schedule, e.g. daily 09:00",
                    &d.schedule,
                    Field::Schedule,
                    schedule_issue.as_deref(),
                    p
                ),
            ]
            .spacing(8),
            p
        ),
        input("Tools", "All tools if blank", &d.tools, Field::Tools, None, p),
        Space::new().height(22),
        form_row("Instructions", instructions, p),
    ]
    .spacing(0)
    .width(Length::Fill);
    let inset = if kit::compact() { 16 } else { 26 };
    let fields = container(left).padding(Padding { top: 20., bottom: 24., left: inset as f32, right: inset as f32 });
    let body = edge(kit::scroll(fields).id("trip-form").width(Length::Fill).height(Length::Fill).into(), p);
    let form = container(column![head, body]).width(Length::Fill).max_width(828);
    container(form).center_x(Length::Fill).into()
}

fn view(a: &App) -> El<'_, Msg> {
    let p = a.mode.palette();
    kit::frame("Trippers", kit::Icon::Trippers, app_content(a), Msg::Win, p)
}

fn app_content(a: &App) -> El<'_, Msg> {
    let p = a.mode.palette();
    let body = iced::widget::responsive(move |size| {
        if kit::is_tiny(size) {
            return kit::tiny(kit::Icon::Trippers, "Trippers", Msg::Win, p);
        }
        let compact = size.width < if a.draft.is_some() { 780. } else { 940. };
        kit::set_layout(compact, compact);
        match (&a.draft, &a.page) {
            (Some(d), _) => form(a, d, p),
            (None, Some(pg)) => page(a, pg, p),
            _ => grid(a, p),
        }
    });
    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
        .into()
}
