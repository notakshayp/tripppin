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

/// Everything the bar and dock need.
pub fn snapshot() -> Option<Snapshot> {
    let active = parse_active(&request("j/activewindow").ok()?);
    let workspace = parse_active_workspace(&request("j/activeworkspace").ok()?);
    let clients = parse_clients(&request("j/clients").ok()?);
    let workspaces = client_desktops(&clients);
    Some(Snapshot { active, workspace, workspaces, clients })
}

/// Widget hosts can occupy a workspace without a user window.
pub fn client_desktops(clients: &[Client]) -> Vec<i64> {
    let mut ids: Vec<_> = clients
        .iter()
        .filter(|c| c.workspace > 0 && !c.class.to_lowercase().starts_with("tripppin-widgets"))
        .map(|c| c.workspace)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Display numbers follow the order of visible desktops. Dispatch retains the workspace ID.
pub fn desktop_number(ids: &[i64], id: i64) -> Option<usize> {
    ids.iter().position(|&n| n == id).map(|i| i + 1)
}

/// Resolve a one-based display number to its compositor workspace ID.
pub fn desktop_at(ids: &[i64], number: usize) -> Option<i64> {
    number.checked_sub(1).and_then(|i| ids.get(i).copied())
}

/// Resolve the next ordinal only when it is exactly one past the visible desktops.
pub fn desktop_target(ids: &[i64], number: usize) -> Option<Option<i64>> {
    if let Some(id) = desktop_at(ids, number) {
        Some(Some(id))
    } else if number == ids.len() + 1 {
        Some(None)
    } else {
        None
    }
}

/// Choose an ID beyond all compositor workspaces, including hidden widget workspaces.
pub fn next_unused_id(ids: &[i64], raw: &str) -> Option<i64> {
    let value = json(raw);
    let occupied = value.as_array().into_iter().flatten().filter_map(|w| w["id"].as_i64());
    ids.iter().copied().chain(occupied).filter(|&id| id > 0).max().unwrap_or(0).checked_add(1)
}

pub fn new_desktop_id(ids: &[i64]) -> Option<i64> {
    next_unused_id(ids, &request("j/workspaces").ok()?)
}

/// User-created empty desktops are shared with the overview for this session.
fn pinned_path() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| std::path::PathBuf::from(d).join("tripppin-desktops.json"))
}

pub fn pinned_desktops() -> Vec<i64> {
    pinned_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Vec<i64>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|&id| id > 0)
        .collect()
}

pub fn save_pinned_desktops(ids: &[i64]) {
    if let Some(path) = pinned_path()
        && let Ok(data) = serde_json::to_vec(ids)
    {
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&temp, data).is_ok() {
            let _ = std::fs::rename(temp, path);
        }
    }
}

#[cfg(test)]
mod desktop_number_tests {
    use super::*;

    #[test]
    fn numbers_are_contiguous_and_keep_real_ids() {
        let ids = visible_desktops(vec![9, 3, 1, -99, 3], 3);
        assert_eq!(ids, vec![1, 3, 9]);
        assert_eq!(desktop_number(&ids, 3), Some(2));
        assert_eq!(desktop_number(&ids, 9), Some(3));
        assert_eq!(desktop_number(&ids, 7), None);
        assert_eq!(desktop_at(&ids, 2), Some(3));
        assert_eq!(desktop_at(&ids, 3), Some(9));
        assert_eq!(desktop_at(&ids, 0), None);
        assert_eq!(desktop_at(&ids, 4), None);
    }

    #[test]
    fn next_number_creates_an_unused_id_without_exposing_hidden_workspaces() {
        let ids = vec![1, 3];
        assert_eq!(desktop_target(&ids, 2), Some(Some(3)));
        assert_eq!(desktop_target(&ids, 3), Some(None));
        assert_eq!(desktop_target(&ids, 4), None);
        assert_eq!(desktop_target(&ids, 0), None);
        assert_eq!(next_unused_id(&ids, r#"[{"id":1},{"id":3},{"id":8},{"id":-99}]"#), Some(9));
        assert_eq!(next_unused_id(&ids, "[]"), Some(4));
        assert_eq!(next_unused_id(&[i64::MAX], "[]"), None);
    }

    #[test]
    fn widget_hosts_do_not_create_desktops() {
        let clients = parse_clients(
            r#"[{"class":"firefox","workspace":{"id":3}},
            {"class":"tripppin-widgets","workspace":{"id":8}},
            {"class":"tripppin-widgets-web","workspace":{"id":9}},
            {"class":"kitty","workspace":{"id":3}},
            {"class":"kitty","workspace":{"id":-99}}]"#,
        );
        assert_eq!(client_desktops(&clients), vec![3]);
    }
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

/// A number is a workspace address. Gaps do not represent empty desktops.
pub fn visible_desktops(mut ids: Vec<i64>, current: i64) -> Vec<i64> {
    ids.push(current);
    ids.retain(|id| *id > 0);
    ids.sort_unstable();
    ids.dedup();
    ids
}
#[test]
fn no_phantom_desktops() {
    assert_eq!(visible_desktops(vec![3], 3), vec![3]);
    assert_eq!(visible_desktops(vec![1, 3, -99], 3), vec![1, 3]);
    assert_eq!(visible_desktops(vec![], 4), vec![4]);
}

/// Ids of the real workspaces (special ones, like the scratchpad, have negative ids).
#[cfg(test)]
pub fn parse_workspaces(s: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = json(s)
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["windows"].as_u64() != Some(0))
        .filter_map(|w| w["id"].as_i64())
        .filter(|id| *id > 0)
        .collect();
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
