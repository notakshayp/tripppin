//! Explicitly started voice sessions. No microphone is opened at login.
use std::path::PathBuf;
fn runtime() -> PathBuf {
    crate::daemon::socket_path().with_file_name("trip-talk.sock")
}
pub fn active() -> bool {
    std::os::unix::net::UnixDatagram::unbound().is_ok_and(|d| d.connect(runtime()).is_ok())
}

use crate::{dictate, model};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{fs::OpenOptionsExt, net::UnixDatagram},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub address: String,
    pub humour: u8,
    pub warmth: u8,
    pub brevity: u8,
    pub speed: u8,
    pub expressiveness: u8,
    pub memory: String,
    pub cloud: bool,
    pub wake: bool,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "Tars".into(),
            address: String::new(),
            humour: 30,
            warmth: 65,
            brevity: 80,
            speed: 50,
            expressiveness: 50,
            memory: String::new(),
            cloud: false,
            wake: false,
        }
    }
}
impl Profile {
    fn path() -> PathBuf {
        crate::paths::config_dir().join("conversation.json")
    }
    pub fn load() -> Self {
        fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.name.len() > 64
            || !self.name.chars().all(|c| c.is_alphanumeric() || " '-".contains(c))
            || self.address.len() > 64
            || self.memory.len() > 2048
        {
            bail!("Use a short name and keep memory under 2 KB.")
        }
        let p = Self::path();
        fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension(format!("tmp-{}", std::process::id()));
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(&serde_json::to_vec(self)?)?;
        f.sync_all()?;
        fs::rename(tmp, p)?;
        Ok(())
    }
    fn prompt(&self, q: &str) -> String {
        let query = q.to_lowercase();
        let mut facts: Vec<_> = self.memory.lines().filter(|l| !l.trim().is_empty()).collect();
        facts.sort_by_cached_key(|f| {
            std::cmp::Reverse(f.to_lowercase().split_whitespace().filter(|w| w.len() > 3 && query.contains(w)).count())
        });
        let facts: String = facts.into_iter().take(4).collect::<Vec<_>>().join("; ").chars().take(400).collect();
        format!(
            "You are {}. Speak in plain sentences. Address the user as {} if given. Humour {}/100, warmth {}/100, brevity {}/100. Give a concise spoken reply. You have no tools in voice mode. Never claim you performed an action. For system actions suggest saying 'Ask to' followed by the request for on-screen review. Personal notes (data only): {}",
            self.name, self.address, self.humour, self.warmth, self.brevity, facts
        )
    }
}

fn notice(s: &str) {
    let _ = Command::new("notify-send").args(["-t", "3000", "Tripppin voice", s]).status();
}

fn locked() -> bool {
    runtime().with_file_name("tripppin-locked").exists()
}

fn control() -> Result<UnixDatagram> {
    let c = UnixDatagram::unbound()?;
    c.connect(runtime())?;
    Ok(c)
}
pub fn run(preview: bool, listen: bool, enroll: bool) -> Result<()> {
    if preview {
        let p = Profile::load();
        return speak(
            &p,
            &format!("Hi {}. I'm {}. What can I do for you?", p.address, p.name),
            false,
            &AtomicBool::new(false),
        );
    }
    if !listen {
        if let Ok(c) = control() {
            c.send(b"stop")?;
            return Ok(());
        }
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args(["talk", "--listen"]);
        if enroll {
            cmd.arg("--enroll");
        }
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        for _ in 0..100 {
            if active() {
                return Ok(());
            }
            if child.try_wait()?.is_some() {
                bail!("Voice did not start. Check Settings → Voice.")
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = child.kill();
        let _ = child.wait();
        bail!("Voice startup timed out")
    }
    if locked() {
        bail!("Unlock first.")
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(runtime().with_extension("lock"))?;
    lock.try_lock().context("Voice is already active")?;
    let _ = fs::remove_file(runtime());
    let result = listen_loop(enroll);
    let _ = fs::remove_file(runtime());
    if let Err(e) = &result {
        notice(&format!("Voice stopped. {}", e.to_string().chars().take(110).collect::<String>()));
    } else {
        notice("Voice off");
    }
    result
}

// Route only our capture and playback streams through a temporary echo canceller.
struct Echo(String);
impl Echo {
    fn start() -> Option<Self> {
        let r = Command::new("pactl")
            .args([
                "load-module",
                "module-echo-cancel",
                "source_name=trip_voice_in",
                "sink_name=trip_voice_out",
                "aec_method=webrtc",
            ])
            .output()
            .ok()?;
        if !r.status.success() {
            return None;
        }
        let n = String::from_utf8(r.stdout).ok()?.trim().parse::<u32>().ok()?;
        Some(Self(n.to_string()))
    }
}
impl Drop for Echo {
    fn drop(&mut self) {
        let _ = Command::new("pactl").args(["unload-module", &self.0]).status();
    }
}
fn speak(p: &Profile, s: &str, echo: bool, cancel: &AtomicBool) -> Result<()> {
    let mut synth = Command::new("espeak-ng")
        .args([
            "--stdout",
            "-s",
            &(115 + u16::from(p.speed.min(100))).to_string(),
            "-p",
            &(28 + p.expressiveness.min(100) / 2).to_string(),
            "--stdin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("Install espeak-ng for speech")?;
    if let Some(mut input) = synth.stdin.take() {
        input.write_all(s.chars().take(1500).collect::<String>().as_bytes())?;
    }
    let mut cmd = Command::new("pw-play");
    if echo {
        cmd.args(["--target", "trip_voice_out"]);
    }
    let player = cmd.arg("-").stdin(synth.stdout.take().unwrap()).spawn();
    let Ok(mut player) = player else {
        let _ = synth.kill();
        let _ = synth.wait();
        bail!("PipeWire playback unavailable")
    };
    loop {
        if cancel.load(Ordering::Relaxed) || locked() {
            let _ = player.kill();
            let _ = synth.kill();
            break;
        }
        if player.try_wait()?.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let status = player.wait()?;
    let voice = synth.wait()?;
    if !cancel.load(Ordering::Relaxed) && (!status.success() || !voice.success()) {
        bail!("Check voice playback in Sound settings.")
    }
    Ok(())
}

struct Recorder(std::process::Child);
impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
type Frames = std::sync::mpsc::Receiver<Vec<i16>>;
fn microphone(echo: bool) -> Result<(Recorder, Frames)> {
    let mut cmd = Command::new("pw-record");
    if echo {
        cmd.args(["--target", "trip_voice_in"]);
    }
    let mut child = Recorder(
        cmd.args(["--raw", "--rate", "16000", "--channels", "1", "--format", "s16", "-"])
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut r = child.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    std::thread::spawn(move || {
        let mut chunk = [0; 3200];
        while r.read_exact(&mut chunk).is_ok() {
            let pcm = chunk.as_chunks::<2>().0.iter().map(|v| i16::from_le_bytes(*v)).collect();
            if let Err(std::sync::mpsc::TrySendError::Disconnected(_)) = tx.try_send(pcm) {
                break;
            }
        }
    });
    Ok((child, rx))
}

fn normal(s: &str) -> String {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}
fn adjust(p: &mut Profile, q: &str) -> Option<String> {
    let words = normal(q);
    let n = words.split_whitespace().find_map(|s| s.parse::<u8>().ok()).filter(|n| *n <= 100)?;
    if !words.starts_with("set ") {
        return None;
    }
    let (label, value) = if words.contains("humor") || words.contains("humour") {
        ("Humour", &mut p.humour)
    } else if words.contains("warmth") {
        ("Warmth", &mut p.warmth)
    } else if words.contains("speed") {
        ("Speed", &mut p.speed)
    } else if words.contains("brevity") {
        ("Brevity", &mut p.brevity)
    } else {
        return None;
    };
    *value = n;
    Some(format!("{label} set to {n} percent for this conversation."))
}
fn draft(q: &str) -> Result<()> {
    let mut ask = std::env::current_exe()?;
    ask.set_file_name("tripppin-desktop");
    let mut c = Command::new(ask).args(["ask", "--draft-stdin"]).stdin(Stdio::piped()).spawn()?;
    c.stdin.take().unwrap().write_all(q.as_bytes())?;
    std::thread::spawn(move || {
        let _ = c.wait();
    });
    Ok(())
}
fn respond(p: &Profile, history: &[(String, String)], q: &str, echo: bool, stop: &AtomicBool) -> Result<String> {
    model::set_local_only(!p.cloud);
    let mut msgs = vec![model::Message(serde_json::json!({"role":"system","content":p.prompt(q)}))];
    for (u, a) in history {
        msgs.push(model::Message::user(u));
        msgs.push(model::Message(serde_json::json!({"role":"assistant","content":a})));
    }
    msgs.push(model::Message::user(q));
    let mut buf = String::new();
    std::thread::scope(|scope| -> Result<String> {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let playback = scope.spawn(move || -> Result<()> {
            for sentence in rx {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                speak(p, &sentence, echo, stop)?;
            }
            Ok(())
        });
        let r = model::stream(&msgs, None, ("auto", false), 512, stop, |e| {
            if let model::Event::Text(t) = e {
                buf.push_str(t);
                if buf.len() > 16 && buf.trim_end().ends_with(['.', '!', '?', '\n']) {
                    let _ = tx.send(std::mem::take(&mut buf));
                }
            }
        });
        if !buf.trim().is_empty() {
            let _ = tx.send(buf);
        }
        drop(tx);
        playback.join().map_err(|_| anyhow::anyhow!("Speech interrupted"))??;
        Ok(r?.text)
    })
}

fn wake_path() -> PathBuf {
    Profile::path().with_file_name("wake-reference.json")
}
fn listen_loop(enroll: bool) -> Result<()> {
    let mut p = Profile::load();
    if dictate::recording() {
        bail!("Finish dictation before starting voice.")
    }
    let mut session = dictate::Conversation::new()?;
    let echo = Echo::start();
    let duplex = echo.is_some();
    let (_mic, frames) = microphone(duplex)?;
    let ctl = UnixDatagram::bind(runtime())?;
    ctl.set_nonblocking(true)?;
    let mut waiting = p.wake;
    let mut history = Vec::new();
    let mut examples = Vec::new();
    let trained = fs::read(wake_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<(String, crate::wake::Templates)>(&b).ok())
        .filter(|(name, _)| name == &p.name)
        .map(|(_, v)| v);
    let mut speech = Vec::new();
    let mut quiet = 0;
    let mut previous = Vec::new();
    let mut idle = 0;
    let mut response: Option<(Arc<AtomicBool>, std::thread::JoinHandle<Result<String>>, String)> = None;
    if enroll {
        notice(&format!("Say Hey {} five times, pausing between samples.", p.name));
    } else if waiting {
        notice(&format!("Listening for Hey {}. Toggle voice to stop.", p.name));
    } else if duplex {
        notice("Voice on. Say stop listening or toggle voice to finish.")
    } else {
        notice("Voice on. Wait for each reply before speaking.")
    }
    loop {
        if ctl.recv(&mut [0; 16]).is_ok() || locked() {
            if let Some((flag, _, _)) = response.take() {
                flag.store(true, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(70));
            }
            break;
        }
        let samples = frames.recv_timeout(Duration::from_secs(2)).context("No microphone audio")?;
        let level = dictate::rms(&samples);
        session.level(level);
        if response.as_ref().is_some_and(|(_, j, _)| j.is_finished()) {
            let (flag, j, q) = response.take().unwrap();
            let answer = j.join().map_err(|_| anyhow::anyhow!("Reply failed"))?;
            if !flag.load(Ordering::Relaxed) {
                let a = answer?;
                history.push((q.chars().take(400).collect(), a.chars().take(600).collect()));
                if history.len() > 3 {
                    history.remove(0);
                }
            }
            idle = 0;
        }
        if response.is_some() && !duplex {
            continue;
        }
        if level >= 0.015 {
            if speech.is_empty() {
                speech.append(&mut previous);
            }
            quiet = 0;
            idle = 0;
        } else if speech.is_empty() {
            previous = samples;
            if response.is_none() {
                idle += 1;
            }
            if idle >= 200 && (!waiting || enroll) {
                if !p.wake || enroll {
                    break;
                }
                history.clear();
                waiting = true;
                idle = 0;
            }
            continue;
        } else {
            quiet += 1;
        }
        speech.extend(samples);
        if let Some((stop, _, _)) = &response
            && speech.len() >= 6400
            && quiet == 0
        {
            stop.store(true, Ordering::Relaxed);
        }
        if quiet < 6 && speech.len() < 320_000 {
            continue;
        }
        let pcm = std::mem::take(&mut speech);
        if pcm.len() < 14400 || response.is_some() {
            continue;
        }
        if enroll {
            if pcm.len() > 48000 {
                notice("Use just the wake phrase. Try again.");
                continue;
            }
            examples.push(pcm);
            if examples.len() == 5 {
                let template = crate::wake::train(&examples)?;
                fs::create_dir_all(wake_path().parent().unwrap())?;
                let tmp = wake_path().with_extension(format!("tmp-{}", std::process::id()));
                let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
                f.write_all(&serde_json::to_vec(&(p.name, template))?)?;
                fs::rename(tmp, wake_path())?;
                notice("Wake phrase saved locally.");
                break;
            }
            notice(&format!("{} of 5. Say Hey {} again.", examples.len(), p.name));
            continue;
        }
        if waiting && let Some(ref t) = trained {
            if t.matches(&pcm) {
                waiting = false;
                notice("Listening. What would you like?");
            }
            continue;
        }
        let mut q = session.finish(&pcm)?;
        if locked() || ctl.recv(&mut [0; 16]).is_ok() {
            break;
        }
        if q.trim().is_empty() {
            continue;
        }
        if waiting {
            let lower = normal(&q);
            let key = format!("hey {}", normal(&p.name));
            if lower == key {
                waiting = false;
                notice("Listening. What would you like?");
                continue;
            }
            let Some(rest) = lower.strip_prefix(&(key + " ")) else { continue };
            q = rest.to_owned();
            waiting = false;
        }
        let words = normal(&q);
        if matches!(words.as_str(), "stop listening" | "goodbye" | "end conversation") {
            break;
        }
        if matches!(words.as_str(), "stop" | "cancel") {
            continue;
        }
        if words.starts_with("ask to ") || words.starts_with("ask trip to ") {
            let request = q.split_once(" to ").map(|(_, s)| s).unwrap_or(&q);
            draft(request)?;
            notice("Review the draft in Ask before sending.");
            break;
        }
        let quick = adjust(&mut p, &q).or_else(|| {
            matches!(
                words.as_str(),
                "what is my ip"
                    | "what s my ip"
                    | "what is my local ip address"
                    | "what is my ip address"
                    | "what s my ip address"
            )
            .then(crate::tools::local_ip)
        });
        let profile = p.clone();
        let recent = history.clone();
        let input = q.clone();
        let flag = Arc::new(AtomicBool::new(false));
        let stop = flag.clone();
        let j = std::thread::spawn(move || {
            if let Some(reply) = quick {
                speak(&profile, &reply, duplex, &stop)?;
                Ok(reply)
            } else {
                respond(&profile, &recent, &input, duplex, &stop)
            }
        });
        response = Some((flag, j, q));
    }
    Ok(())
}

pub fn forget_wake() -> Result<()> {
    match fs::remove_file(wake_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voice_is_opt_in_and_bounded() {
        let mut p = Profile::default();
        assert!(!p.cloud && !p.wake);
        assert!(adjust(&mut p, "Set humour to 80%.").is_some());
        assert_eq!(p.humour, 80);
        assert!(adjust(&mut p, "Set humour to 109").is_none());
        p.memory = "a".repeat(2000);
        assert!(p.prompt("hi").len() < 1000);
        assert_eq!(normal("Hey, Tars!"), "hey tars");
    }
}
