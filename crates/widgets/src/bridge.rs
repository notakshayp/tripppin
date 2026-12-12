//! The other side of `window.tripppin`: what a page may ask for, checked against the widget's
//! permissions. Nothing here runs a command that is not declared in `widget.json`.

use crate::policy;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use trip::diag;
use trip::webwidget::Permissions;
use webkit6::prelude::*;
use webkit6::{UserContentManager, WebView, gio, glib};

/// A command gets this long.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Quotes text as a JavaScript string literal.
pub fn lit(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Runs `code` in the page.
pub fn js(view: &WebView, code: &str) {
    view.evaluate_javascript(code, None, None, None::<&gio::Cancellable>, |_| {});
}

pub fn push(view: &WebView, name: &str, text: &str) {
    js(view, &format!("window.tripppin&&tripppin._push({},{})", lit(name), lit(text)));
}

/// Runs the declared command `name` off the UI thread and hands its output to `done`.
pub fn run_declared(perms: &Permissions, name: &str, done: impl FnOnce(Result<String, String>) + 'static) {
    let Some(cmd) = perms.commands.iter().find(|c| c.name == name).map(|c| c.cmd.clone()) else {
        let known: Vec<&str> = perms.commands.iter().map(|c| c.name.as_str()).collect();
        done(Err(format!(
            "no command named \"{name}\" is declared in permissions.commands (declared: {})",
            known.join(", ")
        )));
        return;
    };
    let cmd_name = name.to_string();
    glib::spawn_future_local(async move {
        let t0 = Instant::now();
        let out = gio::spawn_blocking(move || trip::widgets::run_raw(&cmd, TIMEOUT)).await;
        if diag::enabled() {
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            if ms >= 50.0 || diag::verbose() {
                diag::log("widgets", "CMD", &cmd_name, &format!("dur={ms:.1}ms ok={}", matches!(out, Ok(Some(_)))));
            }
        }
        match out {
            Ok(Some(text)) => done(Ok(text)),
            _ => done(Err("the command could not run".into())),
        }
    });
}

/// Starts the commands that have `every_secs` and the `tick`; each runs now, then on its interval.
pub fn start_sources(
    view: &WebView,
    perms: &Permissions,
    refresh_secs: Option<u64>,
    timers: &RefCell<Vec<glib::SourceId>>,
) {
    for t in timers.borrow_mut().drain(..) {
        t.remove();
    }
    for c in perms.commands.iter().filter(|c| c.every_secs.is_some() && !trip::webwidget::is_action_command(&c.cmd)) {
        let every = c.every_secs.unwrap_or(60).max(trip::webwidget::MIN_EVERY_SECS) as u32;
        let busy = Rc::new(Cell::new(false));
        let go = {
            let (view, perms, name, busy) = (view.clone(), perms.clone(), c.name.clone(), busy);
            move || {
                if busy.replace(true) {
                    return;
                }
                let (view, name, busy) = (view.clone(), name.clone(), busy.clone());
                run_declared(&perms, &name.clone(), move |r| {
                    busy.set(false);
                    if let Ok(text) = r {
                        push(&view, &name, &text);
                    }
                });
            }
        };
        go();
        timers.borrow_mut().push(glib::timeout_add_seconds_local(every, move || {
            go();
            glib::ControlFlow::Continue
        }));
    }
    if let Some(secs) = refresh_secs {
        let view = view.clone();
        timers.borrow_mut().push(glib::timeout_add_seconds_local(secs.max(5) as u32, move || {
            push(&view, "tick", "");
            glib::ControlFlow::Continue
        }));
    }
}

/// Listens to the page's messages. `perms` is shared so a reload with new permissions applies.
pub fn listen(ucm: &UserContentManager, view: &WebView, title: &str, perms: Rc<RefCell<Permissions>>) {
    let weak = view.downgrade();
    let title = title.to_string();
    ucm.connect_script_message_received(Some("trip"), move |_, value| {
        let Some(view) = weak.upgrade() else { return };
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(&value.to_str()) else { return };
        let id = msg["id"].as_u64().unwrap_or(0);
        let reply = {
            let view = view.clone();
            move |r: Result<String, String>| {
                if id == 0 {
                    return;
                }
                let (ok, text) = match r {
                    Ok(t) => (true, t),
                    Err(e) => (false, e),
                };
                js(&view, &format!("tripppin._reply({id},{ok},{})", lit(&text)));
            }
        };
        match msg["kind"].as_str().unwrap_or("") {
            "run" => run_declared(&perms.borrow(), msg["name"].as_str().unwrap_or(""), reply),
            "fetch" => {
                let url = msg["url"].as_str().unwrap_or("").to_string();
                let net = perms.borrow().net.clone();
                if let Err(e) = check_url(&url, &net) {
                    reply(Err(e));
                    return;
                }
                glib::spawn_future_local(async move {
                    match gio::spawn_blocking(move || fetch(&url, &net)).await {
                        Ok(r) => reply(r),
                        Err(_) => reply(Err("the request failed".into())),
                    }
                });
            }
            "open" => open(msg["target"].as_str().unwrap_or("")),
            "notify" => notify(&title, msg["text"].as_str().unwrap_or("")),
            _ => {}
        }
    });
}

/// `Ok` when the address is http(s) on a declared host.
pub fn check_url(url: &str, net: &[String]) -> Result<(), String> {
    let host = policy::url_host(url).ok_or("only http(s) addresses can be fetched")?;
    if policy::host_allowed(&host, net) {
        Ok(())
    } else {
        Err(format!("{host} is not in this widget's permissions.net (declared: {})", net.join(", ")))
    }
}

/// GET with redirects followed by hand, so every hop is checked against the allowlist.
fn fetch(url: &str, net: &[String]) -> Result<String, String> {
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
        return resp.body_mut().with_config().limit(1_000_000).read_to_string().map_err(|e| e.to_string());
    }
    Err("too many redirects".into())
}

fn absolute(loc: &str, base: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let origin: String = base.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
    if loc.starts_with('/') { format!("{origin}{loc}") } else { format!("{origin}/{loc}") }
}

fn detached(program: &str, args: &[&str]) {
    let (program, args): (String, Vec<String>) = (program.into(), args.iter().map(|s| s.to_string()).collect());
    std::thread::spawn(move || {
        let _ = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

fn open(target: &str) {
    let target = target.trim();
    if target.is_empty() || target.len() > 500 {
        return;
    }
    if target.starts_with("https://") || target.starts_with("http://") {
        detached("xdg-open", &[target]);
        return;
    }
    let name = target.to_string();
    std::thread::spawn(move || {
        if let Ok(app) = trip::apps::find(&name) {
            let _ = trip::apps::open(&app);
        }
    });
}

fn notify(title: &str, text: &str) {
    let text: String = text.chars().take(300).collect();
    if !text.is_empty() {
        detached("notify-send", &["-a", "Tripppin", title, &text]);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn relative_redirects_stay_on_the_host() {
        assert_eq!(super::absolute("/b?x=1", "https://a.com/x/y"), "https://a.com/b?x=1");
        assert_eq!(super::absolute("https://c.com/", "https://a.com/x"), "https://c.com/");
        assert!(super::check_url("https://a.com@b.com/", &["a.com".into()]).is_err());
    }
}
