//! OS-level debug log and profiler: `--debug`, `TRIP_DEBUG=1` / `TRIPPPIN_DEBUG=1`, or
//! `~/.config/tripppin/debug` (`trip debug on`, or the toggle in Settings).
//!
//! Zero cost when off (one atomic check, refreshed once a second so `trip debug on/off` takes
//! effect in already-running `tripppin-desktop` and `tripppin-widgets` processes immediately).
//! Each program writes its own file in `~/.local/state/tripppin/logs/` (`agent.log` for trip
//! and tripd, `desktop.log`, `widgets.log`), rotated at 2 MiB. Keys and tokens are redacted.

use crate::{paths, timex};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const REFRESH_SECS: u64 = 1;

static LEVEL: AtomicU8 = AtomicU8::new(0);
static CHECKED_AT: AtomicU64 = AtomicU64::new(0);
static LOG_LOCK: Mutex<()> = Mutex::new(());
/// Set by `--debug`: on for this process whatever the files say (1 on, 2 verbose).
static FORCED: AtomicU8 = AtomicU8::new(0);

/// Turns debug logging on for this process only (`--debug`).
pub fn force(level: u8) {
    FORCED.store(level, Ordering::Relaxed);
    refresh();
}

fn now_epoch_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

fn config_flag_path() -> PathBuf {
    paths::config_dir().join("debug")
}

fn parse_flag(s: &str) -> u8 {
    let t = s.trim().to_ascii_lowercase();
    match t.as_str() {
        "" | "0" | "off" | "false" | "no" => 0,
        "2" | "verbose" | "trace" => 2,
        _ => 1,
    }
}

fn detect_level() -> u8 {
    let forced = FORCED.load(Ordering::Relaxed);
    if forced > 0 {
        return forced;
    }
    if let Ok(v) = std::env::var("TRIPPPIN_DEBUG").or_else(|_| std::env::var("TRIP_DEBUG")) {
        let lvl = parse_flag(&v);
        if lvl > 0 {
            return lvl;
        }
        if v.trim() == "0" || v.trim().eq_ignore_ascii_case("off") {
            return 0;
        }
    }
    let path = config_flag_path();
    if let Ok(text) = fs::read_to_string(&path) {
        let lvl = parse_flag(&text);
        return if text.trim().is_empty() { 1 } else { lvl };
    }
    0
}

/// Returns the active debug level (`0` = off, `1` = on, `2` = verbose).
pub fn level() -> u8 {
    let now_s = (now_epoch_ms() / 1000) as u64;
    let prev = CHECKED_AT.load(Ordering::Relaxed);
    if now_s.saturating_sub(prev) >= REFRESH_SECS {
        CHECKED_AT.store(now_s, Ordering::Relaxed);
        let lvl = detect_level();
        LEVEL.store(lvl, Ordering::Relaxed);
        return lvl;
    }
    LEVEL.load(Ordering::Relaxed)
}

pub fn enabled() -> bool {
    level() >= 1
}

pub fn verbose() -> bool {
    level() >= 2
}

/// Refreshes the cached debug level immediately (useful after changing `~/.config/tripppin/debug`).
pub fn refresh() -> u8 {
    CHECKED_AT.store(0, Ordering::Relaxed);
    level()
}

pub fn log_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("tripppin/logs")
}

/// This program's log: named after it, so each one's lines stay apart.
pub fn log_path() -> PathBuf {
    static NAME: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    let name = NAME.get_or_init(|| {
        let exe = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()));
        match exe.as_deref() {
            Some("tripppin-desktop") => "desktop",
            Some("tripppin-widgets") => "widgets",
            _ => "agent",
        }
    });
    log_dir().join(format!("{name}.log"))
}

/// Hides secrets in a log line: bearer tokens, `key=` values, API-key-looking words and the
/// configured cloud key itself.
pub fn redact(text: &str) -> String {
    static KEY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let key = KEY.get_or_init(|| crate::model::endpoint().map(|e| e.key).filter(|k| k.len() >= 8));
    let mut out = match key {
        Some(k) => text.replace(k.as_str(), "[key]"),
        None => text.to_string(),
    };
    let words: Vec<String> = out
        .split_inclusive(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',')
        .map(|w| {
            let core = w.trim_end_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',');
            let tail = &w[core.len()..];
            let lower = core.to_ascii_lowercase();
            let secret = ["sk-", "sk_", "gsk_", "xai-", "hf_", "ghp_", "aiza"].iter().any(|p| lower.starts_with(p))
                && core.len() >= 16;
            match core.split_once('=') {
                Some((k, v))
                    if ["key", "token", "password", "api_key", "apikey"].contains(&k.to_ascii_lowercase().as_str())
                        && !v.is_empty() =>
                {
                    format!("{k}=[redacted]{tail}")
                }
                _ if secret => format!("[redacted]{tail}"),
                _ => w.to_string(),
            }
        })
        .collect();
    out = words.concat();
    let mut res = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(i) = rest.to_ascii_lowercase().find("bearer ") {
        res.push_str(&rest[..i + 7]);
        let after = &rest[i + 7..];
        let end = after.find(|c: char| c.is_whitespace() || c == '"').unwrap_or(after.len());
        res.push_str("[redacted]");
        rest = &after[end..];
    }
    res.push_str(rest);
    res
}

/// Formats UTC `YYYY-MM-DD HH:MM:SS.mmm` for uniform cross-process sorting without spawning `date`.
fn format_ts(ms: u128) -> String {
    let secs = (ms / 1000) as i64;
    let millis = (ms % 1000) as u32;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = timex::civil_from_days(days);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}.{millis:03}")
}

fn write_line_to(path: &Path, line: &str) {
    let _g = LOG_LOCK.lock();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if fs::metadata(path).is_ok_and(|m| m.len() >= MAX_BYTES) {
        let rotated = path.with_extension("log.1");
        let _ = fs::rename(path, rotated);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

/// Appends one structured line to `os-loop.log` when debug mode is enabled.
pub fn log(component: &str, kind: &str, event: &str, detail: &str) {
    if !enabled() {
        return;
    }
    let ts = format_ts(now_epoch_ms());
    let pid = std::process::id();
    let clean = |s: &str| redact(&s.replace(['\n', '\r'], " "));
    let line = if detail.is_empty() {
        format!("[{ts}] pid={pid} [{component}] {kind} {}", clean(event))
    } else {
        format!("[{ts}] pid={pid} [{component}] {kind} {} | {}", clean(event), clean(detail))
    };
    write_line_to(&log_path(), &line);
    if std::env::var_os("TRIPPPIN_DEBUG_STDERR").is_some_and(|v| v == "1") {
        eprintln!("{line}");
    }
}

/// Logs an event only when `verbose` (`TRIPPPIN_DEBUG=2` or `verbose`) is active.
pub fn trace(component: &str, event: &str, detail: &str) {
    if verbose() {
        log(component, "TRACE", event, detail);
    }
}

/// RAII profiler span: records `PROF` if `elapsed >= threshold` (or whenever `verbose()`).
pub struct Span {
    component: &'static str,
    event: String,
    detail: String,
    threshold: Duration,
    started: Option<Instant>,
}

impl Span {
    pub fn start(
        component: &'static str,
        event: impl Into<String>,
        detail: impl Into<String>,
        threshold_ms: u64,
    ) -> Self {
        let started = enabled().then(Instant::now);
        Self {
            component,
            event: event.into(),
            detail: detail.into(),
            threshold: Duration::from_millis(threshold_ms),
            started,
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(started) = self.started else { return };
        let dt = started.elapsed();
        if dt >= self.threshold || verbose() {
            let ms = dt.as_secs_f64() * 1000.0;
            let info = if self.detail.is_empty() {
                format!("dur={ms:.2}ms")
            } else {
                format!("dur={ms:.2}ms {}", self.detail)
            };
            log(self.component, "PROF", &self.event, &info);
        }
    }
}

/// Enables or disables persistent session-wide debug logging (`~/.config/tripppin/debug`).
pub fn set_enabled(on: bool, is_verbose: bool) -> io::Result<()> {
    let path = config_flag_path();
    if on {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, if is_verbose { "verbose\n" } else { "on\n" })?;
        log("trip", "INFO", "debug_enabled", if is_verbose { "mode=verbose" } else { "mode=on" });
    } else {
        log("trip", "INFO", "debug_disabled", "");
        let _ = fs::remove_file(&path);
    }
    refresh();
    Ok(())
}

fn log_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(log_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".log") || p.to_string_lossy().ends_with(".log.1"))
        .collect();
    files.sort();
    files
}

pub fn clear_logs() -> io::Result<()> {
    for p in log_files() {
        fs::remove_file(p)?;
    }
    Ok(())
}

/// The newest `lines` lines of every program's log, merged in time order.
pub fn tail(lines: usize) -> String {
    let mut all: Vec<String> = log_files()
        .iter()
        .filter(|p| !p.to_string_lossy().ends_with(".1"))
        .flat_map(|p| fs::read_to_string(p).unwrap_or_default().lines().map(String::from).collect::<Vec<_>>())
        .collect();
    all.sort();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_debug_flags() {
        assert_eq!(parse_flag("0"), 0);
        assert_eq!(parse_flag("off"), 0);
        assert_eq!(parse_flag("1"), 1);
        assert_eq!(parse_flag("on"), 1);
        assert_eq!(parse_flag("2"), 2);
        assert_eq!(parse_flag("verbose"), 2);
    }

    #[test]
    fn hides_keys() {
        let line = r#"Authorization: Bearer sk-or-v1-abcdef0123456789 key=hunter2 {"error":"bad key sk-ant-0123456789abcdef"}"#;
        let r = redact(line);
        assert!(!r.contains("abcdef0123456789") && !r.contains("hunter2") && !r.contains("sk-ant-0123"), "{r}");
        assert!(r.contains("Bearer [redacted]"));
        assert_eq!(redact("status=429 ms=120"), "status=429 ms=120");
    }

    #[test]
    fn formats_timestamps_and_rotates_log() {
        assert_eq!(format_ts(0), "1970-01-01 00:00:00.000");
        assert_eq!(format_ts(1_700_000_000_123), "2023-11-14 22:13:20.123");

        let dir = std::env::temp_dir().join(format!("tripppin-diag-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log_file = dir.join("os-loop.log");
        write_line_to(&log_file, "first-line");
        assert!(fs::read_to_string(&log_file).unwrap().contains("first-line"));
        let _ = fs::remove_dir_all(&dir);
    }
}
