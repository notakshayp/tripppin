//! The rules the host enforces, kept free of GTK so they can be tested anywhere: which hosts a
//! widget may reach, which files it may read, the page's security policy, and the design
//! assets served to every page.

/// The host of an http(s) URL, lower case, without user info or port.
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    // `user@host` is how URLs hide the real host from a naive check: refuse it outright.
    if authority.contains('@') {
        return None;
    }
    let host = authority.split(':').next()?.to_lowercase();
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then_some(host)
}

/// Whether `host` is one of the declared hosts or a sub-domain of one.
pub fn host_allowed(host: &str, net: &[String]) -> bool {
    net.iter().any(|n| host == n || host.ends_with(&format!(".{n}")))
}

/// A relative path inside a widget folder, or `None` when it tries to leave it.
pub fn safe_rel(path: &str) -> Option<String> {
    let p = path.split(['?', '#']).next().unwrap_or("").trim_start_matches('/');
    let p = if p.is_empty() { "index.html" } else { p };
    let ok = p.split('/').all(|seg| {
        !seg.is_empty()
            && !seg.starts_with('.')
            && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    });
    ok.then(|| p.to_string())
}

pub fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// The page's Content-Security-Policy: it can load its own files and the declared hosts, and
/// can't use `eval`, frames or plug-ins.
pub fn csp(net: &[String]) -> String {
    let hosts: String = net.iter().map(|h| format!(" https://{h} https://*.{h}")).collect();
    format!(
        "default-src tripppin: data: blob:; script-src tripppin: 'unsafe-inline'{hosts}; \
style-src tripppin: 'unsafe-inline'; img-src tripppin: data: blob:{hosts}; font-src tripppin: data:; \
media-src tripppin: data: blob:{hosts}; connect-src tripppin:{hosts}; object-src 'none'; base-uri 'none'; \
form-action 'none'; frame-src 'none'"
    )
}

/// The saved theme in `appearance.json` text ("dark" when unreadable).
pub fn theme_of(json: &str) -> &'static str {
    match serde_json::from_str::<serde_json::Value>(json).ok().as_ref().and_then(|v| v["mode"].as_str()) {
        Some("light") => "light",
        _ => "dark",
    }
}

/// The saved signal colour index (0..6) in `appearance.json`.
pub fn signal_index_of(json: &str) -> usize {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|v| v["signal"].as_u64())
        .map(|i| (i as usize).min(trip::idle::SIGNALS.len() - 1))
        .unwrap_or(trip::idle::DEFAULT_SIGNAL)
}

/// (`--signal`, `--on-signal`) CSS hex pair for `(theme, signal_index)`.
pub fn signal_colors(theme: &str, index: usize) -> (&'static str, &'static str) {
    match index {
        1 => ("#3ddc84", "#0c0c0c"),
        2 => ("#3b5bdb", "#ffffff"),
        3 => ("#fcc419", "#0c0c0c"),
        4 if theme == "light" => ("#121212", "#f4f2ed"),
        4 => ("#e8e4dc", "#0c0c0c"),
        trip::idle::DEFAULT_SIGNAL if theme == "light" => ("#246744", "#f7faf7"),
        trip::idle::DEFAULT_SIGNAL => ("#89d7ae", "#131514"),
        _ => ("#ff5a1f", "#0c0c0c"),
    }
}

/// Parses `(theme, signal_index)` from `appearance.json` text.
pub fn look_of(json: &str) -> (&'static str, usize) {
    (theme_of(json), signal_index_of(json))
}

/// Puts `head` as the first thing inside `<head>` (or in front of everything without one).
pub fn inject(html: &str, head: &str) -> String {
    let low = html.to_lowercase();
    if let Some(i) = low.find("<head")
        && let Some(close) = low[i..].find('>')
    {
        let at = i + close + 1;
        return format!("{}{}{}", &html[..at], head, &html[at..]);
    }
    if let Some(i) = low.find("<html")
        && let Some(close) = low[i..].find('>')
    {
        let at = i + close + 1;
        return format!("{}<head>{}</head>{}", &html[..at], head, &html[at..]);
    }
    format!("{head}{html}")
}

/// The `--wt`, `--wt-bold` and `--case` style declarations for the saved font weight and case.
pub fn type_vars(json: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let (wt, bold) = match v["weight"].as_str() {
        Some("medium") => (500, 700),
        Some("bold") => (600, 800),
        _ => (400, 600),
    };
    let case = if v["case"].as_str() == Some("upper") { "uppercase" } else { "none" };
    let sans = "\"Inter\", system-ui, sans-serif";
    let mono = "\"JetBrains Mono\", ui-monospace, monospace";
    let (ui, lab) = match v["family"].as_str() {
        Some("mixed") => (sans, mono),
        Some("mono") => (mono, mono),
        _ => (sans, sans),
    };
    format!(
        "s.style.setProperty('--wt','{wt}');s.style.setProperty('--wt-bold','{bold}');s.style.setProperty('--case','{case}');s.style.setProperty('--ui',`{ui}`);s.style.setProperty('--lab',`{lab}`);"
    )
}

/// What goes at the top of every widget page: the policy, the theme, the design CSS and the bridge.
pub fn head(net: &[String], theme: &str, signal: usize) -> String {
    let (sig, on_sig) = signal_colors(theme, signal);
    let tv = type_vars(&std::fs::read_to_string(trip::paths::config_dir().join("appearance.json")).unwrap_or_default());
    format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">\
<script>(function(){{var s=document.documentElement;s.dataset.theme='{theme}';s.style.setProperty('--signal','{sig}');s.style.setProperty('--on-signal','{on_sig}');{tv}}})();</script>\
<link rel=\"stylesheet\" href=\"/_/tripppin.css\"><script src=\"/_/bridge.js\"></script>",
        csp(net).replace('"', "&quot;")
    )
}

pub const CSS: &str = include_str!("../assets/tripppin.css");
pub const BRIDGE_JS: &str = include_str!("../assets/bridge.js");
pub const INTER: &[u8] = include_bytes!("../assets/Inter.ttf");
pub const MONO: &[u8] = include_bytes!("../assets/JetBrainsMono.ttf");

/// A built-in asset for `/_/<name>`.
pub fn asset(name: &str) -> Option<&'static [u8]> {
    match name {
        "tripppin.css" => Some(CSS.as_bytes()),
        "bridge.js" => Some(BRIDGE_JS.as_bytes()),
        "fonts/Inter.ttf" => Some(INTER),
        "fonts/JetBrainsMono.ttf" => Some(MONO),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_parsed_strictly() {
        assert_eq!(url_host("https://Api.Example.com:8443/x?y=1").as_deref(), Some("api.example.com"));
        assert_eq!(url_host("http://wttr.in").as_deref(), Some("wttr.in"));
        assert_eq!(url_host("https://good.com@evil.com/"), None);
        assert_eq!(url_host("file:///etc/passwd"), None);
        assert_eq!(url_host("ftp://x.com"), None);
        assert_eq!(url_host("https:///x"), None);
    }

    #[test]
    fn allowlist_matches_hosts_and_subdomains_only() {
        let net = vec!["wttr.in".to_string()];
        assert!(host_allowed("wttr.in", &net));
        assert!(host_allowed("a.wttr.in", &net));
        assert!(!host_allowed("evilwttr.in", &net));
        assert!(!host_allowed("wttr.in.evil.com", &net));
        assert!(!host_allowed("x.com", &[]));
    }

    #[test]
    fn paths_cannot_leave_the_folder() {
        assert_eq!(safe_rel("/").as_deref(), Some("index.html"));
        assert_eq!(safe_rel("/app.js?v=1").as_deref(), Some("app.js"));
        assert_eq!(safe_rel("/img/a.png").as_deref(), Some("img/a.png"));
        assert_eq!(safe_rel("/../secret"), None);
        assert_eq!(safe_rel("/a/../../b"), None);
        assert_eq!(safe_rel("/.widget.json.tmp"), None);
        assert_eq!(safe_rel("/a//b"), None);
    }

    #[test]
    fn head_goes_first_and_policy_blocks_eval() {
        let out = inject("<!doctype html><html><head><title>x</title></head><body></body></html>", "<b>H</b>");
        assert!(out.contains("<head><b>H</b><title>"));
        assert_eq!(inject("<p>x</p>", "H"), "H<p>x</p>");
        let c = csp(&["wttr.in".into()]);
        assert!(!c.contains("unsafe-eval") && c.contains("https://*.wttr.in") && c.contains("frame-src 'none'"));
        assert_eq!(theme_of("{\"mode\":\"light\"}"), "light");
        assert_eq!(theme_of("nonsense"), "dark");
        assert_eq!(look_of("{\"mode\":\"light\",\"signal\":2}"), ("light", 2));
        assert_eq!(signal_colors("light", 4), ("#121212", "#f4f2ed"));
        assert!(head(&[], "light", 1).contains("#3ddc84"));
    }

    #[test]
    fn web_widgets_follow_the_desktop_and_respect_saved_choices() {
        assert_eq!(look_of("{}"), ("dark", trip::idle::DEFAULT_SIGNAL));
        assert_eq!(signal_colors("light", trip::idle::DEFAULT_SIGNAL), ("#246744", "#f7faf7"));
        assert_eq!(signal_colors("dark", trip::idle::DEFAULT_SIGNAL), ("#89d7ae", "#131514"));
        assert!(type_vars("{}").contains("'--case','none'"));
        let legacy = type_vars(r#"{"family":"mixed","case":"upper"}"#);
        assert!(legacy.contains("JetBrains Mono") && legacy.contains("'--case','uppercase'"));
    }

    #[test]
    fn assets_exist() {
        for a in ["tripppin.css", "bridge.js", "fonts/Inter.ttf", "fonts/JetBrainsMono.ttf"] {
            assert!(asset(a).is_some_and(|b| !b.is_empty()), "{a}");
        }
        assert!(asset("../x").is_none());
    }
}
