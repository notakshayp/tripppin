//! The overview and the layout keypad as programs of their own. The overview only runs this way
//! when no shell is running to draw it (see `overview.rs`); the keypad always does.
//!
//! On Linux both are full-screen Wayland layer surfaces. Elsewhere they are plain windows with
//! sample data, so they can be previewed with `--shot`.

use super::launcher::{self, Launcher};
use super::layouts::{self, Keypad};
use super::overview::{self, Act, Overview};
use crate::theme::{self, Mode};
use iced::{Subscription, Task};

#[cfg(target_os = "linux")]
use iced_layershell::{
    reexport::{Anchor, KeyboardInteractivity, Layer},
    settings::{LayerShellSettings, Settings, StartMode},
    to_layer_message,
};

/// Whether the overview is already open somewhere (shell or standalone): asks it to toggle.
pub fn toggle_running_overview() -> bool {
    overview::signal("tripppin-shell", "overview")
}

/// Asks a running shell (or standalone launcher) to toggle the app launcher.
pub fn toggle_running_apps() -> bool {
    overview::signal("tripppin-shell", "apps")
}

#[cfg(target_os = "linux")]
fn settings() -> Settings {
    Settings {
        layer_settings: LayerShellSettings {
            anchor: Anchor::all(),
            layer: Layer::Overlay,
            exclusive_zone: -1,
            size: Some((0, 0)),
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            start_mode: StartMode::Active,
            ..Default::default()
        },
        default_font: theme::ui(),
        ..Default::default()
    }
}

// ---- the app launcher, alone ------------------------------------------------------------

struct AppsApp(Launcher);

#[cfg_attr(target_os = "linux", to_layer_message)]
#[derive(Debug, Clone)]
enum AppsMsg {
    Ev(launcher::Ev),
    /// A line from the socket: the launcher toggles, so it closes.
    Sock,
}

fn apps_boot() -> (AppsApp, Task<AppsMsg>) {
    (AppsApp(Launcher::new(Mode::load())), Launcher::load().map(AppsMsg::Ev))
}

fn apps_update(a: &mut AppsApp, m: AppsMsg) -> Task<AppsMsg> {
    match m {
        AppsMsg::Ev(ev) => {
            let moved = matches!(ev, launcher::Ev::Key(_));
            if a.0.update(ev) != launcher::Act::None {
                return iced::exit();
            }
            if moved {
                return a.0.follow().map(AppsMsg::Ev);
            }
        }
        AppsMsg::Sock => return iced::exit(),
        #[cfg(target_os = "linux")]
        _ => {}
    }
    Task::none()
}

fn apps_view(a: &AppsApp) -> iced::Element<'_, AppsMsg> {
    launcher::view(&a.0).map(AppsMsg::Ev)
}

fn apps_subs(a: &AppsApp) -> Subscription<AppsMsg> {
    #[allow(unused_mut)]
    let mut subs = vec![launcher::subscription(&a.0, true).map(AppsMsg::Ev)];
    #[cfg(target_os = "linux")]
    subs.push(Subscription::run(|| {
        iced::futures::StreamExt::map(overview::requests("tripppin-shell"), |_| AppsMsg::Sock)
    }));
    Subscription::batch(subs)
}

pub fn run_apps() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    iced_layershell::application(apps_boot, || "tripppin-apps".to_string(), apps_update, apps_view)
        .subscription(apps_subs)
        .theme(|a: &AppsApp| Some(theme::iced_theme(a.0.mode)))
        .style(|a: &AppsApp, _| iced::theme::Style {
            background_color: iced::Color::TRANSPARENT,
            text_color: a.0.mode.palette().text,
        })
        .settings(settings())
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(theme::MONO_REGULAR)
        .font(theme::MONO_MEDIUM)
        .font(theme::MONO_BOLD)
        .font(theme::MONO_EXTRABOLD)
        .run()?;
    #[cfg(not(target_os = "linux"))]
    iced::application(apps_boot, apps_update, apps_view)
        .title("Apps")
        .theme(|a: &AppsApp| theme::iced_theme(a.0.mode))
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(theme::MONO_REGULAR)
        .font(theme::MONO_MEDIUM)
        .font(theme::MONO_BOLD)
        .font(theme::MONO_EXTRABOLD)
        .default_font(theme::ui())
        .subscription(apps_subs)
        .window_size((1440.0, 900.0))
        .run()?;
    Ok(())
}

// ---- the overview, alone ----------------------------------------------------------------

struct OvApp(Overview);

#[cfg_attr(target_os = "linux", to_layer_message)]
#[derive(Debug, Clone)]
enum OvMsg {
    Ev(overview::Ev),
    /// A line from the socket: the overview toggles, so it closes.
    Sock,
    Hypr,
    Shot(iced::window::Screenshot),
}

fn ov_boot() -> (OvApp, Task<OvMsg>) {
    let data =
        Task::perform(async { overview::fetch().or_else(sample_overview) }, |d| OvMsg::Ev(overview::Ev::Data(d)));
    (OvApp(Overview::new(Mode::load())), Task::batch([data, crate::shot::take(OvMsg::Shot)]))
}

fn ov_update(a: &mut OvApp, m: OvMsg) -> Task<OvMsg> {
    match m {
        OvMsg::Ev(ev) => {
            let refresh = matches!(ev, overview::Ev::Refresh);
            if a.0.update(ev) == Act::Close {
                return iced::exit();
            }
            return if refresh { a.0.refresh(true) } else { a.0.follow_up() }.map(OvMsg::Ev);
        }
        OvMsg::Sock => a.0.toggle(),
        OvMsg::Hypr => return a.0.refresh(false).map(OvMsg::Ev),
        OvMsg::Shot(s) => return crate::shot::save(s),
        #[cfg(target_os = "linux")]
        _ => {}
    }
    Task::none()
}

fn ov_view(a: &OvApp) -> iced::Element<'_, OvMsg> {
    overview::view(&a.0).map(OvMsg::Ev)
}

fn ov_subs(a: &OvApp) -> Subscription<OvMsg> {
    #[allow(unused_mut)]
    let mut subs = vec![overview::subscription(&a.0, true).map(OvMsg::Ev)];
    #[cfg(target_os = "linux")]
    {
        subs.push(Subscription::run(|| {
            iced::futures::StreamExt::map(overview::requests("tripppin-shell"), |_| OvMsg::Sock)
        }));
        subs.push(Subscription::run(hypr_events));
    }
    Subscription::batch(subs)
}

pub fn run_overview() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    iced_layershell::application(ov_boot, || "tripppin-overview".to_string(), ov_update, ov_view)
        .subscription(ov_subs)
        .theme(|a: &OvApp| Some(theme::iced_theme(a.0.mode)))
        .style(|a: &OvApp, _| iced::theme::Style {
            background_color: iced::Color::TRANSPARENT,
            text_color: a.0.mode.palette().text,
        })
        .settings(settings())
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(theme::MONO_REGULAR)
        .font(theme::MONO_MEDIUM)
        .font(theme::MONO_BOLD)
        .font(theme::MONO_EXTRABOLD)
        .run()?;
    #[cfg(not(target_os = "linux"))]
    iced::application(ov_boot, ov_update, ov_view)
        .title("Desktops")
        .theme(|a: &OvApp| theme::iced_theme(a.0.mode))
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(theme::MONO_REGULAR)
        .font(theme::MONO_MEDIUM)
        .font(theme::MONO_BOLD)
        .font(theme::MONO_EXTRABOLD)
        .default_font(theme::ui())
        .subscription(ov_subs)
        .window_size((1440.0, 900.0))
        .run()?;
    Ok(())
}

/// Hyprland's events, as a stream.
#[cfg(target_os = "linux")]
fn hypr_events() -> impl iced::futures::Stream<Item = OvMsg> {
    use iced::futures::{SinkExt, StreamExt};
    iced::stream::channel(8, async |mut out: iced::futures::channel::mpsc::Sender<OvMsg>| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<()>();
        std::thread::spawn(move || super::hypr::listen(|| tx.unbounded_send(()).is_ok()));
        while rx.next().await.is_some() {
            if out.send(OvMsg::Hypr).await.is_err() {
                break;
            }
        }
    })
}

/// Without Hyprland (a preview on another system) there is nothing to read: show an example.
fn sample_overview() -> Option<overview::Data> {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        return None;
    }
    let win = |address: &str, class: &str, title: &str, workspace, x, y, w, h| overview::Win {
        address: address.into(),
        class: class.into(),
        title: title.into(),
        workspace,
        x,
        y,
        w,
        h,
        ..Default::default()
    };
    Some(overview::Data {
        wins: vec![
            win("0x1", "chromium", "Tripppin plan", 1, 8.0, 8.0, 940.0, 840.0),
            win("0x2", "bitwarden", "Vault", 1, 956.0, 8.0, 476.0, 416.0),
            win("0x3", "code", "main.rs", 1, 956.0, 432.0, 476.0, 416.0),
            win("0x4", "firefox", "Notes", 2, 8.0, 8.0, 716.0, 840.0),
            win("0x5", "obsidian", "Reading list", 2, 732.0, 8.0, 700.0, 840.0),
            win("0x6", "spotify", "Now playing", 3, 8.0, 8.0, 1424.0, 840.0),
        ],
        workspaces: vec![1, 2, 3, 4],
        current: 1,
        monitor: (1440.0, 856.0),
        focused: "0x1".into(),
        ..Default::default()
    })
}

// ---- the layout keypad ------------------------------------------------------------------

struct KeyApp(Keypad);

#[cfg_attr(target_os = "linux", to_layer_message)]
#[derive(Debug, Clone)]
enum KeyMsg {
    Ev(layouts::Ev),
    Sock,
    Shot(iced::window::Screenshot),
}

fn key_boot() -> (KeyApp, Task<KeyMsg>) {
    let thumbs = Task::perform(async { layouts::thumbs() }, |t| KeyMsg::Ev(layouts::Ev::Thumbs(t)));
    (KeyApp(Keypad::new(Mode::load())), Task::batch([thumbs, crate::shot::take(KeyMsg::Shot)]))
}

fn key_update(a: &mut KeyApp, m: KeyMsg) -> Task<KeyMsg> {
    match m {
        KeyMsg::Ev(ev) => {
            if a.0.update(ev) == Act::Close {
                return iced::exit();
            }
        }
        KeyMsg::Sock => return iced::exit(),
        KeyMsg::Shot(s) => return crate::shot::save(s),
        #[cfg(target_os = "linux")]
        _ => {}
    }
    Task::none()
}

fn key_view(a: &KeyApp) -> iced::Element<'_, KeyMsg> {
    layouts::view(&a.0).map(KeyMsg::Ev)
}

fn key_subs(_: &KeyApp) -> Subscription<KeyMsg> {
    #[allow(unused_mut)]
    let mut subs = vec![layouts::subscription().map(KeyMsg::Ev)];
    #[cfg(target_os = "linux")]
    subs.push(Subscription::run(|| {
        iced::futures::StreamExt::map(overview::requests("tripppin-layouts"), |_| KeyMsg::Sock)
    }));
    Subscription::batch(subs)
}

pub fn run_layouts() -> anyhow::Result<()> {
    // A second Super+Z closes the keypad that is open.
    if overview::signal("tripppin-layouts", "toggle") {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    iced_layershell::application(key_boot, || "tripppin-layouts".to_string(), key_update, key_view)
        .subscription(key_subs)
        .theme(|a: &KeyApp| Some(theme::iced_theme(a.0.mode)))
        .style(|a: &KeyApp, _| iced::theme::Style {
            background_color: iced::Color::TRANSPARENT,
            text_color: a.0.mode.palette().text,
        })
        .settings(settings())
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(theme::MONO_REGULAR)
        .font(theme::MONO_MEDIUM)
        .font(theme::MONO_BOLD)
        .font(theme::MONO_EXTRABOLD)
        .run()?;
    #[cfg(not(target_os = "linux"))]
    iced::application(key_boot, key_update, key_view)
        .title("Layouts")
        .theme(|a: &KeyApp| theme::iced_theme(a.0.mode))
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(theme::MONO_REGULAR)
        .font(theme::MONO_MEDIUM)
        .font(theme::MONO_BOLD)
        .font(theme::MONO_EXTRABOLD)
        .default_font(theme::ui())
        .subscription(key_subs)
        .window_size((1440.0, 900.0))
        .run()?;
    Ok(())
}
