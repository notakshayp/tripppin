//! `tripppin-desktop`: the shell and the apps. One binary; the first argument picks what to run.

mod apps;
mod ask;
mod files;
mod highlight;
mod installer;
// The toolkit is shared by every screen; each uses part of it.
#[cfg(test)]
mod contract_tests;
mod elastic;
#[allow(dead_code)]
mod kit;
mod lock;
mod picker;
mod settings;
mod setup;
mod shell;
mod shot;
#[allow(dead_code)]
mod spring;
#[allow(dead_code)]
mod theme;
mod trippers;
mod widgets;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "tripppin-desktop", about = "The Tripppin desktop and its apps")]
struct Cli {
    /// Save one frame of the window to this PNG and quit.
    #[arg(long, global = true, value_name = "FILE")]
    shot: Option<std::path::PathBuf>,
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Ask: chats with the AI, in tabs.
    Ask {
        /// Open a new chat with this request and send it.
        #[arg(long)]
        prompt: Option<String>,
        /// Open a "NEW WIDGET" chat that builds a desktop widget from a description.
        #[arg(long)]
        widget: bool,
        /// Open a fresh prompt without disturbing unfinished chats.
        #[arg(long, conflicts_with_all = ["widget", "prompt", "chat"])]
        quick: bool,
        /// Read a private draft from stdin and wait for review. Never auto-submit.
        #[arg(long, conflicts_with_all = ["prompt", "chat", "quick"])]
        draft_stdin: bool,
        /// Open this saved chat (a session id), following it live if it is still working.
        #[arg(long, value_name = "SESSION", conflicts_with_all = ["widget", "prompt"])]
        chat: Option<String>,
    },
    /// Trippers: your own agents, run by hand or on a schedule.
    Trippers {
        /// Open this one's page (an id or a name).
        id: Option<String>,
    },
    /// Files.
    Files {
        /// The folder to open (default: home).
        path: Option<String>,
    },
    /// Apps: find, get, open, update and remove.
    Apps {
        /// What to search for.
        query: Option<String>,
    },
    /// The desktop shell: top bar, dock, quick settings and the notification log (Wayland).
    Shell {
        /// Toggle the desktops overview (opens it, or closes it if it is open).
        #[arg(long)]
        overview: bool,
        /// Show the layout keypad for the focused desktop.
        #[arg(long)]
        layouts: bool,
        /// Toggle the app launcher (Super+D).
        #[arg(long)]
        apps: bool,
        /// Toggle focus mode: the focused window takes the screen, the rest go on a shelf (Super+F).
        #[arg(long)]
        focus: bool,
        /// Go to a numbered visible desktop.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=9))]
        desktop: Option<u32>,
        /// Move the focused window when selecting a desktop.
        #[arg(long, requires = "desktop")]
        move_window: bool,
        /// A Super+drag went `down` or `up` (Hyprland runs this, for the edge dwell).
        #[arg(long, value_name = "down|up")]
        mdrag: Option<String>,
    },
    /// The widget host: the widgets on the desktop (the session starts it).
    Widgets {
        /// Toggle arrange mode in the running host (Super+W).
        #[arg(long)]
        arrange: bool,
    },
    /// Draw one widget with given data to a PNG (used by `trip check`; needs --shot).
    #[command(hide = true)]
    WidgetPreview {
        /// JSON with the widget, its data and its script's render output.
        file: std::path::PathBuf,
    },
    /// Lock the screen (Wayland session lock; asks for the account password).
    Lock,
    /// The installer (the live ISO opens it on start).
    Installer,
    /// First-boot setup (shown once; the session starts it).
    Setup {
        /// Show it even if it was done before.
        #[arg(long)]
        force: bool,
    },
    /// Settings.
    Settings {
        /// The page to open, e.g. appearance.
        page: Option<String>,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    theme::init();
    if let Some(path) = cli.shot {
        shot::set(path);
    }
    match cli.what {
        What::Ask { prompt, widget, chat, quick, draft_stdin } => {
            let draft = if draft_stdin {
                use std::io::Read;
                let mut text = String::new();
                std::io::stdin().take(65537).read_to_string(&mut text)?;
                anyhow::ensure!(text.len() <= 65536, "Draft exceeds 64 KiB");
                Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
            } else {
                None
            };
            ask::run(prompt, widget, chat, quick, draft)
        }
        What::Trippers { id } => trippers::run(id),
        What::Files { path } => files::run(path.as_deref()),
        What::Apps { query } => apps::run(query),
        What::Shell { desktop: Some(n), move_window, .. } => {
            shell::select_desktop(n as usize, move_window);
            Ok(())
        }
        What::Shell { mdrag: Some(m), .. } => {
            shell::mdrag_signal(&m);
            Ok(())
        }
        What::Shell { overview, layouts, apps, focus, .. } => shell::run_with(overview, layouts, apps, focus),
        What::Widgets { arrange } => widgets::run(arrange),
        What::WidgetPreview { file } => widgets::preview(&file),
        What::Lock => lock::run(),
        What::Installer => installer::run(),
        What::Setup { force } => setup::run(force),
        What::Settings { page } => settings::run(page.as_deref()),
    }
}
