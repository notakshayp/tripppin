//! `tripppin-desktop widgets`: the native widget host (declarative and script widgets drawn with
//! iced, one layer-shell surface each), in a process of its own so a crash there never takes the
//! shell down. The old web widgets run in `tripppin-widgets`, which this host starts only while one
//! exists (`legacy`).

// The host is Linux-only; the parts it draws with still build (and test) elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod arrange;
mod chart;
#[cfg(target_os = "linux")]
mod host;
#[cfg(target_os = "linux")]
mod legacy;
mod preview;
mod render;
mod sched;

/// Wheel movement in pixels (the shell scrolls the widgets from the bare desktop with it).
pub fn scroll_px(d: iced::mouse::ScrollDelta) -> i32 {
    arrange::scroll_px(d)
}

/// `tripppin-desktop widget-preview FILE --shot PNG`: draws one widget with the data in FILE.
pub fn preview(file: &std::path::Path) -> anyhow::Result<()> {
    preview::run(file)
}

/// Runs the host; with `arrange`, asks the running one to toggle arrange mode instead.
pub fn run(arrange: bool) -> anyhow::Result<()> {
    if arrange {
        return signal("arrange");
    }
    #[cfg(target_os = "linux")]
    {
        // Cards are flat colour and text: the software renderer draws them in a third of the memory
        // the GPU one needs (no Vulkan driver in the process: ~30 MB instead of ~110 MB).
        if std::env::var_os("ICED_BACKEND").is_none()
            && let Ok(me) = std::env::current_exe()
        {
            use std::os::unix::process::CommandExt;
            let err = std::process::Command::new(me)
                .args(std::env::args_os().skip(1))
                .env("ICED_BACKEND", "tiny-skia")
                .exec();
            eprintln!("tripppin-desktop widgets: could not restart with the software renderer: {err}");
        }
        host::run()
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("the widget host runs on Linux (Wayland)");
        std::process::exit(1);
    }
}

/// Sends a line to the running host, trying for a moment (it may be starting).
fn signal(line: &str) -> anyhow::Result<()> {
    for _ in 0..4 {
        if crate::shell::signal_widgets(line) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    anyhow::bail!("the widget host is not running (it starts with the desktop session)")
}
