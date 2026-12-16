//! Runs a native widget's data sources: a command, a fetch from an allowed host, or the clock.
//! Blocking; the desktop calls it from a worker thread, never from the UI thread.

use crate::timex;
use crate::widgetspec::{Builtin, Format, How, Source, at_path};
use serde_json::{Value, json};
use std::time::Duration;

/// A command or a fetch gets this long.
pub const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: u64 = 1_000_000;

/// The host name of an http(s) address, lower case.
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?.to_lowercase();
    (!host.is_empty()).then_some(host)
}

/// A host matches an allowed name exactly or as a sub-domain.
pub fn host_allowed(host: &str, net: &[String]) -> bool {
    net.iter().any(|d| host == d || host.ends_with(&format!(".{d}")))
}

/// `Ok` when the address is http(s) on a declared host.
pub fn check_url(url: &str, net: &[String]) -> Result<(), String> {
    let host = url_host(url).ok_or("only http(s) addresses can be fetched")?;
    if host_allowed(&host, net) {
        Ok(())
    } else {
        Err(format!("{host} is not in this widget's permissions.net (declared: {})", net.join(", ")))
    }
}

fn absolute(loc: &str, base: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let origin: String = base.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
    if loc.starts_with('/') { format!("{origin}{loc}") } else { format!("{origin}/{loc}") }
}

/// GET with redirects followed by hand, so every hop is checked against the allow-list.
pub fn fetch(url: &str, net: &[String]) -> Result<String, String> {
    use ureq::tls::{RootCerts, TlsConfig};
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .user_agent("tripppin-widget")
        .build()
        .into();
    let mut url = url.to_string();
    for _ in 0..4 {
        check_url(&url, net)?;
        let mut resp = agent.get(&url).call().map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status)
            && let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok())
        {
            url = absolute(loc, &url);
            continue;
        }
        if status >= 400 {
            return Err(format!("HTTP {status}"));
        }
        return resp.body_mut().with_config().limit(MAX_BODY).read_to_string().map_err(|e| e.to_string());
    }
    Err("too many redirects".into())
}

/// "monday" -> "Mon".
fn cap3(s: &str) -> String {
    let mut c = s.chars().take(3);
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn cap_initial(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The clock as data, including a short `date` and a full `long_date`.
pub fn time_value(t: &timex::Local) -> Value {
    let wd = cap3(timex::WEEKDAYS[t.weekday as usize % 7]);
    let mo = cap3(timex::MONTHS[(t.month as usize + 11) % 12]);
    let day_number = timex::days_from_civil(t.year, t.month, t.day);
    let thursday = day_number + 3 - i64::from(t.weekday);
    let (week_year, _, _) = timex::civil_from_days(thursday);
    let week = (thursday - timex::days_from_civil(week_year, 1, 1)) / 7 + 1;
    let year_start = timex::days_from_civil(t.year, 1, 1);
    let next_year = timex::days_from_civil(t.year + 1, 1, 1);
    let week_progress = (t.weekday + 1) * 100 / 7;
    json!({
        "hhmm": t.hhmm(),
        "hh": format!("{:02}", t.hour),
        "mm": format!("{:02}", t.min),
        "ss": format!("{:02}", t.sec),
        "weekday": wd,
        "day": format!("{:02}", t.day),
        "month": mo,
        "year": t.year,
        "day_of_year": day_number - year_start + 1,
        "days_left": next_year - day_number - 1,
        "year_progress": (day_number - year_start + 1) * 100 / (next_year - year_start),
        "week": week,
        "week_progress": week_progress,
        "weekday_number": t.weekday + 1,
        "date": format!("{wd} {:02} {mo}", t.day),
        "long_date": format!("{} {} {}", cap_initial(timex::WEEKDAYS[t.weekday as usize % 7]), t.day,
            cap_initial(timex::MONTHS[(t.month as usize + 11) % 12])),
    })
}

/// Linux reports memory in KiB. Use MemAvailable to account for reclaimable cache.
fn memory_value(meminfo: &str) -> Result<Value, String> {
    let field = |key: &str| {
        meminfo.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name == key).then(|| value.split_whitespace().next()?.parse::<u64>().ok()).flatten()
        })
    };
    let total = field("MemTotal").filter(|n| *n > 0).ok_or("memory total unavailable")?;
    let available = field("MemAvailable").ok_or("available memory unavailable")?.min(total);
    let used = total - available;
    let percent = ((used as f64 / total as f64) * 100.0).round() as u64;
    Ok(json!({
        "percent": percent,
        "used": format!("{:.1} GiB", used as f64 / 1_048_576.0),
        "available": format!("{:.1} GiB", available as f64 / 1_048_576.0),
        "total": format!("{:.1} GiB", total as f64 / 1_048_576.0)
    }))
}

/// Read the first system battery exposed by Linux power_supply.
fn battery_value() -> Value {
    let mut supplies: Vec<_> = std::fs::read_dir("/sys/class/power_supply")
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    supplies.sort();
    for path in supplies {
        let read = |name: &str| std::fs::read_to_string(path.join(name)).ok().map(|s| s.trim().to_string());
        if read("type").as_deref() != Some("Battery") {
            continue;
        }
        let Some(percent) = read("capacity").and_then(|v| v.parse::<u64>().ok()).filter(|v| *v <= 100) else {
            continue;
        };
        return json!({"percent": percent, "status": read("status").unwrap_or_else(|| "Unknown".into()),
            "level": format!("{percent}%")});
    }
    json!({"percent": 0, "status": "No battery detected", "level": "Unavailable"})
}

/// Read root filesystem usage with fixed arguments and no shell.
fn disk_value() -> Result<Value, String> {
    let output = std::process::Command::new("df").args(["-Pk", "/"]).output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("filesystem usage unavailable".into());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<_> = text.lines().last().ok_or("empty filesystem usage")?.split_whitespace().collect();
    if fields.len() < 6 {
        return Err("invalid filesystem usage".into());
    }
    let total = fields[1].parse::<u64>().map_err(|e| e.to_string())?;
    let available = fields[3].parse::<u64>().map_err(|e| e.to_string())?;
    let percent = fields[4].trim_end_matches('%').parse::<u64>().map_err(|e| e.to_string())?.min(100);
    Ok(json!({"percent": percent, "available": format!("{:.1} GiB", available as f64 / 1_048_576.0),
        "total": format!("{:.1} GiB", total as f64 / 1_048_576.0)}))
}

/// Text from a command or a fetch, as data.
pub fn shape(text: &str, format: Format, path: Option<&str>) -> Result<Value, String> {
    let t = text.trim();
    let mut v = match format {
        Format::Text => Value::String(t.to_string()),
        Format::Lines => Value::Array(t.lines().map(str::trim).filter(|l| !l.is_empty()).map(Value::from).collect()),
        Format::Json => serde_json::from_str(t).map_err(|e| format!("the output is not JSON ({e})"))?,
        Format::Auto => match t.chars().next() {
            Some('{' | '[') => serde_json::from_str(t).unwrap_or_else(|_| Value::String(t.to_string())),
            _ => Value::String(t.to_string()),
        },
    };
    if let Some(p) = path {
        if !v.is_object() && !v.is_array() {
            v = serde_json::from_str(t).map_err(|_| format!("path \"{p}\" needs JSON, but the output is not JSON"))?;
        }
        v = at_path(&v, p).ok_or_else(|| format!("nothing at path \"{p}\" in the output"))?;
    }
    Ok(v)
}

fn now() -> timex::Local {
    static CLOCK: std::sync::OnceLock<std::sync::Mutex<timex::Clock>> = std::sync::OnceLock::new();
    let c = CLOCK.get_or_init(|| std::sync::Mutex::new(timex::Clock::new()));
    c.lock().map(|mut c| c.now()).unwrap_or_else(|e| e.into_inner().now())
}

/// Sample Linux's cumulative CPU counters and retain the last 24 real readings.
fn cpu_sample() -> Result<Value, String> {
    use std::collections::VecDeque;
    use std::sync::{Mutex, OnceLock};
    type History = (Option<(u64, u64)>, VecDeque<u64>);
    static SAMPLES: OnceLock<Mutex<History>> = OnceLock::new();
    let stat = std::fs::read_to_string("/proc/stat").map_err(|e| e.to_string())?;
    let mut fields = stat.lines().next().ok_or("empty /proc/stat")?.split_whitespace();
    if fields.next() != Some("cpu") {
        return Err("missing CPU counters".into());
    }
    // guest and guest_nice are already included in user and nice.
    let ticks: Vec<u64> = fields.take(8).map(str::parse).collect::<Result<_, _>>().map_err(|e| format!("{e}"))?;
    if ticks.len() < 4 {
        return Err("incomplete CPU counters".into());
    }
    let total = ticks.iter().sum::<u64>();
    let idle = ticks[3] + ticks.get(4).copied().unwrap_or(0);
    let mut samples = SAMPLES.get_or_init(|| Mutex::new((None, VecDeque::new()))).lock().map_err(|e| e.to_string())?;
    let percent = samples.0.and_then(|(old_total, old_idle)| {
        let delta = total.checked_sub(old_total)?;
        let idle_delta = idle.checked_sub(old_idle)?;
        (delta > 0).then(|| (100.0 * (delta.saturating_sub(idle_delta)) as f64 / delta as f64).round() as u64)
    });
    samples.0 = Some((total, idle));
    if let Some(p) = percent {
        samples.1.push_back(p.min(100));
        if samples.1.len() > 24 {
            samples.1.pop_front();
        }
    }
    let load = percent.map_or_else(|| "Measuring…".to_string(), |p| format!("{p}% load"));
    Ok(json!({"percent": percent, "load": load, "history": samples.1}))
}

/// Reads a source once.
pub fn read(src: &Source, net: &[String]) -> Result<Value, String> {
    match &src.how {
        How::Builtin(Builtin::Battery) => Ok(battery_value()),
        How::Builtin(Builtin::Memory) => {
            memory_value(&std::fs::read_to_string("/proc/meminfo").map_err(|e| e.to_string())?)
        }
        How::Builtin(Builtin::Disk) => disk_value(),
        How::Builtin(Builtin::Time) => Ok(time_value(&now())),
        How::Builtin(Builtin::Cpu) => cpu_sample(),
        How::Builtin(Builtin::Trippers) => {
            let mut items: Vec<Value> = crate::trippers::list()
                .into_iter()
                .map(|t| {
                    let schedule = if t.schedule.trim().is_empty() { "By hand".to_string() } else { t.schedule };
                    json!({"name": t.name, "schedule": schedule})
                })
                .collect();
            if items.is_empty() {
                items.push(json!({"name": "No trippers yet", "schedule": ""}));
            }
            Ok(json!({"items": items}))
        }
        How::Cmd(cmd) => {
            let out = crate::widgets::run_raw(cmd, TIMEOUT).ok_or("the command could not run")?;
            shape(&out, src.format, src.path.as_deref())
        }
        How::Fetch(url) => shape(&fetch(url, net)?, src.format, src.path.as_deref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_output() {
        assert_eq!(shape(" 42\n", Format::Auto, None).unwrap(), json!("42"));
        assert_eq!(shape("a\n\nb\n", Format::Lines, None).unwrap(), json!(["a", "b"]));
        assert_eq!(shape("{\"a\":{\"b\":[1,2]}}", Format::Auto, Some("a.b.1")).unwrap(), json!(2));
        assert!(shape("nope", Format::Json, None).is_err());
        assert!(shape("{\"a\":1}", Format::Auto, Some("b")).unwrap_err().contains("nothing at path"));
        assert!(shape("x", Format::Auto, Some("b")).unwrap_err().contains("JSON"));
    }

    #[test]
    fn urls_follow_the_allow_list() {
        let net = vec!["wttr.in".to_string()];
        assert!(check_url("https://wttr.in/?format=3", &net).is_ok());
        assert!(check_url("https://a.wttr.in/", &net).is_ok());
        assert!(check_url("https://evil.com/wttr.in", &net).unwrap_err().contains("evil.com"));
        assert!(check_url("https://wttr.in@evil.com/", &net).is_err());
        assert!(check_url("file:///etc/passwd", &net).is_err());
        assert_eq!(absolute("/x", "https://a.com/b/c"), "https://a.com/x");
    }

    #[test]
    fn the_clock_is_data() {
        let t = timex::from_unix(timex::days_from_civil(2026, 12, 7) * 86400 + 9 * 3600 + 5 * 60);
        let v = time_value(&t);
        assert_eq!(v["hhmm"], "09:05");
        assert_eq!(v["date"], "Mon 07 Dec");
        assert_eq!(v["week"], 50);
        assert_eq!(v["week_progress"], 14);
        assert_eq!(v["days_left"], 24);
        let leap_end = time_value(&timex::from_unix(timex::days_from_civil(2024, 12, 31) * 86400));
        assert_eq!(leap_end["year_progress"], 100);
        assert_eq!(leap_end["day_of_year"], 366);
        assert_eq!(leap_end["days_left"], 0);
    }

    #[test]
    fn memory_accounts_for_available_cache() {
        let v = memory_value("MemTotal: 1048576 kB\nMemAvailable: 262144 kB\n").unwrap();
        assert_eq!(v["percent"], 75);
        assert_eq!(v["used"], "0.8 GiB");
        assert!(memory_value("MemTotal: 0 kB").is_err());
    }
}
