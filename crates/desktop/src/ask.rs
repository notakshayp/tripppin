//! Ask: chats in numbered tabs. Each tab is its own conversation with its own agent thread, so
//! several can work at once; a square light on the tab says which one needs you.

use crate::kit::{self, El, Key};
use crate::picker;
use crate::spring::Spring;
use crate::theme::Caps;
use crate::theme::{self, Mode, Palette, label_bold, label_font, ui};
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use iced::futures::{SinkExt, StreamExt};
use iced::widget::{
    Space, button, column, container, markdown, mouse_area, opaque, row, scrollable, stack, text, text_editor,
    text_input,
};
use iced::{Alignment, Background, Border, Color, Length, Padding, Subscription, Task, keyboard, window};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use trip::agent::{self, Ui};
use trip::model::{PlanStep, Usage};
use trip::providers::{self, RemoteModel};
use trip::session::{self, Session};
use trip::tools::{Confirm, Decision};

/// The search box in the history list.
const HIST_SEARCH: &str = "history-search";
/// Where the agent starts summarising old turns (see `COMPACT_AT_PERCENT` in the agent).
const SUMMARISES_AT: usize = 85;
const MEMORY_CELLS: usize = 20;
/// Output lines shown under an opened row.
const OUTPUT_LINES: usize = 14;
const COMPOSER: &str = "composer";
/// The note box of "deny, do this instead".
const INSTEAD: &str = "instead";
/// The tab title for a widget chat.
const WIDGET_TITLE: &str = "NEW WIDGET";
/// Ends the hidden brief of a widget chat; what follows is the person's own words.
const WIDGET_ASK: &str = "The person's request: ";
/// Hidden in front of the first message of a widget chat. It matches `widget_create` in the
/// agent's tools (trip/src/tools.rs) and the formats in trip/src/widgetspec.rs and widgetjs.rs.
const WIDGET_BRIEF: &str = "[widget mode] Use widget_create for new widgets or widget_read and widget_update for repairs. \
The widget design skill is supplied with this request. Follow its full design guidance and use the \
widget_create schema for the exact fields. Prefer declarative JSON. Use one primary value, \
Inter typography, sentence case, 8–12 px gaps, no nested cards, and host light and dark colors. \
Use finite sources and sensible refresh intervals. Inspect the returned check once, correct \
reported errors up to twice, then reply briefly.\n";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    /// Waiting for the person's ok.
    Waiting,
    Running,
    Ok,
    Fail,
}

#[derive(Clone, Debug)]
struct ToolRow {
    label: String,
    detail: String,
    full: String,
    status: Status,
    output: String,
    expanded: bool,
}

/// The model's working between steps: its reasoning, or what it wrote beside a tool call.
#[derive(Clone, Debug)]
struct Thought {
    text: String,
    open: bool,
}

#[derive(Clone, Debug)]
enum Kind {
    You(String),
    Text(String),
    Tool(ToolRow),
    Thinking(Thought),
    Note(String),
    Error(String),
}

/// A line of the conversation; `born` drives its fade-and-slide in.
struct Item {
    kind: Kind,
    born: Spring,
    /// Read-only, selectable copies of the text: a reply or message in slot 0; a step's full
    /// detail and its output in slots 0 and 1.
    sel: [text_editor::Content; 2],
    /// Parsed Markdown blocks for AI replies (`Kind::Text`).
    md: Vec<markdown::Item>,
    /// The lengths `sel` was built from, to know when it is stale.
    stamp: (usize, usize),
    /// A reply shown as its plain text, to drag across and copy, instead of formatted.
    raw: bool,
}

impl Kind {
    /// What the COPY key puts on the clipboard.
    fn copy_text(&self) -> String {
        match self {
            Kind::You(s) | Kind::Text(s) | Kind::Note(s) | Kind::Error(s) => s.clone(),
            Kind::Thinking(th) => th.text.trim().to_string(),
            Kind::Tool(t) => {
                let detail = if t.full.trim().is_empty() { &t.detail } else { &t.full };
                format!("{} {}\n{}", t.label, detail, t.output).trim().to_string()
            }
        }
    }
}

impl Item {
    fn new(kind: Kind) -> Self {
        let mut born = Spring::new(0.0);
        born.to(1.0);
        let md = parse_md(&kind);
        Item { kind, born, sel: Default::default(), md, stamp: (usize::MAX, 0), raw: false }
    }
    /// One that was already there (a reopened chat): no entrance.
    fn old(kind: Kind) -> Self {
        let md = parse_md(&kind);
        Item { kind, born: Spring::new(1.0), sel: Default::default(), md, stamp: (usize::MAX, 0), raw: false }
    }

    /// The texts the selectable widgets show.
    fn texts(&self) -> (&str, String) {
        match &self.kind {
            Kind::You(s) | Kind::Text(s) | Kind::Note(s) | Kind::Error(s) => (s.as_str(), String::new()),
            Kind::Thinking(th) if th.open => (th.text.trim(), String::new()),
            Kind::Tool(t) if t.expanded => {
                let full = if t.full.trim() == t.detail.trim() { "" } else { t.full.as_str() };
                let lines: Vec<&str> = t.output.lines().collect();
                (full, lines[lines.len().saturating_sub(OUTPUT_LINES)..].join("\n"))
            }
            _ => Default::default(),
        }
    }

    /// Rebuilds the selectable text when what it shows has changed.
    fn sync(&mut self) {
        let (a, b) = self.texts();
        let stamp = (a.len(), b.len());
        if stamp != self.stamp {
            self.sel = [text_editor::Content::with_text(a), text_editor::Content::with_text(&b)];
            self.md = parse_md(&self.kind);
            self.stamp = stamp;
        }
    }
}

fn parse_md(kind: &Kind) -> Vec<markdown::Item> {
    match kind {
        Kind::Text(s) => markdown::parse(s).collect(),
        _ => Vec::new(),
    }
}

/// What an agent thread tells its tab.
#[derive(Clone, Debug)]
pub enum Ev {
    Text(String),
    Step {
        label: String,
        detail: String,
        full: String,
    },
    Output(String),
    Note(String),
    StepDone(bool),
    Waiting(String),
    Usage(Usage),
    Plan(Vec<PlanStep>),
    Confirm {
        label: String,
        detail: String,
        req: Confirm,
    },
    Result(String),
    /// A piece of the model's working (the thinking trace).
    Reasoning(String),
    /// The model server failed; trying again in this many seconds.
    Retrying(u64),
}

struct Tab {
    id: u64,
    away_from_bottom: bool,
    session: Option<Session>,
    paused: bool,
    control_pending: bool,
    expanded_groups: std::collections::HashSet<usize>,
    items: Vec<Item>,
    plan: Vec<PlanStep>,
    usage: Usage,
    title: String,
    draft: String,
    running: bool,
    /// The last request finished well.
    done: bool,
    waiting: String,
    cancel: Arc<AtomicBool>,
    reply: Option<Sender<Decision>>,
    pending: Option<Confirm>,
    /// The note for "deny, do this instead", while it is being written.
    instead: Option<String>,
    born: Spring,
    focus: Spring,
    /// A widget chat that has not sent its first message (which carries the hidden brief).
    widget_first: bool,
    widget: bool,
    /// When the running step started, for the debug view's timings.
    step_at: Option<Instant>,
    /// The model server failed and is tried again at this time.
    retry_at: Option<Instant>,
    /// When the running request started, for the working indicator's beat.
    since: Instant,
}

impl Tab {
    fn new(id: u64) -> Self {
        let mut born = Spring::new(0.0);
        born.to(1.0);
        Tab {
            id,
            away_from_bottom: false,
            session: None,
            paused: false,
            control_pending: false,
            expanded_groups: Default::default(),
            items: Vec::new(),
            plan: Vec::new(),
            usage: Usage::default(),
            title: String::new(),
            draft: String::new(),
            running: false,
            done: false,
            waiting: String::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            reply: None,
            pending: None,
            instead: None,
            born,
            focus: Spring::new(0.0),
            widget_first: false,
            widget: false,
            step_at: None,
            retry_at: None,
            since: Instant::now(),
        }
    }

    fn toggle_group(&mut self, i: usize) {
        if !self.expanded_groups.remove(&i) {
            self.expanded_groups.insert(i);
        }
    }

    fn sync(&mut self) {
        self.items.iter_mut().for_each(Item::sync);
    }

    /// A tab showing a saved chat: every turn with its steps.
    fn resume(id: u64, s: Session) -> Self {
        let mut t = Tab::new(id);
        t.born = Spring::new(1.0);
        for turn in &s.turns {
            let request = match turn.request.strip_prefix("[widget mode]") {
                Some(rest) => {
                    t.widget = true;
                    rest.rsplit_once(WIDGET_ASK).map_or(rest, |(_, ask)| ask).to_string()
                }
                None => turn.request.clone(),
            };
            t.items.push(Item::old(Kind::You(request)));
            for st in &turn.steps {
                t.items.push(Item::old(Kind::Tool(ToolRow {
                    label: st.tool.clone(),
                    detail: first_line(&st.detail),
                    full: st.detail.clone(),
                    status: match st.ok {
                        Some(true) => Status::Ok,
                        // Still running in tripd (the window was closed and reopened).
                        None if turn.ok.is_none() => Status::Running,
                        _ => Status::Fail,
                    },
                    output: st.output.clone(),
                    expanded: false,
                })));
            }
            if !turn.answer.is_empty() {
                t.items.push(Item::old(Kind::Text(turn.answer.clone())));
            } else if !turn.error.is_empty() {
                t.items.push(Item::old(Kind::Error(turn.error.clone())));
            }
        }
        t.title = if t.widget { WIDGET_TITLE.to_string() } else { s.title().to_string() };
        t.plan = s.plan.clone();
        t.done = s.turns.last().is_some_and(|x| x.ok == Some(true));
        t.session = Some(s);
        t
    }

    fn led(&self, p: &Palette) -> Color {
        if self.pending.is_some() {
            p.signal
        } else if self.running {
            p.text
        } else if self.done {
            p.spark
        } else {
            p.line_strong
        }
    }

    fn moving(&self) -> bool {
        self.born.moving() || self.focus.moving() || self.items.iter().any(|i| i.born.moving())
    }

    fn tick(&mut self, now: Instant) {
        if self.born.moving() {
            self.born.tick(now);
        }
        if self.focus.moving() {
            self.focus.tick(now);
        }
        for i in self.items.iter_mut().filter(|i| i.born.moving()) {
            i.born.tick(now);
        }
    }

    fn last_tool(&mut self) -> Option<&mut ToolRow> {
        self.items.iter_mut().rev().find_map(|i| match &mut i.kind {
            Kind::Tool(t) => Some(t),
            _ => None,
        })
    }

    fn apply(&mut self, ev: Ev) {
        // Debug mode (Settings, About; or `trip debug on`): timings and token counts in the chat.
        if trip::diag::enabled() {
            match &ev {
                Ev::Step { .. } => self.step_at = Some(Instant::now()),
                Ev::StepDone(ok) => {
                    if let Some(t) = self.step_at.take() {
                        let what = self.last_tool().map(|r| r.label.clone()).unwrap_or_default();
                        self.items.push(Item::new(Kind::Note(format!(
                            "debug · {what} {} in {:.2} s",
                            if *ok { "ok" } else { "failed" },
                            t.elapsed().as_secs_f64()
                        ))));
                    }
                }
                Ev::Usage(u) => self.items.push(Item::new(Kind::Note(format!(
                    "debug · read {} ({} cached) · wrote {} · {:.0} tok/s · context {} · session {} in / {} out",
                    u.prompt,
                    u.cached,
                    u.completion,
                    u.tokens_per_sec,
                    u.context,
                    u.session_prompt,
                    u.session_completion
                )))),
                _ => {}
            }
        }
        if !matches!(ev, Ev::Retrying(_) | Ev::Waiting(_)) {
            self.retry_at = None;
        }
        match ev {
            Ev::Reasoning(piece) => match self.items.last_mut().map(|i| &mut i.kind) {
                Some(Kind::Thinking(th)) => th.text.push_str(&piece),
                _ => {
                    if !piece.trim().is_empty() {
                        let text = piece.trim_start().to_string();
                        self.items.push(Item::new(Kind::Thinking(Thought { text, open: false })));
                    }
                }
            },
            Ev::Retrying(secs) => self.retry_at = Some(Instant::now() + Duration::from_secs(secs)),
            // A model that answers without a tool streams its answer as working first: the
            // answer replaces that trace rather than repeating it.
            Ev::Text(piece)
                if matches!(self.items.last().map(|i| &i.kind),
                    Some(Kind::Thinking(th)) if !piece.trim().is_empty() && th.text.trim() == piece.trim()) =>
            {
                self.items.pop();
                self.items.push(Item::new(Kind::Text(piece.trim_start().to_string())));
            }
            Ev::Text(piece) => match self.items.last_mut().map(|i| &mut i.kind) {
                Some(Kind::Text(t)) => t.push_str(&piece),
                _ => {
                    if !piece.trim().is_empty() {
                        self.items.push(Item::new(Kind::Text(piece.trim_start().to_string())));
                    }
                }
            },
            Ev::Step { label, detail, full } => {
                // The plan lives in the sidebar, not the table.
                if matches!(label.as_str(), "plan" | "done") {
                    return;
                }
                // A call that asked first already has its row; the answer reuses it.
                if let Some(Item { kind: Kind::Tool(t), .. }) = self.items.last_mut()
                    && t.status == Status::Waiting
                {
                    t.status = Status::Running;
                    if !full.is_empty() {
                        t.full = full;
                    }
                    return;
                }
                if !matches!(self.items.last().map(|i| &i.kind), Some(Kind::Tool(_))) {
                    self.expanded_groups.insert(self.items.len());
                }
                self.items.push(Item::new(Kind::Tool(ToolRow {
                    label,
                    full: if full.is_empty() { detail.clone() } else { full },
                    detail,
                    status: Status::Running,
                    output: String::new(),
                    expanded: false,
                })));
            }
            Ev::Output(line) => {
                if let Some(t) = self.last_tool()
                    && t.output.len() < 20_000
                {
                    t.output.push_str(&line);
                    t.output.push('\n');
                }
            }
            Ev::Note(text) => self.items.push(Item::new(Kind::Note(text))),
            Ev::StepDone(ok) => {
                if let Some(t) = self.last_tool() {
                    t.status = if ok { Status::Ok } else { Status::Fail };
                }
            }
            Ev::Waiting(w) => self.waiting = w,
            Ev::Usage(u) => self.usage = u,
            Ev::Plan(p) => self.plan = p,
            Ev::Confirm { label, detail, req } => {
                self.items.push(Item::new(Kind::Tool(ToolRow {
                    label,
                    full: detail.clone(),
                    detail,
                    status: Status::Waiting,
                    output: String::new(),
                    expanded: false,
                })));
                self.pending = Some(req);
            }
            Ev::Result(text) => {
                if let Some(t) = self.last_tool() {
                    t.output = text;
                }
            }
        }
    }

    fn finish(&mut self, session: Session, result: Result<String, String>) {
        self.running = false;
        self.pending = None;
        self.reply = None;
        self.waiting.clear();
        self.retry_at = None;
        self.session = Some(session);
        for i in self.items.iter_mut() {
            if let Kind::Tool(t) = &mut i.kind
                && matches!(t.status, Status::Running | Status::Waiting)
            {
                t.status = Status::Fail;
            }
        }
        self.done = result.is_ok();
        match result {
            Ok(answer) => {
                // Answers normally stream in as text; add it when nothing did.
                let streamed = self
                    .items
                    .iter()
                    .rev()
                    .take_while(|i| !matches!(i.kind, Kind::You(_)))
                    .any(|i| matches!(i.kind, Kind::Text(_)));
                if !streamed && !answer.trim().is_empty() {
                    self.items.push(Item::new(Kind::Text(answer)));
                }
            }
            Err(e) if e == "stopped" => {}
            Err(e) => self.items.push(Item::new(Kind::Error(e))),
        }
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").to_string()
}

/// A tab's name: the first request, cut short.
fn short_title(s: &str) -> String {
    let t: String = s.split_whitespace().collect::<Vec<_>>().join(" ").caps();
    if t.chars().count() > 18 { format!("{}…", t.chars().take(17).collect::<String>().trim_end()) } else { t }
}

/// How many of the memory cells are lit, and the share of the context used.
fn memory(u: &Usage) -> (usize, usize) {
    if u.context == 0 {
        return (0, 0);
    }
    let pct = ((u.prompt * 100 + u.context / 2) / u.context).min(100);
    ((pct * MEMORY_CELLS).div_ceil(100), pct)
}

/// `a` with `b` laid over it at `t`; used where a see-through fill renders too strong.
fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgb(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t)
}

fn fade(c: Color, v: f32) -> Color {
    Color { a: c.a * v.clamp(0.0, 1.0), ..c }
}

// --- the bridge from agent threads to the window ---

struct Bus {
    tx: UnboundedSender<Msg>,
    rx: Mutex<Option<UnboundedReceiver<Msg>>>,
}

fn bus() -> &'static Bus {
    static BUS: OnceLock<Bus> = OnceLock::new();
    BUS.get_or_init(|| {
        let (tx, rx) = unbounded();
        Bus { tx, rx: Mutex::new(Some(rx)) }
    })
}

fn bus_stream() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(64, async |mut out| {
        let rx = bus().rx.lock().ok().and_then(|mut r| r.take());
        if let Some(mut rx) = rx {
            while let Some(m) = rx.next().await {
                if out.send(m).await.is_err() {
                    break;
                }
            }
        }
    })
}

struct AgentUi {
    tab: u64,
    answers: Receiver<Decision>,
    cancel: Arc<AtomicBool>,
    full: String,
    /// Collects the events instead of sending them (a run file read back).
    log: Option<std::cell::RefCell<Vec<Ev>>>,
}

/// Marks the tab busy and runs `job` (a request or an attach to tripd) on a thread; its
/// session, as saved, comes back in `Msg::Done`.
fn spawn_agent(
    t: &mut Tab,
    job: impl FnOnce(&AtomicBool, &mut AgentUi, u64) -> (String, anyhow::Result<agent::Done>) + Send + 'static,
) {
    t.running = true;
    t.paused = false;
    t.control_pending = false;
    t.done = false;
    t.since = Instant::now();
    t.waiting = "thinking".into();
    t.cancel = Arc::new(AtomicBool::new(false));
    let (reply_tx, reply_rx) = channel();
    t.reply = Some(reply_tx);
    let (id, cancel) = (t.id, t.cancel.clone());
    let mut ui = AgentUi { tab: id, answers: reply_rx, cancel: cancel.clone(), full: String::new(), log: None };
    std::thread::spawn(move || {
        let (sid, r) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&cancel, &mut ui, id)))
            .unwrap_or_else(|_| {
                (
                    String::new(),
                    Err(anyhow::anyhow!(
                        "Something went wrong inside. Turn on debug logging (trip debug on) and try again."
                    )),
                )
            });
        let session = session::load(&sid).unwrap_or_else(|| Session::new("gui"));
        let r = r.map(|d| d.answer).map_err(|e| format!("{e:#}"));
        let _ = bus().tx.unbounded_send(Msg::Done(id, Box::new(session), r));
    });
}

/// A run's trace drawn the way Ask draws a chat (the Trippers app's run history): the same
/// rows, nested sub-agents, thinking and outputs, read back from tripd's events.
pub struct Trace {
    tab: Tab,
}

impl Trace {
    /// Each selected run is a separate document, even when its viewport is reused.
    pub fn start_of_run(&self) -> Task<Msg> {
        iced::widget::operation::snap_to(scroll_id(self.tab.id), scrollable::RelativeOffset { x: None, y: Some(0.) })
    }

    /// From a run file's JSON lines; `running` while tripd still works on it.
    pub fn from_lines(lines: &[String], running: bool) -> Self {
        let (_tx, rx) = channel();
        let mut ui = AgentUi {
            tab: 0,
            answers: rx,
            cancel: Arc::new(AtomicBool::new(false)),
            full: String::new(),
            log: Some(Default::default()),
        };
        let mut end = None;
        for line in lines {
            match serde_json::from_str::<trip::daemon::Event>(line) {
                Ok(trip::daemon::Event::Done { ok, error, .. }) => end = Some((ok, error)),
                Ok(ev) => trip::daemon::replay(ev, &mut ui),
                Err(_) => {}
            }
        }
        let mut tab = Tab::new(0);
        tab.born = Spring::new(1.0);
        for ev in ui.log.take().map(|l| l.into_inner()).unwrap_or_default() {
            tab.apply(ev);
        }
        for it in tab.items.iter_mut() {
            it.born = Spring::new(1.0);
        }
        tab.running = running && end.is_none();
        if !tab.running {
            tab.pending = None;
            for it in tab.items.iter_mut() {
                if let Kind::Tool(t) = &mut it.kind
                    && t.status == Status::Running
                {
                    t.status = Status::Fail;
                }
            }
        }
        if let Some((false, error)) = end
            && !error.is_empty()
        {
            tab.items.push(Item::old(Kind::Error(error)));
        }
        tab.waiting.clear();
        tab.sync();
        Trace { tab }
    }

    /// Opens rows, selects and copies; the rest of Ask's messages mean nothing here.
    pub fn update(&mut self, m: Msg) -> Task<Msg> {
        match m {
            Msg::Scrolled(_, away) => self.tab.away_from_bottom = away,
            Msg::ScrollBottom => {
                self.tab.away_from_bottom = false;
                return follow_latest(self.tab.id);
            }
            Msg::Activity(i) => self.tab.toggle_group(i),
            Msg::Toggle(i) => match self.tab.items.get_mut(i).map(|x| &mut x.kind) {
                Some(Kind::Tool(t)) => t.expanded = !t.expanded,
                Some(Kind::Thinking(th)) => th.open = !th.open,
                _ => {}
            },
            Msg::Sel(i, slot, action) => {
                if let text_editor::Action::Scroll { lines } = action {
                    return forward_text_scroll(self.tab.id, lines);
                }
                if !action.is_edit()
                    && let Some(it) = self.tab.items.get_mut(i)
                {
                    it.sel[slot].perform(action);
                }
            }
            Msg::CopyItem(i) => {
                if let Some(it) = self.tab.items.get(i) {
                    return iced::clipboard::write(it.kind.copy_text());
                }
            }
            Msg::Raw(i) => {
                if let Some(it) = self.tab.items.get_mut(i) {
                    it.raw = !it.raw;
                }
            }
            Msg::CopyCode(code) => return iced::clipboard::write(code),
            Msg::OpenUrl(url) => open_url(&url),
            _ => {}
        }
        self.tab.sync();
        Task::none()
    }

    pub fn view(&self, p: &'static Palette) -> El<'_, Msg> {
        conversation(&self.tab, Instant::now(), true, p)
    }
}

impl AgentUi {
    fn send(&self, ev: Ev) {
        match &self.log {
            Some(log) => log.borrow_mut().push(ev),
            None => {
                let _ = bus().tx.unbounded_send(Msg::Agent(self.tab, ev));
            }
        }
    }
}

impl Ui for AgentUi {
    fn text(&mut self, piece: &str) {
        self.send(Ev::Text(piece.to_string()));
    }
    fn step(&mut self, label: &str, detail: &str) {
        let full = std::mem::take(&mut self.full);
        self.send(Ev::Step { label: label.to_string(), detail: detail.to_string(), full });
    }
    fn output(&mut self, line: &str) {
        self.send(Ev::Output(line.to_string()));
    }
    fn note(&mut self, text: &str) {
        self.send(Ev::Note(text.to_string()));
    }
    fn step_done(&mut self, ok: bool) {
        self.send(Ev::StepDone(ok));
    }
    fn thinking(&mut self) {
        self.send(Ev::Waiting("thinking".into()));
    }
    fn waiting(&mut self, what: &str) {
        self.send(Ev::Waiting(what.to_string()));
    }
    fn usage(&mut self, usage: &Usage) {
        self.send(Ev::Usage(usage.clone()));
    }
    fn plan(&mut self, steps: &[PlanStep]) {
        self.send(Ev::Plan(steps.to_vec()));
    }
    fn full_detail(&mut self, full: &str) {
        self.full = full.to_string();
    }
    fn confirm(&mut self, label: &str, detail: &str, req: &Confirm) -> Decision {
        self.send(Ev::Confirm { label: label.to_string(), detail: detail.to_string(), req: req.clone() });
        if self.log.is_some() {
            return Decision::Deny;
        }
        // Blocks until the person answers; closing the tab cancels, which denies.
        loop {
            match self.answers.recv_timeout(Duration::from_millis(200)) {
                Ok(d) => return d,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if self.cancel.load(Ordering::Relaxed) {
                        return Decision::Deny;
                    }
                }
                Err(_) => return Decision::Deny,
            }
        }
    }
    fn result(&mut self, text: &str) {
        self.send(Ev::Result(text.to_string()));
    }
    fn reasoning(&mut self, piece: &str) {
        self.send(Ev::Reasoning(piece.to_string()));
    }
    fn retrying(&mut self, secs: u64, _status: u16) {
        self.send(Ev::Retrying(secs));
    }
}

// --- the app ---

#[derive(Clone, Debug)]
pub enum Msg {
    Look(Mode),
    Select(usize),
    TabGrab(usize),
    TabMove(usize, f32, f32),
    TabRelease,
    Scrolled(u64, bool),
    ScrollBottom,
    New,
    Close(usize),
    CloseActive,
    Next,
    Draft(String),
    Send,
    Retry,
    Launch {
        quick: bool,
        draft: Option<String>,
        widget: bool,
        prompt: Option<String>,
        /// A saved chat to open (a Tripper's run, say).
        chat: Option<String>,
    },
    Stop,
    Pause,
    Controlled(u64, String, Result<Control, String>),
    Activity(usize),
    Talk,
    TalkStatus(bool),
    Decide(Decision),
    /// "Deny, do this instead": opens the note, edits it, sends it.
    InsteadOpen,
    InsteadDraft(String),
    InsteadSend,
    Toggle(usize),
    Agent(u64, Ev),
    Done(u64, Box<Session>, Result<String, String>),
    /// tripd gave a new chat its id.
    Started(u64, String),
    Frame(Instant),
    /// Local, deterministic streaming fixture for visual scroll testing.
    StreamDemo,
    Dictate,
    /// A pill from the dictation (only the words matter here).
    Dictated(trip::dictate::Pill),
    Focus(bool),
    Win(kit::Win),
    /// Shows or hides the plan and memory panel.
    Side(bool),
    ExpandInline,
    ModelSettings,
    /// Opens (or closes) the model list over the composer.
    PickOpen,
    PickClose,
    PickTab(usize),
    PickQuery(String),
    PickPref(picker::Pref),
    PickLocals(Vec<trip::models::LocalModel>),
    PickListed(String, Result<Vec<RemoteModel>, String>),
    PickUse(String),
    PickLocal(String),
    PickDone(Result<String, String>),
    Shot(window::Screenshot),
    /// A selection or caret move in a read-only text (item, slot).
    Sel(usize, usize, text_editor::Action),
    CopyItem(usize),
    /// Shows a reply as plain text to select, or formatted again.
    Raw(usize),
    CopyCode(String),
    OpenUrl(String),
    /// Opens or closes the list of past chats.
    HistOpen,
    HistClose,
    HistQuery(String),
    HistListed(Vec<session::Summary>),
    /// Opens a past chat in a tab (or goes to the tab that has it).
    HistPick(String),
    /// Asks "delete this chat?"; `HistDelete` is the yes.
    HistAsk(String),
    HistCancel,
    HistDelete(String),
}

/// The list of past chats over the tab bar.
struct Hist {
    all: Vec<session::Summary>,
    query: String,
    loading: bool,
    /// The chat whose delete is waiting for a yes.
    confirm: Option<String>,
}

/// Where the open tabs are remembered, next to the saved chats.
fn tabs_file() -> std::path::PathBuf {
    let dir = session::dir();
    dir.parent().map(std::path::Path::to_path_buf).unwrap_or(dir).join("ask-tabs.json")
}

/// What `ask-tabs.json` holds: the open chats in tab order, and the one in front.
#[derive(Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct OpenTabs {
    #[serde(default)]
    open: Vec<String>,
    #[serde(default)]
    active: Option<String>,
}

impl OpenTabs {
    fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }
}

/// The model list over the composer: this computer's models, and each connected provider's.
struct Pop {
    sources: Vec<picker::Source>,
    /// 0 is this computer; n is `sources[n - 1]`.
    tab: usize,
    query: String,
    models: Vec<RemoteModel>,
    locals: Vec<trip::models::LocalModel>,
    loading: bool,
    busy: bool,
    note: String,
    /// What answers now, to mark it in the list.
    using: Option<(String, String)>,
}

#[derive(Clone, Debug)]
pub enum Control {
    Pause(bool),
    Steer(String),
}

pub struct Ask {
    talking: bool,
    pop: Option<Pop>,
    mode: Mode,
    tabs: Vec<Tab>,
    active: usize,
    dragging: Option<u64>,
    next_id: u64,
    /// (label, runs on this computer), refreshed when a request starts or ends.
    model: (String, bool),
    has_model: bool,
    /// Whether the window has the keyboard, for `trip dictate` to ask over the socket.
    focused: Arc<AtomicBool>,
    /// Whether this window is the focused one, for the strip colour.
    win_focus: bool,
    /// The last frame's time, for the working indicator.
    now: Instant,
    /// Compact presentation for a fresh quick launch.
    inline: bool,
    /// `None` hides when the active tab has no plan and reveals on wide screens once a plan starts.
    side_open: Option<bool>,
    hist: Option<Hist>,
    /// Whether to remember the open tabs (not for the demo or screenshots).
    remember: bool,
    /// What `ask-tabs.json` holds now, to write only on a change.
    remembered: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct LaunchReq {
    #[serde(default)]
    quick: bool,
    #[serde(default)]
    draft: Option<String>,
    widget: bool,
    prompt: Option<String>,
    #[serde(default)]
    chat: Option<String>,
}

// The dictation receiver uses tripppin-ask.sock and a different protocol.
// Serialise launcher election so two concurrent opens cannot unlink each other's socket.
fn ask_sock_path() -> std::path::PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(trip::paths::cache_dir)
        .join("tripppin-launch.sock")
}

fn hand_off(req: &LaunchReq) -> anyhow::Result<bool> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = ask_sock_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut stream = match std::os::unix::net::UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => {
            if e.kind() == std::io::ErrorKind::ConnectionRefused {
                std::fs::remove_file(&path)?;
            }
            let listener = std::os::unix::net::UnixListener::bind(&path)?;
            trip::paths::private(&path);
            listen_launch(listener);
            return Ok(false);
        }
        Err(e) => return Err(e.into()),
    };
    use std::io::{Read, Write};
    let timeout = Some(std::time::Duration::from_secs(2));
    stream.set_write_timeout(timeout)?;
    stream.set_read_timeout(timeout)?;
    writeln!(stream, "{}", serde_json::to_string(req)?)?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    anyhow::ensure!(ack == [1], "Ask could not accept this request");
    Ok(true)
}

fn listen_launch(listener: std::os::unix::net::UnixListener) {
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Read, Write};
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new((&stream).take(1024 * 1024)).read_line(&mut line).is_ok()
                && let Ok(req) = serde_json::from_str::<LaunchReq>(&line)
                && bus()
                    .tx
                    .unbounded_send(Msg::Launch {
                        quick: req.quick,
                        draft: req.draft,
                        widget: req.widget,
                        prompt: req.prompt,
                        chat: req.chat,
                    })
                    .is_ok()
            {
                let _ = stream.write_all(&[1]);
            }
        }
    });
}

pub fn run(
    prompt: Option<String>,
    widget: bool,
    chat: Option<String>,
    quick: bool,
    draft: Option<String>,
) -> anyhow::Result<()> {
    let singleton = std::env::var_os("TRIPPPIN_ASK_DEMO").is_none()
        && std::env::var_os("TRIPPPIN_ASK_STREAM_DEMO").is_none()
        && crate::shot::target().is_none();
    if singleton
        && hand_off(&LaunchReq { quick, draft: draft.clone(), prompt: prompt.clone(), widget, chat: chat.clone() })?
    {
        #[cfg(target_os = "linux")]
        crate::shell::focus_window("^(Ask)$");
        return Ok(());
    }
    let prompt = std::cell::RefCell::new(prompt);
    iced::application(
        move || {
            let mut a = Ask::start();
            let mut tasks = vec![iced::widget::operation::focus(COMPOSER), crate::shot::take(Msg::Shot)];
            let text = prompt.borrow_mut().take();
            if let Some(sid) = &chat {
                a.open_chat(sid);
            } else {
                tasks.push(a.apply_launch(widget, text, quick, draft.clone()));
            }
            tasks.push(follow_latest(a.tabs[a.active].id));
            a.remember_tabs();
            a.sync();
            (a, Task::batch(tasks))
        },
        update,
        view,
    )
    .title("Ask")
    .theme(|a: &Ask| theme::iced_theme(a.mode))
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
    .window_size(crate::shot::size((1424.0, 740.0)))
    .run()?;
    Ok(())
}

impl Ask {
    fn start() -> Self {
        let mut a = Ask {
            talking: false,
            pop: None,
            mode: Mode::load(),
            tabs: Vec::new(),
            active: 0,
            dragging: None,
            next_id: 0,
            model: trip::models::model_label(),
            has_model: trip::models::has_model(),
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            inline: false,
            side_open: None,
            hist: None,
            remember: std::env::var_os("TRIPPPIN_ASK_DEMO").is_none()
                && std::env::var_os("TRIPPPIN_ASK_STREAM_DEMO").is_none()
                && crate::shot::target().is_none(),
            remembered: String::new(),
        };
        if a.remember {
            a.talking = trip::talk::active();
            trip::dictate::listen_at(trip::dictate::ask_socket_path(), a.focused.clone(), |p| {
                bus().tx.unbounded_send(Msg::Dictated(p)).is_ok()
            });
        }
        if std::env::var_os("TRIPPPIN_ASK_STREAM_DEMO").is_some() {
            let id = a.id();
            let mut t = Tab::new(id);
            t.title = "Scroll test".into();
            t.running = true;
            t.waiting = "Writing".into();
            t.items.push(Item::old(Kind::You("Write a long numbered report.".into())));
            let initial = (1..=30)
                .map(|n| {
                    format!("Section {n:03} · This paragraph remains in place while new text arrives below it.\n\n")
                })
                .collect::<String>();
            t.items.push(Item::old(Kind::Text(initial)));
            a.tabs.push(t);
            a.sync();
            return a;
        }
        if std::env::var_os("TRIPPPIN_ASK_DEMO").is_some() {
            a.demo();
            if let Some(t) = a.tabs.get_mut(a.active) {
                t.focus.set(1.0);
            }
            return a;
        }
        // Only the chats that were open when this window last changed; the rest are in History.
        let open = OpenTabs::parse(&std::fs::read_to_string(tabs_file()).unwrap_or_default());
        let mut front = None;
        for sid in &open.open {
            if a.tabs.iter().any(|t| t.session.as_ref().is_some_and(|s| &s.id == sid)) {
                continue;
            }
            let Some(s) = session::load(sid)
                .filter(|s| &s.id == sid && matches!(s.source.as_str(), "gui" | "tripper") && !s.turns.is_empty())
            else {
                continue;
            };
            if open.active.as_ref() == Some(sid) {
                front = Some(a.tabs.len());
            }
            let id = a.id();
            a.tabs.push(Tab::resume(id, s));
        }
        if let Some(i) = front {
            a.active = i;
        } else {
            // A previously empty tab (or missing saved chat) must not become an unrelated session.
            a.new_tab();
        }
        a.remembered = serde_json::to_string(&open).unwrap_or_default();
        let live = trip::daemon::running();
        for i in 0..a.tabs.len() {
            if a.tabs[i].session.as_ref().is_some_and(|s| live.contains(&s.id)) {
                a.attach(i);
            }
        }
        if let Some(t) = a.tabs.get_mut(a.active) {
            t.focus.set(1.0);
        }
        a
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// The ids of the chats in the tabs (a chat that has not been answered yet has none), as JSON.
    fn open_tabs_json(&self) -> String {
        let ids = |t: &Tab| t.session.as_ref().map(|s| s.id.clone());
        let open = OpenTabs {
            open: self.tabs.iter().filter_map(ids).collect(),
            active: self.tabs.get(self.active).and_then(ids),
        };
        serde_json::to_string(&open).unwrap_or_default()
    }

    /// Writes which chats are open, when that changed.
    fn remember_tabs(&mut self) {
        if !self.remember {
            return;
        }
        let now = self.open_tabs_json();
        if now == self.remembered {
            return;
        }
        let file = tabs_file();
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
        let result = std::fs::OpenOptions::new()
            .mode(0o600)
            .write(true)
            .create_new(true)
            .open(&tmp)
            .and_then(|mut f| f.write_all(now.as_bytes()))
            .and_then(|_| std::fs::rename(&tmp, &file));
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        } else {
            self.remembered = now;
        }
    }

    /// Opens a saved chat in a tab, or goes to the tab that already has it.
    fn open_chat(&mut self, sid: &str) {
        self.inline = false;
        self.hist = None;
        self.pop = None;
        self.side_open = None;
        if let Some(i) = self.tabs.iter().position(|t| t.session.as_ref().is_some_and(|s| s.id == sid)) {
            self.active = i;
            return;
        }
        self.fresh_prompt();
        let t = &mut self.tabs[self.active];
        let Some(s) = session::load(sid).filter(|s| s.id == sid) else {
            t.title = "Conversation unavailable".into();
            t.items.push(Item::old(Kind::Note(
                "This conversation is no longer available. You can still read the original run in Trippers.".into(),
            )));
            return;
        };
        *t = Tab::resume(t.id, s);
        // Still working in tripd (a Tripper waiting for an ok, say): follow it live.
        if trip::daemon::running().iter().any(|r| r == sid) {
            self.attach(self.active);
        }
    }

    fn fresh_prompt(&mut self) {
        let t = &self.tabs[self.active];
        if t.running || t.widget || t.session.is_some() || !t.items.is_empty() || !t.draft.is_empty() {
            self.new_tab();
        }
    }

    fn new_tab(&mut self) {
        self.side_open = None;
        self.hist = None;
        self.pop = None;
        let id = self.id();
        self.tabs.push(Tab::new(id));
        self.active = self.tabs.len() - 1;
    }

    /// Makes the active tab a widget chat.
    fn widget_tab(&mut self) {
        let t = &mut self.tabs[self.active];
        t.widget = true;
        t.widget_first = true;
        t.title = WIDGET_TITLE.to_string();
    }

    fn sync(&mut self) {
        self.tabs.iter_mut().for_each(Tab::sync);
    }

    fn close(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        // Cancelling also denies a question the agent is blocked on.
        self.tabs[i].cancel.store(true, Ordering::Relaxed);
        self.side_open = None;
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.new_tab();
        }
        if i < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len() - 1);
    }

    fn control(&mut self, action: Control) -> Task<Msg> {
        let t = &mut self.tabs[self.active];
        let Some(s) = t.session.as_ref().filter(|_| t.running && !t.control_pending && t.pending.is_none()) else {
            return Task::none();
        };
        let id = t.id;
        let sid = s.id.clone();
        t.control_pending = true;
        picker::work(move || {
            let r = match &action {
                Control::Pause(on) => trip::daemon::pause(&sid, *on),
                Control::Steer(text) => trip::daemon::steer(&sid, text),
            };
            Msg::Controlled(id, sid, r.map(|_| action).map_err(|e| e.to_string()))
        })
    }

    /// Sends the active tab's draft: a slash command, or a request for the agent.
    fn send(&mut self) -> Task<Msg> {
        let text = self.tabs[self.active].draft.trim().to_string();
        if text.is_empty() {
            return Task::none();
        }
        if self.tabs[self.active].running {
            return self.control(Control::Steer(text));
        }
        if let Some(cmd) = text.strip_prefix('/') {
            self.tabs[self.active].draft.clear();
            match cmd.trim() {
                "clear" => {
                    let id = self.tabs[self.active].id;
                    self.tabs[self.active].cancel.store(true, Ordering::Relaxed);
                    self.tabs[self.active] = Tab::new(id);
                }
                "new" => self.new_tab(),
                other => self.tabs[self.active]
                    .items
                    .push(Item::new(Kind::Note(format!("No command /{other}. Try /clear or /new.")))),
            }
            return iced::widget::operation::focus(COMPOSER);
        }
        self.has_model = trip::models::has_model();
        // Nothing could answer: keep what was typed, the notice says why.
        if self.tabs[self.active].running || !self.has_model {
            return Task::none();
        }
        let t = &mut self.tabs[self.active];
        t.draft.clear();
        let sid = t.session.as_ref().map(|s| s.id.clone());
        let sent = if std::mem::take(&mut t.widget_first) {
            format!("{WIDGET_BRIEF}{WIDGET_ASK}{text}")
        } else {
            text.clone()
        };
        if t.title.is_empty() {
            t.title = text.clone();
        }
        t.items.push(Item::new(Kind::You(text)));
        // The agent runs in tripd, so closing this window doesn't stop it.
        spawn_agent(t, move |cancel, ui, id| {
            trip::daemon::run(sid.as_deref(), "gui", &sent, cancel, ui, &mut |s| {
                let _ = bus().tx.unbounded_send(Msg::Started(id, s.to_string()));
            })
        });
        Task::none()
    }

    /// Follows the tab's chat that is still running in tripd (this window was closed and
    /// opened again).
    fn attach(&mut self, i: usize) {
        let Some(sid) = self.tabs[i].session.as_ref().map(|s| s.id.clone()) else { return };
        spawn_agent(&mut self.tabs[i], move |cancel, ui, _| {
            let r = trip::daemon::attach(&sid, cancel, ui);
            (sid, r)
        });
    }

    fn animating(&self) -> bool {
        self.tabs.iter().any(Tab::moving)
    }

    fn show_side(&self, narrow: bool, t: &Tab) -> bool {
        // On narrow screens the pane replaces the conversation. Keep approvals visible.
        if narrow && t.pending.is_some() {
            return false;
        }
        // Completed and reopened conversations keep their reading width by default.
        // The pane remains available explicitly for plans and context usage.
        match self.side_open {
            Some(v) => v,
            None => !narrow && t.running && t.plan.iter().any(|s| !s.settled()),
        }
    }

    fn apply_launch(&mut self, widget: bool, prompt: Option<String>, quick: bool, draft: Option<String>) -> Task<Msg> {
        // Quick launches reuse only an empty tab. Existing conversations remain available
        // through the full Ask view and are never replaced.
        self.inline = quick && !widget;
        if widget || prompt.is_some() || quick || draft.is_some() {
            self.hist = None;
            self.pop = None;
            self.side_open = None;
            self.fresh_prompt();
            if widget {
                self.widget_tab();
            }
        }
        if let Some(text) = draft {
            self.tabs[self.active].draft = text;
            if !widget {
                self.tabs[self.active]
                    .items
                    .push(Item::old(Kind::Note("Review the voice request below. Press Send to run it.".into())));
            }
            return Task::none();
        }
        if let Some(text) = prompt {
            self.tabs[self.active].draft = text;
            return self.send();
        }
        Task::none()
    }

    fn retry_draft(&self) -> Option<String> {
        let t = &self.tabs[self.active];
        if t.running {
            return None;
        }
        if t.session.as_ref().is_some_and(|s| !s.history.is_empty()) {
            return Some("continue".to_string());
        }
        t.items.iter().rev().find_map(|it| match &it.kind {
            Kind::You(s) if !s.trim().is_empty() => Some(s.clone()),
            _ => None,
        })
    }

    fn retry(&mut self) -> Task<Msg> {
        let Some(draft) = self.retry_draft() else {
            return Task::none();
        };
        let t = &mut self.tabs[self.active];
        while matches!(t.items.last().map(|it| &it.kind), Some(Kind::Error(_))) {
            t.items.pop();
        }
        t.draft = draft;
        self.send()
    }

    /// Fills the window with the mock's chats, for screenshots (`TRIPPPIN_ASK_DEMO=1`).
    fn demo(&mut self) {
        let mut chats: Vec<Tab> = ["Apps setup", "Python project", "Fix Wi-Fi", "Plan my week"]
            .iter()
            .map(|n| {
                let id = self.id();
                let mut t = Tab::new(id);
                t.born = Spring::new(1.0);
                t.title = n.to_string();
                t
            })
            .collect();
        chats[1].done = true;
        chats[2].running = true;
        let t = &mut chats[0];
        let step = |l: &str, d: &str, s| {
            Item::old(Kind::Tool(ToolRow {
                label: l.into(),
                detail: d.into(),
                full: d.into(),
                status: s,
                output: String::new(),
                expanded: false,
            }))
        };
        let ask = "Install Bitwarden and Chrome, sign Bitwarden in, and pin both to the dock.";
        t.items.push(Item::old(Kind::You(ask.into())));
        t.items.push(step("plan", "install bitwarden, chromium · sign in · pin", Status::Ok));
        t.items.push(step("pkg.add", "bitwarden chromium", Status::Ok));
        t.items.push(step("open", "Bitwarden · window on screen", Status::Ok));
        t.items.push(step("open", "Google Chrome → Chromium · window on screen", Status::Ok));
        t.items.push(step("dock.pin", "bitwarden, chromium", Status::Ok));
        t.items.push(step("ask", "sign in to Bitwarden", Status::Waiting));
        t.pending = Some(Confirm {
            kind: "settings",
            title:
                "Sign in to Bitwarden as ann@trippp.in. Your master password is typed by you, never seen by the model."
                    .into(),
            lines: Vec::new(),
            pattern: "bitwarden sign-in".into(),
        });
        let plan = ["Install both", "Open both and check", "Pin to the dock", "Sign in to Bitwarden"];
        t.plan = plan
            .iter()
            .enumerate()
            .map(|(i, s)| PlanStep { text: s.to_string(), done: i < 3, blocked: None })
            .collect();
        t.usage = Usage { prompt: 5570, context: 16384, ..Default::default() };
        self.tabs = chats;
        self.sync();
        self.active = 0;
        self.model = ("qwen3.5 4b".into(), true);
        self.has_model = true;
    }
}

fn update(a: &mut Ask, m: Msg) -> Task<Msg> {
    let quiet = matches!(
        m,
        Msg::Scrolled(..) | Msg::ScrollBottom | Msg::Frame(_) | Msg::Look(_) | Msg::Sel(..) | Msg::TabMove(..)
    );
    let previous = a.tabs[a.active].id;
    let follow_event =
        matches!(&m, Msg::Agent(id, _) | Msg::Done(id, ..) if *id == previous) || matches!(&m, Msg::StreamDemo);
    let changed = match &m {
        Msg::Agent(id, _) => Some(*id),
        Msg::StreamDemo => Some(previous),
        _ => None,
    };
    let task = step(a, m);
    let active = &a.tabs[a.active];
    let task = if !active.away_from_bottom && (follow_event || previous != active.id) {
        Task::batch([task, follow_latest(active.id)])
    } else {
        task
    };
    for (i, t) in a.tabs.iter_mut().enumerate() {
        t.focus.to(if i == a.active { 1.0 } else { 0.0 });
    }
    if !quiet {
        if let Some(id) = changed {
            if let Some(t) = a.tabs.iter_mut().find(|t| t.id == id) {
                t.sync();
            }
        } else {
            a.sync();
            a.remember_tabs();
        }
    }
    task
}

fn step(a: &mut Ask, m: Msg) -> Task<Msg> {
    match m {
        Msg::TabGrab(i) if i < a.tabs.len() => {
            a.dragging = Some(a.tabs[i].id);
            return step(a, Msg::Select(i));
        }
        Msg::TabGrab(_) => {}
        Msg::TabRelease => a.dragging = None,
        Msg::Scrolled(id, away) => {
            if let Some(t) = a.tabs.iter_mut().find(|t| t.id == id) {
                t.away_from_bottom = away;
            }
        }
        Msg::ScrollBottom => {
            let t = &mut a.tabs[a.active];
            t.away_from_bottom = false;
            return follow_latest(t.id);
        }
        Msg::TabMove(to, x, width) => {
            if let Some(id) = a.dragging
                && let Some(from) = a.tabs.iter().position(|t| t.id == id)
                && to < a.tabs.len()
                && ((from < to && x > width * 0.5) || (from > to && x < width * 0.5))
            {
                let active_id = a.tabs[a.active].id;
                let tab = a.tabs.remove(from);
                a.tabs.insert(to, tab);
                a.active = a.tabs.iter().position(|t| t.id == active_id).unwrap_or(to);
                a.remember_tabs();
            }
        }
        Msg::Select(i) if i < a.tabs.len() => {
            a.active = i;
            a.side_open = None;
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::Select(_) => {}
        Msg::Look(m) => a.mode = m,
        Msg::New => {
            a.new_tab();
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::Close(i) => a.close(i),
        Msg::CloseActive => a.close(a.active),
        Msg::Next => {
            a.active = (a.active + 1) % a.tabs.len();
            a.side_open = None;
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::Draft(s) => a.tabs[a.active].draft = s,
        Msg::Send => return a.send(),
        Msg::Retry => return a.retry(),
        Msg::Launch { widget, prompt, chat, quick, draft } => {
            if let Some(sid) = chat {
                a.open_chat(&sid);
                return window::oldest().and_then(window::gain_focus);
            }
            let task = a.apply_launch(widget, prompt, quick, draft);
            return Task::batch([
                task,
                window::oldest().and_then(window::gain_focus),
                iced::widget::operation::focus(COMPOSER),
            ]);
        }
        Msg::Activity(i) => a.tabs[a.active].toggle_group(i),
        Msg::Pause => return a.control(Control::Pause(!a.tabs[a.active].paused)),
        Msg::Controlled(id, sid, result) => {
            if let Some(t) = a.tabs.iter_mut().find(|t| t.id == id && t.session.as_ref().is_some_and(|s| s.id == sid)) {
                t.control_pending = false;
                match result {
                    Ok(Control::Pause(on)) => t.paused = on && t.running,
                    Ok(Control::Steer(words)) => {
                        if t.draft.trim() == words {
                            t.draft.clear();
                        }
                        t.items.push(Item::new(Kind::Note(format!("Guidance sent · {words}"))));
                    }
                    Err(e) => t.items.push(Item::new(Kind::Note(format!("Could not update this run · {e}")))),
                }
            }
        }
        Msg::Talk => {
            return picker::work(|| {
                if let Ok(mut child) = std::process::Command::new("trip").arg("talk").spawn() {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    std::thread::sleep(Duration::from_millis(250));
                }
                Msg::TalkStatus(trip::talk::active())
            });
        }
        Msg::TalkStatus(active) => a.talking = active,
        Msg::Stop => {
            let t = &mut a.tabs[a.active];
            if t.running {
                t.cancel.store(true, Ordering::Relaxed);
                t.waiting = "stopping".into();
            }
        }
        Msg::InsteadOpen => {
            a.tabs[a.active].instead = Some(String::new());
            return iced::widget::operation::focus(INSTEAD);
        }
        Msg::InsteadDraft(s) => {
            if let Some(n) = &mut a.tabs[a.active].instead {
                *n = s;
            }
        }
        Msg::InsteadSend => {
            let note = a.tabs[a.active].instead.clone().unwrap_or_default();
            if note.trim().is_empty() {
                return Task::none();
            }
            return step(a, Msg::Decide(Decision::DenyInstead(note)));
        }
        Msg::Decide(d) => {
            let t = &mut a.tabs[a.active];
            t.instead = None;
            if t.pending.take().is_some()
                && let Some(tx) = &t.reply
            {
                let _ = tx.send(d);
            }
        }
        Msg::Toggle(i) => match a.tabs[a.active].items.get_mut(i).map(|x| &mut x.kind) {
            Some(Kind::Tool(t)) => t.expanded = !t.expanded,
            Some(Kind::Thinking(th)) => th.open = !th.open,
            _ => {}
        },
        Msg::Agent(id, ev) => {
            if let Some(t) = a.tabs.iter_mut().find(|t| t.id == id) {
                t.apply(ev);
            }
        }
        Msg::Started(id, sid) => {
            if let Some(t) = a.tabs.iter_mut().find(|t| t.id == id)
                && t.session.as_ref().is_none_or(|s| s.id != sid)
            {
                t.session = session::load(&sid);
            }
        }
        Msg::Done(id, session, result) => {
            if let Some(t) = a.tabs.iter_mut().find(|t| t.id == id) {
                t.finish(*session, result);
            }
            a.model = trip::models::model_label();
            a.has_model = trip::models::has_model();
        }
        Msg::StreamDemo => {
            let t = &mut a.tabs[a.active];
            if t.running {
                let n = t.since.elapsed().as_secs() + 30;
                if n <= 120 {
                    t.apply(Ev::Text(format!(
                        "Section {n:03} · This paragraph remains in place while new text arrives below it.\n\n"
                    )));
                } else {
                    t.running = false;
                    t.done = true;
                }
            }
        }
        Msg::Frame(now) => {
            a.now = now;
            a.tabs.iter_mut().for_each(|t| t.tick(now));
        }
        Msg::Dictate => {
            // Starts or finishes the recording (the shell shows the pill); the words come back
            // over this app's own socket.
            let _ = std::process::Command::new("trip").args(["dictate", "--from-ask"]).spawn();
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::Dictated(trip::dictate::Pill::Text(words)) => {
            let draft = &mut a.tabs[a.active].draft;
            if !draft.is_empty() && !draft.ends_with(' ') {
                draft.push(' ');
            }
            draft.push_str(&words);
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::Dictated(_) => {}
        Msg::Focus(on) => {
            if on && a.remember {
                a.talking = trip::talk::active();
            }
            a.focused.store(on, Ordering::Relaxed);
            a.win_focus = on;
        }
        Msg::Win(kit::Win::Escape) if a.pop.is_some() => {
            a.pop = None;
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::HistOpen => {
            if a.hist.take().is_some() {
                return iced::widget::operation::focus(COMPOSER);
            }
            a.pop = None;
            a.hist = Some(Hist { all: Vec::new(), query: String::new(), loading: true, confirm: None });
            return Task::batch([
                iced::widget::operation::focus(HIST_SEARCH),
                Task::perform(
                    async { session::list(200).into_iter().filter(|s| s.source == "gui").collect::<Vec<_>>() },
                    Msg::HistListed,
                ),
            ]);
        }
        Msg::HistClose => {
            a.hist = None;
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::HistQuery(q) => {
            if let Some(h) = a.hist.as_mut() {
                h.query = q;
                h.confirm = None;
            }
        }
        Msg::HistListed(l) => {
            if let Some(h) = a.hist.as_mut() {
                h.all = l;
                h.loading = false;
            }
        }
        Msg::HistPick(sid) => {
            a.hist = None;
            a.open_chat(&sid);
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::HistAsk(sid) => {
            if let Some(h) = a.hist.as_mut() {
                h.confirm = Some(sid);
            }
        }
        Msg::HistCancel => {
            if let Some(h) = a.hist.as_mut() {
                h.confirm = None;
            }
        }
        Msg::HistDelete(sid) => {
            // A chat in a tab may still be answering and would save itself again: close it first.
            let open = a.tabs.iter().any(|t| t.session.as_ref().is_some_and(|s| s.id == sid));
            if let Some(h) = a.hist.as_mut().filter(|_| !open && !sid.contains('/')) {
                let dir = session::dir();
                let _ = std::fs::remove_file(dir.join(format!("{sid}.json")));
                let _ = std::fs::remove_file(dir.join(format!("{sid}.md")));
                h.all.retain(|s| s.id != sid);
                h.confirm = None;
            }
        }
        Msg::Win(kit::Win::Escape) if a.hist.is_some() => {
            a.hist = None;
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::ExpandInline => {
            a.inline = false;
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::Win(w) => return kit::win_task(w),
        Msg::Side(show) => a.side_open = Some(show),
        Msg::PickOpen => {
            if a.pop.take().is_some() {
                return iced::widget::operation::focus(COMPOSER);
            }
            let sources = picker::sources();
            let using = trip::model::endpoint().map(|e| (e.url, e.model));
            let tab = using.as_ref().and_then(|(u, _)| sources.iter().position(|s| &s.url == u)).map_or(0, |i| i + 1);
            let url = (tab > 0).then(|| sources[tab - 1].url.clone());
            a.pop = Some(Pop {
                sources,
                tab,
                query: String::new(),
                models: Vec::new(),
                locals: Vec::new(),
                loading: url.is_some(),
                busy: false,
                note: String::new(),
                using,
            });
            let mut tasks = vec![
                iced::widget::operation::focus(picker::SEARCH_ID),
                picker::work(|| trip::models::list().unwrap_or_default()).map(Msg::PickLocals),
            ];
            if let Some(url) = url {
                tasks.push(list_models(url));
            }
            return Task::batch(tasks);
        }
        Msg::PickClose => {
            a.pop = None;
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::PickTab(i) => {
            let Some(pop) = a.pop.as_mut() else { return Task::none() };
            pop.tab = i;
            pop.query.clear();
            pop.models.clear();
            pop.note.clear();
            if i > 0 {
                pop.loading = true;
                return list_models(pop.sources[i - 1].url.clone());
            }
            pop.loading = false;
        }
        Msg::PickPref(pref) => picker::apply(pref),
        Msg::PickQuery(q) => {
            if let Some(pop) = a.pop.as_mut() {
                pop.query = q;
            }
        }
        Msg::PickLocals(l) => {
            if let Some(pop) = a.pop.as_mut() {
                pop.locals = l;
            }
        }
        Msg::PickListed(url, r) => {
            let Some(pop) = a.pop.as_mut() else { return Task::none() };
            // A late answer for a tab that is no longer open is dropped.
            if pop.tab == 0 || pop.sources[pop.tab - 1].url != url {
                return Task::none();
            }
            pop.loading = false;
            match r {
                Ok(m) => pop.models = m,
                Err(e) => pop.note = e.lines().next().unwrap_or("").to_string(),
            }
        }
        Msg::PickUse(id) => {
            let Some(pop) = a.pop.as_mut().filter(|p| p.tab > 0 && !p.busy) else { return Task::none() };
            let Some(m) = pop.models.iter().find(|m| m.id == id).cloned() else { return Task::none() };
            let url = pop.sources[pop.tab - 1].url.clone();
            pop.busy = true;
            return picker::work(move || providers::use_model(&url, &m).map(|e| e.model).map_err(|e| format!("{e:#}")))
                .map(Msg::PickDone);
        }
        Msg::PickLocal(id) => {
            let Some(pop) = a.pop.as_mut().filter(|p| !p.busy) else { return Task::none() };
            let Some(t) = pop.locals.iter().find(|m| m.tier.id == id).map(|m| m.tier.clone()) else {
                return Task::none();
            };
            pop.busy = true;
            return picker::work(move || {
                trip::models::activate(&t)
                    .and_then(|()| trip::model::set_endpoint(None))
                    .map(|()| t.model.clone())
                    .map_err(|e| format!("{e:#}"))
            })
            .map(Msg::PickDone);
        }
        Msg::PickDone(r) => {
            trip::models::forget_label();
            a.model = trip::models::model_label();
            a.has_model = trip::models::has_model();
            match r {
                Ok(_) => {
                    a.pop = None;
                    return iced::widget::operation::focus(COMPOSER);
                }
                Err(e) => {
                    if let Some(pop) = a.pop.as_mut() {
                        pop.busy = false;
                        pop.note = e.lines().next().unwrap_or("").chars().take(120).collect();
                    }
                }
            }
        }
        Msg::ModelSettings => {
            if let Ok(me) = std::env::current_exe() {
                let _ = std::process::Command::new(me).args(["settings", "AI and models"]).spawn();
            }
        }
        Msg::Shot(s) => return crate::shot::save(s),
        Msg::Sel(i, slot, action) => {
            if let text_editor::Action::Scroll { lines } = action {
                return forward_text_scroll(a.tabs[a.active].id, lines);
            }
            // Selecting and copying only; typing never changes a reply.
            if !action.is_edit()
                && let Some(it) = a.tabs[a.active].items.get_mut(i)
            {
                it.sel[slot].perform(action);
            }
        }
        Msg::CopyItem(i) => {
            if let Some(it) = a.tabs[a.active].items.get(i) {
                return iced::clipboard::write(it.kind.copy_text());
            }
        }
        Msg::CopyCode(code) => return iced::clipboard::write(code),
        Msg::Raw(i) => {
            if let Some(it) = a.tabs[a.active].items.get_mut(i) {
                it.raw = !it.raw;
            }
        }
        Msg::OpenUrl(url) => open_url(&url),
    }
    Task::none()
}

fn subscription(a: &Ask) -> Subscription<Msg> {
    let keys = iced::event::listen_with(|e, status, _| match e {
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => Some(Msg::TabRelease),
        iced::Event::Window(window::Event::Unfocused) => Some(Msg::TabRelease),
        // The composer keeps Esc for itself; it still closes the lists.
        // An Esc nothing took comes through `kit::win_events`.
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) if status == iced::event::Status::Captured => Some(Msg::Win(kit::Win::Escape)),
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) if modifiers.control() => {
            match key.as_ref() {
                keyboard::Key::Character("t") => Some(Msg::New),
                keyboard::Key::Character("w") => Some(Msg::CloseActive),
                keyboard::Key::Character("h") => Some(Msg::HistOpen),
                keyboard::Key::Named(keyboard::key::Named::Tab) => Some(Msg::Next),
                _ => None,
            }
        }
        _ => None,
    });
    let focus = kit::win_events().map(|e| match e {
        kit::WinEvent::Focus(on) => Msg::Focus(on),
        kit::WinEvent::Escape => Msg::Win(kit::Win::Escape),
    });
    let mut subs = vec![Subscription::run(bus_stream), keys, focus, theme::watch().map(Msg::Look)];
    if a.talking {
        subs.push(iced::time::every(Duration::from_secs(3)).map(|_| Msg::TalkStatus(trip::talk::active())));
    }
    if a.animating() {
        subs.push(window::frames().map(Msg::Frame));
    }
    // The status clock only needs a tick each second.
    let t = &a.tabs[a.active];
    if t.running && t.pending.is_none() {
        if std::env::var_os("TRIPPPIN_ASK_STREAM_DEMO").is_some() {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Msg::StreamDemo));
        } else {
            subs.push(iced::time::every(Duration::from_secs(1)).map(Msg::Frame));
        }
    }
    Subscription::batch(subs)
}

// --- drawing ---

/// Below this width the plan panel hides behind a toggle.
const SIDE_AT: f32 = 900.0;
/// Below this width keys show icons only and padding tightens.
const COMPACT_AT: f32 = 640.0;

fn view(a: &Ask) -> El<'_, Msg> {
    let p = a.mode.palette();
    if a.inline {
        return inline_view(a, p);
    }
    kit::frame("Ask", kit::Icon::Ask, app_content(a), Msg::Win, p)
}

/// A quick prompt shares the active tab and all of its controls with the full Ask window.
fn inline_view<'a>(a: &'a Ask, p: &'static Palette) -> El<'a, Msg> {
    let t = &a.tabs[a.active];
    let expand = move || {
        button(
            row![kit::icon(kit::Icon::Maximise, 14.0, p.muted), text("Open Ask").font(ui()).size(13).color(p.muted)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding(Padding::from([6, 10]))
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            border: iced::border::rounded(8),
            ..Default::default()
        })
        .on_press(Msg::ExpandInline)
    };
    let body = iced::widget::responsive(move |size| {
        kit::set_layout(size.width < COMPACT_AT, size.width < COMPACT_AT);
        let content: El<'_, Msg> = if t.items.is_empty() && !t.running {
            column![
                row![Space::new().width(Length::Fill), expand()],
                Space::new().height(Length::Fill),
                empty_heading(p, t.widget),
                notice_and_composer(a, size.width.min(READING_WIDTH), p),
                Space::new().height(Length::Fill),
            ]
            .spacing(10)
            .width(Length::Fill)
            .height(Length::Fill)
            .max_width(READING_WIDTH)
            .into()
        } else {
            column![
                row![Space::new().width(Length::Fill), expand()],
                conversation(t, a.now, true, p),
                notice_and_composer(a, size.width.min(READING_WIDTH), p)
            ]
            .spacing(10)
            .width(Length::Fill)
            .height(Length::Fill)
            .max_width(READING_WIDTH)
            .into()
        };
        container(content)
            .padding(Padding::from([10, 16]))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .into()
    });
    let base: El<'_, Msg> = container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
        .into();
    overlays(a, base, p)
}

fn app_content(a: &Ask) -> El<'_, Msg> {
    let p = a.mode.palette();
    iced::widget::responsive(move |size| {
        if kit::is_tiny(size) { kit::tiny(kit::Icon::Ask, "Ask", Msg::Win, p) } else { full_view(a) }
    })
    .into()
}

/// Limit the reading column on wide displays.
const READING_WIDTH: f32 = 820.0;

fn full_view(a: &Ask) -> El<'_, Msg> {
    let p = a.mode.palette();
    let t = &a.tabs[a.active];
    let body = iced::widget::responsive(move |size| {
        let narrow = size.width < SIDE_AT;
        let compact = size.width < COMPACT_AT || (a.show_side(narrow, t) && size.width - 300.0 < COMPACT_AT);
        kit::set_layout(compact, compact);
        let pad = if compact {
            Padding { top: 14.0, right: 14.0, bottom: 12.0, left: 14.0 }
        } else {
            Padding { top: 26.0, right: 36.0, bottom: 20.0, left: 36.0 }
        };
        let show_side = a.show_side(narrow, t);
        let main_w = if show_side && !narrow { size.width - 300.0 } else { size.width };
        // Keep the first prompt within reach. Active conversations still scroll independently.
        let content: El<'_, Msg> = if t.items.is_empty() && !t.running {
            column![
                Space::new().height(Length::Fill),
                empty_heading(p, t.widget),
                notice_and_composer(a, main_w, p),
                Space::new().height(Length::Fill),
            ]
            .spacing(18)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            column![conversation(t, a.now, !show_side, p), notice_and_composer(a, main_w, p)]
                .spacing(18)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };
        let main: El<'_, Msg> =
            container(container(content).width(Length::Fill).height(Length::Fill).max_width(READING_WIDTH))
                .padding(pad)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .into();
        // Keep the scrollable at the same tree position when a plan arrives.
        // Replacing the main container with a row destroys its scroll offset.
        let inner: El<'_, Msg> = if narrow && show_side {
            sidebar(t, Length::Fill, p)
        } else if show_side {
            row![main, kit::vrule(p.line), sidebar(t, Length::Fixed(300.0), p)].into()
        } else {
            row![main].into()
        };
        column![tab_bar(a, size.width, narrow, p), container(inner).height(Length::Fill)].into()
    });
    let base = container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() });
    overlays(a, base.into(), p)
}

fn overlays<'a>(a: &'a Ask, base: El<'a, Msg>, p: &'static Palette) -> El<'a, Msg> {
    let base: El<'_, Msg> = match &a.hist {
        Some(h) => {
            let side = if kit::compact() { 12.0 } else { 32.0 };
            stack![
                base,
                mouse_area(Space::new().width(Length::Fill).height(Length::Fill)).on_press(Msg::HistClose),
                container(opaque(history(a, h, p)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::End)
                    .align_y(Alignment::Start)
                    .padding(Padding { top: 76.0, right: side, bottom: 12.0, left: side }),
            ]
            .into()
        }
        None => base,
    };
    let Some(pop) = &a.pop else { return base };
    // The list sits above the composer's model key; a click anywhere else closes it.
    let side = if kit::compact() { 12.0 } else { 32.0 };
    stack![
        base,
        mouse_area(Space::new().width(Length::Fill).height(Length::Fill)).on_press(Msg::PickClose),
        container(opaque(popover(pop, p)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::End)
            .padding(Padding { top: 12.0, right: side, bottom: 90.0, left: side }),
    ]
    .into()
}

fn list_models(url: String) -> Task<Msg> {
    let u = url.clone();
    picker::work(move || picker::load(u, false)).map(move |r| Msg::PickListed(url.clone(), r))
}

/// The model list: This computer first, then each connected provider.
fn popover<'a>(pop: &'a Pop, p: &'static Palette) -> El<'a, Msg> {
    let mut names: Vec<String> = vec!["THIS COMPUTER".into()];
    names.extend(pop.sources.iter().map(|s| s.label.caps()));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let head = row![
        container(kit::label("Model", p)).width(Length::Fill),
        kit::ikey(kit::Icon::Settings, "Settings", Key::Ghost, Some(Msg::ModelSettings), p),
        kit::ikey(kit::Icon::Close, "Close", Key::Ghost, Some(Msg::PickClose), p),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let mut choices = row![].spacing(4).align_y(Alignment::Center);
    for (i, name) in names.iter().enumerate() {
        let mark: El<'a, Msg> = if i == 0 {
            kit::icon(kit::Icon::Display, 17., p.text)
        } else {
            picker::provider_mark(providers::for_url(&pop.sources[i - 1].url).id, 17., p)
        };
        let selected = pop.tab == i;
        choices = choices.push(
            button(
                row![mark, text((*name).to_owned()).font(label_font()).size(14).color(p.text)]
                    .spacing(8)
                    .align_y(Alignment::Center),
            )
            .padding([9, 12])
            .on_press(Msg::PickTab(i))
            .style(move |_, st| button::Style {
                background: (selected || matches!(st, button::Status::Hovered)).then_some(Background::Color(p.inset)),
                border: iced::border::rounded(9),
                ..Default::default()
            }),
        );
    }
    let tabs = crate::kit::scroll(choices)
        .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(3).scroller_width(3)));
    let body: El<'a, Msg> = if pop.tab == 0 {
        let mut rows = column![].width(Length::Fill);
        let on_remote = pop.using.is_some();
        let installed: Vec<_> = pop.locals.iter().filter(|m| m.installed).collect();
        for m in &installed {
            let on = m.active && !on_remote;
            let key: El<'a, Msg> = if on {
                row![kit::led(p.spark, 8.0), kit::mono("IN USE", crate::theme::T_LABEL, p.text)]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
            } else {
                kit::ikey(
                    kit::Icon::Check,
                    "Use",
                    Key::Ghost,
                    (!pop.busy).then(|| Msg::PickLocal(m.tier.id.clone())),
                    p,
                )
            };
            let sub = if m.tier.about.is_empty() { "on this computer".to_string() } else { m.tier.about.clone() };
            rows = rows
                .push(
                    container(
                        row![
                            picker::model_mark(&m.tier.model, 18.0, p),
                            column![
                                text(m.tier.model.clone()).font(ui()).size(crate::theme::T_BODY).color(p.text),
                                text(crate::theme::shown(kit::ellipsize(&sub, 80)))
                                    .font(label_font())
                                    .size(crate::theme::T_LABEL)
                                    .color(p.muted)
                            ]
                            .spacing(3)
                            .width(Length::Fill),
                            key
                        ]
                        .spacing(14)
                        .align_y(Alignment::Center),
                    )
                    .padding(Padding::from([9, 12])),
                )
                .push(kit::rule(p.line));
        }
        if installed.is_empty() {
            rows = rows.push(
                container(kit::mono(
                    "NO MODEL DOWNLOADED. SETTINGS, AI AND MODELS, LOCAL.",
                    crate::theme::T_LABEL,
                    p.muted,
                ))
                .padding(14),
            );
        }
        container(crate::kit::scroll(rows)).height(300).width(Length::Fill).into()
    } else if pop.loading {
        container(kit::mono("LOADING MODELS...", crate::theme::T_LABEL, p.muted)).padding(14).height(300).into()
    } else {
        let current = pop
            .using
            .as_ref()
            .filter(|(u, _)| *u == pop.sources[pop.tab - 1].url)
            .map(|(_, m)| m.as_str())
            .unwrap_or("");
        picker::list(&pop.models, &pop.query, current, 300.0, Msg::PickQuery, Msg::PickUse, Msg::PickPref, p)
    };
    let mut c = column![head, tabs, body].spacing(12);
    if pop.sources.is_empty() && pop.tab == 0 {
        c = c.push(kit::mono(
            "Connect a provider in Settings → AI and models → Cloud.",
            crate::theme::T_LABEL,
            p.muted,
        ));
    }
    if pop.busy {
        c = c.push(kit::mono("Switching…", crate::theme::T_LABEL, p.signal));
    } else if !pop.note.is_empty() {
        c = c.push(text(pop.note.caps()).font(label_font()).size(crate::theme::T_LABEL).color(p.signal));
    }
    container(kit::floating(c.padding(14), p)).max_width(580).into()
}

/// The past chats: a search box, then newest first with a delete key on each.
fn history<'a>(a: &'a Ask, h: &'a Hist, p: &'static Palette) -> El<'a, Msg> {
    let head = row![
        kit::icon(kit::Icon::History, 15.0, p.muted),
        container(kit::label("History", p)).width(Length::Fill),
        kit::ikey(kit::Icon::Close, "Close", Key::Ghost, Some(Msg::HistClose), p),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let input = text_input("Search past chats", &h.query)
        .id(HIST_SEARCH)
        .on_input(Msg::HistQuery)
        .font(label_font())
        .size(15)
        .padding(Padding::from([10, 1]))
        .style(move |_, status| kit::field_style(p, status));
    let search = row![kit::icon(kit::Icon::Search, 16.0, p.muted), container(input).width(Length::Fill)]
        .spacing(10)
        .align_y(Alignment::Center);
    let q = h.query.trim().to_lowercase();
    let now = session::now_secs();
    let mut rows = column![].width(Length::Fill);
    let mut shown = 0;
    for s in h.all.iter().filter(|s| q.is_empty() || s.title.to_lowercase().contains(&q)) {
        shown += 1;
        let open = a.tabs.iter().any(|t| t.session.as_ref().is_some_and(|x| x.id == s.id));
        let turns = if s.turns == 1 { "1 turn".to_string() } else { format!("{} turns", s.turns) };
        let title = if s.title.trim().is_empty() { "Untitled chat" } else { s.title.trim() };
        let info = column![
            text(kit::ellipsize(title, 56)).font(ui()).size(crate::theme::T_BODY).color(p.text),
            text(format!("{} · {}{}", session::when(s.started, now), turns, if open { " · open" } else { "" }).caps())
                .font(label_font())
                .size(crate::theme::T_LABEL)
                .color(p.muted),
        ]
        .spacing(3)
        .width(Length::Fill);
        let face = button(info)
            .width(Length::Fill)
            .padding(Padding::from([9, 12]))
            .style(move |_, st| button::Style {
                background: matches!(st, button::Status::Hovered).then_some(Background::Color(p.raised)),
                text_color: p.text,
                ..Default::default()
            })
            .on_press(Msg::HistPick(s.id.clone()));
        let end: El<'a, Msg> = if h.confirm.as_deref() == Some(s.id.as_str()) {
            row![
                kit::key("Delete", Key::Danger, Some(Msg::HistDelete(s.id.clone())), p),
                kit::key("Keep", Key::Ghost, Some(Msg::HistCancel), p),
            ]
            .spacing(8)
            .into()
        } else if open {
            kit::tip(
                kit::icon_button(kit::Icon::Trash, "Delete", None, p),
                "Close the tab first to delete this chat",
                p,
            )
        } else {
            kit::icon_button(kit::Icon::Trash, "Delete chat", Some(Msg::HistAsk(s.id.clone())), p)
        };
        rows = rows
            .push(
                row![face, container(end).padding(Padding { right: 8.0, ..Padding::ZERO })].align_y(Alignment::Center),
            )
            .push(kit::rule(p.line));
    }
    let empty = if h.loading {
        Some("LOADING...")
    } else if shown == 0 {
        Some(if h.all.is_empty() { "NO PAST CHATS YET." } else { "NO CHAT MATCHES." })
    } else {
        None
    };
    if let Some(t) = empty {
        rows = rows.push(container(kit::mono(t, crate::theme::T_LABEL, p.muted)).padding(14));
    }
    let c = column![head, search, container(crate::kit::scroll(rows)).height(Length::Fixed(360.0))].spacing(12);
    container(kit::floating(c.padding(14), p)).max_width(560).into()
}

/// Draft text can contain private information. Give each untitled tab a
/// stable name that travels with it when reordered, without echoing its text.
fn tab_name(t: &Tab, multi: bool) -> String {
    if !t.title.is_empty() {
        return short_title(&t.title);
    }
    if !multi {
        return "New chat".into();
    }
    let label = if t.draft.trim().is_empty() { "New" } else { "Draft" };
    format!("{label} {}", t.id)
}

fn tab_bar<'a>(a: &'a Ask, available: f32, narrow: bool, p: &'static Palette) -> El<'a, Msg> {
    // Reserve space for the new-chat, history and plan controls. Fit the visible tabs
    // before allowing horizontal scrolling, keeping each close button fully reachable.
    let face_limit =
        if narrow { ((available - 180.0) / a.tabs.len().max(1) as f32 - 40.0).clamp(64.0, 160.0) } else { 220.0 };
    // When titles would collapse into identical ellipses, use numbered slots.
    // Only the selected slot needs a close target at this density.
    let compact = narrow && face_limit < 100.;
    let mut r = row![].spacing(4).height(40).align_y(Alignment::Center);
    for (i, t) in a.tabs.iter().enumerate() {
        let on = i == a.active;
        let v = t.born.value;
        let name = tab_name(t, a.tabs.len() > 1);
        let chars = if narrow { ((face_limit - 36.0) / 7.0).max(3.0) as usize } else { 20 };
        let title = name;
        let name = if compact { format!("{:02}", t.id) } else { kit::ellipsize(&title, chars) };
        let focus = t.focus.value.clamp(0.0, 1.0);
        let fg = fade(mix(p.muted, p.selected_ink(), focus), v);
        let width = if compact {
            52.
        } else if t.title.is_empty() {
            108_f32.min(face_limit)
        } else {
            (36.0 + name.chars().count() as f32 * 9.0).clamp(64.0, face_limit)
        };
        let face = container(
            row![
                kit::led(fade(t.led(p), v), 6.0),
                text(name)
                    .font(if on { theme::ui_bold() } else { label_font() })
                    .size(crate::theme::T_LABEL)
                    .color(fg)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0, 10]))
        .width(width)
        .height(Length::Fill)
        .center_y(Length::Fill)
        .clip(true)
        .style(move |_| container::Style::default());
        let mut face = mouse_area(face).interaction(iced::mouse::Interaction::Pointer).on_press(Msg::TabGrab(i));
        if a.dragging.is_some() && !on {
            face = face.on_move(move |point| Msg::TabMove(i, point.x, width));
        }
        let close =
            button(container(kit::icon(kit::Icon::Close, 10.0, if on { p.muted } else { p.dim })).center(Length::Fill))
                .padding(0)
                .width(30)
                .height(30)
                .style(move |_, s| button::Style {
                    background: matches!(s, button::Status::Hovered | button::Status::Pressed)
                        .then_some(Background::Color(p.raised)),
                    border: iced::border::rounded(15),
                    ..Default::default()
                })
                .on_press(Msg::Close(i));
        let close = kit::tip(close, "Close chat", p);
        let face: El<'a, Msg> = if compact || !t.title.is_empty() { kit::tip(face, &title, p) } else { face.into() };
        let target = row![face].spacing(1).align_y(Alignment::Center);
        let target = if on || !compact { target.push(close) } else { target };
        let cell =
            container(target).padding(Padding { right: if compact { 2. } else { 6. }, ..Padding::ZERO }).height(32);
        let edge = if on && a.tabs.len() > 1 { fade(p.selected_ink(), v) } else { Color::TRANSPARENT };
        let track = container(Space::new())
            .width(Length::Fill)
            .height(2)
            .style(move |_| container::Style { background: Some(edge.into()), ..Default::default() });
        let cell_width = width + if compact { if on { 33. } else { 2. } } else { 37. };
        r = r.push(column![cell, track].spacing(2).width(cell_width));
    }
    let plus = button(container(kit::icon(kit::Icon::Plus, 14.0, p.text)).center(Length::Fill))
        .width(40)
        .height(40)
        .padding(0)
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            text_color: p.text,
            ..Default::default()
        })
        .on_press(Msg::New);
    let plus = kit::tip(plus, "New chat (Ctrl T)", p);
    let tabs = container(
        crate::kit::scroll(r)
            .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(3).scroller_width(3)))
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill);
    let active_tab = &a.tabs[a.active];
    let shown = a.show_side(narrow, active_tab);
    let plan_label = if active_tab.plan.is_empty() {
        "MEMORY".to_string()
    } else {
        let settled = active_tab.plan.iter().filter(|s| s.settled()).count();
        if shown { format!("PLAN · {settled}/{}", active_tab.plan.len()) } else { "PLAN".to_string() }
    };
    let side = button(
        container(
            row![
                kit::icon(kit::Icon::Check, 14.0, if shown { p.signal } else { p.text }),
                kit::mono(plan_label, crate::theme::T_LABEL, if shown { p.text } else { p.muted }),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0, 12]))
        .center_y(Length::Fill),
    )
    .height(Length::Fill)
    .padding(0)
    .style(move |_, s| button::Style {
        background: if matches!(s, button::Status::Hovered) {
            Some(Background::Color(p.raised))
        } else if shown {
            Some(Background::Color(p.panel))
        } else {
            None
        },
        ..Default::default()
    })
    .on_press_maybe((!narrow || active_tab.pending.is_none()).then_some(Msg::Side(!shown)));
    let side_btn = kit::tip(side, if shown { "Hide plan pane" } else { "Show plan & memory" }, p);
    let end = Some(side_btn);
    let hc = if a.hist.is_some() { p.signal } else { p.text };
    let hrow = row![kit::icon(kit::Icon::History, 15.0, hc)].align_y(Alignment::Center);
    let hist = button(container(hrow).center_y(Length::Fill))
        .width(Length::Shrink)
        .height(Length::Fill)
        .padding(Padding::from([0, 12]))
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            ..Default::default()
        })
        .on_press(Msg::HistOpen);
    let hist = kit::tip(hist, "History: past chats (Ctrl H)", p);
    let bar = row![tabs, plus, hist].extend(end).spacing(3).height(40);
    container(bar)
        .height(40)
        .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
        .into()
}

fn working<'a>(t: &'a Tab, now: Instant, p: &'static Palette) -> El<'a, Msg> {
    let secs = now.saturating_duration_since(t.since).as_secs();
    let retry = t.retry_at.and_then(|r| r.checked_duration_since(now));
    let (words, c) = match retry {
        _ if t.paused => ("Paused at the next step boundary".to_string(), p.signal),
        Some(left) => (format!("Model busy · retrying in {}s", left.as_secs() + 1), p.signal),
        None => (if t.waiting.trim().is_empty() { "Working".into() } else { t.waiting.clone() }, p.muted),
    };
    let indicator = kit::led(p.signal, 7.0);
    let status = text(words).font(label_font()).size(crate::theme::T_LABEL).color(c).wrapping(text::Wrapping::None);
    let elapsed = kit::mono(format!("{secs}s"), crate::theme::T_LABEL, p.dim);
    container(
        row![indicator, container(status).clip(true).width(Length::Shrink), elapsed]
            .spacing(8)
            .align_y(Alignment::Center)
            .height(22),
    )
    .padding(Padding { left: 23.0, ..Padding::ZERO })
    .max_width(READING_WIDTH)
    .into()
}

/// The plan in the conversation when the side pane is hidden: each step with its box ticked off.
fn plan_card<'a>(plan: &'a [PlanStep], p: &'static Palette) -> El<'a, Msg> {
    let settled = plan.iter().filter(|s| s.settled()).count();
    let mut col = column![
        container(kit::mono(format!("PLAN · {settled}/{}", plan.len()), crate::theme::T_LABEL, p.muted))
            .padding(Padding::from([8, 12])),
        kit::rule(p.line),
    ];
    let current = plan.iter().position(|s| !s.settled());
    for (i, s) in plan.iter().enumerate() {
        let now = Some(i) == current;
        col = col.push(
            row![plan_box(s, now, p), kit::mono(s.text.as_str(), crate::theme::T_LABEL, plan_ink(s, now, p))]
                .spacing(10)
                .padding(Padding::from([6, 12])),
        );
    }
    container(col).max_width(READING_WIDTH).into()
}

fn plan_ink(s: &PlanStep, current: bool, p: &'static Palette) -> Color {
    if s.done {
        p.spark
    } else if s.blocked.is_some() || current {
        p.signal
    } else {
        p.dim
    }
}

/// A plan step's square: filled when done, crossed when blocked, outlined in signal when next.
fn plan_box<'a>(s: &PlanStep, current: bool, p: &'static Palette) -> El<'a, Msg> {
    let c = plan_ink(s, current, p);
    let (fill, mark) = if s.done {
        (p.spark, "")
    } else if s.blocked.is_some() {
        (Color { a: 0.25, ..p.signal }, "×")
    } else {
        (Color::TRANSPARENT, "")
    };
    let glyph = text(crate::theme::shown(mark)).font(label_bold()).size(9).color(p.signal).align_x(Alignment::Center);
    container(container(glyph).width(12).height(12).style(move |_| container::Style {
        background: Some(Background::Color(fill)),
        border: Border { color: c, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    }))
    .padding(Padding { top: 2.0, ..Padding::ZERO })
    .into()
}

/// The thinking trace: one quiet line (the latest of it) that opens to the whole text.
fn thinking_row<'a>(
    item: &'a Item,
    i: usize,
    th: &'a Thought,
    live: bool,
    _secs: f32,
    p: &'static Palette,
) -> El<'a, Msg> {
    let v = item.born.value;
    let words = th.text.split_whitespace().count();
    let title = if live { "THINKING".to_string() } else { format!("THOUGHT · {words} WORDS") };
    let head = row![
        container(Space::new().width(10).height(3)).style(move |_| container::Style {
            background: Some(Background::Color(fade(if live { p.signal } else { p.dim }, v))),
            ..Default::default()
        }),
        kit::mono(if th.open { "−" } else { "+" }, crate::theme::T_LABEL, fade(p.dim, v)),
        kit::mono(title, crate::theme::T_LABEL, fade(if live { p.spark } else { p.muted }, v)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let mut col = column![head].spacing(4);
    if th.open {
        col = col.push(selectable(item, i, 0, ui(), crate::theme::T_BODY, fade(p.text, v), p));
    } else {
        // Reserve one line even when the next token starts a longer preview.
        let last = th.text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        col = col.push(
            container(
                text(kit::ellipsize(last, if kit::compact() { 72 } else { 140 }))
                    .font(ui())
                    .size(crate::theme::T_BODY)
                    .color(fade(p.muted, v))
                    .wrapping(text::Wrapping::None),
            )
            .height(24)
            .width(Length::Fill)
            .clip(true),
        );
    }
    let face = button(container(col).padding(Padding { top: 2.0, right: 8.0, bottom: 2.0, left: 12.0 }))
        .padding(0)
        .width(Length::Fill)
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            ..Default::default()
        })
        .on_press(Msg::Toggle(i));
    container(row![kit::vrule(fade(p.line_strong, v)), face, copy_key(i, p)].spacing(4)).max_width(860).into()
}

/// The glyph for a step, by what kind of tool it is.
fn tool_icon(label: &str) -> kit::Icon {
    let l = label.to_lowercase();
    let has = |w: &str| l.contains(w);
    if has("web") || has("search") || has("research") {
        kit::Icon::Search
    } else if has("exec") || has("job") {
        kit::Icon::Terminal
    } else if has("pkg") || has("store") || has("install") {
        kit::Icon::Download
    } else if has("remove") || has("delete") {
        kit::Icon::Trash
    } else if has("list") || has("folder") {
        kit::Icon::Folder
    } else if has("read") || has("write") || has("edit") || has("file") {
        kit::Icon::File
    } else if has("widget") {
        kit::Icon::Widgets
    } else if has("service") || has("setting") || has("model") {
        kit::Icon::Settings
    } else if has("open") || has("app") {
        kit::Icon::Apps
    } else if has("blocked") {
        kit::Icon::Warning
    } else {
        kit::Icon::Terminal
    }
}

/// What a finished step returned, in one line, for its closed row.
fn result_line(output: &str) -> String {
    let line = output.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    kit::ellipsize(line, 120)
}

fn state_label(s: Status) -> &'static str {
    match s {
        Status::Waiting => "WAIT",
        Status::Running => "RUN",
        Status::Ok => "OK",
        Status::Fail => "FAIL",
    }
}

fn conversation<'a>(t: &'a Tab, now: Instant, plan_inline: bool, p: &'static Palette) -> El<'a, Msg> {
    let mut col = column![].spacing(14).width(Length::Fill);
    // Label the first reply after each request; later pieces continue in the same voice.
    let mut after_you = false;
    let mut i = 0;
    while i < t.items.len() {
        let item = &t.items[i];
        let v = item.born.value;
        let shift = ((1.0 - v) * 14.0).max(0.0);
        match &item.kind {
            Kind::You(_) => {
                col = col.push(who("YOU", p.signal, message(item, i, p), shift, v, p));
                after_you = true;
            }
            Kind::Text(_) => {
                col = col.push(who(if after_you { "TRIP" } else { "" }, p.spark, message(item, i, p), shift, v, p));
                after_you = false;
            }
            Kind::Note(_) => {
                let words = selectable(item, i, 0, label_font(), crate::theme::T_LABEL, fade(p.muted, v), p);
                let body = row![container(words).max_width(760), copy_key(i, p)].spacing(8);
                col = col.push(who("", p.spark, body.into(), shift, v, p));
            }
            Kind::Thinking(th) => {
                let live = t.running && i + 1 == t.items.len();
                let tag = "";
                col = col.push(who(
                    tag,
                    p.spark,
                    thinking_row(item, i, th, live, now.saturating_duration_since(t.since).as_secs_f32(), p),
                    shift,
                    v,
                    p,
                ));
                // The reply can still introduce the assistant after its activity.
            }
            Kind::Error(s) => {
                let is_latest = i + 1 == t.items.len() && !t.running;
                let _ = s;
                let msg = container(
                    row![
                        container(selectable(item, i, 0, label_font(), crate::theme::T_LABEL, fade(p.signal, v), p))
                            .width(Length::Fill),
                        copy_key(i, p)
                    ]
                    .spacing(8),
                )
                .width(Length::Fill);
                let body: El<'a, Msg> = if is_latest {
                    container(
                        row![msg, kit::key("Retry", Key::Signal, Some(Msg::Retry), p)]
                            .spacing(12)
                            .align_y(Alignment::Center),
                    )
                    .max_width(806)
                    .into()
                } else {
                    msg.max_width(806).into()
                };
                col = col.push(who("", p.spark, body, shift, v, p));
            }
            Kind::Tool(_) => {
                // A run of steps shares one compact activity disclosure.
                let start = i;
                while i + 1 < t.items.len() && matches!(t.items[i + 1].kind, Kind::Tool(_)) {
                    i += 1;
                }
                let count = i - start + 1;
                let expanded = t.expanded_groups.contains(&start);
                let failed = t.items[start..=i]
                    .iter()
                    .filter(|it| matches!(&it.kind,Kind::Tool(tool) if tool.status==Status::Fail))
                    .count();
                let failures = if failed > 0 { format!(" · {failed} failed") } else { String::new() };
                let summary = format!(
                    "{} · {count} {}{failures}",
                    if expanded { "Hide activity" } else { "Show activity" },
                    if count == 1 { "step" } else { "steps" }
                );
                let disclosure = button(
                    row![
                        kit::icon(
                            if failed > 0 { kit::Icon::Warning } else { kit::Icon::Check },
                            14.0,
                            fade(p.muted, v)
                        ),
                        text(summary).font(ui()).size(13).color(fade(p.muted, v)),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([5, 8]))
                .style(move |_, s| button::Style {
                    background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
                    border: iced::border::rounded(6),
                    ..Default::default()
                })
                .on_press(Msg::Activity(start));
                let mut table = column![disclosure].spacing(3);
                if expanded {
                    for (n, (j, nested, status)) in nest_order(&t.items, start, i, t.running).into_iter().enumerate() {
                        let it = &t.items[j];
                        if let Kind::Tool(tool) = &it.kind {
                            table = table.push(step_row(
                                j,
                                n + 1,
                                it,
                                tool,
                                (status, nested),
                                now.saturating_duration_since(t.since).as_secs_f32(),
                                p,
                            ));
                        }
                    }
                }
                let table = container(table).max_width(READING_WIDTH);
                col = col.push(who("", p.spark, table.into(), shift, v, p));
            }
        }
        i += 1;
    }
    if plan_inline && !t.plan.is_empty() && (t.running || t.plan.iter().any(|s| !s.settled())) {
        col = col.push(who("", p.spark, plan_card(&t.plan, p), 0.0, 1.0, p));
    }
    if t.running && t.pending.is_none() {
        col = col.push(who("", p.spark, working(t, now, p), 0.0, 1.0, p));
    }
    let id = t.id;
    let scroll = crate::kit::scroll(col).id(scroll_id(id)).height(Length::Fill).width(Length::Fill);
    let body = crate::elastic::transcript(scroll, move |away| Msg::Scrolled(id, away));
    if t.away_from_bottom {
        let down = button(container(text("↓").font(ui()).size(18).color(p.text)).center(Length::Fill))
            .width(34)
            .height(34)
            .padding(0)
            .style(move |_, _| button::Style {
                background: Some(Background::Color(p.raised)),
                border: iced::border::rounded(17),
                ..Default::default()
            })
            .on_press(Msg::ScrollBottom);
        let down = kit::tip(down, "Scroll to latest", p);
        stack![
            body,
            container(down)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::End)
                .padding(Padding { bottom: 12.0, ..Padding::ZERO }),
        ]
        .into()
    } else {
        stack![body].into()
    }
}

fn follow_latest(id: u64) -> Task<Msg> {
    iced::widget::operation::snap_to(scroll_id(id), scrollable::RelativeOffset { x: None, y: Some(1.0) })
}

// Text editors capture wheel events. Relay them to the conversation viewport so
// selecting text never traps scrolling inside a read-only reply.
fn forward_text_scroll(id: u64, lines: i32) -> Task<Msg> {
    iced::widget::operation::scroll_by(scroll_id(id), scrollable::AbsoluteOffset { x: 0.0, y: lines as f32 * 15.0 })
}

fn scroll_id(id: u64) -> String {
    format!("ask-conversation-{id}")
}

fn empty_heading(p: &'static Palette, widget: bool) -> El<'static, Msg> {
    container(
        text(if widget { "What should your widget show?" } else { "Ask Tripppin" })
            .font(theme::ui_bold())
            .size(25)
            .color(p.text),
    )
    .width(Length::Fill)
    .center_x(Length::Fill)
    .into()
}

/// Read-only text you can drag across and copy: a text editor that ignores every edit, drawn
/// as plain text.
fn selectable<'a>(
    item: &'a Item,
    i: usize,
    slot: usize,
    font: iced::Font,
    size: f32,
    color: Color,
    p: &'static Palette,
) -> El<'a, Msg> {
    text_editor(&item.sel[slot])
        .on_action(move |a| Msg::Sel(i, slot, a))
        .font(font)
        .size(size)
        .line_height(1.5)
        .padding(0)
        .wrapping(text::Wrapping::WordOrGlyph)
        .style(move |_, _| text_editor::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            placeholder: p.dim,
            value: color,
            selection: Color { a: 0.35, ..p.signal },
        })
        .into()
}

/// The small COPY key that sits beside a reply, a message or a step.
fn copy_key<'a>(i: usize, p: &'static Palette) -> El<'a, Msg> {
    let b = button(container(kit::icon(kit::Icon::Copy, 13.0, p.muted)).center(Length::Fill))
        .width(28)
        .height(28)
        .padding(0)
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            ..Default::default()
        })
        .on_press(Msg::CopyItem(i));
    kit::tip(b, "Copy", p)
}

/// A message or reply: selectable text and its COPY key.
fn md_settings(color: Color, p: &'static Palette) -> markdown::Settings {
    let style = markdown::Style {
        font: ui(),
        inline_code_padding: Padding::from([1, 4]),
        inline_code_highlight: markdown::Highlight {
            background: Background::Color(p.raised),
            border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
        },
        inline_code_color: color,
        inline_code_font: crate::theme::code_font(),
        code_block_font: crate::theme::code_font(),
        link_color: p.signal,
    };
    markdown::Settings {
        text_size: 16.0.into(),
        h1_size: 21.0.into(),
        h2_size: 18.5.into(),
        h3_size: 16.5.into(),
        h4_size: 16.0.into(),
        h5_size: 16.0.into(),
        h6_size: 16.0.into(),
        code_size: 13.0.into(),
        spacing: 10.0.into(),
        style,
    }
}

/// The red for a diff's removed lines: the palette has one loud colour, and a diff needs two.
fn code_red(p: &Palette) -> Color {
    let dark = p.panel.r + p.panel.g + p.panel.b < 1.5;
    if dark { Color::from_rgb8(0xF0, 0x5A, 0x5A) } else { Color::from_rgb8(0xC2, 0x2E, 0x2E) }
}

/// A code tone in the palette: keywords in signal, strings green, comments dim, the rest quiet.
fn tone_color(tone: crate::highlight::Tone, text: Color, red: Color, p: &Palette) -> Color {
    use crate::highlight::Tone;
    match tone {
        Tone::Plain | Tone::Function => text,
        Tone::Comment => p.dim,
        Tone::String | Tone::Added => p.spark,
        Tone::Keyword => p.signal,
        Tone::Number => mix(text, p.signal, 0.55),
        Tone::Type | Tone::Meta => p.muted,
        Tone::Removed => red,
    }
}

/// A diff laid out the way code review sites show one: old and new line numbers, a +/- gutter,
/// each changed line tinted the full width of the block (green added, red removed) under its
/// syntax colours, and hunk headers in a muted band. Long lines are cut at the edge rather than
/// scrolled, so the tints reach across.
fn diff_body<'a>(
    diff: &[crate::highlight::DiffLine],
    settings: markdown::Settings,
    color: Color,
    red: Color,
    p: &'static Palette,
) -> El<'a, Msg> {
    use crate::highlight::Change;
    let dark = p.panel.r + p.panel.g + p.panel.b < 1.5;
    let (tint, strong) = if dark { (0.16, 0.30) } else { (0.10, 0.22) };
    let num = move |n: Option<u32>, c: Color| -> El<'a, Msg> {
        container(
            text(n.map(|n| n.to_string()).unwrap_or_default())
                .font(settings.style.code_block_font)
                .size(settings.code_size)
                .line_height(1.45)
                .color(c)
                .align_x(Alignment::End)
                .width(Length::Fill),
        )
        .width(40)
        .padding(Padding::from([0, 6]))
        .into()
    };
    let mut col = column![];
    for l in diff {
        let (bg, gutter_bg, sign, ink) = match l.change {
            Change::Added => (Some(mix(p.inset, p.spark, tint)), Some(mix(p.inset, p.spark, strong)), "+", p.spark),
            Change::Removed => (Some(mix(p.inset, red, tint)), Some(mix(p.inset, red, strong)), "−", red),
            Change::Hunk => (Some(p.raised), Some(p.raised), "", p.muted),
            Change::File => (None, None, "", p.muted),
            Change::Context => (None, None, "", p.dim),
        };
        let spans: Vec<iced::widget::text::Span<'a, markdown::Uri>> = match l.change {
            Change::Hunk | Change::File => {
                l.runs.iter().map(|(_, s)| iced::widget::span(s.clone()).color(p.muted)).collect()
            }
            _ if l.runs.is_empty() => vec![iced::widget::span(" ")],
            _ => l
                .runs
                .iter()
                .map(|(tone, s)| iced::widget::span(s.clone()).color(tone_color(*tone, color, red, p)))
                .collect(),
        };
        let code = iced::widget::rich_text(spans)
            .size(settings.code_size)
            .font(settings.style.code_block_font)
            .line_height(1.45)
            .wrapping(text::Wrapping::WordOrGlyph)
            .color(color);
        let sign =
            text(sign).font(settings.style.code_block_font).size(settings.code_size).line_height(1.45).color(ink);
        let gutter = container(row![num(l.old, p.dim), num(l.new, p.dim), container(sign).width(18).center_x(18)])
            .style(move |_| container::Style { background: gutter_bg.map(Background::Color), ..Default::default() });
        col = col.push(
            container(row![gutter, container(code).padding(Padding::from([0, 8])).width(Length::Fill).clip(true)])
                .width(Length::Fill)
                .style(move |_| container::Style { background: bg.map(Background::Color), ..Default::default() }),
        );
    }
    container(col).width(Length::Fill).padding(Padding::from([6, 0])).into()
}

struct MdViewer {
    color: Color,
    p: &'static Palette,
}

impl<'a> markdown::Viewer<'a, Msg, iced::Theme, iced::Renderer> for MdViewer {
    fn on_link_click(url: markdown::Uri) -> Msg {
        Msg::OpenUrl(url)
    }

    fn heading(
        &self,
        settings: markdown::Settings,
        level: &'a markdown::HeadingLevel,
        text: &'a markdown::Text,
        index: usize,
    ) -> El<'a, Msg> {
        let color = self.color;
        let content = markdown::heading(settings, level, text, index, Self::on_link_click);
        container(content)
            .style(move |_| iced::widget::container::Style { text_color: Some(color), ..Default::default() })
            .into()
    }

    fn paragraph(&self, settings: markdown::Settings, text: &markdown::Text) -> El<'a, Msg> {
        iced::widget::rich_text(text.spans(settings.style))
            .on_link_click(Self::on_link_click)
            .size(settings.text_size)
            .font(settings.style.font)
            .color(self.color)
            .into()
    }

    fn code_block(
        &self,
        settings: markdown::Settings,
        language: Option<&'a str>,
        code: &'a str,
        lines: &'a [markdown::Text],
    ) -> El<'a, Msg> {
        let p = self.p;
        let color = self.color;
        let lang = language.unwrap_or("CODE").trim();
        let lang = if lang.is_empty() { "CODE".to_string() } else { lang.caps() };
        let copy = button(kit::mono("COPY", 10.5, p.dim))
            .padding(Padding::from([2, 6]))
            .style(move |_, s| button::Style {
                text_color: if matches!(s, button::Status::Hovered) { p.text } else { p.dim },
                background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
                ..Default::default()
            })
            .on_press(Msg::CopyCode(code.to_string()));
        let head = container(
            row![kit::mono(lang, 10.5, p.muted), Space::new().width(Length::Fill), copy].align_y(Alignment::Center),
        )
        .padding(Padding::from([6, 10]));
        let _ = lines;
        let red = code_red(p);
        if let Some(diff) = crate::highlight::diff_lines(language, code) {
            let body = diff_body(&diff, settings, color, red, p);
            return kit::panel(column![head, kit::rule(p.line), body], p.inset, p.line_strong)
                .width(Length::Fill)
                .into();
        }
        let mut body = column![].spacing(0);
        for runs in crate::highlight::highlight(language, code).iter() {
            let spans: Vec<iced::widget::text::Span<'a, markdown::Uri>> = if runs.is_empty() {
                vec![iced::widget::span(" ")]
            } else {
                runs.iter()
                    .map(|(tone, s)| iced::widget::span(s.clone()).color(tone_color(*tone, color, red, p)))
                    .collect()
            };
            let line = iced::widget::rich_text(spans)
                .size(settings.code_size)
                .font(settings.style.code_block_font)
                .line_height(1.45)
                .color(color);
            body = body.push(container(line).padding(Padding::from([0, 4])));
        }
        let body = container(
            crate::kit::scroll(container(body).padding(Padding::from([10, 12])))
                .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(4).scroller_width(4))),
        )
        .width(Length::Fill);
        kit::panel(column![head, kit::rule(p.line), body], p.inset, p.line_strong).width(Length::Fill).into()
    }

    fn quote(&self, settings: markdown::Settings, contents: &'a [markdown::Item]) -> El<'a, Msg> {
        let p = self.p;
        let inner = markdown::view_with(contents, settings, self);
        row![
            container(Space::new().width(2).height(Length::Shrink)).height(Length::Fill).style(move |_| {
                iced::widget::container::Style { background: Some(Background::Color(p.signal)), ..Default::default() }
            }),
            container(inner).padding(Padding { left: 10.0, ..Padding::ZERO }),
        ]
        .height(Length::Shrink)
        .into()
    }

    fn rule(&self, _settings: markdown::Settings) -> El<'a, Msg> {
        kit::rule(self.p.line_strong)
    }
}

fn open_url(url: &str) {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return;
    }
    let u = u.to_string();
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        let cmd = "xdg-open";
        #[cfg(not(target_os = "linux"))]
        let cmd = "open";
        let _ = std::process::Command::new(cmd).arg(&u).spawn();
    });
}

fn message<'a>(item: &'a Item, i: usize, p: &'static Palette) -> El<'a, Msg> {
    let color = fade(p.text, item.born.value);
    let reply = matches!(item.kind, Kind::Text(_));
    let content: El<'a, Msg> = if reply && !item.raw {
        let viewer = MdViewer { color, p };
        container(markdown::view_with(&item.md, md_settings(color, p), &viewer)).width(Length::Fill).into()
    } else {
        selectable(item, i, 0, ui(), 16.0, color, p)
    };
    let mut keys = row![copy_key(i, p)].spacing(4).align_y(Alignment::Center);
    if reply && !item.md.is_empty() {
        // Formatted text can't be dragged across: this shows the reply's own text to select.
        let b = button(
            container(kit::icon(if item.raw { kit::Icon::Eye } else { kit::Icon::File }, 14., p.muted))
                .center(Length::Fill),
        )
        .width(28)
        .height(28)
        .padding(0)
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            ..Default::default()
        })
        .on_press(Msg::Raw(i));
        keys = keys.push(kit::tip(b, if item.raw { "Show formatted" } else { "Show as text to select" }, p));
    }
    if reply {
        // Replies sit directly on the conversation surface.
        return column![content, row![Space::new().width(Length::Fill), keys].width(Length::Fill)]
            .spacing(2)
            .width(Length::Fill)
            .max_width(760)
            .into();
    }
    let words = item.kind.copy_text();
    let width = (words.chars().count() as f32 * 8.1 + 36.0).clamp(72.0, if kit::compact() { 260.0 } else { 460.0 });
    let face = container(content).width(width).padding(Padding::from([11, 16])).style(move |_| container::Style {
        background: Some(Background::Color(p.selected())),
        border: Border { color: Color::TRANSPARENT, width: 0.0, radius: iced::border::Radius::new(18).bottom_right(6) },
        ..Default::default()
    });
    column![face, row![Space::new().width(Length::Fill), keys]].spacing(2).into()
}

fn who<'a>(name: &'static str, _c: Color, body: El<'a, Msg>, shift: f32, v: f32, p: &'static Palette) -> El<'a, Msg> {
    let shift = Padding { top: shift, ..Padding::ZERO };
    if name == "YOU" {
        return container(row![Space::new().width(Length::Fill), body].width(Length::Fill)).padding(shift).into();
    }
    if name.is_empty() {
        return container(body).padding(shift).width(Length::Fill).into();
    }
    let mark = container(Space::new().width(14).height(2)).style(move |_| container::Style {
        background: Some(Background::Color(fade(p.signal, v))),
        ..Default::default()
    });
    let header =
        row![mark, kit::mono(name, crate::theme::T_LABEL, fade(p.muted, v))].spacing(8).align_y(Alignment::Center);
    column![header, body].spacing(8).width(Length::Fill).padding(shift).into()
}

/// Which agent a step belongs to: `Some((n, true))` for agent n's own row ("agent 2"),
/// `Some((n, false))` for a step it took ("agent 2 · exec").
fn agent_of(label: &str) -> Option<(usize, bool)> {
    let rest = label.strip_prefix("agent ")?;
    match rest.split_once(" · ") {
        Some((n, _)) => Some((n.parse().ok()?, false)),
        None => Some((rest.parse().ok()?, true)),
    }
}

/// The order a run of steps is drawn in: each sub-agent's steps right under its own row,
/// indented, however they interleaved while the agents worked in parallel. An agent's row
/// takes the state of its result. Returns (item index, nested, state).
fn nest_order(items: &[Item], start: usize, end: usize, running: bool) -> Vec<(usize, bool, Status)> {
    let tool = |j: usize| match &items[j].kind {
        Kind::Tool(t) => Some(t),
        _ => None,
    };
    let mut placed = vec![false; end + 1];
    let mut out = Vec::new();
    for j in start..=end {
        let Some(t) = tool(j) else { continue };
        if placed[j] {
            continue;
        }
        placed[j] = true;
        match agent_of(&t.label) {
            Some((n, true)) => {
                let kids: Vec<usize> = (j + 1..=end)
                    .filter(|&k| !placed[k] && tool(k).is_some_and(|c| agent_of(&c.label) == Some((n, false))))
                    .collect();
                let result = kids
                    .iter()
                    .rev()
                    .find_map(|&k| tool(k).filter(|c| c.label.ends_with(" · result")).map(|c| c.status));
                let status = result.unwrap_or(if running { Status::Running } else { Status::Fail });
                out.push((j, false, status));
                for k in kids {
                    placed[k] = true;
                    out.push((k, true, tool(k).map_or(Status::Ok, |c| c.status)));
                }
            }
            Some((_, false)) => out.push((j, true, t.status)),
            None => out.push((j, false, t.status)),
        }
    }
    out
}

fn step_row<'a>(
    index: usize,
    n: usize,
    item: &'a Item,
    t: &'a ToolRow,
    (status, nested): (Status, bool),
    secs: f32,
    p: &'static Palette,
) -> El<'a, Msg> {
    let v = item.born.value;
    let v = if status == Status::Running && !crate::spring::reduced() {
        v * (0.72 + 0.28 * (secs * 4.0).cos().abs())
    } else {
        v
    };
    let c = fade(
        match status {
            Status::Ok => p.spark,
            Status::Running => p.text,
            _ => p.signal,
        },
        v,
    );
    let label = if nested { t.label.split_once(" · ").map_or(t.label.as_str(), |x| x.1) } else { t.label.as_str() };
    let detail = t.detail.as_str();
    let head = row![
        text(crate::theme::shown(format!("{n:02}")))
            .font(label_font())
            .size(crate::theme::T_LABEL)
            .color(fade(p.dim, v))
            .width(28),
        container(kit::icon(tool_icon(label), 13.0, c)).width(22),
        text(label.caps()).font(label_font()).size(crate::theme::T_LABEL).color(c).width(if kit::compact() {
            64
        } else {
            100
        }),
        container(
            text(crate::theme::shown(detail))
                .font(label_font())
                .size(crate::theme::T_LABEL)
                .color(fade(p.text, v * 0.85))
                .wrapping(text::Wrapping::WordOrGlyph)
        )
        .width(Length::Fill),
        text(crate::theme::shown(state_label(status)))
            .font(label_font())
            .size(crate::theme::T_LABEL)
            .color(c)
            .width(if kit::compact() { 40 } else { 60 })
            .align_x(Alignment::End),
    ]
    .align_y(Alignment::Center);
    let mut face_col = column![head].spacing(4);
    if !t.expanded && matches!(status, Status::Ok | Status::Fail) && !t.output.trim().is_empty() {
        let lead = if kit::compact() { 50.0 } else { 150.0 };
        face_col = face_col.push(
            row![
                Space::new().width(lead),
                text(crate::theme::shown(format!("→ {}", result_line(&t.output))))
                    .font(label_font())
                    .size(crate::theme::T_LABEL)
                    .color(fade(p.dim, v))
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .align_y(Alignment::Center),
        );
    }
    let line = container(face_col).padding(Padding { top: 10.0, right: 10.0, bottom: 10.0, left: 10.0 });
    let face = button(line)
        .padding(0)
        .width(Length::Fill)
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            ..Default::default()
        })
        .on_press(Msg::Toggle(index));
    let mut col = column![
        row![face, container(copy_key(index, p)).padding(Padding { top: 6.0, right: 6.0, ..Padding::ZERO })]
            .align_y(Alignment::Start)
    ]
    .spacing(2);
    // Opened: the whole detail and the output, as text you can select.
    let pad = Padding { top: 4.0, right: 10.0, bottom: 10.0, left: if kit::compact() { 10.0 } else { 144.0 } };
    if t.expanded && item.stamp.0 > 0 && item.stamp.0 != usize::MAX {
        col = col.push(
            container(selectable(item, index, 0, label_font(), crate::theme::T_LABEL, fade(p.text, v), p)).padding(pad),
        );
    }
    if t.expanded && item.stamp.1 > 0 {
        col = col
            .push(container(selectable(item, index, 1, label_font(), crate::theme::T_LABEL, p.muted, p)).padding(pad));
    }
    if nested {
        // A sub-agent's step sits just beneath its agent, behind a green hairline.
        return row![Space::new().width(26), kit::vrule(fade(p.spark, v)), col].height(Length::Shrink).into();
    }
    col.into()
}

fn ok_box<'a>(req: &'a Confirm, instead: Option<&'a str>, p: &'static Palette) -> El<'a, Msg> {
    let mut words = column![
        kit::label_c("Permission required", p.signal),
        text(req.title.as_str()).font(ui()).size(crate::theme::T_BODY).line_height(1.5).color(p.text),
    ]
    .spacing(2)
    .width(Length::Fill);
    for (k, v) in &req.lines {
        words = words.push(
            row![kit::mono(k.caps(), crate::theme::T_LABEL, p.muted), kit::mono(v, crate::theme::T_LABEL, p.text)]
                .spacing(10),
        );
    }
    let always = if req.pattern.is_empty() { None } else { Some(Msg::Decide(Decision::AllowAlways)) };
    let keys = row![
        kit::key("Allow once", Key::Signal, Some(Msg::Decide(Decision::Allow)), p),
        kit::key("Deny", Key::Ghost, Some(Msg::Decide(Decision::Deny)), p),
        kit::tip(
            kit::key("Always allow", Key::Ghost, always, p),
            format!("Don't ask again for: {}. Review in Settings → Privacy", req.pattern),
            p
        ),
        kit::tip(
            kit::key("Deny and redirect", Key::Ghost, Some(Msg::InsteadOpen), p),
            "Say no and tell Trip what to do instead",
            p
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .wrap();
    if !req.pattern.is_empty() {
        words = words.push(
            row![
                kit::mono("RULE", crate::theme::T_LABEL, p.muted),
                kit::mono(req.pattern.as_str(), crate::theme::T_LABEL, p.dim)
            ]
            .spacing(10),
        );
    }
    let mut inside = column![words, keys].spacing(14);
    if let Some(note) = instead {
        let input = text_input("What should I do instead?", note)
            .id(INSTEAD)
            .on_input(Msg::InsteadDraft)
            .on_submit(Msg::InsteadSend)
            .size(15)
            .padding(Padding::from([10, 1]))
            .width(Length::Fill)
            .style(move |_, status| kit::field_style(p, status));
        let send = (!note.trim().is_empty()).then_some(Msg::InsteadSend);
        inside = inside.push(
            row![input, kit::ikey(kit::Icon::Send, "Deny and send", Key::Signal, send, p)]
                .spacing(8)
                .align_y(Alignment::Center),
        );
    }
    column![kit::rule(p.line_strong), inside].spacing(12).width(Length::Fill).max_width(806).into()
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ComposerMetrics {
    short_hint: bool,
    model_chars: usize,
    model_pad: u16,
    btn_w: f32,
}

fn composer_metrics(main_w: f32) -> ComposerMetrics {
    if main_w < 780.0 {
        ComposerMetrics { short_hint: true, model_chars: 14, model_pad: 10, btn_w: 44.0 }
    } else if main_w < 1000.0 {
        ComposerMetrics { short_hint: true, model_chars: 20, model_pad: 12, btn_w: 48.0 }
    } else {
        ComposerMetrics { short_hint: false, model_chars: 28, model_pad: 14, btn_w: 52.0 }
    }
}

fn notice_and_composer<'a>(a: &'a Ask, main_w: f32, p: &'static Palette) -> El<'a, Msg> {
    let t = &a.tabs[a.active];
    let cm = composer_metrics(main_w);
    let mut col = column![].spacing(12);
    // Keep approvals visible beside the composer even when the history is scrolled.
    if let Some(req) = &t.pending {
        col = col.push(ok_box(req, t.instead.as_deref(), p));
    }
    if !a.has_model {
        let words =
            text("Choose a local model or connect a provider.").font(ui()).size(crate::theme::T_SMALL).color(p.muted);
        col = col.push(
            container(
                row![
                    kit::label_c("No model yet", p.signal),
                    container(words).width(Length::Fill),
                    kit::ikey(kit::Icon::Settings, "Set up AI", Key::Signal, Some(Msg::ModelSettings), p),
                ]
                .spacing(14)
                .align_y(Alignment::Center),
            )
            .padding(Padding::from([10, 14]))
            .style(move |_| container::Style { border: iced::border::rounded(14), ..Default::default() }),
        );
    }
    let hover = move |s: button::Status| matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised));
    let prompt = kit::icon(kit::Icon::Ask, 19., p.signal);
    let hint = match (t.items.is_empty(), cm.short_hint) {
        (true, _) if t.widget => "E.g. battery and Wi-Fi",
        (true, _) => "Ask anything…",
        (false, true) => "Reply…",
        (false, false) => "Reply, or / for commands",
    };
    let hint = if t.running { "Guide this task…" } else { hint };
    let input = text_input(hint, &t.draft)
        .id(COMPOSER)
        .on_input(Msg::Draft)
        .on_submit(Msg::Send)
        .size(15)
        .padding(Padding::from([0, cm.model_pad]))
        .width(Length::Fill)
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: p.muted,
            placeholder: p.dim,
            value: p.text,
            selection: Color { a: 0.35, ..p.signal },
        });
    let model_face: El<'a, Msg> = if !a.has_model {
        kit::icon(kit::Icon::Settings, 16.0, p.muted)
    } else if kit::compact() {
        picker::model_mark(&a.model.0, 18., p)
    } else {
        row![
            picker::model_mark(&a.model.0, 17., p),
            text(kit::ellipsize(&a.model.0, cm.model_chars.saturating_sub(3)))
                .font(theme::ui())
                .size(13)
                .color(p.muted)
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };
    let model = button(container(model_face).center_y(Length::Fill).clip(true))
        .padding(Padding::from([0, if kit::compact() { 6 } else { cm.model_pad }]))
        .height(Length::Fill)
        .style(move |_, s| button::Style {
            background: hover(s),
            border: iced::border::rounded(theme::CONTROL_RADIUS),
            ..Default::default()
        })
        .on_press(Msg::PickOpen);
    let model: El<'a, Msg> = if kit::compact() && a.has_model && a.pop.is_none() {
        kit::tip(model, a.model.0.clone(), p)
    } else {
        model.into()
    };
    let mic = button(container(kit::icon(kit::Icon::Mic, 16.0, p.selected_ink())).center(Length::Fill))
        .width(cm.btn_w)
        .height(Length::Fill)
        .padding(0)
        .style(move |_, s| button::Style {
            background: hover(s),
            border: iced::border::rounded(theme::CONTROL_RADIUS),
            ..Default::default()
        })
        .on_press(Msg::Dictate);
    let mic = kit::tip(mic, "Dictate", p);
    let talk = button(
        container(kit::icon(kit::Icon::Sound, 16.0, if a.talking { p.spark } else { p.text })).center(Length::Fill),
    )
    .width(cm.btn_w)
    .height(Length::Fill)
    .padding(0)
    .style(move |_, s| button::Style {
        background: hover(s),
        border: iced::border::rounded(theme::CONTROL_RADIUS),
        ..Default::default()
    })
    .on_press(Msg::Talk);
    let talk = kit::tip(talk, if a.talking { "Stop voice conversation" } else { "Start voice conversation" }, p);
    if t.running && t.session.is_some() && t.pending.is_none() {
        let mut controls = row![kit::key(
            if t.paused { "Resume" } else { "Pause" },
            Key::Ghost,
            (!t.control_pending).then_some(Msg::Pause),
            p
        )]
        .spacing(8)
        .align_y(Alignment::Center);
        if !t.draft.trim().is_empty() {
            controls =
                controls.push(kit::key("Send guidance", Key::Solid, (!t.control_pending).then_some(Msg::Send), p));
        }
        col = col.push(controls.wrap());
    }
    let (glyph, msg, word) =
        if t.running { (kit::Icon::Stop, Msg::Stop, "Stop") } else { (kit::Icon::Send, Msg::Send, "Send") };
    let is_running = t.running;
    let enabled = is_running || !t.draft.trim().is_empty();
    let send = button(
        container(kit::icon(
            glyph,
            19.0,
            if is_running {
                p.danger
            } else if enabled {
                p.signal
            } else {
                p.dim
            },
        ))
        .center(Length::Fill),
    )
    .width(cm.btn_w)
    .height(theme::HIT)
    .padding(0)
    .style(move |_, status| button::Style { background: hover(status), ..Default::default() })
    .on_press_maybe(enabled.then_some(msg));
    let send = kit::tip(send, word, p);
    let composer = container(row![prompt, input, model, mic, talk, send].height(48).align_y(Alignment::Center))
        .padding(Padding::from([4, 7]))
        .width(Length::Fill);
    col.push(composer).push(kit::rule(p.line_strong)).into()
}

fn sidebar<'a>(t: &'a Tab, width: Length, p: &'static Palette) -> El<'a, Msg> {
    let head = |s: String, hide_btn: bool| {
        let mut r = row![kit::label(s, p), Space::new().width(Length::Fill)].align_y(Alignment::Center);
        if hide_btn {
            let hide = button(kit::mono("HIDE", 10.5, p.dim))
                .padding(Padding::from([2, 6]))
                .style(move |_, st| button::Style {
                    background: matches!(st, button::Status::Hovered).then_some(Background::Color(p.raised)),
                    ..Default::default()
                })
                .on_press(Msg::Side(false));
            r = r.push(kit::tip(hide, "Hide plan pane", p));
        }
        column![container(r).padding(Padding::from([14, 18])).width(Length::Fill), kit::rule(p.line_strong)]
    };
    let settled = t.plan.iter().filter(|s| s.settled()).count();
    let plan_title =
        if t.plan.is_empty() { "Plan · none".to_string() } else { format!("Plan · {settled} / {}", t.plan.len()) };
    let mut plan = column![head(plan_title, true)];
    if t.plan.is_empty() {
        plan = plan
            .push(container(kit::mono("NO ACTIVE PLAN", crate::theme::T_LABEL, p.dim)).padding(Padding::from([14, 18])))
            .push(kit::rule(p.line));
    }
    let current = t.plan.iter().position(|s| !s.settled());
    for (i, s) in t.plan.iter().enumerate() {
        let (c, fill, mark) = if s.done {
            (p.spark, p.spark, "")
        } else if s.blocked.is_some() {
            (p.signal, Color { a: 0.25, ..p.signal }, "×")
        } else if Some(i) == current {
            (p.signal, Color::TRANSPARENT, "")
        } else {
            (p.dim, Color::TRANSPARENT, "")
        };
        let glyph =
            text(crate::theme::shown(mark)).font(label_bold()).size(9).color(p.signal).align_x(Alignment::Center);
        let boxed = container(glyph).width(12).height(12).style(move |_| container::Style {
            background: Some(Background::Color(fill)),
            border: Border { color: c, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        });
        let line = row![
            container(boxed).padding(Padding { top: 2.0, ..Padding::ZERO }),
            text(crate::theme::shown(s.text.as_str())).font(label_font()).size(crate::theme::T_LABEL).color(c),
        ]
        .spacing(10)
        .padding(Padding::from([12, 18]));
        plan = plan.push(column![line, kit::rule(p.line)]);
    }
    let (lit, pct) = memory(&t.usage);
    let caption = if t.usage.context == 0 {
        "NOTHING READ YET".to_string()
    } else {
        format!("{pct}% OF {}K · SUMMARISES AT {SUMMARISES_AT}%", t.usage.context / 1024)
    };
    let memory_box = column![
        head("Memory".into(), false),
        column![kit::cells(MEMORY_CELLS, lit, p.text, p), kit::mono(caption, crate::theme::T_LABEL, p.muted)]
            .spacing(8)
            .padding(Padding::from([14, 18])),
    ];
    crate::kit::scroll(container(column![plan, Space::new().height(18), memory_box]).width(width))
        .width(width)
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(label: &str) -> Ev {
        Ev::Step { label: label.into(), detail: "d".into(), full: String::new() }
    }

    #[test]
    fn titles_are_short_and_keep_normal_case() {
        assert_eq!(short_title("fix  wi-fi"), "fix wi-fi");
        assert!(short_title("install bitwarden and chrome please").ends_with('…'));
    }

    #[test]
    fn memory_follows_the_context() {
        let u = Usage { prompt: 5570, context: 16384, ..Default::default() };
        assert_eq!(memory(&u), (7, 34));
        assert_eq!(memory(&Usage::default()), (0, 0));
    }

    #[test]
    fn steps_fill_in_as_events_arrive() {
        let mut t = Tab::new(1);
        t.apply(step("exec"));
        t.apply(Ev::Output("hello".into()));
        t.apply(Ev::StepDone(true));
        let Kind::Tool(row) = &t.items[0].kind else { panic!() };
        assert_eq!((row.status, row.output.as_str()), (Status::Ok, "hello\n"));
        // The plan and done calls live in the sidebar.
        t.apply(step("plan"));
        assert_eq!(t.items.len(), 1);
    }

    #[test]
    fn thinking_streams_into_one_trace_and_an_answer_replaces_its_copy() {
        let mut t = Tab::new(1);
        t.apply(Ev::Reasoning("Let me ".into()));
        t.apply(Ev::Reasoning("check.".into()));
        t.apply(step("exec"));
        let Kind::Thinking(th) = &t.items[0].kind else { panic!() };
        assert_eq!(th.text, "Let me check.");
        // A reply without a tool streams as working first, then arrives as the answer.
        t.apply(Ev::Reasoning("It is 4.".into()));
        t.apply(Ev::Text("It is 4.".into()));
        assert_eq!(t.items.len(), 3);
        assert!(matches!(&t.items[2].kind, Kind::Text(s) if s == "It is 4."));
        t.apply(Ev::Retrying(5));
        assert!(t.retry_at.is_some());
        t.apply(Ev::Reasoning("again".into()));
        assert!(t.retry_at.is_none());
    }

    #[test]
    fn widget_prompt_matches_the_desktop() {
        for phrase in ["Inter", "one primary value", "no nested cards", "light and dark"] {
            assert!(WIDGET_BRIEF.contains(phrase));
        }
    }

    #[test]
    fn a_confirmed_call_reuses_its_waiting_row() {
        let mut t = Tab::new(1);
        let req = Confirm { kind: "installs", title: "x".into(), lines: vec![], pattern: "pkg_add x".into() };
        t.apply(Ev::Confirm { label: "pkg.add".into(), detail: "vlc".into(), req });
        assert!(t.pending.is_some());
        t.apply(step("pkg.add"));
        assert_eq!(t.items.len(), 1);
        let Kind::Tool(row) = &t.items[0].kind else { panic!() };
        assert_eq!(row.status, Status::Running);
    }

    #[test]
    fn closing_the_last_tab_leaves_a_fresh_one() {
        let mut a = Ask {
            talking: false,
            pop: None,
            mode: Mode::Dark,
            tabs: vec![Tab::new(1)],
            active: 0,
            dragging: None,
            next_id: 1,
            model: (String::new(), true),
            has_model: true,
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            inline: false,
            side_open: None,
            hist: None,
            remember: false,
            remembered: String::new(),
        };
        a.close(0);
        assert_eq!(a.tabs.len(), 1);
        assert_ne!(a.tabs[0].id, 1);
    }

    #[test]
    fn drafts_have_distinct_names_without_revealing_unsent_text() {
        let mut t = Tab::new(3);
        assert_eq!(tab_name(&t, true), "New 3");
        t.draft = "sensitive text".into();
        assert_eq!(tab_name(&t, true), "Draft 3");
        t.title = "Meeting notes".into();
        assert_eq!(tab_name(&t, true), "Meeting notes");
    }

    #[test]
    fn dragging_reorders_saved_tabs_and_keeps_the_active_chat() {
        let mut first = Tab::new(1);
        let mut second = Tab::new(2);
        let mut one = Session::new("gui");
        let mut two = Session::new("gui");
        one.id = "one".into();
        two.id = "two".into();
        first.session = Some(one);
        second.session = Some(two);
        let mut a = Ask {
            talking: false,
            pop: None,
            mode: Mode::Dark,
            tabs: vec![first, second],
            active: 0,
            dragging: None,
            next_id: 2,
            model: (String::new(), true),
            has_model: true,
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            inline: false,
            side_open: None,
            hist: None,
            remember: false,
            remembered: String::new(),
        };
        let _ = super::step(&mut a, Msg::TabGrab(0));
        let _ = super::step(&mut a, Msg::TabMove(1, 80.0, 100.0));
        let _ = super::step(&mut a, Msg::TabRelease);
        assert_eq!(a.tabs[a.active].id, 1);
        let saved = OpenTabs::parse(&a.open_tabs_json());
        assert_eq!(saved.open, vec!["two", "one"]);
        assert_eq!(saved.active.as_deref(), Some("one"));
        assert!(a.dragging.is_none());
    }

    #[test]
    fn open_tabs_round_trip_and_bad_files_mean_none() {
        let t = OpenTabs { open: vec!["a".into(), "b".into()], active: Some("b".into()) };
        let json = serde_json::to_string(&t).unwrap();
        assert!(OpenTabs::parse(&json) == t);
        assert!(OpenTabs::parse("garbage").open.is_empty());
        assert!(OpenTabs::parse("{}").active.is_none());
    }

    #[test]
    fn plan_pane_auto_hides_without_plan_and_respects_toggle() {
        let mut a = Ask {
            talking: false,
            pop: None,
            mode: Mode::Dark,
            tabs: vec![Tab::new(1)],
            active: 0,
            dragging: None,
            next_id: 1,
            model: (String::new(), true),
            has_model: true,
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            inline: false,
            side_open: None,
            hist: None,
            remember: false,
            remembered: String::new(),
        };
        assert!(!a.show_side(false, &a.tabs[0]));
        assert!(!a.show_side(true, &a.tabs[0]));
        a.tabs[0].plan.push(PlanStep { text: "Check logs".into(), done: false, blocked: None });
        assert!(!a.show_side(false, &a.tabs[0])); // Reopened or completed.
        a.tabs[0].running = true;
        assert!(a.show_side(false, &a.tabs[0]));
        assert!(!a.show_side(true, &a.tabs[0]));
        a.side_open = Some(false);
        assert!(!a.show_side(false, &a.tabs[0]));
        a.side_open = Some(true);
        assert!(a.show_side(true, &a.tabs[0]));
        a.tabs[0].running = false;
        a.tabs[0].done = true;
        assert!(a.show_side(true, &a.tabs[0])); // Explicit access remains available.
        a.side_open = None;
        assert!(!a.show_side(false, &a.tabs[0]));
        a.tabs[0].plan[0].done = true;
        a.tabs[0].running = true;
        assert!(!a.show_side(false, &a.tabs[0])); // Settled plans stay quiet.
    }

    #[test]
    fn markdown_parses_on_text_replies() {
        let mut it = Item::new(Kind::Text("# Heading\n\n- **item** with `code`\n".into()));
        assert!(!it.md.is_empty());
        if let Kind::Text(s) = &mut it.kind {
            s.push_str("\nMore text");
        }
        it.sync();
        assert!(it.md.len() >= 3);
    }

    #[test]
    fn launch_routing_and_retry_behave_cleanly() {
        let mut a = Ask {
            talking: false,
            pop: None,
            mode: Mode::Dark,
            tabs: vec![Tab::new(1)],
            active: 0,
            dragging: None,
            next_id: 1,
            model: (String::new(), true),
            has_model: true,
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            inline: false,
            side_open: None,
            hist: None,
            remember: false,
            remembered: String::new(),
        };
        let req = LaunchReq { quick: false, draft: None, widget: true, prompt: Some("clock".into()), chat: None };
        let round: LaunchReq = serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
        assert_eq!(round, req);

        // Plain focus launch doesn't spawn extra tabs.
        let _ = a.apply_launch(false, None, false, None);
        assert_eq!(a.tabs.len(), 1);
        assert_ne!(ask_sock_path(), trip::dictate::ask_socket_path());
        let _ = a.apply_launch(false, None, true, None);
        assert_eq!(a.tabs.len(), 1);
        a.tabs[0].draft = "keep this".into();
        let _ = a.apply_launch(false, None, true, None);
        assert_eq!(a.active, 1);
        assert_eq!(a.tabs[0].draft, "keep this");
        a.close(1);
        let _ = a.apply_launch(true, None, false, Some("Repair my existing widget daily-news".into()));
        let repair = &a.tabs[a.active];
        assert!(repair.widget && repair.widget_first);
        assert!(repair.items.is_empty() && repair.session.is_none() && !repair.running);
        assert!(repair.draft.ends_with("daily-news"));
        assert_eq!(a.tabs[0].draft, "keep this");
        a.close(1);
        let previous_id = a.tabs[0].id;
        let _ = a.apply_launch(false, None, false, Some("open files".into()));
        assert_eq!(a.active, 1);
        assert_ne!(a.tabs[1].id, previous_id);
        assert_eq!(a.tabs[1].draft, "open files");
        assert!(!a.tabs[1].running);
        assert!(a.tabs[1].session.is_none());
        assert!(a.tabs[1].items.iter().any(|item| matches!(
            &item.kind,
            Kind::Note(note) if note == "Review the voice request below. Press Send to run it."
        )));
        assert!(!a.tabs[1].items.iter().any(|item| matches!(&item.kind, Kind::You(_))));
        assert_eq!(a.tabs[0].draft, "keep this");
        a.close(1);
        // Widget launch opens a new widget tab.
        let _ = a.apply_launch(true, None, false, None);
        assert_eq!((a.tabs.len(), a.active, a.tabs[1].widget), (2, 1, true));

        // Retry draft resends prompt before session exists, else continues interrupted session.
        a.tabs[1].items.push(Item::new(Kind::You("fix wifi".into())));
        a.tabs[1].items.push(Item::new(Kind::Error("http 429".into())));
        assert_eq!(a.retry_draft().as_deref(), Some("fix wifi"));
        let mut s = Session::new("gui");
        s.ask("fix wifi");
        a.tabs[1].session = Some(s);
        assert_eq!(a.retry_draft().as_deref(), Some("continue"));
    }

    #[test]
    fn composer_metrics_adapt_for_narrow_widths() {
        assert!(!composer_metrics(1200.0).short_hint);
        assert_eq!(
            composer_metrics(952.0),
            ComposerMetrics { short_hint: true, model_chars: 20, model_pad: 12, btn_w: 48.0 }
        );
        assert_eq!(composer_metrics(650.0).model_chars, 14);
    }
}
