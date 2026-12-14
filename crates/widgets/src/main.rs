//! `tripppin-widgets`: the widget host. One process; every widget (a folder under
//! `~/.local/share/tripppin/widgets/`, see `trip::webwidget`) is a borderless layer-shell surface
//! on the bottom layer with a web view in it. This is the legacy runtime for `kind: web` widgets; the
//! desktop (`tripppin-desktop widgets`) starts it only while one exists, and owns arrange mode.
//! The pages talk to the system only through `window.tripppin`, which is checked against the
//! widget's declared permissions.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

#[cfg(target_os = "linux")]
use trip::widgetgrid as grid;
mod policy;

#[cfg(target_os = "linux")]
mod bridge;
#[cfg(target_os = "linux")]
mod host;

#[cfg(target_os = "linux")]
fn wayland_alive() -> bool {
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR") else { return false };
    let Some(disp) = std::env::var_os("WAYLAND_DISPLAY") else { return false };
    std::path::Path::new(&run).join(disp).exists()
}

#[cfg(target_os = "linux")]
fn supervise() -> std::process::ExitCode {
    use std::process::Command;
    use std::time::{Duration, Instant};

    // Only one supervisor per session, even after a desktop restart. A second
    // GTK activation used to allocate another WebKit view for every widget.
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR") else { return std::process::ExitCode::FAILURE };
    let Ok(lock) = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(std::path::Path::new(&run).join("tripppin-web-supervisor.lock"))
    else {
        return std::process::ExitCode::FAILURE;
    };
    if lock.try_lock().is_err() {
        return std::process::ExitCode::SUCCESS;
    }
    let Ok(exe) = std::env::current_exe() else {
        return host::run();
    };
    let mut backoff = Duration::from_millis(500);
    loop {
        let started = Instant::now();
        let mut cmd = Command::new(&exe);
        cmd.arg("--host");
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            cmd.env("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
        if std::env::var_os("GSK_RENDERER").is_none() {
            cmd.env("GSK_RENDERER", "cairo");
        }
        // WebKit's bmalloc scavenger thread can busy-spin while holding heap locks on musl/suspend;
        // Malloc=1 routes allocations to system malloc cleanly.
        if std::env::var_os("Malloc").is_none() {
            cmd.env("Malloc", "1");
        }
        match cmd.status() {
            Ok(status) => {
                if status.success() || !wayland_alive() {
                    return if status.success() {
                        std::process::ExitCode::SUCCESS
                    } else {
                        std::process::ExitCode::FAILURE
                    };
                }
                eprintln!("tripppin-widgets: host exited ({status}); restarting");
            }
            Err(e) => {
                eprintln!("tripppin-widgets: failed to start host: {e}");
                return std::process::ExitCode::FAILURE;
            }
        }
        if started.elapsed() >= Duration::from_secs(15) {
            backoff = Duration::from_millis(500);
        } else {
            backoff = (backoff * 2).min(Duration::from_secs(5));
        }
        std::thread::sleep(backoff);
    }
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("--arrange") => {
            if host::signal_arrange() {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::FAILURE
            }
        }
        Some("--host") => host::run(),
        _ => supervise(),
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("tripppin-widgets needs the Tripppin desktop (Linux).");
    std::process::exit(1);
}
