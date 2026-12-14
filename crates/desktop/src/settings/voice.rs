//! 09 Voice: dictation and opt-in conversations share one speech model.

use super::ui::{self, Dl, work};
use crate::kit::{self, El, Key};
use crate::theme::Palette;
use iced::widget::{column, row, text_editor};
use iced::{Alignment, Length, Task};
use trip::model::ResourceMode;
use trip::talk::Profile;
use trip::voice;

#[derive(Clone, Debug)]
pub struct Row {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub languages: &'static str,
    pub size: u64,
    pub installed: bool,
    pub partial: bool,
    pub chosen: bool,
    pub recommended: bool,
}

#[derive(Default)]
pub struct State {
    profile: Profile,
    memory: text_editor::Content,
    mode: ResourceMode,
    dirty: bool,
    talking: bool,
    talk_busy: bool,
    wake_busy: bool,
    notice: String,
    rows: Vec<Row>,
    loaded: bool,
    dl: Option<Dl>,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Name(String),
    Address(String),
    Humour(u8),
    Warmth(u8),
    Brevity(u8),
    Speed(u8),
    Expression(u8),
    Wake,
    Cloud,
    Memory(text_editor::Action),
    Save,
    Reset,
    Resources(ResourceMode),
    Preview,
    ToggleTalk,
    TalkResult(Result<(), String>),
    EnrollWake,
    ForgetWake,
    WakeResult(Result<String, String>),
    Loaded(Vec<Row>),
    Use(&'static str),
    Download(&'static str),
    Cancel,
    Delete(&'static str),
    Finished(Result<(), String>),
    Done(String),
}

impl State {
    fn refresh_profile(&mut self) {
        self.profile = Profile::load();
        self.memory = text_editor::Content::with_text(&self.profile.memory);
        self.dirty = false;
    }

    fn edit(&mut self) -> &mut Profile {
        self.dirty = true;
        self.notice.clear();
        &mut self.profile
    }

    pub fn busy(&self) -> bool {
        self.dl.is_some()
    }
}

fn find(id: &str) -> Option<&'static voice::Voice> {
    voice::VOICES.iter().find(|v| v.id == id)
}

fn load() -> Vec<Row> {
    voice::list()
        .into_iter()
        .map(|r| Row {
            id: r.voice.id,
            label: r.voice.label,
            note: r.voice.note,
            languages: r.voice.languages,
            size: r.voice.size_bytes,
            installed: r.installed,
            partial: r.partial.is_some(),
            chosen: r.chosen,
            recommended: r.recommended,
        })
        .collect()
}

pub fn open() -> Task<Msg> {
    work(load).map(Msg::Loaded)
}

fn result(r: Result<(), String>, ok: &str) -> String {
    match r {
        Ok(()) => ok.into(),
        Err(e) => e,
    }
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Name(name) => s.edit().name = name,
        Msg::Address(address) => s.edit().address = address,
        Msg::Humour(v) => s.edit().humour = v,
        Msg::Warmth(v) => s.edit().warmth = v,
        Msg::Brevity(v) => s.edit().brevity = v,
        Msg::Speed(v) => s.edit().speed = v,
        Msg::Expression(v) => s.edit().expressiveness = v,
        Msg::Cloud => s.edit().cloud = !s.profile.cloud,
        Msg::Wake => s.edit().wake = !s.profile.wake,
        Msg::Memory(action) => {
            if action.is_edit() {
                s.edit();
            }
            s.memory.perform(action);
        }
        Msg::Save => {
            let memory = s.memory.text();
            if memory.len() > 2048 {
                s.notice = "Shorten your memory notes to 2,048 bytes before saving.".into();
            } else if s.profile.name.trim().is_empty() {
                s.notice = "Give the assistant a name before saving.".into();
            } else {
                s.profile.memory = memory;
                match s.profile.save() {
                    Ok(()) => {
                        s.dirty = false;
                        s.notice = if trip::talk::active() {
                            "Saved. Stop and restart voice for changes to take effect."
                        } else {
                            "Voice preferences saved."
                        }
                        .into();
                    }
                    Err(e) => s.notice = ui::one_line(&format!("{e:#}")),
                }
            }
        }
        Msg::Reset => {
            s.refresh_profile();
            s.notice.clear();
        }
        Msg::Resources(mode) => match mode.save() {
            Ok(()) => {
                s.mode = mode;
                s.notice = "Saved. Local model limits apply on its next restart.".into();
            }
            Err(e) => s.notice = ui::one_line(&format!("{e:#}")),
        },
        Msg::Preview | Msg::ToggleTalk => {
            let preview = matches!(m, Msg::Preview);
            if s.dirty && (preview || !trip::talk::active()) {
                s.notice = "Save or discard your changes first.".into();
            } else {
                s.notice.clear();
                if !preview {
                    s.talking = !trip::talk::active();
                    s.talk_busy = true;
                }
                return work(move || {
                    let mut cmd = std::process::Command::new("trip");
                    cmd.arg("talk").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
                    if preview {
                        cmd.arg("--preview");
                    }
                    match cmd.status() {
                        Ok(status) if status.success() => Ok(()),
                        Ok(_) => Err("Voice couldn’t start. Check your speech model and audio device.".into()),
                        Err(e) => Err(e.to_string()),
                    }
                })
                .map(Msg::TalkResult);
            }
        }
        Msg::TalkResult(result) => {
            s.talk_busy = false;
            s.talking = trip::talk::active();
            if let Err(e) = result {
                s.notice = e;
            }
        }
        Msg::EnrollWake => {
            if s.talking || s.talk_busy || s.wake_busy || s.dirty || s.profile.name.trim().is_empty() {
                s.notice = "Save a wake name first, then stop voice before enrollment.".into();
            } else {
                s.wake_busy = true;
                s.notice.clear();
                return work(|| {
                    let status = std::process::Command::new("trip")
                        .args(["talk", "--enroll"])
                        .stdin(std::process::Stdio::null())
                        .status()
                        .map_err(|e| e.to_string())?;
                    if status.success() {
                        Ok("Wake phrase samples saved.".into())
                    } else {
                        Err("Wake phrase enrollment failed. Try again in a quiet room.".into())
                    }
                })
                .map(Msg::WakeResult);
            }
        }
        Msg::ForgetWake => {
            if s.talking || s.talk_busy || s.wake_busy {
                s.notice = "Stop voice before changing wake phrase samples.".into();
            } else {
                s.wake_busy = true;
                s.notice.clear();
                return work(|| {
                    trip::talk::forget_wake()
                        .map(|()| "Wake phrase samples forgotten.".into())
                        .map_err(|e| ui::one_line(&format!("{e:#}")))
                })
                .map(Msg::WakeResult);
            }
        }
        Msg::WakeResult(result) => {
            s.wake_busy = false;
            s.notice = match result {
                Ok(message) | Err(message) => message,
            };
        }
        other => return update_models(s, other),
    }
    Task::none()
}

fn update_models(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(r) => {
            if !s.dirty {
                s.refresh_profile();
            }
            s.mode = ResourceMode::current();
            s.talking = trip::talk::active();
            s.rows = r;
            s.loaded = true;
            Task::none()
        }
        Msg::Use(id) => match find(id) {
            Some(v) => work(move || {
                result(voice::choose(v).map_err(|e| ui::one_line(&format!("{e:#}"))), "speech model chosen")
            })
            .map(Msg::Done),
            None => Task::none(),
        },
        Msg::Download(id) => match find(id) {
            Some(v) if s.dl.is_none() => {
                let (dl, task) = Dl::start(id, move |cancel, on| voice::download(v, cancel, on));
                s.dl = Some(dl);
                s.msg.clear();
                task.map(Msg::Finished)
            }
            _ => Task::none(),
        },
        Msg::Cancel => {
            if let Some(d) = &s.dl {
                d.stop();
            }
            Task::none()
        }
        Msg::Delete(id) => match find(id) {
            Some(v) => work(move || result(voice::delete(v).map_err(|e| ui::one_line(&format!("{e:#}"))), "deleted"))
                .map(Msg::Done),
            None => Task::none(),
        },
        Msg::Finished(r) => {
            s.dl = None;
            s.msg = result(r, "downloaded, and in use");
            open()
        }
        Msg::Done(t) => {
            s.msg = t;
            open()
        }
        _ => Task::none(),
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let lines: Vec<El<'_, Msg>> = s
        .rows
        .iter()
        .map(|r| {
            let sub = format!("{} · {} · {}", r.note, r.languages, ui::human(r.size));
            let title = if r.recommended { format!("{} · recommended", r.label) } else { r.label.to_string() };
            let downloading = s.dl.as_ref().filter(|d| d.id == r.id);
            let state: El<'_, Msg> = match downloading {
                Some(d) => ui::progress(d, p),
                None => ui::status(
                    r.chosen,
                    if r.chosen {
                        "in use"
                    } else if r.installed {
                        "ready"
                    } else if r.partial {
                        "partial"
                    } else {
                        "not downloaded"
                    },
                    p,
                ),
            };
            let mut cells = vec![
                ui::cell(ui::name(&title, &sub, p), Length::Fill),
                ui::cell(state, if kit::stacked() { Length::Shrink } else { Length::Fixed(162.0) }),
            ];
            if downloading.is_some() {
                cells.push(kit::key("Cancel", Key::Ghost, Some(Msg::Cancel), p));
            } else if r.installed {
                if !r.chosen {
                    cells.push(kit::key("Use", Key::Solid, Some(Msg::Use(r.id)), p));
                }
                cells.push(kit::key("Delete", Key::Ghost, Some(Msg::Delete(r.id)), p));
            } else {
                cells.push(kit::key(
                    if r.partial { "Resume" } else { "Download" },
                    Key::Ghost,
                    s.dl.is_none().then_some(Msg::Download(r.id)),
                    p,
                ));
            }
            if kit::stacked() {
                let mut cells = cells.into_iter();
                let title = cells.next().expect("every speech model has a name");
                column![title, ui::wrap_row(cells.collect())].spacing(10).into()
            } else {
                ui::line(cells)
            }
        })
        .collect();
    let list: El<'_, Msg> = if lines.is_empty() {
        ui::muted(if s.loaded { "no speech models listed" } else { "reading..." }, p)
    } else {
        ui::table(lines, p)
    };
    let v = &s.profile;
    let permissions = |on, action, explanation| {
        row![kit::toggle(on, action, p), ui::name(explanation, "", p)].spacing(12).align_y(Alignment::Center)
    };
    let actions = ui::wrap_row(vec![
        kit::key(
            if s.talk_busy {
                if s.talking { "Stopping voice…" } else { "Starting voice…" }
            } else if s.talking {
                "Stop voice"
            } else {
                "Start voice"
            },
            Key::Signal,
            (!s.talk_busy && (s.talking || (!s.dirty && s.loaded))).then_some(Msg::ToggleTalk),
            p,
        ),
        kit::key(
            "Preview voice",
            Key::Ghost,
            (!s.talk_busy && !s.dirty && !s.talking && s.loaded).then_some(Msg::Preview),
            p,
        ),
        ui::status(
            s.talking,
            if s.talk_busy {
                if s.talking { "Stopping…" } else { "Starting…" }
            } else if s.talking {
                "Voice on"
            } else {
                "Off"
            },
            p,
        ),
    ]);
    let resources = ui::wrap_row(
        [("Eco", ResourceMode::Eco), ("Balanced", ResourceMode::Balanced), ("Performance", ResourceMode::Performance)]
            .into_iter()
            .map(|(label, mode)| {
                kit::key(label, if mode == s.mode { Key::Solid } else { Key::Ghost }, Some(Msg::Resources(mode)), p)
            })
            .collect(),
    );
    let memory = text_editor(&s.memory)
        .font(crate::theme::ui())
        .size(crate::theme::T_BODY)
        .height(112)
        .padding(12)
        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
        .placeholder("One preference per line. Leave blank to forget these notes.")
        .on_action(Msg::Memory);
    let mut save = column![ui::wrap_row(vec![
        kit::key("Save voice settings", Key::Solid, s.dirty.then_some(Msg::Save), p),
        kit::key("Discard", Key::Ghost, s.dirty.then_some(Msg::Reset), p),
    ])]
    .spacing(8);
    if !s.notice.is_empty() {
        save = save.push(ui::note(&s.notice, p));
    }
    ui::page(
        if s.notice.is_empty() { &s.msg } else { &s.notice },
        vec![
            ui::spec(
                "Conversation",
                column![actions, ui::name("Start voice to use the microphone. Stop voice to end the session.", "", p)]
                    .spacing(8),
                p,
            ),
            ui::spec(
                "Local AI resources",
                column![
                    resources,
                    ui::name(
                        "Eco leaves more CPU for your apps. A new budget applies when the model service restarts.",
                        "",
                        p
                    )
                ]
                .spacing(8),
                p,
            ),
            ui::spec("Assistant name", ui::field("Tars", &v.name, false, Msg::Name, None, p), p),
            ui::spec("Call me", ui::field("Your name", &v.address, false, Msg::Address, None, p), p),
            ui::spec(
                "Wake phrase",
                column![
                    permissions(
                        v.wake,
                        Msg::Wake,
                        &format!("Wait for “Hey {}” after starting voice. No listening at login.", v.name.trim()),
                    ),
                    ui::name(
                        &format!("Enrollment records five repeats of “Hey {}”. Hands-free standby begins only after you manually start voice.", v.name.trim()),
                        "",
                        p
                    ),
                    ui::wrap_row(vec![
                        kit::key(
                            if s.wake_busy { "Recording wake phrase…" } else { "Train wake phrase" },
                            Key::Ghost,
                            (!s.wake_busy && !s.talk_busy && !s.talking && !s.dirty && s.loaded && !v.name.trim().is_empty())
                                .then_some(Msg::EnrollWake),
                            p,
                        ),
                        kit::key(
                            "Forget samples",
                            Key::Ghost,
                            (!s.wake_busy && !s.talk_busy && !s.talking).then_some(Msg::ForgetWake),
                            p,
                        ),
                    ])
                ]
                .spacing(8),
                p,
            ),
            ui::spec(
                "Cloud access",
                permissions(
                    v.cloud,
                    Msg::Cloud,
                    "Allow voice transcripts and memory notes to be sent to your configured cloud provider.",
                ),
                p,
            ),
            ui::spec("Humour", ui::fader(v.humour, Msg::Humour, p.signal, p), p),
            ui::spec("Warmth", ui::fader(v.warmth, Msg::Warmth, p.signal, p), p),
            ui::spec("Brevity", ui::fader(v.brevity, Msg::Brevity, p.signal, p), p),
            ui::spec("Speed", ui::fader(v.speed, Msg::Speed, p.signal, p), p),
            ui::spec("Expression", ui::fader(v.expressiveness, Msg::Expression, p.signal, p), p),
            ui::spec(
                "Memory",
                column![
                    memory,
                    ui::muted(format!("{} / 2048 bytes · Don't include secrets", s.memory.text().len()), p)
                ]
                .spacing(6),
                p,
            ),
            ui::spec("Preferences", save, p),
            ui::spec("Dictation", ui::value("Super + M starts and stops", p), p),
            ui::block("Shared speech recognition", list, p),
        ],
        p,
    )
}
