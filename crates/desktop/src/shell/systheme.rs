//! Light or dark for the whole system, from one place. The shell draws its own surfaces from
//! the palette; this part tells everything else: Hyprland's borders and ground, kitty, and
//! GTK, Qt, Electron and Chromium apps (through the freedesktop colour-scheme setting).
//! It blocks briefly (a few small commands), so callers run it off the UI thread.

use super::hypr;
use crate::theme::{self, Mode};
use std::path::{Path, PathBuf};
use trip::quiet::{self, Limited};

/// Makes the system match `mode` and the saved signal colour.
pub fn apply(mode: Mode) {
    apply_with_signal(mode, theme::load_signal());
}

pub fn apply_with_signal(mode: Mode, signal: usize) {
    hyprland(mode, signal);
    kitty(mode, signal);
    toolkits(mode);
}

fn rgb(c: iced::Color) -> String {
    let [r, g, b, _] = c.into_rgba8();
    format!("{r:02x}{g:02x}{b:02x}")
}

/// Hyprland's window borders, the ground behind the windows and the window shadow.
fn hyprland(mode: Mode, signal: usize) {
    let p = mode.palette_for(signal);
    for cmd in hyprland_cmds(&rgb(p.line), &rgb(p.ground), if mode == Mode::Dark { "00000032" } else { "16241a14" }) {
        let _ = hypr::request(&cmd);
    }
    let _ = hypr::request(&format!("keyword general:col.active_border rgb({})", rgb(p.signal)));
}

pub fn hyprland_cmds(border: &str, ground: &str, shadow: &str) -> Vec<String> {
    vec![
        format!("keyword general:col.inactive_border rgb({border})"),
        format!("keyword misc:background_color rgb({ground})"),
        format!("keyword decoration:shadow:color rgba({shadow})"),
        format!("keyword decoration:shadow:color_inactive rgba({shadow})"),
        "keyword decoration:rounding 0".into(),
        "keyword decoration:shadow:enabled false".into(),
        "keyword general:border_size 0".into(),
        "keyword general:resize_on_border true".into(),
        "keyword general:extend_border_grab_area 13".into(),
        "keyword dwindle:preserve_split true".into(),
        "keyword dwindle:use_active_for_splits true".into(),
        "keyword decoration:shadow:range 12".into(),
        "keyword decoration:shadow:offset 0 3".into(),
        "keyword decoration:shadow:render_power 3".into(),
    ]
}

// ---- kitty ------------------------------------------------------------------------------

const KITTY_DARK: &str = "\
background #0b0b0b
foreground #e8e4dc
selection_background #ff5a1f
selection_foreground #0c0c0c
cursor #e8e4dc
cursor_text_color #0b0b0b
url_color #3ddc84
active_border_color #ff5a1f
inactive_border_color #333333
active_tab_background #0b0b0b
active_tab_foreground #e8e4dc
inactive_tab_background #151515
inactive_tab_foreground #a8a49c
tab_bar_background #0c0c0c
color0 #151515
color8 #8f8c85
color1 #ff5a1f
color9 #ff7a45
color2 #3ddc84
color10 #6fe9a6
color3 #fcc419
color11 #ffd8a8
color4 #74c0fc
color12 #a5d8ff
color5 #b197fc
color13 #d0bfff
color6 #63e6be
color14 #96f2d7
color7 #e8e4dc
color15 #ffffff
";

const KITTY_LIGHT: &str = "\
background #f4f2ed
foreground #121212
selection_background #ff5a1f
selection_foreground #0c0c0c
cursor #121212
cursor_text_color #f4f2ed
url_color #1f9d55
active_border_color #ff5a1f
inactive_border_color #b3aea4
active_tab_background #f4f2ed
active_tab_foreground #121212
inactive_tab_background #e6e3dc
inactive_tab_foreground #4d4a45
tab_bar_background #ebe8e1
color0 #121212
color8 #4d4a45
color1 #c8321a
color9 #ff5a1f
color2 #1f9d55
color10 #2fb26a
color3 #a87400
color11 #c98f00
color4 #1c6fb8
color12 #3a8fd9
color5 #7048c6
color13 #8f6fe0
color6 #12806a
color14 #1fa085
color7 #d3cfc6
color15 #ffffff
";

pub fn kitty_theme(mode: Mode) -> &'static str {
    if mode == Mode::Dark { KITTY_DARK } else { KITTY_LIGHT }
}

fn kitty_theme_with_signal(mode: Mode, signal: usize) -> String {
    let base = kitty_theme(mode);
    let sig_rgb = theme::SIGNALS[signal.min(theme::SIGNALS.len() - 1)].1;
    let hex = format!("#{sig_rgb:06x}");
    base.replace("selection_background #ff5a1f", &format!("selection_background {hex}"))
        .replace("active_border_color #ff5a1f", &format!("active_border_color {hex}"))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// The kitty config with the theme include added at the end (so it wins), made if there is none.
pub fn with_theme_include(config: Option<&str>, theme: &Path, system: &str) -> Option<String> {
    let include = format!("include {}", theme.display());
    match config {
        Some(c) if c.lines().any(|l| l.trim() == include) => None,
        Some(c) => Some(format!(
            "{}{}# Light or dark, kept by the shell.\n{include}\n",
            c,
            if c.ends_with('\n') { "" } else { "\n" }
        )),
        None => Some(format!("include {system}\n# Light or dark, kept by the shell.\n{include}\n")),
    }
}

fn kitty(mode: Mode, signal: usize) {
    let Some(home) = home() else { return };
    let dir = home.join(".config/kitty");
    let _ = std::fs::create_dir_all(&dir);
    let theme = dir.join("current-theme.conf");
    let _ = std::fs::write(&theme, kitty_theme_with_signal(mode, signal));
    let conf = dir.join("kitty.conf");
    let cur = std::fs::read_to_string(&conf).ok();
    if let Some(new) = with_theme_include(cur.as_deref(), &theme, "/etc/xdg/kitty/kitty.conf") {
        let _ = std::fs::write(&conf, new);
    }
    // kitty reloads its configuration on SIGUSR1.
    for pid in pids_of("kitty") {
        let _ = quiet::command("kill").args(["-USR1", &pid.to_string()]).out();
    }
}

fn pids_of(name: &str) -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| e.file_name().to_string_lossy().parse::<u32>().ok())
        .filter(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == name)
                && std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
                    .is_ok_and(|c| c.split('\0').next().is_some_and(|a| a.rsplit('/').next() == Some(name)))
        })
        .collect()
}

// ---- GTK, Qt, Electron, Chromium ------------------------------------------------------------

/// The freedesktop colour-scheme preference (the desktop portal passes it on to Chromium,
/// Electron and libadwaita apps), plus the GTK theme and settings files for older toolkits.
fn toolkits(mode: Mode) {
    let dark = mode == Mode::Dark;
    let scheme = if dark { "prefer-dark" } else { "prefer-light" };
    let theme = if dark { "Adwaita-dark" } else { "Adwaita" };
    // dconf is where gsettings keeps it; writing it directly needs no schema installed.
    for (key, value) in [("color-scheme", scheme), ("gtk-theme", theme)] {
        let mut c = quiet::command("dconf");
        c.args(["write", &format!("/org/gnome/desktop/interface/{key}"), &format!("'{value}'")]);
        let _ = c.out();
    }
    if let Some(home) = home() {
        for v in ["gtk-3.0", "gtk-4.0"] {
            let dir = home.join(".config").join(v);
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join("settings.ini");
            let cur = std::fs::read_to_string(&path).ok();
            let _ = std::fs::write(&path, gtk_settings(cur.as_deref(), dark, theme));
        }
    }
}

/// A GTK `settings.ini` with the dark preference and theme name set, the rest kept.
pub fn gtk_settings(cur: Option<&str>, dark: bool, theme: &str) -> String {
    let want = [
        ("gtk-application-prefer-dark-theme", if dark { "1" } else { "0" }.to_string()),
        ("gtk-theme-name", theme.to_string()),
    ];
    let mut out: Vec<String> = Vec::new();
    let mut in_settings = false;
    let mut seen = [false; 2];
    let flush = |out: &mut Vec<String>, seen: &mut [bool; 2]| {
        for (i, (k, v)) in want.iter().enumerate() {
            if !seen[i] {
                out.push(format!("{k}={v}"));
                seen[i] = true;
            }
        }
    };
    for line in cur.unwrap_or_default().lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_settings {
                flush(&mut out, &mut seen);
            }
            in_settings = t == "[Settings]";
        } else if in_settings
            && let Some((k, _)) = t.split_once('=')
            && let Some(i) = want.iter().position(|(w, _)| *w == k.trim())
        {
            out.push(format!("{}={}", want[i].0, want[i].1));
            seen[i] = true;
            continue;
        }
        out.push(line.to_string());
    }
    if !out.iter().any(|l| l.trim() == "[Settings]") {
        out.push("[Settings]".into());
        in_settings = true;
    }
    if in_settings {
        flush(&mut out, &mut seen);
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyprland_gets_borders_ground_and_shadow() {
        let c = hyprland_cmds("b3aea4", "e6e3dc", "8f8a8060");
        assert!(c.iter().any(|s| s.ends_with("rounding 0")));
        assert_eq!(c[0], "keyword general:col.inactive_border rgb(b3aea4)");
        assert!(c[1].ends_with("rgb(e6e3dc)") && c[2].contains("rgba(8f8a8060)"));
    }

    #[test]
    fn kitty_includes_the_theme_once() {
        let theme = Path::new("/home/a/.config/kitty/current-theme.conf");
        let new = with_theme_include(Some("font_size 11\n"), theme, "/etc/x").unwrap();
        assert!(
            new.starts_with("font_size 11\n") && new.ends_with("include /home/a/.config/kitty/current-theme.conf\n")
        );
        assert_eq!(with_theme_include(Some(&new), theme, "/etc/x"), None);
        assert!(with_theme_include(None, theme, "/etc/x").unwrap().starts_with("include /etc/x\n"));
        assert!(kitty_theme(Mode::Light).contains("background #f4f2ed"));
    }

    #[test]
    fn gtk_settings_keep_other_choices() {
        let cur = "[Settings]\ngtk-font-name=Sans 10\ngtk-theme-name=Old\n[Other]\nx=1\n";
        let out = gtk_settings(Some(cur), true, "Adwaita-dark");
        assert!(out.contains("gtk-font-name=Sans 10"));
        assert!(out.contains("gtk-theme-name=Adwaita-dark") && !out.contains("=Old"));
        assert!(out.contains("gtk-application-prefer-dark-theme=1"));
        assert!(out.contains("[Other]\nx=1"));
        let fresh = gtk_settings(None, false, "Adwaita");
        assert_eq!(fresh, "[Settings]\ngtk-application-prefer-dark-theme=0\ngtk-theme-name=Adwaita\n");
    }
}
