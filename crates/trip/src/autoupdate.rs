//! Automatic updates (#110). On by default (Settings → Updates). At most once a day, when the
//! computer is on AC power and online, the shell runs `trip-root upgrade` (trip-update, no
//! password) and posts what changed. It never restarts the computer; that stays the person's
//! choice.

use crate::quiet::{self, Limited};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DAY: i64 = 86_400;

fn conf_path() -> PathBuf {
    crate::paths::config_dir().join("updates.json")
}

/// When the last automatic update finished, unix seconds.
fn stamp_path() -> PathBuf {
    crate::paths::cache_dir().join("auto-update.last")
}

/// Whether automatic updates are on (they are unless the person turned them off).
pub fn enabled() -> bool {
    enabled_in(&std::fs::read_to_string(conf_path()).unwrap_or_default())
}

pub fn enabled_in(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json).ok().and_then(|v| v["auto"].as_bool()).unwrap_or(true)
}

pub fn set_enabled(on: bool) {
    let p = conf_path();
    let mut v: serde_json::Value =
        std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if !v.is_object() {
        v = serde_json::json!({});
    }
    v["auto"] = on.into();
    let _ = std::fs::create_dir_all(crate::paths::config_dir());
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

fn last_run() -> i64 {
    std::fs::read_to_string(stamp_path()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// Whether a day has passed since `last` (a clock set backwards counts as due).
pub fn due(now: i64, last: i64) -> bool {
    now - last >= DAY || now < last
}

/// On mains power: an online "Mains"/"USB" supply, or no battery at all (a desktop).
pub fn on_ac() -> bool {
    on_ac_in(Path::new("/sys/class/power_supply"))
}

pub fn on_ac_in(dir: &Path) -> bool {
    let mut battery = false;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let read = |f: &str| std::fs::read_to_string(e.path().join(f)).unwrap_or_default().trim().to_string();
        match read("type").as_str() {
            "Battery" => battery = true,
            "Mains" | "USB" if read("online") == "1" => return true,
            _ => {}
        }
    }
    !battery
}

/// Whether to run now: an installed system (not the live USB), on, a day since the last run,
/// AC power and a network.
pub fn should_run(now: i64) -> bool {
    cfg!(target_os = "linux")
        && !crate::install::is_live()
        && enabled()
        && due(now, last_run())
        && on_ac()
        && crate::install::reachable()
}

/// Installed packages and versions (`apk info -v`: "name-1.2-r0").
pub fn installed() -> BTreeMap<String, String> {
    let out = quiet::command("apk").args(["info", "-v"]).out_for(60).map(|o| o.stdout).unwrap_or_default();
    parse_installed(&String::from_utf8_lossy(&out))
}

pub fn parse_installed(out: &str) -> BTreeMap<String, String> {
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("WARNING"))
        .map(crate::apk::split_name_version)
        .filter(|(n, v)| !n.is_empty() && !v.is_empty())
        .collect()
}

/// "name old → new" for each package whose version changed, plus added and removed ones.
pub fn changes(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    for (n, v) in after {
        match before.get(n) {
            Some(old) if old != v => out.push(format!("{n} {old} → {v}")),
            None => out.push(format!("{n} {v} (new)")),
            _ => {}
        }
    }
    out.extend(before.keys().filter(|n| !after.contains_key(*n)).map(|n| format!("{n} (removed)")));
    out
}

/// Whether an update to this package only takes full effect after a restart: the kernel and its
/// modules, the C library, the init system, the graphics stack, the compositor and Tripppin itself.
pub fn needs_restart_pkg(name: &str) -> bool {
    name.starts_with("linux-")
        || name.starts_with("mesa")
        || matches!(name, "musl" | "openrc" | "hyprland" | "trip" | "tripppin-base")
}

/// Whether any package that changed between two snapshots of `installed()` wants a restart.
pub fn restart_needed(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> bool {
    after.iter().any(|(n, v)| needs_restart_pkg(n) && before.get(n) != Some(v))
}

/// Runs the update and returns what changed. Records the run when it succeeds, so a failure
/// is tried again at the next check.
pub fn run(now: i64) -> Result<Vec<String>, String> {
    let before = installed();
    let out = quiet::run(&mut crate::rootcmd::command(&["upgrade"]), Duration::from_secs(3600))
        .map_err(|e| format!("couldn't start the updater: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().last().unwrap_or("the update failed").trim().to_string());
    }
    let _ = std::fs::create_dir_all(crate::paths::cache_dir());
    let _ = std::fs::write(stamp_path(), now.to_string());
    Ok(changes(&before, &installed()))
}

/// Whether a list from `changes` includes a package that wants a restart.
pub fn changes_need_restart(changed: &[String]) -> bool {
    changed.iter().any(|c| c.split_whitespace().next().is_some_and(needs_restart_pkg))
}

/// What the "Restart to finish updating" notification says.
pub const RESTART_NOTE: &str =
    "Restart to finish updating: the update changed the system core (kernel, graphics, desktop or startup files).";

/// The notification text for a finished update.
pub fn summary(changed: &[String]) -> String {
    match changed.len() {
        0 => "Checked for updates: everything was up to date.".into(),
        n => {
            let shown: Vec<&str> = changed.iter().take(5).map(String::as_str).collect();
            let more = if n > 5 { format!(", and {} more", n - 5) } else { String::new() };
            format!(
                "Installed {n} update{}: {}{more}. Restart when it suits you to use everything new.",
                if n == 1 { "" } else { "s" },
                shown.join(", ")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_unless_turned_off() {
        assert!(enabled_in(""));
        assert!(enabled_in("{}"));
        assert!(enabled_in(r#"{"auto": true}"#));
        assert!(!enabled_in(r#"{"auto": false}"#));
    }

    #[test]
    fn once_a_day() {
        assert!(due(DAY, 0));
        assert!(!due(DAY - 1, 0));
        assert!(due(100, 200));
    }

    #[test]
    fn ac_power_from_sysfs() {
        let d = std::env::temp_dir().join(format!("tripppin-ac-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let supply = |name: &str, kind: &str, online: &str| {
            let p = d.join(name);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("type"), kind).unwrap();
            std::fs::write(p.join("online"), online).unwrap();
        };
        std::fs::create_dir_all(&d).unwrap();
        assert!(on_ac_in(&d), "no battery: a desktop");
        supply("BAT0", "Battery\n", "");
        assert!(!on_ac_in(&d));
        supply("AC", "Mains\n", "0\n");
        assert!(!on_ac_in(&d));
        supply("AC", "Mains\n", "1\n");
        assert!(on_ac_in(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn restart_for_core_packages_only() {
        let before = parse_installed("musl-1.2.5-r9\nfirefox-128.0-r0\nlinux-lts-6.18.1-r0\n");
        assert!(!restart_needed(&before, &parse_installed("musl-1.2.5-r9\nfirefox-129.0-r0\nlinux-lts-6.18.1-r0\n")));
        assert!(restart_needed(&before, &parse_installed("musl-1.2.5-r10\nfirefox-128.0-r0\nlinux-lts-6.18.1-r0\n")));
        assert!(restart_needed(&before, &parse_installed("musl-1.2.5-r9\nfirefox-128.0-r0\nlinux-lts-6.18.2-r0\n")));
        for n in ["linux-firmware", "mesa-gl", "openrc", "hyprland", "trip", "tripppin-base"] {
            assert!(needs_restart_pkg(n), "{n}");
        }
        assert!(changes_need_restart(&changes(&before, &parse_installed("musl-1.2.5-r10\n"))));
        assert!(!needs_restart_pkg("tripppin-firmware") && !needs_restart_pkg("tripwire"));
    }

    #[test]
    fn lists_what_changed() {
        let before = parse_installed("musl-1.2.5-r9\nfirefox-128.0-r0\nold-1-r0\n");
        let after = parse_installed("musl-1.2.5-r10\nfirefox-128.0-r0\nnew-2-r0\n");
        assert_eq!(changes(&before, &after), ["musl 1.2.5-r9 → 1.2.5-r10", "new 2-r0 (new)", "old (removed)"]);
        assert!(summary(&changes(&before, &after)).starts_with("Installed 3 updates: musl"));
        assert!(summary(&[]).contains("up to date"));
        let many: Vec<String> = (0..8).map(|i| format!("p{i}")).collect();
        assert!(summary(&many).contains("and 3 more"));
    }
}
