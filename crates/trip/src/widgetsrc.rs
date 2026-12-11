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

/// The clock as data: `hhmm`, `hh`, `mm`, `ss`, `weekday` (Mon), `day`, `month` (Dec), `year`, `date` (Mon 07 Dec).
pub fn time_value(t: &timex::Local) -> Value {
    let wd = cap3(timex::WEEKDAYS[t.weekday as usize % 7]);
    let mo = cap3(timex::MONTHS[(t.month as usize + 11) % 12]);
    json!({
        "hhmm": t.hhmm(),
        "hh": format!("{:02}", t.hour),
        "mm": format!("{:02}", t.min),
        "ss": format!("{:02}", t.sec),
        "weekday": wd,
        "day": format!("{:02}", t.day),
        "month": mo,
        "year": t.year,
        "date": format!("{wd} {:02} {mo}", t.day),
    })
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

/// Reads a source once.
pub fn read(src: &Source, net: &[String]) -> Result<Value, String> {
    match &src.how {
        How::Builtin(Builtin::Time) => Ok(time_value(&now())),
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
    }
}
