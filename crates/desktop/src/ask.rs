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
const WIDGET_BRIEF: &str = "[widget mode] You are creating a native desktop widget with the widget_create tool (widget_update \
changes one that exists). Prefer kind declarative: JSON only, no code. Fields: title (letters, numbers, spaces, dashes, up to \
32 characters), w and h (40 px cells, w 2 to 16, h 2 to 12), sources, ui, optional state and permissions. sources are \
[{name, cmd | fetch | builtin, every_secs, format, path}]: cmd is ONE busybox shell line that prints a value and exits (no \
installs, sudo or loops); fetch is an https URL whose host you also list in permissions.net; builtin time gives hhmm, hh, mm, \
weekday, day, month, year, date. Test every command with exec first and fix it until the output is what the ui expects; for web \
data test the URL with curl -fsS -m 8. ui is a tree of nodes {type, ...}: col and row (children, gap, align), label (text, size \
small|body|big|huge, tone text|muted|dim|signal|ok|warn|bad, mono), metric (label, value, unit), badge (text, tone), bar (label, \
value, max), cells (value, max, count), spark (values), line_chart (values, height, unit), list (items, template, max), button \
(text, on_press), input (bind, placeholder, on_submit), select (bind, options); any node may have grow: 1. Text binds data with \
$source or $source.field (inside a list: $item, $index; $state.key for state). Actions: {do: refresh|run|open|set_state, ...}. \
Use kind script ONLY for custom logic or drawing: script is JavaScript defining render(state, data) that returns a ui tree or \
{canvas: {w, h, cmds}} (rect, circle, line, path, text) and optionally update(state, event); no DOM, no network, 50 ms and 8 MB \
limits. The Tripppin look (graphite or bone, hairlines, one signal colour, square corners) is applied for you and follows \
light and dark, so never set colours except by tone. If widget_create returns an error, it names what to fix: fix and call again. \
Call widget_create once it works, then reply with one short line about what the widget shows. ";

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
    fn texts(&self) -> (String, String) {
        match &self.kind {
            Kind::You(s) | Kind::Text(s) | Kind::Note(s) | Kind::Error(s) => (s.clone(), String::new()),
            Kind::Thinking(th) if th.open => (th.text.trim().to_string(), String::new()),
            Kind::Tool(t) if t.expanded => {
                let full = if t.full.trim() == t.detail.trim() { String::new() } else { t.full.clone() };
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
            self.sel = [text_editor::Content::with_text(&a), text_editor::Content::with_text(&b)];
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
        self.born.moving() || self.items.iter().any(|i| i.born.moving())
    }

    fn tick(&mut self, now: Instant) {
        if self.born.moving() {
            self.born.tick(now);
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
            Msg::Activity(i) => self.tab.toggle_group(i),
            Msg::Toggle(i) => match self.tab.items.get_mut(i).map(|x| &mut x.kind) {
                Some(Kind::Tool(t)) => t.expanded = !t.expanded,
                Some(Kind::Thinking(th)) => th.open = !th.open,
                _ => {}
            },
            Msg::Sel(i, slot, action) => {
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
    Dictate,
    /// A pill from the dictation (only the words matter here).
    Dictated(trip::dictate::Pill),
    Focus(bool),
    /// Ctrl Shift F: in or out of focus mode.
    FocusToggle,
    Win(kit::Win),
    /// Shows or hides the plan and memory panel.
    Side(bool),
    /// Enters or leaves focus mode.
    FocusMode(bool),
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
    /// Focus mode: only the conversation and the composer, in a readable column the full
    /// height of the window (Ctrl Shift F or the FOCUS key; Esc or LEAVE to go back).
    focus_mode: bool,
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
    let singleton = std::env::var_os("TRIPPPIN_ASK_DEMO").is_none() && crate::shot::target().is_none();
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
            next_id: 1,
            model: trip::models::model_label(),
            has_model: trip::models::has_model(),
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            focus_mode: false,
            side_open: None,
            hist: None,
            remember: std::env::var_os("TRIPPPIN_ASK_DEMO").is_none() && crate::shot::target().is_none(),
            remembered: String::new(),
        };
        if a.remember {
            a.talking = trip::talk::active();
            trip::dictate::listen_at(trip::dictate::ask_socket_path(), a.focused.clone(), |p| {
                bus().tx.unbounded_send(Msg::Dictated(p)).is_ok()
            });
        }
        if std::env::var_os("TRIPPPIN_ASK_DEMO").is_some() {
            a.demo();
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
        self.hist = None;
        self.pop = None;
        self.side_open = None;
        self.focus_mode = false;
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
        if t.plan.is_empty() {
            return false;
        }
        match self.side_open {
            Some(v) => v,
            None => !narrow && !t.plan.is_empty(),
        }
    }

    fn apply_launch(&mut self, widget: bool, prompt: Option<String>, quick: bool, draft: Option<String>) -> Task<Msg> {
        if widget || prompt.is_some() || quick || draft.is_some() {
            self.hist = None;
            self.pop = None;
            self.focus_mode = false;
            self.side_open = None;
            if widget {
                self.new_tab();
            } else {
                self.fresh_prompt();
            }
            if widget {
                self.widget_tab();
            }
        }
        if let Some(text) = draft {
            self.tabs[self.active].draft = text;
            self.tabs[self.active]
                .items
                .push(Item::old(Kind::Note("Review the voice request below. Press Send to run it.".into())));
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
    let quiet = matches!(m, Msg::Frame(_) | Msg::Look(_) | Msg::Sel(..));
    let task = step(a, m);
    if !quiet {
        a.sync();
        a.remember_tabs();
    }
    task
}

fn step(a: &mut Ask, m: Msg) -> Task<Msg> {
    match m {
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
        Msg::Win(kit::Win::Escape) if a.focus_mode => {
            a.focus_mode = false;
            return iced::widget::operation::focus(COMPOSER);
        }
        Msg::FocusToggle => return step(a, Msg::FocusMode(!a.focus_mode)),
        Msg::FocusMode(on) => {
            a.focus_mode = on;
            a.hist = None;
            a.pop = None;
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
        // The composer keeps Esc for itself; it still leaves focus mode (and closes the lists).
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
                keyboard::Key::Character("f" | "F") if modifiers.shift() => Some(Msg::FocusToggle),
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
    // The working indicator: about 30 frames a second while the open chat works, none when
    // it is idle or waiting on the person.
    let t = &a.tabs[a.active];
    if t.running && t.pending.is_none() {
        subs.push(iced::time::every(Duration::from_millis(33)).map(Msg::Frame));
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
    iced::widget::responsive(move |size| {
        if kit::is_tiny(size) { kit::tiny(kit::Icon::Spark, "Ask", Msg::Win, p) } else { full_view(a) }
    })
    .into()
}

/// The widest the conversation gets in focus mode: a comfortable line of text.
const FOCUS_W: f32 = 820.0;

/// Focus mode: a slim bar to leave by, then the conversation and the composer in one centred
/// column the full height of the window. No tabs, plan pane or hints.
fn focus_view(a: &Ask) -> El<'_, Msg> {
    let p = a.mode.palette();
    let t = &a.tabs[a.active];
    let leave = button(
        container(
            row![
                kit::icon(kit::Icon::Restore, 13.0, p.signal),
                kit::mono("LEAVE FOCUS · ESC", crate::theme::T_LABEL, p.text)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0, 14]))
        .center_y(Length::Fill),
    )
    .height(Length::Fill)
    .padding(0)
    .style(move |_, s| button::Style {
        background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
        ..Default::default()
    })
    .on_press(Msg::FocusMode(false));
    let title = if t.title.is_empty() { "NEW CHAT".to_string() } else { short_title(&t.title) };
    let bar = container(
        row![
            leave,
            kit::vrule(p.line),
            container(kit::mono(title, crate::theme::T_LABEL, p.muted))
                .padding(Padding::from([0, 14]))
                .center_y(Length::Fill),
            Space::new().width(Length::Fill),
            kit::strip_room(),
        ]
        .height(Length::Fill),
    )
    .height(32);
    let body = iced::widget::responsive(move |size| {
        let w = size.width.min(FOCUS_W);
        kit::set_layout(w < COMPACT_AT, w < COMPACT_AT);
        let pad = if w < COMPACT_AT { 12.0 } else { 24.0 };
        let column = column![conversation(t, a.now, true, p), notice_and_composer(a, w, p)]
            .spacing(16)
            .padding(Padding { top: pad, right: pad, bottom: 16.0, left: pad })
            .max_width(FOCUS_W)
            .height(Length::Fill);
        container(column).center_x(Length::Fill).height(Length::Fill).into()
    });
    container(column![bar, kit::rule(p.line), body])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.panel)), ..Default::default() })
        .into()
}

fn full_view(a: &Ask) -> El<'_, Msg> {
    let p = a.mode.palette();
    if a.focus_mode {
        return focus_view(a);
    }
    let t = &a.tabs[a.active];
    let body = iced::widget::responsive(move |size| {
        let narrow = size.width < SIDE_AT;
        let compact = size.width < COMPACT_AT || (a.show_side(narrow, t) && size.width - 300.0 < COMPACT_AT);
        kit::set_layout(compact, compact);
        let pad = if compact {
            Padding { top: 12.0, right: 12.0, bottom: 10.0, left: 12.0 }
        } else {
            Padding { top: 24.0, right: 32.0, bottom: 16.0, left: 32.0 }
        };
        let show_side = a.show_side(narrow, t);
        let main_w = if show_side && !narrow { size.width - 300.0 } else { size.width };
        let main = column![conversation(t, a.now, !show_side, p), notice_and_composer(a, main_w, p)]
            .spacing(16)
            .padding(pad)
            .width(Length::Fill);
        let inner: El<'_, Msg> = if narrow {
            if show_side { sidebar(t, Length::Fill, p) } else { main.into() }
        } else if show_side {
            row![main, kit::vrule(p.line_strong), sidebar(t, Length::Fixed(300.0), p)].into()
        } else {
            main.into()
        };
        let mut layout = column![];
        if size.width < 740.0 {
            layout = layout.push(container(kit::label("Ask", p)).padding(Padding::from([9, 12])));
        }
        layout
            .push(tab_bar(a, narrow, size.width, p))
            .push(kit::rule(p.line_strong))
            .push(container(inner).height(Length::Fill))
            .into()
    });
    let base = container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.panel)), ..Default::default() });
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
        None => base.into(),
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
    let tabs = scrollable(kit::segmented(&names, pop.tab, Msg::PickTab, p))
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
        container(scrollable(rows)).height(300).width(Length::Fill).into()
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
            "NO CLOUD CONNECTED YET: SETTINGS, AI AND MODELS, CLOUD.",
            crate::theme::T_LABEL,
            p.muted,
        ));
    }
    if pop.busy {
        c = c.push(kit::mono("SWITCHING...", crate::theme::T_LABEL, p.signal));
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
    let input = text_input("search past chats", &h.query)
        .id(HIST_SEARCH)
        .on_input(Msg::HistQuery)
        .font(label_font())
        .size(12)
        .padding(Padding::from([11, 12]))
        .style(move |_, _| text_input::Style {
            background: Background::Color(p.inset),
            border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
            icon: p.muted,
            placeholder: p.dim,
            value: p.text,
            selection: Color { a: 0.35, ..p.signal },
        });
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
                kit::key("Delete", Key::Signal, Some(Msg::HistDelete(s.id.clone())), p),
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
    let c = column![head, search, container(scrollable(rows)).height(Length::Fixed(360.0))].spacing(12);
    container(kit::floating(c.padding(14), p)).max_width(560).into()
}

fn tab_bar<'a>(a: &'a Ask, narrow: bool, total_w: f32, p: &'static Palette) -> El<'a, Msg> {
    let mut r = row![].height(40).align_y(Alignment::Center);
    for (i, t) in a.tabs.iter().enumerate() {
        let on = i == a.active;
        let v = t.born.value;
        let name = if t.title.is_empty() { "New chat".to_string() } else { short_title(&t.title) };
        let name = kit::ellipsize(&name, if kit::compact() { 10 } else { 20 });
        let fg = fade(if on { p.text } else { p.muted }, v);
        let face = button(
            container(
                row![
                    kit::led(fade(t.led(p), v), 6.0),
                    text(name).font(label_font()).size(crate::theme::T_LABEL).color(fg),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .center_y(Length::Fill),
        )
        .padding(Padding { top: 0.0, right: 6.0, bottom: 0.0, left: 16.0 })
        .height(Length::Fill)
        .style(|_, _| button::Style::default())
        .on_press(Msg::Select(i));
        let close = button(container(kit::icon(kit::Icon::Close, 11.0, p.dim)).center_y(Length::Fill))
            .padding(Padding { top: 0.0, right: 16.0, bottom: 0.0, left: 6.0 })
            .height(Length::Fill)
            .style(move |_, s| button::Style {
                text_color: if matches!(s, button::Status::Hovered) { p.signal } else { p.dim },
                ..Default::default()
            })
            .on_press(Msg::Close(i));
        let close = kit::tip(close, "Close chat", p);
        let face: El<'a, Msg> = if t.title.is_empty() { face.into() } else { kit::tip(face, t.title.trim(), p) };
        let cell = container(row![face, close].align_y(Alignment::Center)).height(Length::Fill).style(move |_| {
            container::Style {
                background: Some(Background::Color(if on { p.panel } else { Color::TRANSPARENT })),
                ..Default::default()
            }
        });
        r = r.push(cell).push(kit::vrule(p.line_strong));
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
        scrollable(r)
            .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(3).scroller_width(3)))
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill);
    let active_tab = &a.tabs[a.active];
    let shown = a.show_side(narrow, active_tab);
    let plan_label = if active_tab.plan.is_empty() {
        "PLAN".to_string()
    } else {
        let settled = active_tab.plan.iter().filter(|s| s.settled()).count();
        format!("PLAN · {settled}/{}", active_tab.plan.len())
    };
    let side = button(
        container(
            row![
                kit::icon(kit::Icon::Spark, 14.0, if shown { p.signal } else { p.text }),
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
    .on_press(Msg::Side(!shown));
    let side_btn = kit::tip(side, if shown { "Hide plan pane" } else { "Show plan & memory" }, p);
    let end = (!active_tab.plan.is_empty()).then_some(side_btn);
    let frow = row![kit::icon(kit::Icon::Maximise, 14.0, p.text)].align_y(Alignment::Center);
    let focus = button(container(frow).center_y(Length::Fill))
        .height(Length::Fill)
        .padding(Padding::from([0, 12]))
        .style(move |_, s| button::Style {
            background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
            ..Default::default()
        })
        .on_press(Msg::FocusMode(true));
    let focus = kit::tip(focus, "Focus: just the conversation (Ctrl Shift F)", p);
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
    // Keep New visible when the tab list scrolls. A second line clears the floating
    // window strip on a narrow tile, where reserving its full width would hide the tabs.
    let mut bar = row![tabs, kit::vrule(p.line_strong), plus, focus, hist].extend(end).height(40);
    if total_w >= 740.0 {
        bar = bar.push(kit::strip_room());
    }
    container(bar)
        .height(40)
        .style(move |_| container::Style { background: Some(Background::Color(p.inset)), ..Default::default() })
        .into()
}

/// The beat of the working indicator: one lap of the border, and one breath of the mark.
const LAP: f32 = 2.4;
const BREATH: f32 = 1.6;

/// The working indicator's border: a hairline box with a short bright segment running round it.
struct Runner {
    phase: f32,
    line: Color,
    lit: Color,
}

impl<M> iced::widget::canvas::Program<M> for Runner {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::widget::canvas::{Frame, Path, Stroke};
        let mut f = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width - 1.0, bounds.height - 1.0);
        f.stroke(
            &Path::rectangle(iced::Point::new(0.5, 0.5), iced::Size::new(w, h)),
            Stroke::default().with_color(self.line).with_width(1.0),
        );
        let lap = 2.0 * (w + h);
        let seg = runner_points(self.phase * lap, lap * 0.12, w, h);
        let path = Path::new(|b| {
            for (k, pt) in seg.iter().enumerate() {
                if k == 0 { b.move_to(*pt) } else { b.line_to(*pt) }
            }
        });
        f.stroke(&path, Stroke::default().with_color(self.lit).with_width(2.0));
        vec![f.into_geometry()]
    }
}

/// The points of a stretch `len` long that starts `from` along a `w` x `h` box's edge
/// (clockwise from the top left), with a point at each corner it turns.
fn runner_points(from: f32, len: f32, w: f32, h: f32) -> Vec<iced::Point> {
    let lap = 2.0 * (w + h);
    let at = |d: f32| {
        let d = d.rem_euclid(lap);
        let (x, y) = if d < w {
            (d, 0.0)
        } else if d < w + h {
            (w, d - w)
        } else if d < 2.0 * w + h {
            (w - (d - w - h), h)
        } else {
            (0.0, h - (d - 2.0 * w - h))
        };
        iced::Point::new(x + 0.5, y + 0.5)
    };
    let start = from.rem_euclid(lap);
    let mut pts = vec![at(start)];
    for c in [w, w + h, 2.0 * w + h, lap, lap + w, lap + w + h, lap + 2.0 * w + h] {
        if c > start && c < start + len {
            pts.push(at(c));
        }
    }
    pts.push(at(start + len));
    pts
}

/// What the chat is doing now, in a hairline box with a segment running round it and the spark
/// mark breathing; a retry shows in the signal colour with its countdown.
fn working<'a>(t: &'a Tab, now: Instant, p: &'static Palette) -> El<'a, Msg> {
    let secs = now.saturating_duration_since(t.since).as_secs_f32();
    let phase = (secs / LAP).fract();
    let breath = 0.55 + 0.45 * (secs / BREATH * std::f32::consts::TAU).cos();
    let retry = t.retry_at.and_then(|r| r.checked_duration_since(now));
    let (words, c) = match retry {
        _ if t.paused => ("Paused at the next step boundary".into(), p.signal),
        Some(left) => (format!("model busy · retrying in {}s", left.as_secs() + 1), p.signal),
        None => (format!("{} · {}s", t.waiting, secs as u64), p.muted),
    };
    let lit = if retry.is_some() { p.signal } else { p.spark };
    // Long status lines (a prompt being read, a retry) wrap: the box grows to its words and is
    // never wider than the conversation.
    let words =
        text(words).font(label_font()).size(crate::theme::T_LABEL).color(c).wrapping(text::Wrapping::WordOrGlyph);
    let inside = container(
        row![kit::icon(kit::Icon::Spark, 14.0, fade(lit, breath)), words].spacing(10).align_y(Alignment::Center),
    )
    .padding(Padding::from([9, 12]))
    .max_width(806);
    // The words set the box's size (a stack takes its first layer's); the border is drawn over it.
    let border =
        iced::widget::canvas(Runner { phase, line: p.line_strong, lit }).width(Length::Fill).height(Length::Fill);
    stack![inside, border].into()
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
    container(col)
        .max_width(860)
        .style(move |_| container::Style {
            border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .into()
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
fn thinking_row<'a>(item: &'a Item, i: usize, th: &'a Thought, live: bool, p: &'static Palette) -> El<'a, Msg> {
    let v = item.born.value;
    let words = th.text.split_whitespace().count();
    let title = if live { "THINKING".to_string() } else { format!("THOUGHT · {words} WORDS") };
    let head = row![
        kit::mono(if th.open { "−" } else { "+" }, crate::theme::T_LABEL, fade(p.dim, v)),
        kit::mono(title, crate::theme::T_LABEL, fade(if live { p.spark } else { p.muted }, v)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let mut col = column![head].spacing(4);
    if th.open {
        col = col.push(selectable(item, i, 0, ui(), crate::theme::T_BODY, fade(p.text, v), p));
    } else {
        let last = th.text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        col = col.push(
            text(kit::ellipsize(last, if kit::compact() { 72 } else { 140 }))
                .font(ui())
                .size(crate::theme::T_BODY)
                .color(fade(p.muted, v))
                .wrapping(text::Wrapping::WordOrGlyph),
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
        kit::Icon::Spark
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
    let mut col = column![].spacing(16).width(Length::Fill);
    if t.items.is_empty() && !t.running {
        col = col.push(text("What would you like to do?").font(ui()).size(crate::theme::T_H2).color(p.text));
    }
    // "TRIP" labels the first thing after a request; later pieces line up under it.
    let mut after_you = false;
    let mut i = 0;
    while i < t.items.len() {
        let item = &t.items[i];
        let v = item.born.value;
        let shift = ((1.0 - v) * 14.0).max(0.0);
        match &item.kind {
            Kind::You(_) => {
                col = col.push(who("YOU", p.signal, message(item, i, p), shift, v));
                after_you = true;
            }
            Kind::Text(_) => {
                col = col.push(who(if after_you { "TRIP" } else { "" }, p.spark, message(item, i, p), shift, v));
                after_you = false;
            }
            Kind::Note(_) => {
                let words = selectable(item, i, 0, label_font(), crate::theme::T_LABEL, fade(p.muted, v), p);
                let body = row![container(words).max_width(760), copy_key(i, p)].spacing(8);
                col = col.push(who("", p.spark, body.into(), shift, v));
            }
            Kind::Thinking(th) => {
                let live = t.running && i + 1 == t.items.len();
                let tag = if after_you { "TRIP" } else { "" };
                col = col.push(who(tag, p.spark, thinking_row(item, i, th, live, p), shift, v));
                after_you = false;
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
                col = col.push(who("", p.spark, body, shift, v));
            }
            Kind::Tool(_) => {
                // A run of steps is one bordered table.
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
                let mut table = column![kit::key(&summary, Key::Ghost, Some(Msg::Activity(start)), p)];
                if expanded {
                    for (n, (j, nested, status)) in nest_order(&t.items, start, i, t.running).into_iter().enumerate() {
                        let it = &t.items[j];
                        if let Kind::Tool(tool) = &it.kind {
                            table = table.push(step_row(j, n + 1, it, tool, (status, nested), it.born.value, p));
                        }
                    }
                }
                let table = container(table).max_width(860).style(move |_| container::Style {
                    border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
                    ..Default::default()
                });
                col = col.push(who(if after_you { "TRIP" } else { "" }, p.spark, table.into(), shift, v));
                after_you = false;
            }
        }
        i += 1;
    }
    if plan_inline && !t.plan.is_empty() && (t.running || t.plan.iter().any(|s| !s.settled())) {
        col = col.push(who("", p.spark, plan_card(&t.plan, p), 0.0, 1.0));
    }
    if let Some(req) = &t.pending {
        col = col.push(ok_box(req, t.instead.as_deref(), p));
    } else if t.running {
        col = col.push(who("", p.spark, working(t, now, p), 0.0, 1.0));
    }
    crate::elastic::elastic(scrollable(col).anchor_bottom().height(Length::Fill).width(Length::Fill)).into()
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
            scrollable(container(body).padding(Padding::from([10, 12])))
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
    let mut keys = column![copy_key(i, p)].spacing(2);
    if reply {
        // Formatted text can't be dragged across: this shows the reply's own text to select.
        let b = button(container(kit::mono(if item.raw { "MD" } else { "TXT" }, 9.5, p.muted)).center(Length::Fill))
            .width(28)
            .height(22)
            .padding(0)
            .style(move |_, s| button::Style {
                background: matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised)),
                ..Default::default()
            })
            .on_press(Msg::Raw(i));
        keys = keys.push(kit::tip(b, if item.raw { "Show formatted" } else { "Show as text to select" }, p));
    }
    row![container(content).max_width(760), keys].spacing(8).align_y(Alignment::Start).into()
}

fn who<'a>(name: &'static str, c: Color, body: El<'a, Msg>, shift: f32, v: f32) -> El<'a, Msg> {
    if kit::compact() {
        if name.is_empty() {
            return body;
        }
        return column![kit::label_c(name, c), body].spacing(5).into();
    }
    let tag =
        container(text(crate::theme::shown(name)).font(label_font()).size(crate::theme::T_LABEL).color(fade(c, v)))
            .width(if kit::compact() { 34 } else { 40 })
            .padding(Padding { top: 3.0, ..Padding::ZERO });
    row![tag, body].spacing(14).padding(Padding { left: shift, ..Padding::ZERO }).into()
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
    v: f32,
    p: &'static Palette,
) -> El<'a, Msg> {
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
            .clip(true),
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
    ];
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
        // A sub-agent's step: indented under its agent, behind a green hairline.
        let body = column![col, kit::rule(p.line)].width(Length::Fill);
        return row![Space::new().width(26), kit::vrule(fade(p.spark, v)), body].height(Length::Shrink).into();
    }
    column![col, kit::rule(p.line)].into()
}

fn ok_box<'a>(req: &'a Confirm, instead: Option<&'a str>, p: &'static Palette) -> El<'a, Msg> {
    let mut words = column![
        kit::label_c("Needs your ok", p.signal),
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
        kit::ikey(kit::Icon::Check, "Allow", Key::Solid, Some(Msg::Decide(Decision::Allow)), p),
        kit::ikey(kit::Icon::Close, "Deny", Key::Ghost, Some(Msg::Decide(Decision::Deny)), p),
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
    .spacing(8)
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
        let input = text_input("What should Trip do instead?", note)
            .id(INSTEAD)
            .on_input(Msg::InsteadDraft)
            .on_submit(Msg::InsteadSend)
            .size(15)
            .padding(Padding::from([10, 12]))
            .width(Length::Fill)
            .style(move |_, _| text_input::Style {
                background: Background::Color(p.inset),
                border: Border { color: p.text, width: 1.0, radius: 0.0.into() },
                icon: p.muted,
                placeholder: p.dim,
                value: p.text,
                selection: Color { a: 0.35, ..p.signal },
            });
        let send = (!note.trim().is_empty()).then_some(Msg::InsteadSend);
        inside = inside.push(
            row![input, kit::ikey(kit::Icon::Send, "Deny and send", Key::Signal, send, p)]
                .spacing(8)
                .align_y(Alignment::Center),
        );
    }
    let boxed = container(inside).padding(Padding::from([16, 18])).max_width(806).style(move |_| container::Style {
        background: Some(Background::Color(mix(p.panel, p.signal, 0.06))),
        border: Border { color: p.signal, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    row![Space::new().width(if kit::compact() { 0 } else { 54 }), boxed].into()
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
    if !a.has_model {
        let words = text("Download one or connect a cloud to start asking.")
            .font(ui())
            .size(crate::theme::T_SMALL)
            .color(p.muted);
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
            .style(move |_| container::Style {
                border: Border { color: p.signal, width: 1.0, radius: 0.0.into() },
                ..Default::default()
            }),
        );
    }
    let hover = move |s: button::Status| matches!(s, button::Status::Hovered).then_some(Background::Color(p.raised));
    let prompt = container(kit::mono(">", crate::theme::T_LABEL, p.spark))
        .padding(Padding::from([0, cm.model_pad]))
        .center_y(Length::Fill);
    let hint = match (t.items.is_empty(), cm.short_hint) {
        (true, true) => "Ask anything…",
        (false, true) => "Reply…",
        (true, false) => "Ask anything, or / for commands",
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
    let label = if a.has_model {
        format!("{} · {}", if a.model.1 { "Local" } else { "Cloud" }, a.model.0)
    } else {
        "NO MODEL".into()
    };
    let model_face: El<'a, Msg> = if kit::compact() {
        kit::mono(if a.model.1 { "Local" } else { "Cloud" }, crate::theme::T_LABEL, p.muted)
    } else {
        kit::mono(kit::ellipsize(&label, cm.model_chars), crate::theme::T_LABEL, p.muted)
    };
    let model = button(container(model_face).center_y(Length::Fill))
        .padding(Padding::from([0, cm.model_pad]))
        .height(Length::Fill)
        .style(move |_, s| button::Style { background: hover(s), ..Default::default() })
        .on_press(Msg::PickOpen);
    let model = kit::tip(model, format!("Model: {label} · {}. Click to switch", trip::model::tier_label()), p);
    let mic = button(container(kit::icon(kit::Icon::Mic, 16.0, p.text)).center(Length::Fill))
        .width(cm.btn_w)
        .height(Length::Fill)
        .padding(0)
        .style(move |_, s| button::Style { background: hover(s), ..Default::default() })
        .on_press(Msg::Dictate);
    let mic = kit::tip(mic, "Dictate", p);
    let talk = button(
        container(kit::icon(kit::Icon::Sound, 16.0, if a.talking { p.spark } else { p.text })).center(Length::Fill),
    )
    .width(cm.btn_w)
    .height(Length::Fill)
    .padding(0)
    .style(move |_, s| button::Style { background: hover(s), ..Default::default() })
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
        } else if !kit::compact() {
            controls = controls.push(kit::label("Guidance applies at the next model turn", p));
        }
        col = col.push(controls);
    }
    let (glyph, msg, word) =
        if t.running { (kit::Icon::Stop, Msg::Stop, "Stop") } else { (kit::Icon::Send, Msg::Send, "Send") };
    let send = button(container(kit::icon(glyph, 18.0, p.on_signal)).center(Length::Fill))
        .width(cm.btn_w)
        .height(Length::Fill)
        .padding(0)
        .style(move |_, s| button::Style {
            background: Some(Background::Color(if matches!(s, button::Status::Hovered) { p.text } else { p.signal })),
            text_color: p.on_signal,
            ..Default::default()
        })
        .on_press(msg);
    let send = kit::tip(send, word, p);
    let composer = container(
        row![
            prompt,
            kit::vrule(p.line_strong),
            input,
            kit::vrule(p.line_strong),
            model,
            kit::vrule(p.line_strong),
            mic,
            talk,
            send,
        ]
        .align_y(Alignment::Center),
    )
    .height(56)
    .style(move |_| container::Style {
        background: Some(Background::Color(p.inset)),
        border: Border { color: p.text, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    if t.widget {
        col = col.push(
            text(crate::theme::shown("DESCRIBE A WIDGET · e.g. 'CPU graph with refresh', 'bitcoin price', 'pomodoro timer', 'battery and Wi-Fi'"))
                .font(label_font())
                .size(crate::theme::T_LABEL)
                .color(p.muted)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    col.push(composer).into()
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
    scrollable(container(column![plan, Space::new().height(18), memory_box]).width(width))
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
    fn titles_are_short_and_upper() {
        assert_eq!(short_title("fix  wi-fi"), "FIX WI-FI");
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
    fn the_runner_turns_corners() {
        // A 100 x 20 box: a stretch from 90 along the top, 30 long, ends 20 down the right side.
        let pts = runner_points(90.0, 30.0, 100.0, 20.0);
        assert_eq!(pts.len(), 3);
        assert_eq!((pts[1].x, pts[1].y), (100.5, 0.5));
        assert_eq!((pts[2].x, pts[2].y), (100.5, 20.5));
        // Past the end of the lap it wraps to the start.
        let pts = runner_points(235.0, 10.0, 100.0, 20.0);
        assert_eq!((pts[1].x, pts[1].y), (0.5, 0.5));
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
            next_id: 1,
            model: (String::new(), true),
            has_model: true,
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            focus_mode: false,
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
            next_id: 1,
            model: (String::new(), true),
            has_model: true,
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            focus_mode: false,
            side_open: None,
            hist: None,
            remember: false,
            remembered: String::new(),
        };
        assert!(!a.show_side(false, &a.tabs[0]));
        assert!(!a.show_side(true, &a.tabs[0]));
        a.tabs[0].plan.push(PlanStep { text: "Check logs".into(), done: false, blocked: None });
        assert!(a.show_side(false, &a.tabs[0]));
        assert!(!a.show_side(true, &a.tabs[0]));
        a.side_open = Some(false);
        assert!(!a.show_side(false, &a.tabs[0]));
        a.side_open = Some(true);
        assert!(a.show_side(true, &a.tabs[0]));
        // Focus mode: in with the key, out with Esc; history and the model list close on entry.
        a.hist = Some(Hist { all: Vec::new(), query: String::new(), loading: false, confirm: None });
        let _ = super::step(&mut a, Msg::FocusToggle);
        assert!(a.focus_mode && a.hist.is_none());
        let _ = super::step(&mut a, Msg::Win(kit::Win::Escape));
        assert!(!a.focus_mode);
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
            next_id: 1,
            model: (String::new(), true),
            has_model: true,
            focused: Arc::new(AtomicBool::new(true)),
            win_focus: true,
            now: Instant::now(),
            focus_mode: false,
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
