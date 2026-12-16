//! The shell: a top bar, a dock, quick settings and the notification log, each a Wayland layer
//! surface of one process, on Hyprland.

// The drawing is Linux-only; on other systems the parts it uses (and their tests) still build.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod desk;
mod dictate;
mod dock;
mod edge;
pub(crate) mod hypr;
mod launcher;
mod layouts;
mod marks;
pub(crate) mod notify;
mod overlay;
pub(crate) mod overview;
#[cfg(test)]
mod parity_tests;
mod status;
mod systheme;
#[cfg(target_os = "linux")]
mod ui;
pub(crate) use notify::restart_note;
mod wm;
mod wmui;

#[cfg(test)]
use trip::timex::{Local, WEEKDAYS};

/// Starts or ends widget arranging via the widget host control socket.
pub const ARRANGE_CMD: &str = "tripppin-desktop widgets --arrange";

/// Tells the running shell to show or hide the dock immediately.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn signal_dock(on: bool) {
    overview::signal("tripppin-shell", if on { "dock-on" } else { "dock-off" });
}

/// Tells the running shell and widget host to re-read theme/signal colour immediately.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn signal_look() {
    overview::signal("tripppin-shell", "look");
    signal_widgets("look");
}

/// Sends a line to the widget host (`arrange` or `look`); false when it is not running.
pub fn signal_widgets(line: &str) -> bool {
    overview::signal("tripppin-widgets", line)
}

/// Sends a line to the shell; false when it is not running.
pub fn signal_shell(line: &str) -> bool {
    overview::signal("tripppin-shell", line)
}

/// Sends a line to the web widget host (`tripppin-widgets`); false when it is not running.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn signal_widgets_web(line: &str) -> bool {
    overview::signal("tripppin-widgets-web", line)
}

/// Focuses the first Hyprland window whose title matches `title_regex`.
#[cfg(target_os = "linux")]
pub fn focus_window(title_regex: &str) {
    hypr::dispatch(&format!("focuswindow title:{title_regex}"));
}

#[cfg(target_os = "linux")]
pub fn run() -> anyhow::Result<()> {
    ui::run()
}

#[cfg(not(target_os = "linux"))]
pub fn run() -> anyhow::Result<()> {
    eprintln!("the shell runs on Linux (Wayland)");
    std::process::exit(1);
}

/// Select a visible desktop by its displayed number, retaining the compositor's ID.
pub fn select_desktop(number: usize, move_window: bool) {
    let Some(snap) = hypr::snapshot() else { return };
    let mut pinned = hypr::pinned_desktops();
    let mut ids = snap.workspaces;
    ids.extend(&pinned);
    let ids = hypr::visible_desktops(ids, snap.workspace);
    let Some(target) = hypr::desktop_target(&ids, number) else { return };
    let id = match target {
        Some(id) => id,
        None => {
            let Some(id) = hypr::new_desktop_id(&ids) else { return };
            for n in [snap.workspace, id] {
                if n > 0 && !pinned.contains(&n) {
                    pinned.push(n);
                }
            }
            hypr::save_pinned_desktops(&pinned);
            for n in [snap.workspace, id] {
                if n > 0 {
                    let _ = hypr::request(&format!("keyword workspace {n},persistent:true"));
                }
            }
            id
        }
    };
    let action = if move_window { "movetoworkspace" } else { "workspace" };
    hypr::dispatch(&format!("{action} {id}"));
}

/// Tells the running shell that a Super+drag went `down` or `up`.
pub fn mdrag_signal(state: &str) {
    overview::signal("tripppin-shell", &format!("mdrag-{state}"));
}

/// What `tripppin-desktop shell` was asked: the shell itself, or one of its overlays.
pub fn run_with(overview: bool, layouts: bool, apps: bool, focus: bool) -> anyhow::Result<()> {
    if focus {
        // The running shell toggles focus mode; with none running there is nothing to do.
        overview::signal("tripppin-shell", "focus");
        return Ok(());
    }
    if apps {
        if overlay::toggle_running_apps() {
            return Ok(());
        }
        return overlay::run_apps();
    }
    if layouts {
        return overlay::run_layouts();
    }
    if overview {
        // The running shell (or an overview already open) toggles it; otherwise it runs alone.
        if overlay::toggle_running_overview() {
            return Ok(());
        }
        return overlay::run_overview();
    }
    if std::env::var_os("TRIPPPIN_SHELL_CHILD").is_none() {
        // Two shells fight over the socket, the bar and the dock: leave the running one alone.
        if overview::is_listening("tripppin-shell") {
            eprintln!("tripppin-desktop shell: already running");
            return Ok(());
        }
        if supervise() {
            return Ok(());
        }
    }
    run()
}

/// Runs the shell as a child and restarts it after a crash (pausing 10 s after 5 in 30 s). Its
/// stderr goes to `$XDG_RUNTIME_DIR/tripppin-shell.log`, so a crash leaves its reason.
/// Returns false when it cannot spawn, so the caller runs the shell itself.
fn supervise() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut crashes: Vec<std::time::Instant> = Vec::new();
    loop {
        let log = std::env::var_os("XDG_RUNTIME_DIR")
            .map(|d| std::path::PathBuf::from(d).join("tripppin-shell.log"))
            .and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok());
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("shell").env("TRIPPPIN_SHELL_CHILD", "1").env("RUST_BACKTRACE", "1");
        if let Some(f) = log {
            cmd.stderr(f);
        }
        let Ok(mut child) = cmd.spawn() else {
            return false;
        };
        let ok = child.wait().is_ok_and(|s| s.success());
        if ok {
            return true;
        }
        let now = std::time::Instant::now();
        crashes.retain(|t| now.duration_since(*t).as_secs() < 30);
        crashes.push(now);
        trip::diag::log("shell", "SUPERVISOR", "restart", "shell crashed");
        if crashes.len() >= 5 {
            // Crashing in a loop: pause rather than leave the person with no bar or dock.
            crashes.clear();
            std::thread::sleep(std::time::Duration::from_secs(10));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// "THU 03.12": the weekday and day.month the bar shows beside the clock.
#[cfg(test)]
pub fn short_date(t: &Local) -> String {
    format!("{} {:02}.{:02}", WEEKDAYS[t.weekday as usize % 7][..3].to_uppercase(), t.day, t.month)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_date_is_weekday_then_day_and_month() {
        // 2026-12-03 was a Thursday.
        let t = trip::timex::from_unix(trip::timex::days_from_civil(2026, 12, 3) * 86400 + 9 * 3600 + 41 * 60);
        assert_eq!(short_date(&t), "THU 03.12");
        assert_eq!(t.hhmm(), "09:41");
    }
}
