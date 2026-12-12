//! Trippers: named agents the person makes, each with its own system prompt, run by hand or on
//! a schedule. They live in `~/.local/share/tripppin/trippers/<id>/`: `tripper.toml` and one
//! `runs/<started>-<session>.jsonl` per run (a header line, then every event tripd broadcast,
//! ending with `done`). tripd runs them (`daemon::run_tripper`) and checks their schedules.
//!
//! ```toml
//! name = "Morning brief"
//! description = "Weather and the day's calendar"
//! prompt = "You write a short morning brief: ..."
//! schedule = "weekdays 08:30"   # or "every 2m", "daily 09:00", "cron 0 9 * * 1-5",
//!                               # "when battery<20"; empty: only by hand
//! tools = ["web_search", "web_read"]   # optional subset; empty: every tool
//! ```

use crate::{automations, paths, timex};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Runs kept per tripper; older ones are deleted.
pub const KEEP_RUNS: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tripper {
    /// Its folder's name: from the name, plus a few letters to keep it unique.
    #[serde(skip)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Prepended to the agent's own system prompt.
    pub prompt: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub schedule: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    #[serde(default)]
    pub created: i64,
}

/// When a tripper runs on its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Schedule {
    Manual,
    Every(Duration),
    Cron(String),
    When(String),
}

pub fn dir() -> PathBuf {
    paths::data_dir().join("trippers")
}

fn hhmm(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// Reads a schedule: "", "every 2m", "daily 09:00", "weekdays 09:00", "cron …", "when …".
pub fn parse_schedule(s: &str) -> Result<Schedule, String> {
    let s = s.trim();
    let (word, rest) = s.split_once(' ').map_or((s, ""), |(a, b)| (a, b.trim()));
    let word = word.to_lowercase();
    match word.as_str() {
        "" | "manual" | "never" => Ok(Schedule::Manual),
        "every" => match automations::parse_every(rest) {
            Some(d) if d.as_secs() >= 60 => Ok(Schedule::Every(d)),
            _ => Err("\"every\" needs a time like 2m, 1h or 1d (at least a minute).".into()),
        },
        "daily" | "weekdays" => {
            let (h, m) = hhmm(rest).ok_or("give the time as HH:MM, like daily 09:00.")?;
            Ok(Schedule::Cron(format!("{m} {h} * * {}", if word == "daily" { "*" } else { "1-5" })))
        }
        "cron" if automations::cron_valid(rest) => Ok(Schedule::Cron(rest.into())),
        "cron" => Err("cron needs five fields, like cron 0 9 * * 1-5.".into()),
        "when" if automations::condition_valid(rest) => Ok(Schedule::When(rest.into())),
        "when" => Err("\"when\" must be battery<20, battery>80 or disk>90.".into()),
        _ => Err("a schedule is empty (by hand), every 2m, daily 09:00, weekdays 09:00, cron … or when ….".into()),
    }
}

/// The schedule as a badge shows it: "EVERY 2M", "WEEKDAYS 09:00", "BY HAND".
pub fn describe_schedule(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() || parse_schedule(s) == Ok(Schedule::Manual) {
        return "BY HAND".into();
    }
    s.to_uppercase()
}

impl Tripper {
    pub fn schedule(&self) -> Schedule {
        parse_schedule(&self.schedule).unwrap_or(Schedule::Manual)
    }

    fn folder(&self) -> PathBuf {
        dir().join(&self.id)
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.folder().join("runs")
    }

    /// The system prompt that goes before the agent's own.
    pub fn preamble(&self) -> String {
        let mut s = format!(
            "You are \"{}\", one of the person's Trippers: an agent they set up to run on its own. \
Nobody may be watching, so don't ask questions; do the job and reply with a short report of what you found or did.",
            self.name
        );
        if !self.description.trim().is_empty() {
            s.push_str(&format!(" Your purpose: {}.", self.description.trim().trim_end_matches('.')));
        }
        s.push_str(&format!("\n\nYour instructions:\n{}", self.prompt.trim()));
        s
    }

    /// What the run's request says.
    pub fn request(&self, trigger: &str) -> String {
        format!("[{}] Do your job now ({trigger}).", self.name)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A new id: the name in lowercase letters, and four hex digits from the clock.
fn new_id(name: &str) -> String {
    let mut slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    slug.truncate(24);
    let slug = slug.trim_end_matches('-');
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let tag = (fnv(&format!("{name}{nanos}{}", std::process::id())) & 0xffff) as u16;
    if slug.is_empty() { format!("tripper-{tag:04x}") } else { format!("{slug}-{tag:04x}") }
}

pub fn validate(t: &Tripper) -> Result<()> {
    if t.name.trim().is_empty() {
        bail!("give it a name.");
    }
    if t.prompt.trim().is_empty() {
        bail!("give it instructions (its prompt).");
    }
    if let Err(e) = parse_schedule(&t.schedule) {
        bail!("{e}");
    }
    Ok(())
}

/// Saves a tripper; one without an id gets a new one. Returns the id.
pub fn save(t: &mut Tripper) -> Result<String> {
    validate(t)?;
    if t.id.is_empty() {
        t.id = new_id(&t.name);
        t.created = timex::unix_now();
    } else if !valid_id(&t.id) {
        bail!("no tripper called \"{}\".", t.id);
    }
    let folder = t.folder();
    fs::create_dir_all(&folder).with_context(|| format!("can't create {}", folder.display()))?;
    fs::write(folder.join("tripper.toml"), toml::to_string(t)?)?;
    Ok(t.id.clone())
}

pub fn load(id: &str) -> Option<Tripper> {
    if !valid_id(id) {
        return None;
    }
    let mut t: Tripper = toml::from_str(&fs::read_to_string(dir().join(id).join("tripper.toml")).ok()?).ok()?;
    t.id = id.to_string();
    Some(t)
}

/// Finds one by id, or by name when that is unambiguous.
pub fn find(key: &str) -> Option<Tripper> {
    load(key).or_else(|| {
        let all = list();
        let hits: Vec<Tripper> = all.into_iter().filter(|t| t.name.eq_ignore_ascii_case(key.trim())).collect();
        (hits.len() == 1).then(|| hits[0].clone())
    })
}

/// Every tripper, oldest first.
pub fn list() -> Vec<Tripper> {
    let mut all: Vec<Tripper> =
        fs::read_dir(dir()).into_iter().flatten().flatten().filter_map(|e| load(e.file_name().to_str()?)).collect();
    all.sort_by(|a, b| a.created.cmp(&b.created).then(a.id.cmp(&b.id)));
    all
}

pub fn remove(id: &str) -> Result<()> {
    let Some(t) = load(id) else { bail!("no tripper called \"{id}\".") };
    fs::remove_dir_all(t.folder())?;
    Ok(())
}

/// One run, as its file says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunInfo {
    pub file: PathBuf,
    pub session: String,
    pub started: i64,
    pub trigger: String,
    /// `None` while it runs (or when it was cut off).
    pub ok: Option<bool>,
    pub answer: String,
    pub error: String,
    /// Waiting for the person's ok.
    pub paused: bool,
}

impl RunInfo {
    pub fn status(&self, running: bool) -> &'static str {
        match self.ok {
            Some(true) => "OK",
            Some(false) => "FAIL",
            None if self.paused && running => "NEEDS YOU",
            None if running => "RUNNING",
            None => "CUT OFF",
        }
    }
}

/// The header line a run's file starts with.
pub fn header(session: &str, trigger: &str, started: i64) -> String {
    serde_json::json!({"ev": "meta", "session": session, "trigger": trigger, "started": started}).to_string()
}

pub fn run_file(t: &Tripper, session: &str, started: i64) -> PathBuf {
    t.runs_dir().join(format!("{started:012}-{session}.jsonl"))
}

/// Reads one run's file: its header and how it ended.
pub fn read_run(path: &Path) -> Option<RunInfo> {
    let text = fs::read_to_string(path).ok()?;
    let mut info = RunInfo { file: path.to_path_buf(), ..Default::default() };
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        match v["ev"].as_str() {
            Some("meta") => {
                info.session = v["session"].as_str().unwrap_or("").into();
                info.trigger = v["trigger"].as_str().unwrap_or("").into();
                info.started = v["started"].as_i64().unwrap_or(0);
            }
            Some("confirm") => info.paused = true,
            Some("step") | Some("step_done") => info.paused = false,
            Some("done") => {
                info.ok = v["ok"].as_bool();
                info.answer = v["answer"].as_str().unwrap_or("").into();
                info.error = v["error"].as_str().unwrap_or("").into();
                info.paused = false;
            }
            _ => {}
        }
    }
    Some(info)
}

/// The events of a run after its header, as JSON lines.
pub fn run_events(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.contains("\"ev\":\"meta\""))
        .map(String::from)
        .collect()
}

/// Runs, newest first.
pub fn runs(t: &Tripper) -> Vec<RunInfo> {
    let mut files: Vec<PathBuf> = fs::read_dir(t.runs_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    files.reverse();
    files.iter().filter_map(|p| read_run(p)).collect()
}

/// Deletes all but the newest `KEEP_RUNS` runs.
pub fn prune(t: &Tripper) {
    for r in runs(t).into_iter().skip(KEEP_RUNS) {
        let _ = fs::remove_file(r.file);
    }
}

/// FNV-1a: a small stable hash, the same on every machine.
pub fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// A tripper's badge icon: a mirrored pixel glyph from its id. Each cell is 0 (empty), 1 (ink)
/// or 2 (accent). `n` is 5 or 7.
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub n: usize,
    pub cells: Vec<u8>,
}

impl Glyph {
    pub fn of(id: &str) -> Self {
        let mut h = fnv(id);
        let mut next = move || {
            // xorshift: enough bits for any grid from one seed.
            h ^= h << 13;
            h ^= h >> 7;
            h ^= h << 17;
            h
        };
        let n: usize = if next() & 1 == 0 { 5 } else { 7 };
        let half = n.div_ceil(2);
        let mut cells = vec![0u8; n * n];
        loop {
            for y in 0..n {
                for x in 0..half {
                    let r = next();
                    let on = r % 100 < 52;
                    let v = if !on {
                        0
                    } else if (r >> 8) % 100 < 18 {
                        2
                    } else {
                        1
                    };
                    cells[y * n + x] = v;
                    cells[y * n + (n - 1 - x)] = v;
                }
            }
            let filled = cells.iter().filter(|c| **c > 0).count();
            let middle = (0..n).any(|y| cells[y * n + n / 2] > 0);
            // Not too empty, not a block, and joined down the middle.
            if middle && filled >= n * n * 3 / 10 && filled <= n * n * 7 / 10 {
                break;
            }
        }
        if !cells.contains(&2) {
            // Every badge carries the one accent: the middle cell nearest the centre.
            let mid = n / 2;
            let y = (0..n).min_by_key(|y| y.abs_diff(mid) * 2 + usize::from(cells[y * n + mid] == 0)).unwrap_or(mid);
            cells[y * n + mid] = 2;
        }
        Glyph { n, cells }
    }

    pub fn at(&self, x: usize, y: usize) -> u8 {
        self.cells[y * self.n + x]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_read_and_describe() {
        assert_eq!(parse_schedule(""), Ok(Schedule::Manual));
        assert_eq!(parse_schedule("every 2m"), Ok(Schedule::Every(Duration::from_secs(120))));
        assert!(parse_schedule("every 30s").is_err());
        assert_eq!(parse_schedule("daily 09:05"), Ok(Schedule::Cron("5 9 * * *".into())));
        assert_eq!(parse_schedule("weekdays 18:00"), Ok(Schedule::Cron("0 18 * * 1-5".into())));
        assert_eq!(parse_schedule("cron */5 * * * *"), Ok(Schedule::Cron("*/5 * * * *".into())));
        assert_eq!(parse_schedule("when battery<20"), Ok(Schedule::When("battery<20".into())));
        assert!(parse_schedule("daily 25:00").is_err());
        assert!(parse_schedule("sometimes").is_err());
        assert_eq!(describe_schedule(""), "BY HAND");
        assert_eq!(describe_schedule("every 2m"), "EVERY 2M");
    }

    #[test]
    fn glyphs_are_stable_mirrored_and_carry_the_accent() {
        for id in ["morning-brief-1a2b", "disk-watch-0003", "x", "tripper-ffff"] {
            let g = Glyph::of(id);
            assert_eq!(g, Glyph::of(id));
            assert!(g.n == 5 || g.n == 7);
            for y in 0..g.n {
                for x in 0..g.n {
                    assert_eq!(g.at(x, y), g.at(g.n - 1 - x, y));
                }
            }
            assert!(g.cells.contains(&2));
        }
        assert_ne!(Glyph::of("a-0001").cells, Glyph::of("a-0002").cells);
    }

    #[test]
    fn ids_are_slugs() {
        let id = new_id("Morning Brief!");
        assert!(id.starts_with("morning-brief-") && valid_id(&id), "{id}");
        assert!(valid_id(&new_id("☃")));
        assert!(!valid_id("../x"));
    }

    #[test]
    fn a_run_file_reads_back() {
        let d = std::env::temp_dir().join(format!("trippers-test-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let f = d.join("000000000001-s.jsonl");
        let body = [
            header("s1", "by hand", 1),
            r#"{"ev":"step","label":"exec","detail":"ls","full":""}"#.into(),
            r#"{"ev":"confirm","label":"exec","detail":"rm x","kind":"deletes","title":"t","lines":[]}"#.into(),
        ];
        fs::write(&f, body.join("\n")).unwrap();
        let r = read_run(&f).unwrap();
        assert_eq!((r.session.as_str(), r.ok, r.paused), ("s1", None, true));
        assert_eq!(r.status(true), "NEEDS YOU");
        fs::write(
            &f,
            format!("{}\n{}", body.join("\n"), r#"{"ev":"done","ok":true,"answer":"hi","error":"","stats":null}"#),
        )
        .unwrap();
        let r = read_run(&f).unwrap();
        assert_eq!((r.ok, r.answer.as_str(), r.paused), (Some(true), "hi", false));
        assert_eq!(run_events(&f).len(), 3);
        let _ = fs::remove_dir_all(d);
    }
}
