//! The models view: this machine, the catalog's models with what they're good for, size, measured
//! speed and whether they fit; one-click switch, download with a block progress bar (it
//! resumes), delete; and cloud providers with key entry.

use super::input::Input;
use super::ui::*;
use super::{App, Msg};
use crate::models::{self, LocalModel, Progress};
use crate::{model, paths, providers, voice};
use crossterm::event::{KeyCode, KeyEvent};
use hwdetect::Hardware;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The two halves of the models view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Section {
    #[default]
    Local,
    Cloud,
    Voice,
}

pub struct Dl {
    /// A speech model rather than a chat model.
    pub voice: bool,
    pub tier_id: String,
    pub name: String,
    pub done: u64,
    pub total: u64,
    pub speed: f64,
    pub checking: bool,
    pub cancel: Arc<AtomicBool>,
}

pub struct ProviderForm {
    /// Index into `providers::PROVIDERS`.
    pub idx: usize,
    pub key: Input,
    pub url: Input,
    /// 0 is the address (own server only), 1 the key.
    pub field: usize,
    pub busy: bool,
    pub status: String,
    /// The last test passed.
    pub ok: bool,
    pub models: Vec<providers::RemoteModel>,
    pub sel: usize,
    pub copied: bool,
    /// The model used last time on this provider, preferred when listed.
    pub wanted: String,
}

pub enum DlEv {
    Progress(Progress),
    Done(Result<(), String>),
}

#[derive(Default)]
pub struct ModelsState {
    pub list: Vec<LocalModel>,
    pub hw: Option<Hardware>,
    pub loaded: bool,
    pub selected: usize,
    pub speeds: HashMap<String, f64>,
    pub bench_running: bool,
    pub dl: Option<Dl>,
    pub form: Option<ProviderForm>,
    pub message: String,
    pub section: Section,
    pub cloud_sel: usize,
    pub voice: Vec<voice::Row>,
    pub voice_sel: usize,
}

fn bench_file() -> std::path::PathBuf {
    paths::cache_dir().join("bench.json")
}

pub fn load_speeds() -> HashMap<String, f64> {
    std::fs::read_to_string(bench_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_speeds(m: &HashMap<String, f64>) {
    let f = bench_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, serde_json::to_string(m).unwrap_or_default());
}

/// Tokens per second from llama.cpp's reply (its own timings, else tokens over wall time).
pub fn parse_bench(json: &str, wall: Duration) -> Option<f64> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if let Some(t) = v.pointer("/timings/predicted_per_second").and_then(serde_json::Value::as_f64).filter(|t| *t > 0.0)
    {
        return Some(t);
    }
    let n = v.pointer("/usage/completion_tokens").and_then(serde_json::Value::as_f64)?;
    (n > 4.0 && wall.as_secs_f64() > 0.0).then(|| n / wall.as_secs_f64())
}

/// A short generation on the local server, timed. `None` when it isn't up.
pub fn bench_local() -> Option<f64> {
    if model::server_info().loading {
        return None;
    }
    let body = serde_json::json!({
        "messages": [{"role": "user", "content": "Count from 1 to 60 in words."}],
        "max_tokens": 48, "temperature": 0, "stream": false
    });
    let start = std::time::Instant::now();
    let mut r = model::http_agent()
        .post("http://127.0.0.1:8086/v1/chat/completions")
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .ok()?;
    let text = r.body_mut().read_to_string().ok()?;
    parse_bench(&text, start.elapsed())
}

/// How fast a model should run here, from the one measurement we have (speed falls with size).
pub fn estimate(speeds: &HashMap<String, f64>, list: &[LocalModel], m: &LocalModel) -> Option<(f64, bool)> {
    if let Some(s) = speeds.get(&m.tier.id) {
        return Some((*s, false));
    }
    let (id, s) = speeds.iter().find(|(id, _)| list.iter().any(|x| &x.tier.id == *id))?;
    let base = list.iter().find(|x| &x.tier.id == id)?;
    Some((s * base.tier.size_bytes as f64 / m.tier.size_bytes as f64, true))
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

impl App {
    pub fn models_open(&mut self) {
        let m = &mut self.models;
        if !m.loaded {
            m.loaded = true;
            m.speeds = load_speeds();
            m.hw = hwdetect::detect().ok();
        }
        self.models_reload();
        // Measure the model in use once, the first time, and keep the answer.
        let active = self.models.list.iter().find(|x| x.active).map(|x| x.tier.id.clone());
        if let Some(id) = active
            && !self.models.speeds.contains_key(&id)
            && !self.models.bench_running
            && model::endpoint().is_none()
        {
            self.models.bench_running = true;
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Bench(bench_local().map(|s| (id, s))));
            });
        }
    }

    pub fn models_reload(&mut self) {
        self.models.list = models::list().unwrap_or_default();
        self.models.voice = voice::list();
        self.models.selected = self.models.selected.min(self.models.list.len().saturating_sub(1));
        self.dirty = true;
    }

    pub fn bench_done(&mut self, r: Option<(String, f64)>) {
        self.models.bench_running = false;
        if let Some((id, s)) = r {
            self.models.speeds.insert(id, s);
            save_speeds(&self.models.speeds);
        }
        self.dirty = true;
    }

    pub fn model_use(&mut self, i: usize) {
        let Some(m) = self.models.list.get(i).cloned() else { return };
        if !m.installed {
            return self.model_download(i);
        }
        if model::endpoint().is_some() {
            let _ = model::set_endpoint(None);
        }
        crate::models::forget_label();
        self.models.message = match models::activate(&m.tier) {
            Ok(()) => format!("now using {} for the next message", m.tier.model.to_lowercase()),
            Err(e) => format!("{e:#}"),
        };
        self.models_reload();
    }

    pub fn model_download(&mut self, i: usize) {
        let Some(m) = self.models.list.get(i).cloned() else { return };
        if m.installed || self.models.dl.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.models.dl = Some(Dl {
            voice: false,
            tier_id: m.tier.id.clone(),
            name: m.tier.model.to_lowercase(),
            done: m.partial.unwrap_or(0),
            total: m.tier.size_bytes,
            speed: 0.0,
            checking: false,
            cancel: cancel.clone(),
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // A finished download becomes the model in use and starts: nothing else to do.
            let r = models::download(&m.tier, &cancel, &mut |p| {
                let _ = tx.send(Msg::Dl(DlEv::Progress(p)));
            })
            .and_then(|()| models::activate(&m.tier));
            let r = r.map_err(|e| if e.is::<models::Cancelled>() { "paused".to_string() } else { format!("{e:#}") });
            let _ = tx.send(Msg::Dl(DlEv::Done(r)));
        });
        self.dirty = true;
    }

    pub fn dl_event(&mut self, ev: DlEv) {
        match ev {
            DlEv::Progress(Progress::Downloading(done, total, speed)) => {
                if let Some(d) = &mut self.models.dl {
                    (d.done, d.total, d.speed, d.checking) = (done, total, speed, false);
                }
            }
            DlEv::Progress(Progress::Checking) => {
                if let Some(d) = &mut self.models.dl {
                    d.checking = true;
                }
            }
            DlEv::Done(r) => {
                let dl = self.models.dl.take();
                let voice = dl.as_ref().is_some_and(|d| d.voice);
                let name = dl.map(|d| d.name).unwrap_or_default();
                self.models.message = match r {
                    Ok(()) if voice => format!("{name} is ready: dictation will use it"),
                    Ok(()) => format!("{name} is ready and starting. ask anything"),
                    Err(e) if e == "paused" => format!("{name} paused; download again to resume"),
                    Err(e) => e,
                };
                self.models_reload();
            }
        }
        self.dirty = true;
    }

    pub fn model_delete(&mut self, i: usize) {
        let Some(m) = self.models.list.get(i).cloned() else { return };
        if !m.installed && m.partial.is_none() {
            return;
        }
        self.models.message = match models::delete(&m.tier) {
            Ok(()) => format!("deleted {}", m.tier.model.to_lowercase()),
            Err(e) => format!("{e:#}"),
        };
        self.models_reload();
    }

    /// Dictation was asked for with no speech model: show where to get one.
    pub fn voice_needed(&mut self) {
        self.models.section = Section::Voice;
        self.models.form = None;
        self.go(View::Models);
        self.toast("no voice model yet: pick one to download");
    }

    pub fn voice_download(&mut self, i: usize) {
        let Some(r) = self.models.voice.get(i).cloned() else { return };
        if r.installed || self.models.dl.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.models.dl = Some(Dl {
            voice: true,
            tier_id: r.voice.id.to_string(),
            name: format!("{} speech model", r.voice.label),
            done: r.partial.unwrap_or(0),
            total: r.voice.size_bytes,
            speed: 0.0,
            checking: false,
            cancel: cancel.clone(),
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // A finished download becomes the model dictation uses.
            let r = voice::download(r.voice, &cancel, &mut |p| {
                let _ = tx.send(Msg::Dl(DlEv::Progress(p)));
            });
            let r = r.map_err(|e| if e.is::<models::Cancelled>() { "paused".to_string() } else { format!("{e:#}") });
            let _ = tx.send(Msg::Dl(DlEv::Done(r)));
        });
        self.dirty = true;
    }

    pub fn voice_use(&mut self, i: usize) {
        let Some(r) = self.models.voice.get(i).cloned() else { return };
        if !r.installed {
            return self.voice_download(i);
        }
        self.models.message = match voice::choose(r.voice) {
            Ok(()) => format!("dictation now uses {}", r.voice.label),
            Err(e) => format!("{e:#}"),
        };
        self.models_reload();
    }

    pub fn voice_delete(&mut self, i: usize) {
        let Some(r) = self.models.voice.get(i).cloned() else { return };
        if !r.installed && r.partial.is_none() {
            return;
        }
        self.models.message = match voice::delete(r.voice) {
            Ok(()) => format!("deleted {}", r.voice.label),
            Err(e) => format!("{e:#}"),
        };
        self.models_reload();
    }

    /// Opens a provider's connect pane. A key saved earlier is filled in.
    pub fn provider_open(&mut self, i: usize) {
        let Some(p) = providers::PROVIDERS.get(i) else { return };
        let own = p.id == "own";
        let (mut url, mut key, mut model) = (p.url.to_string(), String::new(), String::new());
        if own {
            if let Some(e) = model::endpoint().filter(|e| providers::for_url(&e.url).id == "own") {
                (url, key, model) = (e.url, e.key, e.model);
            }
        } else if let Some(s) = providers::saved_for(p.url) {
            (key, model) = (s.key, s.model);
        }
        let mut f = ProviderForm {
            idx: i,
            key: Input::secret(),
            url: Input::new(&url),
            field: usize::from(!own),
            busy: false,
            status: String::new(),
            ok: false,
            models: Vec::new(),
            sel: 0,
            copied: false,
            wanted: model,
        };
        f.key.insert(&key);
        if !key.is_empty() {
            f.status = "A key you saved before is filled in. Press test to use it again.".into();
        }
        self.models.form = Some(f);
        self.dirty = true;
    }

    /// Checks the key with a short real request: the provider's model list, then one word from
    /// its preferred model. Runs on a thread, with a time limit; the answer arrives as a message.
    pub fn provider_test(&mut self) {
        let Some(f) = &mut self.models.form else { return };
        if f.busy {
            return;
        }
        let p = &providers::PROVIDERS[f.idx];
        let url = f.url.text.trim().trim_end_matches('/').to_string();
        let own = p.id == "own";
        if let Err(e) = providers::validate_key(p, &f.key.text) {
            f.status = e;
            f.ok = false;
            return;
        }
        if own && !(url.starts_with("http://") || url.starts_with("https://")) {
            f.status = "Type the server's address first, starting with http:// and ending in /v1.".into();
            f.ok = false;
            return;
        }
        f.busy = true;
        f.ok = false;
        f.status = "Checking the key…".into();
        let key = f.key.text.trim().to_string();
        let wanted = f.wanted.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(|| connect_check(url, key, wanted))
                .unwrap_or_else(|_| Err("Something went wrong while checking. Try again.".into()));
            let _ = tx.send(Msg::Provider(r));
        });
        self.dirty = true;
    }

    pub fn provider_done(&mut self, r: Result<Checked, String>) {
        if let Some(f) = &mut self.models.form {
            f.busy = false;
            match r {
                Ok(c) => {
                    f.ok = true;
                    f.sel = c.default;
                    f.status = format!("✓ It works. {} models to pick from.", c.models.len());
                    f.models = c.models;
                }
                Err(e) => {
                    f.ok = false;
                    f.models.clear();
                    f.status = e;
                }
            }
        }
        self.dirty = true;
    }

    /// Makes the chosen model the one that answers, and remembers the key for next time.
    pub fn provider_use(&mut self) {
        let Some(f) = &self.models.form else { return };
        let Some(m) = f.models.get(f.sel) else { return };
        let p = &providers::PROVIDERS[f.idx];
        let url = if p.id == "own" { f.url.text.trim().trim_end_matches('/').to_string() } else { p.url.to_string() };
        let e = model::Endpoint { url, model: m.id.clone(), key: f.key.text.trim().to_string(), context: m.context };
        let name = p.name;
        self.models.message = match model::set_endpoint(Some(&e)).and_then(|()| Ok(providers::save(&e)?)) {
            Ok(()) => {
                self.models.form = None;
                crate::models::forget_label();
                format!("now using {} on {name} for the next message", e.model)
            }
            Err(err) => {
                if let Some(f) = &mut self.models.form {
                    f.status = format!("Couldn't save it: {err:#}");
                }
                String::new()
            }
        };
        self.dirty = true;
    }

    /// One click back to a cloud connection made before.
    pub fn cloud_use(&mut self, i: usize) {
        let Some(p) = providers::PROVIDERS.get(i) else { return };
        let Some(s) = providers::saved_for(p.url) else { return };
        let e = model::Endpoint { url: s.url, model: s.model, key: s.key, context: s.context };
        self.models.message = match model::set_endpoint(Some(&e)) {
            Ok(()) => {
                crate::models::forget_label();
                format!("now using {} on {} for the next message", e.model, p.name)
            }
            Err(err) => format!("Couldn't switch: {err:#}"),
        };
        self.dirty = true;
    }

    pub fn use_local(&mut self) {
        self.models.message = match model::set_endpoint(None) {
            Ok(()) => {
                crate::models::forget_label();
                if crate::models::has_model() {
                    "using the model on this computer again".into()
                } else {
                    "back on this computer, but no model is downloaded yet".into()
                }
            }
            Err(e) => format!("Couldn't switch: {e:#}"),
        };
        self.models_reload();
    }

    /// Copies a link with wl-copy when there is one; says so when there isn't.
    pub fn copy_link(&mut self, url: &str) {
        use std::io::Write;
        let mut c = crate::quiet::command("wl-copy");
        c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let ok = match c.spawn() {
            Ok(mut child) => {
                if let Some(mut si) = child.stdin.take() {
                    let _ = si.write_all(url.as_bytes());
                }
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                true
            }
            Err(_) => false,
        };
        if let Some(f) = &mut self.models.form {
            f.copied = ok;
            if !ok {
                f.status =
                    "There's no clipboard here. Click the link, or type it into a browser on another device.".into();
            }
        }
        self.toast(if ok { "link copied" } else { "no clipboard here (wl-copy is missing)" });
        self.dirty = true;
    }

    pub fn models_paste(&mut self, t: &str) {
        if let Some(f) = &mut self.models.form {
            if f.field == 0 && providers::PROVIDERS[f.idx].id == "own" {
                f.url.insert(t.trim());
            } else {
                f.key.insert(&t.split_whitespace().collect::<String>());
            }
            f.field = if providers::PROVIDERS[f.idx].id == "own" { f.field } else { 1 };
        }
        self.dirty = true;
    }

    pub fn models_key(&mut self, k: KeyEvent) {
        if let Some(f) = &mut self.models.form {
            let own = providers::PROVIDERS[f.idx].id == "own";
            match k.code {
                KeyCode::Esc => self.models.form = None,
                KeyCode::Enter if !f.models.is_empty() => self.provider_use(),
                KeyCode::Enter => self.provider_test(),
                KeyCode::Up if !f.models.is_empty() => f.sel = f.sel.saturating_sub(1),
                KeyCode::Down if !f.models.is_empty() => f.sel = (f.sel + 1).min(f.models.len() - 1),
                KeyCode::Tab | KeyCode::Down | KeyCode::Up if own => f.field = 1 - f.field.min(1),
                _ => {
                    let field = if f.field == 0 && own { &mut f.url } else { &mut f.key };
                    field.key(k);
                    // Editing the key means the last check no longer counts.
                    f.ok = false;
                    f.models.clear();
                }
            }
            self.dirty = true;
            return;
        }
        if self.models.section == Section::Cloud {
            let n = providers::PROVIDERS.len();
            match k.code {
                KeyCode::Up => self.models.cloud_sel = self.models.cloud_sel.saturating_sub(1),
                KeyCode::Down => self.models.cloud_sel = (self.models.cloud_sel + 1).min(n - 1),
                KeyCode::Enter => self.provider_open(self.models.cloud_sel),
                KeyCode::Char('u') => self.cloud_use(self.models.cloud_sel),
                KeyCode::Char('l') => self.models.section = Section::Local,
                KeyCode::Char('v') => self.models.section = Section::Voice,
                _ => {}
            }
            self.dirty = true;
            return;
        }
        if self.models.section == Section::Voice {
            let n = self.models.voice.len();
            let i = self.models.voice_sel;
            match k.code {
                KeyCode::Up => self.models.voice_sel = i.saturating_sub(1),
                KeyCode::Down => self.models.voice_sel = (i + 1).min(n.saturating_sub(1)),
                KeyCode::Enter => self.voice_use(i),
                KeyCode::Char('d') => self.voice_download(i),
                KeyCode::Char('x') => self.voice_delete(i),
                KeyCode::Char('t') => self.mic(),
                KeyCode::Char('p') => {
                    if let Some(d) = &self.models.dl {
                        d.cancel.store(true, Ordering::Relaxed);
                    }
                }
                KeyCode::Char('l') => self.models.section = Section::Local,
                KeyCode::Char('c') => self.models.section = Section::Cloud,
                _ => {}
            }
            self.dirty = true;
            return;
        }
        let n = self.models.list.len();
        match k.code {
            KeyCode::Up => self.models.selected = self.models.selected.saturating_sub(1),
            KeyCode::Down => self.models.selected = (self.models.selected + 1).min(n.saturating_sub(1)),
            KeyCode::Enter => self.model_use(self.models.selected),
            KeyCode::Char('d') => self.model_download(self.models.selected),
            KeyCode::Char('x') => self.model_delete(self.models.selected),
            KeyCode::Char('p') => {
                if let Some(d) = &self.models.dl {
                    d.cancel.store(true, Ordering::Relaxed);
                }
            }
            KeyCode::Char('c') => self.models.section = Section::Cloud,
            KeyCode::Char('v') => self.models.section = Section::Voice,
            _ => {}
        }
        self.dirty = true;
    }

    pub fn draw_models(&mut self, p: &mut Painter, area: Rect) {
        let area = Rect::new(
            area.x + 2.min(area.width / 8),
            area.y,
            area.width.saturating_sub(4.min(area.width / 4)),
            area.height,
        );
        let Some(inner) = p.pane(area, "models", true, None, Some(Act::View(View::Home)), None, 1.0) else { return };
        let (label, local) = crate::models::model_label();
        let right = |x: u16| inner.x.max(inner.x + inner.width.saturating_sub(x));
        // Three sections: the models on this computer, the clouds you can connect, and the speech
        // models for dictation.
        let mut x = inner.x;
        for (s, name) in [(Section::Local, "on this computer"), (Section::Cloud, "cloud"), (Section::Voice, "voice")] {
            x += p.button(x, inner.y, name, Act::Section(s), self.models.section == s) + 1;
        }
        let w = p.text(x + 2, inner.y, "in use: ", fg(MUTED));
        let w2 = p.text(x + 2 + w, inner.y, &clip(&label, 28), fg(GREEN).add_modifier(Modifier::BOLD));
        p.text(x + 2 + w + w2, inner.y, if local { " · on this computer" } else { " · cloud" }, fg(MUTED));
        if !local {
            p.button(right(15), inner.y, "use local", Act::LocalAgain, false);
        }
        let body = Rect::new(inner.x, inner.y + 2, inner.width, inner.height.saturating_sub(2));
        if body.height < 4 {
            return;
        }
        match self.models.section {
            Section::Local => self.draw_local(p, body, local),
            Section::Cloud => self.draw_cloud(p, body),
            Section::Voice => self.draw_voice(p, body),
        }
        let by = body.y + body.height.saturating_sub(3);
        if let Some(d) = &self.models.dl {
            let frac = d.done as f32 / d.total.max(1) as f32;
            let label = format!("downloading {}  ", clip(&d.name, 16));
            let w = p.text(inner.x, by, &label, fg(TEXT));
            let bw = inner.width.saturating_sub(w + 34).max(8);
            p.bar(inner.x + w, by, bw, frac, GREEN);
            let tail = if d.checking {
                " checking…".to_string()
            } else {
                format!(" {:.0}%  {} / {}  {:.1} MB/s", frac * 100.0, gb(d.done), gb(d.total), d.speed / 1e6)
            };
            let tw = p.text(inner.x + w + bw, by, &tail, fg(TEXT));
            p.button(inner.x + w + bw + tw + 1, by, "pause", Act::ModelPause, false);
        } else if !self.models.message.is_empty() {
            p.text(inner.x, by, &clip(&self.models.message, inner.width as usize), fg(AMBER));
        }
        let hint = match (self.models.section, self.models.form.is_some()) {
            (Section::Local, _) => "↑↓ choose · enter use · d download · x delete · p pause · c cloud · v voice",
            (Section::Voice, _) => "↑↓ choose · enter use · d download · x delete · t test · p pause · l local",
            (Section::Cloud, false) => "↑↓ choose · enter set up · u use saved · l local",
            (Section::Cloud, true) => "enter test / use · tab next field · esc back",
        };
        let hint = clip(hint, inner.width as usize);
        p.text(
            inner.x + inner.width.saturating_sub(hint.chars().count() as u16),
            inner.y + inner.height.saturating_sub(1),
            &hint,
            fg(MUTED),
        );
    }

    fn draw_local(&mut self, p: &mut Painter, body: Rect, local: bool) {
        let m = &self.models;
        let mut y = body.y;
        let hw = m.hw.as_ref().map_or("this machine".to_string(), |hw| {
            let gpu = hw.gpus.first().map_or("no gpu".to_string(), |g| {
                format!("{} (gpu)", g.name.clone().unwrap_or_else(|| format!("{:?}", g.vendor).to_lowercase()))
            });
            format!("this machine: {} · {gpu} · {:.0} GB memory", hw.cpu.model, hw.memory_gib())
        });
        p.text(body.x, y, &clip(&hw, body.width as usize), fg(MUTED));
        y += 2;
        let iw = body.width as usize;
        let for_w = iw.saturating_sub(2 + 20 + 9 + 14 + 6 + 14).clamp(10, 40);
        let hdr = format!("  {:<20}{:<for_w$} {:<9}{:<14}{:<6}", "model", "good for", "size", "speed here", "fits");
        p.text(body.x, y, &hdr, fg(MUTED));
        y += 1;
        let rows_h = (body.height.saturating_sub(7) as usize).max(1);
        p.scroll_area(Rect::new(body.x, y, body.width, rows_h as u16), ScrollId::Models);
        let off = self.models.selected.saturating_sub(rows_h.saturating_sub(1));
        for (i, mm) in m.list.iter().enumerate().skip(off).take(rows_h) {
            let r = Rect::new(body.x, y, body.width, 1);
            p.row(r, Act::ModelRow(i), i == m.selected);
            let cur = if mm.active && local { "●" } else { " " };
            p.text(body.x, y, cur, fg(GREEN));
            p.text(body.x + 2, y, &clip(&mm.tier.model.to_lowercase(), 19), fg(BRIGHT));
            let about = if mm.tier.about.is_empty() { mm.needs() } else { mm.tier.about.clone() };
            p.text(body.x + 22, y, &clip(&about, for_w.saturating_sub(1)), fg(MUTED));
            let c1 = body.x + 22 + for_w as u16 + 1;
            p.text(c1, y, &gb(mm.tier.size_bytes), fg(TEXT));
            let (speed, scol) = match estimate(&m.speeds, &m.list, mm) {
                _ if !mm.fits => ("too slow".to_string(), RED),
                Some((s, est)) => {
                    (format!("{}{s:.0} tok/s", if est { "~" } else { "" }), if s >= 15.0 { GREEN } else { AMBER })
                }
                None if m.bench_running && mm.active => {
                    (format!("{} measuring", spinner(self.started.elapsed().as_millis())), AMBER)
                }
                None => ("—".to_string(), MUTED),
            };
            p.text(c1 + 9, y, &speed, fg(scol));
            p.text(c1 + 23, y, if mm.fits { "yes" } else { "no" }, fg(if mm.fits { GREEN } else { RED }));
            let (btn, act, lit) = match (mm.installed, mm.active && local, &m.dl) {
                (_, true, _) => ("in use", Act::Noop, true),
                (true, _, _) => ("use", Act::ModelUse(i), false),
                (false, _, Some(d)) if !d.voice && d.tier_id == mm.tier.id => ("downloading", Act::ModelPause, false),
                _ if !mm.fits => ("cloud only", Act::Noop, false),
                _ if mm.partial.is_some() => ("resume", Act::ModelDownload(i), false),
                _ => ("download", Act::ModelDownload(i), false),
            };
            let bw = btn.len() as u16 + 4;
            let bx = body.x + body.width.saturating_sub(bw);
            p.button(bx, y, btn, act, lit);
            if mm.recommended && bx >= c1 + 26 + 12 {
                p.text(bx - 12, y, "recommended", fg(BLUE));
            }
            y += 1;
        }
        let cy = body.y + body.height.saturating_sub(5);
        if cy > y {
            p.text(body.x, cy, "no room for the models here? use the cloud:", fg(MUTED));
            p.button(
                body.x + 45.min(body.width.saturating_sub(20)),
                cy,
                "connect a cloud",
                Act::Section(Section::Cloud),
                false,
            );
        }
    }

    fn draw_voice(&mut self, p: &mut Painter, body: Rect) {
        let m = &self.models;
        let mut y = body.y;
        p.text(
            body.x,
            y,
            "speech models for dictation (super+m). one is in use; they run on this computer.",
            fg(MUTED),
        );
        y += 2;
        let hdr = format!("  {:<18}{:<9}{:<14}{}", "model", "size", "language", "about");
        p.text(body.x, y, &hdr, fg(MUTED));
        y += 1;
        let rows_h = (body.height.saturating_sub(9) as usize).max(1);
        p.scroll_area(Rect::new(body.x, y, body.width, rows_h as u16), ScrollId::Models);
        let sel = m.voice_sel.min(m.voice.len().saturating_sub(1));
        let off = sel.saturating_sub(rows_h.saturating_sub(1));
        for (i, r) in m.voice.iter().enumerate().skip(off).take(rows_h) {
            p.row(Rect::new(body.x, y, body.width, 1), Act::VoiceRow(i), i == sel);
            p.text(body.x, y, if r.chosen { "●" } else { " " }, fg(GREEN));
            p.text(body.x + 2, y, &clip(r.voice.label, 17), fg(BRIGHT));
            p.text(body.x + 20, y, &format!("{} MB", r.voice.size_bytes / 1_000_000), fg(TEXT));
            p.text(body.x + 29, y, r.voice.languages, fg(TEXT));
            let ax = body.x + 43;
            let state = match (&m.dl, r.installed, r.partial) {
                (Some(d), false, _) if d.voice && d.tier_id == r.voice.id => "downloading",
                (_, true, _) if r.chosen => "in use",
                (_, true, _) => "installed",
                (_, _, Some(_)) => "partly downloaded",
                _ => "",
            };
            // Buttons from the right edge: delete, then use or download.
            let mut bx = body.x + body.width;
            if r.installed || r.partial.is_some() {
                bx = bx.saturating_sub("delete".len() as u16 + 4);
                p.button(bx, y, "delete", Act::VoiceDelete(i), false);
                bx = bx.saturating_sub(1);
            }
            let (btn, act, lit) = match (r.installed, r.chosen) {
                (true, true) => ("in use", Act::Noop, true),
                (true, false) => ("use", Act::VoiceUse(i), false),
                _ if state == "downloading" => ("downloading", Act::ModelPause, false),
                _ if r.partial.is_some() => ("resume", Act::VoiceDownload(i), false),
                _ => ("download", Act::VoiceDownload(i), false),
            };
            bx = bx.saturating_sub(btn.len() as u16 + 4);
            p.button(bx, y, btn, act, lit);
            let mut tx = ax;
            if r.recommended {
                tx += p.text(tx, y, "recommended ", fg(BLUE));
            }
            if !state.is_empty() && state != "downloading" && state != "in use" {
                tx += p.text(tx, y, &format!("{state} "), fg(GREEN));
            }
            let room = bx.saturating_sub(tx + 1) as usize;
            p.text(tx, y, &clip(r.voice.note, room), fg(MUTED));
            y += 1;
        }
        let ty = body.y + body.height.saturating_sub(5);
        if ty > y {
            p.text(body.x, ty, "say something to check it:", fg(MUTED));
            p.button(body.x + 27, ty, "test", Act::VoiceTest, false);
        }
    }

    fn draw_cloud(&mut self, p: &mut Painter, body: Rect) {
        if self.models.form.is_some() {
            return self.draw_provider(p, body);
        }
        p.text(body.x, body.y, "where should the ai run? pick a provider, and the steps are shown.", fg(MUTED));
        let saved = providers::saved();
        let rows = (body.height.saturating_sub(5) as usize).max(1);
        let sel = self.models.cloud_sel.min(providers::PROVIDERS.len() - 1);
        let off = sel.saturating_sub(rows.saturating_sub(1));
        let (name_w, tag_w) = (28usize, 15usize);
        let current = model::endpoint().map(|e| providers::for_url(&e.url).id);
        p.scroll_area(Rect::new(body.x, body.y + 2, body.width, rows as u16), ScrollId::Models);
        for (y, (i, pr)) in (body.y + 2..).zip(providers::PROVIDERS.iter().enumerate().skip(off).take(rows)) {
            p.row(Rect::new(body.x, y, body.width, 1), Act::Provider(i), i == sel);
            let connected = saved.iter().any(|s| !pr.url.is_empty() && s.url == pr.url);
            let live = current == Some(pr.id);
            p.text(body.x, y, if live { "●" } else { " " }, fg(GREEN));
            p.text(body.x + 2, y, &clip(pr.name, name_w - 1), fg(BRIGHT));
            let tcol = match pr.tag {
                providers::Tag::Free | providers::Tag::Own => GREEN,
                providers::Tag::Billing => AMBER,
            };
            p.text(body.x + 2 + name_w as u16, y, pr.tag.label(), fg(tcol));
            let ax = body.x + 2 + (name_w + tag_w) as u16;
            let room = (body.x + body.width).saturating_sub(ax + 16) as usize;
            if room > 8 {
                p.text(ax, y, &clip(pr.about, room), fg(MUTED));
            }
            if connected && !live {
                let bx = body.x + body.width.saturating_sub(9);
                p.button(bx, y, "use", Act::CloudUse(i), false);
            } else if live {
                p.text(body.x + body.width.saturating_sub(8), y, "in use", fg(GREEN));
            }
        }
    }

    fn draw_provider(&mut self, p: &mut Painter, body: Rect) {
        let Some(f) = &self.models.form else { return };
        let pr = &providers::PROVIDERS[f.idx];
        let own = pr.id == "own";
        let bottom = body.y + body.height.saturating_sub(3);
        let bw = body.width as usize;
        let mut y = body.y;
        let w = p.link(body.x, y, "← back", Act::ProviderCancel, fg(MUTED)) + 2;
        let w2 = p.text(body.x + w, y, pr.name, fg(BRIGHT).add_modifier(Modifier::BOLD));
        let tcol = if pr.tag == providers::Tag::Billing { AMBER } else { GREEN };
        p.text(body.x + w + w2 + 2, y, pr.tag.label(), fg(tcol));
        y += 1;
        p.text(body.x, y, &clip(pr.about, bw), fg(MUTED));
        y += 2;
        let mut links: Vec<(u16, u16, String, String)> = Vec::new();
        if f.models.is_empty() {
            // The steps, numbered, with each address in full.
            let w = p.text(body.x, y, "steps", fg(MUTED));
            if !pr.keys.is_empty() {
                p.button(body.x + w + 2, y, "open link", Act::Open(pr.keys.to_string()), false);
            }
            y += 1;
            for (n, step) in pr.steps.iter().enumerate() {
                let head = format!("{}. ", n + 1);
                let indent = head.len() as u16;
                p.text(body.x, y, &head, fg(GREEN));
                let lines = wrap(step, bw.saturating_sub(indent as usize + 1).max(8));
                for line in lines {
                    if y >= bottom.saturating_sub(5) {
                        break;
                    }
                    let mut x = body.x + indent;
                    for word in line.split(' ') {
                        let url = word.trim_end_matches(['.', ',', ')', ';']);
                        let is_url = url.starts_with("https://") || url.starts_with("http://");
                        let st = if is_url { fg(GREEN).add_modifier(Modifier::UNDERLINED) } else { fg(TEXT) };
                        let tw = p.text(x, y, word, st);
                        if is_url {
                            let target = pr
                                .steps
                                .iter()
                                .flat_map(|s| s.split(' '))
                                .map(|w| w.trim_end_matches(['.', ',', ')', ';']))
                                .find(|w| w.contains(url))
                                .unwrap_or(url);
                            links.push((x, y, word.to_string(), target.to_string()));
                            p.hit(Rect::new(x, y, tw, 1), Act::Open(target.to_string()));
                        }
                        x += tw + 1;
                    }
                    y += 1;
                }
            }
            y += 1;
        } else {
            p.text(body.x, y, "pick the model to use:", fg(MUTED));
            y += 1;
            let rows = (bottom.saturating_sub(y + 4) as usize).max(1);
            let off = f.sel.saturating_sub(rows.saturating_sub(1));
            p.scroll_area(Rect::new(body.x, y, body.width, rows as u16), ScrollId::Models);
            for (i, m) in f.models.iter().enumerate().skip(off).take(rows) {
                p.row(Rect::new(body.x, y, body.width, 1), Act::PickModel(i), i == f.sel);
                p.text(body.x, y, if i == f.sel { "●" } else { " " }, fg(GREEN));
                p.text(body.x + 2, y, &clip(&m.id, bw.saturating_sub(3)), fg(BRIGHT));
                y += 1;
            }
            y += 1;
        }
        // The fields.
        let mut fy = y;
        if own {
            p.text(body.x, fy, "address ", fg(MUTED));
            p.text(
                body.x + 8,
                fy,
                &clip(&f.url.shown(), bw.saturating_sub(9)),
                fg(if f.field == 0 { BRIGHT } else { TEXT }),
            );
            p.hit(Rect::new(body.x, fy, body.width, 1), Act::Field(0));
            if f.field == 0 {
                self.cursor = Some((body.x + 8 + (f.url.cursor as u16).min(body.width.saturating_sub(10)), fy));
            }
            fy += 1;
        }
        p.text(body.x, fy, "key     ", fg(MUTED));
        let shown = f.key.shown();
        let room = bw.saturating_sub(9);
        let skip = f.key.cursor.saturating_sub(room.saturating_sub(1));
        let vis: String = shown.chars().skip(skip).take(room).collect();
        p.text(body.x + 8, fy, &vis, fg(if f.field == 1 { BRIGHT } else { TEXT }));
        if f.key.is_empty() {
            p.text(body.x + 8, fy, if own { "(only if the server wants one)" } else { "paste it here" }, fg(MUTED));
        }
        p.hit(Rect::new(body.x, fy, body.width, 1), Act::Field(1));
        if f.field == 1 {
            self.cursor = Some((body.x + 8 + (f.key.cursor - skip) as u16, fy));
        }
        fy += 1;
        let w = p.button(body.x, fy, if f.busy { "checking…" } else { "test" }, Act::ProviderTest, f.models.is_empty());
        if !f.models.is_empty() {
            p.button(body.x + w + 1, fy, "use this", Act::ProviderUse, true);
        }
        if !f.status.is_empty() {
            let col = if f.ok {
                GREEN
            } else if f.busy {
                AMBER
            } else if f.status.starts_with("A key you") {
                MUTED
            } else {
                RED
            };
            let sx = body.x + w + if f.models.is_empty() { 2 } else { 14 };
            let room = (body.x + body.width).saturating_sub(sx) as usize;
            let lines = wrap(&f.status, room.max(12));
            for (i, l) in lines.iter().take(2).enumerate() {
                p.text(sx, fy + i as u16, l, fg(col));
            }
        }
        self.links.extend(links);
    }
}

/// What a check of the key found: the models to pick from, and which to start on.
pub struct Checked {
    pub models: Vec<providers::RemoteModel>,
    pub default: usize,
}

/// The slow part of "test": lists models (which proves the key), then asks the preferred one
/// for a word. Every failure becomes one plain sentence.
fn connect_check(url: String, key: String, wanted: String) -> Result<Checked, String> {
    let e = model::Endpoint { url, model: String::new(), key, context: 0 };
    let list = providers::list_models(&e).map_err(|x| format!("{x:#}"))?;
    let p = providers::for_url(&e.url);
    let mut default = providers::default_model(p, &list).ok_or("The server lists no models that can chat.")?;
    if let Some(i) = list.iter().position(|m| !wanted.is_empty() && m.id == wanted) {
        default = i;
    }
    let probe = model::Endpoint { model: list[default].id.clone(), context: list[default].context, ..e };
    if !matches!(p.listing, providers::Listing::Fixed(_)) {
        model::test_endpoint(&probe)
            .map_err(|x| providers::friendly_test_error(&x.to_string(), &probe.key).to_string())?;
    }
    Ok(Checked { models: list, default })
}

/// Cuts text to `max` columns, with … when it was longer.
pub fn clip(s: &str, max: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    if unicode_width::UnicodeWidthStr::width(s) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw + 1 > max {
            break;
        }
        out.push(c);
        w += cw;
    }
    if max > 0 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hwdetect::Catalog;

    #[test]
    fn reads_the_server_timings() {
        let j = r#"{"timings":{"predicted_per_second": 38.2},"usage":{"completion_tokens":48}}"#;
        assert_eq!(parse_bench(j, Duration::from_secs(2)), Some(38.2));
        let j = r#"{"usage":{"completion_tokens":48}}"#;
        assert_eq!(parse_bench(j, Duration::from_secs(2)), Some(24.0));
        assert_eq!(parse_bench("{}", Duration::from_secs(2)), None);
    }

    #[test]
    fn estimates_other_models_from_one_measurement() {
        let c = Catalog::builtin().unwrap();
        let dir = std::env::temp_dir().join("trip-est-none");
        let list = models::list_in(&c, None, &dir);
        let base = &list[0];
        let other = list.iter().find(|m| m.tier.size_bytes != base.tier.size_bytes).unwrap();
        let mut speeds = HashMap::new();
        assert!(estimate(&speeds, &list, base).is_none());
        speeds.insert(base.tier.id.clone(), 30.0);
        assert_eq!(estimate(&speeds, &list, base), Some((30.0, false)));
        let (s, est) = estimate(&speeds, &list, other).unwrap();
        assert!(est);
        assert_eq!(s > 30.0, other.tier.size_bytes < base.tier.size_bytes);
    }
}
