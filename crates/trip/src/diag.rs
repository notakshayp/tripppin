//! OS-level debug log and profiler (`TRIPPPIN_DEBUG=1` or `~/.config/tripppin/debug`).
//!
//! Zero cost when off (one atomic check, refreshed once a second so `trip debug on/off` takes
//! effect in already-running `tripppin-desktop` and `tripppin-widgets` processes immediately).
//! Logs go to `$XDG_RUNTIME_DIR/tripppin-debug/os-loop.log` with a 2 MiB rotation cap.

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
    if let Ok(v) = std::env::var("TRIPPPIN_DEBUG") {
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
    if let Some(run) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(run).join("tripppin-debug");
    }
    let user_run = PathBuf::from(format!("/run/user/{}", crate::quiet::my_uid()));
    if user_run.is_dir() {
        return user_run.join("tripppin-debug");
    }
    PathBuf::from("/tmp").join("tripppin-debug")
}

pub fn log_path() -> PathBuf {
    log_dir().join("os-loop.log")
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
    let clean = |s: &str| s.replace(['\n', '\r'], " ");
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

pub fn clear_logs() -> io::Result<()> {
    let dir = log_dir();
    for name in ["os-loop.log", "os-loop.log.1"] {
        let p = dir.join(name);
        if p.exists() {
            fs::remove_file(p)?;
        }
    }
    Ok(())
}

pub fn tail(lines: usize) -> String {
    let path = log_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return String::new();
    };
    let all: Vec<&str> = text.lines().collect();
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
