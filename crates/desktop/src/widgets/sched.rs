//! Runs the widgets' data sources. One thread owns every timer (it sleeps until the next source is
//! due, so an idle desktop costs nothing) and starts a short worker for each read; results go to
//! the host as events. Reads never touch the UI thread.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use trip::widgetspec::Source;
use trip::widgetsrc;

/// What the host hears from the background: source data and script answers.
#[derive(Debug, Clone)]
pub enum Ev {
    Data {
        wid: String,
        name: String,
        res: Result<Value, String>,
    },
    /// A script's `render`, for the render numbered `seq`.
    Render {
        wid: String,
        seq: u64,
        res: Result<Value, String>,
    },
    /// A script's `update`: the new state.
    Update {
        wid: String,
        res: Result<Value, String>,
    },
}

pub type Tx = iced::futures::channel::mpsc::UnboundedSender<Ev>;

enum Cmd {
    Set { wid: String, sources: Vec<Source>, net: Vec<String> },
    Drop(String),
    Refresh { wid: String, name: Option<String> },
    Done { key: (String, String), seq: u64, res: Result<Value, String> },
}

struct Entry {
    src: Source,
    net: Vec<String>,
    next: Option<Instant>,
    running: bool,
    /// A refresh was asked for while it was reading.
    again: bool,
    seq: u64,
}

pub struct Sched {
    tx: mpsc::Sender<Cmd>,
}

impl Sched {
    pub fn start(out: Tx) -> Sched {
        let (tx, rx) = mpsc::channel();
        let me = tx.clone();
        let _ = std::thread::Builder::new().name("widget-sources".into()).spawn(move || run(rx, me, out));
        Sched { tx }
    }

    /// Sets a widget's sources (new or changed ones are read now, the rest keep their timers).
    pub fn set(&self, wid: &str, sources: Vec<Source>, net: Vec<String>) {
        let _ = self.tx.send(Cmd::Set { wid: wid.into(), sources, net });
    }

    pub fn drop_widget(&self, wid: &str) {
        let _ = self.tx.send(Cmd::Drop(wid.into()));
    }

    /// Reads a source (or all of the widget's) again now.
    pub fn refresh(&self, wid: &str, name: Option<&str>) {
        let _ = self.tx.send(Cmd::Refresh { wid: wid.into(), name: name.map(Into::into) });
    }

    /// Runs a declared command off the UI thread (output dropped), then re-reads `refresh`.
    pub fn run(&self, wid: &str, cmd: String, refresh: Option<String>) {
        let (tx, wid) = (self.tx.clone(), wid.to_string());
        std::thread::spawn(move || {
            let _ = trip::widgets::run_raw(&cmd, widgetsrc::TIMEOUT);
            if let Some(name) = refresh {
                let _ = tx.send(Cmd::Refresh { wid, name: Some(name) });
            }
        });
    }
}

fn run(rx: mpsc::Receiver<Cmd>, me: mpsc::Sender<Cmd>, out: Tx) {
    let mut entries: HashMap<(String, String), Entry> = HashMap::new();
    let mut seq = 0u64;
    loop {
        let due = entries.values().filter(|e| !e.running).filter_map(|e| e.next).min();
        let msg = match due {
            Some(t) => match rx.recv_timeout(t.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => return,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            },
        };
        let now = Instant::now();
        match msg {
            Some(Cmd::Set { wid, sources, net }) => {
                entries.retain(|(w, n), _| w != &wid || sources.iter().any(|s| &s.name == n));
                for s in sources {
                    let key = (wid.clone(), s.name.clone());
                    match entries.get_mut(&key) {
                        Some(e) if e.src == s && e.net == net => {}
                        _ => {
                            seq += 1;
                            entries.insert(
                                key,
                                Entry { src: s, net: net.clone(), next: Some(now), running: false, again: false, seq },
                            );
                        }
                    }
                }
            }
            Some(Cmd::Drop(wid)) => entries.retain(|(w, _), _| w != &wid),
            Some(Cmd::Refresh { wid, name }) => {
                for ((w, n), e) in entries.iter_mut() {
                    if w == &wid && name.as_ref().is_none_or(|x| x == n) {
                        if e.running {
                            e.again = true;
                        } else {
                            e.next = Some(now);
                        }
                    }
                }
            }
            Some(Cmd::Done { key, seq, res }) => {
                if let Some(e) = entries.get_mut(&key)
                    && e.seq == seq
                {
                    e.running = false;
                    e.next = if e.again { Some(now) } else { e.src.every_secs.map(|s| now + Duration::from_secs(s)) };
                    e.again = false;
                    if out.unbounded_send(Ev::Data { wid: key.0, name: key.1, res }).is_err() {
                        return;
                    }
                }
            }
            None => {}
        }
        for (key, e) in entries.iter_mut() {
            if e.running || e.next.is_none_or(|t| t > now) {
                continue;
            }
            e.running = true;
            e.next = None;
            let (key, src, net, seq, me) = (key.clone(), e.src.clone(), e.net.clone(), e.seq, me.clone());
            std::thread::spawn(move || {
                let res = widgetsrc::read(&src, &net);
                let _ = me.send(Cmd::Done { key, seq, res });
            });
        }
    }
}

/// Set keeps the schedule of an identical source, including one-shot sources.
/// Keep its result too, or a layout-only manifest write can blank the widget.
pub(super) fn retain_readings(values: &mut serde_json::Map<String, Value>, before: &[Source], after: &[Source]) {
    values.retain(|name, _| after.iter().any(|s| &s.name == name && before.contains(s)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use trip::widgetspec::{Builtin, Format, How};

    #[test]
    fn a_move_keeps_readings_but_reusing_a_source_name_does_not() {
        let time = Source {
            name: "t".into(),
            how: How::Builtin(Builtin::Time),
            format: Format::Auto,
            path: None,
            every_secs: Some(5),
        };
        let mut data = serde_json::Map::new();
        data.insert("t".into(), serde_json::json!({"hhmm":"09:05"}));
        data.insert("removed".into(), Value::Null);
        let before = [time.clone()];
        retain_readings(&mut data, &before, &before);
        assert_eq!(data.len(), 1);
        assert_eq!(data["t"]["hhmm"], "09:05");
        retain_readings(&mut data, &before, &[Source { how: How::Builtin(Builtin::Battery), ..time }]);
        assert!(data.is_empty());
    }
}
