use anyhow::Result;
use clap::{Parser, Subcommand};
use hwdetect::{Catalog, Hardware, Tier};
use serde::Serialize;

mod doctor;
mod storecmd;

use trip::{agent, diag, logo, model};

#[derive(Parser)]
#[command(name = "trip", version, about = "Tripppin: tell your computer what you want.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Write a debug log for this run (~/.local/state/tripppin/logs), like TRIP_DEBUG=1.
    #[arg(long, global = true)]
    debug: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Start or stop an on-device spoken conversation.
    Talk {
        #[arg(long, conflicts_with_all=["listen","enroll"])]
        preview: bool,
        #[arg(long, hide = true)]
        listen: bool,
        /// Teach five personal examples of your wake phrase.
        #[arg(long)]
        enroll: bool,
    },
    /// Toggle OS-level debug logging and loop profiling.
    #[command(subcommand)]
    Debug(DebugCommand),
    /// Show this machine's hardware and the model it should run.
    Hw {
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Check a widget (an id, a folder or a widget.json): validate it, read its data sources once,
    /// and draw a PNG preview with the live data. Exits 0 when fine, 1 on errors, 2 for bad arguments.
    Check {
        /// A widget id or title, or the path of its folder or widget.json.
        widget: String,
        /// Where to save the preview (default: ~/.cache/tripppin/check/<id>.png).
        #[arg(long, value_name = "FILE")]
        png: Option<std::path::PathBuf>,
        /// Skip the preview.
        #[arg(long)]
        no_preview: bool,
    },
    /// Ask one question and print the answer (for scripts and testing).
    #[command(hide = true)]
    Ask {
        /// The question, in plain words.
        #[arg(required = true, trailing_var_arg = true)]
        words: Vec<String>,
    },
    /// Do one task with tools and print the result (for scripts and testing).
    #[command(hide = true, name = "do")]
    Do {
        /// The task, in plain words.
        #[arg(required = true, trailing_var_arg = true)]
        words: Vec<String>,
    },
    /// Run tripd, the agent daemon Ask and `trip do` talk to (used by the tripd service).
    #[command(hide = true)]
    Serve,
    /// Manage local models.
    #[command(subcommand)]
    Model(ModelCommand),
    /// Trippers: your own agents, run by hand or on a schedule.
    #[command(subcommand)]
    Tripper(TripperCommand),
    /// Background alerts and schedules that post to the notification log.
    #[command(subcommand)]
    Automation(AutomationCommand),
    /// Find, install and remove apps (Flathub).
    #[command(subcommand)]
    Store(StoreCommand),
    /// Dictation: speak, run it again to finish; the words are typed where you were.
    Dictate {
        /// Throw the recording away instead of typing it.
        #[arg(long)]
        cancel: bool,
        /// Started by the Ask app: report there even if another window is in front.
        #[arg(long, hide = true)]
        from_ask: bool,
    },
    /// Check this machine's health; `--export` writes a redacted diagnostic bundle.
    Doctor {
        /// Folder for the bundle (default: Downloads); prints its path.
        #[arg(long, num_args = 0..=1, value_name = "DIR")]
        export: Option<Option<std::path::PathBuf>>,
    },
    /// Show the tripppin logo with a short system summary.
    Logo {
        /// Draw it once without animating.
        #[arg(long = "static")]
        still: bool,
        /// Only the logo, without the system summary (used for the login banner).
        #[arg(long)]
        bare: bool,
        /// The full-screen character-art animation (any key ends it).
        #[arg(long)]
        art: bool,
        /// With --art: stop after this many seconds.
        #[arg(long, requires = "art")]
        secs: Option<f64>,
    },
}

#[derive(Subcommand)]
enum StoreCommand {
    /// Search the catalogue.
    Search {
        #[arg(required = true, trailing_var_arg = true)]
        words: Vec<String>,
    },
    /// What an app is, and what it can use.
    Info {
        #[arg(required = true, trailing_var_arg = true)]
        words: Vec<String>,
    },
    /// Install an app, by id or by what it's called.
    Install {
        #[arg(required = true, trailing_var_arg = true)]
        words: Vec<String>,
    },
    /// Remove an installed app.
    Remove {
        #[arg(required = true, trailing_var_arg = true)]
        words: Vec<String>,
    },
    /// List the apps with an update waiting.
    Updates {
        /// Install them too.
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum ModelCommand {
    /// List the catalog and what's installed.
    List,
    /// Download a model (the one recommended for this machine unless you name a tier).
    Pull {
        /// A tier id from `trip model list`, such as cpu-16.
        tier: Option<String>,
    },
    /// Add a .gguf from a file or USB stick.
    Import { path: std::path::PathBuf },
    /// Run the model server (used by tripppin-llm.service).
    Serve,
}

#[derive(Subcommand)]
enum TripperCommand {
    /// List them, with their schedule and last run.
    List,
    /// Make one.
    New {
        /// What it's called.
        name: String,
        /// Its instructions (its system prompt).
        #[arg(long)]
        prompt: String,
        /// One line about what it's for.
        #[arg(long, default_value = "")]
        description: String,
        /// Empty (by hand), "every 2m", "daily 09:00", "weekdays 09:00", "cron 0 9 * * 1-5" or "when battery<20".
        #[arg(long, default_value = "")]
        schedule: String,
        /// Only these tools (comma separated); every tool when left out.
        #[arg(long, value_delimiter = ',')]
        tools: Vec<String>,
    },
    /// Run one now, in tripd; --wait prints its answer when it ends.
    Run {
        tripper: String,
        #[arg(long)]
        wait: bool,
    },
    /// Its runs, newest first; --show N prints run N's steps and answer.
    Runs {
        tripper: String,
        #[arg(long)]
        show: Option<usize>,
    },
    /// Delete one and its runs.
    Rm { tripper: String },
}

#[derive(Subcommand)]
enum AutomationCommand {
    /// Check automations in the background (started with the desktop).
    Run,
    /// List them.
    List,
    /// Remove one.
    Remove { name: String },
}

#[derive(Subcommand)]
enum DebugCommand {
    /// Turn on OS-level debug and profiler logging across the session.
    On {
        /// Log every tick/event instead of only slow operations and state transitions.
        #[arg(long)]
        verbose: bool,
    },
    /// Turn off persistent debug logging.
    Off,
    /// Show whether debug mode is on and where the log lives.
    Status,
    /// Print recent lines from the logs in ~/.local/state/tripppin/logs.
    Tail {
        #[arg(short = 'n', long, default_value_t = 80)]
        lines: usize,
    },
    /// Clear existing debug logs.
    Clear,
}

#[derive(Serialize)]
struct HwReport<'a> {
    hardware: &'a Hardware,
    recommended: Option<&'a Tier>,
}

/// `trip check`: prints the report and exits 0 (fine), 1 (errors) or 2 (no such widget).
fn check(arg: &str, png: Option<std::path::PathBuf>, no_preview: bool) -> Result<()> {
    let (w, script) = match trip::check::resolve(arg) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("trip check: {e}");
            std::process::exit(2);
        }
    };
    let png = (!no_preview).then(|| png.unwrap_or_else(|| trip::check::preview_path(&w.id)));
    let report = trip::check::run(&w, &script, png.as_deref());
    print!("{}", report.text());
    std::process::exit(if report.ok() { 0 } else { 1 });
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if cli.debug {
        diag::force(1);
    }
    match cli.command {
        Command::Talk { preview, listen, enroll } => trip::talk::run(preview, listen, enroll),
        Command::Debug(cmd) => debug(cmd),
        Command::Hw { json } => hw(json),
        Command::Check { widget, png, no_preview } => check(&widget, png, no_preview),
        Command::Doctor { export } => doctor::run(export),
        Command::Ask { words } => ask(&words.join(" ")),
        Command::Do { words } => agent::once(&words.join(" ")),
        Command::Serve => trip::daemon::serve(),
        Command::Model(ModelCommand::List) => model::list(),
        Command::Model(ModelCommand::Pull { tier }) => model::pull(tier.as_deref()),
        Command::Model(ModelCommand::Import { path }) => {
            let name = trip::models::import(&path, &std::sync::atomic::AtomicBool::new(false), &mut |_| {})?;
            println!("Imported {name}.");
            Ok(())
        }
        Command::Model(ModelCommand::Serve) => model::serve(),
        Command::Automation(AutomationCommand::Run) => trip::automations::run(),
        Command::Automation(AutomationCommand::List) => {
            println!("{}", trip::automations::list());
            Ok(())
        }
        Command::Automation(AutomationCommand::Remove { name }) => trip::automations::remove(&name),
        Command::Tripper(c) => tripper(c),
        Command::Store(StoreCommand::Search { words }) => storecmd::search(&words),
        Command::Store(StoreCommand::Info { words }) => storecmd::info(&words),
        Command::Store(StoreCommand::Install { words }) => storecmd::install(&words),
        Command::Store(StoreCommand::Remove { words }) => storecmd::remove(&words),
        Command::Store(StoreCommand::Updates { apply }) => storecmd::updates(apply),
        Command::Dictate { cancel, from_ask } => trip::dictate::run(cancel, from_ask),
        Command::Logo { art: true, secs, .. } => Ok(trip::logo_art::run(secs)?),
        Command::Logo { still, bare, .. } => {
            let info = if bare { Vec::new() } else { summary() };
            Ok(logo::show(&info, !still)?)
        }
    }
}

/// `trip tripper …`.
fn tripper(c: TripperCommand) -> Result<()> {
    use trip::trippers;
    let find = |key: &str| trippers::find(key).ok_or_else(|| anyhow::anyhow!("no tripper called \"{key}\""));
    match c {
        TripperCommand::List => {
            let all = trippers::list();
            if all.is_empty() {
                println!("No trippers yet. Make one with: trip tripper new NAME --prompt \"...\"");
            }
            let running = trip::daemon::running();
            for t in all {
                let last = trippers::runs(&t).into_iter().next();
                let last = last.map_or("never run".into(), |r| {
                    let when = trip::session::when(r.started as u64, trip::session::now_secs());
                    format!("{} {when}", r.status(running.contains(&r.session)))
                });
                println!("{:<28} {:<22} {last}\n  {}", t.id, trippers::describe_schedule(&t.schedule), t.name);
            }
            Ok(())
        }
        TripperCommand::New { name, prompt, description, schedule, tools } => {
            let mut t = trippers::Tripper { name, prompt, description, schedule, tools, ..Default::default() };
            println!("{}", trippers::save(&mut t)?);
            Ok(())
        }
        TripperCommand::Run { tripper, wait } => {
            let t = find(&tripper)?;
            let sid = trip::daemon::run_tripper(&t.id)?;
            println!("started {} (session {sid})", t.name);
            if !wait {
                return Ok(());
            }
            loop {
                std::thread::sleep(std::time::Duration::from_millis(500));
                let Some(r) = trippers::runs(&t).into_iter().find(|r| r.session == sid) else { continue };
                if r.ok.is_some() {
                    println!("{}", if r.ok == Some(true) { r.answer } else { format!("failed: {}", r.error) });
                    break;
                }
            }
            Ok(())
        }
        TripperCommand::Runs { tripper, show } => {
            let t = find(&tripper)?;
            let runs = trippers::runs(&t);
            let running = trip::daemon::running();
            match show {
                Some(n) => {
                    let r = runs.get(n.saturating_sub(1)).ok_or_else(|| anyhow::anyhow!("there's no run {n}"))?;
                    for line in trippers::run_events(&r.file) {
                        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
                        match v["ev"].as_str() {
                            Some("step") => println!(
                                "- {} {}",
                                v["label"].as_str().unwrap_or(""),
                                v["detail"].as_str().unwrap_or("")
                            ),
                            Some("step_done") => println!("  {}", if v["ok"] == true { "ok" } else { "failed" }),
                            Some("confirm") => {
                                println!("  waiting for your ok: {}", v["detail"].as_str().unwrap_or(""))
                            }
                            Some("done") => println!(
                                "\n{}{}",
                                v["answer"].as_str().unwrap_or(""),
                                v["error"].as_str().unwrap_or("")
                            ),
                            _ => {}
                        }
                    }
                }
                None => {
                    for (i, r) in runs.iter().enumerate() {
                        let when = trip::session::when(r.started as u64, trip::session::now_secs());
                        let first = if r.ok == Some(false) { &r.error } else { &r.answer };
                        let first = first.lines().next().unwrap_or("");
                        println!(
                            "{:>3}  {:<10} {when:<12} {:<20} {first}",
                            i + 1,
                            r.status(running.contains(&r.session)),
                            r.trigger
                        );
                    }
                }
            }
            Ok(())
        }
        TripperCommand::Rm { tripper } => trippers::remove(&find(&tripper)?.id),
    }
}

/// `trip ask`: through tripd, or straight to the model when it can't be reached.
fn ask(question: &str) -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    match trip::daemon::ask(question, &mut |t| {
        let _ = write!(out, "{t}");
        let _ = out.flush();
    }) {
        Ok(stats) => {
            writeln!(out)?;
            if let Some(s) = stats {
                eprintln!("{s}");
            }
            Ok(())
        }
        Err(e) if e.to_string() == "no daemon" => model::ask(question),
        Err(e) => Err(e),
    }
}

/// The lines printed beside the logo. Each piece is skipped if it can't be read.
fn summary() -> Vec<String> {
    let mut lines = vec!["tripppin".to_string(), "a linux with an ai inside".to_string(), String::new()];
    let os = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())));
    if let Some(os) = os {
        lines.push(format!("system   {os}"));
    }
    if let Ok(kernel) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
        lines.push(format!("kernel   {}", kernel.trim()));
    }
    if let Ok(hw) = hwdetect::detect() {
        lines.push(format!("memory   {:.1} GiB", hw.memory_gib()));
        if let Ok(catalog) = Catalog::builtin() {
            lines.push(match catalog.recommend(&hw) {
                Some(t) if model::active_tier(&catalog, &model::models_dir()).is_some_and(|a| a.id == t.id) => {
                    format!("model    {} · ready", t.model)
                }
                Some(t) => format!("model    {} · not downloaded (sudo trip model pull)", t.model),
                None => "model    cloud key or your own server".to_string(),
            });
        }
    }
    lines
}

fn debug(cmd: DebugCommand) -> Result<()> {
    match cmd {
        DebugCommand::On { verbose } => {
            diag::set_enabled(true, verbose)?;
            println!("debug    on{} ({})", if verbose { " (verbose)" } else { "" }, diag::log_dir().display());
        }
        DebugCommand::Off => {
            diag::set_enabled(false, false)?;
            println!("debug    off");
        }
        DebugCommand::Status => {
            let lvl = diag::refresh();
            let state = match lvl {
                0 => "off",
                1 => "on",
                _ => "verbose",
            };
            println!("debug    {state}");
            println!("log      {}", diag::log_dir().display());
        }
        DebugCommand::Tail { lines } => {
            let out = diag::tail(lines);
            if !out.is_empty() {
                println!("{out}");
            }
        }
        DebugCommand::Clear => {
            diag::clear_logs()?;
            println!("cleared  {}", diag::log_dir().display());
        }
    }
    Ok(())
}

fn hw(json: bool) -> Result<()> {
    let hardware = hwdetect::detect()?;
    let catalog = Catalog::builtin()?;
    let recommended = catalog.recommend(&hardware);
    if json {
        let report = HwReport { hardware: &hardware, recommended };
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", render(&hardware, recommended));
    }
    Ok(())
}

fn render(hw: &Hardware, tier: Option<&Tier>) -> String {
    let mut out = format!("memory   {:.1} GiB\n", hw.memory_gib());
    let flags = if hw.cpu.flags.is_empty() { String::new() } else { format!(" · {}", hw.cpu.flags.join(" ")) };
    out += &format!("cpu      {} · {} threads{flags}\n", hw.cpu.model, hw.cpu.threads);
    if hw.gpus.is_empty() {
        out += "gpu      none found\n";
    }
    for gpu in &hw.gpus {
        let name = gpu.name.clone().unwrap_or_else(|| format!("{:?}", gpu.vendor).to_lowercase());
        let vram =
            gpu.vram_bytes.map_or("shared memory".to_string(), |b| format!("{:.1} GiB vram", b as f64 / 1073741824.0));
        out += &format!("gpu      {name} · {vram}\n");
    }
    out += &match tier {
        Some(t) => format!("model    {} · {:.1} GB download · on this machine\n", t.model, t.download_gb()),
        None => "model    needs a cloud key or your own server (under 7 GB)\n".to_string(),
    };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hwdetect::{Cpu, Gpu, Vendor};

    #[test]
    fn renders_a_laptop() {
        let hw = Hardware {
            memory_bytes: 16 * 1073741824,
            cpu: Cpu { model: "Test CPU".into(), threads: 8, flags: vec!["avx2".into()] },
            gpus: vec![Gpu { vendor: Vendor::Intel, name: None, vram_bytes: None }],
        };
        let catalog = Catalog::builtin().unwrap();
        let text = render(&hw, catalog.recommend(&hw));
        assert!(text.contains("memory   16.0 GiB"));
        assert!(text.contains("cpu      Test CPU · 8 threads · avx2"));
        assert!(text.contains("gpu      intel · shared memory"));
        assert!(text.contains("Qwen3.5 4B"));
    }
}
