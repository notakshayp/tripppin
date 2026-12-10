//! `trip doctor`: health checks, and `--export` for a redacted diagnostic bundle.

use anyhow::{Context, Result};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use trip::quiet::{self, Limited};
use trip::{model, paths, sysx};

struct Check {
    state: &'static str,
    name: &'static str,
    detail: String,
}

fn ck(ok: Option<bool>, name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        state: ["fail", "ok", "warn"][match ok {
            Some(false) => 0,
            Some(true) => 1,
            None => 2,
        }],
        name,
        detail: detail.into(),
    }
}

fn running(name: &str) -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        let base = |t: &str| t.rsplit('/').next().unwrap_or("").to_string();
        let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
        let first = String::from_utf8_lossy(cmd.split(|b| *b == 0).next().unwrap_or_default()).to_string();
        base(&first) == name || std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == name)
    })
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn checks() -> Vec<Check> {
    let mut v = Vec::new();
    let port = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], model::PORT)),
        std::time::Duration::from_millis(500),
    )
    .is_ok();
    v.push(ck(
        Some(running("llama-server") && port),
        "llama-server",
        if port {
            format!("answering on 127.0.0.1:{}", model::PORT)
        } else {
            "not answering (cloud model, or not started)".into()
        },
    ));
    let render = std::fs::read_dir("/dev/dri")
        .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("render")))
        .unwrap_or(false);
    let vk = quiet::command("vulkaninfo").arg("--summary").out().ok().filter(|o| o.status.success()).map(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .find_map(|l| l.trim().strip_prefix("deviceName").map(|n| n.trim_start_matches([' ', '=']).to_string()))
            .unwrap_or_else(|| "found".into())
    });
    v.push(ck(
        Some(render).filter(|r| *r),
        "gpu",
        match (&vk, render) {
            (Some(n), _) => format!("vulkan: {n}"),
            (None, true) => "render node present; vulkaninfo not available".into(),
            _ => "no /dev/dri render node (CPU only)".into(),
        },
    ));
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok();
    v.push(ck(
        Some(sig.is_some()),
        "hyprland",
        sig.map_or("not running in this session".into(), |s| format!("instance {}", &s[..s.len().min(12)])),
    ));
    let portals = running("xdg-desktop-portal");
    v.push(ck(
        Some(portals),
        "portals",
        if portals { "xdg-desktop-portal running" } else { "xdg-desktop-portal not running" },
    ));
    let (used, total) = sysx::disk();
    let pct = (used * 100).checked_div(total).unwrap_or(0);
    v.push(ck(Some(total > 0 && pct < 90), "disk", format!("{pct}% of {} GB used", total / 1_000_000_000)));
    let swaps = read("/proc/swaps");
    let zram = swaps.lines().any(|l| l.contains("zram"));
    v.push(ck(Some(zram).filter(|z| *z), "zram", if zram { "swap on zram" } else { "no zram swap" }));
    let doas = ["/etc/doas.conf", "/etc/doas.d/tripppin.conf"].iter().map(read).collect::<Vec<_>>().join("\n");
    let n = doas.lines().filter(|l| l.trim_start().starts_with("permit")).count();
    v.push(if n > 0 {
        ck(Some(true), "doas", format!("{n} permit rules"))
    } else {
        ck(None, "doas", "rules are root-only here, so they can't be checked")
    });
    v
}

fn report() -> String {
    let mut out = String::new();
    for c in checks() {
        let _ = writeln!(out, "[{:<4}] {:<13} {}", c.state, c.name, c.detail);
    }
    out
}

pub fn run(export: Option<Option<PathBuf>>) -> Result<()> {
    let text = report();
    match export {
        None => print!("{text}"),
        Some(dir) => {
            let out = bundle(&text, dir)?;
            println!("{}", out.display());
        }
    }
    Ok(())
}

/// Text with secrets masked: values after key-like words, and long token-shaped words.
pub fn redact(text: &str) -> String {
    const KEYS: [&str; 8] = ["key", "token", "secret", "password", "passwd", "bearer", "authorization", "psk"];
    text.lines()
        .map(|l| {
            let low = l.to_lowercase();
            let mut line = match KEYS.iter().filter_map(|k| low.find(k)).min() {
                Some(i) => match l[i..].find(['=', ':', ' ']) {
                    Some(j) => format!("{} [redacted]", &l[..i + j + 1]),
                    None => l.to_string(),
                },
                None => l.to_string(),
            };
            if line.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_').any(|w| {
                w.len() >= 28 && w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_ascii_alphabetic())
                    || (w.starts_with("sk-") && w.len() > 12)
            }) {
                line = "[redacted: token-like text]".into();
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn bundle(report: &str, dir: Option<PathBuf>) -> Result<PathBuf> {
    let dir = dir.unwrap_or_else(|| paths::expand("~/Downloads"));
    std::fs::create_dir_all(&dir).with_context(|| format!("can't make {}", dir.display()))?;
    let stamp = trip::timex::unix_now();
    let stage = std::env::temp_dir().join(format!("tripppin-diag-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&stage)?;
    let put = |name: &str, text: String| {
        let _ = std::fs::write(stage.join(name), redact(&text));
    };
    put("doctor.txt", report.to_string());
    // Only these are ever read; the AI folder, cloud keys, .env files and private keys never are.
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    put("hyprland.log", tail(&read(format!("{runtime}/hyprland.log")), 2000));
    put("tripppin-llm.log", tail(&read("/var/log/tripppin-llm.log"), 2000));
    put("messages", tail(&read("/var/log/messages"), 2000));
    put("os-loop.log", tail(&read(trip::diag::log_path()), 2000));
    put("trip.log", tail(&read(paths::cache_dir().join("trip.log")), 2000));
    put("os-release", read("/etc/os-release"));
    put("hw.json", hwdetect::detect().ok().and_then(|h| serde_json::to_string_pretty(&h).ok()).unwrap_or_default());
    let cfg = paths::config_dir();
    for f in ["appearance.json", "settings.conf", "ask-before"] {
        put(&format!("config-{f}"), read(cfg.join(f)));
    }
    if let Ok(d) = std::fs::read_dir(cfg.join("widgets")) {
        for e in d.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")) {
            put(&format!("widget-{}", e.file_name().to_string_lossy()), read(e.path()));
        }
    }
    let out = dir.join(format!("tripppin-diagnostics-{stamp}.tar.gz"));
    let ok = quiet::command("tar")
        .arg("-czf")
        .arg(&out)
        .arg("-C")
        .arg(&stage)
        .arg(".")
        .out()
        .is_ok_and(|o| o.status.success());
    let _ = std::fs::remove_dir_all(&stage);
    anyhow::ensure!(ok, "tar failed");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn secrets_never_survive() {
        let t = "api_key=sk-abcdefghijklmnop1234\nplain line\npsk=hunter2\nx 0123456789abcdef0123456789abcdef01 y";
        let r = redact(t);
        assert!(!r.contains("sk-abc") && !r.contains("hunter2") && !r.contains("0123456789abcdef"));
        assert!(r.contains("plain line"));
    }
}
