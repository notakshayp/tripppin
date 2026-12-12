//! 13 Updates: check, update everything with a live state, restart when done.

use super::ui::{self, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::row;
use iced::{Alignment, Task};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use trip::quiet::{self, Limited};

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Idle,
    Checking,
    Running(Instant),
    Done,
    Failed(String),
}

pub struct State {
    phase: Phase,
    /// Packages with a newer version, from the last check.
    available: Option<usize>,
    /// The last thing the updater said, while it runs.
    last: Arc<Mutex<String>>,
    channel: String,
    msg: String,
    /// Install updates automatically (#110); on unless turned off.
    auto: bool,
}

impl Default for State {
    fn default() -> Self {
        let channel = std::fs::read_to_string("/etc/tripppin/channel")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "nightly".into());
        State {
            phase: Phase::Idle,
            available: None,
            last: Arc::default(),
            channel,
            msg: String::new(),
            auto: trip::autoupdate::enabled(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Msg {
    Check,
    Checked(Option<usize>),
    Run,
    Ran(Result<(), String>),
    Restart,
    Restarted(String),
    Auto,
}

impl State {
    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Running(_) | Phase::Checking)
    }
}

/// Packages apk would change, one per line of `apk upgrade --simulate`.
pub fn count_lines(out: &str) -> usize {
    out.lines().filter(|l| !l.trim().is_empty()).count()
}

/// How many installed packages have a newer version, after refreshing the indexes; `None`
/// when that couldn't be checked (offline, or no permission).
fn count_updates() -> Option<usize> {
    if !trip::install::reachable() {
        return None;
    }
    let refreshed = quiet::run(&mut trip::rootcmd::command(&["refresh"]), Duration::from_secs(120))
        .is_ok_and(|o| o.status.success());
    if !refreshed {
        return None;
    }
    let out = quiet::run(
        quiet::command("apk").args(["upgrade", "--simulate", "--available", "--quiet"]),
        Duration::from_secs(60),
    )
    .ok()?;
    Some(count_lines(&String::from_utf8_lossy(&out.stdout)))
}

/// `trip-root upgrade` (trip-update, without a password), remembering the last line it prints.
pub fn run_update(last: &Arc<Mutex<String>>) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Read};
    let before = trip::autoupdate::installed();
    let mut child = trip::rootcmd::command(&["upgrade"])
        .spawn()
        .map_err(|_| "the updater isn't available here (trip-update)".to_string())?;
    let err = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut t = String::new();
            let _ = e.by_ref().take(1 << 20).read_to_string(&mut t);
            t
        })
    });
    if let Some(out) = child.stdout.take() {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            let l = l.trim();
            if !l.is_empty()
                && let Ok(mut g) = last.lock()
            {
                *g = l.chars().take(90).collect();
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let err = err.and_then(|h| h.join().ok()).unwrap_or_default();
    if status.success() {
        let after = trip::autoupdate::installed();
        if trip::autoupdate::changes_need_restart(&trip::autoupdate::changes(&before, &after)) {
            let now =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            crate::shell::notify::append_unique(&crate::shell::restart_note(now));
        }
        Ok(())
    } else {
        Err(ui::one_line(err.lines().last().unwrap_or("it failed")))
    }
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Check if !s.running() => {
            s.phase = Phase::Checking;
            s.msg.clear();
            work(count_updates).map(Msg::Checked)
        }
        Msg::Checked(n) => {
            s.phase = Phase::Idle;
            // Offline: keep what the last check found.
            if n.is_some() {
                s.available = n;
            }
            s.msg = match n {
                Some(0) => "everything is up to date".into(),
                Some(n) => format!("{n} updates available"),
                None if !trip::install::online() => "offline: showing the last check".into(),
                None => "couldn't check (offline, or no permission)".into(),
            };
            Task::none()
        }
        Msg::Run if !s.running() => {
            s.phase = Phase::Running(Instant::now());
            s.msg.clear();
            if let Ok(mut g) = s.last.lock() {
                g.clear();
            }
            let last = s.last.clone();
            work(move || run_update(&last)).map(Msg::Ran)
        }
        Msg::Ran(r) => {
            s.phase = match r {
                Ok(()) => Phase::Done,
                Err(e) => Phase::Failed(e),
            };
            Task::none()
        }
        Msg::Restart => work(|| {
            let ok = trip::rootcmd::command(&["reboot"]).out().is_ok_and(|o| o.status.success());
            if ok { String::new() } else { "couldn't restart; restart from the power menu".into() }
        })
        .map(Msg::Restarted),
        Msg::Restarted(t) => {
            s.msg = t;
            Task::none()
        }
        Msg::Auto => {
            s.auto = !s.auto;
            trip::autoupdate::set_enabled(s.auto);
            Task::none()
        }
        Msg::Check | Msg::Run => Task::none(),
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let busy = s.running();
    let check = row![
        kit::key(
            if s.phase == Phase::Checking { "Checking..." } else { "Check" },
            Key::Ghost,
            (!busy).then_some(Msg::Check),
            p
        ),
        ui::muted(
            match s.available {
                Some(0) => "up to date".to_string(),
                Some(n) => format!("{n} updates waiting"),
                None => "not checked yet".to_string(),
            },
            p,
        ),
    ]
    .spacing(16)
    .align_y(Alignment::Center);

    let (lit, word): (_, String) = match &s.phase {
        Phase::Idle | Phase::Checking => (p.dim, "idle".into()),
        Phase::Running(at) => {
            let secs = at.elapsed().as_secs();
            // The light blinks once a second while it works.
            (if secs % 2 == 0 { p.signal } else { p.dim }, format!("updating · {}:{:02}", secs / 60, secs % 60))
        }
        Phase::Done => (p.spark, "done · restart to finish".into()),
        Phase::Failed(e) => (p.signal, format!("failed · {e}")),
    };
    let last = s.last.lock().map(|g| g.clone()).unwrap_or_default();
    let mut live = row![kit::led(lit, 10.0), ui::value(word, p)].spacing(12).align_y(Alignment::Center);
    if matches!(s.phase, Phase::Running(_)) && !last.is_empty() {
        live = live.push(ui::muted(last, p));
    }
    let mut go = row![kit::key("Update everything", Key::Signal, (!busy).then_some(Msg::Run), p)]
        .spacing(16)
        .align_y(Alignment::Center);
    if s.phase == Phase::Done {
        go = go.push(kit::key("Restart now", Key::Solid, Some(Msg::Restart), p));
    }
    ui::page(
        &s.msg,
        vec![
            ui::spec("Packages", check, p),
            ui::spec("Install", go, p),
            ui::spec(
                "Install updates automatically",
                row![
                    kit::toggle(s.auto, Msg::Auto, p),
                    ui::muted("daily, on AC power and online · never restarts by itself", p)
                ]
                .spacing(16)
                .align_y(Alignment::Center),
                p,
            ),
            ui::spec("State", live, p),
            ui::spec("Channel", ui::value(&s.channel, p), p),
        ],
        p,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_changed_packages() {
        assert_eq!(count_lines("(1/2) Upgrading a\n\n(2/2) Upgrading b\n"), 2);
        assert_eq!(count_lines(""), 0);
    }
}
