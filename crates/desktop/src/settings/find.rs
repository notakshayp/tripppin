//! FIND: matches settings by keyword, and runs "say what to change" requests through the agent
//! with a settings-only brief. The plan shows first and risky steps ask, as in Ask.

use super::{PAGES, ui};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::Task;
use iced::widget::{column, container, row, text};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;
use trip::agent::{self, Ui};
use trip::model::PlanStep;
use trip::session::Session;
use trip::tools::{Confirm, Decision};

/// What each page holds, by the words people use for it.
const KEYWORDS: [&str; 15] = [
    "wifi wi-fi wireless network internet connect password ssid",
    "bluetooth pair headphones speaker",
    "display scale zoom resolution brightness monitor screen refresh",
    "sound volume mute audio speaker microphone output",
    "appearance theme dark light mode graphite bone colour color signal accent motion animation grid corners lock",
    "desktop windows dock gaps border workspace layout tiling snap zones floating manual split",
    "widgets widget",
    "ai models model local cloud key provider search web",
    "voice dictation speech whisper",
    "privacy permissions admin sudo ask before",
    "keyboard mouse touchpad scroll tap repeat",
    "battery power charge sleep suspend",
    "updates update upgrade packages",
    "about version hardware diagnostics export",
    "default apps browser email mail files text pdf open with mime",
];

pub fn matches(page: usize, q: &str) -> bool {
    let q = q.trim().to_lowercase();
    q.is_empty()
        || PAGES[page].to_lowercase().contains(&q)
        || KEYWORDS[page].contains(&q)
        || trip::settingsreg::search(&q).iter().any(|s| s.page == PAGES[page])
}

pub fn first_match(q: &str) -> Option<usize> {
    (0..PAGES.len()).find(|&i| matches(i, q))
}

/// The page whose keywords share most words with a request.
fn best_page(request: &str) -> Option<usize> {
    let words: Vec<String> = request.to_lowercase().split_whitespace().map(str::to_string).collect();
    (0..PAGES.len())
        .map(|i| (i, words.iter().filter(|w| w.len() > 2 && KEYWORDS[i].split(' ').any(|k| k == w.as_str())).count()))
        .map(|(i, n)| {
            let hits = trip::settingsreg::search(request).iter().filter(|s| s.page == PAGES[i]).count();
            (i, n + hits)
        })
        .filter(|x| x.1 > 0)
        .max_by_key(|x| x.1)
        .map(|x| x.0)
}

const BRIEF_HEAD: &str = "You are changing this computer's settings for the person, from the Settings app. Only change \
settings: do not install, delete or browse. Use the setting tool, which checks each value against its allowed range, \
for any of these settings:\n";

const BRIEF_TAIL: &str = "\nIf a request needs something these cannot do, say so in one sentence. Call plan first with the \
steps, then do them, then reply in one sentence. Request: ";

fn brief() -> String {
    format!("{BRIEF_HEAD}{}{BRIEF_TAIL}", trip::settingsreg::brief())
}

pub struct Run {
    pub request: String,
    plan: Vec<PlanStep>,
    steps: Vec<String>,
    ask: Option<(String, Confirm)>,
    answer: Option<Result<String, String>>,
    reply: Sender<Decision>,
    cancel: Arc<AtomicBool>,
    goto: Option<usize>,
}

impl Run {
    pub fn busy(&self) -> bool {
        self.answer.is_none()
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug)]
pub enum Ev {
    Plan(Vec<PlanStep>),
    Step(String, String),
    Ask(String, Confirm),
    Done(Result<String, String>),
}

#[derive(Clone, Debug)]
pub enum Msg {
    Ev(Ev),
    Decide(Decision),
    Close,
    Goto(usize),
}

struct Agent {
    tx: iced::futures::channel::mpsc::UnboundedSender<Ev>,
    answers: std::sync::mpsc::Receiver<Decision>,
    cancel: Arc<AtomicBool>,
}

impl Ui for Agent {
    fn text(&mut self, _: &str) {}
    fn step(&mut self, label: &str, detail: &str) {
        let _ = self.tx.unbounded_send(Ev::Step(label.into(), detail.into()));
    }
    fn output(&mut self, _: &str) {}
    fn note(&mut self, _: &str) {}
    fn plan(&mut self, steps: &[PlanStep]) {
        let _ = self.tx.unbounded_send(Ev::Plan(steps.to_vec()));
    }
    fn confirm(&mut self, label: &str, _detail: &str, req: &Confirm) -> Decision {
        let _ = self.tx.unbounded_send(Ev::Ask(label.into(), req.clone()));
        loop {
            match self.answers.recv_timeout(Duration::from_millis(200)) {
                Ok(d) => return d,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !self.cancel.load(Ordering::Relaxed) => {}
                Err(_) => return Decision::Deny,
            }
        }
    }
}

/// Makes every kind of change ask first while a request runs, then puts the person's choice back.
struct AskAll(Option<String>);

impl AskAll {
    fn new() -> Self {
        let file = trip::paths::config_dir().join("ask-before");
        let prev = std::fs::read_to_string(&file).ok();
        trip::tools::set_ask_before(&trip::tools::KINDS.map(|k| k.0.to_string()));
        AskAll(prev)
    }
}

impl Drop for AskAll {
    fn drop(&mut self) {
        let file = trip::paths::config_dir().join("ask-before");
        match &self.0 {
            Some(t) => {
                let _ = std::fs::write(file, t);
            }
            None => {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}

/// Starts the agent on a request; its events come back as `Msg::Ev`.
pub fn start(request: String) -> (Run, Task<Msg>) {
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    let (reply, answers) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let goto = best_page(&request);
    let run = Run {
        request: request.clone(),
        plan: vec![],
        steps: vec![],
        ask: None,
        answer: None,
        reply,
        cancel: cancel.clone(),
        goto,
    };
    let done = tx.clone();
    std::thread::spawn(move || {
        let mut session = Session::new("settings");
        session.ask(&format!("{}{request}", brief()));
        let mut ui = Agent { tx, answers, cancel: cancel.clone() };
        let _ask = AskAll::new();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| agent::run(&mut session, &cancel, &mut ui)))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("something went wrong inside")));
        let _ = done.unbounded_send(Ev::Done(r.map(|d| d.answer).map_err(|e| format!("{e:#}"))));
    });
    (run, Task::run(rx, Msg::Ev))
}

/// Applies an event; true when the run finished (the caller reloads what the pages show).
pub fn update(run: &mut Option<Run>, m: Msg) -> bool {
    let Some(r) = run else { return false };
    match m {
        Msg::Ev(Ev::Plan(p)) => r.plan = p,
        Msg::Ev(Ev::Step(a, b)) => r.steps.push(format!("{a} {b}")),
        Msg::Ev(Ev::Ask(l, c)) => r.ask = Some((l, c)),
        Msg::Ev(Ev::Done(a)) => {
            r.ask = None;
            r.answer = Some(a);
            return true;
        }
        Msg::Decide(d) => {
            r.ask = None;
            let _ = r.reply.send(d);
        }
        Msg::Goto(_) => {}
        Msg::Close => {
            r.stop();
            *run = None;
        }
    }
    false
}

pub fn view<'a>(r: &'a Run, p: &'static Palette) -> El<'a, Msg> {
    let mut c = column![kit::label("You asked", p), kit::body(&r.request, p)].spacing(10);
    if !r.plan.is_empty() {
        c = c.push(kit::label("Plan", p));
        for s in &r.plan {
            c = c.push(row![kit::led(if s.done { p.spark } else { p.dim }, 8.0), kit::body(&s.text, p)].spacing(10));
        }
    }
    if r.plan.is_empty() {
        for s in r.steps.iter().filter(|s| !s.starts_with("plan")) {
            c = c.push(kit::label(kit::ellipsize(s, 90), p));
        }
    }
    if let Some((label, req)) = &r.ask {
        let mut ask =
            column![kit::label_c(format!("Ask first: {}", req.title), p.signal), kit::body(label, p)].spacing(8);
        for (k, v) in &req.lines {
            ask = ask.push(row![kit::label(k, p), text(v.clone()).size(13).color(p.text)].spacing(10));
        }
        ask = ask.push(
            row![
                kit::key("Apply", Key::Solid, Some(Msg::Decide(Decision::Allow)), p),
                kit::key("Cancel", Key::Ghost, Some(Msg::Decide(Decision::Deny)), p),
            ]
            .spacing(10),
        );
        c = c.push(kit::panel(container(ask).padding(14), p.inset, p.signal));
    }
    match &r.answer {
        Some(Ok(a)) => c = c.push(kit::body(a, p)),
        Some(Err(e)) => c = c.push(kit::label_c(format!("Couldn't do that: {e}"), p.signal)),
        None if r.ask.is_none() => c = c.push(ui::muted("Working…", p)),
        None => {}
    }
    let done = r.answer.is_some();
    let mut keys = row![kit::key(if done { "Done" } else { "Stop" }, Key::Ghost, Some(Msg::Close), p)].spacing(10);
    if let (true, Some(g)) = (done, r.goto) {
        keys = keys.push(kit::key(format!("Open {}", PAGES[g]), Key::Solid, Some(Msg::Goto(g)), p));
    }
    c = c.push(keys);
    crate::kit::scroll(container(c).padding(32)).into()
}
