//! Sessions: every conversation with the AI, kept on disk so it can be looked back on (the orb's
//! history, `/history` in the terminal) and picked up again.
//!
//! Each session also keeps a notebook for the model: the request, the notes the model writes
//! with its `note` tool and one line per step the harness ran. The notebook is shown to the
//! model at every step, so when old messages are dropped to fit a small context window it still
//! knows what it set out to do, what it tried and what happened. It's saved next to the session
//! as Markdown (`<id>.md`), readable by people too.

use crate::model::{Message, PlanStep};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Sessions kept on disk; older ones are deleted.
const KEEP: usize = 200;
/// Characters of a step's output kept for the history view.
const OUTPUT_CHARS: usize = 4000;
/// Steps of the current request shown in the notebook; older ones are counted, not listed.
const NOTEBOOK_STEPS: usize = 14;
/// Notes shown in the notebook (the newest).
const NOTEBOOK_NOTES: usize = 12;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Step {
    /// What ran: "exec", "read", "write", "waiting on job 2"…
    pub tool: String,
    /// The command or path.
    pub detail: String,
    /// `None` while it runs (or when it carried on in the background).
    pub ok: Option<bool>,
    /// The end of what it printed.
    pub output: String,
}

/// One request and what came of it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Turn {
    pub request: String,
    pub steps: Vec<Step>,
    pub answer: String,
    /// `None` while it's being worked on.
    pub ok: Option<bool>,
    /// Why it stopped, when it didn't finish.
    #[serde(default)]
    pub error: String,
    /// Index in `history` of this request's message.
    #[serde(default)]
    pub start: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    /// "orb" or "terminal".
    pub source: String,
    /// Seconds since 1970.
    pub started: u64,
    pub turns: Vec<Turn>,
    /// The model's own notes (its `note` tool).
    pub notes: Vec<String>,
    /// How many times old messages were dropped to fit the model's memory.
    #[serde(default)]
    pub compactions: usize,
    /// The whole conversation, as sent to the model.
    pub history: Vec<Message>,
    /// The task plan the model wrote with its `plan` tool. It outlives a request that ran out
    /// of steps ("keep going" carries on from it) and is cleared once every step is done.
    #[serde(default)]
    pub plan: Vec<PlanStep>,
    /// A helper's scratch session: never written to disk or listed.
    #[serde(skip)]
    pub ephemeral: bool,
    /// What each compaction dropped from the conversation.
    #[serde(default)]
    pub dropped: Vec<Dropped>,
    /// Earlier requests whose messages are gone from the conversation (oldest first); the
    /// notebook lists the newest of them.
    #[serde(default)]
    pub forgotten: usize,
    /// Tokens read and written over the whole session, as the server counted them.
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    /// Skills the model loaded (`load_skill`): their tools stay offered for the session.
    #[serde(default)]
    pub skills: Vec<String>,
    /// Sub-agents started so far (`spawn_agent`), to number the next.
    #[serde(default)]
    pub agents: usize,
}

/// One compaction: when, how much it saved and what went.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dropped {
    /// The request (index in `turns`) being worked on.
    pub turn: usize,
    /// Estimated prompt size before and after, in tokens.
    pub tokens_before: usize,
    pub tokens_after: usize,
    /// Old command output replaced by a short note.
    pub outputs_trimmed: usize,
    /// Whole steps (a tool call and its result) removed, one line each.
    pub steps: Vec<String>,
    /// Earlier requests removed, with their answers.
    pub requests: Vec<String>,
}

/// Steps in a plan, at most.
pub const MAX_PLAN_STEPS: usize = 12;

/// A line in the history list.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub id: String,
    pub source: String,
    pub started: u64,
    pub title: String,
    pub turns: usize,
    pub steps: usize,
    pub ok: Option<bool>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("tripppin/sessions")
}

/// Lock down pre-upgrade data too. Never follow a replacement symlink when changing modes.
pub(crate) fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other("invalid private directory"));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Replace instead of truncating. A concurrent Open in Ask must see complete JSON.
pub(crate) fn private_write(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{}.{}", std::process::id(), now(), n));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let result = f.write_all(bytes).and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

impl Session {
    pub fn new(source: &str) -> Self {
        let started = now();
        // Sorts by time as text; the process id and nanoseconds keep two sessions apart.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Session {
            id: format!("{started:012}-{}-{nanos:09}-{seq}", std::process::id()),
            source: source.into(),
            started,
            history: vec![Message::system()],
            ..Default::default()
        }
    }

    /// Starts a new request in this session. A finished plan is cleared; an unfinished one
    /// stays, so "keep going" carries on where the last request stopped.
    pub fn ask(&mut self, request: &str) {
        // A restored transcript may start with a user/assistant pair. Supply
        // the same tool instructions as a new chat, preserving replay offsets
        // and any existing custom system message.
        if self.history.first().is_none_or(|m| m.0["role"] != "system") {
            self.history.insert(0, Message::system());
            for turn in &mut self.turns {
                turn.start = turn.start.saturating_add(1);
            }
        }
        if self.plan.iter().all(PlanStep::settled) {
            self.plan.clear();
        }
        // Widget chats carry this marker from Ask. Supply the skill before the first
        // model call so both small and large models have the same design guidance.
        let message = if request.starts_with("[widget mode]") {
            if !self.skills.iter().any(|s| s == "widgets") {
                self.skills.push("widgets".into());
            }
            crate::skills::find("widgets")
                .map(|sk| format!("{request}\n\nWidget design skill\n{}", sk.body))
                .unwrap_or_else(|| request.to_owned())
        } else {
            request.to_owned()
        };
        self.history.push(Message::user(&message));
        self.turns.push(Turn { request: request.into(), start: self.history.len() - 1, ..Default::default() });
    }

    /// The first step of the plan that isn't done or blocked, with its number (from 1).
    pub fn current_step(&self) -> Option<(usize, &PlanStep)> {
        self.plan.iter().enumerate().find(|(_, s)| !s.settled()).map(|(i, s)| (i + 1, s))
    }

    /// Marks step `n` (from 1) as one that can't be done. The message is for the model.
    pub fn block_step(&mut self, n: usize, reason: &str) -> Result<String, String> {
        let len = self.plan.len();
        let Some(step) = n.checked_sub(1).and_then(|i| self.plan.get_mut(i)) else {
            return Err(if len == 0 {
                "There's no plan yet.".into()
            } else {
                format!("There's no step {n}; the plan has steps 1 to {len}.")
            });
        };
        if step.settled() {
            return Err(format!("Step {n} is already {}.", if step.done { "done" } else { "blocked" }));
        }
        step.blocked = Some(reason.to_string());
        let text = step.text.clone();
        self.notes.push(format!("step {n} blocked ({text}): {reason}"));
        Ok(match self.current_step() {
            Some((next, s)) => format!("Step {n} is marked blocked. Now step {next}: {}", s.text),
            None => "No steps are left. Reply to the person: what's done, and what's blocked and why.".into(),
        })
    }

    /// Writes (or rewrites) the plan. Steps kept word for word stay done. Returns whether
    /// anything changed.
    pub fn set_plan(&mut self, steps: &[String]) -> bool {
        let new: Vec<PlanStep> = steps
            .iter()
            .take(MAX_PLAN_STEPS)
            .map(|text| PlanStep {
                text: text.clone(),
                done: self.plan.iter().any(|old| old.done && old.text.eq_ignore_ascii_case(text)),
                blocked: None,
            })
            .collect();
        let changed = new != self.plan;
        self.plan = new;
        changed
    }

    /// Marks step `n` (from 1) done, noting how it was checked. The message is for the model:
    /// what's next, or what was wrong.
    pub fn finish_step(&mut self, n: usize, check: &str) -> Result<String, String> {
        // A short task needs no plan: the check is kept as a note instead of failing the call.
        if self.plan.is_empty() {
            self.notes.push(format!("checked: {check}"));
            return Ok(
                "Noted (there's no plan, which is fine for a short task). Carry on, or reply if it's done.".into()
            );
        }
        let len = self.plan.len();
        let Some(step) = n.checked_sub(1).and_then(|i| self.plan.get_mut(i)) else {
            return Err(format!("There's no step {n}; the plan has steps 1 to {len}."));
        };
        if step.settled() {
            let next = self.current_step().map_or("Every step is settled; reply to the person.".into(), |(m, s)| {
                format!("Now step {m}: {}", s.text)
            });
            return Ok(format!(
                "Step {n} was already {}. {next}",
                if self.plan[n - 1].done { "done" } else { "blocked" }
            ));
        }
        step.done = true;
        let text = step.text.clone();
        self.notes.push(format!("step {n} done ({text}): {check}"));
        Ok(match self.current_step() {
            Some((next, s)) => format!("Step {n} is done. Now step {next}: {}", s.text),
            None => "Every step is settled. Check the whole result once, then reply to the person briefly.".into(),
        })
    }

    pub fn title(&self) -> &str {
        self.turns.first().map_or("", |t| t.request.as_str())
    }

    pub fn turn(&mut self) -> Option<&mut Turn> {
        self.turns.last_mut()
    }

    pub fn step_started(&mut self, tool: &str, detail: &str) {
        if let Some(t) = self.turn() {
            t.steps.push(Step { tool: tool.into(), detail: detail.into(), ..Default::default() });
        }
    }

    /// Records how the newest step went and the end of its output.
    pub fn step_finished(&mut self, ok: Option<bool>, output: &str) {
        if let Some(step) = self.turn().and_then(|t| t.steps.last_mut()) {
            step.ok = ok;
            step.output = tail(output, OUTPUT_CHARS);
        }
    }

    /// Marks the current request done (or not) and saves.
    pub fn finish(&mut self, result: Result<&str, &str>) {
        if let Some(t) = self.turn() {
            match result {
                Ok(answer) => {
                    t.ok = Some(true);
                    t.answer = answer.trim().into();
                }
                Err(e) => {
                    t.ok = Some(false);
                    t.error = e.into();
                }
            }
        }
        self.save();
    }

    /// A failed request leaves half-finished tool turns behind; drops them from the
    /// conversation (the record of the steps stays).
    pub fn forget_unfinished(&mut self) {
        let Some(t) = self.turns.last() else { return };
        let keep = (t.start + 1).min(self.history.len());
        self.history.truncate(keep);
        let reason = if t.error.is_empty() { "it was stopped" } else { t.error.as_str() };
        self.history.push(Message::assistant(&format!("(I didn't finish that: {reason}.)")));
    }

    /// The notebook as the model sees it: the request, the plan, its notes, the steps so far.
    pub fn notebook(&self) -> String {
        self.notebook_with(&[])
    }

    /// The notebook with the harness's own reminders at the end ("you've been on this step a
    /// while…").
    pub fn notebook_with(&self, hints: &[String]) -> String {
        let Some(turn) = self.turns.last() else { return String::new() };
        let mut out = String::from(
            "TASK NOTEBOOK (kept for you by the system, not a new request; it stays when old messages are dropped)\n",
        );
        let earlier = self.forgotten.min(self.turns.len().saturating_sub(1));
        if earlier > 0 {
            out.push_str("Earlier in this chat (no longer in the conversation):\n");
            for t in &self.turns[earlier.saturating_sub(3)..earlier] {
                let answer = if t.answer.is_empty() { &t.error } else { &t.answer };
                let answer: String = answer.lines().next().unwrap_or("").chars().take(120).collect();
                out.push_str(&format!("- {} → {answer}\n", one_line(&t.request, 120)));
            }
        }
        // After an interruption ("continue"), where the last request got to.
        if let Some(prev) = self.turns.len().checked_sub(2).map(|i| &self.turns[i]).filter(|t| t.ok == Some(false)) {
            out.push_str(&format!(
                "The previous request ({}) was interrupted: {}. Its last steps:\n",
                one_line(&prev.request, 120),
                one_line(&prev.error, 160)
            ));
            for s in &prev.steps[prev.steps.len().saturating_sub(4)..] {
                out.push_str(&format!("  - {}\n", step_line(s)));
            }
        }
        out.push_str(&format!("Request: {}\n", turn.request));
        if !self.plan.is_empty() {
            out.push_str("Plan:\n");
            let current = self.current_step().map(|(n, _)| n);
            for (i, s) in self.plan.iter().enumerate() {
                let n = i + 1;
                let mark = if s.done {
                    "[done]"
                } else if s.blocked.is_some() {
                    "[blocked]"
                } else if Some(n) == current {
                    "[now] "
                } else {
                    "[ ]   "
                };
                out.push_str(&format!("  {n}. {mark} {}\n", s.text));
            }
            match self.current_step() {
                Some((n, s)) => out.push_str(&format!(
                    "Work only on step {n} ({}). When it's done and you've checked it worked, call done.\n",
                    s.text
                )),
                None => out.push_str("Every step is settled: check the result, then reply.\n"),
            }
        }
        if !self.notes.is_empty() {
            out.push_str("Your notes:\n");
            let skip = self.notes.len().saturating_sub(NOTEBOOK_NOTES);
            for n in &self.notes[skip..] {
                out.push_str(&format!("- {n}\n"));
            }
        }
        if !turn.steps.is_empty() {
            out.push_str("Steps so far:\n");
            let skip = turn.steps.len().saturating_sub(NOTEBOOK_STEPS);
            if skip > 0 {
                out.push_str(&format!("  ({skip} earlier steps not listed)\n"));
            }
            for (i, s) in turn.steps.iter().enumerate().skip(skip) {
                out.push_str(&format!("  {}. {}\n", i + 1, step_line(s)));
            }
        }
        out.push_str(
            "Don't repeat steps that already worked. If a step failed twice, change approach or stop and explain.",
        );
        for h in hints {
            out.push_str(&format!("\nNOTE FROM THE SYSTEM: {h}"));
        }
        out
    }

    /// The whole session as Markdown, for people (and the notebook file).
    pub fn markdown(&self) -> String {
        let mut out = format!("# {}\n\n", self.title());
        if !self.plan.is_empty() {
            out.push_str("## plan\n\n");
            for s in &self.plan {
                out.push_str(&format!("- [{}] {}\n", if s.done { "x" } else { " " }, s.text));
            }
            out.push('\n');
        }
        if !self.notes.is_empty() {
            out.push_str("## notes\n\n");
            for n in &self.notes {
                out.push_str(&format!("- {n}\n"));
            }
            out.push('\n');
        }
        for (i, t) in self.turns.iter().enumerate() {
            out.push_str(&format!("## {}. {}\n\n", i + 1, t.request));
            for (n, s) in t.steps.iter().enumerate() {
                out.push_str(&format!("{}. {}\n", n + 1, step_line(s)));
            }
            if !t.answer.is_empty() {
                out.push_str(&format!("\n{}\n", t.answer));
            }
            if !t.error.is_empty() {
                out.push_str(&format!("\n(stopped: {})\n", t.error));
            }
            out.push('\n');
        }
        if self.compactions > 0 {
            out.push_str(&format!(
                "_older messages were dropped {} time(s) to fit the model's memory; the steps above are complete._\n",
                self.compactions
            ));
        }
        for d in &self.dropped {
            out.push_str(&format!(
                "_while on request {}: {} → {} tokens; {} outputs shortened, {} steps and {} earlier requests dropped._\n",
                d.turn + 1,
                d.tokens_before,
                d.tokens_after,
                d.outputs_trimmed,
                d.steps.len(),
                d.requests.len()
            ));
        }
        out
    }

    pub fn save(&self) {
        if self.ephemeral {
            return;
        }
        let dir = dir();
        if self.id.contains('/') || private_dir(&dir).is_err() {
            return;
        }
        if let Ok(json) = serde_json::to_string(self) {
            let _ = private_write(&dir.join(format!("{}.json", self.id)), json.as_bytes());
        }
        let _ = private_write(&dir.join(format!("{}.md", self.id)), self.markdown().as_bytes());
    }

    pub fn summary(&self) -> Summary {
        Summary {
            id: self.id.clone(),
            source: self.source.clone(),
            started: self.started,
            title: self.title().to_string(),
            turns: self.turns.len(),
            steps: self.turns.iter().map(|t| t.steps.len()).sum(),
            ok: self.turns.last().and_then(|t| t.ok),
        }
    }
}

fn step_line(s: &Step) -> String {
    let mark = match s.ok {
        Some(true) => "ok",
        Some(false) => "FAILED",
        None => "running",
    };
    let detail: String = s.detail.lines().next().unwrap_or("").chars().take(160).collect();
    let mut line = format!("[{mark}] {} {detail}", s.tool);
    if s.ok == Some(false) {
        let last = s.output.lines().rev().find(|l| !l.trim().is_empty() && !l.starts_with("Job ")).unwrap_or("");
        let last: String = last.trim().chars().take(140).collect();
        if !last.is_empty() {
            line.push_str(&format!(" → {last}"));
        }
    }
    line
}

fn one_line(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > max { format!("{}…", line.chars().take(max).collect::<String>()) } else { line }
}

fn tail(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max { text.to_string() } else { format!("…{}", text.chars().skip(n - max).collect::<String>()) }
}

pub fn load(id: &str) -> Option<Session> {
    if id.contains('/') {
        return None;
    }
    let s: Session = serde_json::from_str(&std::fs::read_to_string(dir().join(format!("{id}.json"))).ok()?).ok()?;
    (s.id == id).then_some(s)
}

/// The newest sessions first, at most `limit`. Deletes the oldest beyond `KEEP`.
pub fn list(limit: usize) -> Vec<Summary> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir())
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
        .unwrap_or_default();
    files.sort();
    files.reverse();
    for old in files.iter().skip(KEEP) {
        let _ = std::fs::remove_file(old);
        let _ = std::fs::remove_file(old.with_extension("md"));
    }
    files
        .iter()
        .take(limit)
        .filter_map(|p| serde_json::from_str::<Session>(&std::fs::read_to_string(p).ok()?).ok())
        .filter(|s| !s.turns.is_empty())
        .map(|s| s.summary())
        .collect()
}

/// "today 14:05", "yesterday 09:12" or "3 mar 18:40", in local time.
pub fn when(started: u64, now: u64) -> String {
    let offset = local_offset();
    let local = |t: u64| (t as i64 + offset).max(0) as u64;
    let (t, n) = (local(started), local(now));
    let clock = format!("{:02}:{:02}", t % 86400 / 3600, t % 3600 / 60);
    match n / 86400 - (t / 86400).min(n / 86400) {
        0 => format!("today {clock}"),
        1 => format!("yesterday {clock}"),
        _ => {
            let (_, m, d) = civil(t / 86400);
            let months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
            format!("{d} {} {clock}", months[(m - 1) as usize])
        }
    }
}

pub fn now_secs() -> u64 {
    now()
}

/// The local time zone's offset from UTC in seconds, from `date +%z` (no time zone crate).
fn local_offset() -> i64 {
    let out = std::process::Command::new("date").arg("+%z").output().ok();
    let z = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let (sign, digits) = match z.split_at_checked(1) {
        Some(("-", d)) => (-1, d),
        Some((_, d)) => (1, d),
        None => return 0,
    };
    let h: i64 = digits.get(0..2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let m: i64 = digits.get(2..4).and_then(|s| s.parse().ok()).unwrap_or(0);
    sign * (h * 3600 + m * 60)
}

/// Year, month and day for days since 1970 (Howard Hinnant's civil_from_days).
fn civil(days: u64) -> (i64, u32, u32) {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoring_a_transcript_repairs_its_prompt_only_once() {
        let mut s = Session::new("gui");
        s.history.clear();
        s.ask("first");
        s.history.remove(0);
        s.turns[0].start = 0;
        s.history.push(Message::assistant("one"));
        s.ask("second");
        assert_eq!(s.history[0].0["role"], "system");
        assert_eq!(s.history[s.turns[0].start].0["content"], "first");
        assert_eq!(s.turns[1].start, 3);
        s.history[0].0["content"] = "custom instructions".into();
        s.ask("third");
        assert_eq!(s.history[0].0["content"], "custom instructions");
        assert_eq!(s.turns[2].start, 4);
    }

    #[test]
    fn widget_requests_preload_design_and_tools() {
        let mut s = Session::new("gui");
        s.ask("[widget mode] Create a clock. The person's request: clock");
        assert!(s.skills.iter().any(|name| name == "widgets"));
        let content = s.history.last().unwrap().0["content"].as_str().unwrap();
        for phrase in ["Inter", "line_chart", "every_secs", "perpetual refresh loop"] {
            assert!(content.contains(phrase), "{phrase}");
        }
        assert_eq!(s.turns.last().unwrap().request, "[widget mode] Create a clock. The person's request: clock");
    }

    #[test]
    fn session_ids_do_not_collide_in_a_burst() {
        let ids: std::collections::HashSet<_> = (0..50).map(|_| Session::new("test").id).collect();
        assert_eq!(ids.len(), 50);
    }

    #[test]
    fn keeps_a_notebook_of_the_steps() {
        let mut s = Session::new("orb");
        s.ask("install vlc");
        s.notes.push("plan: search flathub, then install".into());
        s.step_started("exec", "flatpak search vlc");
        s.step_finished(Some(true), "VLC org.videolan.VLC");
        s.step_started("exec", "flatpak install -y flathub org.videolan.VLC");
        s.step_finished(Some(false), "Job 2 finished with exit code 1\nerror: no space left on device\n");
        let nb = s.notebook();
        assert!(nb.contains("Request: install vlc"));
        assert!(nb.contains("- plan: search flathub"));
        assert!(nb.contains("1. [ok] exec flatpak search vlc"));
        assert!(nb.contains("2. [FAILED] exec flatpak install") && nb.contains("→ error: no space left on device"));
        assert_eq!(s.summary().steps, 2);
    }

    #[test]
    fn keeps_a_plan_one_step_at_a_time() {
        let mut s = Session::new("terminal");
        s.ask("make my desktop dark");
        let steps: Vec<String> =
            ["find the theme setting", "switch it to dark", "check it changed"].map(String::from).into();
        assert!(s.set_plan(&steps));
        assert!(!s.set_plan(&steps), "the same plan again is no change");
        assert_eq!(s.current_step().map(|(n, _)| n), Some(1));
        let next = s.finish_step(1, "gsettings has color-scheme").unwrap();
        assert!(next.contains("Now step 2: switch it to dark"));
        assert!(s.finish_step(1, "x").unwrap().contains("already done. Now step 2"));
        assert!(s.finish_step(9, "x").unwrap_err().contains("steps 1 to 3"));
        let nb = s.notebook_with(&["you've been on step 2 a while".into()]);
        assert!(nb.contains("1. [done] find the theme setting"));
        assert!(nb.contains("2. [now]  switch it to dark"));
        assert!(nb.contains("Work only on step 2"));
        assert!(nb.contains("- step 1 done (find the theme setting): gsettings has color-scheme"));
        assert!(nb.ends_with("NOTE FROM THE SYSTEM: you've been on step 2 a while"));
        // Rewriting keeps what's done, word for word.
        s.set_plan(&["Find the theme setting".into(), "use gsettings to set prefer-dark".into()]);
        assert_eq!(s.plan.iter().map(|p| p.done).collect::<Vec<_>>(), [true, false]);
        // An unfinished plan carries over to the next request ("keep going"); a finished one doesn't.
        s.ask("keep going");
        assert_eq!(s.plan.len(), 2);
        s.finish_step(2, "ok").unwrap();
        s.ask("thanks");
        assert!(s.plan.is_empty());
        assert!(s.finish_step(1, "x").unwrap().contains("no plan"));
    }

    #[test]
    fn remembers_forgotten_requests_in_the_notebook() {
        let mut s = Session::new("terminal");
        for (q, a) in [("first", "one"), ("second", "two"), ("third", "three")] {
            s.ask(q);
            s.turns.last_mut().unwrap().answer = a.into();
        }
        s.forgotten = 2;
        let nb = s.notebook();
        assert!(nb.contains("- first → one\n- second → two\n"));
        assert!(!nb.contains("third →"));
    }

    #[test]
    fn lists_only_recent_steps() {
        let mut s = Session::new("terminal");
        s.ask("x");
        for i in 0..20 {
            s.step_started("exec", &format!("echo {i}"));
            s.step_finished(Some(true), "");
        }
        let nb = s.notebook();
        assert!(nb.contains("(6 earlier steps not listed)"));
        assert!(nb.contains("20. [ok] exec echo 19"));
        assert!(!nb.contains("echo 5\n"));
    }

    #[test]
    fn forgets_half_finished_tool_turns() {
        let mut s = Session::new("terminal");
        s.ask("first");
        s.history.push(Message::assistant("done"));
        s.ask("second");
        s.history.push(Message::tool("c", "partial"));
        s.finish(Err("stopped"));
        s.forget_unfinished();
        let roles: Vec<_> = s.history.iter().map(|m| m.0["role"].as_str().unwrap().to_string()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "user", "assistant"]);
        std::fs::remove_file(dir().join(format!("{}.json", s.id))).ok();
        std::fs::remove_file(dir().join(format!("{}.md", s.id))).ok();
    }

    #[test]
    fn round_trips_through_json() {
        let mut s = Session::new("orb");
        s.ask("hello");
        s.finish(Ok("hi"));
        let back: Session = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.summary(), s.summary());
        assert_eq!(back.history.len(), 2);
        std::fs::remove_file(dir().join(format!("{}.json", s.id))).ok();
        std::fs::remove_file(dir().join(format!("{}.md", s.id))).ok();
    }

    #[test]
    fn dates_read_like_words() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_416), (2025, 11, 24));
        let day = 86_400;
        let t = 20_416 * day + 3600;
        let o = local_offset();
        assert!(when((t as i64 - o) as u64, (t as i64 - o) as u64 + 60).starts_with("today 01:00"));
        assert!(when((t as i64 - o) as u64, (t as i64 - o) as u64 + day).starts_with("yesterday"));
        assert_eq!(when((t as i64 - o) as u64, (t as i64 - o) as u64 + 5 * day), "24 nov 01:00");
    }
}
