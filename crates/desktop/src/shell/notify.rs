//! The notification log. One file, `~/.local/state/tripppin/notify.jsonl`, one JSON object per
//! line: Tripppin's own events (updates ready, agent tasks done) append to it, and so does the
//! built-in `org.freedesktop.Notifications` server, so apps' notifications land in the same
//! place. The shell tails the file.
//!
//! A line: `{"t":1764750000,"src":"TRIP · APPS SETUP","body":"…","action":"SHOW CHAT","cmd":"tripppin-desktop ask","tone":"spark"}`
//! (`action`, `cmd` and `tone` are optional; `tone` is `spark`, `signal` or plain).

use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

/// The log keeps this many entries on screen.
pub const KEEP: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// Unix seconds.
    #[serde(default)]
    pub t: i64,
    pub src: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Run when the action is pressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("tripppin").join("notify.jsonl")
}

pub fn parse_line(line: &str) -> Option<Note> {
    let n: Note = serde_json::from_str(line.trim()).ok()?;
    (!n.body.is_empty() || !n.src.is_empty()).then_some(n)
}

/// Adds one entry to the log.
pub fn append(n: &Note) {
    append_to(&path(), n);
}

fn append_to(p: &std::path::Path, n: &Note) {
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p)
        && let Ok(mut s) = serde_json::to_string(n)
    {
        s.push('\n');
        let _ = f.write_all(s.as_bytes());
    }
}

/// Adds one entry to the log unless the latest entry with the same `src` already has the same
/// `body`. Keeps periodic checks (like available updates) from stacking identical rows on restart.
pub fn append_unique(n: &Note) {
    append_unique_to(&path(), n);
}

fn append_unique_to(p: &std::path::Path, n: &Note) {
    let last_same = std::fs::read_to_string(p)
        .ok()
        .and_then(|s| s.lines().rev().filter_map(parse_line).find(|prev| prev.src == n.src));
    if last_same.is_some_and(|prev| prev.body == n.body) {
        return;
    }
    append_to(p, n);
}

/// Blank just the matching complete record without moving the tail offset or
/// replacing a file other processes may be appending to.
pub fn dismiss(note: &Note) -> bool {
    dismiss_at(&path(), note).unwrap_or(false)
}

fn dismiss_at(path: &std::path::Path, note: &Note) -> std::io::Result<bool> {
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let mut data = String::new();
    f.read_to_string(&mut data)?;
    let mut end = data.len();
    for line in data.split_inclusive('\n').rev() {
        end -= line.len();
        if line.ends_with('\n') && parse_line(line).as_ref() == Some(note) {
            f.seek(SeekFrom::Start(end as u64))?;
            f.write_all(&vec![b' '; line.len() - 1])?;
            return Ok(true);
        }
    }
    Ok(false)
}

#[test]
fn dismiss_preserves_siblings_and_live_tail() {
    let path = std::env::temp_dir().join(format!("trip-dismiss-{}", std::process::id()));
    let a = Note { body: "First".into(), ..Default::default() };
    let b = Note { body: "Second".into(), ..Default::default() };
    append_to(&path, &a);
    append_to(&path, &b);
    let mut tail = Tail::default();
    assert_eq!(tail.read(&path).len(), 2);
    assert!(dismiss_at(&path, &a).unwrap());
    assert_eq!(Tail::default().read(&path), vec![b]);
    append_to(&path, &a);
    assert_eq!(tail.read(&path), vec![a]);
    let _ = std::fs::remove_file(path);
}

/// Empties the log.
pub fn clear() {
    let _ = std::fs::write(path(), "");
}

/// "Now", "5 min", "2 hr", "3 d": how long ago, in the log's short form.
pub fn age(now: i64, t: i64) -> String {
    let s = (now - t).max(0);
    match s {
        0..60 => "Now".into(),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => format!("{} hr", s / 3600),
        _ => format!("{} d", s / 86400),
    }
}

/// Reads what has been appended since the last call.
#[derive(Default)]
pub struct Tail {
    pos: u64,
}

impl Tail {
    pub fn poll(&mut self) -> Vec<Note> {
        self.read(&path())
    }

    fn read(&mut self, file: &std::path::Path) -> Vec<Note> {
        let Ok(mut f) = std::fs::File::open(file) else {
            self.pos = 0;
            return Vec::new();
        };
        let len = f.metadata().map_or(0, |m| m.len());
        if len < self.pos {
            self.pos = 0;
        }
        if len == self.pos || f.seek(SeekFrom::Start(self.pos)).is_err() {
            return Vec::new();
        }
        let mut buf = Vec::new();
        let _ = f.take(1 << 20).read_to_end(&mut buf);
        // Only whole lines; a half-written one waits for the next poll.
        let whole = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        self.pos += whole as u64;
        String::from_utf8_lossy(&buf[..whole]).lines().filter_map(parse_line).collect()
    }
}

/// Strips the tags some apps put in a notification body.
pub fn plain(body: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in body.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out
}

#[cfg(target_os = "linux")]
pub use bus::serve;

#[cfg(target_os = "linux")]
mod bus {
    use super::*;
    use std::collections::HashMap;
    use zbus::zvariant::Value;

    struct Server {
        next: u32,
    }

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Server {
        fn get_capabilities(&self) -> Vec<&str> {
            vec!["body"]
        }

        #[allow(clippy::too_many_arguments)]
        fn notify(
            &mut self,
            app_name: String,
            replaces_id: u32,
            _app_icon: String,
            summary: String,
            body: String,
            _actions: Vec<String>,
            hints: HashMap<String, Value<'_>>,
            _expire_timeout: i32,
        ) -> u32 {
            let urgent = hints.get("urgency").and_then(|v| u8::try_from(v).ok()) == Some(2);
            let body = plain(&body);
            append(&Note {
                t: trip::timex::unix_now(),
                src: if app_name.is_empty() { "APP".into() } else { app_name.to_uppercase() },
                body: if body.is_empty() { summary } else { format!("{summary}. {body}") },
                tone: urgent.then(|| "signal".into()),
                ..Default::default()
            });
            if replaces_id != 0 {
                return replaces_id;
            }
            self.next += 1;
            self.next
        }

        fn close_notification(&self, _id: u32) {}

        fn get_server_information(&self) -> (String, String, String, String) {
            ("Tripppin".into(), "tripppin".into(), env!("CARGO_PKG_VERSION").into(), "1.2".into())
        }
    }

    /// Takes the `org.freedesktop.Notifications` name on the session bus and keeps it for as
    /// long as the shell runs. Quietly does nothing when there's no bus or another daemon has
    /// the name.
    pub fn serve() {
        std::thread::spawn(|| {
            let conn = zbus::blocking::connection::Builder::session()
                .and_then(|b| b.name("org.freedesktop.Notifications"))
                .and_then(|b| b.serve_at("/org/freedesktop/Notifications", Server { next: 0 }))
                .and_then(|b| b.build());
            match conn {
                // The connection answers calls on its own thread; this one just keeps it alive.
                Ok(_conn) => loop {
                    std::thread::park();
                },
                Err(e) => eprintln!("shell: notifications server not started: {e}"),
            }
        });
    }
}

/// "Restart to finish updating", after an update touched the kernel, libc, init, graphics, the
/// compositor or Tripppin itself (the Updates page has the restart key).
pub(crate) fn restart_note(t: i64) -> Note {
    Note {
        t,
        src: "SYSTEM · RESTART".into(),
        body: trip::autoupdate::RESTART_NOTE.into(),
        action: Some("RESTART".into()),
        cmd: Some("tripppin-desktop settings updates".into()),
        tone: Some("signal".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_log_line() {
        let n = parse_line(r#"{"t":5,"src":"SYSTEM","body":"3 packages","action":"UPDATE","tone":"signal"}"#).unwrap();
        assert_eq!(
            (n.t, n.src.as_str(), n.action.as_deref(), n.tone.as_deref()),
            (5, "SYSTEM", Some("UPDATE"), Some("signal"))
        );
        assert!(parse_line(r#"{"src":"","body":""}"#).is_none());
        assert!(parse_line("not json").is_none());
    }

    #[test]
    fn ages_in_short_form() {
        assert_eq!(age(100, 100), "Now");
        assert_eq!(age(100 + 300, 100), "5 min");
        assert_eq!(age(100 + 7200, 100), "2 hr");
        assert_eq!(age(100 + 3 * 86400, 100), "3 d");
        assert_eq!(age(0, 50), "Now");
    }

    #[test]
    fn strips_markup() {
        assert_eq!(plain("a <b>bold</b> move"), "a bold move");
    }

    #[test]
    fn tails_only_whole_new_lines() {
        let file = std::env::temp_dir().join(format!("tripppin-notify-{}.jsonl", std::process::id()));
        let mut tail = Tail::default();
        let lines = "{\"src\":\"A\",\"body\":\"one\"}\n{\"src\":\"B\",\"body\":\"tw";
        std::fs::write(&file, lines).unwrap();
        assert_eq!(tail.read(&file).len(), 1);
        assert!(tail.read(&file).is_empty());
        std::fs::write(&file, format!("{lines}o\"}}\n")).unwrap();
        let got = tail.read(&file);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].body, "two");
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn append_unique_skips_identical_latest_entry_for_same_src() {
        let file = std::env::temp_dir().join(format!("tripppin-notify-uniq-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let first = Note {
            t: 1,
            src: "SYSTEM · UPDATES".into(),
            body: "2 packages can be updated.".into(),
            action: Some("OPEN UPDATES".into()),
            cmd: None,
            tone: None,
        };
        let other = Note { src: "NETWORK".into(), body: "Wi-Fi ready".into(), ..first.clone() };
        let changed = Note { t: 2, body: "3 packages can be updated.".into(), ..first.clone() };
        append_unique_to(&file, &first);
        append_unique_to(&file, &other);
        // Same body for same src still deduplicated even with another notification after it.
        append_unique_to(&file, &Note { t: 3, ..first.clone() });
        append_unique_to(&file, &changed);
        let lines: Vec<_> = std::fs::read_to_string(&file).unwrap().lines().filter_map(parse_line).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[2].body, "3 packages can be updated.");
        let _ = std::fs::remove_file(file);
    }
}
