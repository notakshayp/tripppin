//! 14 About: what this machine is and which versions it runs.

use super::ui::{self, work};
use crate::kit::{self, El, Icon, Key};
use crate::theme::Palette;
use iced::Task;
use trip::quiet::{self, Limited};
use trip::sysx;

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub host: String,
    pub cpu: Option<String>,
    pub memory: Option<String>,
    pub gpus: Vec<String>,
    pub disk: Option<String>,
    pub kernel: String,
    pub versions: Vec<String>,
}

#[derive(Default)]
pub struct State {
    data: Data,
    loaded: bool,
    debug: bool,
    export: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    /// Debug logging on or off for the whole session (`trip debug on/off`).
    Debug,
    Export,
    Exported(Result<String, String>),
}

/// `apk info -v trip tripppin-base`: one "name-version" per line.
pub fn parse_versions(out: &str) -> Vec<String> {
    out.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("WARNING")).map(str::to_string).collect()
}

fn load() -> Data {
    let hw = hwdetect::detect().ok();
    let (used, total) = sysx::disk();
    let kernel = quiet::command("uname")
        .arg("-sr")
        .out()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let mut versions = quiet::command("apk")
        .args(["info", "-v", "trip", "tripppin-base"])
        .out()
        .map(|o| parse_versions(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    if versions.is_empty() {
        versions.push(format!("desktop-{}", env!("CARGO_PKG_VERSION")));
    }
    Data {
        host: format!("{}@{}", sysx::user(), sysx::hostname()),
        cpu: hw.as_ref().map(|h| format!("{} · {} threads", h.cpu.model, h.cpu.threads)),
        memory: hw.as_ref().map(|h| format!("{:.1} GB", h.memory_gib())),
        gpus: hw
            .as_ref()
            .map(|h| {
                h.gpus
                    .iter()
                    .map(|g| {
                        let name = g.name.clone().unwrap_or_else(|| format!("{:?} graphics", g.vendor));
                        match g.vram_bytes {
                            Some(b) => format!("{name} · {:.0} GB", b as f64 / 1e9),
                            None => name,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default(),
        disk: (total > 0).then(|| format!("{} used of {}", ui::human(used), ui::human(total))),
        kernel,
        versions,
    }
}

/// `trip doctor --export`, from next to this program when it is there, else from PATH.
fn export() -> Result<String, String> {
    let sibling = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("trip"))).filter(|p| p.exists());
    let out = quiet::command(&sibling.map_or("trip".into(), |p| p.display().to_string()))
        .args(["doctor", "--export"])
        .out()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(format!("saved {}", String::from_utf8_lossy(&out.stdout).trim()))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().chars().take(120).collect())
    }
}

pub fn open() -> Task<Msg> {
    work(load).map(Msg::Loaded)
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            s.data = d;
            s.loaded = true;
            s.debug = trip::diag::refresh() > 0;
        }
        Msg::Debug => {
            let _ = trip::diag::set_enabled(!s.debug, false);
            s.debug = trip::diag::refresh() > 0;
        }
        Msg::Export => {
            s.export = Some("Writing…".into());
            return work(export).map(Msg::Exported);
        }
        Msg::Exported(r) => s.export = Some(r.unwrap_or_else(|e| format!("failed: {e}"))),
    }
    Task::none()
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let d = &s.data;
    let unknown = if s.loaded { "Unavailable here" } else { "Reading…" };
    let v = |o: &Option<String>| ui::value(o.as_deref().unwrap_or(unknown), p);
    let gpus: El<'_, Msg> = if d.gpus.is_empty() {
        ui::value(unknown, p)
    } else {
        ui::table(d.gpus.iter().map(|g| ui::value(g, p)).collect(), p)
    };
    ui::page(
        "",
        vec![
            ui::block(
                "System information",
                ui::table(
                    vec![
                        ui::setting("Device", "", ui::value(if s.loaded { d.host.as_str() } else { unknown }, p), p),
                        ui::setting("Processor", "", v(&d.cpu), p),
                        ui::setting("Memory", "", v(&d.memory), p),
                        ui::setting("Graphics", "", gpus, p),
                        ui::setting("Storage", "", v(&d.disk), p),
                        ui::setting(
                            "Kernel",
                            "",
                            ui::value(if d.kernel.is_empty() { unknown } else { d.kernel.as_str() }, p),
                            p,
                        ),
                        ui::setting(
                            "Versions",
                            "",
                            ui::table(d.versions.iter().map(|x| ui::value(x, p)).collect(), p),
                            p,
                        ),
                    ],
                    p,
                ),
                p,
            ),
            ui::spec(
                "Debug log",
                ui::line(vec![
                    crate::kit::toggle(s.debug, Msg::Debug, p),
                    ui::muted(trip::diag::log_dir().display(), p),
                ]),
                p,
            ),
            ui::spec(
                "Diagnostics",
                ui::wrap_row(vec![
                    kit::ikey(
                        Icon::Download,
                        "Export diagnostics",
                        Key::Ghost,
                        s.export.as_deref().is_none_or(|e| e != "Writing…").then_some(Msg::Export),
                        p,
                    ),
                    ui::muted(s.export.as_deref().unwrap_or("Redacted logs and settings, no keys"), p),
                ]),
                p,
            ),
        ],
        p,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_package_versions() {
        assert_eq!(
            parse_versions("trip-0.9.1-r3\ntripppin-base-0.9.1-r3\n\n"),
            vec!["trip-0.9.1-r3", "tripppin-base-0.9.1-r3"]
        );
        assert!(parse_versions("WARNING: x\n").is_empty());
    }
}
