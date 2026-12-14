//! tripd (`trip serve`): the agent as a user-session daemon. Ask, `trip do` and `trip ask` are
//! clients on `$XDG_RUNTIME_DIR/tripppin-agent.sock`, so a task keeps running (with its jobs and
//! its questions to the person) when the window that started it closes, and a client that comes
//! back reattaches to it.
//!
//! The protocol is JSON lines. A client sends one request (`run`, `attach`, `ask`, `status`) and
//! then reads events until `done`; on the same connection it may send `decide` (an answer to a
//! `confirm`) and `stop`.

use crate::agent::{self, Done, Ui};
use crate::model::{PlanStep, Usage};
use crate::session::{self, Session};
use crate::tools::{Confirm, Decision};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// The graphical session's variables a client passes on, so apps the agent opens and password
/// pop-ups appear on the person's screen even when tripd was started at boot.
const SESSION_VARS: &[&str] = &[
    "WAYLAND_DISPLAY",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "SWAYSOCK",
];

static ENV: RwLock<Vec<(String, String)>> = RwLock::new(Vec::new());

/// Variables to give every program the agent starts (see `SESSION_VARS`).
pub fn session_env() -> Vec<(String, String)> {
    ENV.read().map(|e| e.clone()).unwrap_or_default()
}

/// A session variable: the newest client's, else this process's own.
pub fn env_var(name: &str) -> Option<String> {
    session_env().into_iter().find(|(k, _)| k == name).map(|(_, v)| v).or_else(|| std::env::var(name).ok())
}

fn own_env() -> Vec<(String, String)> {
    SESSION_VARS.iter().filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v))).collect()
}

pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("TRIPPPIN_AGENT_SOCK") {
        return PathBuf::from(p);
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", crate::quiet::my_uid())))
        .join("tripppin-agent.sock")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// A new request in session `session` (a new session when `None`).
    Run {
        session: Option<String>,
        source: String,
        text: String,
        #[serde(default)]
        env: Vec<(String, String)>,
    },
    /// Follow a running session's events.
    Attach {
        session: String,
    },
    Pause {
        session: String,
        on: bool,
    },
    Steer {
        session: String,
        text: String,
    },
    /// One question, no tools (`trip ask`).
    Ask {
        text: String,
    },
    /// The ids of the sessions running now.
    Status,
    /// Run a Tripper now. tripd answers `started` and the run carries on without the client.
    Tripper {
        id: String,
        #[serde(default)]
        env: Vec<(String, String)>,
    },
    /// On a run or attach connection: the answer to the pending `confirm`. `note` goes with
    /// `instead` (newer clients only; it defaults to empty).
    Decide {
        decision: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
    },
    /// On a run or attach connection: stop the task.
    Stop,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum Event {
    Started {
        session: String,
    },
    Text {
        text: String,
    },
    Step {
        label: String,
        detail: String,
        full: String,
    },
    Output {
        line: String,
    },
    Note {
        text: String,
    },
    StepDone {
        ok: bool,
    },
    Thinking,
    Waiting {
        what: String,
    },
    Usage {
        usage: Usage,
    },
    Plan {
        steps: Vec<PlanStep>,
    },
    Confirm {
        label: String,
        detail: String,
        kind: String,
        title: String,
        lines: Vec<(String, String)>,
        /// What "always allow" remembers (newer servers only).
        #[serde(default)]
        pattern: String,
    },
    Result {
        text: String,
    },
    Done {
        ok: bool,
        answer: String,
        error: String,
        stats: Option<String>,
    },
    Status {
        running: Vec<String>,
    },
    /// The model's working as it streams (newer clients only; older ones skip events they
    /// don't know).
    Reasoning {
        text: String,
    },
    /// The model server failed; trying again in `secs` (`status` 0: the connection dropped).
    Retrying {
        secs: u64,
        status: u16,
    },
}

fn decision_word(d: &Decision) -> (&'static str, String) {
    match d {
        Decision::Allow => ("allow", String::new()),
        Decision::AllowAlways => ("always", String::new()),
        Decision::Deny => ("deny", String::new()),
        Decision::DenyInstead(note) => ("instead", note.clone()),
    }
}

fn decision_of(w: &str, note: String) -> Decision {
    match w {
        "allow" => Decision::Allow,
        "always" => Decision::AllowAlways,
        "instead" => Decision::DenyInstead(note),
        _ => Decision::Deny,
    }
}

fn send_line<T: Serialize>(s: &mut UnixStream, v: &T) -> bool {
    let Ok(mut line) = serde_json::to_string(v) else { return false };
    line.push('\n');
    s.write_all(line.as_bytes()).is_ok()
}

// ---- the daemon --------------------------------------------------------------------------

/// A task running in tripd, and who is watching it.
#[derive(Default)]
struct Run {
    paused: AtomicBool,
    steering: Mutex<Vec<String>>,
    cancel: Arc<AtomicBool>,
    subs: Mutex<Vec<UnixStream>>,
    decide: Mutex<Option<Sender<Decision>>>,
    /// What a client that attaches now needs to draw the task: the plan, the memory, what it's
    /// waiting on, and a question that is still open.
    catch_up: Mutex<Vec<Event>>,
    /// A Tripper's run (its id, name and session) and its run file, where every event is kept.
    tripper: Option<(String, String, String)>,
    log: Mutex<Option<std::fs::File>>,
}

impl Run {
    fn broadcast(&self, ev: &Event) {
        if let Some(f) = self.log.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            && let Ok(line) = serde_json::to_string(ev)
        {
            let _ = writeln!(f, "{line}");
        }
        {
            let mut c = self.catch_up.lock().unwrap_or_else(|e| e.into_inner());
            let same = |e: &Event| std::mem::discriminant(e) == std::mem::discriminant(ev);
            match ev {
                Event::Plan { .. } | Event::Usage { .. } | Event::Waiting { .. } | Event::Confirm { .. } => {
                    c.retain(|e| !same(e));
                    c.push(ev.clone());
                }
                Event::StepDone { .. } | Event::Step { .. } => c.retain(|e| !matches!(e, Event::Confirm { .. })),
                _ => {}
            }
        }
        let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        subs.retain_mut(|s| send_line(s, ev));
    }
}

fn runs() -> &'static Mutex<HashMap<String, Arc<Run>>> {
    static RUNS: std::sync::OnceLock<Mutex<HashMap<String, Arc<Run>>>> = std::sync::OnceLock::new();
    RUNS.get_or_init(Default::default)
}

/// The agent's `Ui` inside tripd: every event goes to whoever is attached.
struct Broadcast {
    run: Arc<Run>,
    answers: Receiver<Decision>,
    full: String,
}

impl Ui for Broadcast {
    fn checkpoint(&mut self) -> Vec<String> {
        if self.run.paused.load(Ordering::Acquire) {
            self.waiting("Paused");
            while self.run.paused.load(Ordering::Acquire) && !self.run.cancel.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        std::mem::take(&mut *self.run.steering.lock().unwrap_or_else(|e| e.into_inner()))
    }
    fn text(&mut self, piece: &str) {
        self.run.broadcast(&Event::Text { text: piece.into() });
    }
    fn step(&mut self, label: &str, detail: &str) {
        let full = std::mem::take(&mut self.full);
        self.run.broadcast(&Event::Step { label: label.into(), detail: detail.into(), full });
    }
    fn output(&mut self, line: &str) {
        self.run.broadcast(&Event::Output { line: line.into() });
    }
    fn note(&mut self, text: &str) {
        self.run.broadcast(&Event::Note { text: text.into() });
    }
    fn step_done(&mut self, ok: bool) {
        self.run.broadcast(&Event::StepDone { ok });
    }
    fn thinking(&mut self) {
        self.run.broadcast(&Event::Thinking);
    }
    fn waiting(&mut self, what: &str) {
        self.run.broadcast(&Event::Waiting { what: what.into() });
    }
    fn usage(&mut self, usage: &Usage) {
        self.run.broadcast(&Event::Usage { usage: usage.clone() });
    }
    fn plan(&mut self, steps: &[PlanStep]) {
        self.run.broadcast(&Event::Plan { steps: steps.to_vec() });
    }
    fn full_detail(&mut self, full: &str) {
        self.full = full.into();
    }
    fn result(&mut self, text: &str) {
        self.run.broadcast(&Event::Result { text: text.into() });
    }
    fn reasoning(&mut self, piece: &str) {
        self.run.broadcast(&Event::Reasoning { text: piece.into() });
    }
    fn retrying(&mut self, secs: u64, status: u16) {
        self.run.broadcast(&Event::Retrying { secs, status });
    }
    /// Waits for any attached client to answer; with none attached the question stays open
    /// (a client that attaches later is shown it) until the task is stopped.
    fn confirm(&mut self, label: &str, detail: &str, req: &Confirm) -> Decision {
        while self.answers.try_recv().is_ok() {}
        self.run.broadcast(&Event::Confirm {
            label: label.into(),
            detail: detail.into(),
            kind: req.kind.into(),
            title: req.title.clone(),
            lines: req.lines.clone(),
            pattern: req.pattern.clone(),
        });
        // A Tripper runs unattended: only what an "always allow" rule covers goes ahead
        // without asking, so anything else waits here for the person, who is told.
        if let Some((_, name, sid)) = &self.run.tripper {
            let note = crate::automations::Automation {
                action: Some("REVIEW".into()),
                cmd: Some(format!("tripppin-desktop ask --chat {sid}")),
                tone: Some("signal".into()),
                ..Default::default()
            };
            let what = format!("{label} {}", detail.lines().next().unwrap_or(""));
            crate::automations::post(
                &format!("TRIPPER · {}", name.to_uppercase()),
                &format!("Needs your ok: {}", what.trim()),
                &note,
            );
        }
        loop {
            match self.answers.recv_timeout(Duration::from_millis(200)) {
                Ok(d) => return d,
                Err(_) if self.run.cancel.load(Ordering::Relaxed) => return Decision::Deny,
                Err(_) => {}
            }
        }
    }
}

/// The program file's identity (inode, change time): an upgrade replaces the file.
fn exe_stamp() -> Option<(u64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(std::env::current_exe().ok()?.to_string_lossy().trim_end_matches(" (deleted)")).ok()?;
    Some((m.ino(), m.ctime()))
}

/// Once trip is upgraded and no task is running, this tripd gives up its socket and exits; the
/// next client starts the new one. A task running during the upgrade finishes here first.
fn retire_when_upgraded(path: PathBuf) {
    use std::os::unix::fs::MetadataExt;
    let (Some(started), Ok(sock)) = (exe_stamp(), std::fs::metadata(&path).map(|m| m.ino())) else { return };
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(10));
            let idle = runs().lock().map(|r| r.is_empty()).unwrap_or(false);
            if idle && exe_stamp().is_some_and(|now| now != started) {
                if std::fs::metadata(&path).is_ok_and(|m| m.ino() == sock) {
                    let _ = std::fs::remove_file(&path);
                }
                crate::diag::log("tripd", "INFO", "upgraded; exiting", "");
                std::process::exit(0);
            }
        }
    });
}

/// `trip serve`: listens until killed. A second copy finds the socket answering and exits.
pub fn serve() -> Result<()> {
    let path = socket_path();
    if UnixStream::connect(&path).is_ok() {
        bail!("tripd is already running ({})", path.display());
    }
    let _ = std::fs::remove_file(&path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Protect existing histories, run logs, and metadata before accepting any clients.
    if let Some(state) = session::dir().parent() {
        session::private_dir(state)?;
    }
    session::private_dir(&crate::trippers::dir())?;
    session::private_dir(&crate::paths::config_dir())?;
    let listener = UnixListener::bind(&path)?;
    crate::paths::private(&path);
    if let Ok(mut env) = ENV.write() {
        *env = own_env();
    }
    crate::diag::log("tripd", "INFO", "listening", &path.to_string_lossy());
    retire_when_upgraded(path);
    // An isolated preview daemon shares the signed system scheduler.
    // Never execute scheduled jobs twice during side-by-side testing.
    if !(std::env::var_os("TRIPPPIN_AGENT_SOCK").is_some() && std::env::var_os("TRIPPPIN_MANUAL_ONLY").is_some()) {
        std::thread::spawn(schedule_trippers);
    }
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            if let Err(e) = client(stream) {
                crate::diag::log("tripd", "ERROR", "client", &format!("{e:#}"));
            }
        });
    }
    Ok(())
}

fn active_run(sid: &str) -> Result<Arc<Run>> {
    runs()
        .lock()
        .map_err(|_| anyhow!("tasks unavailable"))?
        .get(sid)
        .cloned()
        .ok_or_else(|| anyhow!("session is not running"))
}

fn client(stream: UnixStream) -> Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let req: Request = serde_json::from_str(&line)?;
    let mut out = stream.try_clone()?;
    match req {
        Request::Tripper { id, env } => {
            if !env.is_empty()
                && let Ok(mut e) = ENV.write()
            {
                *e = env;
            }
            match start_tripper(&id, "by hand") {
                Ok(sid) => send_line(&mut out, &Event::Started { session: sid }),
                Err(e) => send_line(
                    &mut out,
                    &Event::Done { ok: false, answer: String::new(), error: format!("{e:#}"), stats: None },
                ),
            };
            Ok(())
        }
        Request::Pause { session, on } => {
            let r = active_run(&session)?;
            r.paused.store(on, Ordering::Release);
            send_line(&mut out, &Event::Started { session });
            Ok(())
        }
        Request::Steer { session, text } => {
            if text.trim().is_empty() || text.len() > 8192 {
                bail!("invalid steering message");
            }
            let r = active_run(&session)?;
            let mut pending = r.steering.lock().map_err(|_| anyhow!("steering unavailable"))?;
            if pending.len() >= 8 {
                bail!("steering queue full");
            }
            pending.push(text);
            drop(pending);
            send_line(&mut out, &Event::Started { session });
            Ok(())
        }
        Request::Status => {
            let running = runs().lock().map(|r| r.keys().cloned().collect()).unwrap_or_default();
            send_line(&mut out, &Event::Status { running });
            Ok(())
        }
        Request::Ask { text } => {
            let cancel = AtomicBool::new(false);
            let msgs = [crate::model::Message::system(), crate::model::Message::user(&text)];
            let r = crate::model::stream(&msgs, None, ("required", false), 4096, &cancel, |e| {
                if let crate::model::Event::Text(t) = e {
                    send_line(&mut out, &Event::Text { text: t.into() });
                }
            });
            let done = match r {
                Ok(reply) => {
                    Event::Done { ok: true, answer: reply.text.clone(), error: String::new(), stats: reply.stats() }
                }
                Err(e) => Event::Done { ok: false, answer: String::new(), error: format!("{e:#}"), stats: None },
            };
            send_line(&mut out, &done);
            Ok(())
        }
        Request::Run { session, source, text, env } => {
            if !env.is_empty()
                && let Ok(mut e) = ENV.write()
            {
                *e = env;
            }
            let run = start(session.as_deref(), &source, &text, out)?;
            follow(run, None, reader)
        }
        Request::Attach { session } => {
            let run = runs().lock().ok().and_then(|r| r.get(&session).cloned());
            match run {
                Some(run) => follow(run, Some((session, stream)), reader),
                None => {
                    let s = session::load(&session);
                    let last = s.as_ref().and_then(|s| s.turns.last());
                    send_line(
                        &mut out,
                        &Event::Done {
                            ok: last.is_some_and(|t| t.ok == Some(true)),
                            answer: last.map(|t| t.answer.clone()).unwrap_or_default(),
                            error: last.map(|t| t.error.clone()).unwrap_or_default(),
                            stats: None,
                        },
                    );
                    Ok(())
                }
            }
        }
        Request::Decide { .. } | Request::Stop => bail!("decide and stop belong on a run's connection"),
    }
}

/// Starts the agent on a new request in its own thread, with `client` following it from the
/// first event.
fn start(id: Option<&str>, source: &str, text: &str, mut client: UnixStream) -> Result<Arc<Run>> {
    let mut map = runs().lock().map_err(|_| anyhow!("poisoned"))?;
    if let Some(id) = id
        && map.contains_key(id)
    {
        bail!("that chat is already working on something");
    }
    let mut s = match id {
        Some(sid) => session::load(sid).ok_or_else(|| anyhow!("this conversation is no longer available"))?,
        None => Session::new(source),
    };
    s.ask(text);
    s.save();
    let (tx, rx) = channel();
    send_line(&mut client, &Event::Started { session: s.id.clone() });
    let run = Arc::new(Run { decide: Mutex::new(Some(tx)), subs: Mutex::new(vec![client]), ..Default::default() });
    map.insert(s.id.clone(), run.clone());
    drop(map);
    crate::diag::log("tripd", "RUN", &s.id, &format!("source={source}"));
    work(run.clone(), s, rx, Vec::new());
    Ok(run)
}

/// The agent's thread for a run: works, tells whoever follows it how it went, and for a
/// Tripper posts a notification.
fn work(r: Arc<Run>, mut s: Session, rx: Receiver<Decision>, only: Vec<String>) {
    std::thread::spawn(move || {
        let mut ui = Broadcast { run: r.clone(), answers: rx, full: String::new() };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            agent::run_with(&mut s, &r.cancel, &mut ui, &only)
        }))
        .unwrap_or_else(|_| Err(anyhow!("something went wrong inside; see the log (trip debug on)")));
        let done = match result {
            Ok(d) => Event::Done { ok: true, answer: d.answer, error: String::new(), stats: d.stats },
            Err(e) => Event::Done { ok: false, answer: String::new(), error: format!("{e:#}"), stats: None },
        };
        if let Ok(mut m) = runs().lock() {
            m.remove(&s.id);
        }
        crate::diag::log("tripd", "DONE", &s.id, "");
        r.broadcast(&done);
        if let (Some((id, name, _)), Event::Done { ok, answer, error, .. }) = (&r.tripper, &done) {
            let first = |t: &str| t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
            let body = if *ok { first(answer) } else { format!("Didn't finish: {}", first(error)) };
            let note = crate::automations::Automation {
                action: Some("OPEN".into()),
                cmd: Some(format!("tripppin-desktop trippers {id}")),
                tone: Some(if *ok { "spark" } else { "signal" }.into()),
                ..Default::default()
            };
            let body: String = body.chars().take(240).collect();
            crate::automations::post(&format!("TRIPPER · {}", name.to_uppercase()), &body, &note);
            if let Some(t) = crate::trippers::load(id) {
                crate::trippers::prune(&t);
            }
        }
    });
}

/// Starts a Tripper's run in tripd: a new session whose system prompt starts with the
/// Tripper's own, its events kept in the run file. Returns the session id.
fn start_tripper(id: &str, trigger: &str) -> Result<String> {
    let Some(t) = crate::trippers::load(id) else { bail!("no tripper called \"{id}\"") };
    let mut map = runs().lock().map_err(|_| anyhow!("poisoned"))?;
    if map.values().any(|r| r.tripper.as_ref().is_some_and(|x| x.0 == t.id)) {
        bail!("{} is already running", t.name);
    }
    let mut s = Session::new("tripper");
    if let Some(sys) = s.history.first_mut() {
        let base = sys.0["content"].as_str().unwrap_or("").to_string();
        sys.0["content"] = serde_json::Value::String(format!("{}\n\n---\n\n{base}", t.preamble()));
    }
    s.ask(&t.request(trigger));
    s.save();
    let started = crate::timex::unix_now();
    let file = crate::trippers::run_file(&t, &s.id, started);
    if let Some(d) = file.parent() {
        session::private_dir(d)?;
    }
    use std::os::unix::fs::OpenOptionsExt;
    let mut log = std::fs::File::options().write(true).create_new(true).mode(0o600).open(&file)?;
    writeln!(log, "{}", crate::trippers::header(&s.id, trigger, started))?;
    let (tx, rx) = channel();
    let run = Arc::new(Run {
        decide: Mutex::new(Some(tx)),
        tripper: Some((t.id.clone(), t.name.clone(), s.id.clone())),
        log: Mutex::new(Some(log)),
        ..Default::default()
    });
    map.insert(s.id.clone(), run.clone());
    drop(map);
    crate::diag::log("tripd", "TRIPPER", &t.id, &format!("session={} trigger={trigger}", s.id));
    let sid = s.id.clone();
    work(run, s, rx, t.tools.clone());
    Ok(sid)
}

/// tripd's scheduler: every 20 seconds, starts the Trippers whose schedule is due. An
/// interval counts from the newest run, so restarting tripd doesn't run them all at once.
fn schedule_trippers() {
    let mut due = crate::automations::Due::default();
    let mut clock = crate::timex::Clock::new();
    loop {
        let now = crate::timex::unix_now();
        let local = clock.now();
        for t in crate::trippers::list() {
            use crate::trippers::Schedule;
            let (every, cron, when) = match t.schedule() {
                Schedule::Manual => continue,
                Schedule::Every(d) => (Some(d), None, None),
                Schedule::Cron(c) => (None, Some(c), None),
                Schedule::When(w) => (Some(Duration::from_secs(60)), None, Some(w)),
            };
            if let Some(last) = crate::trippers::runs(&t).first() {
                due.seen(&t.id, last.started);
            }
            if due.check(&t.id, (every, cron.as_deref(), when.as_deref()), now, &local) {
                let trigger = match t.schedule() {
                    Schedule::When(w) => format!("because {w}"),
                    _ => format!("on schedule: {}", t.schedule.trim()),
                };
                if let Err(e) = start_tripper(&t.id, &trigger) {
                    crate::diag::log("tripd", "TRIPPER", &t.id, &format!("not started: {e:#}"));
                }
            }
        }
        std::thread::sleep(Duration::from_secs(20));
    }
}

/// Passes on a client's answers and stop until the run ends or the client goes. A client that
/// attaches (`join`) is sent what it needs to catch up first, then every event.
fn follow(run: Arc<Run>, join: Option<(String, UnixStream)>, mut reader: BufReader<UnixStream>) -> Result<()> {
    if let Some((id, mut out)) = join {
        let mut subs = run.subs.lock().unwrap_or_else(|e| e.into_inner());
        send_line(&mut out, &Event::Started { session: id });
        for ev in run.catch_up.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            send_line(&mut out, ev);
        }
        subs.push(out);
    }
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
        match serde_json::from_str::<Request>(&line) {
            Ok(Request::Decide { decision, note }) => {
                if let Some(tx) = run.decide.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    let _ = tx.send(decision_of(&decision, note));
                }
            }
            Ok(Request::Stop) => run.cancel.store(true, Ordering::Relaxed),
            _ => {}
        }
        line.clear();
    }
    Ok(())
}

// ---- clients -----------------------------------------------------------------------------

/// The trip binary that runs tripd: `TRIP_BIN`, this program when it is trip, else `trip`.
fn trip_bin() -> PathBuf {
    if let Some(b) = std::env::var_os("TRIP_BIN") {
        return b.into();
    }
    match std::env::current_exe() {
        Ok(p) if p.file_stem().is_some_and(|s| s == "trip") => p,
        _ => PathBuf::from("trip"),
    }
}

/// Connects to tripd, starting it when nothing listens. `None` when it can't be had (the
/// caller then works in-process).
fn connect() -> Option<UnixStream> {
    let path = socket_path();
    if std::env::var_os("TRIPPPIN_NO_DAEMON").is_some() {
        return None;
    }
    // Where the tripd service is installed it respawns within a second or two (after an
    // upgrade, say): wait for it rather than start a second copy.
    let wait = if std::env::var_os("TRIPPPIN_AGENT_SOCK").is_none()
        && std::path::Path::new("/run/openrc/started/tripd").exists()
    {
        4
    } else {
        0
    };
    let t = Instant::now();
    loop {
        if let Ok(s) = UnixStream::connect(&path) {
            return Some(s);
        }
        if t.elapsed() >= Duration::from_secs(wait) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    use std::os::unix::process::CommandExt;
    let spawned = std::process::Command::new(trip_bin())
        .arg("serve")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn();
    if let Err(e) = spawned {
        crate::diag::log("tripd", "ERROR", "spawn", &e.to_string());
        return None;
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) {
        if let Ok(s) = UnixStream::connect(&path) {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Running session ids, from tripd (empty when it isn't running; never starts it).
pub fn running() -> Vec<String> {
    let Ok(mut s) = UnixStream::connect(socket_path()) else { return Vec::new() };
    if !send_line(&mut s, &Request::Status) {
        return Vec::new();
    }
    let mut line = String::new();
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = BufReader::new(s).read_line(&mut line);
    match serde_json::from_str(&line) {
        Ok(Event::Status { running }) => running,
        _ => Vec::new(),
    }
}

fn control(req: Request) -> Result<()> {
    let mut s = UnixStream::connect(socket_path())?;
    s.set_read_timeout(Some(Duration::from_millis(750)))?;
    if !send_line(&mut s, &req) {
        bail!("could not send the request");
    }
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line)?;
    if !matches!(serde_json::from_str(&line), Ok(Event::Started { .. })) {
        bail!("task unavailable or already finished");
    }
    Ok(())
}

/// Pause between actions. An in-flight system operation keeps running.
pub fn pause(sid: &str, on: bool) -> Result<()> {
    control(Request::Pause { session: sid.into(), on })
}
pub fn steer(sid: &str, text: &str) -> Result<()> {
    control(Request::Steer { session: sid.into(), text: text.into() })
}

/// Runs a Tripper now in tripd (started if need be); returns its session id. The run goes on
/// without this caller.
pub fn run_tripper(id: &str) -> Result<String> {
    let Some(mut s) = connect() else { bail!("couldn't reach tripd") };
    if !send_line(&mut s, &Request::Tripper { id: id.into(), env: own_env() }) {
        bail!("couldn't reach tripd");
    }
    let mut line = String::new();
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    BufReader::new(s).read_line(&mut line)?;
    match serde_json::from_str(&line) {
        Ok(Event::Started { session }) => Ok(session),
        Ok(Event::Done { error, .. }) => bail!("{error}"),
        _ => bail!("tripd didn't answer"),
    }
}

/// Plays one event on `ui` (a run's file read back, say). `Started`, `Done` and `Status` carry
/// nothing to draw; a `Confirm` is shown as a step waiting for the person.
pub fn replay(ev: Event, ui: &mut dyn Ui) {
    match ev {
        Event::Text { text } => ui.text(&text),
        Event::Step { label, detail, full } => {
            if !full.is_empty() {
                ui.full_detail(&full);
            }
            ui.step(&label, &detail);
        }
        Event::Output { line } => ui.output(&line),
        Event::Note { text } => ui.note(&text),
        Event::StepDone { ok } => ui.step_done(ok),
        Event::Thinking => ui.thinking(),
        Event::Waiting { what } => ui.waiting(&what),
        Event::Usage { usage } => ui.usage(&usage),
        Event::Plan { steps } => ui.plan(&steps),
        Event::Result { text } => ui.result(&text),
        Event::Reasoning { text } => ui.reasoning(&text),
        Event::Retrying { secs, status } => ui.retrying(secs, status),
        Event::Confirm { label, detail, kind, title, lines, pattern } => {
            let kind = crate::tools::KINDS.iter().find(|k| k.0 == kind).map_or("settings", |k| k.0);
            ui.confirm(&label, &detail, &Confirm { kind, title, lines, pattern });
        }
        Event::Started { .. } | Event::Done { .. } | Event::Status { .. } => {}
    }
}

/// Plays a run's events on `ui` until it ends, answering its questions with `ui.confirm` and
/// asking it to stop once `cancel` is set. `started` hears the session id first.
fn drive(
    stream: UnixStream,
    cancel: &AtomicBool,
    ui: &mut dyn Ui,
    started: &mut dyn FnMut(&str),
) -> Result<Result<Done>> {
    let mut out = stream.try_clone()?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut stopped = false;
    loop {
        if cancel.load(Ordering::Relaxed) && !stopped {
            stopped = true;
            send_line(&mut out, &Request::Stop);
        }
        match reader.read_line(&mut line) {
            Ok(0) => bail!("tripd went away"),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e.into()),
        }
        if !line.ends_with('\n') {
            continue;
        }
        let ev: Event = match serde_json::from_str(&line) {
            Ok(ev) => ev,
            Err(_) => {
                line.clear();
                continue;
            }
        };
        line.clear();
        match ev {
            Event::Started { session } => started(&session),
            Event::Text { text } => ui.text(&text),
            Event::Step { label, detail, full } => {
                if !full.is_empty() {
                    ui.full_detail(&full);
                }
                ui.step(&label, &detail);
            }
            Event::Output { line } => ui.output(&line),
            Event::Note { text } => ui.note(&text),
            Event::StepDone { ok } => ui.step_done(ok),
            Event::Thinking => ui.thinking(),
            Event::Waiting { what } => ui.waiting(&what),
            Event::Usage { usage } => ui.usage(&usage),
            Event::Plan { steps } => ui.plan(&steps),
            Event::Result { text } => ui.result(&text),
            Event::Reasoning { text } => ui.reasoning(&text),
            Event::Retrying { secs, status } => ui.retrying(secs, status),
            Event::Confirm { label, detail, kind, title, lines, pattern } => {
                let kind = crate::tools::KINDS.iter().find(|k| k.0 == kind).map_or("settings", |k| k.0);
                let d = ui.confirm(&label, &detail, &Confirm { kind, title, lines, pattern });
                let (word, note) = decision_word(&d);
                send_line(&mut out, &Request::Decide { decision: word.into(), note });
            }
            Event::Done { ok: true, answer, stats, .. } => return Ok(Ok(Done { stats, answer })),
            Event::Done { error, .. } => return Ok(Err(anyhow!("{error}"))),
            Event::Status { .. } => {}
        }
    }
}

/// Works on a request through tripd (started if need be), or in this process when tripd can't
/// be reached. `started` hears the session's id as soon as it has one. Returns the id and how
/// the request went.
pub fn run(
    session: Option<&str>,
    source: &str,
    text: &str,
    cancel: &AtomicBool,
    ui: &mut dyn Ui,
    started: &mut dyn FnMut(&str),
) -> (String, Result<Done>) {
    let mut id = session.unwrap_or_default().to_string();
    if let Some(mut s) = connect() {
        let req = Request::Run {
            session: session.map(String::from),
            source: source.into(),
            text: text.into(),
            env: own_env(),
        };
        if send_line(&mut s, &req) {
            let mut seen = |sid: &str| {
                id = sid.to_string();
                started(sid);
            };
            match drive(s, cancel, ui, &mut seen) {
                Ok(r) => return (id, r),
                Err(e) if !id.is_empty() => return (id, Err(e)),
                Err(e) => crate::diag::log("tripd", "ERROR", "run", &format!("{e:#}")),
            }
        }
    }
    let mut s = session.and_then(session::load).unwrap_or_else(|| Session::new(source));
    s.ask(text);
    started(&s.id);
    let r = agent::run(&mut s, cancel, ui);
    (s.id, r)
}

/// Follows a session running in tripd until it ends.
pub fn attach(session: &str, cancel: &AtomicBool, ui: &mut dyn Ui) -> Result<Done> {
    let mut s = UnixStream::connect(socket_path())?;
    if !send_line(&mut s, &Request::Attach { session: session.into() }) {
        bail!("couldn't reach tripd");
    }
    drive(s, cancel, ui, &mut |_| {})?
}

/// `trip ask`: one question through tripd, the answer streamed to `on_text`.
pub fn ask(question: &str, on_text: &mut dyn FnMut(&str)) -> Result<Option<String>> {
    let Some(mut s) = connect() else { bail!("no daemon") };
    if !send_line(&mut s, &Request::Ask { text: question.into() }) {
        bail!("no daemon");
    }
    for line in BufReader::new(s).lines() {
        match serde_json::from_str::<Event>(&line?) {
            Ok(Event::Text { text }) => on_text(&text),
            Ok(Event::Done { ok: true, stats, .. }) => return Ok(stats),
            Ok(Event::Done { error, .. }) => bail!("{error}"),
            _ => {}
        }
    }
    bail!("tripd went away")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_events_are_additions_old_clients_skip() {
        let line = serde_json::to_string(&Event::Reasoning { text: "hm".into() }).unwrap();
        assert_eq!(line, r#"{"ev":"reasoning","text":"hm"}"#);
        let line = serde_json::to_string(&Event::Retrying { secs: 4, status: 429 }).unwrap();
        assert_eq!(line, r#"{"ev":"retrying","secs":4,"status":429}"#);
        // What every client already reads is unchanged.
        let old: Event = serde_json::from_str(r#"{"ev":"step_done","ok":true}"#).unwrap();
        assert_eq!(old, Event::StepDone { ok: true });
    }

    #[test]
    fn a_decision_with_a_note_round_trips_and_old_ones_still_read() {
        let (w, note) = decision_word(&Decision::DenyInstead("use flatpak".into()));
        let line = serde_json::to_string(&Request::Decide { decision: w.into(), note }).unwrap();
        let Ok(Request::Decide { decision, note }) = serde_json::from_str(&line) else { panic!() };
        assert_eq!(decision_of(&decision, note), Decision::DenyInstead("use flatpak".into()));
        let Ok(Request::Decide { decision, note }) = serde_json::from_str(r#"{"op":"decide","decision":"always"}"#)
        else {
            panic!()
        };
        assert_eq!(decision_of(&decision, note), Decision::AllowAlways);
        let ev: Event = serde_json::from_str(
            r#"{"ev":"confirm","label":"exec","detail":"rm x","kind":"deletes","title":"t","lines":[]}"#,
        )
        .unwrap();
        assert!(matches!(ev, Event::Confirm { pattern, .. } if pattern.is_empty()));
    }
}
