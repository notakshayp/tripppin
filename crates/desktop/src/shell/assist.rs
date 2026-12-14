//! Shortcut assist: hold Super for a moment and every Super combo is listed. The list is read
//! from the Hyprland config (the image's, then the person's own), so it is never out of date.
//!
//! Hyprland tells the shell when Super goes down and up (`bindn`/`bindrn` on the key, which run
//! `tripppin-desktop shell --assist down|up`); the shell shows the list after a short hold.

use crate::kit::{self, El};
use crate::theme::{Palette, label_font};
use iced::widget::{Space, column, container, mouse_area, row, text};
use iced::{Alignment, Background, Color, Length, Padding};
use std::collections::HashMap;

pub struct Group {
    pub name: &'static str,
    pub rows: Vec<(String, String)>,
}

/// Read once per press. A disabled guide never arms a timer.
pub fn hold() -> Option<std::time::Duration> {
    let input = std::fs::read_to_string(trip::paths::config_dir().join("input.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .unwrap_or_default();
    input["shortcut_assist"]
        .as_bool()
        .unwrap_or(true)
        .then(|| std::time::Duration::from_millis(input["assist_ms"].as_u64().unwrap_or(800).clamp(400, 2000)))
}

/// The groups of Super combos in the image's config and the person's own.
pub fn load() -> Vec<Group> {
    let own = trip::paths::config_dir().join("hyprland.conf");
    let confs: Vec<String> = [std::path::PathBuf::from("/etc/tripppin/hyprland.conf"), own]
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect();
    groups(&confs.join("\n"))
}

struct Bind {
    mods: Vec<String>,
    keys: Vec<String>,
    desc: String,
    group: usize,
}

const NAMES: [&str; 4] = ["APPS AND TOOLS", "WINDOWS", "DESKTOPS", "OTHER"];

fn key_name(k: &str) -> String {
    match k.to_lowercase().as_str() {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "comma" => ",".into(),
        "period" => ".".into(),
        "return" => "ENTER".into(),
        "mouse:272" => "LEFT-DRAG".into(),
        "mouse:273" => "RIGHT-DRAG".into(),
        o => o.to_uppercase(),
    }
}

fn describe(disp: &str, arg: &str) -> (String, usize) {
    match disp {
        "exec" => {
            let cmd = arg.strip_prefix("tripppin-desktop ").unwrap_or(arg);
            let view = arg.contains("--overview") || arg.contains("--layouts") || arg.contains("--focus");
            (format!("Run {}", cmd.rsplit('/').next().unwrap_or(cmd)), usize::from(view))
        }
        "workspace" | "movetoworkspace" | "movetoworkspacesilent" => (format!("{disp} {arg}"), 2),
        "movewindow" if arg.is_empty() => ("Drag to move a window".into(), 1),
        "resizewindow" => ("Drag to resize a window".into(), 1),
        "killactive" | "togglefloating" | "fullscreen" | "movefocus" | "movewindow" | "cyclenext"
        | "bringactivetotop" => (format!("{disp} {arg}").trim().to_string(), 1),
        _ => (format!("{disp} {arg}").trim().to_string(), 3),
    }
}

/// The key list of a row: runs of digits are joined ("1–5").
fn keys_text(keys: &[String]) -> String {
    let nums: Vec<u32> = keys.iter().filter_map(|k| k.parse().ok()).collect();
    if keys.len() > 2 && nums.len() == keys.len() && nums.windows(2).all(|w| w[1] == w[0] + 1) {
        return format!("{}–{}", keys[0], keys[keys.len() - 1]);
    }
    keys.join(" ")
}

pub fn groups(conf: &str) -> Vec<Group> {
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut binds: Vec<Bind> = Vec::new();
    for line in conf.lines() {
        let Some((lhs, rhs)) = line.trim().split_once('=') else { continue };
        let (lhs, rhs) = (lhs.trim(), rhs.trim());
        if lhs.starts_with('$') {
            vars.insert(lhs.to_string(), rhs.to_string());
            continue;
        }
        let mut rhs = rhs.to_string();
        for (k, v) in &vars {
            rhs = rhs.replace(k.as_str(), v);
        }
        let mut f = rhs.splitn(5, ',').map(str::trim);
        let mods: Vec<String> = f
            .next()
            .unwrap_or_default()
            .split(|c: char| c.is_whitespace() || c == '+')
            .filter(|m| !m.is_empty())
            .map(|m| if m.eq_ignore_ascii_case("win") { "SUPER".into() } else { m.to_uppercase() })
            .collect();
        let key = key_name(f.next().unwrap_or_default());
        if lhs == "unbind" {
            binds.retain(|b| !(b.mods == mods && b.keys.first() == Some(&key)));
            continue;
        }
        let Some(flags) = lhs.strip_prefix("bind") else { continue };
        if !mods.iter().any(|m| m == "SUPER") || flags.contains('r') || key.is_empty() {
            continue;
        }
        let rest = f.collect::<Vec<_>>().join(",");
        let (desc, rest) =
            if flags.contains('d') { rest.split_once(',').unwrap_or((&rest, "")) } else { ("", rest.as_str()) };
        let (disp, arg) = rest.split_once(',').map_or((rest.trim(), ""), |(a, b)| (a.trim(), b.trim()));
        let (fallback, group) = describe(disp, arg);
        match binds.last_mut() {
            Some(prev) if flags.contains('d') && desc.trim().is_empty() && prev.mods == mods => prev.keys.push(key),
            _ => binds.push(Bind {
                mods,
                keys: vec![key],
                desc: if desc.trim().is_empty() { fallback } else { desc.trim().to_string() },
                group,
            }),
        }
    }
    let mut out: Vec<Group> = NAMES.iter().map(|n| Group { name: n, rows: Vec::new() }).collect();
    for b in binds {
        let mut parts: Vec<String> = vec!["SUPER".into()];
        parts.extend(b.mods.iter().filter(|m| *m != "SUPER").cloned());
        out[b.group].rows.push((format!("{} + {}", parts.join(" + "), keys_text(&b.keys)), b.desc));
    }
    out.retain(|g| !g.rows.is_empty());
    out
}

pub fn view<'a, M: Clone + 'a>(groups: &'a [Group], p: &'static Palette, close: M) -> El<'a, M> {
    let mut cols = row![].spacing(40).align_y(Alignment::Start);
    for g in groups {
        let mut c = column![kit::label_c(g.name, p.signal), kit::rule(p.line_strong)].spacing(10).width(Length::Shrink);
        for (keys, desc) in &g.rows {
            c = c.push(
                row![
                    container(text(crate::theme::shown(keys.as_str())).font(label_font()).size(12).color(p.text))
                        .width(210),
                    text(desc.as_str()).size(13).color(p.muted)
                ]
                .spacing(12),
            );
        }
        cols = cols.push(c);
    }
    let panel = kit::floating(
        column![
            row![kit::label_c("Shortcuts", p.text), Space::new().width(40), kit::label("Release Super to close", p)],
            cols,
        ]
        .spacing(18)
        .padding(Padding::from(24)),
        p,
    );
    let tint = Color { a: 0.55, ..p.ground };
    mouse_area(
        container(panel)
            .center(Length::Fill)
            .style(move |_| container::Style { background: Some(Background::Color(tint)), ..Default::default() }),
    )
    .on_press(close)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_super_combos_and_joins_empty_descriptions() {
        let g = groups(
            "$mod = SUPER\nbindd = $mod, E, Files, exec, tripppin-desktop files\nbindd = $mod, 1, Go to desktop, workspace, 1\n\
             bindd = $mod, 2, , workspace, 2\nbindd = $mod, 3, , workspace, 3\nbind = ALT, TAB, cyclenext\n\
             bind = $mod SHIFT, F, fullscreen, 0\nbindn = , Super_L, exec, x\nbindrn = SUPER, Super_L, exec, y\n",
        );
        assert_eq!(g[0].rows, vec![("SUPER + E".into(), "Files".into())]);
        assert_eq!(g[1].rows, vec![("SUPER + SHIFT + F".into(), "fullscreen 0".into())]);
        assert_eq!(g[2].rows, vec![("SUPER + 1–3".into(), "Go to desktop".into())]);
        assert_eq!(g.len(), 3);
    }
}
