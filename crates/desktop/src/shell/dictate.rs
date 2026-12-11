//! The dictation pill. `trip dictate` sends status lines (see `trip::dictate::Pill`) over a
//! unix socket in the runtime dir; the shell shows them as a small pill, bottom centre.
//!
//! The pill clears itself: when the dictation is done or failed (after a moment to read it), when
//! the sender hangs up, and when nothing at all arrives for 15 s, so a dictation process that
//! died never leaves it stuck.

use crate::kit::El;
use crate::spring::Spring;
use crate::theme::Caps;
use crate::theme::{Palette, label_bold};
use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Background, Border, Color, Length, Padding};
use std::time::{Duration, Instant};
use trip::dictate::Pill;

/// No message for this long and the pill goes away.
pub const IDLE_CLEAR: Duration = Duration::from_secs(15);
/// How long the words / the error stay up.
pub const DONE_SHOW: Duration = Duration::from_millis(1800);
pub const FAIL_SHOW: Duration = Duration::from_secs(5);
/// Cells in the meter.
pub const CELLS: usize = 16;
/// The pill's surface: the pill and room under it to slide in from.
pub const SURFACE: (u32, u32) = (440, 84);
const PILL_H: f32 = 52.0;
const SLIDE: f32 = 28.0;
/// How far a cell falls back per update when the voice drops.
const FALL: f32 = 0.82;

/// What arrives from the socket.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Pill(Pill),
    /// The sender hung up.
    Closed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Face {
    Listening,
    Transcribing,
    Done(String),
    Failed(String),
}

pub struct Dictation {
    pub face: Option<Face>,
    /// The pill goes away when this passes.
    until: Option<Instant>,
    /// Smoothed loudness, 0 to 1, for the meter.
    pub level: f32,
    /// Counts ticks, to move the cell while transcribing.
    pub phase: usize,
    pub spring: Spring,
}

impl Default for Dictation {
    fn default() -> Self {
        Dictation { face: None, until: None, level: 0.0, phase: 0, spring: Spring::new(0.0) }
    }
}

/// Loudness (RMS) to the meter's 0 to 1: quiet speech should already move it.
pub fn scale(rms: f32) -> f32 {
    (rms * 12.0).sqrt().clamp(0.0, 1.0)
}

impl Dictation {
    /// Whether anything is shown or still sliding.
    pub fn active(&self) -> bool {
        self.face.is_some() || self.spring.moving() || self.spring.value > 0.001
    }

    pub fn on(&mut self, e: Event, now: Instant) {
        match e {
            Event::Closed => {
                if matches!(self.face, Some(Face::Listening | Face::Transcribing)) {
                    self.clear();
                }
            }
            Event::Pill(p) => {
                let (face, show) = match p {
                    Pill::Listening(l) => {
                        self.level = scale(l).max(self.level * FALL);
                        (Face::Listening, IDLE_CLEAR)
                    }
                    Pill::Transcribing => (Face::Transcribing, IDLE_CLEAR),
                    Pill::Text(t) => (Face::Done(t), DONE_SHOW),
                    Pill::Failed(e) => (Face::Failed(e), FAIL_SHOW),
                };
                if self.face.is_none() {
                    self.phase = 0;
                }
                self.face = Some(face);
                self.until = Some(now + show);
                self.spring.to(1.0);
            }
        }
    }

    /// Time passing: clears the pill when its moment is over.
    pub fn tick(&mut self, now: Instant) {
        self.phase = self.phase.wrapping_add(1);
        if self.until.is_some_and(|u| now >= u) {
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.face = None;
        self.until = None;
        self.level = 0.0;
        self.spring.to(0.0);
    }

    /// Cells lit by the voice.
    pub fn lit(&self) -> usize {
        (self.level * CELLS as f32).round() as usize
    }

    /// The cell that moves while the words are worked out.
    pub fn moving_cell(&self) -> usize {
        // Back and forth across the row.
        let n = (CELLS - 1) * 2;
        let i = self.phase % n;
        if i < CELLS { i } else { n - i }
    }

    /// The text the pill shows besides the meter.
    pub fn label(&self) -> String {
        match &self.face {
            Some(Face::Listening) => "● REC".into(),
            Some(Face::Transcribing) => "TRANSCRIBING".into(),
            Some(Face::Done(t)) => clip(t, 44).caps(),
            Some(Face::Failed(e)) => clip(e, 64).caps(),
            None => String::new(),
        }
    }
}

fn clip(s: &str, max: usize) -> String {
    let t: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= max {
        t
    } else {
        let head: String = t.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

// ---- the socket -------------------------------------------------------------------------

/// Listens on the shell's dictation socket; each connection is one `trip dictate`.
#[cfg(target_os = "linux")]
pub fn listen(on: impl Fn(Event) -> bool + Send + Clone + 'static) {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    let path = trip::dictate::shell_socket_path();
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else { return };
    for stream in listener.incoming().flatten() {
        let on = on.clone();
        // A thread each, so a hung sender never blocks the next dictation.
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if let Some(p) = Pill::from_line(&line)
                    && !on(Event::Pill(p))
                {
                    return;
                }
            }
            on(Event::Closed);
        });
    }
}

// ---- drawing ----------------------------------------------------------------------------

fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a.clamp(0.0, 1.0), ..c }
}

/// The pill, sliding up from below as the spring rises.
pub fn view<'a, M: 'a>(d: &Dictation, p: &'static Palette) -> El<'a, M> {
    let v = d.spring.value;
    let a = v.clamp(0.0, 1.0);
    let (tone, cells) = match &d.face {
        Some(Face::Failed(_)) => (p.signal, None),
        Some(Face::Done(_)) | None => (p.text, None),
        Some(Face::Transcribing) => (p.signal, Some(None)),
        Some(Face::Listening) => (p.signal, Some(Some(d.lit()))),
    };
    let mut r = row![text(crate::theme::shown(d.label())).font(label_bold()).size(11.5).color(fade(tone, a))]
        .spacing(16)
        .align_y(Alignment::Center);
    if let Some(lit) = cells {
        let at = d.moving_cell();
        let mut meter = row![].spacing(3).align_y(Alignment::Center);
        for i in 0..CELLS {
            let on = match lit {
                Some(n) => i < n,
                None => i == at,
            };
            let c = if on { p.signal } else { p.line_strong };
            meter = meter.push(container(Space::new().width(7).height(16)).style(move |_| container::Style {
                background: Some(Background::Color(fade(c, a))),
                ..Default::default()
            }));
        }
        r = r.push(Space::new().width(Length::Fill)).push(meter);
    }
    let (panel, line) = (p.panel, p.line_strong);
    let pill = container(r)
        .padding(Padding::from([0.0, 18.0]))
        .width(Length::Fill)
        .height(PILL_H)
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(fade(panel, a))),
            border: Border { color: fade(line, a), width: 1.0, radius: 0.0.into() },
            ..Default::default()
        });
    let lift = SLIDE * (1.0 - v).max(0.0);
    column![Space::new().height(lift), pill].width(Length::Fill).height(Length::Fill).align_x(Alignment::Center).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn a_pill_appears_and_follows_the_messages() {
        let now = Instant::now();
        let mut d = Dictation::default();
        assert!(!d.active());
        d.on(Event::Pill(Pill::Listening(0.1)), now);
        assert_eq!(d.face, Some(Face::Listening));
        assert_eq!(d.spring.target(), 1.0);
        d.on(Event::Pill(Pill::Transcribing), t(now, 3000));
        assert_eq!(d.face, Some(Face::Transcribing));
        d.on(Event::Pill(Pill::Text("hello".into())), t(now, 4000));
        assert_eq!(d.face, Some(Face::Done("hello".into())));
    }

    #[test]
    fn done_and_failed_clear_after_a_moment() {
        let now = Instant::now();
        let mut d = Dictation::default();
        d.on(Event::Pill(Pill::Text("hi".into())), now);
        d.tick(t(now, 1000));
        assert!(d.face.is_some());
        d.tick(t(now, 1800));
        assert_eq!(d.face, None);
        assert_eq!(d.spring.target(), 0.0);
        d.on(Event::Pill(Pill::Failed("no sound".into())), now);
        d.tick(t(now, 4900));
        assert!(d.face.is_some());
        d.tick(t(now, 5000));
        assert_eq!(d.face, None);
    }

    #[test]
    fn silence_from_the_sender_clears_it_after_fifteen_seconds() {
        let now = Instant::now();
        let mut d = Dictation::default();
        d.on(Event::Pill(Pill::Listening(0.2)), now);
        d.tick(t(now, 14_900));
        assert_eq!(d.face, Some(Face::Listening));
        // A message keeps it alive.
        d.on(Event::Pill(Pill::Transcribing), t(now, 14_950));
        d.tick(t(now, 29_000));
        assert_eq!(d.face, Some(Face::Transcribing));
        d.tick(t(now, 14_950 + 15_000));
        assert_eq!(d.face, None, "a dead dictation never leaves the pill stuck");
    }

    #[test]
    fn hanging_up_mid_recording_clears_but_not_a_message_being_read() {
        let now = Instant::now();
        let mut d = Dictation::default();
        d.on(Event::Pill(Pill::Listening(0.2)), now);
        d.on(Event::Closed, t(now, 100));
        assert_eq!(d.face, None);
        d.on(Event::Pill(Pill::Failed("no mic".into())), now);
        d.on(Event::Closed, t(now, 100));
        assert_eq!(d.face, Some(Face::Failed("no mic".into())), "the error stays up its full time");
    }

    #[test]
    fn the_meter_follows_the_voice_and_falls_back() {
        let now = Instant::now();
        let mut d = Dictation::default();
        d.on(Event::Pill(Pill::Listening(0.0)), now);
        assert_eq!(d.lit(), 0);
        d.on(Event::Pill(Pill::Listening(0.25)), now);
        assert_eq!(d.lit(), CELLS);
        d.on(Event::Pill(Pill::Listening(0.0)), now);
        assert!(d.lit() < CELLS && d.lit() > 0, "falls, not drops");
        assert!(d.moving_cell() < CELLS);
        for _ in 0..100 {
            d.phase += 1;
            assert!(d.moving_cell() < CELLS);
        }
    }

    #[test]
    fn labels_read_like_the_mock() {
        let now = Instant::now();
        let mut d = Dictation::default();
        d.on(Event::Pill(Pill::Listening(0.1)), now);
        assert_eq!(d.label(), "● REC");
        d.on(Event::Pill(Pill::Failed("no voice model yet".into())), now);
        assert_eq!(d.label(), "NO VOICE MODEL YET");
        assert!(clip(&"word ".repeat(40), 20).chars().count() <= 20);
    }

    #[test]
    fn lines_from_the_socket_parse() {
        assert_eq!(Pill::from_line("listening 0.30"), Some(Pill::Listening(0.30)));
        assert_eq!(Pill::from_line("transcribing\n"), Some(Pill::Transcribing));
        assert_eq!(Pill::from_line("text open the doors"), Some(Pill::Text("open the doors".into())));
        assert_eq!(Pill::from_line("failed no voice model yet"), Some(Pill::Failed("no voice model yet".into())));
        assert_eq!(Pill::from_line("???"), None);
    }
}
