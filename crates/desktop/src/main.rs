//! `tripppin-desktop`: the shell and the apps. One binary; the first argument picks what to run.

mod files;
mod apps;
mod kit;
mod settings;
mod shot;
mod spring;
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
    /// Settings.
    Settings {
        /// The page to open, e.g. appearance.
        page: Option<String>,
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
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Some(path) = cli.shot {
        shot::set(path);
    }
    match cli.what {
        What::Settings { page } => settings::run(page.as_deref()),
        What::Files { path } => files::run(path.as_deref()),
        What::Apps { query } => apps::run(query),
    }
}
