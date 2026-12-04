//! What a widget's data command printed, read into something the shell can draw. Each layout
//! takes JSON or plain lines; anything unreadable becomes less, never an error.

use crate::widgets::Layout;
use serde_json::Value;

/// How many rows, bars or cells a widget draws at most.
pub const MAX_ITEMS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Plain,
    Ok,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub label: String,
    /// 0 to 100.
    pub pct: f32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Big { value: String, caption: String },
    List(Vec<Row>),
    Bars { values: Vec<f32>, caption: String },
    Meter(Vec<Cell>),
    Text(String),
}

impl Content {
    pub fn is_empty(&self) -> bool {
        match self {
            Content::Big { value, .. } => value.is_empty(),
            Content::List(r) => r.is_empty(),
            Content::Bars { values, .. } => values.is_empty(),
            Content::Meter(c) => c.is_empty(),
            Content::Text(t) => t.trim().is_empty(),
        }
    }
}

pub fn parse(layout: Layout, out: &str) -> Content {
    let json = serde_json::from_str::<Value>(out.trim()).ok().filter(|v| v.is_object() || v.is_array());
    match layout {
        Layout::Big => big(out, json),
        Layout::List => Content::List(list(out, json)),
        Layout::Bars => bars(out, json),
        Layout::Meter => Content::Meter(meter(out, json)),
        Layout::Text => Content::Text(out.trim_end().chars().take(1500).collect()),
    }
}

fn clip(s: &str, n: usize) -> String {
    s.trim().chars().take(n).collect()
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn field(v: &Value, keys: &[&str]) -> String {
    keys.iter().find_map(|k| v.get(k).map(scalar).filter(|s| !s.is_empty())).unwrap_or_default()
}

fn tone(s: &str) -> Tone {
    match s.trim().to_lowercase().as_str() {
        "ok" | "good" | "up" | "pass" | "passed" | "running" | "green" | "merged" | "open" | "success" => Tone::Ok,
        "warn" | "warning" | "slow" | "yellow" | "pending" | "orange" | "draft" => Tone::Warn,
        "bad" | "error" | "fail" | "failed" | "down" | "red" | "stopped" | "closed" | "critical" => Tone::Bad,
        _ => Tone::Plain,
    }
}

fn number(s: &str) -> Option<f32> {
    s.trim().trim_end_matches('%').parse::<f32>().ok().filter(|v| v.is_finite())
}

fn big(out: &str, json: Option<Value>) -> Content {
    if let Some(v) = json.filter(Value::is_object) {
        return Content::Big {
            value: clip(&field(&v, &["value", "big", "text"]), 24),
            caption: clip(&field(&v, &["caption", "label", "sub"]), 60),
        };
    }
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    Content::Big { value: clip(lines.next().unwrap_or(""), 24), caption: clip(lines.next().unwrap_or(""), 60) }
}

fn list(out: &str, json: Option<Value>) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(Value::Array(a)) = json {
        for v in a {
            let row = match &v {
                Value::Object(_) => Row {
                    label: field(&v, &["label", "name", "title", "key"]),
                    value: field(&v, &["value", "text", "v"]),
                    tone: tone(&field(&v, &["state", "status", "tone"])),
                },
                Value::Array(p) => Row {
                    label: p.first().map(scalar).unwrap_or_default(),
                    value: p.get(1).map(scalar).unwrap_or_default(),
                    tone: tone(&p.get(2).map(scalar).unwrap_or_default()),
                },
                other => Row { label: scalar(other), ..Default::default() },
            };
            if !row.label.is_empty() || !row.value.is_empty() {
                rows.push(row);
            }
        }
    } else {
        for l in out.lines().filter(|l| !l.trim().is_empty()) {
            let sep = if l.contains('|') { '|' } else { '\t' };
            let mut p = l.split(sep).map(str::trim);
            rows.push(Row {
                label: clip(p.next().unwrap_or(""), 80),
                value: clip(p.next().unwrap_or(""), 40),
                tone: tone(p.next().unwrap_or("")),
            });
        }
    }
    rows.truncate(MAX_ITEMS);
    rows
}

fn bars(out: &str, json: Option<Value>) -> Content {
    let (mut values, mut caption) = (Vec::new(), String::new());
    match json {
        Some(Value::Array(a)) => {
            values = a
                .iter()
                .filter_map(|v| match v {
                    Value::Number(n) => n.as_f64().map(|x| x as f32),
                    Value::String(s) => number(s),
                    Value::Object(_) => number(&field(v, &["value", "v"])),
                    _ => None,
                })
                .collect()
        }
        Some(v @ Value::Object(_)) => {
            if let Some(Value::Array(a)) = v.get("values") {
                values = a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
            }
            caption = clip(&field(&v, &["caption", "label"]), 60);
        }
        _ => {
            for l in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
                let toks: Vec<&str> =
                    l.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()).collect();
                let nums: Vec<f32> = toks.iter().filter_map(|t| number(t)).collect();
                let nums = if nums.len() == toks.len() { nums } else { Vec::new() };
                if nums.is_empty() {
                    if caption.is_empty() {
                        caption = clip(l, 60);
                    }
                } else {
                    values.extend(nums);
                }
            }
        }
    }
    values.retain(|v| v.is_finite());
    values.truncate(MAX_ITEMS * 3);
    Content::Bars { values, caption }
}

fn meter(out: &str, json: Option<Value>) -> Vec<Cell> {
    let mut cells = Vec::new();
    if let Some(Value::Array(a)) = json {
        for v in a {
            let pct = number(&field(&v, &["value", "pct", "v"])).unwrap_or(0.0).clamp(0.0, 100.0);
            let mut text = field(&v, &["text", "caption"]);
            if text.is_empty() {
                text = format!("{}%", pct.round());
            }
            cells.push(Cell { label: clip(&field(&v, &["label", "name"]), 12), pct, text: clip(&text, 10) });
        }
    } else {
        // "CPU 12", "MODEL 0 IDLE": the words up to the first number are the label.
        for l in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let words: Vec<&str> = l.split_whitespace().collect();
            let Some(at) = words.iter().position(|w| number(w).is_some()) else {
                cells.push(Cell { label: clip(l, 12), pct: 0.0, text: String::new() });
                continue;
            };
            let pct = number(words[at]).unwrap_or(0.0).clamp(0.0, 100.0);
            let rest = words[at + 1..].join(" ");
            let text = if rest.is_empty() { format!("{}%", pct.round()) } else { rest };
            cells.push(Cell { label: clip(&words[..at].join(" "), 12), pct, text: clip(&text, 10) });
        }
    }
    cells.truncate(MAX_ITEMS);
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_reads_json_or_two_lines() {
        let want = Content::Big { value: "24°".into(), caption: "PARTLY CLOUDY".into() };
        assert_eq!(parse(Layout::Big, r#"{"value": "24°", "caption": "PARTLY CLOUDY"}"#), want);
        assert_eq!(parse(Layout::Big, "24°\nPARTLY CLOUDY\n"), want);
        assert!(parse(Layout::Big, "").is_empty());
    }

    #[test]
    fn list_reads_objects_pairs_and_lines() {
        let a =
            parse(Layout::List, r##"[{"label": "#12 fix", "value": "open", "state": "ok"}, ["b", "1", "bad"], "c"]"##);
        let Content::List(r) = a else { panic!() };
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].tone, Tone::Ok);
        assert_eq!(r[1], Row { label: "b".into(), value: "1".into(), tone: Tone::Bad });
        assert_eq!(r[2].label, "c");
        let Content::List(r) = parse(Layout::List, "build | passed | ok\ndeploy | late | warn\n") else { panic!() };
        assert_eq!((r[0].value.as_str(), r[1].tone), ("passed", Tone::Warn));
    }

    #[test]
    fn bars_reads_numbers_and_a_caption() {
        let c = parse(Layout::Bars, "rain next 12 h\n0 1 2, 8\n3");
        assert_eq!(c, Content::Bars { values: vec![0.0, 1.0, 2.0, 8.0, 3.0], caption: "rain next 12 h".into() });
        let Content::Bars { values, caption } = parse(Layout::Bars, r#"{"values": [1, 2], "caption": "x"}"#) else {
            panic!()
        };
        assert_eq!((values, caption.as_str()), (vec![1.0, 2.0], "x"));
        assert!(parse(Layout::Bars, "[]").is_empty());
    }

    #[test]
    fn meter_reads_lines_and_json() {
        let Content::Meter(c) = parse(Layout::Meter, "CPU 12\nMODEL 0 IDLE\nbogus") else { panic!() };
        assert_eq!(c[0], Cell { label: "CPU".into(), pct: 12.0, text: "12%".into() });
        assert_eq!(c[1].text, "IDLE");
        assert_eq!(c[2].pct, 0.0);
        let Content::Meter(c) = parse(Layout::Meter, r#"[{"label": "disk", "value": 140}]"#) else { panic!() };
        assert_eq!((c[0].pct, c[0].text.as_str()), (100.0, "100%"));
    }

    #[test]
    fn text_is_kept_and_capped() {
        let Content::Text(t) = parse(Layout::Text, &"x".repeat(5000)) else { panic!() };
        assert_eq!(t.len(), 1500);
    }
}
