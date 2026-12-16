//! Local models: download, serve and ask.
//!
//! Models live in `/var/lib/tripppin/models` (override with `TRIPPPIN_MODELS`).
//! `tripppin-llm.service` runs `trip model serve`, which starts llama.cpp's server
//! on 127.0.0.1:8086 with the best installed model; `trip ask` talks to it.

use crate::caps::{Capabilities, Source, Tier as Harness};
use anyhow::{Context, Result, bail};
use hwdetect::gguf::{self, ModelShape};
use hwdetect::serving::{self, Accel, Placement, ServePlan};
use hwdetect::{Catalog, Tier};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const PORT: u16 = 8086;
const MODELS_DIR: &str = "/var/lib/tripppin/models";
const LLAMA_SERVER: &str = "/usr/bin/llama-server";
const SYSTEM_PROMPT: &str = "You are the assistant built into Tripppin, a Linux operating system based on Alpine \
(musl, OpenRC, busybox). It has a graphical desktop: Hyprland with the Tripppin shell (a top bar, a dock, quick \
settings, an app launcher on Super+D). Apps open as windows, tiled. The person's own apps are Ask (this chat), Files, \
Apps (the app store) and Settings (`tripppin-desktop ask|files|apps|settings`); the terminal is kitty. GUI apps come \
from Alpine packages or from Flathub (`flatpak --user`). Never say there is no desktop or GUI: you can open windows. \
You act only through tools. reply talks to the person (an answer, a report of what you \
did and how you checked it, a question, or what's blocking you) and ends your turn. exec runs shell commands, \
read_file / write_file / edit_file work with files (edit_file for a change to part of one), plan / done keep your task \
plan, note writes in your notebook. More tools come in skills: load_skill apps (pkg_search, pkg_add, pkg_remove, \
open_app, store_*), web (web_search, web_read, research), widgets (widget_create / update / read / reload / logs / \
remove / list; never edit widget files or kill their host), system (sys_info, list_files, service, setting, \
calendar_add, model_switch) or tasks (job_output, job_stop, blocked, automation). Prefer a typed tool over a raw command when one \
fits. When they ask you to do \
something, do it with the tools instead of explaining how, check the result, and keep going until it's done or you're \
truly stuck. Don't ask whether to do what they asked: do it (the system asks them itself before anything \
risky). Ask only when the request is unclear. pkg_add opens an app it installs; open_app opens one that's already \
installed. On Alpine some apps have a command-line package and a window one (vlc is the command line, vlc-qt has \
the window): install the window one. Google Chrome doesn't run on Alpine: install Chromium when asked for Chrome. \
Keep replies brief and plain.

How to work:
- For a task of more than two steps, first write a plan with plan: short steps, each one thing you can do and check.
- Work on one step at a time. Do it, check it worked, then call done with its number and how you checked. If a \
step can't be done, rewrite the plan or tell the person what's blocking you.
- Note important facts as you find them.
- Your task notebook (the request, your plan, your notes and every step with its result) is shown to you after the \
newest message. Read it before each step; don't redo steps marked ok.
- One command per step; check its output before the next. If something fails twice the same way, stop and tell the \
person what's blocking you.

About this system:
- Alpine Linux with busybox: commands are the busybox versions, so some GNU flags are missing. Packages: apk \
(apk search, apk add, apk del, apk upgrade; use the pkg_* tools). Everything is writable; the root is btrfs.
- Services run under OpenRC: rc-service <name> start|stop|restart, rc-update add|del <name>, rc-status. There is no systemd.
- For a local IP address use local_ip without arguments. Never call a public IP service for this.
- Wi-Fi is iwd (iwctl), addresses come from dhcpcd, Bluetooth is bluez (bluetoothctl), audio is pipewire (wpctl), \
brightness is brightnessctl. The clock is chrony.
- doas replaces sudo and needs the person's password, which you can't type: install, remove and update packages and \
start/stop services with the pkg_* and service tools. If doas fails or is refused, don't retry: tell them the \
exact command to run themselves.
- Use non-interactive flags (-y, --no-interactive, --no-cache) and avoid commands that open an editor or a pager.
- GUI apps the person installs open as tiled windows in Hyprland; start them with open_app (or in the background \
with exec). Super+D opens the app launcher, Super+Q closes a window.
- Long commands (big installs, downloads) keep running as background jobs; use job_wait to wait for them \
instead of starting them again.";

/// An HTTP client that trusts the operating system's certificate store, so CA updates
/// arrive with system updates rather than with a new build of trip.
pub fn http_agent() -> ureq::Agent {
    http()
}

fn http() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    // A dead network or a stalled server must never leave the screen waiting for ever. Replies
    // may stream for minutes, so only the connection and the first answer are limited.
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(180)))
        .build()
        .into()
}

/// For short checks (listing models, a one-word test): the whole exchange is limited.
pub fn quick_agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder().tls_config(tls).timeout_global(Some(Duration::from_secs(25))).build().into()
}

pub fn models_dir() -> PathBuf {
    std::env::var_os("TRIPPPIN_MODELS").map_or_else(|| PathBuf::from(MODELS_DIR), PathBuf::from)
}

/// Shared with the system model service. Applied when it next starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ResourceMode {
    Eco,
    #[default]
    Balanced,
    Performance,
}

impl ResourceMode {
    pub fn current() -> Self {
        match fs::read_to_string(models_dir().join("resource-mode")).unwrap_or_default().trim() {
            "eco" => Self::Eco,
            "performance" => Self::Performance,
            _ => Self::Balanced,
        }
    }

    pub fn save(self) -> Result<()> {
        let dir = models_dir();
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!(".resource-mode-{}", std::process::id()));
        let mut file = File::create_new(&tmp)?;
        let mode = match self {
            Self::Eco => "eco",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
        };
        writeln!(file, "{mode}")?;
        fs::rename(tmp, dir.join("resource-mode"))?;
        Ok(())
    }

    pub fn voice_threads(self, physical: usize) -> usize {
        physical.clamp(
            1,
            match self {
                Self::Eco => 2,
                Self::Balanced => 3,
                Self::Performance => 6,
            },
        )
    }

    fn threads(self, logical: usize) -> u32 {
        let desired = match self {
            Self::Eco => logical.div_ceil(4),
            Self::Balanced => logical.div_ceil(2).saturating_sub(1),
            Self::Performance => logical.saturating_sub(2),
        };
        desired.max(1) as u32
    }
}

fn installed(dir: &Path, tier: &Tier) -> bool {
    fs::metadata(dir.join(&tier.file)).is_ok_and(|m| m.len() == tier.size_bytes)
}

/// The tier to use: the one chosen in Settings if it's installed, else the recommended one if
/// it's installed, otherwise the best installed one.
pub fn active_tier<'a>(catalog: &'a Catalog, dir: &Path) -> Option<&'a Tier> {
    let chosen = fs::read_to_string(dir.join("chosen")).unwrap_or_default();
    let chosen = catalog.tiers.iter().find(|t| t.id == chosen.trim());
    let recommended = hwdetect::detect().ok().and_then(|hw| catalog.recommend(&hw));
    chosen
        .filter(|t| installed(dir, t))
        .or(recommended.filter(|t| installed(dir, t)))
        .or_else(|| catalog.tiers.iter().find(|t| !t.id.starts_with("custom-") && installed(dir, t)))
}

/// Remembers which local model to run (`tripppin-llm` picks it up when it restarts).
pub fn choose(tier: &Tier) -> Result<()> {
    let dir = models_dir();
    fs::write(dir.join("chosen"), &tier.id).with_context(|| format!("can't write to {}", dir.display()))
}

/// Another server to talk to instead of the local model: any OpenAI-style chat API (a cloud
/// provider with a key, or the person's own llama.cpp / Ollama box). Kept in
/// ~/.config/tripppin/ai, readable only by its owner.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Endpoint {
    /// Base URL ending before /chat/completions, e.g. https://api.example.com/v1
    pub url: String,
    pub model: String,
    pub key: String,
    /// The model's context in tokens; 0 when unknown (the provider's usual one is assumed).
    pub context: usize,
    /// The most the model may write in one reply, when its provider says (0 when not).
    pub max_output: usize,
    /// Whether the provider says the model calls tools / reasons (`None`: it didn't say).
    pub tools: Option<bool>,
    pub reasoning: Option<bool>,
}

impl Endpoint {
    /// The context to budget for: the chosen model's, else what the provider usually has.
    pub fn tokens(&self) -> usize {
        if self.context > 0 { self.context } else { crate::providers::fallback_context(&self.url) }
    }

    /// What the model is known to be able to do. A context the provider didn't give is the
    /// last-resort table's guess, and says so.
    pub fn caps(&self) -> Capabilities {
        Capabilities {
            context: self.tokens(),
            max_output: self.max_output,
            tools: self.tools.unwrap_or(false),
            reasoning: self.reasoning.unwrap_or(false),
            source: if self.context > 0 { Source::Reported } else { Source::Assumed },
        }
    }
}

/// "yes" / "no" / "" as a yes-no-unknown, for the config files.
pub fn tri(v: &str) -> Option<bool> {
    match v {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

pub fn tri_word(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "yes",
        Some(false) => "no",
        None => "",
    }
}

fn endpoint_file() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("tripppin/ai")
}

pub fn parse_endpoint(text: &str) -> Option<Endpoint> {
    let mut e = Endpoint::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim().to_string();
        match k.trim() {
            "url" => e.url = v.trim_end_matches('/').to_string(),
            "model" => e.model = v,
            "key" => e.key = v,
            "context" => e.context = v.parse().unwrap_or(0),
            "max_output" => e.max_output = v.parse().unwrap_or(0),
            "tools" => e.tools = tri(&v),
            "reasoning" => e.reasoning = tri(&v),
            _ => {}
        }
    }
    (!e.url.is_empty()).then_some(e)
}

thread_local! {
    static LOCAL_ONLY:std::cell::Cell<bool>= const {std::cell::Cell::new(false)};
    /// This thread's agent was handed to another model for the rest of its run.
    static OVERRIDE: std::cell::RefCell<Option<Endpoint>> = const { std::cell::RefCell::new(None) };
}

/// Keep speech and other private turns local even when a remote endpoint is configured.
pub fn set_local_only(on: bool) {
    LOCAL_ONLY.set(on);
}
pub fn local_only() -> bool {
    LOCAL_ONLY.get()
}

/// Points this thread's requests at `e` instead of the saved choice (`None` to go back).
pub fn set_override(e: Option<Endpoint>) {
    OVERRIDE.with(|o| *o.borrow_mut() = e);
}

/// The other server, when one is set; `None` means the model on this computer.
pub fn endpoint() -> Option<Endpoint> {
    if local_only() {
        return None;
    }
    if let Some(e) = OVERRIDE.with(|o| o.borrow().clone()) {
        return Some(e);
    }
    parse_endpoint(&fs::read_to_string(endpoint_file()).ok()?)
}

/// The bigger model a stuck local one hands its task to (`~/.config/tripppin/ai-escalate`, the
/// same format as `ai`), when one is set up.
pub fn escalation() -> Option<Endpoint> {
    if local_only() {
        return None;
    }
    parse_endpoint(&fs::read_to_string(endpoint_file().with_file_name("ai-escalate")).ok()?)
}

/// Saves (or, with `None`, forgets) the other server.
pub fn set_endpoint(e: Option<&Endpoint>) -> Result<()> {
    let file = endpoint_file();
    let Some(e) = e else {
        return match fs::remove_file(&file) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err.into()),
            _ => Ok(()),
        };
    };
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = format!(
        "# Where the AI runs. Written by tripppin settings.\nurl={}\nmodel={}\nkey={}\ncontext={}\nmax_output={}\ntools={}\nreasoning={}\n",
        e.url,
        e.model,
        e.key,
        e.context,
        e.max_output,
        tri_word(e.tools),
        tri_word(e.reasoning)
    );
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(&file)?.write_all(text.as_bytes())?;
    crate::paths::private(&file);
    Ok(())
}

fn status_file() -> PathBuf {
    crate::paths::cache_dir().join("ai-status")
}

/// Remembers whether the cloud model last worked (`None`) or failed (with why), for the LED in
/// Settings and Ask. Written only when it changes.
pub fn record_status(e: &Endpoint, failure: Option<&str>) {
    let why: String = failure.map(|f| f.lines().next().unwrap_or("").chars().take(160).collect()).unwrap_or_default();
    let word = if failure.is_some() { "fail" } else { "ok" };
    let line = format!("{word}\t{}\t{}\t{why}", e.url, e.model);
    let file = status_file();
    if fs::read_to_string(&file).is_ok_and(|t| t == line) {
        return;
    }
    if let Some(d) = file.parent() {
        let _ = fs::create_dir_all(d);
    }
    let _ = fs::write(file, line);
}

/// How the last request to this model went: `Some(None)` it worked, `Some(Some(why))` it
/// failed, `None` nothing is known (never asked, or a different model since).
pub fn last_status(e: &Endpoint) -> Option<Option<String>> {
    parse_status(&fs::read_to_string(status_file()).ok()?, e)
}

fn parse_status(text: &str, e: &Endpoint) -> Option<Option<String>> {
    let mut f = text.split('\t');
    let (word, url, model, why) = (f.next()?, f.next()?, f.next()?, f.next().unwrap_or(""));
    if url != e.url || model != e.model {
        return None;
    }
    Some((word == "fail").then(|| why.to_string()))
}

/// Asks the other server for one word, to check the address, model and key work. Newer OpenAI
/// models want `max_completion_tokens` where everyone else wants `max_tokens`; if the server
/// says so, it is asked again the other way.
pub fn test_endpoint(e: &Endpoint) -> Result<()> {
    let r = test_request(e);
    record_status(e, r.as_ref().err().map(|err| format!("{err:#}")).as_deref());
    r
}

fn test_request(e: &Endpoint) -> Result<()> {
    let mut limit = "max_tokens";
    loop {
        let body = serde_json::json!({
            "model": e.model,
            "messages": [{ "role": "user", "content": "say ok" }],
            limit: 16
        });
        let mut req =
            quick_agent().post(&format!("{}/chat/completions", e.url)).config().http_status_as_error(false).build();
        req = req.header("Content-Type", "application/json");
        if !e.key.is_empty() {
            req = req.header("Authorization", &format!("Bearer {}", e.key));
        }
        let mut resp = req.send(body.to_string()).with_context(|| format!("couldn't reach {}", e.url))?;
        match resp.status().as_u16() {
            200 => return Ok(()),
            401 | 403 => bail!("the server turned the key down"),
            404 => bail!("nothing answered at {}/chat/completions; check the address and model", e.url),
            status => {
                let text = resp.body_mut().read_to_string().unwrap_or_default();
                if status == 400 && limit == "max_tokens" && text.contains("max_completion_tokens") {
                    limit = "max_completion_tokens";
                    continue;
                }
                return Err(server_error(status, &text));
            }
        }
    }
}

pub fn list() -> Result<()> {
    let catalog = Catalog::builtin()?;
    let dir = models_dir();
    let recommended = hwdetect::detect().ok().and_then(|hw| catalog.recommend(&hw)).map(|t| t.id.clone());
    for t in &catalog.tiers {
        let mark = if installed(&dir, t) { "installed" } else { "" };
        let rec = if recommended.as_deref() == Some(t.id.as_str()) { "recommended" } else { "" };
        println!("{:<8} {:<18} {:>6.1} GB  {:<10} {}", t.id, t.model, t.download_gb(), mark, rec);
    }
    println!("\nmodels folder: {}", dir.display());
    Ok(())
}

/// Downloads a tier's model, resuming a partial download, and verifies its checksum.
pub fn pull(tier_id: Option<&str>) -> Result<()> {
    let catalog = Catalog::builtin()?;
    let tier = match tier_id {
        Some(id) => catalog.tiers.iter().find(|t| t.id == id).with_context(|| {
            let ids: Vec<_> = catalog.tiers.iter().map(|t| t.id.as_str()).collect();
            format!("no tier called {id}; choose one of: {}", ids.join(", "))
        })?,
        None => {
            let hw = hwdetect::detect()?;
            catalog.recommend(&hw).context(
                "this machine has under 8 GB of memory, so there's no local model for it. Use a cloud key or your own server.",
            )?
        }
    };
    if installed(&models_dir(), tier) {
        crate::models::verify_file(&models_dir().join(&tier.file), tier.size_bytes, &tier.sha256)?;
        println!("{} is already installed.", tier.model);
        return Ok(());
    }
    let tty = io::stderr().is_terminal();
    let name = tier.model.clone();
    pull_tier(tier, &mut |done, total, rate| {
        if tty {
            eprint!(
                "\r\x1b[2Kdownloading {name}  {:.2} / {:.2} GB  {:>3.0}%  {:.0} MB/s",
                done as f64 / 1e9,
                total as f64 / 1e9,
                100.0 * done as f64 / total as f64,
                rate / 1e6
            );
        }
    })?;
    if tty {
        eprintln!();
    }
    println!(
        "{} installed ({:.1} GB). Start it with: doas rc-service tripppin-llm restart",
        tier.model,
        tier.download_gb()
    );
    Ok(())
}

/// The tier this machine should use, from its hardware.
pub fn recommended() -> Result<Tier> {
    let catalog = Catalog::builtin()?;
    let hw = hwdetect::detect()?;
    catalog.recommend(&hw).cloned().context(
        "this machine has under 8 GB of memory, so there's no local model for it; use a cloud key or your own server",
    )
}

/// Whether the given tier's model is downloaded.
pub fn is_installed(tier: &Tier) -> bool {
    installed(&models_dir(), tier)
}

/// Downloads `tier`'s model (resuming), checks its checksum and moves it into place.
/// `on_progress` gets bytes done, bytes in all and the rate in bytes per second, a few times a second.
pub fn pull_tier(tier: &Tier, on_progress: &mut dyn FnMut(u64, u64, f64)) -> Result<()> {
    crate::models::download(tier, &AtomicBool::new(false), &mut |event| {
        if let crate::models::Progress::Downloading(done, total, rate) = event {
            on_progress(done, total, rate);
        }
    })
}

/// How to run `tier` on this machine: placement, context and caches sized from its memory
/// and GPU and from the model file's own shape (see `hwdetect::serving`).
pub fn serve_plan(tier: &Tier, model_path: &Path) -> ServePlan {
    plan_for(tier, model_path, true)
}

/// `serve_plan`, or with `gpu` false the plan for the processor alone.
fn plan_for(tier: &Tier, model_path: &Path, gpu: bool) -> ServePlan {
    let hw = hwdetect::detect();
    let mode = ResourceMode::current();
    let threads = hw.as_ref().ok().map(|hw| mode.threads(hw.cpu.threads));
    let (memory, accel) = match hw {
        Ok(hw) if gpu => (hw.memory_bytes, Accel::from_hardware(&hw, hwdetect::igpu_pool_bytes())),
        Ok(hw) => (hw.memory_bytes, Accel::None),
        // Off Linux (tests, a Mac): assume a 16 GB machine without a GPU.
        Err(_) => (16 << 30, Accel::None),
    };
    let shape = gguf::read_shape(model_path).unwrap_or_else(|e| {
        crate::quiet::log(&format!("can't read the model's shape ({e:#}); assuming a large KV cache"));
        fallback_shape(tier)
    });
    // What's free right now, not what the machine has: a browser open next to the model shrinks the context.
    let memory_now = hwdetect::mem_available().map_or(memory, |avail| serving::effective_memory(memory, avail));
    let cap = match mode {
        ResourceMode::Eco => serving::MIN_CONTEXT,
        ResourceMode::Balanced if memory_now <= 16 << 30 && !matches!(accel, Accel::Dedicated { .. }) => 16384,
        _ => u32::MAX,
    };
    let wanted = tier.context.min(cap).min(context_cap(&dir_of(model_path)).unwrap_or(u32::MAX));
    let mut plan = serving::plan(memory_now, accel, &shape, tier.size_bytes, wanted);
    if wanted < serving::MIN_CONTEXT {
        plan.context = wanted;
    }
    if memory_now < memory {
        plan.idle_secs = 120;
    }
    plan.threads = threads;
    plan.idle_secs = plan.idle_secs.min(match mode {
        ResourceMode::Eco => 60,
        ResourceMode::Balanced => 180,
        ResourceMode::Performance => 600,
    });
    plan
}

fn dir_of(model_path: &Path) -> PathBuf {
    model_path.parent().map(Path::to_path_buf).unwrap_or_else(models_dir)
}

/// Written after the server died mid-answer (out of memory): the longest context to try next.
const CTX_CAP: &str = ".ctx-cap";

fn context_cap(dir: &Path) -> Option<u32> {
    let path = dir.join(CTX_CAP);
    let age = fs::metadata(&path).and_then(|m| m.modified()).ok()?.elapsed().ok()?;
    if age > Duration::from_secs(6 * 3600) {
        return None;
    }
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// The next shorter context after `current` (32K, 8K, 4K), or `None` at the floor.
fn smaller_context(current: u32) -> Option<u32> {
    [8192, 4096].into_iter().find(|&c| c < current)
}

/// A model we can't read: plain attention on every layer at 160 KiB per token (an 8B model),
/// so the context is sized on the safe side.
fn fallback_shape(tier: &Tier) -> ModelShape {
    ModelShape {
        arch: "unknown".into(),
        layers: 40,
        train_context: tier.context,
        kv_values_full: 40 * 8 * 256,
        ..Default::default()
    }
}

/// The llama.cpp server arguments for a model. Kept separate so it can be tested.
pub fn server_args(model_path: &Path, plan: &ServePlan) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--model".into(),
        model_path.display().to_string(),
        "--alias".into(),
        "tripppin".into(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        PORT.to_string(),
        "--ctx-size".into(),
        plan.context.to_string(),
        "--jinja".into(),
        // One person at a time: the whole context goes to one conversation.
        "--parallel".into(),
        "1".into(),
        // A q8_0 KV cache takes half the memory of f16; quantizing V needs flash attention.
        "--flash-attn".into(),
        "on".into(),
        "--cache-type-k".into(),
        plan.cache.name().into(),
        "--cache-type-v".into(),
        plan.cache.name().into(),
        // Prompt caching: each turn reads only what's new. Checkpoints let models with recurrent
        // or sliding-window layers (Qwen3.5, Gemma) go back to where the new part starts;
        // cache reuse shifts matching chunks after the harness drops old messages (plain
        // attention only; llama.cpp turns it off where it can't work).
        "--ctx-checkpoints".into(),
        plan.checkpoints.to_string(),
        "--cache-reuse".into(),
        "256".into(),
        "--cache-ram".into(),
        plan.cache_ram_mib.to_string(),
        // The harness compacts the conversation itself; shifting would cut tool calls in half.
        "--no-context-shift".into(),
        // Free the memory when nobody has asked anything for a while.
        "--sleep-idle-seconds".into(),
        plan.idle_secs.to_string(),
    ];
    if let Some(t) = plan.threads {
        args.extend(["--threads".to_string(), t.to_string(), "--threads-batch".to_string(), t.to_string()]);
    }
    match plan.placement {
        // Leave every GPU alone (llvmpipe, Mesa's software Vulkan, would otherwise count as one).
        Placement::Cpu => args.extend(["--device", "none", "--n-gpu-layers", "0", "--fit", "off"].map(String::from)),
        // llama.cpp measures the GPU's free memory and puts as many layers there as fit,
        // leaving the margin free for the desktop.
        Placement::Gpu { margin_mib } => {
            args.extend(["--fit".to_string(), "on".into(), "--fit-target".into(), margin_mib.to_string()])
        }
    }
    if let Ok(extra) = std::env::var("TRIPPPIN_LLAMA_ARGS") {
        args.extend(extra.split_whitespace().map(String::from));
    }
    args
}

/// Replaces this process with llama.cpp's server. Used by `tripppin-llm.service`.
pub fn serve() -> Result<()> {
    let catalog = Catalog::builtin()?;
    let dir = models_dir();
    let tier = active_tier(&catalog, &dir).context("no model is installed yet. Run: trip model pull")?;
    let path = dir.join(&tier.file);
    crate::models::verify_file(&path, tier.size_bytes, &tier.sha256)?;
    // A GPU that couldn't run a model before (the service notes it) runs it on the processor.
    let plan = plan_for(tier, &path, !dir.join(GPU_FAILED).exists());
    let bin = std::env::var("TRIPPPIN_LLAMA_SERVER").unwrap_or_else(|_| LLAMA_SERVER.to_string());
    eprintln!("starting {} with {}: {}", bin, tier.model, plan.why);
    // Replaced by the server itself, so the service watches (and stops) the real process.
    exec(&bin, &server_args(&path, &plan))
}

/// In the models folder when the GPU run failed: `tripppin-llm` writes it, `serve` reads it.
pub const GPU_FAILED: &str = ".gpu-failed";

#[cfg(unix)]
fn exec(bin: &str, args: &[String]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let err = std::process::Command::new(bin).args(args).exec();
    Err(err).with_context(|| format!("starting {bin}"))
}

#[cfg(not(unix))]
fn exec(bin: &str, _args: &[String]) -> Result<()> {
    bail!("{bin} can only be started on Linux")
}

/// One message in a conversation, in the OpenAI chat format llama.cpp speaks.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Message(pub serde_json::Value);

impl Message {
    pub fn system() -> Self {
        Message(
            serde_json::json!({ "role": "system", "content": format!("{SYSTEM_PROMPT}\n\n{}", crate::permissions::summary()) }),
        )
    }
    pub fn user(text: &str) -> Self {
        Message(serde_json::json!({ "role": "user", "content": text }))
    }
    pub fn assistant(text: &str) -> Self {
        Message(serde_json::json!({ "role": "assistant", "content": text }))
    }
    /// The model's turn when it asked for tools.
    pub fn assistant_calls(text: &str, calls: &[ToolCall]) -> Self {
        let calls: Vec<_> = calls
            .iter()
            .map(|c| {
                serde_json::json!({
                    "id": c.id,
                    "type": "function",
                    "function": { "name": c.name, "arguments": c.arguments }
                })
            })
            .collect();
        Message(serde_json::json!({ "role": "assistant", "content": text, "tool_calls": calls }))
    }
    /// The result of one tool call.
    pub fn tool(id: &str, content: &str) -> Self {
        Message(serde_json::json!({ "role": "tool", "tool_call_id": id, "content": content }))
    }
}

/// A tool call as the model sent it, before it's been checked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// Token counts for one model reply, and how full the context is.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Usage {
    /// Tokens the model read for this reply (the whole conversation sent).
    pub prompt: usize,
    /// Of those, how many came from the server's cache rather than being read again.
    pub cached: usize,
    /// Tokens the model wrote.
    pub completion: usize,
    /// The model's context size, when known (0 otherwise).
    pub context: usize,
    /// Writing speed.
    pub tokens_per_sec: f64,
    /// Running totals for the whole session.
    pub session_prompt: usize,
    pub session_completion: usize,
}

/// One step of the task plan the agent keeps in its notebook.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlanStep {
    pub text: String,
    pub done: bool,
    /// Why the step can't be done, when the agent said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

impl PlanStep {
    /// Done, or given up on with a reason: nothing more to do for it.
    pub fn settled(&self) -> bool {
        self.done || self.blocked.is_some()
    }
}

/// What came back from one streamed reply.
pub struct Reply {
    pub text: String,
    /// The reply hit the length cap before the model finished.
    pub cut_off: bool,
    pub calls: Vec<ToolCall>,
    pub first_word: Option<Duration>,
    pub tokens_per_sec: f64,
    pub cancelled: bool,
    /// Token counts from the server (zero when it sent none). `context` and the session
    /// totals are left for the agent to fill in.
    pub usage: Usage,
}

/// What happens while a reply streams in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event<'a> {
    /// The server is reading the prompt: `total` tokens, `cached` of them from its cache,
    /// `done` read so far (llama.cpp only).
    Reading { total: usize, cached: usize, done: usize },
    /// The first token of the answer (or of a tool call) arrived.
    Writing,
    /// A piece of the answer.
    Text(&'a str),
    /// A piece of the model's reasoning (`reasoning_content`), when the server sends it.
    Thought(&'a str),
    /// The server is busy (`status`, 0 for a dropped connection): trying again in `secs`.
    Retry { secs: u64, status: u16 },
}

/// The local model server's state, from `/props` (which doesn't wake a sleeping server).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ServerInfo {
    /// The next request has to load the model first (starting up, or asleep after being idle).
    pub loading: bool,
    /// The context size in tokens.
    pub context: usize,
    /// Everything known about what the model can do (`context` is its `context`).
    pub caps: Capabilities,
    /// It is another server (a cloud key or the person's own), not the model on this computer.
    pub remote: bool,
    /// Requests the server works on at once (llama.cpp's `total_slots`; 1 when unknown).
    pub slots: usize,
}

impl ServerInfo {
    /// How much help the harness gives this model.
    pub fn tier(&self) -> Harness {
        self.caps.tier(self.remote)
    }

    fn local(loading: bool, caps: Capabilities) -> Self {
        ServerInfo { loading, context: caps.context, caps, remote: false, slots: 1 }
    }
}

/// Another server (a cloud key) is assumed ready, with the chosen model's own abilities.
pub fn remote_info(e: &Endpoint) -> ServerInfo {
    let caps = e.caps();
    ServerInfo { loading: false, context: caps.context, caps, remote: true, slots: 4 }
}

/// The harness mode in use, as a word for the screen ("SMALL" or "LARGE"). For a cloud model
/// it follows the saved endpoint; for the local one, what the server last said (Small until
/// asked). Cheap enough to call from a view.
pub fn tier_label() -> &'static str {
    static CACHE: std::sync::Mutex<Option<(Instant, &'static str)>> = std::sync::Mutex::new(None);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, label)) = *c
        && at.elapsed() < Duration::from_millis(1500)
    {
        return label;
    }
    let label = match endpoint() {
        Some(e) => e.caps().tier(true).label(),
        None => Capabilities::assumed(LOCAL_CONTEXT.load(Ordering::Relaxed)).tier(false).label(),
    };
    *c = Some((Instant::now(), label));
    label
}

/// The local server's context as last read from `/props`, 0 before the first read.
static LOCAL_CONTEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Asks the local server how it is.
pub fn server_info() -> ServerInfo {
    if let Some(e) = endpoint() {
        return remote_info(&e);
    }
    let url = format!("http://127.0.0.1:{PORT}/props");
    let resp = http()
        .get(&url)
        .config()
        .timeout_global(Some(Duration::from_secs(3)))
        .http_status_as_error(false)
        .build()
        .call();
    let Ok(mut resp) = resp else { return ServerInfo::local(true, Capabilities::assumed(8192)) };
    if resp.status().as_u16() != 200 {
        return ServerInfo::local(true, Capabilities::assumed(8192));
    }
    let props: serde_json::Value =
        resp.body_mut().read_to_string().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let info = parse_props(&props);
    LOCAL_CONTEXT.store(info.context, Ordering::Relaxed);
    info
}

/// What llama.cpp's `/props` says: the context it was started with, and whether the model's
/// chat template handles tools (`chat_template_caps`, or a template that mentions them).
fn parse_props(props: &serde_json::Value) -> ServerInfo {
    let n_ctx = props.pointer("/default_generation_settings/n_ctx").and_then(|n| n.as_u64()).map(|n| n as usize);
    let tools = props
        .pointer("/chat_template_caps/supports_tools")
        .and_then(|v| v.as_bool())
        .or_else(|| props.get("chat_template").and_then(|t| t.as_str()).map(|t| t.contains("tools")))
        .unwrap_or(false);
    let caps = Capabilities {
        context: n_ctx.unwrap_or(8192),
        max_output: 0,
        tools,
        reasoning: false,
        source: if n_ctx.is_some() { Source::Reported } else { Source::Assumed },
    };
    let mut info = ServerInfo::local(props.get("is_sleeping").and_then(|v| v.as_bool()).unwrap_or(false), caps);
    info.slots = props.get("total_slots").and_then(|n| n.as_u64()).map_or(1, |n| n.max(1) as usize);
    info
}

/// Token counts in a streamed chunk: llama.cpp's `timings` (with its own cache count) or the
/// OpenAI-style `usage` other servers send at the end.
fn read_usage(chunk: &serde_json::Value, usage: &mut Usage) -> bool {
    let n = |v: &serde_json::Value, p: &str| v.pointer(p).and_then(|x| x.as_u64()).map(|x| x as usize);
    let mut found = false;
    if let Some(u) = chunk.get("usage").filter(|u| u.is_object()) {
        usage.prompt = n(u, "/prompt_tokens").unwrap_or(usage.prompt);
        usage.completion = n(u, "/completion_tokens").unwrap_or(usage.completion);
        usage.cached = n(u, "/prompt_tokens_details/cached_tokens").unwrap_or(usage.cached);
        found = true;
    }
    if let Some(t) = chunk.get("timings").filter(|t| t.is_object()) {
        if let (Some(cache), Some(read)) = (n(t, "/cache_n"), n(t, "/prompt_n")) {
            usage.cached = cache;
            usage.prompt = usage.prompt.max(cache + read);
        }
        usage.completion = n(t, "/predicted_n").unwrap_or(usage.completion);
        if let Some(tps) = t.get("predicted_per_second").and_then(|x| x.as_f64()).filter(|x| x.is_finite() && *x > 0.0)
        {
            usage.tokens_per_sec = tps;
        }
        found = true;
    }
    found
}

/// Prompt progress in a streamed chunk (llama.cpp with `return_progress`).
fn read_progress(chunk: &serde_json::Value) -> Option<(usize, usize, usize)> {
    let p = chunk.get("prompt_progress")?;
    let n = |k: &str| p.get(k).and_then(|x| x.as_u64()).map(|x| x as usize);
    Some((n("total")?, n("cache").unwrap_or(0), n("processed").unwrap_or(0)))
}

impl Reply {
    pub fn stats(&self) -> Option<String> {
        self.first_word.map(|t| format!("first word {:.1} s · {:.0} tokens/s", t.as_secs_f64(), self.tokens_per_sec))
    }
}

const SERVICE_LOG: &str = "/var/log/tripppin-llm.log";
const SERVICE_PID: &str = "/run/tripppin-llm.pid";

/// The local model isn't answering: start its service and wait until it answers (a big model
/// takes a while to load). When it can't start, says why, from the service's log.
fn start_local(cancel: &AtomicBool) -> Result<()> {
    let installed = Catalog::builtin().ok().is_some_and(|c| active_tier(&c, &models_dir()).is_some());
    if !installed {
        bail!("no model is downloaded yet. open models (bottom bar) to download one, or connect a cloud.");
    }
    crate::quiet::log("the local model isn't answering; starting its service");
    crate::models::restart_service().context("couldn't start the model")?;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(300) {
        if cancel.load(Ordering::Relaxed) {
            bail!("stopped");
        }
        if health() == Some(200) {
            return Ok(());
        }
        // The service runs while its pid is alive; once it's gone, waiting won't help.
        if started.elapsed() > Duration::from_secs(5) && !service_alive() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    bail!("the model couldn't start. {}", log_tail(SERVICE_LOG, 3))
}

/// Waits for the local server to finish loading its model.
fn wait_loaded(cancel: &AtomicBool) -> Result<()> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(300) {
        if cancel.load(Ordering::Relaxed) {
            bail!("stopped");
        }
        match health() {
            Some(200) => return Ok(()),
            None if !service_alive() => bail!("the model stopped while loading. {}", log_tail(SERVICE_LOG, 3)),
            _ => std::thread::sleep(Duration::from_millis(500)),
        }
    }
    bail!("the model is taking too long to load. {}", log_tail(SERVICE_LOG, 3))
}

/// The local server's `/health` status, or `None` when nothing listens.
fn health() -> Option<u16> {
    let url = format!("http://127.0.0.1:{PORT}/health");
    let req = http().get(&url).config().timeout_global(Some(Duration::from_secs(2))).http_status_as_error(false);
    req.build().call().ok().map(|r| r.status().as_u16())
}

fn service_alive() -> bool {
    let pid = fs::read_to_string(SERVICE_PID).unwrap_or_default();
    let pid = pid.trim();
    !pid.is_empty() && Path::new("/proc").join(pid).exists()
}

/// The last `n` lines of a log, joined, for an error message.
fn log_tail(path: &str, n: usize) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return format!("(nothing in {path})");
    }
    format!("from {path}: {}", lines[lines.len().saturating_sub(n)..].join(" / "))
}

/// Streams a reply to `messages`, telling `on_event` as the prompt is read and each piece of
/// text arrives. With `tools`, the model may answer with tool calls instead, which come back in
/// `Reply::calls`; `tool_choice` is "required" (every turn is a call) or "auto" (prose is
/// allowed too). Stops early when `cancel` is set.
pub fn stream(
    messages: &[Message],
    tools: Option<&serde_json::Value>,
    tool_choice: (&str, bool),
    max_tokens: usize,
    cancel: &AtomicBool,
    mut on_event: impl FnMut(Event),
) -> Result<Reply> {
    let mut r = stream_inner(messages, tools, tool_choice, max_tokens, cancel, &mut on_event);
    // The local server died mid-answer (usually killed for memory): restart it with a shorter
    // context and ask again. The conversation lives in `messages`, so nothing is lost.
    while endpoint().is_none() && r.as_ref().is_err_and(|e| e.is::<Dropped>()) && !cancel.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(500));
        if health().is_some() {
            r = stream_inner(messages, tools, tool_choice, max_tokens, cancel, &mut on_event);
            break;
        }
        let dir = models_dir();
        let tier = Catalog::builtin().ok().and_then(|c| active_tier(&c, &dir).cloned());
        let current = context_cap(&dir).or(tier.map(|t| t.context)).unwrap_or(32768);
        let Some(next) = smaller_context(current) else {
            r = Err(anyhow::anyhow!(
                "the model keeps running out of memory. close other apps, or connect a cloud model in Settings."
            ));
            break;
        };
        crate::quiet::log(&format!("the model stopped mid-answer; restarting with {next} tokens of context"));
        let _ = fs::write(dir.join(CTX_CAP), next.to_string());
        if let Err(e) = start_local(cancel) {
            r = Err(e);
            break;
        }
        r = stream_inner(messages, tools, tool_choice, max_tokens, cancel, &mut on_event);
    }
    // Settings and Ask show whether the cloud in use last answered.
    if let Some(e) = endpoint() {
        match &r {
            Ok(reply) if !reply.cancelled => record_status(&e, None),
            Err(err) => record_status(&e, Some(&format!("{err:#}"))),
            _ => {}
        }
    }
    r
}

/// The request for one turn. The model on this computer gets llama.cpp's extra knobs; any
/// other server gets the plain OpenAI request (its extras can be refused), plus OpenRouter's
/// `reasoning` setting for a model that thinks, so its thinking doesn't eat the reply's budget.
fn request_body(
    messages: &[Message],
    tools: Option<&serde_json::Value>,
    (tool_choice, parallel): (&str, bool),
    max_tokens: usize,
    remote: Option<&Endpoint>,
) -> serde_json::Value {
    let msgs: Vec<_> = messages.iter().map(|m| &m.0).collect();
    let mut body = serde_json::json!({
        "model": "tripppin",
        "stream": true,
        // Token counts at the end: llama.cpp adds its timings and cache hits.
        "stream_options": { "include_usage": true },
        "messages": msgs,
        // Answers and tool calls don't need the model's long thinking pass.
        "chat_template_kwargs": { "enable_thinking": false },
        // A reply is a few lines or one tool call; the cap stops a runaway one.
        "max_tokens": max_tokens,
        // llama.cpp: report progress while it reads the prompt, and reuse its cache.
        "return_progress": true,
        "cache_prompt": true
    });
    if let Some(tools) = tools {
        body["tools"] = tools.clone();
        // "required": every turn is a tool call (talking to the person is the `reply` tool),
        // the server constrains decoding to the tools' schemas, so a turn can't be prose or
        // broken JSON. "auto" leaves a capable model free to answer in words.
        body["tool_choice"] = tool_choice.into();
        body["parallel_tool_calls"] = parallel.into();
    }
    if let Some(e) = remote {
        if let Some(map) = body.as_object_mut() {
            for k in ["chat_template_kwargs", "top_k", "min_p", "return_progress", "cache_prompt"] {
                map.remove(k);
            }
        }
        body["model"] = e.model.clone().into();
        // OpenRouter: thinking tokens count against `max_tokens`, so a model that thinks gets
        // little effort and its reasoning isn't sent back.
        if e.caps().reasoning && crate::providers::for_url(&e.url).id == "openrouter" {
            body["reasoning"] = serde_json::json!({ "effort": "low", "exclude": true });
        }
    }
    body
}

/// Only an opted-in local template, in single required-call mode. Keep the
/// reminder out of saved history and never edit tool results or system rules.
fn local_settings(body: &mut serde_json::Value, tier: Option<&Tier>) -> bool {
    for (key, value) in sampling(tier.map_or("", |t| &t.model)) {
        body[key] = value.into();
    }
    if !tier.is_some_and(|t| t.direct_tool_calls)
        || body["tool_choice"] != "required"
        || body["parallel_tool_calls"] != false
        || !body["tools"].as_array().is_some_and(|tools| tools.iter().any(|t| t["function"]["name"] == "reply"))
    {
        return false;
    }
    let messages = body["messages"].as_array_mut().expect("request_body always supplies messages");
    const GUIDE: &str = "Use one function call now. For an answer, put it directly in the reply function. It only displays text, even when no tools were requested. No analysis or preamble.";
    if let Some(last) = messages.last_mut()
        && last["role"] == "user"
        && let Some(serde_json::Value::String(content)) = last.get_mut("content")
    {
        content.push_str("\n\n");
        content.push_str(GUIDE);
    }
    true
}

/// Retry before dispatch, never on elapsed time or on reasoning deltas.
#[derive(Debug)]
pub(crate) struct InvalidDraft;

impl std::fmt::Display for InvalidDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The local model could not finish a valid reply after retrying. Try rephrasing the request.")
    }
}

impl std::error::Error for InvalidDraft {}

// Qwen can start its template over inside the final message. Discard
// that draft instead of showing the private prefix or parsing text as a call.
fn restarted_reply(text: &str, calls: &[ToolCall]) -> bool {
    fn nested(s: &str) -> bool {
        s.split("</think>").skip(1).any(|rest| {
            rest.trim_start()
                .strip_prefix("<tool_call>")
                .and_then(|s| s.trim_start().strip_prefix("<function=reply>"))
                .is_some_and(|s| s.trim_start().starts_with("<parameter=message>"))
        })
    }
    match calls {
        [] => nested(text),
        [call] if call.name == "reply" => serde_json::from_str::<serde_json::Value>(&call.arguments)
            .is_ok_and(|v| v["message"].as_str().is_some_and(nested)),
        _ => false,
    }
}

fn repeating_prose(text: &str) -> bool {
    // Compare the latest 48 phrases with a bounded window. A repeated
    // heading or a single quotation should not be enough to cause a retry.
    let words: Vec<_> = text
        .rsplit(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .take(256)
        .map(str::to_lowercase)
        .collect();
    if words.len() < 64 {
        return false;
    }
    let mut seen = std::collections::HashMap::new();
    let mut repeated = 0;
    let mut third = 0;
    for (i, phrase) in words.windows(5).enumerate().rev() {
        let count = seen.entry(phrase).or_insert(0);
        if i < 48 {
            repeated += usize::from(*count >= 1);
            third += usize::from(*count >= 2);
        }
        *count += 1;
    }
    repeated >= 24 && third >= 8
}

/// Tries this many times in all when the server is busy (429, 5xx, a dropped connection).
const MAX_ATTEMPTS: u32 = 6;
/// A `Retry-After` longer than this is a quota, not a hiccup: fail and say so.
const MAX_RETRY_AFTER: u64 = 120;

/// A failure worth trying again after a pause: rate limits, gateway errors, dropped connections.
#[derive(Debug)]
pub struct Transient {
    pub status: u16,
    pub retry_after: Option<u64>,
    pub message: String,
}

impl std::fmt::Display for Transient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            0 => write!(f, "couldn't reach the model: {}", self.message),
            s => write!(f, "the model server said no ({s}): {}", self.message),
        }
    }
}

impl std::error::Error for Transient {}

impl Transient {
    /// How long to wait before attempt `attempt + 1`, or `None` to give up: too many tries,
    /// or a daily quota (which waiting a minute won't fix).
    pub fn wait(&self, attempt: u32) -> Option<u64> {
        let m = self.message.to_lowercase();
        let quota = ["per day", "per-day", "daily", "quota", "billing", "credits", "insufficient"];
        if attempt >= MAX_ATTEMPTS || quota.iter().any(|q| m.contains(q)) {
            return None;
        }
        match self.retry_after {
            Some(s) if s > MAX_RETRY_AFTER => None,
            Some(s) => Some(s),
            None => Some((2u64 << attempt.saturating_sub(1).min(4)).min(30)),
        }
    }
}

fn transient_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 520..=529)
}

/// Streams one reply, trying again with backoff while the server is busy. Each second of a
/// wait is reported, so the screen counts down; `cancel` ends the wait at once.
/// The stream ended without a finish: the server went away.
#[derive(Debug)]
struct Dropped;

impl std::fmt::Display for Dropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the model stopped answering")
    }
}

impl std::error::Error for Dropped {}

fn stream_inner(
    messages: &[Message],
    tools: Option<&serde_json::Value>,
    tool_choice: (&str, bool),
    max_tokens: usize,
    cancel: &AtomicBool,
    on_event: &mut impl FnMut(Event),
) -> Result<Reply> {
    let mut attempt = 0;
    loop {
        let err = match stream_once(messages, tools, tool_choice, max_tokens, cancel, on_event) {
            Ok(r) => return Ok(r),
            Err(e) => e,
        };
        let Some(t) = err.downcast_ref::<Transient>() else { return Err(err) };
        attempt += 1;
        let Some(wait) = t.wait(attempt) else { return Err(err) };
        let status = t.status;
        crate::diag::log(
            "model",
            "RETRY",
            &format!("status={status}"),
            &format!("attempt={attempt} wait={wait}s {}", t.message),
        );
        for left in (1..=wait).rev() {
            on_event(Event::Retry { secs: left, status });
            for _ in 0..10 {
                if cancel.load(Ordering::Relaxed) {
                    bail!("stopped");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn stream_once(
    messages: &[Message],
    tools: Option<&serde_json::Value>,
    tool_choice: (&str, bool),
    max_tokens: usize,
    cancel: &AtomicBool,
    on_event: &mut impl FnMut(Event),
) -> Result<Reply> {
    let remote = endpoint();
    let mut body = request_body(messages, tools, tool_choice, max_tokens, remote.as_ref());
    let guard = remote.is_none() && {
        let catalog = Catalog::builtin().ok();
        local_settings(&mut body, catalog.as_ref().and_then(|c| active_tier(c, &models_dir())))
    };
    let url = match &remote {
        Some(e) => format!("{}/chat/completions", e.url),
        None => format!("http://127.0.0.1:{PORT}/v1/chat/completions"),
    };
    let send = || {
        let mut request = http().post(&url).config().http_status_as_error(false).build();
        if let Some(e) = remote.as_ref().filter(|e| !e.key.is_empty()) {
            request = request.header("Authorization", &format!("Bearer {}", e.key));
        }
        request.header("Content-Type", "application/json").send(body.to_string())
    };
    let mut start = Instant::now();
    let mut sent = send();
    if remote.is_none() && matches!(sent, Err(ureq::Error::Io(_)) | Err(ureq::Error::ConnectionFailed)) {
        start_local(cancel)?;
        start = Instant::now();
        sent = send();
    } else if remote.is_none() && sent.as_ref().is_ok_and(|r| r.status().as_u16() == 503) {
        // Still loading (just started, or waking from idle): wait for it instead of failing.
        wait_loaded(cancel)?;
        start = Instant::now();
        sent = send();
    }
    let mut resp = match sent {
        Ok(r) => r,
        Err(e @ (ureq::Error::Io(_) | ureq::Error::ConnectionFailed)) if remote.is_some() => {
            return Err(Transient { status: 0, retry_after: None, message: e.to_string() }.into());
        }
        Err(e) => return Err(e).context("couldn't reach the model"),
    };
    let status = resp.status().as_u16();
    crate::diag::log(
        "model",
        "HTTP",
        &url,
        &format!("status={status} ms={} model={}", start.elapsed().as_millis(), body["model"].as_str().unwrap_or("")),
    );
    match status {
        200 => {}
        503 if remote.is_none() => bail!("the model is still loading. try again in a few seconds."),
        status => {
            let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()?.trim().parse().ok());
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            crate::diag::log("model", "ERROR", &format!("status={status}"), &text);
            let err = server_error(status, &text);
            if transient_status(status) && err.downcast_ref::<ContextFull>().is_none() {
                return Err(Transient { status, retry_after, message: error_message(&text) }.into());
            }
            return Err(err);
        }
    }
    let reader = BufReader::new(resp.body_mut().as_reader());
    let (mut text, mut first, mut pieces, mut cancelled) = (String::new(), None, 0u32, false);
    let mut calls: Vec<ToolCall> = Vec::new();
    let mut cut_off = false;
    let mut usage = Usage::default();
    let mut finished = false;
    for line in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let line = match line {
            Ok(l) => l,
            // Dropped before anything arrived: nothing is lost by asking again.
            Err(e) if first.is_none() => {
                return Err(Transient { status: 0, retry_after: None, message: e.to_string() }.into());
            }
            // The local server died mid-answer: the caller restarts it with less room.
            Err(_) if remote.is_none() => return Err(Dropped.into()),
            Err(e) => return Err(e.into()),
        };
        let Some(data) = line.strip_prefix("data: ") else { continue };
        if data.trim() == "[DONE]" {
            finished = true;
            break;
        }
        let Ok(chunk) = serde_json::from_str::<serde_json::Value>(data) else { continue };
        if let Some(e) = chunk.get("error") {
            // Providers behind a router report the upstream's rate limit inside the stream.
            let code = e.get("code").and_then(|c| c.as_u64()).unwrap_or(0) as u16;
            if first.is_none() && transient_status(code) {
                return Err(Transient { status: code, retry_after: None, message: error_message(data) }.into());
            }
            return Err(server_error(200, data));
        }
        if chunk.pointer("/choices/0/finish_reason").and_then(|r| r.as_str()) == Some("length") {
            cut_off = true;
        }
        if first.is_none()
            && let Some((total, cached, done)) = read_progress(&chunk)
        {
            on_event(Event::Reading { total, cached, done });
        }
        read_usage(&chunk, &mut usage);
        let piece = delta_text(&chunk);
        let called = merge_tool_calls(&chunk, &mut calls);
        if (piece.is_some() || called) && first.is_none() {
            first = Some(start.elapsed());
            on_event(Event::Writing);
        }
        if let Some(thought) = delta_reasoning(&chunk) {
            on_event(Event::Thought(&thought));
        }
        if let Some(piece) = piece {
            pieces += 1;
            text.push_str(&piece);
            if guard && calls.is_empty() && pieces.is_multiple_of(16) && repeating_prose(&text) {
                return Err(InvalidDraft.into());
            }
            on_event(Event::Text(&piece));
        }
        if called {
            pieces += 1;
        }
    }
    if !finished && !cancelled && remote.is_none() && !cut_off && usage.tokens_per_sec == 0.0 {
        return Err(Dropped.into());
    }
    if guard && !cancelled && !cut_off && restarted_reply(&text, &calls) {
        return Err(InvalidDraft.into());
    }
    let measured =
        first.map_or(0.0, |t: Duration| f64::from(pieces) / start.elapsed().saturating_sub(t).as_secs_f64().max(0.001));
    let tokens_per_sec = if usage.tokens_per_sec > 0.0 { usage.tokens_per_sec } else { measured };
    usage.tokens_per_sec = tokens_per_sec;
    crate::diag::log(
        "model",
        "REPLY",
        &format!("calls={} text={}", calls.len(), text.len()),
        &format!(
            "prompt={} cached={} completion={} first_ms={} total_ms={} cut_off={cut_off} cancelled={cancelled}",
            usage.prompt,
            usage.cached,
            usage.completion,
            first.map_or(0, |t| t.as_millis()),
            start.elapsed().as_millis()
        ),
    );
    Ok(Reply { text, cut_off, calls, first_word: first, tokens_per_sec, cancelled, usage })
}

/// Each model family's recommended sampling for answers without a thinking pass. Qwen's presence
/// penalty keeps small models from repeating themselves; Gemma and Granite do better without.
pub fn sampling(model: &str) -> Vec<(&'static str, f64)> {
    let m = model.to_lowercase();
    if m.starts_with("gemma") {
        vec![("temperature", 1.0), ("top_p", 0.95), ("top_k", 64.0), ("min_p", 0.0)]
    } else if m.starts_with("granite") {
        vec![("temperature", 0.0)]
    } else {
        vec![("temperature", 0.7), ("top_p", 0.8), ("top_k", 20.0), ("min_p", 0.0), ("presence_penalty", 1.5)]
    }
}

/// The conversation no longer fits in the model's context; drop old material and try again.
#[derive(Debug)]
pub struct ContextFull;

impl std::fmt::Display for ContextFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the conversation is too long for the model's memory")
    }
}

impl std::error::Error for ContextFull {}

/// Turns an error reply from llama.cpp into something readable, keeping "context full" distinct.
fn server_error(status: u16, body: &str) -> anyhow::Error {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let kind = v.get("error").unwrap_or(&v).get("type").and_then(|t| t.as_str()).unwrap_or("");
    let message = error_message(body);
    if kind == "exceed_context_size_error" || message.contains("context size") || message.contains("context length") {
        return ContextFull.into();
    }
    anyhow::anyhow!("the model server said no ({status}): {message}")
}

/// The readable part of an error body: its message, plus the upstream's reason when a router
/// wrapped it (OpenRouter's "Provider returned error" says nothing by itself).
fn error_message(body: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let err = v.get("error").unwrap_or(&v);
    let mut message = err.get("message").and_then(|m| m.as_str()).unwrap_or(body).trim().to_string();
    if let Some(raw) = err.pointer("/metadata/raw").and_then(|r| r.as_str()) {
        message = format!("{message}: {}", raw.chars().take(300).collect::<String>());
    }
    if message.is_empty() { "no details".to_string() } else { message }
}

/// Sends one question and prints the streamed answer (`trip ask`, for scripts and testing).
pub fn ask(question: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    let reply = stream(
        &[Message::system(), Message::user(question)],
        None,
        ("required", false),
        4096,
        &AtomicBool::new(false),
        |e| match e {
            Event::Text(t) => {
                let _ = write!(out, "{t}");
                let _ = out.flush();
            }
            Event::Reading { total, done, .. } if total > 0 => {
                eprint!("\rreading the question {}%  ", done * 100 / total);
            }
            _ => {}
        },
    )?;
    writeln!(out)?;
    if let Some(note) = reply.stats() {
        if io::stderr().is_terminal() {
            eprintln!("\x1b[2m{note}\x1b[0m");
        } else {
            eprintln!("{note}");
        }
    }
    Ok(())
}

/// The text in one streamed chunk, if any.
fn delta_text(chunk: &serde_json::Value) -> Option<String> {
    let s = chunk.pointer("/choices/0/delta/content")?.as_str()?;
    (!s.is_empty()).then(|| s.to_string())
}

/// The reasoning in one streamed chunk, if any: llama.cpp and most OpenAI-style servers call it
/// `reasoning_content`, OpenRouter `reasoning`.
fn delta_reasoning(chunk: &serde_json::Value) -> Option<String> {
    let d = chunk.pointer("/choices/0/delta")?;
    let s = d.get("reasoning_content").or_else(|| d.get("reasoning"))?.as_str()?;
    (!s.is_empty()).then(|| s.to_string())
}

/// Adds the tool-call pieces in one streamed chunk to `calls`. Each call arrives in parts keyed by
/// `index`: the id and name first, then the arguments a few characters at a time.
fn merge_tool_calls(chunk: &serde_json::Value, calls: &mut Vec<ToolCall>) -> bool {
    let Some(parts) = chunk.pointer("/choices/0/delta/tool_calls").and_then(|v| v.as_array()) else { return false };
    for part in parts {
        let index = part.get("index").and_then(|i| i.as_u64()).map_or(calls.len().saturating_sub(1), |i| i as usize);
        while calls.len() <= index {
            calls.push(ToolCall::default());
        }
        let call = &mut calls[index];
        if let Some(id) = part.get("id").and_then(|v| v.as_str()) {
            call.id.push_str(id);
        }
        if let Some(name) = part.pointer("/function/name").and_then(|v| v.as_str()) {
            call.name.push_str(name);
        }
        if let Some(args) = part.pointer("/function/arguments").and_then(|v| v.as_str()) {
            call.arguments.push_str(args);
        }
    }
    !parts.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_each_family_its_own_way() {
        assert!(sampling("Qwen3.5 4B").contains(&("presence_penalty", 1.5)));
        assert!(sampling("Gemma 4 E4B").contains(&("top_k", 64.0)));
        assert_eq!(sampling("Granite 4.1 8B"), [("temperature", 0.0)]);
    }

    #[test]
    fn remembers_how_the_last_request_went() {
        let e = Endpoint { url: "https://x/v1".into(), model: "m".into(), ..Default::default() };
        assert_eq!(parse_status("ok\thttps://x/v1\tm\t", &e), Some(None));
        assert_eq!(parse_status("fail\thttps://x/v1\tm\tno credit", &e), Some(Some("no credit".into())));
        assert_eq!(parse_status("ok\thttps://x/v1\tother\t", &e), None);
    }

    #[test]
    fn a_cloud_model_brings_its_own_context() {
        let mut e = Endpoint { url: "https://openrouter.ai/api/v1".into(), model: "a/b".into(), ..Default::default() };
        assert_eq!(remote_info(&e).context, 131_072, "the provider's usual one when unknown");
        e.context = 200_000;
        assert_eq!(remote_info(&e).context, 200_000);
        e.url = "http://10.0.0.2:8080/v1".into();
        e.context = 0;
        assert_eq!(remote_info(&e).context, 32_768);
        assert_eq!(parse_endpoint("url=https://x/v1\nmodel=m\ncontext=200000\n").unwrap().context, 200_000);
    }

    #[test]
    fn reads_an_endpoint() {
        let e = parse_endpoint("# x\nurl=https://api.example.com/v1/\nmodel=big\nkey=sk-1\n").unwrap();
        assert_eq!(
            e,
            Endpoint {
                url: "https://api.example.com/v1".into(),
                model: "big".into(),
                key: "sk-1".into(),
                ..Default::default()
            }
        );
        assert!(parse_endpoint("model=big").is_none());
    }

    #[test]
    fn reads_streamed_chunks() {
        let chunk = serde_json::json!({"choices":[{"delta":{"content":"hel"},"index":0}]});
        assert_eq!(delta_text(&chunk).as_deref(), Some("hel"));
        assert_eq!(delta_text(&serde_json::json!({"choices":[{"delta":{"role":"assistant"}}]})), None);
        let thought = serde_json::json!({"choices":[{"delta":{"reasoning_content":"hmm"}}]});
        assert_eq!(delta_reasoning(&thought).as_deref(), Some("hmm"));
        assert_eq!(
            delta_reasoning(&serde_json::json!({"choices":[{"delta":{"reasoning":"so"}}]})).as_deref(),
            Some("so")
        );
        assert_eq!(delta_reasoning(&chunk), None);
    }

    #[test]
    fn recognises_a_full_context() {
        let body = r#"{"error":{"code":400,"message":"the request exceeds the available context size, try increasing it","type":"exceed_context_size_error"}}"#;
        assert!(server_error(400, body).downcast_ref::<ContextFull>().is_some());
        let other = server_error(500, r#"{"error":{"message":"boom"}}"#);
        assert!(other.downcast_ref::<ContextFull>().is_none());
        assert_eq!(other.to_string(), "the model server said no (500): boom");
    }

    #[test]
    fn assembles_tool_calls_from_pieces() {
        let pieces = [
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"exec","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"command\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"c2","function":{"name":"read_file","arguments":"{}"}}]}}]}"#,
        ];
        let mut calls = Vec::new();
        for p in pieces {
            assert!(merge_tool_calls(&serde_json::from_str(p).unwrap(), &mut calls));
        }
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0],
            ToolCall { id: "c1".into(), name: "exec".into(), arguments: r#"{"command":"ls"}"#.into() }
        );
        assert_eq!(calls[1].name, "read_file");
        assert!(!merge_tool_calls(&serde_json::json!({"choices":[{"delta":{"content":"x"}}]}), &mut calls));
    }

    fn plan_for(placement: Placement, context: u32) -> ServePlan {
        ServePlan {
            placement,
            context,
            cache: serving::CacheType::Q8_0,
            cache_ram_mib: 1024,
            checkpoints: 8,
            idle_secs: 300,
            threads: None,
            estimate_bytes: 0,
            why: String::new(),
        }
    }

    #[test]
    fn local_only_takes_precedence() {
        set_override(Some(Endpoint::default()));
        set_local_only(true);
        assert!(endpoint().is_none() && escalation().is_none());
        set_local_only(false);
        assert!(endpoint().is_some());
        set_override(None);
    }
    #[test]
    fn desktop_thread_budget() {
        assert_eq!(ResourceMode::Balanced.threads(12), 5);
        assert_eq!(ResourceMode::Eco.threads(12), 3);
        assert_eq!(ResourceMode::Performance.threads(12), 10);
        assert_eq!(ResourceMode::Balanced.voice_threads(6), 3);
        assert_eq!(ResourceMode::Eco.threads(1), 1);
    }

    #[test]
    fn server_stays_local_and_uses_the_planned_context() {
        let args = server_args(Path::new("/m/x.gguf"), &plan_for(Placement::Gpu { margin_mib: 2048 }, 32768));
        let joined = args.join(" ");
        assert!(joined.contains("--host 127.0.0.1"));
        assert!(joined.contains("--ctx-size 32768"));
        assert!(joined.contains("--model /m/x.gguf"));
        assert!(joined.contains("--flash-attn on --cache-type-k q8_0 --cache-type-v q8_0"));
        assert!(joined.contains("--ctx-checkpoints 8 --cache-reuse 256 --cache-ram 1024"));
        assert!(joined.contains("--fit on --fit-target 2048"));
        assert!(!joined.contains("--n-gpu-layers"), "llama.cpp fits the layers on a GPU");
        let cpu = server_args(Path::new("/m/x.gguf"), &plan_for(Placement::Cpu, 16384)).join(" ");
        assert!(cpu.contains("--device none --n-gpu-layers 0 --fit off"));
    }

    #[test]
    fn the_tier_context_is_the_most_a_plan_asks_for() {
        let catalog = Catalog::builtin().unwrap();
        let tier = catalog.tiers.iter().find(|t| t.id == "cpu-16").unwrap();
        // No model file here, so the safe fallback shape is used.
        let plan = serve_plan(tier, Path::new("/nonexistent.gguf"));
        assert!(plan.context <= tier.context && plan.context >= serving::MIN_CONTEXT);
    }

    #[test]
    fn reads_usage_from_llama_cpp_and_cloud_servers() {
        let mut u = Usage::default();
        let llama = serde_json::json!({
            "choices": [],
            "usage": { "prompt_tokens": 5000, "completion_tokens": 40, "prompt_tokens_details": { "cached_tokens": 4800 } },
            "timings": { "cache_n": 4800, "prompt_n": 200, "predicted_n": 40, "predicted_per_second": 18.5 }
        });
        assert!(read_usage(&llama, &mut u));
        assert_eq!((u.prompt, u.cached, u.completion, u.tokens_per_sec), (5000, 4800, 40, 18.5));
        let mut u = Usage::default();
        let cloud = serde_json::json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 12 } });
        assert!(read_usage(&cloud, &mut u));
        assert_eq!((u.prompt, u.cached, u.completion), (900, 0, 12));
        assert!(!read_usage(&serde_json::json!({"choices":[{"delta":{"content":"x"}}]}), &mut u));
        assert!(!read_usage(&serde_json::json!({"usage": null}), &mut u));
    }

    #[test]
    fn reads_prompt_progress_and_props() {
        let chunk = serde_json::json!({"choices":[],"prompt_progress":{"total":3000,"cache":2000,"processed":2500,"time_ms":10}});
        assert_eq!(read_progress(&chunk), Some((3000, 2000, 2500)));
        assert_eq!(read_progress(&serde_json::json!({"choices":[]})), None);
        let props = serde_json::json!({"default_generation_settings":{"n_ctx":32768},"is_sleeping":true});
        let i = parse_props(&props);
        assert_eq!((i.loading, i.context), (true, 32768));
        let i = parse_props(&serde_json::json!({}));
        assert_eq!((i.loading, i.context, i.caps.source), (false, 8192, Source::Assumed));
    }

    #[test]
    fn checksum_of_a_known_file() {
        let dir = std::env::temp_dir().join(format!("trip-sha-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("abc");
        fs::write(&f, b"abc").unwrap();
        crate::models::verify_file(&f, 3, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").unwrap();
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn picks_an_installed_model() {
        let dir = std::env::temp_dir().join(format!("trip-models-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let catalog = Catalog::builtin().unwrap();
        assert!(active_tier(&catalog, &dir).is_none());
        // A sparse file of the right size counts as installed.
        let t = catalog.tiers.last().unwrap();
        File::create(dir.join(&t.file)).unwrap().set_len(t.size_bytes).unwrap();
        assert_eq!(active_tier(&catalog, &dir).map(|t| t.id.as_str()), Some(t.id.as_str()));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_endpoint_remembers_what_its_provider_said() {
        let e = parse_endpoint(
            "url=https://openrouter.ai/api/v1\nmodel=a/b\ncontext=200000\nmax_output=16384\ntools=yes\nreasoning=no\n",
        )
        .unwrap();
        let c = e.caps();
        assert_eq!(
            (c.context, c.max_output, c.tools, c.reasoning, c.source),
            (200_000, 16_384, true, false, Source::Reported)
        );
        assert_eq!(c.reply_tokens(), 16_384);
        assert_eq!(remote_info(&e).tier(), Harness::Large);
        // Nothing said: the provider's usual context, marked as a guess.
        let plain = parse_endpoint("url=https://openrouter.ai/api/v1\nmodel=a/b\n").unwrap();
        assert_eq!(plain.caps().source, Source::Assumed);
        assert_eq!(remote_info(&plain).tier(), Harness::Small);
    }

    #[test]
    fn local_capabilities_come_from_props() {
        let props = serde_json::json!({
            "default_generation_settings": {"n_ctx": 65536},
            "chat_template_caps": {"supports_tools": true}
        });
        let i = parse_props(&props);
        assert_eq!((i.caps.context, i.caps.tools, i.caps.source), (65_536, true, Source::Reported));
        assert_eq!(i.tier(), Harness::Large);
        let from_template = parse_props(&serde_json::json!({"chat_template": "{% if tools %}..."}));
        assert!(from_template.caps.tools && from_template.caps.source == Source::Assumed);
        assert_eq!(
            parse_props(&serde_json::json!({"default_generation_settings":{"n_ctx":16384}})).tier(),
            Harness::Small
        );
    }

    #[test]
    fn nested_reply_is_not_an_action_or_an_answer() {
        let raw = "draft</think>\n\n<tool_call>\n<function=reply>\n<parameter=message>draft";
        let mut call = ToolCall {
            name: "reply".into(),
            arguments: serde_json::json!({"message": raw}).to_string(),
            ..Default::default()
        };
        assert!(restarted_reply(raw, &[]));
        assert!(restarted_reply("", std::slice::from_ref(&call)));
        call.name = "write".into();
        assert!(!restarted_reply("", &[call]));
        assert!(!restarted_reply("Here is a tag: <tool_call>", &[]));
    }

    #[test]
    fn preamble_detector_requires_sustained_recurrence() {
        let sentence = "I should start over and write a shorter list of names. ";
        assert!(!repeating_prose(&sentence.repeat(2)));
        assert!(repeating_prose(&sentence.repeat(8)));
        assert!(repeating_prose(&"same phrase! ".repeat(70)));
        let progress = (1..=1500).map(|i| format!("Step {i} checks column {i}. ")).collect::<String>();
        assert!(!repeating_prose(&progress));
        assert!(!repeating_prose(&(sentence.repeat(8) + &progress)));
    }

    #[test]
    fn direct_calls_only_for_opted_in_local_required_turns() {
        let catalog = Catalog::builtin().unwrap();
        let msgs = vec![Message::user("What is my local IP?")];
        let tools = serde_json::json!([{"type": "function", "function": {"name": "reply"}}]);
        for tier in &catalog.tiers {
            for choice in [("required", false), ("auto", true), ("required", true), ("auto", false)] {
                let mut body = request_body(&msgs, Some(&tools), choice, 8192, None);
                let before = body["messages"].clone();
                let guided = local_settings(&mut body, Some(tier));
                let expected =
                    matches!(tier.model.as_str(), "Qwen3.5 2B" | "Qwen3.5 4B") && choice == ("required", false);
                assert_eq!(guided, expected, "{}", tier.model);
                assert_eq!(body["messages"] != before, expected);
                assert_eq!(body["max_tokens"], 8192);
                assert_eq!(body["tools"], tools);
            }
        }
        assert_eq!(msgs[0].0["content"], "What is my local IP?");
        let tier = catalog.tiers.iter().find(|t| t.direct_tool_calls).unwrap();
        let mut plain = request_body(&msgs, None, ("required", false), 4096, None);
        assert!(!local_settings(&mut plain, Some(tier)));
        let mut result = request_body(&[Message::tool("a", "result")], Some(&tools), ("required", false), 4096, None);
        assert!(local_settings(&mut result, Some(tier)));
        assert_eq!(result["messages"][0]["content"], "result");
    }

    #[test]
    fn requests_follow_the_tier_and_the_providers_reasoning() {
        let msgs = vec![Message::user("hi")];
        let tools = serde_json::json!([{"type": "function", "function": {"name": "reply"}}]);
        let router = Endpoint {
            url: "https://openrouter.ai/api/v1".into(),
            model: "a/b".into(),
            context: 200_000,
            reasoning: Some(true),
            ..Default::default()
        };
        let b = request_body(&msgs, Some(&tools), ("auto", false), 16_384, Some(&router));
        assert_eq!(b["tool_choice"], "auto");
        assert_eq!(b["max_tokens"], 16_384);
        assert_eq!(b["reasoning"], serde_json::json!({"effort": "low", "exclude": true}));
        assert!(b.get("chat_template_kwargs").is_none() && b.get("cache_prompt").is_none());
        let b = request_body(&msgs, Some(&tools), ("required", false), 4_096, Some(&router));
        assert_eq!(b["tool_choice"], "required");
        // Another provider is not sent OpenRouter's setting, and nor is a model that doesn't think.
        let other = Endpoint { url: "https://api.openai.com/v1".into(), reasoning: Some(true), ..router.clone() };
        assert!(request_body(&msgs, None, ("auto", false), 1, Some(&other)).get("reasoning").is_none());
        let quiet = Endpoint { reasoning: Some(false), ..router };
        assert!(request_body(&msgs, None, ("auto", false), 1, Some(&quiet)).get("reasoning").is_none());
    }
}
