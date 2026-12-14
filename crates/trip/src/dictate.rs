//! Dictation: `trip dictate` (the compositor runs it on Super+M). Speak, press the key again,
//! and the words are typed where you were.
//!
//! Everything stays on this computer: `pw-record` (PipeWire) streams 16 kHz mono samples that
//! we read ourselves (for the level meter and the WAV), `whisper-cli` (whisper.cpp, run once per
//! utterance as its own process) turns them into text. If the full-screen interface has focus it
//! shows the pill inside itself and takes the text into its ask bar (over a socket it listens
//! on, so it costs nothing while idle); otherwise the text is typed with `wtype`.
//!
//! A second call while one is recording finishes it (`trip dictate cancel` throws it away).
//! It also finishes by itself after two seconds of quiet once speech was heard, and at two minutes.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const SAMPLE_RATE: u32 = 16_000;
/// Samples per chunk read from the microphone: 100 ms.
const CHUNK: usize = 1600;
const CHUNK_MS: u32 = 100;
/// Louder than this (RMS, 0 to 1) counts as speech.
const SPEECH_RMS: f32 = 0.015;
const SILENCE_STOP_MS: u32 = 2000;
const CAP_MS: u32 = 120_000;
/// Shorter than this is a stray key press, not speech.
const MIN_SAMPLES: usize = SAMPLE_RATE as usize * 4 / 10;
/// How often a long transcription tells the shell it is still going.
const HEARTBEAT: Duration = Duration::from_secs(4);
const WHISPER_DIR: &str = "/usr/share/tripppin/whisper";

// ---- the pure parts ---------------------------------------------------------------------

/// The 44-byte header of a 16-bit mono PCM WAV with `samples` samples.
pub fn wav_header(samples: usize) -> Vec<u8> {
    let data = (samples * 2) as u32;
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    h.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data.to_le_bytes());
    h
}

fn write_wav(path: &Path, samples: &[i16]) -> std::io::Result<()> {
    let mut bytes = wav_header(samples.len());
    bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(&bytes)
}

/// Loudness of a chunk, 0 to 1.
pub fn rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| (f64::from(s) / 32768.0).powi(2)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

#[derive(Debug, PartialEq)]
pub enum Stop {
    Silence,
    Cap,
}

/// Decides when to stop listening: after two quiet seconds once speech was heard, or at the cap.
#[derive(Default)]
pub struct Endpointer {
    heard: bool,
    quiet_ms: u32,
    total_ms: u32,
}

impl Endpointer {
    pub fn feed(&mut self, rms: f32, ms: u32) -> Option<Stop> {
        self.total_ms += ms;
        if rms >= SPEECH_RMS {
            self.heard = true;
            self.quiet_ms = 0;
        } else {
            self.quiet_ms += ms;
        }
        if self.total_ms >= CAP_MS {
            Some(Stop::Cap)
        } else if self.heard && self.quiet_ms >= SILENCE_STOP_MS {
            Some(Stop::Silence)
        } else {
            None
        }
    }
}

/// Whisper's text without its stage directions: `[BLANK_AUDIO]`, `(music)`, ♪ and line breaks.
pub fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '[' || c == '(' {
            let close = if c == '[' { ']' } else { ')' };
            let rest: String = chars.clone().take(41).collect();
            if let Some(n) = rest.find(close).filter(|&n| rest[..n].chars().count() <= 40) {
                for _ in 0..rest[..n].chars().count() + 1 {
                    chars.next();
                }
                continue;
            }
        }
        match c {
            '♪' | '♫' => {}
            '\n' | '\r' | '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Physical cores from /proc/cpuinfo (whisper is fastest with one thread per core).
pub fn physical_cores(cpuinfo: &str) -> Option<usize> {
    let mut seen = std::collections::HashSet::new();
    let (mut package, mut core) = (String::new(), None::<String>);
    for line in cpuinfo.lines().chain(std::iter::once("")) {
        let value = line.split_once(':').map(|(_, v)| v.trim().to_string());
        match line.split(':').next().map(str::trim) {
            Some("physical id") => package = value.unwrap_or_default(),
            Some("core id") => core = value,
            Some("") => {
                if let Some(c) = core.take() {
                    seen.insert((package.clone(), c));
                }
            }
            _ => {}
        }
    }
    (!seen.is_empty()).then_some(seen.len())
}

fn threads() -> usize {
    let cores = std::fs::read_to_string("/proc/cpuinfo").ok().and_then(|t| physical_cores(&t));
    crate::model::ResourceMode::current()
        .voice_threads(cores.unwrap_or_else(|| std::thread::available_parallelism().map_or(2, |n| n.get() / 2)))
}

/// What the pill says when there is no speech model; the full-screen interface answers it by
/// opening the voice models.
pub const NO_MODEL: &str = "no voice model yet";

/// The speech model file: `TRIPPPIN_WHISPER`, else the one chosen in the models view, else the
/// first ggml file.
pub fn model_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TRIPPPIN_WHISPER").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    pick_in(&[crate::voice::dir(), PathBuf::from(WHISPER_DIR)])
}

/// The file named in a folder's `chosen` if it is there (folders in order), else the first
/// ggml file of the first folder that has one.
pub fn pick_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let name = std::fs::read_to_string(dir.join("chosen")).unwrap_or_default();
        let f = dir.join(name.trim());
        if name.trim().split('/').count() == 1 && !name.trim().is_empty() && f.is_file() {
            return Some(f);
        }
    }
    for dir in dirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bin")).collect())
            .unwrap_or_default();
        files.sort();
        if let Some(f) = files.into_iter().next() {
            return Some(f);
        }
    }
    None
}

// ---- what the pill shows ----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Pill {
    /// Recording, with the loudness of the latest chunk.
    Listening(f32),
    Transcribing,
    /// The words, to type or take into the ask bar.
    Text(String),
    Failed(String),
}

impl Pill {
    pub fn to_line(&self) -> String {
        match self {
            Pill::Listening(l) => format!("listening {l:.2}"),
            Pill::Transcribing => "transcribing".into(),
            Pill::Text(t) => format!("text {t}"),
            Pill::Failed(e) => format!("failed {e}"),
        }
    }

    pub fn from_line(l: &str) -> Option<Pill> {
        let l = l.trim_end_matches('\n');
        let (k, rest) = l.split_once(' ').unwrap_or((l, ""));
        Some(match k {
            "listening" => Pill::Listening(rest.parse().unwrap_or(0.0)),
            "transcribing" => Pill::Transcribing,
            "text" => Pill::Text(rest.to_string()),
            "failed" => Pill::Failed(rest.to_string()),
            _ => return None,
        })
    }
}

/// The bar graph for the pill: `▁▃▅▇▆▄▂` scaled from the recent levels.
pub fn bars(levels: &[f32]) -> String {
    const B: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    levels.iter().map(|l| B[((l * 12.0).sqrt().clamp(0.0, 1.0) * 7.0).round() as usize]).collect()
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

/// The desktop shell's socket: it draws the pill from what `trip dictate` sends here.
pub fn shell_socket_path() -> PathBuf {
    runtime_dir().join("tripppin-dictate.sock")
}

/// The Ask app's socket: it takes the words into its composer while it has focus.
pub fn ask_socket_path() -> PathBuf {
    runtime_dir().join("tripppin-ask.sock")
}

// ---- the interface's end: listen for a dictation ------------------------------------------

/// The same on any socket; `on` gets each pill and says whether to keep listening.
pub fn listen_at(path: PathBuf, focused: std::sync::Arc<AtomicBool>, on: impl Fn(Pill) -> bool + Send + 'static) {
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else { return };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut w = match stream.try_clone() {
                Ok(w) => w,
                Err(_) => continue,
            };
            let mut lines = BufReader::new(stream).lines();
            // "?": a shortcut asks whether we're in front; "!": we started it ourselves.
            let Some(Ok(hello)) = lines.next() else { continue };
            let is_focused = hello.trim() == "!" || focused.load(Ordering::Relaxed);
            let _ = writeln!(w, "{}", if is_focused { "focused" } else { "away" });
            if !is_focused {
                continue;
            }
            for line in lines.map_while(Result::ok) {
                if let Some(p) = Pill::from_line(&line)
                    && !on(p)
                {
                    return;
                }
            }
        }
    });
}

// ---- `trip dictate` -------------------------------------------------------------------------

trait Sink {
    fn pill(&mut self, p: &Pill);
}

/// Pills go to the shell (if it's running); the words go to the Ask app if it has focus (or
/// started this), else are typed into the focused window.
struct Out {
    shell: Option<UnixStream>,
    from_ask: bool,
}

impl Sink for Out {
    fn pill(&mut self, p: &Pill) {
        if let Some(s) = &mut self.shell
            && writeln!(s, "{}", p.to_line().replace('\n', " ")).is_err()
        {
            self.shell = None;
        }
        match p {
            Pill::Text(t) => {
                if !self.to_ask(t) {
                    // wtype types into the focused Wayland window; a trailing space helps the next word.
                    let _ = Command::new("wtype").arg("--").arg(format!("{t} ")).output();
                }
            }
            Pill::Failed(e) if self.shell.is_none() => {
                let _ = Command::new("notify-send").args(["dictation", e]).output();
            }
            _ => {}
        }
    }
}

impl Out {
    fn new(from_ask: bool) -> Out {
        let shell = UnixStream::connect(shell_socket_path()).ok();
        Out { shell, from_ask }
    }

    fn to_ask(&self, text: &str) -> bool {
        let Ok(mut s) = UnixStream::connect(ask_socket_path()) else { return false };
        let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
        let asked = if self.from_ask { "!" } else { "?" };
        let Ok(r) = s.try_clone() else { return false };
        let mut answer = String::new();
        if writeln!(s, "{asked}").is_err() || BufReader::new(r).read_line(&mut answer).is_err() {
            return false;
        }
        answer.trim() == "focused" && writeln!(s, "{}", Pill::Text(text.to_string()).to_line()).is_ok()
    }
}

fn control_file(name: &str) -> PathBuf {
    runtime_dir().join(format!("tripppin-dictate.{name}"))
}

pub(crate) fn recording() -> bool {
    std::fs::read_to_string(control_file("pid")).is_ok_and(|pid| alive(&pid))
}

fn alive(pid: &str) -> bool {
    pid.trim().parse::<u32>().is_ok() && Path::new("/proc").join(pid.trim()).exists()
}

/// The command: starts recording, or finishes (or with `cancel`, drops) the one that is.
pub fn run(cancel: bool, from_ask: bool) -> anyhow::Result<()> {
    if !cancel && crate::talk::active() {
        anyhow::bail!("Finish the voice conversation before dictating.");
    }
    let pid_file = control_file("pid");
    if let Ok(pid) = std::fs::read_to_string(&pid_file)
        && alive(&pid)
    {
        std::fs::write(control_file(if cancel { "cancel" } else { "stop" }), "")?;
        return Ok(());
    }
    if cancel {
        return Ok(());
    }
    std::fs::write(&pid_file, std::process::id().to_string())?;
    let _ = std::fs::remove_file(control_file("stop"));
    let _ = std::fs::remove_file(control_file("cancel"));
    let mut sink = Out::new(from_ask);
    let result = session(&mut sink);
    let _ = std::fs::remove_file(&pid_file);
    if let Err(e) = &result {
        let why = format!("{e:#}");
        sink.pill(&Pill::Failed(why.clone()));
        if why == NO_MODEL {
            // Show the voice models, where one can be picked up.
            let _ = Command::new("tripppin-desktop").args(["settings", "voice"]).spawn();
        }
    }
    Ok(())
}

fn session(sink: &mut dyn Sink) -> anyhow::Result<()> {
    let model = model_path().ok_or_else(|| anyhow::anyhow!(NO_MODEL))?;
    crate::voice::verify(&model)?;
    let samples = record(sink)?;
    if control_file("cancel").exists() {
        let _ = std::fs::remove_file(control_file("cancel"));
        return Ok(());
    }
    if samples.len() < MIN_SAMPLES {
        return Ok(());
    }
    sink.pill(&Pill::Transcribing);
    let text = decode(&model, &samples, sink)?;
    if !text.is_empty() {
        sink.pill(&Pill::Text(text));
    }
    Ok(())
}

fn decode(model: &Path, samples: &[i16], sink: &mut dyn Sink) -> anyhow::Result<String> {
    let wav = runtime_dir().join(format!("tripppin-dictate-{}.wav", std::process::id()));
    write_wav(&wav, samples)?;
    let text = transcribe(model, &wav, sink);
    let _ = std::fs::remove_file(&wav);
    text
}

pub(crate) struct Conversation {
    model: PathBuf,
    out: Out,
}
impl Conversation {
    pub(crate) fn new() -> anyhow::Result<Self> {
        let model = model_path().ok_or_else(|| anyhow::anyhow!(NO_MODEL))?;
        crate::voice::verify(&model)?;
        Ok(Self { model, out: Out::new(false) })
    }
    pub(crate) fn level(&mut self, rms: f32) {
        self.out.pill(&Pill::Listening(rms));
    }
    pub(crate) fn finish(&mut self, samples: &[i16]) -> anyhow::Result<String> {
        self.out.pill(&Pill::Transcribing);
        let text = decode(&self.model, samples, &mut self.out);
        self.clear();
        text
    }
    pub(crate) fn clear(&mut self) {
        if let Some(s) = &mut self.out.shell {
            let _ = writeln!(s, "{}", Pill::Text(String::new()).to_line());
        }
    }
}
impl Drop for Conversation {
    fn drop(&mut self) {
        self.clear();
    }
}

fn record(sink: &mut dyn Sink) -> anyhow::Result<Vec<i16>> {
    let mut child = Command::new("pw-record")
        .args(["--raw", "--rate", "16000", "--channels", "1", "--format", "s16", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("the microphone recorder (pw-record) didn't start: {e}"))?;
    let mut out = child.stdout.take().ok_or_else(|| anyhow::anyhow!("no audio stream"))?;
    let mut samples: Vec<i16> = Vec::new();
    let mut end = Endpointer::default();
    let mut buf = vec![0u8; CHUNK * 2];
    while out.read_exact(&mut buf).is_ok() {
        let chunk: Vec<i16> = buf.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let level = rms(&chunk);
        sink.pill(&Pill::Listening(level));
        samples.extend_from_slice(&chunk);
        if control_file("stop").exists() || control_file("cancel").exists() || end.feed(level, CHUNK_MS).is_some() {
            break;
        }
    }
    let _ = child.kill();
    let status = child.wait();
    let _ = std::fs::remove_file(control_file("stop"));
    // Not one chunk: the recorder had no microphone to read (it stops straight away).
    if samples.is_empty() {
        let _ = status;
        anyhow::bail!("no sound came in: is a microphone connected?");
    }
    Ok(samples)
}

/// Runs whisper, repeating "transcribing" to the sink every few seconds so the shell's pill
/// knows we are still alive however long the model takes.
fn transcribe(model: &Path, wav: &Path, sink: &mut dyn Sink) -> anyhow::Result<String> {
    let child = Command::new("whisper-cli")
        .args(["-m"])
        .arg(model)
        .args(["-l", "auto", "-nt", "-np", "-t"])
        .arg(threads().to_string())
        .arg("-f")
        .arg(wav)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("whisper-cli didn't start: {e}"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = loop {
        match rx.recv_timeout(HEARTBEAT) {
            Ok(r) => break r.map_err(|e| anyhow::anyhow!("whisper-cli failed: {e}"))?,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => sink.pill(&Pill::Transcribing),
            Err(_) => anyhow::bail!("the speech model failed"),
        }
    };
    if !out.status.success() {
        anyhow::bail!("the speech model failed");
    }
    Ok(clean(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_right() {
        let h = wav_header(16000);
        assert_eq!(h.len(), 44);
        assert_eq!(&h[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(h[40..44].try_into().unwrap()), 32000);
    }

    #[test]
    fn stops_after_quiet_once_speech_was_heard() {
        let mut e = Endpointer::default();
        for _ in 0..30 {
            assert_eq!(e.feed(0.0, 100), None, "silence alone never stops it");
        }
        assert_eq!(e.feed(0.2, 100), None);
        for _ in 0..19 {
            assert_eq!(e.feed(0.0, 100), None);
        }
        assert_eq!(e.feed(0.0, 100), Some(Stop::Silence));
        let mut e = Endpointer::default();
        assert_eq!((0..1200).filter_map(|_| e.feed(0.5, 100)).next(), Some(Stop::Cap));
    }

    #[test]
    fn the_chosen_file_wins_over_the_first() {
        let root = std::env::temp_dir().join(format!("trip-pick-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        assert_eq!(pick_in(&[a.clone(), b.clone()]), None);
        std::fs::write(a.join("ggml-a.bin"), b"x").unwrap();
        std::fs::write(a.join("ggml-b.bin"), b"x").unwrap();
        std::fs::write(b.join("ggml-c.bin"), b"x").unwrap();
        assert_eq!(pick_in(&[a.clone(), b.clone()]), Some(a.join("ggml-a.bin")));
        std::fs::write(a.join("chosen"), "ggml-b.bin\n").unwrap();
        assert_eq!(pick_in(&[a.clone(), b.clone()]), Some(a.join("ggml-b.bin")));
        // A chosen name that isn't there falls back to the first file.
        std::fs::write(a.join("chosen"), "ggml-gone.bin").unwrap();
        assert_eq!(pick_in(&[a.clone(), b.clone()]), Some(a.join("ggml-a.bin")));
        // The first folder's choice beats a later folder's.
        std::fs::write(b.join("chosen"), "ggml-c.bin").unwrap();
        assert_eq!(pick_in(&[a, b.clone()]), Some(b.join("ggml-c.bin")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn cleans_whisper_text() {
        assert_eq!(clean(" [BLANK_AUDIO]\n"), "");
        assert_eq!(clean("hello (music) there\n♪ la ♪"), "hello there la");
        assert_eq!(clean("a [b] c (d e)"), "a c");
        assert_eq!(rms(&[0; 100]), 0.0);
        assert!(rms(&[16384; 100]) > 0.4);
    }

    #[test]
    fn pill_lines_round_trip() {
        for p in [
            Pill::Listening(0.25),
            Pill::Transcribing,
            Pill::Text("open the pod bay doors".into()),
            Pill::Failed("no mic".into()),
        ] {
            assert_eq!(Pill::from_line(&p.to_line()), Some(p));
        }
        assert_eq!(Pill::from_line("junk"), None);
        assert_eq!(bars(&[0.0, 0.5, 1.0]).chars().count(), 3);
    }

    #[test]
    fn counts_physical_cores() {
        let info = "physical id\t: 0\ncore id\t\t: 0\n\nphysical id\t: 0\ncore id\t\t: 0\n\nphysical id\t: 0\ncore id\t\t: 1\n";
        assert_eq!(physical_cores(info), Some(2));
        assert_eq!(physical_cores("model name: x"), None);
    }
}
