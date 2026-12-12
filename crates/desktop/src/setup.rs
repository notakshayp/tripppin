//! First-boot setup, shown once on an installed system: Wi-Fi, an AI model, what to ask first,
//! and the three shortcuts. `~/.config/tripppin/setup-done` keeps it from showing again.

use crate::kit::{self, El, Key};
use crate::settings::{ui, wifi};
use crate::theme::Caps;
use crate::theme::{self, Mode, Palette, ui_bold};
use iced::widget::{column, container, row, text};
use iced::{Alignment, Background, Length, Padding, Task};
use trip::models::{self, LocalModel};

fn current_preset() -> Option<usize> {
    let mut now = trip::tools::ask_before();
    now.sort();
    PRESETS.iter().position(|(_, _, kinds)| {
        let mut k: Vec<String> = kinds.iter().map(|k| k.to_string()).collect();
        k.sort();
        k == now
    })
}

fn marker() -> std::path::PathBuf {
    trip::paths::config_dir().join("setup-done")
}

const STEPS: [&str; 4] = ["Wi-Fi", "AI model", "Ask first", "Shortcuts"];

/// Safety presets: which kinds of change the AI asks about first.
const PRESETS: [(&str, &str, &[&str]); 3] = [
    (
        "Careful",
        "Ask before installing, deleting, overwriting, services and settings.",
        &["installs", "deletes", "writes", "services", "settings"],
    ),
    ("Balanced", "Ask before installing, deleting and overwriting files.", &["installs", "deletes", "writes"]),
    ("Hands-off", "Never ask. The AI changes things on its own.", &[]),
];

const KEYS: [(&str, &str, &str); 3] = [
    ("Super + Space", "Ask", "Say what you want; the AI does it."),
    ("Super + D", "Apps", "Find and open anything."),
    ("Super + W", "Widgets", "Arrange the widgets on your desktop."),
];

#[derive(Clone, Debug)]
pub enum Msg {
    Look(Mode),
    Ev(kit::WinEvent),
    Go(usize),
    Wifi(wifi::Msg),
    Models(Vec<LocalModel>),
    Download,
    Downloaded(Result<(), String>),
    Tick,
    OpenAi,
    Preset(usize),
    Finish,
}

struct App {
    mode: Mode,
    focused: bool,
    step: usize,
    wifi: wifi::State,
    pick: Option<LocalModel>,
    ready: bool,
    dl: Option<ui::Dl>,
    note: String,
    preset: Option<usize>,
    signal: usize,
}

pub fn run(force: bool) -> anyhow::Result<()> {
    let live =
        std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| std::path::Path::new(&d).join("tripppin-live").exists());
    if !force && (live || marker().exists()) {
        return Ok(());
    }
    iced::application(
        || {
            let app = App {
                mode: Mode::load(),
                focused: true,
                step: 0,
                wifi: Default::default(),
                pick: None,
                ready: false,
                dl: None,
                note: String::new(),
                preset: current_preset(),
                signal: theme::load_signal(),
            };
            let models = ui::work(|| models::list().unwrap_or_default()).map(Msg::Models);
            (app, Task::batch([wifi::open().map(Msg::Wifi), models]))
        },
        update,
        view,
    )
    .subscription(|a: &App| {
        let tick = if a.dl.is_some() {
            iced::time::every(std::time::Duration::from_millis(500)).map(|_| Msg::Tick)
        } else {
            iced::Subscription::none()
        };
        iced::Subscription::batch([tick, kit::win_events().map(Msg::Ev), theme::watch().map(Msg::Look)])
    })
    .title("Set up Tripppin")
    .theme(|a: &App| theme::iced_theme_for(a.mode, a.signal))
    .font(theme::INTER_REGULAR)
    .font(theme::INTER_MEDIUM)
    .font(theme::INTER_SEMIBOLD)
    .font(theme::INTER_BOLD)
    .font(theme::MONO_REGULAR)
    .font(theme::MONO_MEDIUM)
    .font(theme::MONO_BOLD)
    .font(theme::MONO_EXTRABOLD)
    .default_font(theme::ui())
    .window_size((1000.0, 680.0))
    .run()?;
    Ok(())
}

fn update(a: &mut App, m: Msg) -> Task<Msg> {
    match m {
        Msg::Look(m) => a.mode = m,
        Msg::Ev(kit::WinEvent::Focus(f)) => a.focused = f,
        Msg::Ev(_) => {}
        Msg::Go(i) => a.step = i.min(STEPS.len() - 1),
        Msg::Wifi(m) => return wifi::update(&mut a.wifi, m).map(Msg::Wifi),
        Msg::Models(list) => {
            a.ready = list.iter().any(|m| m.installed);
            a.pick = list.into_iter().find(|m| m.recommended);
        }
        Msg::Download => {
            let Some(m) = a.pick.clone().filter(|_| a.dl.is_none()) else { return Task::none() };
            let t = m.tier;
            let (dl, task) = ui::Dl::start(&t.id.clone(), move |cancel, on| {
                models::download(&t, cancel, on)?;
                models::activate(&t)?;
                trip::model::set_endpoint(None)
            });
            a.dl = Some(dl);
            a.note.clear();
            return task.map(Msg::Downloaded);
        }
        Msg::Downloaded(r) => {
            a.dl = None;
            match r {
                Ok(()) => {
                    a.ready = true;
                    a.note = "model ready".into();
                }
                Err(e) => a.note = e,
            }
        }
        Msg::Tick => {}
        Msg::OpenAi => {
            let _ = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "tripppin-desktop".into()))
                .args(["settings", "ai"])
                .spawn();
        }
        Msg::Preset(i) => {
            a.preset = Some(i);
            let kinds: Vec<String> = PRESETS[i].2.iter().map(|k| k.to_string()).collect();
            trip::tools::set_ask_before(&kinds);
        }
        Msg::Finish => {
            if let Some(d) = marker().parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(marker(), "1\n");
            return iced::exit();
        }
    }
    Task::none()
}

fn view(a: &App) -> El<'_, Msg> {
    let p = a.mode.palette_for(a.signal);
    let mut nav = column![].width(240);
    for (i, name) in STEPS.iter().enumerate() {
        let on = i == a.step;
        nav = nav.push(
            container(
                row![
                    text(crate::theme::shown(format!("{:02}", i + 1)))
                        .font(theme::label_font())
                        .size(theme::T_LABEL)
                        .color(p.dim)
                        .width(30),
                    text(name.caps()).font(theme::label_font()).size(theme::T_LABEL).color(if on {
                        p.text
                    } else {
                        p.muted
                    }),
                ]
                .align_y(Alignment::Center),
            )
            .padding(Padding::from([14, 18]))
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(if on { p.raised } else { iced::Color::TRANSPARENT })),
                ..Default::default()
            }),
        );
    }
    let last = a.step == STEPS.len() - 1;
    let foot = row![
        kit::key("Back", Key::Ghost, (a.step > 0).then_some(Msg::Go(a.step.saturating_sub(1))), p),
        iced::widget::Space::new().width(Length::Fill),
        if last {
            kit::key("Finish", Key::Signal, Some(Msg::Finish), p)
        } else {
            kit::key(if a.step == 2 { "Next" } else { "Next / skip" }, Key::Solid, Some(Msg::Go(a.step + 1)), p)
        },
    ]
    .padding(Padding::from([16, 32]));
    let body = column![
        container(text(STEPS[a.step]).font(ui_bold()).size(32).color(p.text)).padding(Padding::from([22, 32])),
        kit::rule(p.line),
        iced::widget::scrollable(page(a, p)).height(Length::Fill),
        kit::rule(p.line),
        foot,
    ]
    .width(Length::Fill);
    let all = row![container(nav).padding(Padding { top: 8.0, ..Padding::ZERO }), kit::vrule(p.line), body];
    container(all)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(Background::Color(p.panel)), ..Default::default() })
        .into()
}

fn page<'a>(a: &'a App, p: &'static Palette) -> El<'a, Msg> {
    kit::set_layout(false, false);
    match a.step {
        0 => column![
            container(kit::body("Connect to the internet to download a model and get updates. You can skip this.", p))
                .padding(Padding::from([18, 32])),
            wifi::view(&a.wifi, p).map(Msg::Wifi),
        ]
        .into(),
        1 => {
            let mut rows = vec![];
            let model = a.pick.as_ref().map_or("none fits this computer".to_string(), |m| m.tier.model.clone());
            let state: El<'a, Msg> = match &a.dl {
                Some(d) => ui::progress(d, p),
                None => row![
                    kit::ikey(
                        kit::Icon::Download,
                        if a.ready { "Download again" } else { "Download" },
                        if a.ready { Key::Ghost } else { Key::Signal },
                        a.pick.is_some().then_some(Msg::Download),
                        p
                    ),
                    ui::muted(if a.note.is_empty() && a.ready { "a model is ready" } else { a.note.as_str() }, p),
                ]
                .spacing(14)
                .align_y(Alignment::Center)
                .into(),
            };
            rows.push(ui::spec("Recommended", column![ui::value(model, p), state].spacing(12), p));
            rows.push(ui::spec(
                "Other ways",
                row![
                    kit::key("USB file or cloud key", Key::Ghost, Some(Msg::OpenAi), p),
                    ui::muted("opens Settings, AI and models", p)
                ]
                .spacing(14)
                .align_y(Alignment::Center),
                p,
            ));
            ui::page("", rows, p)
        }
        2 => {
            let rows = PRESETS
                .iter()
                .enumerate()
                .map(|(i, (name, about, _))| {
                    ui::spec(
                        name,
                        row![
                            kit::key(
                                if a.preset == Some(i) { "Chosen" } else { "Choose" },
                                if a.preset == Some(i) { Key::Solid } else { Key::Ghost },
                                Some(Msg::Preset(i)),
                                p
                            ),
                            ui::muted(*about, p)
                        ]
                        .spacing(14)
                        .align_y(Alignment::Center)
                        .wrap(),
                        p,
                    )
                })
                .collect();
            ui::page("Change this any time in Settings, Privacy and permissions.", rows, p)
        }
        _ => ui::page(
            "Three shortcuts to start.",
            KEYS.iter()
                .map(|(k, name, about)| {
                    ui::spec(k, column![kit::heading(*name, 16.0, p), ui::muted(*about, p)].spacing(4), p)
                })
                .collect(),
            p,
        ),
    }
}
