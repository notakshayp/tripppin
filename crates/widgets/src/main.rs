//! `tripppin-widgets`: the widget host. One process; every widget (a folder under
//! `~/.local/share/tripppin/widgets/`, see `trip::webwidget`) is a borderless layer-shell surface
//! on the bottom layer with a web view in it. While the desktop is in arrange mode (Hyprland's
//! `arrange` submap), a full-screen surface above the windows draws frames to drag, resize and remove.
//! The pages talk to the system only through `window.tripppin`, which is checked against the
//! widget's declared permissions.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod builtins;
mod grid;
mod policy;

#[cfg(target_os = "linux")]
mod arrange;
#[cfg(target_os = "linux")]
mod bridge;
#[cfg(target_os = "linux")]
mod chrome;
#[cfg(target_os = "linux")]
mod host;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    host::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("tripppin-widgets needs the Tripppin desktop (Linux).");
    std::process::exit(1);
}
