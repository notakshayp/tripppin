//! `tripppin-desktop`: the shell and the apps. One binary; the first argument picks what to run.

// The toolkit is shared by every screen; each uses part of it.
#[allow(dead_code)]
mod kit;
mod settings;
mod shell;
mod shot;
#[allow(dead_code)]
mod spring;
#[allow(dead_code)]
mod theme;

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
    /// The desktop shell: top bar, dock, quick settings and the notification log (Wayland).
    Shell,
    /// Settings.
    Settings {
        /// The page to open, e.g. appearance.
        page: Option<String>,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Some(path) = cli.shot {
        shot::set(path);
    }
    match cli.what {
        What::Shell => shell::run(),
        What::Settings { page } => settings::run(page.as_deref()),
    }
}
