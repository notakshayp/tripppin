//! Desktop apps: finding what's installed (from `.desktop` entries) and opening one full
//! screen in the session, checked by its window appearing in sway's tree.

use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long an app gets to show its first window before it counts as still starting.
const WINDOW_WAIT: Duration = Duration::from_secs(120);

/// One launchable app.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The file name without `.desktop` (`chromium`, `org.gnome.Calculator`).
    pub id: String,
    pub name: String,
    /// The command, with the field codes (`%U`, `%f`…) removed.
    pub exec: String,
}

fn dirs() -> Vec<PathBuf> {
    let mut d = vec![PathBuf::from("/usr/share/applications"), PathBuf::from("/usr/local/share/applications")];
    if let Some(home) = std::env::var_os("HOME") {
        d.push(PathBuf::from(home).join(".local/share/applications"));
    }
    d.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    if let Some(home) = std::env::var_os("HOME") {
        d.push(PathBuf::from(home).join(".local/share/flatpak/exports/share/applications"));
    }
    d
}

/// Every app with a visible launcher entry.
pub fn entries() -> Vec<Entry> {
    let mut out: Vec<Entry> = dirs()
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|f| parse(&f.path()))
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out.dedup_by(|a, b| a.id == b.id);
    out
}

/// Reads a `.desktop` file's main section; `None` for hidden entries and non-apps.
pub fn parse(path: &Path) -> Option<Entry> {
    if path.extension()? != "desktop" {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let id = path.file_stem()?.to_string_lossy().into_owned();
    parse_text(&id, &text)
}

fn parse_text(id: &str, text: &str) -> Option<Entry> {
    let (mut name, mut exec, mut app, mut hidden) = (None, None, false, false);
    let mut main = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        if !main {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "Name" => name = Some(v.trim().to_string()),
            "Exec" => exec = Some(clean_exec(v)),
            "Type" => app = v.trim() == "Application",
            "NoDisplay" | "Hidden" => hidden |= v.trim() == "true",
            _ => {}
        }
    }
    (app && !hidden).then_some(Entry { id: id.to_string(), name: name?, exec: exec.filter(|e| !e.is_empty())? })
}

/// Drops the desktop-entry field codes, which only mean something to a file manager.
fn clean_exec(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|w| !(w.len() == 2 && w.starts_with('%')))
        .collect::<Vec<_>>()
        .join(" ")
        .replace("%%", "%")
}

/// The apps that `packages` installed, from apk's file lists.
pub fn of_packages(packages: &[String]) -> Vec<Entry> {
    let mut out = Vec::new();
    for p in packages {
        let Ok(o) = crate::quiet::run(crate::quiet::command("apk").args(["info", "-qL", p]), Duration::from_secs(20))
        else {
            continue;
        };
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let line = line.trim();
            if line.starts_with("usr/share/applications/")
                && let Some(e) = parse(&Path::new("/").join(line))
                && !out.contains(&e)
            {
                out.push(e);
            }
        }
    }
    out
}

/// The installed app `query` names: its id or name exactly, else the one that contains it.
pub fn find(query: &str) -> Result<Entry, String> {
    pick(&entries(), query)
}

fn pick(all: &[Entry], query: &str) -> Result<Entry, String> {
    let q = query.trim().to_lowercase();
    let exact = all.iter().find(|e| {
        e.id.to_lowercase() == q || e.name.to_lowercase() == q || e.id.to_lowercase().ends_with(&format!(".{q}"))
    });
    if let Some(e) = exact {
        return Ok(e.clone());
    }
    let near: Vec<&Entry> =
        all.iter().filter(|e| e.id.to_lowercase().contains(&q) || e.name.to_lowercase().contains(&q)).collect();
    match near.as_slice() {
        [one] => Ok((*one).clone()),
        [] if all.is_empty() => Err("no apps with a window are installed yet. Install one with pkg_add.".into()),
        [] => Err(format!(
            "no installed app matches \"{query}\". Installed apps: {}. Install it with pkg_add if it's missing.",
            all.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(", ")
        )),
        many => Err(format!(
            "\"{query}\" matches several apps: {}. Use one of these names.",
            many.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Opens `e` in the session and waits for its window. `Ok` says it's on screen.
pub fn open(e: &Entry) -> Result<String, String> {
    use crate::daemon::env_var;
    if env_var("SWAYSOCK").is_none()
        && env_var("HYPRLAND_INSTANCE_SIGNATURE").is_none()
        && env_var("WAYLAND_DISPLAY").is_none()
    {
        return Err("there's no screen session here (this is a text console), so apps can't open.".into());
    }
    use std::os::unix::process::CommandExt;
    if let Some(done) = focus_existing(e) {
        return Ok(done);
    }
    let before = window_pids().unwrap_or_default();
    // Its messages go to a log (a pipe nobody reads would stall a chatty app).
    let log_dir = crate::paths::cache_dir().join("apps");
    let _ = std::fs::create_dir_all(&log_dir);
    let log_path = log_dir.join(format!("{}.log", e.id));
    let log = std::fs::File::create(&log_path).map_err(|err| format!("couldn't start {}: {err}", e.name))?;
    // Its own process group, so it outlives trip; the session's environment comes with it.
    let mut child = std::process::Command::new("sh")
        .args(["-c", &format!("exec {}", e.exec)])
        .envs(crate::daemon::session_env())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()
        .map_err(|err| format!("couldn't start {}: {err}", e.name))?;
    let start = Instant::now();
    let mut launcher_done = false;
    let outcome = loop {
        std::thread::sleep(Duration::from_millis(500));
        if window_pids().is_some_and(|now| now.difference(&before).next().is_some()) {
            break Ok(format!("{} is open on screen (its window appeared).", e.name));
        }
        if !launcher_done && let Ok(Some(status)) = child.try_wait() {
            if !status.success() {
                let err = std::fs::read_to_string(&log_path).unwrap_or_default();
                let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
                break Err(format!(
                    "{} stopped straight away ({status}){}",
                    e.name,
                    if last.is_empty() { String::new() } else { format!(": {last}") }
                ));
            }
            // A launcher script that started the real program and left: keep watching.
            launcher_done = true;
        }
        // A launcher that handed over to an instance already running (a browser's own
        // single-instance check): that instance's window counts.
        if launcher_done && let Some(done) = focus_existing(e) {
            break Ok(done);
        }
        if start.elapsed() >= WINDOW_WAIT {
            break if launcher_done {
                Err(format!("{} started but no window appeared in {} seconds.", e.name, WINDOW_WAIT.as_secs()))
            } else {
                // Still running: a slow first start, not a failure.
                Ok(format!("{} is running but still starting; its window will appear.", e.name))
            };
        }
    };
    // Reap it whenever it ends, without holding anything up.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    outcome
}

/// One window sway shows: its process and what the app calls itself.
struct Window {
    pid: u64,
    app: String,
}

fn windows() -> Option<Vec<Window>> {
    if crate::daemon::env_var("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        let out =
            crate::quiet::run(crate::quiet::command("hyprctl").args(["clients", "-j"]), Duration::from_secs(5)).ok()?;
        return Some(hypr_windows(&serde_json::from_slice::<Value>(&out.stdout).ok()?));
    }
    let out =
        crate::quiet::run(crate::quiet::command("swaymsg").args(["-t", "get_tree", "-r"]), Duration::from_secs(5))
            .ok()?;
    let tree: Value = serde_json::from_slice(&out.stdout).ok()?;
    let mut all = Vec::new();
    collect(&tree, &mut all);
    Some(all)
}

/// Windows from `hyprctl clients -j`.
fn hypr_windows(clients: &Value) -> Vec<Window> {
    clients
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let pid = c.get("pid")?.as_u64()?;
            let app = c.get("class").and_then(Value::as_str).unwrap_or("").to_lowercase();
            Some(Window { pid, app })
        })
        .collect()
}

/// The process ids of every window sway shows.
fn window_pids() -> Option<HashSet<u64>> {
    Some(windows()?.into_iter().map(|w| w.pid).collect())
}

fn collect(node: &Value, out: &mut Vec<Window>) {
    if let Some(pid) = node.get("pid").and_then(Value::as_u64) {
        let app = node
            .get("app_id")
            .and_then(Value::as_str)
            .or_else(|| node.pointer("/window_properties/class").and_then(Value::as_str))
            .unwrap_or("")
            .to_lowercase();
        out.push(Window { pid, app });
    }
    for key in ["nodes", "floating_nodes"] {
        for child in node.get(key).and_then(Value::as_array).into_iter().flatten() {
            collect(child, out);
        }
    }
}

/// Whether a window belongs to `e`: its app id names the entry or its program.
fn is_of(w: &Window, e: &Entry) -> bool {
    let program = e.exec.split_whitespace().next().unwrap_or("").rsplit('/').next().unwrap_or("").to_lowercase();
    let id = e.id.to_lowercase();
    !w.app.is_empty()
        && (w.app == id || w.app == program || id.ends_with(&format!(".{}", w.app)) || program.starts_with(&w.app))
}

/// Brings `e`'s window to the front when it already has one.
fn focus_existing(e: &Entry) -> Option<String> {
    let w = windows()?.into_iter().find(|w| is_of(w, e))?;
    let mut cmd = if crate::daemon::env_var("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        let mut c = crate::quiet::command("hyprctl");
        c.args(["dispatch", "focuswindow", &format!("pid:{}", w.pid)]);
        c
    } else {
        let mut c = crate::quiet::command("swaymsg");
        c.arg(format!("[pid={}] focus, fullscreen enable", w.pid));
        c
    };
    let _ = crate::quiet::run(&mut cmd, Duration::from_secs(5));
    Some(format!("{} was already open; it's in front now.", e.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_desktop_entries() {
        let e = parse_text(
            "chromium",
            "[Desktop Entry]\nType=Application\nName=Chromium\nExec=chromium-browser %U\n\n[Desktop Action new]\nName=New Window\nExec=chromium-browser --new-window\n",
        )
        .unwrap();
        assert_eq!(e, Entry { id: "chromium".into(), name: "Chromium".into(), exec: "chromium-browser".into() });
        assert!(parse_text("x", "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n").is_none());
        assert!(parse_text("x", "[Desktop Entry]\nType=Link\nName=X\nExec=x\n").is_none());
    }

    #[test]
    fn picks_the_app_meant() {
        let all = vec![
            Entry { id: "chromium".into(), name: "Chromium".into(), exec: "chromium-browser".into() },
            Entry { id: "firefox".into(), name: "Firefox".into(), exec: "firefox".into() },
            Entry { id: "org.gnome.Calculator".into(), name: "Calculator".into(), exec: "gnome-calculator".into() },
        ];
        assert_eq!(pick(&all, "Chromium").unwrap().id, "chromium");
        assert_eq!(pick(&all, "calculator").unwrap().id, "org.gnome.Calculator");
        assert_eq!(pick(&all, "fire").unwrap().id, "firefox");
        assert!(pick(&all, "vlc").unwrap_err().contains("Installed apps: Chromium, Firefox, Calculator"));
        assert!(pick(&[], "vlc").unwrap_err().contains("no apps"));
    }

    #[test]
    fn reads_hyprland_clients() {
        let w = hypr_windows(&serde_json::json!([{"pid": 5, "class": "VLC"}, {"class": "x"}]));
        assert_eq!(w.len(), 1);
        assert_eq!((w[0].pid, w[0].app.as_str()), (5, "vlc"));
    }

    #[test]
    fn collects_window_pids_from_the_tree() {
        let tree = serde_json::json!({"nodes": [{"nodes": [{"pid": 10, "app_id": "Chromium"},
            {"floating_nodes": [{"pid": 11, "window_properties": {"class": "Firefox"}}]}]}]});
        let mut w = Vec::new();
        collect(&tree, &mut w);
        assert_eq!(w.iter().map(|w| (w.pid, w.app.as_str())).collect::<Vec<_>>(), [(10, "chromium"), (11, "firefox")]);
        let chromium = Entry { id: "chromium".into(), name: "Chromium".into(), exec: "chromium-browser".into() };
        assert!(is_of(&w[0], &chromium) && !is_of(&w[1], &chromium));
        let calc =
            Entry { id: "org.gnome.Calculator".into(), name: "Calculator".into(), exec: "gnome-calculator".into() };
        assert!(is_of(&Window { pid: 1, app: "gnome-calculator".into() }, &calc));
        assert!(!is_of(&Window { pid: 1, app: String::new() }, &calc));
    }
}
