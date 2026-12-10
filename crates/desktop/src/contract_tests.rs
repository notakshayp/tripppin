//! Cross-file contracts between the Rust code and what the OS image ships (doas.conf,
//! hyprland.conf). They scan the sources as they are, so a new call that the image doesn't
//! allow fails here instead of on a laptop.

use clap::Parser;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn base_file(name: &str) -> String {
    std::fs::read_to_string(root().join("alpine/packages/tripppin-base").join(name)).unwrap()
}

fn rust_sources() -> Vec<(PathBuf, String)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs")
                && p.file_name().is_some_and(|n| n != "contract_tests.rs")
            {
                out.push((p.clone(), std::fs::read_to_string(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    for c in std::fs::read_dir(root().join("crates")).unwrap().flatten() {
        walk(&c.path().join("src"), &mut out);
    }
    out
}

/// The programs doas.conf lets the wheel group run without a password.
fn permitted() -> Vec<String> {
    base_file("doas.conf")
        .lines()
        .filter(|l| l.starts_with("permit nopass"))
        .filter_map(|l| l.split(" cmd ").nth(1))
        .map(|c| c.split_whitespace().next().unwrap_or_default().to_string())
        .collect()
}

/// Every program the code runs as `doas -n PROGRAM` (in shell strings) or `quiet::root("PROGRAM")`.
fn doas_uses() -> Vec<(String, String)> {
    let mut uses = Vec::new();
    for (path, text) in rust_sources() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        for line in text.lines() {
            let mut rest = line;
            while let Some(i) = rest.find("doas -n ") {
                rest = &rest[i + 8..];
                let prog: String =
                    rest.chars().take_while(|c| !c.is_whitespace() && !"\"'`;)|&\\".contains(*c)).collect();
                // `doas -n ` ending a prefix ("doas -n " + command) or a placeholder is not a program.
                if !prog.is_empty() && !prog.contains('{') && !prog.starts_with('$') {
                    uses.push((name.clone(), prog));
                }
            }
            if let Some(i) = line.find("quiet::root(\"") {
                let prog: String = line[i + 13..].chars().take_while(|c| *c != '"').collect();
                uses.push((name.clone(), prog));
            }
        }
    }
    uses
}

#[test]
fn every_doas_call_is_allowed_by_the_shipped_doas_conf() {
    let allowed = permitted();
    assert!(allowed.iter().any(|a| a == "/sbin/reboot"), "doas.conf lost its reboot rule: {allowed:?}");
    let uses = doas_uses();
    assert!(uses.len() >= 4, "found too few doas calls ({uses:?}); did the scan break?");
    let missing: Vec<_> = uses.iter().filter(|(_, p)| !allowed.contains(p)).collect();
    assert!(
        missing.is_empty(),
        "run through doas -n but not allowed in alpine/packages/tripppin-base/doas.conf (a bare `reboot` is not `/sbin/reboot`): {missing:?}"
    );
}

/// Every `tripppin-desktop ...` command string the shell, Settings, Ask and the dock spawn
/// has to parse with the real command line parser.
#[test]
fn every_spawned_desktop_command_parses() {
    let mut checked = 0;
    let mut sources = rust_sources();
    for f in ["hyprland.conf", "session", "live-installer"] {
        sources.push((PathBuf::from(f), base_file(f)));
    }
    for (path, text) in sources {
        for line in text.lines() {
            let mut rest = line;
            while let Some(i) = rest.find("tripppin-desktop ") {
                let after = &rest[i + 17..];
                rest = after;
                // The command ends at the closing quote, a shell operator or the end of the line.
                let cmd: String = after.chars().take_while(|c| !"\"`;|&)".contains(*c)).collect();
                let cmd = cmd.trim_end_matches(['.', ',', ':']);
                // Strings built at run time, doc comments and prose are not whole commands.
                if cmd.is_empty()
                    || cmd.contains(['{', '}', '$', '\'', '`', '<', '>', '(', '*'])
                    || !cmd.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                    || line.trim_start().starts_with("//")
                {
                    continue;
                }
                let words: Vec<&str> = cmd.split_whitespace().collect();
                // Only commands that name a real subcommand; prose such as "tripppin-desktop is" is skipped.
                if !["ask", "files", "apps", "shell", "widgets", "lock", "installer", "settings"].contains(&words[0]) {
                    continue;
                }
                let args = std::iter::once("tripppin-desktop").chain(words.iter().copied());
                if let Err(e) = crate::Cli::try_parse_from(args) {
                    panic!("{}: `tripppin-desktop {cmd}` does not parse: {e}", path.display());
                }
                checked += 1;
            }
        }
    }
    assert!(checked >= 8, "only {checked} commands found; did the scan break?");
}

#[test]
fn hyprland_conf_sources_settings_and_starts_dbus_activation() {
    let conf = base_file("hyprland.conf");
    let lines: Vec<&str> = conf.lines().map(str::trim).filter(|l| !l.starts_with('#')).collect();
    let pos = |needle: &str| lines.iter().position(|l| l.contains(needle));
    let settings = pos("source = ~/.config/tripppin/settings.conf").expect("hyprland.conf must source settings.conf");
    let own =
        pos("source = ~/.config/tripppin/hyprland.conf").expect("hyprland.conf must source the person's own file");
    assert!(settings < own, "the person's own hyprland.conf comes after settings.conf, so it wins");
    // Portals, xdg-open and D-Bus activated apps need the session's variables.
    let dbus =
        pos("dbus-update-activation-environment").expect("hyprland.conf must run dbus-update-activation-environment");
    assert!(lines[dbus].starts_with("exec-once") && lines[dbus].contains("WAYLAND_DISPLAY"));
}

#[test]
fn the_session_asks_hyprland_for_the_files_it_sources() {
    // session creates both files before starting Hyprland, or `source` would warn at every start.
    let s = base_file("session");
    assert!(s.contains("settings.conf") && s.contains("hyprland.conf"));
}
