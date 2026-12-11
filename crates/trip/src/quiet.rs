//! Running programs without ever touching the terminal. The home screen owns the terminal, so
//! anything a child prints, or any prompt it opens (a password, a yes/no, a pager), would be
//! drawn over the interface. Every program started from the interface goes through here:
//! no input, captured output, no prompts, and a time limit.

use std::io::{self, Read, Write};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// A command that can't read the keyboard or write to the screen, and whose usual tools
/// (pagers, git, ssh) are told never to ask anything.
pub fn command(program: &str) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("PAGER", "cat")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("NO_COLOR", "1")
        .envs(crate::daemon::session_env());
    c
}

pub fn my_uid() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("Uid:").and_then(|v| v.split_whitespace().next().and_then(|n| n.parse().ok()))
            })
        })
        .unwrap_or(1000)
}

/// `bin` as administrator: directly when already root, else `doas -n` (never asks for a
/// password, so it fails unless doas.conf allows `bin` without one). Installed systems allow
/// only the root helper ([`crate::rootcmd::command`]); the live image also allows trip-install.
pub fn root(bin: &str) -> Command {
    if my_uid() == 0 {
        command(bin)
    } else {
        let mut c = command("doas");
        c.args(["-n", bin]);
        c
    }
}

/// Runs `cmd` (built with [`command`], or with its streams set), waits at most `timeout`, and
/// returns what it printed. A program that overruns is killed and reported as timed out.
pub fn run(cmd: &mut Command, timeout: Duration) -> io::Result<Output> {
    let started = Instant::now();
    let label = if crate::diag::enabled() {
        let prog = cmd.get_program().to_string_lossy();
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        format!("{prog} {}", args.join(" "))
    } else {
        String::new()
    };
    let mut child = cmd.spawn()?;
    let drain = |s: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut s) = s {
                let _ = s.by_ref().take(4 << 20).read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let start = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                if !label.is_empty() {
                    crate::diag::log("cmd", "TIMEOUT", &label, &format!("limit={}ms", timeout.as_millis()));
                }
                return Err(io::Error::new(io::ErrorKind::TimedOut, "it took too long"));
            }
            None => std::thread::sleep(Duration::from_millis(15)),
        }
    };
    if !label.is_empty() {
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        if ms >= 20.0 || crate::diag::verbose() {
            crate::diag::log("cmd", "PROF", &label, &format!("dur={ms:.2}ms status={}", status));
        }
    }
    Ok(Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

/// `.out()` runs a command with a 10 second limit, `.out_for(secs)` with your own.
pub trait Limited {
    fn out(&mut self) -> io::Result<Output>;
    fn out_for(&mut self, secs: u64) -> io::Result<Output>;
}

impl Limited for Command {
    fn out(&mut self) -> io::Result<Output> {
        run(self, Duration::from_secs(10))
    }
    fn out_for(&mut self, secs: u64) -> io::Result<Output> {
        run(self, Duration::from_secs(secs))
    }
}

/// stdout as text, or nothing when it failed, timed out or didn't start.
pub fn text(cmd: &mut Command, timeout: Duration) -> String {
    run(cmd, timeout).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// True when it ran and exited with success.
pub fn ok(cmd: &mut Command, timeout: Duration) -> bool {
    run(cmd, timeout).is_ok_and(|o| o.status.success())
}

fn log_file() -> std::path::PathBuf {
    crate::paths::cache_dir().join("trip.log")
}

/// Appends a line to `~/.cache/tripppin/trip.log`. Never to the screen, which the interface owns.
pub fn log(message: &str) {
    let f = log_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if std::fs::metadata(&f).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::remove_file(&f);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&f) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(file, "{now} {}", message.replace('\n', " "));
        crate::paths::private(&f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_stops_runaways() {
        let o = run(command("sh").args(["-c", "echo hi; echo oops >&2"]), Duration::from_secs(5)).unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), "hi\n");
        assert_eq!(String::from_utf8_lossy(&o.stderr), "oops\n");
        let t = std::time::Instant::now();
        let e = run(command("sh").args(["-c", "sleep 30"]), Duration::from_millis(100)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn cannot_read_the_keyboard() {
        let o = run(command("sh").args(["-c", "cat; echo done"]), Duration::from_secs(5)).unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), "done\n");
    }
}
