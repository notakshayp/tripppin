//! Local automations: small files in `~/.config/tripppin/automations/` that post to the
//! notification log when a schedule or a condition says so. `trip automation run` (started with
//! the desktop) checks them; Ask makes and removes them through the `automation` tool.
//!
//! ```toml
//! every = "5m"                 # or: cron = "0 9 * * 1-5"
//! when = "battery<20"          # optional: battery<N, battery>N, disk>N (percent used)
//! message = "Battery is at {battery}%"
//! action = "SETTINGS"          # optional button
//! cmd = "tripppin-desktop settings"
//! tone = "signal"
//! ```
//! With `when`, it posts once each time the condition becomes true; without, at every tick.

use crate::{paths, timex};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Automation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

pub fn dir() -> PathBuf {
    paths::config_dir().join("automations")
}

fn state_file() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir)
        .join("tripppin")
}

fn notify_file() -> PathBuf {
    state_file().join("notify.jsonl")
}

/// "30s", "5m", "2h", "1d" to a duration (at least 30 s).
pub fn parse_every(s: &str) -> Option<Duration> {
    let s = s.trim();
    let (n, unit) = s.split_at(s.len().checked_sub(1)?);
    let n: u64 = n.trim().parse().ok()?;
    let secs = n * match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return None,
    };
    (secs >= 30).then(|| Duration::from_secs(secs))
}

/// One cron field ("*", "5", "1-5", "*/10", "1,15") against a value.
fn field_matches(field: &str, v: u32, lo: u32) -> bool {
    field.split(',').any(|part| {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, s.parse::<u32>().unwrap_or(0)),
            None => (part, 1),
        };
        if step == 0 {
            return false;
        }
        let (a, b) = match range {
            "*" => (lo, u32::MAX),
            r => match r.split_once('-') {
                Some((a, b)) => (a.parse().unwrap_or(u32::MAX), b.parse().unwrap_or(0)),
                None if part.contains('/') => (r.parse().unwrap_or(u32::MAX), u32::MAX),
                None => {
                    let n = r.parse().unwrap_or(u32::MAX);
                    (n, n)
                }
            },
        };
        v >= a && v <= b && (v - a).is_multiple_of(step)
    })
}

/// Five-field cron ("m h dom mon dow", Sunday = 0) against a local time.
pub fn cron_matches(expr: &str, t: &timex::Local) -> bool {
    let f: Vec<&str> = expr.split_whitespace().collect();
    f.len() == 5
        && field_matches(f[0], t.min, 0)
        && field_matches(f[1], t.hour, 0)
        && field_matches(f[2], t.day, 1)
        && field_matches(f[3], t.month, 1)
        && field_matches(f[4], (t.weekday + 1) % 7, 0)
}

pub fn cron_valid(expr: &str) -> bool {
    let f: Vec<&str> = expr.split_whitespace().collect();
    f.len() == 5 && f.iter().all(|x| x.chars().all(|c| c.is_ascii_digit() || "*/,-".contains(c)))
}

/// Which measurement a condition reads, the comparison and the number.
fn parse_when(s: &str) -> Option<(&str, char, f64)> {
    let s = s.trim();
    let i = s.find(['<', '>'])?;
    let (name, rest) = s.split_at(i);
    let name = name.trim();
    matches!(name, "battery" | "disk").then_some(())?;
    Some((name, rest.chars().next()?, rest[1..].trim().trim_end_matches('%').parse().ok()?))
}

fn battery() -> Option<f64> {
    fs::read_dir("/sys/class/power_supply")
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("BAT"))
        .find_map(|e| fs::read_to_string(e.path().join("capacity")).ok()?.trim().parse().ok())
}

fn charging() -> bool {
    fs::read_dir("/sys/class/power_supply").into_iter().flatten().flatten().any(|e| {
        fs::read_to_string(e.path().join("status")).is_ok_and(|s| s.trim() == "Charging" || s.trim() == "Full")
    })
}

fn disk_used() -> Option<f64> {
    let out = crate::quiet::text(crate::quiet::command("df").args(["-P", "/"]), Duration::from_secs(5));
    out.lines().nth(1)?.split_whitespace().nth(4)?.trim_end_matches('%').parse().ok()
}

/// The reading for a condition; a battery that is charging never counts as low.
fn reading(name: &str) -> Option<f64> {
    match name {
        "battery" => battery().filter(|_| !charging()),
        _ => disk_used(),
    }
}

/// Whether `when` holds for `value`.
pub fn holds(when: &str, value: Option<f64>) -> bool {
    match (parse_when(when), value) {
        (Some((_, '<', n)), Some(v)) => v < n,
        (Some((_, '>', n)), Some(v)) => v > n,
        _ => false,
    }
}

pub fn validate(name: &str, a: &Automation) -> Result<()> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("the name must be letters, numbers, - or _.");
    }
    match (&a.every, &a.cron) {
        (Some(e), None) if parse_every(e).is_none() => bail!("\"every\" must look like 30m, 2h or 1d (at least 30s)."),
        (None, Some(c)) if !cron_valid(c) => bail!("\"cron\" needs five fields, like \"0 9 * * 1-5\"."),
        (Some(_), Some(_)) => bail!("give either \"every\" or \"cron\", not both."),
        (None, None) if a.when.is_none() => bail!("give \"every\", \"cron\" or \"when\"."),
        _ => {}
    }
    if let Some(w) = &a.when
        && parse_when(w).is_none()
    {
        bail!("\"when\" must be battery<20, battery>80 or disk>90.");
    }
    if a.message.trim().is_empty() {
        bail!("\"message\" is empty.");
    }
    if let Some(c) = &a.cmd
        && !(c.starts_with("tripppin-desktop ") || c.starts_with("trip "))
        && !c.starts_with("xdg-open ")
    {
        bail!("\"cmd\" may only start tripppin-desktop, trip or xdg-open.");
    }
    Ok(())
}

pub fn add(name: &str, a: &Automation) -> Result<()> {
    validate(name, a)?;
    let d = dir();
    fs::create_dir_all(&d).with_context(|| format!("can't create {}", d.display()))?;
    fs::write(d.join(format!("{name}.toml")), toml::to_string(a)?)?;
    Ok(())
}

pub fn remove(name: &str) -> Result<()> {
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("no automation called \"{name}\".");
    }
    fs::remove_file(dir().join(format!("{name}.toml"))).with_context(|| format!("no automation called \"{name}\""))
}

pub fn load() -> Vec<(String, Automation)> {
    let mut out: Vec<(String, Automation)> = fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_stem()?.to_str()?.to_string();
            (p.extension()? == "toml").then_some(())?;
            let a: Automation = toml::from_str(&fs::read_to_string(&p).ok()?).ok()?;
            Some((name, a))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn describe(name: &str, a: &Automation) -> String {
    let sched = a.cron.as_ref().map(|c| format!("cron {c}")).or(a.every.as_ref().map(|e| format!("every {e}")));
    let when = a.when.as_ref().map(|w| format!("when {w}"));
    let parts: Vec<String> = [sched, when].into_iter().flatten().collect();
    format!("{name}: {} -> \"{}\"", parts.join(", "), a.message)
}

pub fn list() -> String {
    let all = load();
    if all.is_empty() {
        return "No automations yet.".into();
    }
    all.iter().map(|(n, a)| describe(n, a)).collect::<Vec<_>>().join("\n")
}

/// Appends one entry to the notification log.
pub fn post(src: &str, body: &str, a: &Automation) {
    let mut note = serde_json::json!({"t": timex::unix_now(), "src": src, "body": body});
    for (k, v) in [("action", &a.action), ("cmd", &a.cmd), ("tone", &a.tone)] {
        if let Some(v) = v {
            note[k] = v.clone().into();
        }
    }
    let path = notify_file();
    if let Some(d) = path.parent() {
        let _ = fs::create_dir_all(d);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(f, "{note}");
    }
}

fn message(a: &Automation) -> String {
    let mut m = a.message.clone();
    if m.contains("{battery}") {
        m = m.replace("{battery}", &battery().map_or("?".into(), |b| format!("{b:.0}")));
    }
    if m.contains("{disk}") {
        m = m.replace("{disk}", &disk_used().map_or("?".into(), |d| format!("{d:.0}")));
    }
    m
}

/// When schedules come due: shared by automations and trippers (tripd's scheduler).
#[derive(Default)]
pub struct Due {
    last: HashMap<String, i64>,
    active: HashMap<String, bool>,
    cron_minute: HashMap<String, i64>,
}

impl Due {
    /// Marks `name` as last fired at `t`, so an interval counts from a run made by hand.
    pub fn seen(&mut self, name: &str, t: i64) {
        let last = self.last.entry(name.to_string()).or_insert(t);
        *last = (*last).max(t);
    }

    /// Whether `name` fires now: on its cron minute (once), after its interval, or, with
    /// `when`, once each time the condition becomes true.
    pub fn check(
        &mut self,
        name: &str,
        (every, cron, when): (Option<Duration>, Option<&str>, Option<&str>),
        now: i64,
        local: &timex::Local,
    ) -> bool {
        let due = if let Some(c) = cron {
            let minute = now / 60;
            let hit = cron_matches(c, local) && self.cron_minute.get(name) != Some(&minute);
            if hit {
                self.cron_minute.insert(name.to_string(), minute);
            }
            hit
        } else {
            let every = every.map_or(60, |d| d.as_secs() as i64);
            let due = self.last.get(name).is_none_or(|t| now - t >= every);
            if due {
                self.last.insert(name.to_string(), now);
            }
            due
        };
        if !due {
            return false;
        }
        match when {
            Some(w) => {
                let now_true = condition(w);
                let was = self.active.insert(name.to_string(), now_true).unwrap_or(false);
                now_true && !was
            }
            None => true,
        }
    }
}

/// Whether a condition ("battery<20", "disk>90") holds now.
pub fn condition(when: &str) -> bool {
    parse_when(when).is_some_and(|(n, _, _)| holds(when, reading(n)))
}

/// Whether `condition` can read this condition.
pub fn condition_valid(when: &str) -> bool {
    parse_when(when).is_some()
}

#[derive(Default)]
struct Runner {
    due: Due,
}

impl Runner {
    /// Checks every automation once; posts what is due. Returns how many posted.
    fn tick(&mut self, now: i64, local: &timex::Local, all: &[(String, Automation)]) -> usize {
        let mut posted = 0;
        for (name, a) in all {
            let every = a.every.as_deref().and_then(parse_every);
            if self.due.check(name, (every, a.cron.as_deref(), a.when.as_deref()), now, local) {
                post(&format!("AUTOMATION · {}", name.to_uppercase()), &message(a), a);
                posted += 1;
            }
        }
        posted
    }
}

/// The long-running checker (`trip automation run`).
pub fn run() -> Result<()> {
    let mut runner = Runner::default();
    let mut clock = timex::Clock::new();
    loop {
        let all = load();
        if !all.is_empty() {
            runner.tick(timex::unix_now(), &clock.now(), &all);
        }
        std::thread::sleep(Duration::from_secs(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: u32, min: u32, weekday: u32) -> timex::Local {
        timex::Local { year: 2026, month: 12, day: 10, hour, min, sec: 0, weekday }
    }

    #[test]
    fn reads_intervals_and_cron() {
        assert_eq!(parse_every("5m"), Some(Duration::from_secs(300)));
        assert_eq!(parse_every("5s"), None);
        assert!(cron_matches("0 9 * * 1-5", &at(9, 0, 3)));
        assert!(!cron_matches("0 9 * * 1-5", &at(9, 0, 6)));
        assert!(cron_matches("*/15 * * * *", &at(3, 45, 0)));
        assert!(!cron_matches("*/15 * * * *", &at(3, 44, 0)));
    }

    #[test]
    fn conditions_post_once_per_crossing() {
        assert!(holds("battery<20", Some(10.0)));
        assert!(!holds("battery<20", Some(30.0)));
        assert!(!holds("disk>90", None));
        let a = Automation {
            every: Some("1m".into()),
            when: Some("disk>0".into()),
            message: "x".into(),
            ..Default::default()
        };
        assert!(validate("a", &a).is_ok());
        let bad = Automation { cmd: Some("rm -rf /".into()), ..a };
        assert!(validate("a", &bad).is_err());
    }
}
