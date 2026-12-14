//! Hyprland over its IPC sockets: plain text in, JSON out. Requests go to `.socket.sock`
//! (one connection per request), events arrive as `name>>data` lines on `.socket2.sock`.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Client {
    pub address: String,
    pub class: String,
    pub title: String,
    pub workspace: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Class and title of the focused window, `None` on an empty desktop.
    pub active: Option<(String, String)>,
    /// The focused workspace.
    pub workspace: i64,
    /// Workspace ids that exist.
    pub workspaces: Vec<i64>,
    pub clients: Vec<Client>,
}

pub(super) fn socket(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    Some(PathBuf::from(dir).join("hypr").join(sig).join(name))
}

/// Sends one request and returns the reply.
pub fn request(cmd: &str) -> std::io::Result<String> {
    let path = socket(".socket.sock").ok_or_else(|| std::io::Error::other("not running under Hyprland"))?;
    let mut s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.write_all(cmd.as_bytes())?;
    let mut out = String::new();
    s.read_to_string(&mut out)?;
    Ok(out)
}

/// The focused monitor's width in logical pixels.
pub fn monitor_width() -> Option<f32> {
    parse_monitor_width(&request("j/monitors").ok()?)
}

pub fn parse_monitor_width(s: &str) -> Option<f32> {
    let v = json(s);
    let all = v.as_array()?;
    let m = all.iter().find(|m| m["focused"].as_bool().unwrap_or(false)).or_else(|| all.first())?;
    let scale = m["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
    Some((m["width"].as_f64()? / scale) as f32)
}

/// `hyprctl dispatch <args>`.
pub fn dispatch(args: &str) {
    let _ = request(&format!("dispatch {args}"));
}

/// Everything the bar and dock need, in four quick requests.
pub fn snapshot() -> Option<Snapshot> {
    Some(Snapshot {
        active: parse_active(&request("j/activewindow").ok()?),
        workspace: parse_active_workspace(&request("j/activeworkspace").ok()?),
        workspaces: parse_workspaces(&request("j/workspaces").ok()?),
        clients: parse_clients(&request("j/clients").ok()?),
    })
}

fn json(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

/// `{}` when nothing is focused.
pub fn parse_active(s: &str) -> Option<(String, String)> {
    let v = json(s);
    let class = text(&v, "class");
    (!class.is_empty()).then(|| (class, text(&v, "title")))
}

pub fn parse_active_workspace(s: &str) -> i64 {
    json(s)["id"].as_i64().unwrap_or(1)
}

/// Keep the first five numeric shortcuts in their physical positions even when
/// Hyprland drops an empty desktop between occupied ones.
pub fn visible_desktops(mut ids: Vec<i64>, current: i64) -> Vec<i64> {
    ids.push(current);
    ids.retain(|i| *i > 0);
    let end = ids.iter().copied().max().unwrap_or(1).min(5);
    ids.extend(1..=end);
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[test]
fn desktop_gaps_keep_shortcut_positions() {
    assert_eq!(visible_desktops(vec![1, 3], 3), vec![1, 2, 3]);
    assert_eq!(visible_desktops(vec![-1, 42], 1), vec![1, 2, 3, 4, 5, 42]);
}

/// Ids of the real workspaces (special ones, like the scratchpad, have negative ids).
pub fn parse_workspaces(s: &str) -> Vec<i64> {
    let mut ids: Vec<i64> =
        json(s).as_array().into_iter().flatten().filter_map(|w| w["id"].as_i64()).filter(|id| *id > 0).collect();
    ids.sort_unstable();
    ids
}

/// Windows that are open and have shown themselves.
pub fn parse_clients(s: &str) -> Vec<Client> {
    json(s)
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["mapped"].as_bool().unwrap_or(true))
        .map(|c| Client {
            address: text(c, "address"),
            class: canon_class(&text(c, "class"), &text(c, "title")),
            title: text(c, "title"),
            workspace: c["workspace"]["id"].as_i64().unwrap_or(0),
        })
        .filter(|c| !c.class.is_empty())
        .collect()
}

/// Our own apps open windows with no class (or the program's name), so they are told apart by
/// their title, and given the class their dock pin uses.
pub fn canon_class(class: &str, title: &str) -> String {
    if !class.is_empty() && class != "tripppin-desktop" {
        return class.to_string();
    }
    let first = title.split_whitespace().next().unwrap_or_default().to_lowercase();
    match first.as_str() {
        "ask" => "tripppin-ask",
        "files" => "tripppin-files",
        "trippers" => "tripppin-trippers",
        "apps" => "tripppin-apps",
        "settings" => "tripppin-settings",
        "install" => "tripppin-installer",
        _ => return class.to_string(),
    }
    .to_string()
}

/// Brings an app to the screen: its window if it is open (switching to its desktop, and
/// bringing it back if it was minimised), otherwise `exec`; and when starting it opened nothing
/// here because the app keeps one window that lives on another desktop, that one.
pub fn open_or_focus(exec: &str, class: &str) {
    let clients = || request("j/clients").map(|s| parse_clients(&s)).unwrap_or_default();
    let here = || parse_active_workspace(&request("j/activeworkspace").unwrap_or_default());
    let mine = |all: &[Client]| -> Vec<Client> {
        all.iter().filter(|c| !class.is_empty() && c.class.eq_ignore_ascii_case(class)).cloned().collect()
    };
    let found = mine(&clients());
    if !found.is_empty() {
        let ws = here();
        let pick = found.iter().find(|c| c.workspace == ws).or_else(|| found.iter().find(|c| c.workspace > 0));
        match pick {
            Some(c) => dispatch(&format!("focuswindow address:{}", c.address)),
            None => {
                let c = &found[0];
                dispatch(&format!("movetoworkspace {ws},address:{}", c.address));
                dispatch(&format!("focuswindow address:{}", c.address));
            }
        }
        return;
    }
    if exec.is_empty() {
        return;
    }
    dispatch(&format!("exec {exec}"));
    if class.is_empty() {
        return;
    }
    // A new window opens on this desktop (or follows the tile limit); one that was already
    // there under another desktop is switched to.
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(400));
        let found = mine(&clients());
        if let Some(c) = found.iter().find(|c| c.workspace > 0) {
            if c.workspace != here() {
                dispatch(&format!("focuswindow address:{}", c.address));
            }
            return;
        }
    }
}

/// Events that change what the bar or dock shows.
pub fn relevant(line: &str) -> bool {
    let name = line.split(">>").next().unwrap_or_default();
    matches!(
        name,
        "workspace"
            | "workspacev2"
            | "focusedmon"
            | "activewindow"
            | "activewindowv2"
            | "openwindow"
            | "closewindow"
            | "movewindow"
            | "movewindowv2"
            | "createworkspace"
            | "destroyworkspace"
            | "windowtitle"
            | "windowtitlev2"
    )
}

/// Blocks, calling `on` for every relevant event; reconnects when the socket goes away.
/// Returns when `on` returns false.
pub fn listen(mut on: impl FnMut() -> bool) {
    listen_lines(|line| !relevant(line) || on());
}

/// Blocks, calling `on` with every event line (`name>>data`); reconnects when the socket goes
/// away. Returns when `on` returns false.
pub fn listen_lines(mut on: impl FnMut(&str) -> bool) {
    loop {
        if let Some(path) = socket(".socket2.sock")
            && let Ok(s) = UnixStream::connect(path)
        {
            for line in BufReader::new(s).lines().map_while(Result::ok) {
                if !on(&line) {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_focused_window() {
        let w = r#"{"address":"0x1","mapped":true,"class":"firefox","title":"Example - Mozilla Firefox"}"#;
        assert_eq!(parse_active(w), Some(("firefox".into(), "Example - Mozilla Firefox".into())));
        assert_eq!(parse_active("{}"), None);
        assert_eq!(parse_active("Invalid"), None);
    }

    #[test]
    fn reads_workspaces_and_skips_special_ones() {
        let w = r#"[{"id":2,"name":"2"},{"id":-99,"name":"special:magic"},{"id":1,"name":"1"}]"#;
        assert_eq!(parse_workspaces(w), vec![1, 2]);
        assert_eq!(parse_active_workspace(r#"{"id":3,"name":"3"}"#), 3);
        assert_eq!(parse_active_workspace(""), 1);
    }

    #[test]
    fn reads_clients_and_skips_unmapped_ones() {
        let c = r#"[
            {"mapped":true,"class":"firefox","title":"a","workspace":{"id":1,"name":"1"}},
            {"mapped":false,"class":"ghost","title":"b","workspace":{"id":1,"name":"1"}},
            {"mapped":true,"class":"","title":"c","workspace":{"id":2,"name":"2"}},
            {"mapped":true,"class":"Code","title":"d","workspace":{"id":2,"name":"2"}}
        ]"#;
        let got = parse_clients(c);
        assert_eq!(got.len(), 2);
        assert_eq!(got[1], Client { address: String::new(), class: "Code".into(), title: "d".into(), workspace: 2 });
    }

    #[test]
    fn reads_the_monitor_width_in_logical_pixels() {
        let m = r#"[{"width":1920,"scale":1.0,"focused":false},{"width":2880,"scale":2.0,"focused":true}]"#;
        assert_eq!(parse_monitor_width(m), Some(1440.0));
        assert_eq!(parse_monitor_width("[]"), None);
    }

    #[test]
    fn picks_the_events_that_matter() {
        assert!(relevant("activewindow>>firefox,Example"));
        assert!(relevant("openwindow>>80a,1,firefox,Firefox"));
        assert!(!relevant("submap>>x"));
        assert!(!relevant("mousemoved>>1,2"));
    }
}
