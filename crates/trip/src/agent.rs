//! The agent loop: the model asks for tools, trip checks each call, runs it and sends the
//! result back, until the model answers in plain text.
//!
//! The work is recorded in a [`Session`]: each step, its outcome and the end of its output.
//! The session's notebook (the request, the model's own notes and one line per step) is shown to
//! the model at every step, so small models with small context windows keep track of the task
//! even after old messages are dropped to make room.
//!
//! Every call goes through `verify` first. A call with an unknown tool, arguments that aren't
//! JSON, or missing or mistyped fields isn't run; the model gets the exact problem back and
//! another try, up to `MAX_RETRIES` times in a row.

use crate::caps::{Capabilities, Tier};
use crate::jobs;
use crate::model::{self, ContextFull, Message, ToolCall};
use crate::session::{Dropped, Session};
use crate::tui::Terminal;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MAX_STEPS: usize = 40;
const MAX_RETRIES: usize = 3;
/// How long exec waits before a command carries on in the background.
const DEFAULT_WAIT_SECS: u64 = 60;
/// How long job_wait waits by default.
const DEFAULT_JOB_WAIT_SECS: u64 = 120;
const MAX_WAIT_SECS: u64 = 1800;
/// How much of a tool's result goes back to a small model. The rest is cut from the middle.
const MAX_RESULT_CHARS: usize = 4000;
/// …and to a large one, which can read more and keep track of it.
const LARGE_RESULT_CHARS: usize = 24_000;
const MAX_READ_BYTES: u64 = 1 << 20;
/// The same exec command more often than this in one task is refused, so the model can't loop.
const MAX_REPEATS: usize = 2;
/// Identical calls of other tools (read the same file, the same note) allowed before refusing.
const MAX_SAME_CALL: usize = 3;
/// Steps one request may take with a long plan.
const MAX_PLAN_TOTAL: usize = 150;
/// Characters per token before the server has counted a prompt: deliberately low.
const START_CHARS_PER_TOKEN: f64 = 3.0;
/// Steps without the plan moving before the model is reminded; twice this and it must stop.
const STALL_STEPS: usize = 8;
/// The newest output is cut to this many characters when nothing else frees enough room.
const SHORT_RESULT_CHARS: usize = 1500;
const TRIMMED: &str = "[earlier output removed to save space; run the command again if you need it]";

/// The tools the model can call, as JSON schemas.
pub fn tools() -> Value {
    let mut all = base_tools();
    if let Some(a) = all.as_array_mut() {
        a.extend(crate::tools::schemas());
    }
    all
}

fn base_tools() -> Value {
    let job_id = json!({ "type": "integer", "description": "The job number exec gave you." });
    json!([
        {
            "type": "function",
            "function": {
                "name": "exec",
                "description": "Run a bash command on this computer. Waits up to wait_secs (default 60) for it to \
    finish and returns the exit code and the newest output. If it's still running then, it carries on as a background \
    job and you get its job number; use job_wait, job_output or job_stop with it. Long output is cut to the newest \
    lines; the full log's path is given so you can grep it.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "The bash command to run." },
                        "wait_secs": {
                            "type": "integer",
                            "description": "How long to wait before letting it run in the background. Default 60."
                        },
                        "background": {
                            "type": "boolean",
                            "description": "Start it in the background right away and return its job number, for things \
    that run a long time or forever (servers, big downloads). It gets no keyboard input."
                        }
                    },
                    "required": ["command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "job_wait",
                "description": "Wait for a background job to finish (up to wait_secs, default 120) and get its new output.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "job": job_id,
                        "wait_secs": { "type": "integer", "description": "The most to wait. Default 120." }
                    },
                    "required": ["job"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "job_output",
                "description": "Check on a background job without waiting: whether it's running and its new output.",
                "parameters": { "type": "object", "properties": { "job": job_id }, "required": ["job"] }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "job_stop",
                "description": "Stop a background job.",
                "parameters": { "type": "object", "properties": { "job": job_id }, "required": ["job"] }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "plan",
                "description": "Write the plan for a task of more than two steps: short steps, each one thing you can \
    do and check. Your notebook shows the plan and which step you're on. Call it again to rewrite the plan when it \
    isn't working; steps you keep word for word stay done.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "steps": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "The steps in order, a few words each. At most 12."
                        }
                    },
                    "required": ["steps"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "done",
                "description": "Mark a plan step done, once you've checked it worked (for example by reading the file \
    back or running a command that shows the change). Then go on to the next step.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "step": { "type": "integer", "description": "The step's number in the plan." },
                        "check": { "type": "string", "description": "How you checked it worked, in one line." }
                    },
                    "required": ["step", "check"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "blocked",
                "description": "Mark a plan step as one that can't be done, with the reason. Use it instead of \
    pretending a step worked; then go on, or reply to the person about it.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "step": { "type": "integer", "description": "The step's number in the plan." },
                        "reason": { "type": "string", "description": "Why it can't be done, in one line." }
                    },
                    "required": ["step", "reason"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "reply",
                "description": "Talk to the person: answer them, report what you did and how you checked it, ask \
    them a question when their request is unclear (never to ask permission for what they asked), or say what's \
    blocking you. This ends your turn; they answer in the chat. Every step of your plan \
    must be done or blocked before you report a task finished.",
                "parameters": {
                    "type": "object",
                    "properties": { "message": { "type": "string", "description": "What to tell them, briefly." } },
                    "required": ["message"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "research",
                "description": "Hand a research question to a helper that searches the web and reads pages in its \
    own memory, and get back a short answer with sources. Use it for anything you'd need several searches or \
    long pages for, so they don't fill your memory.",
                "parameters": {
                    "type": "object",
                    "properties": { "question": { "type": "string", "description": "The question, self-contained." } },
                    "required": ["question"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "spawn_agent",
                "description": "Start a sub-agent on a self-contained task; several in one reply run in parallel. \
    You get back its short summary.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "prompt": { "type": "string", "description": "The whole task, self-contained." },
                        "tools": { "type": "string", "description": "Optional: the tools it may use, space separated." },
                        "budget": { "type": "integer", "description": "Optional: most tokens it may use." }
                    },
                    "required": ["prompt"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "note",
                "description": "Write a short note in your task notebook: a fact you found, what worked or what \
    failed. The notebook is shown to you at every step, even after old messages are dropped, so note anything \
    you'll need later.",
                "parameters": {
                    "type": "object",
                    "properties": { "text": { "type": "string", "description": "The note, one or two lines." } },
                    "required": ["text"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "store_search",
                "description": "Search the app store (Flathub) for apps to install. Returns up to 8 matches with \
    their app ids and whether each is installed. Use this to find an app before store_install.",
                "parameters": {
                    "type": "object",
                    "properties": { "query": { "type": "string", "description": "What the app does or is called." } },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "store_install",
                "description": "Install an app from the app store (Flathub), for everyone on the computer. Takes the \
    app id from store_search. It runs as an administrator command, so it follows the person's permission settings and \
    may ask for their password.",
                "parameters": {
                    "type": "object",
                    "properties": { "id": { "type": "string", "description": "The app id, like org.videolan.VLC." } },
                    "required": ["id"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a text file.",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string", "description": "Path to the file; ~ is the home folder." } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "Create or replace a text file with the given content. Creates missing folders.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Path to the file; ~ is the home folder." },
                        "content": { "type": "string", "description": "The full new content of the file." }
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "edit_file",
                "description": "Change part of a text file: replaces the exact text \"old\" with \"new\". \"old\" must \
    appear exactly once (include a few lines around the change), unless \"all\" is true. Use it instead of rewriting \
    a whole file.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Path to the file; ~ is the home folder." },
                        "old": { "type": "string", "description": "The exact text to replace, copied from the file." },
                        "new": { "type": "string", "description": "What to put in its place." },
                        "all": { "type": "boolean", "description": "Replace every occurrence. Default false." }
                    },
                    "required": ["path", "old", "new"]
                }
            }
        }
    ])
}

const TOOL_NAMES: &str = "reply, exec, job_wait, job_output, job_stop, plan, done, blocked, research, spawn_agent, note,store_search, store_install, \
read_file, write_file, edit_file, load_skill, web_search, web_read, pkg_search, pkg_add, pkg_remove, sys_info, list_files, service, \
widget_create, widget_update, widget_remove, widget_list, widget_read, widget_reload, widget_logs, calendar_add, setting and model_switch";

/// A tool call that passed the checks.
#[derive(Debug, PartialEq)]
pub enum Action {
    Exec {
        command: String,
        wait_secs: u64,
        background: bool,
    },
    JobWait {
        job: usize,
        wait_secs: u64,
    },
    JobOutput {
        job: usize,
    },
    JobStop {
        job: usize,
    },
    Plan {
        steps: Vec<String>,
    },
    Done {
        step: usize,
        check: String,
    },
    Note {
        text: String,
    },
    Blocked {
        step: usize,
        reason: String,
    },
    /// Talk to the person; ends the turn.
    Reply {
        message: String,
    },
    /// A question for a helper with its own context.
    Research {
        question: String,
    },
    /// A sub-agent: its task, the tools it may use (empty: the usual set) and its tokens.
    Spawn {
        prompt: String,
        tools: Vec<String>,
        budget: usize,
    },
    StoreSearch {
        query: String,
    },
    StoreInstall {
        id: String,
    },
    ReadFile {
        path: String,
    },
    WriteFile {
        path: String,
        content: String,
    },
    EditFile {
        path: String,
        old: String,
        new: String,
        all: bool,
    },
    LoadSkill {
        name: String,
    },
    /// One of the everyday tools in `tools.rs`, its arguments already checked.
    Ext {
        name: String,
        args: Value,
    },
}

/// Plan steps as a small model may send them: a list, or one string with a step per line
/// ("1. find it\n2. fix it"). Numbering and bullets are dropped.
fn plan_steps(value: Option<&Value>) -> Result<Vec<String>, String> {
    let clean = |s: &str| {
        let s = s.trim();
        let digits = s.trim_start_matches(|c: char| c.is_ascii_digit());
        let s = match digits.strip_prefix(['.', ')']) {
            Some(rest) if digits.len() < s.len() => rest,
            _ => s.strip_prefix(['-', '*', '•']).unwrap_or(s),
        };
        one_line_full(s)
    };
    let steps: Vec<String> = match value {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| match v {
                Value::String(s) => Ok(clean(s)),
                other => Err(format!("each step must be a string, but one was {}.", kind(other))),
            })
            .collect::<Result<_, _>>()?,
        Some(Value::String(s)) => s.lines().map(clean).collect(),
        None => return Err(format!("plan needs a \"steps\" field. For example: {}.", example("plan"))),
        Some(other) => return Err(format!("\"steps\" must be a list of strings, but you sent {}.", kind(other))),
    };
    let steps: Vec<String> = steps.into_iter().filter(|s| !s.is_empty()).collect();
    if steps.is_empty() {
        return Err(format!("the plan has no steps. For example: {}.", example("plan")));
    }
    if steps.len() > crate::session::MAX_PLAN_STEPS {
        return Err(format!(
            "that's {} steps; keep the plan to {} or fewer bigger ones.",
            steps.len(),
            crate::session::MAX_PLAN_STEPS
        ));
    }
    Ok(steps.into_iter().map(|s| s.chars().take(160).collect()).collect())
}

/// Checks a call's structure. The error is written for the model: what's wrong and what to send.
pub fn verify(call: &ToolCall) -> Result<Action, String> {
    let name = call.name.trim();
    let raw = if call.arguments.trim().is_empty() { "{}" } else { call.arguments.as_str() };
    let args: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Err(format!(
                "The arguments for {name} aren't valid JSON ({e}). Send them as one JSON object, for example {}.",
                example(name)
            ));
        }
    };
    let Some(args) = args.as_object() else {
        return Err(format!("The arguments for {name} must be a JSON object, for example {}.", example(name)));
    };
    let text = |key: &str, allow_empty: bool| -> Result<String, String> {
        match args.get(key) {
            None => Err(format!("{name} needs a \"{key}\" field. For example: {}.", example(name))),
            Some(Value::String(s)) if !allow_empty && s.trim().is_empty() => {
                Err(format!("\"{key}\" for {name} is empty; it must say what to use."))
            }
            Some(Value::String(s)) => Ok(s.clone()),
            Some(other) => Err(format!("\"{key}\" for {name} must be a string, but you sent {}.", kind(other))),
        }
    };
    let seconds = |key: &str, default: u64| -> Result<u64, String> {
        let bad = || format!("\"{key}\" must be a whole number of seconds, 1 or more.");
        match args.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Number(n)) => match n.as_f64() {
                Some(t) if t >= 1.0 => Ok((t as u64).min(MAX_WAIT_SECS)),
                _ => Err(bad()),
            },
            Some(Value::String(s)) => match s.trim().parse::<u64>() {
                Ok(t) if t >= 1 => Ok(t.min(MAX_WAIT_SECS)),
                _ => Err(bad()),
            },
            Some(other) => Err(format!("\"{key}\" must be a number, but you sent {}.", kind(other))),
        }
    };
    let job = || -> Result<usize, String> {
        let bad = |what: &str| format!("\"job\" for {name} must be the job number exec gave you, but you sent {what}.");
        match args.get("job") {
            None => Err(format!("{name} needs a \"job\" field with the job number, for example {{\"job\": 1}}.")),
            Some(Value::Number(n)) => {
                n.as_u64().filter(|&n| n > 0).map(|n| n as usize).ok_or_else(|| bad("that number"))
            }
            Some(Value::String(s)) => {
                s.trim().trim_start_matches(['#', 'j', 'o', 'b', ' ']).parse::<usize>().map_err(|_| bad("text"))
            }
            Some(other) => Err(bad(kind(other))),
        }
    };
    match name {
        "exec" => {
            let command = text("command", false)?;
            // timeout_secs is what the first version called wait_secs; small models remember it.
            let wait_secs = if args.contains_key("wait_secs") {
                seconds("wait_secs", DEFAULT_WAIT_SECS)?
            } else {
                seconds("timeout_secs", DEFAULT_WAIT_SECS)?
            };
            let background = match args.get("background") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(Value::String(s)) if s == "true" || s == "false" => s == "true",
                Some(other) => {
                    return Err(format!("\"background\" must be true or false, but you sent {}.", kind(other)));
                }
            };
            // Restart, shut down and sleep need no password: they go through the root helper.
            let command = crate::rootcmd::power_line(&command).unwrap_or(command);
            Ok(Action::Exec { command, wait_secs, background })
        }
        "job_wait" => Ok(Action::JobWait { job: job()?, wait_secs: seconds("wait_secs", DEFAULT_JOB_WAIT_SECS)? }),
        "job_output" => Ok(Action::JobOutput { job: job()? }),
        "job_stop" => Ok(Action::JobStop { job: job()? }),
        "plan" => Ok(Action::Plan { steps: plan_steps(args.get("steps"))? }),
        "done" | "blocked" => {
            let bad =
                |what: &str| format!("\"step\" for {name} must be the step's number in the plan, but you sent {what}.");
            let step = match args.get("step") {
                None => return Err(format!("{name} needs a \"step\" field. For example: {}.", example(name))),
                Some(Value::Number(n)) => {
                    n.as_u64().filter(|&n| n > 0).map(|n| n as usize).ok_or_else(|| bad("that number"))?
                }
                Some(Value::String(s)) => {
                    s.trim().trim_start_matches("step").trim().parse::<usize>().map_err(|_| bad("text"))?
                }
                Some(other) => return Err(bad(kind(other))),
            };
            if name == "done" {
                Ok(Action::Done { step, check: text("check", false)? })
            } else {
                Ok(Action::Blocked { step, reason: text("reason", false)? })
            }
        }
        "reply" => Ok(Action::Reply { message: text("message", false)? }),
        "research" => Ok(Action::Research { question: text("question", false)? }),
        "spawn_agent" => {
            let prompt = text("prompt", false)?;
            let tools: Vec<String> = match args.get("tools") {
                Some(Value::String(s)) => s.split([' ', ',']).filter(|w| !w.is_empty()).map(String::from).collect(),
                Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).map(String::from).collect(),
                _ => Vec::new(),
            };
            let known = tools_named(&[]);
            if let Some(bad) = tools.iter().find(|t| !known.iter().any(|k| k["function"]["name"] == t.as_str())) {
                return Err(format!("there's no tool called \"{bad}\". The tools are {TOOL_NAMES}."));
            }
            let budget = match args.get("budget") {
                Some(Value::Number(n)) => n.as_u64().map_or(SUB_TOKENS, |n| n as usize),
                Some(Value::String(s)) => s.trim().parse().unwrap_or(SUB_TOKENS),
                _ => SUB_TOKENS,
            };
            Ok(Action::Spawn { prompt, tools, budget: budget.clamp(4_000, SUB_TOKENS_MAX) })
        }
        "note" => Ok(Action::Note { text: text("text", false)? }),
        "store_search" => Ok(Action::StoreSearch { query: text("query", false)? }),
        "store_install" => {
            let id = text("id", false)?;
            crate::store::check_id(id.trim()).map_err(|e| format!("{e}. Use store_search to find the id."))?;
            Ok(Action::StoreInstall { id: id.trim().to_string() })
        }
        "read_file" => Ok(Action::ReadFile { path: text("path", false)? }),
        "write_file" => Ok(Action::WriteFile { path: text("path", false)?, content: text("content", true)? }),
        "edit_file" => {
            let old = text("old", false)?;
            let all = matches!(args.get("all"), Some(Value::Bool(true))) || args.get("all") == Some(&json!("true"));
            Ok(Action::EditFile { path: text("path", false)?, old, new: text("new", true)?, all })
        }
        "load_skill" => Ok(Action::LoadSkill { name: text("name", false)? }),
        n if crate::tools::is_ext(n) => Ok(Action::Ext { name: n.to_string(), args: crate::tools::check(n, args)? }),
        "" => Err(format!("The tool call has no tool name. The tools are {TOOL_NAMES}.")),
        other => Err(format!("There's no tool called \"{other}\". The tools are {TOOL_NAMES}.")),
    }
}

fn example(tool: &str) -> &'static str {
    match tool {
        "store_search" => r#"{"query": "video player"}"#,
        "store_install" => r#"{"id": "org.videolan.VLC"}"#,
        "read_file" => r#"{"path": "~/notes.txt"}"#,
        "write_file" => r#"{"path": "~/notes.txt", "content": "hello"}"#,
        "edit_file" => r#"{"path": "~/notes.txt", "old": "hello", "new": "hello world"}"#,
        "load_skill" => r#"{"name": "apps"}"#,
        n if crate::tools::is_ext(n) => crate::tools::example(n),
        "job_wait" | "job_output" | "job_stop" => r#"{"job": 1}"#,
        "note" => r#"{"text": "the theme is set in ~/.config/gtk-4.0/settings.ini"}"#,
        "plan" => r#"{"steps": ["find the package", "install it", "check it runs"]}"#,
        "done" => r#"{"step": 1, "check": "apk info -e chromium printed chromium"}"#,
        "blocked" => r#"{"step": 2, "reason": "there's no internet connection"}"#,
        "reply" => r#"{"message": "Chromium is installed and open."}"#,
        "research" => r#"{"question": "which Alpine package provides the Chromium browser?"}"#,
        "spawn_agent" => r#"{"prompt": "find the five largest files in ~/Downloads", "tools": "exec list_files"}"#,
        _ => r#"{"command": "ls -la ~"}"#,
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "true/false",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Where the agent's progress goes: the terminal, or the orb's window.
pub trait Ui {
    /// A piece of the model's answer, as it streams.
    fn text(&mut self, piece: &str);
    /// A cooperative pause boundary. Consume any user steering received during the last action.
    fn checkpoint(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// A tool call starting: what kind, and what it works on (one line).
    fn step(&mut self, label: &str, detail: &str);
    /// A line of output from a running command.
    fn output(&mut self, line: &str);
    /// Something the person should know that isn't the answer.
    fn note(&mut self, text: &str);
    /// The step that just ran finished, well or not. Not called while a job keeps running.
    fn step_done(&mut self, _ok: bool) {}
    /// The model is working out its next move (no output to show yet).
    fn thinking(&mut self) {}
    /// What the agent is waiting on right now, in a few words ("loading the model",
    /// "reading 3,200 tokens", "writing"), so a quiet moment never looks like a hang.
    fn waiting(&mut self, _what: &str) {}
    /// Token counts after each model reply.
    fn usage(&mut self, _usage: &crate::model::Usage) {}
    /// The task plan changed: the steps and which are done.
    fn plan(&mut self, _steps: &[crate::model::PlanStep]) {}
    /// A UI without a confirmation mechanism must fail closed.
    fn confirm(&mut self, _label: &str, _detail: &str, _req: &crate::tools::Confirm) -> crate::tools::Decision {
        crate::tools::Decision::Deny
    }
    /// What the step that just ran returned, in full (what the model was told).
    fn result(&mut self, _text: &str) {}
    /// The next step's command, query or path in full (`step` gets it cut to one line).
    fn full_detail(&mut self, _full: &str) {}
    /// A piece of the model's working as it streams: its reasoning, or the text it writes beside
    /// a tool call. Not the answer (that comes through `text`).
    fn reasoning(&mut self, _piece: &str) {}
    /// The model server failed (`status`, 0 for a dropped connection); trying again in `secs`.
    /// `waiting` hears the same in words.
    fn retrying(&mut self, _secs: u64, _status: u16) {}
}

/// How a task ended.
pub struct Done {
    pub stats: Option<String>,
    /// The model's final answer.
    pub answer: String,
}

/// Works on the session's newest request until the model answers without calling a tool.
/// The model's text streams to `ui`; each tool call shows as a step, with its output. The
/// session records every step and is saved as it goes; a request that fails leaves no
/// half-finished tool turns in the conversation.
pub fn run(session: &mut Session, cancel: &AtomicBool, ui: &mut dyn Ui) -> Result<Done> {
    run_with(session, cancel, ui, &[])
}

/// `run`, offering only the tools named in `only` (and the ones every task needs), or the
/// usual set when it is empty. A Tripper with a tool list runs this way.
pub fn run_with(session: &mut Session, cancel: &AtomicBool, ui: &mut dyn Ui, only: &[String]) -> Result<Done> {
    let mut profile = Profile::main();
    if !only.is_empty() {
        profile.tools = Some(Value::Array(tools_named(only)));
    }
    let result = work(session, cancel, ui, &profile);
    model::set_override(None);
    match &result {
        Ok(done) => session.finish(Ok(&done.answer)),
        Err(e) => {
            session.finish(Err(&format!("{e:#}")));
            session.forget_unfinished();
            session.save();
        }
    }
    result
}

/// What a loop may use: the main agent has every tool and may hand work to a helper; a helper
/// has a few and a short leash.
struct Profile {
    /// `None`: the main agent's set, which follows the tier and the skills loaded.
    tools: Option<Value>,
    max_steps: usize,
    helpers: bool,
    /// How deep in sub-agents this loop is: 0 for the main agent.
    depth: usize,
    /// Tokens read and written before it must answer (sub-agents only).
    tokens: Option<usize>,
}

impl Profile {
    fn main() -> Self {
        Profile { tools: None, max_steps: MAX_PLAN_TOTAL, helpers: true, depth: 0, tokens: None }
    }

    fn research() -> Self {
        let keep = ["web_search", "web_read", "note", "reply"];
        let tools = tools()
            .as_array()
            .map(|all| {
                all.iter().filter(|t| keep.contains(&t["function"]["name"].as_str().unwrap_or(""))).cloned().collect()
            })
            .unwrap_or_default();
        Profile {
            tools: Some(Value::Array(tools)),
            max_steps: RESEARCH_STEPS,
            helpers: false,
            depth: MAX_DEPTH,
            tokens: None,
        }
    }

    fn sub(spec: &Spec, depth: usize) -> Self {
        let mut only = spec.tools.clone();
        if depth >= MAX_DEPTH && !only.is_empty() {
            only.retain(|name| name != "spawn_agent");
            only.push("reply".into());
        }
        let tools = (!only.is_empty()).then(|| Value::Array(tools_named(&only)));
        Profile { tools, max_steps: SUB_STEPS, helpers: false, depth, tokens: Some(spec.budget) }
    }
}

/// Every tool's schema (with `load_skill`), or only those named in `only` plus the ones every
/// task needs.
fn tools_named(only: &[String]) -> Vec<Value> {
    let always = ["reply", "plan", "done", "note", "blocked"];
    let mut all: Vec<Value> = tools().as_array().cloned().unwrap_or_default();
    all.push(crate::skills::schema());
    if only.is_empty() {
        return all;
    }
    all.into_iter()
        .filter(|t| {
            let n = t["function"]["name"].as_str().unwrap_or("");
            always.contains(&n) || only.iter().any(|o| o == n)
        })
        .collect()
}

/// Sub-agents: at most this deep (a sub-agent may start its own, once)…
const MAX_DEPTH: usize = 2;
/// …this many working at once (fewer when the local server has fewer slots)…
const MAX_PARALLEL: usize = 4;
/// …this many started from one reply…
const MAX_SPAWN: usize = 8;
/// …and steps and tokens each, unless the call asks for another budget.
const SUB_STEPS: usize = 24;
const SUB_TOKENS: usize = 60_000;
const SUB_TOKENS_MAX: usize = 400_000;

/// What a `spawn_agent` call asked for.
struct Spec {
    prompt: String,
    tools: Vec<String>,
    budget: usize,
}

/// How many sub-agents work at once across tripd, and whether this thread holds a place.
static ACTIVE: std::sync::Mutex<usize> = std::sync::Mutex::new(0);
static FREED: std::sync::Condvar = std::sync::Condvar::new();
thread_local! {
    static HOLDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Sub-agents the model server can work on at once: up to four for a cloud, the local
/// llama.cpp server's slots (one by default) so they take turns there.
fn agent_limit() -> usize {
    let info = model::server_info();
    if info.remote { MAX_PARALLEL } else { info.slots.clamp(1, MAX_PARALLEL) }
}

/// A place among the sub-agents working at once; given back when dropped.
struct Slot;

impl Slot {
    /// Waits for a place; `None` when the task is stopped first.
    fn take(limit: usize, cancel: &AtomicBool) -> Option<Slot> {
        let mut n = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= limit {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            n = FREED.wait_timeout(n, Duration::from_millis(200)).unwrap_or_else(|e| e.into_inner()).0;
        }
        *n += 1;
        HOLDING.with(|h| h.set(true));
        Some(Slot)
    }

    fn give_back() {
        let mut n = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        *n = n.saturating_sub(1);
        FREED.notify_all();
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        HOLDING.with(|h| h.set(false));
        Slot::give_back();
    }
}

/// What a sub-agent's thread tells the loop that started it.
enum Sub {
    /// One finished step: its events, sent together so parallel agents' steps never mix.
    Group(usize, Vec<Piece>),
    Waiting(usize, String),
    Confirm(usize, String, String, crate::tools::Confirm, std::sync::mpsc::Sender<crate::tools::Decision>),
    /// Agent `n`, for call `i`, finished: its answer (or why not) and the tokens it used.
    Done(usize, usize, Result<String, String>, u64),
}

impl Sub {
    fn agent(&self) -> usize {
        match self {
            Sub::Group(n, _) | Sub::Waiting(n, _) | Sub::Confirm(n, ..) | Sub::Done(n, ..) => *n,
        }
    }
}

enum Piece {
    Step(String, String, String),
    Output(String),
    Result(String),
    Done(bool),
}

/// A sub-agent's `Ui`: each step is held until it ends, then sent as one group.
struct SubUi {
    n: usize,
    tx: std::sync::mpsc::Sender<Sub>,
    buf: Vec<Piece>,
    full: String,
    out: usize,
}

impl SubUi {
    fn flush(&mut self) {
        if !self.buf.is_empty() {
            let _ = self.tx.send(Sub::Group(self.n, std::mem::take(&mut self.buf)));
        }
        self.out = 0;
    }
}

impl Ui for SubUi {
    fn text(&mut self, _piece: &str) {}
    fn step(&mut self, label: &str, detail: &str) {
        self.flush();
        self.buf.push(Piece::Step(label.into(), detail.into(), std::mem::take(&mut self.full)));
    }
    fn output(&mut self, line: &str) {
        if !self.buf.is_empty() && self.out < 20_000 {
            self.out += line.len();
            self.buf.push(Piece::Output(line.into()));
        }
    }
    fn note(&mut self, _text: &str) {}
    fn step_done(&mut self, ok: bool) {
        self.buf.push(Piece::Done(ok));
        self.flush();
    }
    fn thinking(&mut self) {
        let _ = self.tx.send(Sub::Waiting(self.n, "thinking".into()));
    }
    fn waiting(&mut self, what: &str) {
        let _ = self.tx.send(Sub::Waiting(self.n, what.into()));
    }
    fn full_detail(&mut self, full: &str) {
        self.full = full.into();
    }
    fn result(&mut self, text: &str) {
        self.buf.push(Piece::Result(text.into()));
    }
    fn confirm(&mut self, label: &str, detail: &str, req: &crate::tools::Confirm) -> crate::tools::Decision {
        self.flush();
        let (tx, rx) = std::sync::mpsc::channel();
        if self.tx.send(Sub::Confirm(self.n, label.into(), detail.into(), req.clone(), tx)).is_err() {
            return crate::tools::Decision::Deny;
        }
        rx.recv().unwrap_or(crate::tools::Decision::Deny)
    }
}

/// The label a sub-agent's step is shown under: "agent 2 · exec".
pub fn sub_label(n: usize, label: &str) -> String {
    format!("agent {n} · {label}")
}

/// Runs the sub-agents one reply asked for, each in its own thread and session, at most
/// `agent_limit` at a time. Their steps show on `ui` (and in `session`) under their number as
/// they finish; returns each call's result for the model, by call index.
fn run_agents(
    specs: Vec<(usize, Spec)>,
    session: &mut Session,
    cancel: &AtomicBool,
    ui: &mut dyn Ui,
    depth: usize,
) -> HashMap<usize, String> {
    let limit = agent_limit();
    let mut results = HashMap::new();
    let numbered: Vec<(usize, usize, Spec)> = specs
        .into_iter()
        .map(|(i, s)| {
            session.agents += 1;
            (session.agents, i, s)
        })
        .collect();
    for (n, _, s) in &numbered {
        let label = format!("agent {n}");
        ui.full_detail(&s.prompt);
        show_step(ui, &label, &s.prompt);
        ui.step_done(true);
        session.step_started(&label, &s.prompt);
        session.step_finished(Some(true), "");
    }
    crate::diag::log("agent", "SPAWN", &format!("agents={} depth={depth}", numbered.len()), &format!("limit={limit}"));
    // A sub-agent that starts its own gives its place to them while it waits.
    let held = HOLDING.with(|h| h.get());
    if held {
        Slot::give_back();
    }
    let (tx, rx) = std::sync::mpsc::channel::<Sub>();
    std::thread::scope(|scope| {
        for (n, i, spec) in &numbered {
            let tx = tx.clone();
            let (n, i) = (*n, *i);
            let local_only = model::local_only();
            scope.spawn(move || {
                model::set_local_only(local_only);
                let Some(_slot) = Slot::take(limit, cancel) else {
                    let _ = tx.send(Sub::Done(n, i, Err("stopped".into()), 0));
                    return;
                };
                let mut sub = Session::new("agent");
                sub.ephemeral = true;
                sub.ask(&format!(
                    "You are a sub-agent: another agent handed you this task and sees only your reply. Do it, then \
reply with a short summary of the result (under 150 words): the facts, numbers and paths it needs.\n\nTask: {}",
                    spec.prompt
                ));
                let mut sui = SubUi { n, tx: tx.clone(), buf: Vec::new(), full: String::new(), out: 0 };
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&mut sub, cancel, &mut sui, &Profile::sub(spec, depth))
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("it crashed")));
                sui.flush();
                let tokens = sub.prompt_tokens + sub.completion_tokens;
                let _ = tx.send(Sub::Done(n, i, r.map(|d| d.answer).map_err(|e| format!("{e:#}")), tokens));
            });
        }
        drop(tx);
        let mut queue: std::collections::VecDeque<Sub> = Default::default();
        let mut hold: Option<usize> = None;
        let mut waiting: std::collections::BTreeMap<usize, String> = Default::default();
        let mut open = numbered.len();
        while open > 0 {
            // A question to the person keeps that agent's next step right under it.
            let pick = queue.iter().position(|m| hold.is_none_or(|h| m.agent() == h));
            let msg = match pick {
                Some(p) => queue.remove(p),
                None => rx.recv().ok(),
            };
            let Some(msg) = msg else { break };
            if pick.is_none() && hold.is_some_and(|h| msg.agent() != h) {
                queue.push_back(msg);
                continue;
            }
            match msg {
                Sub::Group(n, pieces) => {
                    hold = None;
                    forward(n, pieces, session, ui);
                }
                Sub::Waiting(n, what) => {
                    waiting.insert(n, what);
                    let all: Vec<String> = waiting.iter().map(|(n, w)| format!("{n}: {}", one_line(w))).collect();
                    ui.waiting(&clip_line(&format!("{} agents · {}", waiting.len(), all.join(" · "))));
                }
                Sub::Confirm(n, label, detail, req, answer) => {
                    ui.full_detail(&detail);
                    let d = ui.confirm(&sub_label(n, &label), &detail, &req);
                    let _ = answer.send(d);
                    hold = Some(n);
                }
                Sub::Done(n, i, r, tokens) => {
                    hold = hold.filter(|h| *h != n);
                    waiting.remove(&n);
                    open -= 1;
                    let label = sub_label(n, "result");
                    let (ok, text) = match &r {
                        Ok(a) => (true, a.clone()),
                        Err(e) => (false, format!("Error: {e}")),
                    };
                    ui.full_detail(&text);
                    show_step(ui, &label, &text);
                    ui.result(&text);
                    ui.step_done(ok);
                    session.step_started(&label, &one_line(&text));
                    session.step_finished(Some(ok), &text);
                    let reply = match r {
                        Ok(a) => format!("Agent {n} finished ({tokens} tokens): {a}"),
                        Err(e) => format!("Error: agent {n} didn't finish: {e}"),
                    };
                    results.insert(i, reply);
                }
            }
        }
    });
    if held {
        // Wait for a place again before carrying on.
        loop {
            let mut n = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
            if *n < limit || cancel.load(Ordering::Relaxed) {
                *n += 1;
                break;
            }
            drop(FREED.wait_timeout(n, Duration::from_millis(200)));
        }
    }
    results
}

/// A long line cut to fit the status bar.
fn clip_line(s: &str) -> String {
    let s: String = s.chars().take(160).collect();
    s
}

/// Shows one finished step of agent `n` on `ui` and records it in `session`. Plan bookkeeping
/// stays inside the agent.
fn forward(n: usize, pieces: Vec<Piece>, session: &mut Session, ui: &mut dyn Ui) {
    let mut output = String::new();
    let mut shown = false;
    for p in pieces {
        match p {
            Piece::Step(label, _, _) if matches!(label.as_str(), "plan" | "done") => return,
            Piece::Step(label, detail, full) => {
                if !full.is_empty() {
                    ui.full_detail(&full);
                }
                let label = sub_label(n, &label);
                ui.step(&label, &detail);
                session.step_started(&label, if full.is_empty() { &detail } else { &full });
                shown = true;
            }
            Piece::Output(line) => {
                ui.output(&line);
                output.push_str(&line);
                output.push('\n');
            }
            Piece::Result(text) => {
                ui.result(&text);
                output = text;
            }
            Piece::Done(ok) => {
                ui.step_done(ok);
                if shown {
                    session.step_finished(Some(ok), &output);
                }
            }
        }
    }
}

/// The tools offered this turn. A large model gets them all; a small one the core tools and
/// those of the skills it loaded, so its prompt stays short. Either may call any tool.
fn offered(session: &Session, params: &Params) -> Value {
    let skills = crate::skills::all();
    let mut keep: Vec<String> = crate::skills::CORE.iter().map(|s| s.to_string()).collect();
    for s in skills.iter().filter(|s| session.skills.contains(&s.name)) {
        keep.extend(s.tools.iter().cloned());
    }
    let mut out: Vec<Value> = tools()
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| params.tier == Tier::Large || keep.iter().any(|k| t["function"]["name"] == k.as_str()))
        .cloned()
        .collect();
    out.push(crate::skills::schema());
    Value::Array(out)
}

/// Steps a research helper may take before it has to answer.
const RESEARCH_STEPS: usize = 10;

/// What the harness does differently for a small model and a large one: the same loop with
/// these few settings changed. A small model gets every reminder and tight limits; a large one
/// is trusted to keep track of the task and read more.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Params {
    tier: Tier,
    /// Times one turn's reply may be refused because the plan isn't finished.
    gates: usize,
    /// Characters of one tool result the model is shown.
    result_chars: usize,
    /// Compaction starts when the prompt fills this share of the room left after the reply…
    compact_at: usize,
    /// …and goes down to this share, so it runs rarely and the server's cache stays useful.
    compact_to: usize,
    /// The notebook rides on every turn (small models lose track otherwise); a large model
    /// sees it once there's a plan or after old messages were dropped.
    notebook_always: bool,
    /// Reminders for the model beyond "stop, answer" and "everything is failing".
    nudges: bool,
    /// Prose is a valid reply (`tool_choice: auto`) rather than forcing a tool call each turn.
    auto_choice: bool,
    /// Tool outputs kept in full; older ones are masked to one line.
    keep_outputs: usize,
}

impl Params {
    fn new(tier: Tier, caps: &Capabilities) -> Self {
        match tier {
            Tier::Small => Params {
                tier,
                gates: 2,
                result_chars: MAX_RESULT_CHARS,
                compact_at: 85,
                compact_to: 55,
                notebook_always: true,
                nudges: true,
                auto_choice: false,
                keep_outputs: 3,
            },
            Tier::Large => Params {
                tier,
                gates: 0,
                result_chars: LARGE_RESULT_CHARS,
                compact_at: 92,
                compact_to: 70,
                notebook_always: false,
                nudges: false,
                // Only for a model that is reported to handle tools well.
                auto_choice: caps.tools,
                keep_outputs: 8,
            },
        }
    }

    fn tool_choice(&self) -> &'static str {
        if self.auto_choice { "auto" } else { "required" }
    }
}

/// A sub-agent: the same loop in a fresh session of its own, with web tools only. Its pages
/// never enter the main conversation; only its short answer does.
fn research(question: &str, cancel: &AtomicBool, ui: &mut dyn Ui) -> Result<String> {
    let mut sub = Session::new("research");
    sub.ephemeral = true;
    sub.ask(&format!(
        "Research this and reply with a short answer (under 120 words) and the URLs you used: {question}"
    ));
    let mut quiet = Muted { inner: ui };
    let done = work(&mut sub, cancel, &mut quiet, &Profile::research())?;
    Ok(format!("Research answer: {}", done.answer))
}

/// A helper's progress shows as steps; its words go back to the main agent, not the screen.
struct Muted<'a> {
    inner: &'a mut dyn Ui,
}

impl Ui for Muted<'_> {
    fn text(&mut self, _piece: &str) {}
    fn step(&mut self, label: &str, detail: &str) {
        self.inner.step(&format!("research: {label}"), detail);
    }
    fn output(&mut self, _line: &str) {}
    fn note(&mut self, _text: &str) {}
    fn step_done(&mut self, ok: bool) {
        self.inner.step_done(ok);
    }
    fn waiting(&mut self, what: &str) {
        self.inner.waiting(&format!("researching: {what}"));
    }
    fn confirm(&mut self, label: &str, detail: &str, req: &crate::tools::Confirm) -> crate::tools::Decision {
        self.inner.confirm(label, detail, req)
    }
}

fn work(session: &mut Session, cancel: &AtomicBool, ui: &mut dyn Ui, profile: &Profile) -> Result<Done> {
    let info = model::server_info();
    let mut params = Params::new(info.tier(), &info.caps);
    let mut budget = Budget::new(&info.caps, &params);
    let mut escalated = false;
    let mut watch = Watch::default();
    let mut runs: HashMap<String, usize> = HashMap::new();
    let mut grew = false;
    let mut retried_draft = false;
    let mut redirect = false;
    let mut retries = 0;
    let mut gates = 0;
    if !session.plan.is_empty() {
        ui.plan(&session.plan);
    }
    let mut step = 0;
    let mut steering = Vec::new();
    let mut allowance = MAX_STEPS;
    while step < max_steps(session).max(allowance).min(profile.max_steps) {
        steering.extend(ui.checkpoint());
        if cancel.load(Ordering::Relaxed) {
            bail!("stopped");
        }
        if !steering.is_empty() {
            let instruction = steering.join("\n");
            steering.clear();
            session.history.push(Message::user(&instruction));
            if let Some(turn) = session.turns.last_mut() {
                turn.request.push_str(&format!("\nUpdated request: {instruction}"));
            }
            watch = Watch::default();
            runs.clear();
            session.save();
            ui.note("Following your updated instructions");
        }
        step += 1;
        // A small local model that is stuck hands the task to the bigger model set up for that.
        if watch.must_answer()
            && !escalated
            && profile.helpers
            && !info.remote
            && let Some(big) = model::escalation()
        {
            escalated = true;
            ui.note(&format!("the local model is stuck; handing this task to {}", big.model));
            crate::diag::log("agent", "ESCALATE", &big.model, &format!("since_progress={}", watch.since_progress));
            model::set_override(Some(big));
            let info = model::server_info();
            params = Params::new(info.tier(), &info.caps);
            budget = Budget::new(&info.caps, &params);
            watch = Watch::default();
        }
        let tools = &profile.tools.clone().unwrap_or_else(|| offered(session, &params));
        let reply_only = Value::Array(
            tools.as_array().into_iter().flatten().filter(|t| t["function"]["name"] == "reply").cloned().collect(),
        );
        let tools_chars = tools.to_string().len();
        let spent = (session.prompt_tokens + session.completion_tokens) as usize;
        let over_budget = profile.tokens.is_some_and(|max| spent >= max);
        let answer_now = watch.must_answer() || over_budget;
        if over_budget && !watch.told_to_stop {
            watch.told_to_stop = true;
            ui.note(&format!("used {spent} tokens of its budget; asking it to answer"));
        } else if answer_now && !watch.told_to_stop {
            watch.told_to_stop = true;
            ui.note("the model seems stuck; asking it to say where it got to");
        }
        let mut hints = watch.hints(session, &params);
        if std::mem::take(&mut redirect) {
            hints.push("Discard the previous draft. Choose the next action directly, or send the best concise answer you have using reply.".into());
        }
        // Near the limit, or stuck: the only move left is to tell the person where it got to.
        let offered = Some(if answer_now { &reply_only } else { tools });
        let choice = if answer_now { "required" } else { params.tool_choice() };
        let fixed = prompt_chars(&prompt(session, &hints, &params)) - prompt_chars(&session.history)
            + offered.map_or(0, |_| tools_chars);
        let masked = mask(&mut session.history, params.keep_outputs);
        if masked > 0 {
            crate::diag::log("agent", "MASK", &format!("outputs={masked}"), &format!("keep={}", params.keep_outputs));
        }
        let estimate = budget.tokens(prompt_chars(&session.history) + fixed);
        if estimate > budget.compact_at() {
            shrink(session, ui, &budget, budget.compact_to(), fixed);
        }
        let reply = match ask(session, &hints, &params, (offered, choice), cancel, ui, &mut budget) {
            Err(e) if e.is::<model::InvalidDraft>() && !retried_draft => {
                // No call was dispatched. Retry through the normal
                // checkpoint, with the same tools and approval policy.
                retried_draft = true;
                redirect = true;
                ui.note("The local model got stuck. Retrying once.");
                continue;
            }
            Err(e) if e.downcast_ref::<ContextFull>().is_some() => {
                // The estimate was off; keep only the newest steps and try once more.
                ui.note("the conversation got too long for the model's memory; dropping older steps");
                shrink(session, ui, &budget, 0, fixed);
                ask(session, &hints, &params, (offered, choice), cancel, ui, &mut budget).map_err(|e| match e
                    .downcast_ref::<ContextFull>(
                ) {
                    Some(_) => {
                        anyhow::anyhow!("this task got too long for the model's memory. try a smaller step.")
                    }
                    None => e,
                })?
            }
            other => other?,
        };
        report_usage(session, ui, &budget, &reply);
        if !reply.text.is_empty() && !reply.text.ends_with('\n') {
            ui.text("\n");
        }
        if reply.cancelled {
            bail!("stopped");
        }
        if reply.cut_off {
            // Its half-written tool calls can't be trusted, so the reply is dropped. A long
            // tool call (a whole widget, a file) or a model that thinks first can need more
            // room than usual: try once more with double, then give up.
            let more = (budget.reply * 2).min(budget.context / 2);
            if !grew && more > budget.reply {
                grew = true;
                ui.note(&format!("the reply needed more than {} tokens; asking again with more room", budget.reply));
                budget.reply = more;
                continue;
            }
            bail!(
                "the model's reply was longer than {} tokens even with more room, so it was cut off. \
try asking for something smaller, or a model that writes more at once.",
                budget.reply
            );
        }
        steering.extend(ui.checkpoint());
        if cancel.load(Ordering::Relaxed) {
            bail!("stopped");
        }
        if !steering.is_empty() {
            continue;
        }
        let reply_stats = reply.stats();
        let history = &mut session.history;
        let mut calls = reply.calls;
        if calls.is_empty() {
            // A server that ignored tool_choice (some cloud APIs) sent prose: that is a reply.
            calls.push(model::ToolCall {
                id: String::new(),
                name: "reply".into(),
                arguments: json!({ "message": reply.text.trim() }).to_string(),
            });
        }
        for (i, call) in calls.iter_mut().enumerate() {
            if call.id.is_empty() {
                call.id = format!("call_{step}_{i}");
            }
        }
        history.push(Message::assistant_calls(&reply.text, &calls));
        // Tool schemas are guidance. Enforce explicit grants again at dispatch,
        // including before starting parallel helpers and on a forced final answer.
        let checked = |c: &ToolCall| -> Result<Action, String> {
            if answer_now && c.name.trim() != "reply" {
                return Err("Only a final reply is available now.".into());
            }
            if let Some(granted) = profile.tools.as_ref().and_then(Value::as_array)
                && !granted.iter().any(|t| t["function"]["name"].as_str() == Some(c.name.trim()))
            {
                return Err("This tool is outside the agent's permissions.".into());
            }
            verify(c)
        };
        // The sub-agents this reply asks for start together, in parallel, before the rest.
        let specs: Vec<(usize, Spec)> = calls
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match checked(c) {
                Ok(Action::Spawn { prompt, mut tools, budget }) => {
                    if let Some(granted) = profile.tools.as_ref().and_then(Value::as_array) {
                        let names = granted.iter().filter_map(|t| t["function"]["name"].as_str());
                        tools = names
                            .filter(|name| tools.is_empty() || tools.iter().any(|n| n.as_str() == *name))
                            .map(str::to_string)
                            .collect();
                        if tools.is_empty() {
                            tools.push("reply".into());
                        }
                    }
                    Some((i, Spec { prompt, tools, budget }))
                }
                _ => None,
            })
            .take(MAX_SPAWN)
            .collect();
        let mut spawned = if specs.is_empty() || profile.depth >= MAX_DEPTH {
            HashMap::new()
        } else {
            let r = run_agents(specs, session, cancel, ui, profile.depth + 1);
            session.save();
            r
        };
        let mut broken = false;
        let mut answer: Option<String> = None;
        for (ci, call) in calls.iter().enumerate() {
            steering.extend(ui.checkpoint());
            if cancel.load(Ordering::Relaxed) {
                bail!("stopped");
            }
            if !steering.is_empty() {
                session.history.push(Message::tool(&call.id, "Skipped: user changed instructions."));
                answer = None;
                continue;
            }
            let result = match checked(call) {
                Ok(Action::Spawn { .. }) => match spawned.remove(&ci) {
                    Some(r) => {
                        watch.observe("helper", &r, Some(!r.starts_with("Error")));
                        r
                    }
                    None if profile.depth >= MAX_DEPTH => {
                        "Error: sub-agents can't start more sub-agents this deep; do it yourself.".into()
                    }
                    None => format!("Error: at most {MAX_SPAWN} sub-agents from one reply; this one wasn't started."),
                },
                Ok(Action::Exec { command, .. }) if bump(&mut runs, &command) > MAX_REPEATS => {
                    ui.note(&format!("not running `{}` again; it already ran {MAX_REPEATS} times", one_line(&command)));
                    watch.step(Some(false));
                    format!(
                        "Not run: you've already run this exact command {MAX_REPEATS} times in this task. \
Don't repeat it. Try a different approach, or tell the person what's blocking you."
                    )
                }
                Ok(action) if repeats(&action) && bump(&mut runs, &signature(call)) > MAX_SAME_CALL => {
                    ui.note(&format!("not repeating {} again; the model is going round in circles", call.name));
                    watch.step(Some(false));
                    format!(
                        "Not done: you've made this exact {} call {MAX_SAME_CALL} times already. It won't help \
again. Take the next step of your plan, rewrite the plan, or tell the person what's blocking you.",
                        call.name
                    )
                }
                Ok(Action::Plan { steps }) => {
                    show_step(ui, "plan", &steps.join(" · "));
                    session.step_started("plan", &steps.join("; "));
                    watch.step(None);
                    if session.set_plan(&steps) {
                        ui.plan(&session.plan);
                    }
                    session.step_finished(Some(true), "");
                    ui.step_done(true);
                    match session.current_step() {
                        Some((n, s)) => format!(
                            "Plan saved ({} steps). Now step {n}: {}. Do just that, check it worked, then call done \
with {n}.",
                            session.plan.len(),
                            s.text
                        ),
                        None => "Plan saved; every step in it is already done. Check the result, then answer.".into(),
                    }
                }
                Ok(Action::Done { step: n, check }) => {
                    show_step(ui, "done", &format!("step {n}: {check}"));
                    session.step_started("done", &format!("step {n}: {check}"));
                    let result = session.finish_step(n, &check);
                    session.step_finished(Some(result.is_ok()), result.as_ref().err().map_or("", |e| e.as_str()));
                    ui.step_done(result.is_ok());
                    match result {
                        Ok(next) => {
                            watch.progress();
                            ui.plan(&session.plan);
                            next
                        }
                        Err(problem) => format!("Error: {problem}"),
                    }
                }
                Ok(Action::Reply { message }) => match session.current_step() {
                    // The plan is the task's state: it can't be reported finished while a step
                    // is still to do. The model is told which one; after `params.gates`
                    // refusals it may reply anyway (it's then told to say what's left), so it
                    // can never loop.
                    Some((n, s)) if gates < params.gates && !answer_now => {
                        gates += 1;
                        crate::diag::log("agent", "GATE", &format!("step={n}"), &s.text);
                        ui.note(&format!("step {n} isn't done yet; carrying on"));
                        match params.tier {
                            Tier::Small => format!(
                                "Not sent: step {n} of your plan ({}) isn't done. Do it now, then call done with {n}; \
or call blocked with {n} and the reason if it can't be done.",
                                s.text
                            ),
                            Tier::Large => format!(
                                "Not sent yet: your plan still has step {n} open ({}). Finish it and mark it done, \
mark it blocked with the reason, or update the plan if it no longer applies; then reply.",
                                s.text
                            ),
                        }
                    }
                    _ => {
                        answer = Some(message.clone());
                        "Sent.".into()
                    }
                },
                Ok(Action::Blocked { step: n, reason }) => {
                    show_step(ui, "blocked", &format!("step {n}: {reason}"));
                    session.step_started("blocked", &format!("step {n}: {reason}"));
                    let result = session.block_step(n, &reason);
                    session.step_finished(Some(result.is_ok()), result.as_ref().err().map_or("", |e| e.as_str()));
                    ui.step_done(result.is_ok());
                    match result {
                        Ok(next) => {
                            watch.progress();
                            ui.plan(&session.plan);
                            next
                        }
                        Err(problem) => format!("Error: {problem}"),
                    }
                }
                Ok(Action::Research { question }) if profile.helpers => {
                    show_step(ui, "research", &question);
                    session.step_started("research", &question);
                    let found = research(&question, cancel, ui);
                    let ok = found.is_ok();
                    let text = found.unwrap_or_else(|e| format!("Error: the research didn't finish: {e:#}"));
                    session.step_finished(Some(ok), &text);
                    ui.step_done(ok);
                    watch.observe("research", &text, Some(ok));
                    text
                }
                Ok(Action::Research { .. }) => "Error: you are the research helper; search and read yourself.".into(),
                Ok(Action::LoadSkill { name }) => {
                    show_step(ui, "skill", &name);
                    session.step_started("skill", &name);
                    let result = match crate::skills::find(&name) {
                        Some(sk) => {
                            if !session.skills.contains(&sk.name) {
                                session.skills.push(sk.name.clone());
                            }
                            let tools = if sk.tools.is_empty() {
                                String::new()
                            } else {
                                format!("\nIts tools are ready: {}.", sk.tools.join(", "))
                            };
                            format!("Skill {} loaded.{tools}\n{}", sk.name, sk.body)
                        }
                        None => format!(
                            "Error: there's no skill \"{name}\". Skills: {}.",
                            crate::skills::all().iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
                        ),
                    };
                    let ok = !result.starts_with("Error");
                    session.step_finished(Some(ok), "");
                    ui.step_done(ok);
                    result
                }
                Ok(Action::Note { text }) => {
                    show_step(ui, "note", &text);
                    session.step_started("note", &text);
                    session.step_finished(Some(true), "");
                    session.notes.push(one_line_full(&text));
                    ui.step_done(true);
                    "Noted. It's in your notebook.".to_string()
                }
                Ok(action) => {
                    let (label, detail) = describe_action(&action);
                    ui.full_detail(&detail);
                    session.step_started(&label, &detail);
                    session.save();
                    let result = match approval(&action, &label, &detail, ui) {
                        Some(no) => no,
                        None => {
                            steering.extend(ui.checkpoint());
                            if cancel.load(Ordering::Relaxed) {
                                bail!("stopped");
                            }
                            if steering.is_empty() {
                                clip(&perform(&action, cancel, ui), params.result_chars)
                            } else {
                                "Error: skipped because user changed instructions".into()
                            }
                        }
                    };
                    ui.result(&result);
                    let ok = outcome(&result);
                    crate::diag::log("agent", "STEP", &label, &format!("ok={ok:?} {}", one_line(&detail)));
                    if let Some(ok) = ok {
                        ui.step_done(ok);
                    }
                    watch.observe(&label, &result, ok);
                    if ok == Some(true) && watch.since_progress == 0 {
                        allowance = allowance.max((step + 10).min(MAX_PLAN_TOTAL));
                    }
                    session.step_finished(ok, &result);
                    // An app it installed opens as a step of its own, checked by its window.
                    match &action {
                        Action::Ext { name, args } if name == "pkg_add" && ok == Some(true) => {
                            format!("{result}\n{}", open_installed(args, session, ui))
                        }
                        _ => result,
                    }
                }
                Err(problem) => {
                    broken = true;
                    crate::diag::log("agent", "BAD_CALL", &call.name, &problem);
                    ui.note(&format!("bad {} call: {problem}", if call.name.is_empty() { "tool" } else { &call.name }));
                    format!("Error: this call was not run. {problem} Fix the call and send it again.")
                }
            };
            session.history.push(Message::tool(&call.id, &result));
            session.save();
            if cancel.load(Ordering::Relaxed) {
                bail!("stopped");
            }
        }
        if let Some(message) = answer {
            ui.text(&message);
            return Ok(Done { stats: reply_stats, answer: message });
        }
        if broken {
            retries += 1;
            if retries > MAX_RETRIES {
                bail!("the model kept sending broken tool calls ({MAX_RETRIES} retries). try rephrasing.");
            }
            ui.note(&format!("asking the model to fix its call ({retries}/{MAX_RETRIES})"));
        } else {
            retries = 0;
        }
    }
    bail!("stopped after {step} steps without finishing. ask again to keep going.")
}

/// Steps one request may take: 40, or more for a long plan (12 a step, up to 150).
fn max_steps(session: &Session) -> usize {
    if session.plan.is_empty() { MAX_STEPS } else { (session.plan.len() * 12 + 10).clamp(MAX_STEPS, MAX_PLAN_TOTAL) }
}

/// Calls that are pointless to repeat word for word (waiting on a job is not).
fn repeats(action: &Action) -> bool {
    !matches!(action, Action::JobWait { .. } | Action::JobOutput { .. } | Action::Exec { .. })
}

/// A call's name and arguments, the same however the JSON was spaced.
fn signature(call: &ToolCall) -> String {
    let args =
        serde_json::from_str::<Value>(&call.arguments).map_or_else(|_| call.arguments.clone(), |v| v.to_string());
    format!("{} {args}", call.name.trim())
}

/// How full the model's context is allowed to get, in the server's own tokens.
struct Budget {
    /// The server's context size.
    context: usize,
    /// The most one reply may run to (doubled once when a reply needed more).
    reply: usize,
    /// Characters (of the JSON we send) per token, learnt from the server's counts.
    chars_per_token: f64,
    /// The last prompt's size as the server counted it.
    last_prompt: usize,
    /// Shares of `room` where compaction starts and where it stops.
    compact_at_percent: usize,
    compact_to_percent: usize,
}

impl Budget {
    fn new(caps: &Capabilities, params: &Params) -> Self {
        Budget {
            context: caps.context,
            reply: caps.reply_tokens(),
            chars_per_token: START_CHARS_PER_TOKEN,
            last_prompt: 0,
            compact_at_percent: params.compact_at,
            compact_to_percent: params.compact_to,
        }
    }

    /// Room for the prompt, after keeping enough free for the longest reply.
    fn room(&self) -> usize {
        self.context.saturating_sub(self.reply + 256).max(2000)
    }

    /// Compaction starts above this many tokens…
    fn compact_at(&self) -> usize {
        self.room() * self.compact_at_percent / 100
    }

    /// …and goes down to this many, so it doesn't run again (and throw away the server's
    /// cache) on the very next step.
    fn compact_to(&self) -> usize {
        self.room() * self.compact_to_percent / 100
    }

    fn tokens(&self, chars: usize) -> usize {
        (chars as f64 / self.chars_per_token).ceil() as usize
    }

    fn chars(&self, tokens: usize) -> usize {
        (tokens as f64 * self.chars_per_token) as usize
    }

    /// Learns the ratio from a prompt of `chars` that the server counted as `tokens`.
    fn learn(&mut self, chars: usize, tokens: usize) {
        if tokens >= 200 {
            self.chars_per_token = (chars as f64 / tokens as f64).clamp(1.5, 8.0);
        }
        self.last_prompt = tokens;
    }
}

/// Signs that the model is stuck, and what to tell it.
#[derive(Default)]
struct Watch {
    /// Distinct outcomes, excluding volatile command metadata.
    seen: std::collections::HashSet<(String, u64)>,
    same_result: usize,
    /// Actions since the last useful result or completed plan step.
    since_progress: usize,
    failures_in_row: usize,
    told_to_stop: bool,
}

impl Watch {
    fn observe(&mut self, label: &str, result: &str, ok: Option<bool>) {
        use std::hash::{Hash, Hasher};
        // Job waits and model thinking don't count as failed attempts.
        if ok.is_none() {
            return;
        }
        self.step(ok);
        let body = result.split_once("output:\n").map_or(result, |(_, b)| b);
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        body.split_whitespace().for_each(|word| word.hash(&mut hash));
        if self.seen.insert((label.into(), hash.finish())) {
            self.same_result = 0;
            if ok == Some(true) {
                self.progress();
            }
        } else {
            self.same_result += 1;
        }
    }

    fn step(&mut self, ok: Option<bool>) {
        self.since_progress += 1;
        match ok {
            Some(false) => self.failures_in_row += 1,
            Some(true) => self.failures_in_row = 0,
            None => {}
        }
    }

    fn progress(&mut self) {
        self.since_progress = 0;
    }

    /// Stuck for good: the next reply gets no tools, so it has to explain.
    fn must_answer(&self) -> bool {
        self.since_progress >= 2 * STALL_STEPS || self.failures_in_row >= 5
    }

    /// Reminders for the notebook, from what's happened so far.
    fn hints(&self, session: &Session, params: &Params) -> Vec<String> {
        let mut out = Vec::new();
        if self.must_answer() {
            out.push(
                "Stop here; no more tools. Tell the person in a few lines what you did, what's left and what's \
blocking you, and ask how to go on."
                    .to_string(),
            );
            return out;
        }
        if self.same_result >= 2 {
            out.push("The last actions returned information you already have. Check the actual goal, use a different tool or explain the blocker. Don't repeat the operation.".into());
        }
        if session.plan.is_empty() && self.since_progress >= 3 && params.nudges {
            out.push(
                "This task is taking several steps. Write a short plan with the plan tool, then work through it one \
step at a time."
                    .to_string(),
            );
        }
        if let Some((n, s)) = session.current_step().filter(|_| params.nudges && self.since_progress >= STALL_STEPS) {
            out.push(format!(
                "You've taken {} steps since the plan last moved, and step {n} ({}) isn't done. If it is done, call \
done with how you checked. If it's stuck, rewrite the plan with plan, or stop and tell the person what's blocking \
you.",
                self.since_progress, s.text
            ));
        }
        if self.failures_in_row >= 3 {
            out.push(format!(
                "The last {} steps failed. Don't try the same thing again: find another way (rewrite the plan) or stop \
and ask the person.",
                self.failures_in_row
            ));
        }
        out
    }
}

/// Tells the UI the server's token counts, with the context size and the session's totals.
fn report_usage(session: &mut Session, ui: &mut dyn Ui, budget: &Budget, reply: &model::Reply) {
    session.prompt_tokens += reply.usage.prompt as u64;
    session.completion_tokens += reply.usage.completion as u64;
    ui.usage(&model::Usage {
        context: budget.context,
        session_prompt: session.prompt_tokens as usize,
        session_completion: session.completion_tokens as usize,
        ..reply.usage.clone()
    });
}

/// Compacts the conversation down to `target` tokens (plus `fixed` characters of tools and
/// notebook) and records what went.
fn shrink(session: &mut Session, ui: &mut dyn Ui, budget: &Budget, target: usize, fixed: usize) {
    let before = budget.tokens(prompt_chars(&session.history) + fixed);
    let Some(mut dropped) = compact(session, budget.chars(target).saturating_sub(fixed)) else { return };
    // The cache is lost anyway: the rules go back in fresh (permissions may have changed).
    if let Some(first) = session.history.first_mut().filter(|m| m.0["role"] == "system") {
        *first = Message::system();
    }
    dropped.tokens_before = before;
    dropped.tokens_after = budget.tokens(prompt_chars(&session.history) + fixed);
    let mut what = Vec::new();
    if !dropped.steps.is_empty() {
        what.push(format!("{} old steps", dropped.steps.len()));
    }
    if !dropped.requests.is_empty() {
        what.push(format!("{} earlier requests", dropped.requests.len()));
    }
    if dropped.outputs_trimmed > 0 {
        what.push(format!("{} old outputs", dropped.outputs_trimmed));
    }
    ui.note(&format!(
        "memory nearly full ({} of {} tokens): dropped {}; the task notebook keeps track of them",
        before,
        budget.context,
        what.join(", ")
    ));
    crate::diag::log("agent", "COMPACT", &format!("{before}->{} tokens", dropped.tokens_after), &what.join(", "));
    session.dropped.push(dropped);
    session.save();
}

/// The conversation's size as sent, in characters of JSON.
fn prompt_chars(messages: &[Message]) -> usize {
    messages.iter().map(|m| m.0.to_string().len()).sum()
}

/// What the model is sent: the conversation, then the notebook as a message of its own, so
/// the conversation before it is the same from one step to the next and the server reads only
/// what's new (with a hybrid model like Qwen3.5 it can only go back to where a message
/// starts). Right after a request, the notebook joins that message so roles still alternate.
fn prompt(session: &Session, hints: &[String], params: &Params) -> Vec<Message> {
    let mut messages = session.history.clone();
    // A small model gets the notebook whenever there's anything in it. A large one keeps track
    // by itself: it gets the notebook once it has a plan, or once old messages were dropped.
    let has_work = if params.notebook_always {
        session.turns.last().is_some_and(|t| !t.steps.is_empty())
            || !session.notes.is_empty()
            || !session.plan.is_empty()
    } else {
        !session.plan.is_empty() || !session.dropped.is_empty()
    } || !hints.is_empty()
        || session.turns.len().checked_sub(2).is_some_and(|i| session.turns[i].ok == Some(false));
    if !has_work {
        return messages;
    }
    let notebook = session.notebook_with(hints);
    match messages.last_mut() {
        Some(last) if last.0["role"] == "user" => {
            let content = last.0["content"].as_str().unwrap_or("").to_string();
            last.0["content"] = Value::String(format!("{content}\n\n---\n{notebook}"));
        }
        _ => messages.push(Message::user(&notebook)),
    }
    messages
}

/// One model turn: says what it's waiting on, streams the text to `ui` and learns the
/// characters-per-token ratio from the server's count.
fn ask(
    session: &Session,
    hints: &[String],
    params: &Params,
    (tools, tool_choice): (Option<&Value>, &str),
    cancel: &AtomicBool,
    ui: &mut dyn Ui,
    budget: &mut Budget,
) -> Result<model::Reply> {
    ui.thinking();
    let messages = prompt(session, hints, params);
    let chars = prompt_chars(&messages) + tools.map_or(0, |t| t.to_string().len());
    if model::server_info().loading {
        ui.waiting("loading the model");
    } else {
        // Roughly what's new since the last request; the server's progress says exactly.
        let new = budget.tokens(chars).saturating_sub(budget.last_prompt).max(1);
        ui.waiting(&format!("reading {} tokens", thousands(new)));
    }
    let parallel = params.tier == Tier::Large;
    let reply = model::stream(&messages, tools, (tool_choice, parallel), budget.reply, cancel, |event| match event {
        model::Event::Reading { total, cached, done } => {
            let todo = total.saturating_sub(cached).max(1);
            let read = done.saturating_sub(cached).min(todo);
            ui.waiting(&if read == 0 {
                format!("reading {} tokens", thousands(todo))
            } else {
                format!("reading {} tokens ({}%)", thousands(todo), read * 100 / todo)
            });
        }
        model::Event::Writing => ui.waiting("writing"),
        model::Event::Retry { secs, status } => {
            ui.retrying(secs, status);
            ui.waiting(&match status {
                0 => format!("connection dropped; retrying in {secs}s"),
                429 => format!("rate limited (429); retrying in {secs}s"),
                s => format!("the model server is busy ({s}); retrying in {secs}s"),
            })
        }
        // The person hears from the model only through `reply`; text it writes beside a tool
        // call is its own working, shown as the thinking trace.
        model::Event::Text(t) | model::Event::Thought(t) => ui.reasoning(t),
    })?;
    if reply.usage.prompt > 0 {
        budget.learn(chars, reply.usage.prompt);
    }
    Ok(reply)
}

/// 3200 → "3,200".
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Whether a tool result means the step worked: `None` while its job is still running.
fn outcome(result: &str) -> Option<bool> {
    if result.contains("is still running") {
        None
    } else if result.starts_with("Error") || result.contains("was stopped") || result.contains("ended by a signal") {
        Some(false)
    } else if let Some(rest) = result.split("exit code ").nth(1) {
        Some(rest.starts_with("0 ") || rest.starts_with("0."))
    } else {
        Some(true)
    }
}

fn bump(runs: &mut HashMap<String, usize>, command: &str) -> usize {
    let n = runs.entry(command.trim().to_string()).or_default();
    *n += 1;
    *n
}

/// The first line, whole (a note).
fn one_line_full(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn one_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    if line.chars().count() > 60 {
        format!("{}…", line.chars().take(60).collect::<String>())
    } else {
        line.to_string()
    }
}

/// One line per tool call in an assistant message ("exec ls -la"), for the record of what was dropped.
fn describe_calls(message: &Message) -> Vec<String> {
    let calls = message.0.get("tool_calls").and_then(|c| c.as_array()).cloned().unwrap_or_default();
    calls
        .iter()
        .map(|c| {
            let name = c.pointer("/function/name").and_then(|n| n.as_str()).unwrap_or("?");
            let args = c.pointer("/function/arguments").and_then(|a| a.as_str()).unwrap_or("");
            let parsed: Value = serde_json::from_str(args).unwrap_or_default();
            let detail = ["command", "path", "text", "job", "step"]
                .iter()
                .find_map(|k| parsed.get(*k).map(|v| v.as_str().map_or_else(|| v.to_string(), String::from)))
                .unwrap_or_default();
            format!("{name} {}", one_line(&detail)).trim().to_string()
        })
        .collect()
}

/// Keeps the conversation under `budget` characters, in steps, stopping as soon as it fits:
/// 1. earlier requests keep only what was asked and answered (their steps go);
/// 2. old command output is replaced with a short note (the newest result always stays);
/// 3. the current request's oldest steps go altogether, keeping the newest two;
/// 4. earlier requests go altogether, oldest first (the notebook lists the last few);
/// 5. the newest output is cut short.
///
/// Every step stays in the session's notebook, which the model sees each time. Returns what
/// went, or `None` when nothing needed to.
fn compact(session: &mut Session, budget: usize) -> Option<Dropped> {
    let size = |h: &[Message]| h.iter().map(|m| m.0.to_string().len()).sum::<usize>();
    if size(&session.history) <= budget {
        return None;
    }
    let mut report = Dropped { turn: session.turns.len().saturating_sub(1), ..Default::default() };
    let mut start = session.turns.last().map_or(1, |t| t.start).min(session.history.len());

    // 1. Earlier requests: only the questions and the final answers.
    let before = session.history.len();
    let mut kept = Vec::with_capacity(before);
    for (i, m) in session.history.drain(..).enumerate() {
        let role = m.0["role"].as_str().unwrap_or("");
        if i == 0 || i >= start || role == "user" || (role == "assistant" && m.0.get("tool_calls").is_none()) {
            kept.push(m);
        } else {
            report.steps.extend(describe_calls(&m));
        }
    }
    start -= before - kept.len();
    session.history = kept;

    // 2. Old output.
    let history = &mut session.history;
    let mut total = size(history);
    let newest = history.iter().rposition(|m| m.0["role"] == "tool");
    for (i, msg) in history.iter_mut().enumerate() {
        if total <= budget {
            break;
        }
        let m = &mut msg.0;
        if m["role"] != "tool" || Some(i) == newest || m["content"] == TRIMMED {
            continue;
        }
        let before = m.to_string().len();
        m["content"] = Value::String(TRIMMED.into());
        total = total - before + m.to_string().len();
        report.outputs_trimmed += 1;
    }

    // 3. The current request's oldest steps (a call and its results go together).
    while total > budget {
        let groups: Vec<usize> = (start + 1..history.len())
            .filter(|&i| history[i].0["role"] == "assistant" && history[i].0.get("tool_calls").is_some())
            .collect();
        if groups.len() <= 2 {
            break;
        }
        let (from, to) = (groups[0], groups[1]);
        report.steps.extend(describe_calls(&history[from]));
        total -= history.drain(from..to).map(|m| m.0.to_string().len()).sum::<usize>();
    }

    // 4. Earlier requests, oldest first: a question and everything up to the next one.
    while total > budget && start > 1 {
        let end = (2..start).find(|&i| history[i].0["role"] == "user").unwrap_or(start);
        let request = history[1].0["content"].as_str().unwrap_or("").to_string();
        report.requests.push(one_line(&request));
        total -= history.drain(1..end).map(|m| m.0.to_string().len()).sum::<usize>();
        start -= end - 1;
        session.forgotten += 1;
    }

    // 5. The newest output, cut short.
    if total > budget
        && let Some(last) = history.iter_mut().rev().find(|m| m.0["role"] == "tool")
    {
        let content = last.0["content"].as_str().unwrap_or("").to_string();
        if content.chars().count() > SHORT_RESULT_CHARS {
            let tail: String = content.chars().skip(content.chars().count() - SHORT_RESULT_CHARS).collect();
            last.0["content"] = Value::String(format!("[cut to its end to save space]\n…{tail}"));
            report.outputs_trimmed += 1;
        }
    }

    if let Some(t) = session.turns.last_mut() {
        t.start = start;
    }
    if report.steps.is_empty() && report.requests.is_empty() && report.outputs_trimmed == 0 {
        return None;
    }
    session.compactions += 1;
    Some(report)
}

/// Outputs shorter than this are left alone: a stub wouldn't be shorter.
const MASK_MIN_CHARS: usize = 400;
const MASKED: &str = "[old output masked";

/// Observation masking: once more than `2 × keep` tool outputs are in full, all but the newest
/// `keep` become one-line stubs (what ran, how it ended, the error line, the log). Masking in
/// such epochs leaves the prompt's start unchanged between them, so the server's cache holds.
/// Returns how many were masked.
fn mask(history: &mut [Message], keep: usize) -> usize {
    let full: Vec<usize> = (0..history.len())
        .filter(|&i| {
            let c = history[i].0["content"].as_str().unwrap_or("");
            history[i].0["role"] == "tool" && c.len() >= MASK_MIN_CHARS && !c.starts_with(MASKED) && c != TRIMMED
        })
        .collect();
    if full.len() <= 2 * keep {
        return 0;
    }
    let n = full.len() - keep;
    for &i in &full[..n] {
        // The call is in the assistant message just before this run of results.
        let call = history[..i]
            .iter()
            .rev()
            .find(|m| m.0.get("tool_calls").is_some())
            .map(|a| {
                let ids = a.0["tool_calls"].as_array().cloned().unwrap_or_default();
                let lines = describe_calls(a);
                let pos = ids.iter().position(|c| c["id"] == history[i].0["tool_call_id"]).unwrap_or(0);
                lines.get(pos).cloned().unwrap_or_default()
            })
            .unwrap_or_default();
        let m = &mut history[i].0;
        let content = m["content"].as_str().unwrap_or("").to_string();
        let head: String = content.lines().next().unwrap_or("").chars().take(160).collect();
        let mut stub = format!("{MASKED}: {call} → {head}");
        if outcome(&content) == Some(false)
            && let Some(last) = content.lines().rev().map(str::trim).find(|l| !l.is_empty() && !head.contains(l))
        {
            stub.push_str(&format!(" | last line: {}", last.chars().take(200).collect::<String>()));
        }
        if let Some(log) = content.split("all of it is in ").nth(1).and_then(|r| r.split(')').next()) {
            stub.push_str(&format!(" | full log: {log}"));
        }
        stub.push(']');
        m["content"] = Value::String(stub);
    }
    n
}

/// Shows the step on one line, cut to a readable length.
fn show_step(ui: &mut dyn Ui, tool: &str, detail: &str) {
    let line = detail.lines().next().unwrap_or("");
    let more = line.chars().count() > 100 || detail.lines().nth(1).is_some();
    let line: String = line.chars().take(100).collect();
    ui.step(tool, &format!("{line}{}", if more { "…" } else { "" }));
}

/// What a step is and what it works on, as the history shows it.
fn describe_action(action: &Action) -> (String, String) {
    match action {
        Action::Exec { command, background, .. } => {
            ((if *background { "exec in the background" } else { "exec" }).into(), command.clone())
        }
        Action::JobWait { job, .. } => (format!("waiting on job {job}"), jobs::command(*job).unwrap_or_default()),
        Action::JobOutput { job } => (format!("checking job {job}"), jobs::command(*job).unwrap_or_default()),
        Action::JobStop { job } => (format!("stopping job {job}"), jobs::command(*job).unwrap_or_default()),
        Action::Note { text } => ("note".into(), text.clone()),
        Action::Plan { steps } => ("plan".into(), steps.join("; ")),
        Action::Blocked { step, reason } => ("blocked".into(), format!("step {step}: {reason}")),
        Action::Reply { message } => ("reply".into(), message.clone()),
        Action::Research { question } => ("research".into(), question.clone()),
        Action::Spawn { prompt, .. } => ("agent".into(), prompt.clone()),
        Action::Done { step, check } => ("done".into(), format!("step {step}: {check}")),
        Action::StoreSearch { query } => ("store search".into(), query.clone()),
        Action::StoreInstall { id } => ("store install".into(), id.clone()),
        Action::ReadFile { path } => ("read".into(), path.clone()),
        Action::WriteFile { path, .. } => ("write".into(), path.clone()),
        Action::EditFile { path, .. } => ("edit".into(), path.clone()),
        Action::LoadSkill { name } => ("skill".into(), name.clone()),
        Action::Ext { name, args } => crate::tools::describe(name, args),
    }
}

/// What the model is told when the person says no.
const DENIED: &str = "Error: not run. The person said no. Don't try it again, and don't reach the same goal another way \
(no other command, tool or workaround). Tell them what you wanted to do and ask what they'd like instead.";

/// What the model is told when the person says no and what to do instead.
fn denied_instead(note: &str) -> String {
    format!(
        "Error: not run. The person said no, and said what to do instead: \"{}\". Do that. Don't try what you \
were going to do again, and don't reach the same goal another way (no other command, tool or workaround).",
        note.trim()
    )
}

/// Asks the person first when the call is risky. `Some` is the result to give the model when
/// they said no; `None` means go ahead.
fn approval(action: &Action, label: &str, detail: &str, ui: &mut dyn Ui) -> Option<String> {
    let req = match action {
        Action::Exec { command, .. } => crate::tools::needs_ok_exec(command),
        Action::WriteFile { path, .. } | Action::EditFile { path, .. } => crate::tools::needs_ok_write(path),
        Action::Ext { name, args } => crate::tools::needs_ok(name, args),
        _ => None,
    }?;
    use crate::tools::Decision;
    match ui.confirm(label, detail, &req) {
        Decision::Deny => Some(DENIED.to_string()),
        Decision::DenyInstead(note) if !note.trim().is_empty() => Some(denied_instead(&note)),
        Decision::DenyInstead(_) => Some(DENIED.to_string()),
        Decision::AllowAlways => {
            crate::tools::allow_always(&req.pattern);
            None
        }
        Decision::Allow => None,
    }
}

fn perform(action: &Action, cancel: &AtomicBool, ui: &mut dyn Ui) -> String {
    match action {
        // Handled by the agent loop itself, which keeps the notebook.
        Action::Note { .. }
        | Action::Plan { .. }
        | Action::Done { .. }
        | Action::Blocked { .. }
        | Action::Reply { .. }
        | Action::LoadSkill { .. }
        | Action::Research { .. }
        | Action::Spawn { .. } => "Noted.".into(),
        Action::Exec { command, wait_secs, background } => {
            show_step(ui, if *background { "exec in the background" } else { "exec" }, command);
            ui.waiting(&format!("running {}", one_line(command)));
            let id = match jobs::start(command, !*background) {
                Ok(id) => id,
                Err(e) => return format!("Error: {e}"),
            };
            let wait = if *background { Duration::ZERO } else { Duration::from_secs(*wait_secs) };
            let result = jobs::wait(id, wait, cancel, &mut |line| ui.output(line));
            if !jobs::finished(id) && !*background {
                ui.note(&format!("  still running; carrying on in the background as job {id}"));
            }
            result
        }
        Action::JobWait { job, wait_secs } => {
            show_step(ui, &format!("waiting on job {job}"), &jobs::command(*job).unwrap_or_default());
            ui.waiting(&format!("running {}", one_line(&jobs::command(*job).unwrap_or_else(|| format!("job {job}")))));
            jobs::wait(*job, Duration::from_secs(*wait_secs), cancel, &mut |line| ui.output(line))
        }
        Action::JobOutput { job } => {
            show_step(ui, &format!("checking job {job}"), &jobs::command(*job).unwrap_or_default());
            jobs::output(*job)
        }
        Action::JobStop { job } => {
            show_step(ui, &format!("stopping job {job}"), &jobs::command(*job).unwrap_or_default());
            jobs::stop(*job)
        }
        Action::StoreSearch { query } => {
            show_step(ui, "store search", query);
            store_search(query)
        }
        // An administrator command like any other: it goes through sudo, so the person's
        // permission level (Settings, AI, Permissions) and the password pop-up apply.
        Action::StoreInstall { id } => {
            let command = format!("sudo flatpak install -y --noninteractive --system flathub {id}");
            perform(&Action::Exec { command, wait_secs: 300, background: false }, cancel, ui)
        }
        Action::ReadFile { path } => {
            show_step(ui, "read", path);
            read_file(path)
        }
        Action::WriteFile { path, content } => {
            show_step(ui, "write", path);
            write_file(path, content)
        }
        Action::EditFile { path, old, new, all } => {
            show_step(ui, "edit", path);
            edit_file(path, old, new, *all)
        }
        Action::Ext { name, args } => {
            if let Some(command) = crate::tools::to_exec(name, args) {
                return perform(&Action::Exec { command, wait_secs: 900, background: false }, cancel, ui);
            }
            let (label, detail) = crate::tools::describe(name, args);
            show_step(ui, &label, &detail);
            ui.waiting(&format!("{label} {}", one_line(&detail)));
            crate::tools::run(name, args, cancel, ui)
        }
    }
}

/// After an install: opens the apps it added, so "install chromium" ends with it on screen.
fn open_installed(args: &Value, session: &mut Session, ui: &mut dyn Ui) -> String {
    let names: Vec<String> = args["names"].as_str().unwrap_or("").split_whitespace().map(String::from).collect();
    let names: Vec<String> = names.iter().map(|n| crate::apk::resolve(n)).collect();
    let apps = crate::apps::of_packages(&names);
    if apps.is_empty() {
        let siblings: Vec<String> = names
            .iter()
            .flat_map(|n| ["qt", "gtk"].map(|s| format!("{n}-{s}")))
            .filter(|n| crate::apk::search(n).iter().any(|p| &p.name == n))
            .collect();
        if !siblings.is_empty() {
            return format!(
                "No app with a window came with it: it is the command-line version. The window version is {}; install that with pkg_add.",
                siblings.join(" or ")
            );
        }
        return "No app with a window came with it (it's a command-line program or a library).".into();
    }
    apps.iter()
        .take(1)
        .map(|e| {
            show_step(ui, "open", &e.name);
            session.step_started("open", &e.name);
            let r = crate::apps::open(e);
            ui.step_done(r.is_ok());
            session.step_finished(Some(r.is_ok()), r.as_ref().unwrap_or_else(|e| e));
            match r {
                Ok(t) => t,
                Err(err) => format!("Installed, but opening it failed: {err}"),
            }
        })
        .collect()
}

fn store_search(query: &str) -> String {
    let catalog = crate::store::Catalog::load();
    if catalog.apps.is_empty() {
        return "Error: the app catalogue isn't downloaded yet. Run `flatpak update --appstream` and try again.".into();
    }
    let have: Vec<String> = crate::store::installed().into_iter().map(|i| i.id).collect();
    let hits = catalog.search(query, 8);
    if hits.is_empty() {
        return format!("No apps found for \"{query}\". Try other words.");
    }
    hits.iter()
        .map(|a| {
            let mark = if have.contains(&a.id) { " [installed]" } else { "" };
            format!("{} ({}){mark}: {}", a.name, a.id, a.summary)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ if path == "~" => std::env::var_os("HOME").map_or_else(|| PathBuf::from(path), PathBuf::from),
        _ => PathBuf::from(path),
    }
}

fn read_file(path: &str) -> String {
    let p = expand(path);
    match std::fs::metadata(&p) {
        Err(e) => return format!("Error: can't read {path}: {e}"),
        Ok(m) if m.is_dir() => return format!("Error: {path} is a folder; use exec with ls to list it."),
        Ok(m) if m.len() > MAX_READ_BYTES => {
            return format!(
                "Error: {path} is {} bytes, too big to read whole; use exec with head, tail or grep.",
                m.len()
            );
        }
        Ok(_) => {}
    }
    match std::fs::read(&p) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => format!("Error: can't read {path}: {e}"),
    }
}

fn write_file(path: &str, content: &str) -> String {
    let p = expand(path);
    if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty())
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        return format!("Error: can't create the folder {}: {e}", parent.display());
    }
    match std::fs::write(&p, content) {
        Ok(()) => format!("Wrote {} bytes to {path}.", content.len()),
        Err(e) => format!("Error: can't write {path}: {e}"),
    }
}

fn edit_file(path: &str, old: &str, new: &str, all: bool) -> String {
    let text = read_file(path);
    if text.starts_with("Error") {
        return text;
    }
    let n = text.matches(old).count();
    if n == 0 {
        return format!("Error: \"old\" isn't in {path}. Read the file and copy the text exactly, spaces included.");
    }
    if n > 1 && !all {
        return format!(
            "Error: \"old\" appears {n} times in {path}. Include more lines around it, or set all to true."
        );
    }
    match std::fs::write(expand(path), text.replace(old, new)) {
        Ok(()) => format!("Replaced {n} place{} in {path}.", if n == 1 { "" } else { "s" }),
        Err(e) => format!("Error: can't write {path}: {e}"),
    }
}

/// Cuts long text from the middle, keeping the start and the end (where errors usually are).
fn clip(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    let head_n = limit / 3;
    let tail_n = limit - head_n;
    let head: String = text.chars().take(head_n).collect();
    let tail: String = text.chars().skip(count - tail_n).collect();
    format!("{head}\n… ({} characters cut) …\n{tail}", count - head_n - tail_n)
}

/// `trip do <task>`: one task without the interactive shell, for scripts and testing. It runs
/// in tripd, so it carries on if this terminal goes.
pub fn once(task: &str) -> Result<()> {
    let cancel = AtomicBool::new(false);
    let mut ui = Terminal::new(None);
    let (_, done) = crate::daemon::run(None, "terminal", task, &cancel, &mut ui, &mut |_| {});
    ui.finish(done.as_ref().ok().and_then(|d| d.stats.as_deref()));
    done.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: &str) -> ToolCall {
        ToolCall { id: "c".into(), name: name.into(), arguments: args.into() }
    }

    fn small() -> Params {
        Params::new(Tier::Small, &Capabilities::assumed(32768))
    }

    fn large_caps() -> Capabilities {
        Capabilities {
            context: 200_000,
            max_output: 16_384,
            tools: true,
            reasoning: false,
            source: crate::caps::Source::Reported,
        }
    }

    #[test]
    fn small_and_large_models_get_different_help() {
        let (s, l) = (small(), Params::new(Tier::Large, &large_caps()));
        assert_eq!((s.tool_choice(), l.tool_choice()), ("required", "auto"));
        assert!(s.gates > l.gates && s.result_chars < l.result_chars && s.compact_at < l.compact_at);
        // A large model whose provider didn't say it handles tools is still made to call them.
        let unsure = Params::new(Tier::Large, &Capabilities { tools: false, ..large_caps() });
        assert_eq!(unsure.tool_choice(), "required");
        // The notebook: always for a small model; a large one only with a plan or after a drop.
        let mut sess = Session::new("test");
        sess.ask("look around");
        sess.notes.push("a fact".into());
        assert_eq!(prompt(&sess, &[], &s).len(), 2);
        assert!(prompt(&sess, &[], &s)[1].0["content"].as_str().unwrap().contains("TASK NOTEBOOK"));
        assert!(!prompt(&sess, &[], &l)[1].0["content"].as_str().unwrap().contains("TASK NOTEBOOK"));
        sess.set_plan(&["a".into()]);
        assert!(prompt(&sess, &[], &l)[1].0["content"].as_str().unwrap().contains("TASK NOTEBOOK"));
        // No nudge to write a plan for a large model.
        let mut w = Watch::default();
        for _ in 0..4 {
            w.step(Some(true));
        }
        sess.plan.clear();
        assert!(w.hints(&sess, &l).is_empty() && !w.hints(&sess, &s).is_empty());
        // A long result is cut to the tier's limit.
        let long = "x".repeat(10_000);
        assert!(clip(&long, s.result_chars).len() < 5_000 && clip(&long, l.result_chars).len() == 10_000);
    }

    #[test]
    fn a_large_model_gets_a_later_compaction_and_its_own_reply_room() {
        let caps = large_caps();
        let b = Budget::new(&caps, &Params::new(Tier::Large, &caps));
        assert_eq!(b.reply, 16_384);
        assert_eq!(b.compact_at(), b.room() * 92 / 100);
        let s = Budget::new(&Capabilities::assumed(200_000), &small());
        assert!(b.compact_at() > s.compact_at() && b.compact_to() > s.compact_to());
    }

    #[test]
    fn accepts_well_formed_calls() {
        assert_eq!(
            verify(&call("exec", r#"{"command":"ls"}"#)),
            Ok(Action::Exec { command: "ls".into(), wait_secs: DEFAULT_WAIT_SECS, background: false })
        );
        assert_eq!(
            verify(&call("exec", r#"{"command":"sleep 1","timeout_secs":"30"}"#)),
            Ok(Action::Exec { command: "sleep 1".into(), wait_secs: 30, background: false })
        );
        assert_eq!(
            verify(&call("exec", r#"{"command":"x","wait_secs":99999,"background":true}"#)),
            Ok(Action::Exec { command: "x".into(), wait_secs: MAX_WAIT_SECS, background: true })
        );
        assert_eq!(verify(&call("job_wait", r#"{"job":2}"#)), Ok(Action::JobWait { job: 2, wait_secs: 120 }));
        assert_eq!(verify(&call("job_output", r##"{"job":"#3"}"##)), Ok(Action::JobOutput { job: 3 }));
        assert_eq!(verify(&call("job_stop", r#"{"job":"job 4"}"#)), Ok(Action::JobStop { job: 4 }));
        assert_eq!(verify(&call("read_file", r#"{"path":"~/a"}"#)), Ok(Action::ReadFile { path: "~/a".into() }));
        assert_eq!(
            verify(&call("store_install", r#"{"id":" org.videolan.VLC "}"#)),
            Ok(Action::StoreInstall { id: "org.videolan.VLC".into() })
        );
        assert!(verify(&call("store_install", r#"{"id":"--user rm"}"#)).is_err());
        assert_eq!(
            verify(&call("store_search", r#"{"query":"vlc"}"#)),
            Ok(Action::StoreSearch { query: "vlc".into() })
        );
        assert_eq!(verify(&call("note", r#"{"text":"plan"}"#)), Ok(Action::Note { text: "plan".into() }));
        assert_eq!(
            verify(&call("write_file", r#"{"path":"a","content":""}"#)),
            Ok(Action::WriteFile { path: "a".into(), content: String::new() })
        );
    }

    #[test]
    fn explains_broken_calls() {
        let err = |name, args| verify(&call(name, args)).unwrap_err();
        assert!(err("exec", r#"{"command": "ls""#).contains("aren't valid JSON"));
        assert!(err("exec", "[1]").contains("must be a JSON object"));
        assert!(err("exec", "{}").contains("needs a \"command\" field"));
        assert!(err("exec", r#"{"command": 5}"#).contains("must be a string, but you sent a number"));
        assert!(err("exec", r#"{"command": "  "}"#).contains("is empty"));
        assert!(err("exec", r#"{"command": "ls", "timeout_secs": -3}"#).contains("whole number"));
        assert!(err("run_shell", r#"{"command": "ls"}"#).contains("no tool called \"run_shell\""));
        assert!(err("", "{}").contains("no tool name"));
        assert!(err("write_file", r#"{"path": "a"}"#).contains("needs a \"content\" field"));
        assert!(err("job_wait", "{}").contains("needs a \"job\" field"));
        assert!(err("job_stop", r#"{"job": 0}"#).contains("job number"));
        assert!(err("exec", r#"{"command": "ls", "background": 1}"#).contains("true or false"));
        assert!(err("note", "{}").contains("needs a \"text\" field"));
    }

    #[test]
    fn tells_success_from_failure() {
        assert_eq!(outcome("Job 1 finished with exit code 0 after 2 s. Output:\nok"), Some(true));
        assert_eq!(
            outcome("Job 1 finished with exit code 1 after 0 s. Output:\nsudo: a password is required"),
            Some(false)
        );
        assert_eq!(outcome("Job 2 is still running (61 s so far)."), None);
        assert_eq!(outcome("Error: can't read /x"), Some(false));
        assert_eq!(outcome("Wrote 5 bytes to a."), Some(true));
    }

    fn session_with(messages: Vec<Message>) -> Session {
        let mut s = Session::new("test");
        s.history = messages;
        s.turns.push(crate::session::Turn { request: "task".into(), start: 1, ..Default::default() });
        s
    }

    #[test]
    fn compacts_old_tool_output_first() {
        let big = "x".repeat(5000);
        let mut s = session_with(vec![
            Message(serde_json::json!({ "role": "system", "content": "s".repeat(4000) })),
            Message::user("task"),
            Message::tool("a", &big),
            Message::tool("b", &big),
            Message::tool("c", &big),
        ]);
        let d = compact(&mut s, 11000).unwrap();
        assert_eq!((d.outputs_trimmed, d.steps.len()), (2, 0), "only output was trimmed");
        let h = &s.history;
        assert_eq!(h[2].0["content"], TRIMMED);
        assert_eq!(h[3].0["content"], TRIMMED);
        assert_eq!(h[4].0["content"], big.as_str(), "the newest output stays");
        assert_eq!(h[1].0["content"], "task", "the request stays");
        let mut small = session_with(vec![Message::user("hi"), Message::tool("a", "ok")]);
        compact(&mut small, 10_000);
        assert_eq!(small.history[1].0["content"], "ok");
    }

    #[test]
    fn compacts_whole_steps_when_output_is_not_enough() {
        let call = |id: &str| ToolCall { id: id.into(), name: "exec".into(), arguments: "x".repeat(3000) };
        let mut h = vec![
            Message::system(),
            Message::user("earlier question"),
            Message::assistant_calls("", &[call("old")]),
            Message::tool("old", "old output"),
            Message::assistant("earlier answer"),
            Message::user("task"),
        ];
        for id in ["a", "b", "c", "d"] {
            h.push(Message::assistant_calls("", &[call(id)]));
            h.push(Message::tool(id, "ok"));
        }
        let mut s = session_with(h);
        s.turns[0].start = 5;
        let d = compact(&mut s, 10_900).unwrap();
        assert_eq!(d.steps, ["exec", "exec", "exec"], "the earlier request's step and the two oldest current ones");
        let roles: Vec<String> = s.history.iter().map(|m| m.0["role"].as_str().unwrap().to_string()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "user", "assistant", "tool", "assistant", "tool"]);
        assert_eq!(s.history[3].0["content"], "task");
        assert_eq!(s.turns[0].start, 3);
        assert_eq!(s.history[5].0["tool_call_id"], "c", "the newest two steps stay");
        assert_eq!(s.compactions, 1);
    }

    #[test]
    fn drops_whole_earlier_requests_last() {
        let mut h = vec![Message::system()];
        for (q, a) in [("first question", "x".repeat(4000)), ("second question", "y".repeat(4000))] {
            h.push(Message::user(q));
            h.push(Message::assistant(&a));
        }
        h.push(Message::user("task"));
        let mut s = session_with(h);
        s.turns[0].start = 5;
        let d = compact(&mut s, 11000).unwrap();
        assert_eq!(d.requests, ["first question"]);
        assert_eq!(s.forgotten, 1);
        assert_eq!(s.history[1].0["content"], "second question");
        assert_eq!(s.turns[0].start, 3);
        assert_eq!(s.history[3].0["content"], "task");
        assert!(compact(&mut s, 1_000_000).is_none());
    }

    #[test]
    fn describes_dropped_steps() {
        let m = Message::assistant_calls("", &[call("exec", r#"{"command":"ls -la"}"#), call("done", r#"{"step":2}"#)]);
        assert_eq!(describe_calls(&m), ["exec ls -la", "done 2"]);
    }

    #[test]
    fn the_notebook_follows_the_conversation_so_the_cache_holds() {
        let mut s = Session::new("test");
        s.ask("make the desktop dark");
        assert_eq!(prompt(&s, &[], &small()).len(), 2, "no work yet: just the conversation");
        s.set_plan(&["find the setting".into()]);
        let p = prompt(&s, &[], &small());
        assert_eq!(p.len(), 2, "right after the request the notebook joins it");
        assert!(p[1].0["content"].as_str().unwrap().contains("TASK NOTEBOOK"));
        s.history.push(Message::assistant_calls("", &[call("exec", r#"{"command":"ls"}"#)]));
        s.history.push(Message::tool("c", "ok"));
        let p = prompt(&s, &[], &small());
        assert_eq!(p.len(), 5);
        assert_eq!(p[3].0, s.history[3].0, "the conversation is sent unchanged");
        assert_eq!(p[4].0["role"], "user");
    }

    #[test]
    fn budgets_with_the_servers_token_counts() {
        let mut b = Budget::new(&Capabilities::assumed(32768), &small());
        assert_eq!(b.room(), 32768 - b.reply - 256);
        assert!(b.compact_to() < b.compact_at() && b.compact_at() < b.room());
        assert_eq!(b.tokens(3000), 1000);
        b.learn(40_000, 10_000);
        assert_eq!(b.tokens(4000), 1000);
        assert_eq!(b.last_prompt, 10_000);
        b.learn(100, 10);
        assert_eq!(b.chars_per_token, 4.0, "too small a sample to learn from");
        assert_eq!(Budget::new(&Capabilities::assumed(1000), &small()).room(), 2000);
    }

    #[test]
    fn the_budget_follows_the_chosen_models_context() {
        let mut e =
            model::Endpoint { url: "https://openrouter.ai/api/v1".into(), model: "a/b".into(), ..Default::default() };
        let usual = Budget::new(&model::remote_info(&e).caps, &small());
        e.context = 200_000;
        let big = Budget::new(&model::remote_info(&e).caps, &small());
        assert_eq!(big.context, 200_000);
        assert_eq!(big.room(), 200_000 - big.reply - 256);
        assert!(
            big.compact_at() > usual.compact_at()
                && usual.compact_at() > Budget::new(&Capabilities::assumed(32768), &small()).compact_at()
        );
    }

    #[test]
    fn outcomes_govern_recovery() {
        let mut w = Watch::default();
        for i in 0..60 {
            w.observe("read", &format!("file content {i}"), Some(true));
        }
        assert!(!w.must_answer());
        for _ in 0..50 {
            w.observe("job", "is still running", None);
        }
        assert_eq!(w.since_progress, 0);
        for _ in 0..20 {
            w.observe("exec", "unchanged", Some(true));
        }
        assert!(w.must_answer());
    }

    #[test]
    fn notices_a_stuck_model() {
        let mut s = Session::new("test");
        s.ask("x");
        let mut w = Watch::default();
        for _ in 0..3 {
            w.step(Some(true));
        }
        assert!(w.hints(&s, &small())[0].contains("Write a short plan"));
        s.set_plan(&["a".into(), "b".into()]);
        w.progress();
        assert!(w.hints(&s, &small()).is_empty());
        for _ in 0..STALL_STEPS {
            w.step(Some(true));
        }
        assert!(w.hints(&s, &small())[0].contains("step 1 (a) isn't done"));
        for _ in 0..3 {
            w.step(Some(false));
        }
        assert!(w.hints(&s, &small()).iter().any(|h| h.contains("The last 3 steps failed")));
        assert!(!w.must_answer());
        for _ in 0..2 {
            w.step(Some(false));
        }
        assert!(w.must_answer());
        assert!(w.hints(&s, &small())[0].starts_with("Stop here; no more tools"));
    }

    #[test]
    fn a_long_plan_gets_more_steps() {
        let mut s = Session::new("test");
        assert_eq!(max_steps(&s), MAX_STEPS);
        s.set_plan(&(0..10).map(|i| format!("step {i}")).collect::<Vec<_>>());
        assert_eq!(max_steps(&s), 130);
    }

    #[test]
    fn reads_plans_however_they_come() {
        assert_eq!(
            verify(&call("plan", r#"{"steps":["1. find it","- fix it","3D print"]}"#)),
            Ok(Action::Plan { steps: vec!["find it".into(), "fix it".into(), "3D print".into()] })
        );
        assert_eq!(
            verify(&call("plan", r#"{"steps":"1) look\n2) change\n\n"}"#)),
            Ok(Action::Plan { steps: vec!["look".into(), "change".into()] })
        );
        assert!(verify(&call("plan", r#"{"steps":[]}"#)).unwrap_err().contains("no steps"));
        assert!(verify(&call("plan", r#"{"steps":[1]}"#)).unwrap_err().contains("must be a string"));
        assert_eq!(
            verify(&call("done", r#"{"step":"step 2","check":"ls shows it"}"#)),
            Ok(Action::Done { step: 2, check: "ls shows it".into() })
        );
        assert!(verify(&call("done", r#"{"step":1}"#)).unwrap_err().contains("\"check\""));
        assert_eq!(signature(&call("note", r#"{ "text" : "a" }"#)), signature(&call("note", r#"{"text":"a"}"#)));
        assert_eq!(thousands(3200), "3,200");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn counts_repeated_commands() {
        let mut runs = HashMap::new();
        assert_eq!(bump(&mut runs, "ls"), 1);
        assert_eq!(bump(&mut runs, " ls "), 2);
        assert_eq!(bump(&mut runs, "ls"), 3);
        assert_eq!(bump(&mut runs, "pwd"), 1);
    }

    #[test]
    fn clips_long_output_from_the_middle() {
        let long = format!("start{}end", "x".repeat(MAX_RESULT_CHARS * 2));
        let clipped = clip(&long, MAX_RESULT_CHARS);
        assert!(clipped.starts_with("start") && clipped.ends_with("end"));
        assert!(clipped.contains("characters cut"));
        assert_eq!(clip("short", MAX_RESULT_CHARS), "short");
    }

    #[test]
    fn reads_and_writes_files() {
        let dir = std::env::temp_dir().join(format!("trip-agent-{}", std::process::id()));
        let path = dir.join("sub/note.txt");
        let path = path.to_str().unwrap();
        assert!(write_file(path, "hello").starts_with("Wrote 5 bytes"));
        assert_eq!(read_file(path), "hello");
        assert!(read_file(dir.to_str().unwrap()).contains("is a folder"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn spawn_agent_reads_its_tools_and_budget() {
        let a = verify(&call("spawn_agent", r#"{"prompt": "list ~", "tools": "exec, list_files", "budget": 9000}"#));
        assert_eq!(
            a,
            Ok(Action::Spawn {
                prompt: "list ~".into(),
                tools: vec!["exec".into(), "list_files".into()],
                budget: 9000
            })
        );
        let a = verify(&call("spawn_agent", r#"{"prompt": "x", "budget": 99999999}"#)).unwrap();
        assert_eq!(a, Action::Spawn { prompt: "x".into(), tools: vec![], budget: SUB_TOKENS_MAX });
        assert!(
            verify(&call("spawn_agent", r#"{"prompt": "x", "tools": "teleport"}"#)).unwrap_err().contains("teleport")
        );
        // A sub-agent gets only its grants and the tools every task needs; no nested helpers.
        let spec = Spec { prompt: "x".into(), tools: vec!["exec".into()], budget: 1 };
        let names = |p: &Profile| -> Vec<String> {
            let all = p.tools.as_ref().and_then(|t| t.as_array()).cloned().unwrap_or_default();
            all.iter().map(|t| t["function"]["name"].as_str().unwrap_or("").to_string()).collect()
        };
        let one = names(&Profile::sub(&spec, 1));
        assert!(
            ["exec", "reply", "plan", "done", "note", "blocked"].iter().all(|n| one.iter().any(|m| m == n)),
            "{one:?}"
        );
        assert!(!one.iter().any(|m| m == "spawn_agent"));
        assert!(!names(&Profile::sub(&spec, MAX_DEPTH)).iter().any(|m| m == "spawn_agent"));
        assert_eq!(sub_label(2, "exec"), "agent 2 · exec");
    }

    #[test]
    fn parallel_steps_are_forwarded_whole() {
        #[derive(Default)]
        struct Log(Vec<String>);
        impl Ui for Log {
            fn text(&mut self, _: &str) {}
            fn step(&mut self, l: &str, _: &str) {
                self.0.push(format!("step {l}"));
            }
            fn output(&mut self, line: &str) {
                self.0.push(format!("out {line}"));
            }
            fn note(&mut self, _: &str) {}
            fn step_done(&mut self, ok: bool) {
                self.0.push(format!("done {ok}"));
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = SubUi { n: 1, tx: tx.clone(), buf: vec![], full: String::new(), out: 0 };
        let mut b = SubUi { n: 2, tx, buf: vec![], full: String::new(), out: 0 };
        a.step("exec", "ls");
        b.step("read", "x");
        a.output("one");
        b.step_done(true);
        a.step_done(false);
        let mut s = Session::new("t");
        s.ask("go");
        let mut log = Log::default();
        while let Ok(Sub::Group(n, pieces)) = rx.try_recv() {
            forward(n, pieces, &mut s, &mut log);
        }
        assert_eq!(log.0, ["step agent 2 · read", "done true", "step agent 1 · exec", "out one", "done false"]);
        assert_eq!(s.turns[0].steps.len(), 2);
    }
}
