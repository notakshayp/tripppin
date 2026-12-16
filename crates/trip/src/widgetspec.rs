//! Native widgets (`widget.json` v3, `kind: "declarative"`): data sources, bindings and a UI tree
//! of a closed set of nodes that the desktop draws itself in the Industrial look. This module is
//! the format: parsing, checks (with errors written for the AI that sent the spec) and binding.
//! Running the sources is `widgetsrc`; drawing is in `tripppin-desktop`.
//!
//! ```json
//! {"sources": [{"name": "cpu", "cmd": "awk '{print $1}' /proc/loadavg", "every_secs": 5}],
//!  "ui": {"type": "col", "children": [
//!    {"type": "metric", "label": "LOAD", "value": "$cpu"},
//!    {"type": "bar", "value": "$cpu", "max": 4}]}}
//! ```

use crate::webwidget::{MIN_EVERY_SECS, Permissions, check_command};
use serde_json::{Map, Value};

pub const MAX_SOURCES: usize = 8;
pub const MAX_NODES: usize = 150;
pub const MAX_DEPTH: usize = 8;
pub const MAX_STATE: usize = 16;
pub const MAX_UI_BYTES: usize = 40_000;
/// Names that mean something in a binding and so cannot name a source.
const RESERVED: [&str; 3] = ["state", "item", "index"];

// ---- sources -----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// A shell command that prints data (it must pass the widget command checks).
    Cmd(String),
    /// A GET of an http(s) address on a host in `permissions.net`.
    Fetch(String),
    /// Built into the host: `time` (no process is started).
    Builtin(Builtin),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Time,
    Trippers,
    Cpu,
    Battery,
    Memory,
    Disk,
}

/// How a source's text becomes data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Format {
    /// JSON when it parses as an object or array, else the trimmed text.
    #[default]
    Auto,
    Text,
    /// An array of the non-empty lines.
    Lines,
    Json,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub name: String,
    pub how: How,
    /// Dotted path into the JSON the source produced (`current.temp`, `items.0.name`).
    pub path: Option<String>,
    pub format: Format,
    /// Run again this often; `None` means once at start and on `refresh` actions.
    pub every_secs: Option<u64>,
}

fn valid_name(n: &str) -> bool {
    let mut c = n.chars();
    n.len() <= 24
        && c.next().is_some_and(|f| f.is_ascii_lowercase())
        && c.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn parse_source(v: &Value, at: &str, net: &[String]) -> Result<Source, String> {
    let o = v.as_object().ok_or_else(|| {
        format!("{at} must be an object like {{\"name\": \"cpu\", \"cmd\": \"...\", \"every_secs\": 5}}")
    })?;
    only_keys(o, &["name", "cmd", "fetch", "builtin", "path", "format", "every_secs"], at, "a source")?;
    let name = o.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    if !valid_name(&name) || RESERVED.contains(&name.as_str()) {
        return Err(format!(
            "{at}.name \"{name}\" must be lower case letters, digits or _ (starting with a letter, up to 24) and not one of {}.",
            RESERVED.join(", ")
        ));
    }
    let at = format!("source \"{name}\"");
    let kinds = ["cmd", "fetch", "builtin"].iter().filter(|k| o.contains_key(**k)).count();
    if kinds != 1 {
        return Err(format!("{at} needs exactly one of \"cmd\", \"fetch\" or \"builtin\"."));
    }
    let how = if let Some(c) = o.get("cmd") {
        let c = c.as_str().ok_or_else(|| format!("{at}.cmd must be a string."))?.trim();
        check_command(c).map_err(|e| format!("{at}: {e}"))?;
        How::Cmd(c.to_string())
    } else if let Some(u) = o.get("fetch") {
        let u = u.as_str().ok_or_else(|| format!("{at}.fetch must be a string."))?.trim();
        let host = url_host(u).ok_or_else(|| {
            format!("{at}.fetch \"{u}\" must be a full http(s) address like \"https://wttr.in/?format=3\".")
        })?;
        if !net.iter().any(|d| host == *d || host.ends_with(&format!(".{d}"))) {
            return Err(format!(
                "{at} fetches {host}, which is not in permissions.net. Add \"{host}\" to \"permissions\": {{\"net\": [\"{host}\"]}}."
            ));
        }
        How::Fetch(u.to_string())
    } else {
        match o["builtin"].as_str() {
            Some("time") => How::Builtin(Builtin::Time),
            Some("trippers") => How::Builtin(Builtin::Trippers),
            Some("cpu") => How::Builtin(Builtin::Cpu),
            Some("battery") => How::Builtin(Builtin::Battery),
            Some("memory") => How::Builtin(Builtin::Memory),
            Some("disk") => How::Builtin(Builtin::Disk),
            _ => {
                return Err(format!("{at}.builtin must be time, trippers, cpu, battery, memory or disk."));
            }
        }
    };
    let format = match o.get("format").and_then(Value::as_str) {
        None | Some("auto") => Format::Auto,
        Some("text") => Format::Text,
        Some("lines") => Format::Lines,
        Some("json") => Format::Json,
        Some(f) => return Err(format!("{at}.format \"{f}\" must be auto, text, lines or json.")),
    };
    let path = match o.get("path") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) if !p.trim().is_empty() => Some(p.trim().to_string()),
        Some(_) => return Err(format!("{at}.path must be a dotted path like \"current.temp_C\".")),
    };
    if path.is_some() && matches!(how, How::Builtin(_)) {
        return Err(format!("{at}: \"path\" does not apply to a builtin source; bind $name.field instead."));
    }
    let min = if matches!(how, How::Builtin(_)) { 1 } else { MIN_EVERY_SECS };
    let every_secs = match o.get("every_secs") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| format!("{at}.every_secs is a whole number of seconds."))?.max(min)),
    };
    Ok(Source { name, how, path, format, every_secs })
}

fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?.to_lowercase();
    (host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then_some(host)
}

// ---- bindings ----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Lit(String),
    Ref(Vec<String>),
}

/// A string with `$source.field` references in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Tmpl(Vec<Part>);

/// What bindings read: the sources' data, the widget's state and the current list item.
pub struct Scope<'a> {
    pub data: &'a Map<String, Value>,
    pub state: &'a Map<String, Value>,
    pub item: Option<(&'a Value, usize)>,
}

impl Tmpl {
    pub fn lit(s: &str) -> Tmpl {
        Tmpl(vec![Part::Lit(s.to_string())])
    }

    /// `$name.a.0.b` (letters, digits and _ in each step), `${name.a}` to be explicit, `$$` for a
    /// dollar sign. A dot ends the reference unless a name follows.
    pub fn parse(s: &str) -> Tmpl {
        let cs: Vec<char> = s.chars().collect();
        let mut parts = Vec::new();
        let mut lit = String::new();
        let mut i = 0;
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        while i < cs.len() {
            if cs[i] != '$' {
                lit.push(cs[i]);
                i += 1;
                continue;
            }
            if cs.get(i + 1) == Some(&'$') {
                lit.push('$');
                i += 2;
                continue;
            }
            let (path, next) = if cs.get(i + 1) == Some(&'{') {
                match cs[i + 2..].iter().position(|&c| c == '}') {
                    Some(end) => (cs[i + 2..i + 2 + end].iter().collect::<String>(), i + 3 + end),
                    None => {
                        lit.push('$');
                        i += 1;
                        continue;
                    }
                }
            } else {
                let mut j = i + 1;
                while j < cs.len() && (word(cs[j]) || (cs[j] == '.' && cs.get(j + 1).is_some_and(|&c| word(c)))) {
                    j += 1;
                }
                (cs[i + 1..j].iter().collect::<String>(), j)
            };
            if path.is_empty() {
                lit.push('$');
                i += 1;
                continue;
            }
            if !lit.is_empty() {
                parts.push(Part::Lit(std::mem::take(&mut lit)));
            }
            parts.push(Part::Ref(path.split('.').map(str::to_string).collect()));
            i = next;
        }
        if !lit.is_empty() {
            parts.push(Part::Lit(lit));
        }
        Tmpl(parts)
    }

    /// The names the template reads from (`cpu` in `$cpu.load`).
    pub fn roots(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|p| match p {
            Part::Ref(path) => Some(path[0].as_str()),
            _ => None,
        })
    }

    pub fn is_const(&self) -> bool {
        self.0.iter().all(|p| matches!(p, Part::Lit(_)))
    }

    /// A lone reference keeps its type (a number, an array); anything else is text.
    pub fn eval(&self, sc: &Scope) -> Value {
        match self.0.as_slice() {
            [Part::Ref(path)] => lookup(sc, path),
            _ => Value::String(self.text(sc)),
        }
    }

    pub fn text(&self, sc: &Scope) -> String {
        let mut out = String::new();
        for p in &self.0 {
            match p {
                Part::Lit(s) => out.push_str(s),
                Part::Ref(path) => out.push_str(&show(&lookup(sc, path))),
            }
        }
        out
    }
}

fn lookup(sc: &Scope, path: &[String]) -> Value {
    let root = match path[0].as_str() {
        "state" => match path.get(1) {
            Some(k) => return dig(sc.state.get(k), &path[2..]),
            None => return Value::Null,
        },
        "item" => sc.item.map(|(v, _)| v.clone()),
        "index" => sc.item.map(|(_, i)| Value::from(i)),
        name => sc.data.get(name).cloned(),
    };
    dig(root.as_ref(), &path[1..])
}

fn dig(v: Option<&Value>, path: &[String]) -> Value {
    let mut cur = v;
    for step in path {
        cur = match cur {
            Some(Value::Object(o)) => o.get(step),
            Some(Value::Array(a)) => step.parse::<usize>().ok().and_then(|i| a.get(i)),
            _ => None,
        };
    }
    cur.cloned().unwrap_or(Value::Null)
}

/// The value at a dotted path (`a.b.0.c`), used to pick a field out of a source's JSON.
pub fn at_path(v: &Value, path: &str) -> Option<Value> {
    let steps: Vec<String> = path.split('.').filter(|s| !s.is_empty()).map(str::to_string).collect();
    let mut cur = v;
    for step in &steps {
        cur = match cur {
            Value::Object(o) => o.get(step)?,
            Value::Array(a) => a.get(step.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur.clone())
}

/// A value as text: whole numbers without a decimal point, others to one decimal, nothing as `--`.
pub fn show(v: &Value) -> String {
    match v {
        Value::Null => "--".into(),
        Value::String(s) => s.clone(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 => format!("{}", f as i64),
            Some(f) => format!("{:.1}", f).trim_end_matches(".0").to_string(),
            None => n.to_string(),
        },
        Value::Bool(b) => b.to_string(),
        Value::Array(a) => a.iter().map(show).collect::<Vec<_>>().join(", "),
        Value::Object(_) => v.to_string(),
    }
}

/// A number from a number or from text that holds one (`"42"`, `"42%"`).
pub fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let t: String = s.trim().chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-')).collect();
            t.parse().ok()
        }
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

/// An array of numbers from an array, or from text split on spaces, commas and newlines.
pub fn nums(v: &Value) -> Vec<f64> {
    match v {
        Value::Array(a) => a.iter().filter_map(num).collect(),
        Value::String(s) => s.split(|c: char| c.is_whitespace() || c == ',').filter_map(|t| t.parse().ok()).collect(),
        _ => Vec::new(),
    }
}

// ---- the tree ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Small,
    Body,
    Big,
    Huge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Text,
    Muted,
    Dim,
    Signal,
    Ok,
    Warn,
    Bad,
}

impl Tone {
    pub fn parse(s: &str) -> Option<Tone> {
        Some(match s.trim().to_lowercase().as_str() {
            "text" | "" => Tone::Text,
            "muted" => Tone::Muted,
            "dim" => Tone::Dim,
            "signal" | "accent" => Tone::Signal,
            "ok" | "good" => Tone::Ok,
            "warn" => Tone::Warn,
            "bad" | "error" => Tone::Bad,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    pub children: Vec<Node>,
    pub gap: u16,
    pub align: Align,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Share of the free space along the parent's axis (0 = just its own size).
    pub grow: u16,
    pub body: Body,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Col(Stack),
    Row(Stack),
    Label { text: Tmpl, size: Size, tone: Tmpl, mono: bool },
    Metric { label: Tmpl, value: Tmpl, unit: Option<Tmpl>, tone: Tmpl },
    Badge { text: Tmpl, tone: Tmpl },
    Bar { label: Option<Tmpl>, value: Tmpl, max: f64, warn: f64, bad: f64 },
    Cells { value: Tmpl, max: f64, count: usize },
    Spark { values: Tmpl, height: u16, max: Option<f64> },
    LineChart { values: Tmpl, height: u16, unit: Option<Tmpl> },
    List { items: Tmpl, template: Box<Node>, max: usize },
    Button { text: Tmpl, on_press: Action },
    Input { bind: String, placeholder: Option<String>, on_submit: Option<Action> },
    Select { bind: String, options: Vec<String>, on_change: Option<Action> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Re-read one source (or all).
    Refresh(Option<String>),
    /// Run a declared command, then maybe re-read a source.
    Run {
        command: String,
        refresh: Option<String>,
    },
    /// Open an address in the browser or an app by name.
    Open(Tmpl),
    SetState {
        key: String,
        value: Tmpl,
    },
}

/// A whole declarative widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Declarative {
    pub sources: Vec<Source>,
    pub state: Map<String, Value>,
    pub ui: Node,
}

struct Ctx<'a> {
    sources: Vec<&'a str>,
    commands: Vec<String>,
    state_keys: Vec<String>,
    count: usize,
}

impl Ctx<'_> {
    fn check_refs(&self, t: &Tmpl, at: &str, in_list: bool) -> Result<(), String> {
        for r in t.roots() {
            let ok = self.sources.contains(&r) || r == "state" || (in_list && (r == "item" || r == "index"));
            if !ok {
                let hint = if matches!(r, "item" | "index") {
                    " ($item and $index only work inside a list's \"template\")".to_string()
                } else {
                    String::new()
                };
                return Err(format!(
                    "{at}: ${r} is not a declared source{hint}. Sources: [{}]. Declare it in \"sources\" or fix the name.",
                    self.sources.join(", ")
                ));
            }
        }
        Ok(())
    }
}

fn only_keys(o: &Map<String, Value>, allowed: &[&str], at: &str, what: &str) -> Result<(), String> {
    for k in o.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("{at}: {what} has no property \"{k}\". Its properties: {}.", allowed.join(", ")));
        }
    }
    Ok(())
}

fn tmpl(
    o: &Map<String, Value>,
    key: &str,
    at: &str,
    cx: &Ctx,
    in_list: bool,
    needed: bool,
) -> Result<Option<Tmpl>, String> {
    let t = match o.get(key) {
        None | Some(Value::Null) if !needed => return Ok(None),
        None | Some(Value::Null) => return Err(format!("{at} needs \"{key}\".")),
        Some(Value::String(s)) => Tmpl::parse(s),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => Tmpl::lit(&show(v)),
        Some(_) => return Err(format!("{at}.{key} must be a string (it may contain $source.field).")),
    };
    cx.check_refs(&t, &format!("{at}.{key}"), in_list)?;
    Ok(Some(t))
}

fn number(o: &Map<String, Value>, key: &str, at: &str, default: f64, lo: f64, hi: f64) -> Result<f64, String> {
    match o.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|n| (lo..=hi).contains(n))
            .ok_or_else(|| format!("{at}.{key} must be a number from {lo} to {hi}.")),
    }
}

fn name_of(o: &Map<String, Value>, key: &str, at: &str, cx: &Ctx) -> Result<String, String> {
    let k = o.get(key).and_then(Value::as_str).unwrap_or("");
    if !valid_name(k) {
        return Err(format!("{at}.{key} must be a state name (lower case letters, digits, _)."));
    }
    if !cx.state_keys.iter().any(|s| s == k) {
        return Err(format!(
            "{at}.{key} \"{k}\" is not in the widget's \"state\". Declare it, e.g. \"state\": {{\"{k}\": \"\"}}."
        ));
    }
    Ok(k.to_string())
}

fn parse_action(v: &Value, at: &str, cx: &Ctx, in_list: bool) -> Result<Action, String> {
    let shape = "an action like {\"do\": \"refresh\", \"source\": \"x\"}, {\"do\": \"run\", \"command\": \"name\"}, \
{\"do\": \"open\", \"target\": \"https://...\"} or {\"do\": \"set_state\", \"key\": \"k\", \"value\": \"v\"}";
    let short;
    let o = match v {
        Value::Object(o) => o,
        Value::String(s) if s == "refresh" => {
            short = Map::from_iter([("do".to_string(), Value::from("refresh"))]);
            &short
        }
        _ => return Err(format!("{at} must be {shape}.")),
    };
    let src = |key: &str| -> Result<Option<String>, String> {
        match o.get(key).and_then(Value::as_str) {
            None => Ok(None),
            Some(s) if cx.sources.contains(&s) => Ok(Some(s.to_string())),
            Some(s) => Err(format!("{at}.{key} \"{s}\" is not a source. Sources: [{}].", cx.sources.join(", "))),
        }
    };
    match o.get("do").and_then(Value::as_str).unwrap_or("") {
        "refresh" => {
            only_keys(o, &["do", "source"], at, "a refresh action")?;
            Ok(Action::Refresh(src("source")?))
        }
        "run" => {
            only_keys(o, &["do", "command", "refresh"], at, "a run action")?;
            let command = o.get("command").and_then(Value::as_str).unwrap_or("").to_string();
            if !cx.commands.contains(&command) {
                return Err(format!(
                    "{at}.command \"{command}\" is not a declared command. Declare it in permissions.commands (or use the name of a cmd source). Declared: [{}].",
                    cx.commands.join(", ")
                ));
            }
            Ok(Action::Run { command, refresh: src("refresh")? })
        }
        "open" => {
            only_keys(o, &["do", "target"], at, "an open action")?;
            let t = tmpl(o, "target", at, cx, in_list, true)?.unwrap_or_else(|| Tmpl::lit(""));
            Ok(Action::Open(t))
        }
        "set_state" => {
            only_keys(o, &["do", "key", "value"], at, "a set_state action")?;
            let key = name_of(o, "key", at, cx)?;
            let value = tmpl(o, "value", at, cx, in_list, true)?.unwrap_or_else(|| Tmpl::lit(""));
            Ok(Action::SetState { key, value })
        }
        other => Err(format!("{at}.do \"{other}\" is not an action; use {shape}.")),
    }
}

const COMMON: [&str; 2] = ["type", "grow"];

fn parse_node(v: &Value, at: &str, depth: usize, cx: &mut Ctx, in_list: bool) -> Result<Node, String> {
    cx.count += 1;
    if cx.count > MAX_NODES {
        return Err(format!("the ui has more than {MAX_NODES} nodes; make it smaller."));
    }
    if depth > MAX_DEPTH {
        return Err(format!("{at} is nested deeper than {MAX_DEPTH} levels; flatten the ui."));
    }
    let o = v
        .as_object()
        .ok_or_else(|| format!("{at} must be an object like {{\"type\": \"label\", \"text\": \"hi\"}}."))?;
    let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
    let props: &[&str] = match ty {
        "col" | "row" => &["children", "gap", "align"],
        "label" => &["text", "size", "tone", "mono"],
        "metric" => &["label", "value", "unit", "tone"],
        "badge" => &["text", "tone"],
        "bar" => &["label", "value", "max", "warn", "bad"],
        "cells" => &["value", "max", "count"],
        "spark" => &["values", "height", "max"],
        "line_chart" => &["values", "height", "unit"],
        "list" => &["items", "template", "max"],
        "button" => &["text", "on_press"],
        "input" => &["bind", "placeholder", "on_submit"],
        "select" => &["bind", "options", "on_change"],
        _ => {
            return Err(format!(
                "{at}.type \"{ty}\" is not a node. Use col, row, label, metric, badge, bar, cells, spark, line_chart, list, button, input or select."
            ));
        }
    };
    let all: Vec<&str> = COMMON.iter().chain(props.iter()).copied().collect();
    only_keys(o, &all, at, &format!("a {ty} node"))?;
    let at = format!("{at}({ty})");
    let grow = number(o, "grow", &at, 0.0, 0.0, 10.0)? as u16;
    let t = |key: &str, needed: bool, cx: &Ctx| tmpl(o, key, &at, cx, in_list, needed);
    let tone = |cx: &Ctx| -> Result<Tmpl, String> {
        let t = tmpl(o, "tone", &at, cx, in_list, false)?.unwrap_or_else(|| Tmpl::lit("text"));
        if t.is_const() && Tone::parse(&t.text(&Scope { data: &Map::new(), state: &Map::new(), item: None })).is_none()
        {
            return Err(format!("{at}.tone must be text, muted, dim, signal, ok, warn or bad."));
        }
        Ok(t)
    };
    let body = match ty {
        "col" | "row" => {
            let kids = o
                .get("children")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("{at} needs \"children\": [nodes]."))?;
            let mut children = Vec::new();
            for (i, k) in kids.iter().enumerate() {
                children.push(parse_node(k, &format!("{at}.children[{i}]"), depth + 1, cx, in_list)?);
            }
            let gap = number(o, "gap", &at, 8.0, 0.0, 60.0)? as u16;
            let align = match o.get("align").and_then(Value::as_str) {
                None | Some("start") => Align::Start,
                Some("center") => Align::Center,
                Some("end") => Align::End,
                Some(a) => return Err(format!("{at}.align \"{a}\" must be start, center or end.")),
            };
            let s = Stack { children, gap, align };
            if ty == "col" { Body::Col(s) } else { Body::Row(s) }
        }
        "label" => {
            let size = match o.get("size").and_then(Value::as_str) {
                None | Some("body") => Size::Body,
                Some("small") => Size::Small,
                Some("big") => Size::Big,
                Some("huge") => Size::Huge,
                Some(s) => return Err(format!("{at}.size \"{s}\" must be small, body, big or huge.")),
            };
            Body::Label {
                text: t("text", true, cx)?.unwrap_or_else(|| Tmpl::lit("")),
                size,
                tone: tone(cx)?,
                mono: o.get("mono").and_then(Value::as_bool).unwrap_or(false),
            }
        }
        "metric" => Body::Metric {
            label: t("label", true, cx)?.unwrap_or_else(|| Tmpl::lit("")),
            value: t("value", true, cx)?.unwrap_or_else(|| Tmpl::lit("")),
            unit: t("unit", false, cx)?,
            tone: tone(cx)?,
        },
        "badge" => Body::Badge { text: t("text", true, cx)?.unwrap_or_else(|| Tmpl::lit("")), tone: tone(cx)? },
        "bar" => {
            let max = number(o, "max", &at, 100.0, 0.001, 1e9)?;
            Body::Bar {
                label: t("label", false, cx)?,
                value: t("value", true, cx)?.unwrap_or_else(|| Tmpl::lit("0")),
                max,
                warn: number(o, "warn", &at, 75.0, 0.0, 1e9)? / 100.0,
                bad: number(o, "bad", &at, 90.0, 0.0, 1e9)? / 100.0,
            }
        }
        "cells" => Body::Cells {
            value: t("value", true, cx)?.unwrap_or_else(|| Tmpl::lit("0")),
            max: number(o, "max", &at, 100.0, 0.001, 1e9)?,
            count: number(o, "count", &at, 20.0, 2.0, 60.0)? as usize,
        },
        "spark" => Body::Spark {
            values: t("values", true, cx)?.unwrap_or_else(|| Tmpl::lit("")),
            height: number(o, "height", &at, 48.0, 16.0, 400.0)? as u16,
            max: if o.contains_key("max") { Some(number(o, "max", &at, 100.0, 0.001, 1e9)?) } else { None },
        },
        "line_chart" => Body::LineChart {
            values: t("values", true, cx)?.unwrap_or_else(|| Tmpl::lit("")),
            height: number(o, "height", &at, 96.0, 32.0, 600.0)? as u16,
            unit: t("unit", false, cx)?,
        },
        "list" => {
            let items = t("items", true, cx)?.unwrap_or_else(|| Tmpl::lit(""));
            let tpl = o.get("template").ok_or_else(|| {
                format!("{at} needs a \"template\" node drawn for each item (use $item or $item.field inside it).")
            })?;
            let template = Box::new(parse_node(tpl, &format!("{at}.template"), depth + 1, cx, true)?);
            Body::List { items, template, max: number(o, "max", &at, 8.0, 1.0, 50.0)? as usize }
        }
        "button" => {
            let act = o.get("on_press").ok_or_else(|| format!("{at} needs \"on_press\": an action."))?;
            Body::Button {
                text: t("text", true, cx)?.unwrap_or_else(|| Tmpl::lit("")),
                on_press: parse_action(act, &format!("{at}.on_press"), cx, in_list)?,
            }
        }
        "input" => Body::Input {
            bind: name_of(o, "bind", &at, cx)?,
            placeholder: o.get("placeholder").and_then(Value::as_str).map(str::to_string),
            on_submit: o
                .get("on_submit")
                .map(|a| parse_action(a, &format!("{at}.on_submit"), cx, in_list))
                .transpose()?,
        },
        _ => {
            let options: Vec<String> = o
                .get("options")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            if options.is_empty() || options.len() > 24 {
                return Err(format!("{at}.options must be a list of 1 to 24 strings."));
            }
            Body::Select {
                bind: name_of(o, "bind", &at, cx)?,
                options,
                on_change: o
                    .get("on_change")
                    .map(|a| parse_action(a, &format!("{at}.on_change"), cx, in_list))
                    .transpose()?,
            }
        }
    };
    Ok(Node { grow, body })
}

impl Declarative {
    /// Parses `sources`, `state` and `ui` of a widget and checks them against `perms`.
    /// Errors say which property is wrong and how to fix it.
    pub fn parse(
        sources: Option<&Value>,
        state: Option<&Value>,
        ui: Option<&Value>,
        perms: &Permissions,
    ) -> Result<Declarative, String> {
        let ui = match ui {
            Some(Value::String(s)) => &serde_json::from_str::<Value>(s)
                .map_err(|_| "\"ui\" must be a JSON object (a node tree), not text.".to_string())?,
            Some(v) if v.is_object() => v,
            _ => return Err("\"ui\" is missing. It is the root node, e.g. {\"type\": \"col\", \"children\": [{\"type\": \"label\", \"text\": \"hello\"}]}.".into()),
        };
        if ui.to_string().len() > MAX_UI_BYTES {
            return Err(format!("\"ui\" is over {MAX_UI_BYTES} bytes; make the widget simpler."));
        }
        let (srcs, st) = parse_data(sources, state, perms)?;
        let ui = parse_tree(ui, &srcs, &st, perms)?;
        Ok(Declarative { sources: srcs, state: st, ui })
    }
}

/// Parses a ui tree against a widget's sources, state and commands.
pub fn parse_tree(
    ui: &Value,
    sources: &[Source],
    state: &Map<String, Value>,
    perms: &Permissions,
) -> Result<Node, String> {
    let mut cx = Ctx {
        sources: sources.iter().map(|s| s.name.as_str()).collect(),
        commands: commands_of(sources, perms),
        state_keys: state.keys().cloned().collect(),
        count: 0,
    };
    parse_node(ui, "ui", 0, &mut cx, false)
}

// ---- canvas (script widgets) --------------------------------------------------------------

pub const MAX_DRAWS: usize = 600;

/// One thing to draw. Colours are `#rrggbb`, `#rrggbbaa` or a theme name (text, muted, dim, signal,
/// ok, warn, bad, line, panel, raised, inset).
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect { x: f32, y: f32, w: f32, h: f32, r: f32 },
    Circle { x: f32, y: f32, r: f32 },
    Line { x1: f32, y1: f32, x2: f32, y2: f32 },
    Path { points: Vec<(f32, f32)>, close: bool },
    Text { x: f32, y: f32, text: String, size: f32, align: Align },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    pub shape: Shape,
    pub fill: Option<String>,
    pub stroke: Option<String>,
    pub width: f32,
    /// A name the script hears about in `update(state, {type: "click", id, x, y})`.
    pub click: Option<String>,
    pub hover: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    pub w: f32,
    pub h: f32,
    pub draws: Vec<Draw>,
}

fn valid_color(c: &str) -> bool {
    let named = ["text", "muted", "dim", "signal", "ok", "warn", "bad", "line", "panel", "raised", "inset", "spark"];
    named.contains(&c)
        || (c.starts_with('#') && matches!(c.len(), 7 | 9) && c[1..].chars().all(|h| h.is_ascii_hexdigit()))
}

/// Parses `{w, h, cmds: [{op: "rect", x, y, w, h, fill}, ...]}`.
pub fn parse_canvas(v: &Value) -> Result<Canvas, String> {
    let o = v.as_object().ok_or("canvas must be {\"w\": 300, \"h\": 160, \"cmds\": [...]}.")?;
    let f = |o: &Map<String, Value>, k: &str, at: &str| -> Result<f32, String> {
        o.get(k).and_then(Value::as_f64).map(|n| n as f32).ok_or_else(|| format!("{at} needs a number \"{k}\"."))
    };
    let w = f(o, "w", "canvas")?.clamp(16.0, 2000.0);
    let h = f(o, "h", "canvas")?.clamp(16.0, 2000.0);
    let cmds = o.get("cmds").and_then(Value::as_array).ok_or("canvas needs \"cmds\": a list of drawing commands.")?;
    if cmds.len() > MAX_DRAWS {
        return Err(format!("canvas has {} commands; at most {MAX_DRAWS}.", cmds.len()));
    }
    let mut draws = Vec::new();
    for (i, c) in cmds.iter().enumerate() {
        let at = format!("canvas.cmds[{i}]");
        let c = c.as_object().ok_or_else(|| format!("{at} must be an object like {{\"op\": \"rect\", ...}}."))?;
        let op = c.get("op").and_then(Value::as_str).unwrap_or("");
        let shape = match op {
            "rect" => Shape::Rect {
                x: f(c, "x", &at)?,
                y: f(c, "y", &at)?,
                w: f(c, "w", &at)?,
                h: f(c, "h", &at)?,
                r: c.get("r").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            },
            "circle" => Shape::Circle { x: f(c, "x", &at)?, y: f(c, "y", &at)?, r: f(c, "r", &at)? },
            "line" => {
                Shape::Line { x1: f(c, "x1", &at)?, y1: f(c, "y1", &at)?, x2: f(c, "x2", &at)?, y2: f(c, "y2", &at)? }
            }
            "path" => {
                let pts = c
                    .get("points")
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("{at} needs \"points\": [[x, y], ...]."))?;
                let points = pts
                    .iter()
                    .map(|p| Some((p.get(0)?.as_f64()? as f32, p.get(1)?.as_f64()? as f32)))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| format!("{at}.points must be pairs of numbers [x, y]."))?;
                Shape::Path { points, close: c.get("close").and_then(Value::as_bool).unwrap_or(false) }
            }
            "text" => Shape::Text {
                x: f(c, "x", &at)?,
                y: f(c, "y", &at)?,
                text: crate::widgetspec::show(c.get("text").unwrap_or(&Value::Null)),
                size: c.get("size").and_then(Value::as_f64).unwrap_or(14.0).clamp(6.0, 200.0) as f32,
                align: match c.get("align").and_then(Value::as_str) {
                    Some("center") => Align::Center,
                    Some("end") => Align::End,
                    _ => Align::Start,
                },
            },
            other => return Err(format!("{at}.op \"{other}\" must be rect, circle, line, path or text.")),
        };
        let color = |k: &str| -> Result<Option<String>, String> {
            match c.get(k).and_then(Value::as_str) {
                None => Ok(None),
                Some(s) if valid_color(s) => Ok(Some(s.to_string())),
                Some(s) => Err(format!(
                    "{at}.{k} \"{s}\" must be #rrggbb or a name: text, muted, dim, signal, ok, warn, bad, line, panel, raised, inset."
                )),
            }
        };
        let text_default = matches!(shape, Shape::Text { .. });
        let fill = color("fill")?.or_else(|| text_default.then(|| "text".to_string()));
        let name = |k: &str| c.get(k).and_then(Value::as_str).map(|s| s.chars().take(32).collect::<String>());
        draws.push(Draw {
            shape,
            fill,
            stroke: color("stroke")?,
            width: c.get("width").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.5, 40.0) as f32,
            click: name("click"),
            hover: name("hover"),
        });
    }
    Ok(Canvas { w, h, draws })
}

/// What a script's `render` gave back.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Tree(Node),
    Canvas(Canvas),
}

pub fn parse_out(
    v: &Value,
    sources: &[Source],
    state: &Map<String, Value>,
    perms: &Permissions,
) -> Result<Out, String> {
    if let Some(c) = v.get("canvas") {
        return parse_canvas(c).map(Out::Canvas);
    }
    if v.get("type").is_some() {
        return parse_tree(v, sources, state, perms).map(Out::Tree);
    }
    Err("render must return a ui node like {\"type\": \"col\", ...} or {\"canvas\": {\"w\": 300, \"h\": 160, \"cmds\": [...]}}.".into())
}

/// `sources` and `state`, shared by declarative and script widgets.
pub fn parse_data(
    sources: Option<&Value>,
    state: Option<&Value>,
    perms: &Permissions,
) -> Result<(Vec<Source>, Map<String, Value>), String> {
    let list = match sources {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Array(a)) => a,
            _ => return Err("\"sources\" must be a list of {name, cmd|fetch|builtin, every_secs}.".into()),
        },
        Some(_) => return Err("\"sources\" must be a list of {name, cmd|fetch|builtin, every_secs}.".into()),
    };
    if list.len() > MAX_SOURCES {
        return Err(format!("at most {MAX_SOURCES} sources."));
    }
    let mut out: Vec<Source> = Vec::new();
    for (i, s) in list.iter().enumerate() {
        let src = parse_source(s, &format!("sources[{i}]"), &perms.net)?;
        if out.iter().any(|o| o.name == src.name) {
            return Err(format!("two sources are named \"{}\".", src.name));
        }
        out.push(src);
    }
    let st = match state {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(o)) => o.clone(),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(o)) => o,
            _ => return Err("\"state\" must be an object of initial values, e.g. {\"tab\": \"a\"}.".into()),
        },
        Some(_) => return Err("\"state\" must be an object of initial values, e.g. {\"tab\": \"a\"}.".into()),
    };
    if st.len() > MAX_STATE || st.keys().any(|k| !valid_name(k)) {
        return Err(format!("\"state\" has at most {MAX_STATE} keys, each lower case letters, digits or _."));
    }
    Ok((out, st))
}

/// The commands a widget may run: the declared ones and the names of its cmd sources.
pub fn commands_of(sources: &[Source], perms: &Permissions) -> Vec<String> {
    perms
        .commands
        .iter()
        .map(|c| c.name.clone())
        .chain(sources.iter().filter(|s| matches!(s.how, How::Cmd(_))).map(|s| s.name.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn perms() -> Permissions {
        Permissions::default()
    }

    fn parse(ui: Value, sources: Value) -> Result<Declarative, String> {
        Declarative::parse(Some(&sources), Some(&json!({"tab": "a"})), Some(&ui), &perms())
    }

    fn cpu() -> Value {
        json!([{"name": "cpu", "cmd": "echo 5", "every_secs": 1}])
    }

    #[test]
    fn parses_a_small_widget() {
        let d = parse(
            json!({"type": "col", "children": [
                {"type": "metric", "label": "CPU", "value": "$cpu", "unit": "%"},
                {"type": "bar", "value": "$cpu"},
                {"type": "button", "text": "go", "on_press": {"do": "refresh", "source": "cpu"}}]}),
            cpu(),
        )
        .unwrap();
        // every_secs is held to the minimum.
        assert_eq!(d.sources[0].every_secs, Some(MIN_EVERY_SECS));
        let Body::Col(s) = &d.ui.body else { panic!() };
        assert_eq!(s.children.len(), 3);
    }

    #[test]
    fn errors_name_the_problem() {
        let e = parse(json!({"type": "label", "txt": "x"}), cpu()).unwrap_err();
        assert!(e.contains("no property \"txt\"") && e.contains("text"), "{e}");
        let e = parse(json!({"type": "gauge"}), cpu()).unwrap_err();
        assert!(e.contains("not a node") && e.contains("line_chart"), "{e}");
        let e = parse(json!({"type": "label", "text": "$cpux.load"}), cpu()).unwrap_err();
        assert!(e.contains("$cpux") && e.contains("cpu"), "{e}");
        let e = parse(json!({"type": "label", "text": "$item"}), cpu()).unwrap_err();
        assert!(e.contains("template"), "{e}");
        let e = parse(json!({"type": "button", "text": "x", "on_press": {"do": "run", "command": "nope"}}), cpu())
            .unwrap_err();
        assert!(e.contains("permissions.commands"), "{e}");
        let e = parse(json!({"type": "input", "bind": "zzz"}), cpu()).unwrap_err();
        assert!(e.contains("state"), "{e}");
        let e = parse(json!({"type": "label", "text": "x", "tone": "pink"}), cpu()).unwrap_err();
        assert!(e.contains("tone"), "{e}");
        assert!(Declarative::parse(None, None, None, &perms()).unwrap_err().contains("\"ui\""));
    }

    #[test]
    fn sources_obey_the_policy() {
        let ui = json!({"type": "label", "text": "x"});
        let e = parse(ui.clone(), json!([{"name": "w", "fetch": "https://wttr.in/?format=3"}])).unwrap_err();
        assert!(e.contains("permissions.net") && e.contains("wttr.in"), "{e}");
        let mut p = perms();
        p.net.push("wttr.in".into());
        let ok = Declarative::parse(
            Some(&json!([{"name": "w", "fetch": "https://wttr.in/?format=3"}])),
            None,
            Some(&ui),
            &p,
        );
        assert!(ok.is_ok());
        let e = parse(ui.clone(), json!([{"name": "a", "cmd": "sudo ls"}])).unwrap_err();
        assert!(e.contains("source \"a\""), "{e}");
        assert!(parse(ui.clone(), json!([{"name": "state", "cmd": "ls"}])).is_err());
        assert!(parse(ui.clone(), json!([{"name": "a", "cmd": "ls", "fetch": "https://x.com"}])).is_err());
        assert!(
            parse(ui.clone(), json!([{"name": "t", "builtin": "time"}, {"name": "t", "builtin": "time"}])).is_err()
        );
        assert!(parse(ui, json!([{"name": "t", "builtin": "time", "every_secs": 1}])).is_ok());
    }

    #[test]
    fn limits_depth_and_size() {
        let mut ui = json!({"type": "label", "text": "x"});
        for _ in 0..10 {
            ui = json!({"type": "col", "children": [ui]});
        }
        assert!(parse(ui, json!([])).unwrap_err().contains("deeper"));
        let kids: Vec<Value> = (0..MAX_NODES + 1).map(|_| json!({"type": "label", "text": "x"})).collect();
        assert!(parse(json!({"type": "col", "children": kids}), json!([])).unwrap_err().contains("nodes"));
    }

    #[test]
    fn lists_scope_item_and_index() {
        let d = parse(
            json!({"type": "list", "items": "$rows", "template": {"type": "label", "text": "$index $item.name"}}),
            json!([{"name": "rows", "cmd": "ls", "format": "lines"}]),
        );
        assert!(d.is_ok(), "{d:?}");
    }

    #[test]
    fn binds_text_and_typed_values() {
        let data = json!({"cpu": {"load": 42, "name": "x y"}, "t": [1, 2.5], "s": "17%"});
        let state = json!({"tab": "b"});
        let sc = Scope { data: data.as_object().unwrap(), state: state.as_object().unwrap(), item: None };
        assert_eq!(Tmpl::parse("CPU $cpu.load%").text(&sc), "CPU 42%");
        assert_eq!(Tmpl::parse("${cpu.name}.").text(&sc), "x y.");
        assert_eq!(Tmpl::parse("$state.tab").text(&sc), "b");
        assert_eq!(Tmpl::parse("cost $$5").text(&sc), "cost $5");
        assert_eq!(Tmpl::parse("$missing.x").text(&sc), "--");
        assert_eq!(Tmpl::parse("$t").eval(&sc), json!([1, 2.5]));
        assert_eq!(Tmpl::parse("$t.1").text(&sc), "2.5");
        assert_eq!(Tmpl::parse("end $t.1.").text(&sc), "end 2.5.");
        assert_eq!(num(&Tmpl::parse("$s").eval(&sc)), Some(17.0));
        assert_eq!(nums(&json!("1, 2 3")), vec![1.0, 2.0, 3.0]);
        let it = json!({"n": "a"});
        let sc = Scope { item: Some((&it, 3)), ..sc };
        assert_eq!(Tmpl::parse("$index:$item.n").text(&sc), "3:a");
        assert_eq!(at_path(&json!({"a": [{"b": 7}]}), "a.0.b"), Some(json!(7)));
    }
}
