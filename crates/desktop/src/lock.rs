//! `tripppin-desktop lock`: the lock screen. On Linux it is a real Wayland session lock
//! (ext-session-lock-v1: the compositor hides everything else until we say so) and the
//! password is checked with PAM. Elsewhere it is an ordinary window, so it can be previewed
//! (`--shot`); there the password is `tripppin`.
//!
//! A centered clock and a compact sign-in area on a solid background.

use crate::kit::{self, El};
use crate::spring::Spring;
use crate::theme::{self, Mode, Palette, ui_bold};
use iced::widget::{Space, container, responsive, text, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Size, Subscription, Task};
use iced::{event, keyboard};
use std::time::{Duration, Instant};
use trip::timex::{Clock, Local, MONTHS, WEEKDAYS};

const FIELD: &str = "lock-password";

fn field_id() -> iced::widget::Id {
    iced::widget::Id::new(FIELD)
}

/// Where the running lock screen leaves its pid, so the shell can pause the desk animation.
fn marker() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| std::path::PathBuf::from(d).join("tripppin-locked"))
}

/// Whether the lock screen is up: its marker names a process that is still running.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn is_locked() -> bool {
    marker()
        .and_then(|m| std::fs::read_to_string(m).ok())
        .and_then(|t| t.trim().parse::<u32>().ok())
        .is_some_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists())
}

fn unmark() {
    if let Some(m) = marker() {
        let _ = std::fs::remove_file(m.with_file_name("tripppin-lock-confirmed"));
        let _ = std::fs::remove_file(m);
    }
}

pub fn run() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // Hold a separate advisory lock for the entire session, even before
        // the compositor grants the lock. Concurrent requests never replace it.
        let runtime = marker().ok_or_else(|| anyhow::anyhow!("Missing runtime directory"))?;
        let guard = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(runtime.with_file_name("tripppin-lock.guard"))?;
        match guard.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        unmark();
        let _ = sessionlockev::LOCK_STATE.set(|locked| {
            if locked {
                if let Some(path) = marker() {
                    let pid = std::process::id();
                    let _ = std::fs::write(&path, pid.to_string());
                    let _ = std::fs::write(path.with_file_name("tripppin-lock-confirmed"), format!("{pid}\n"));
                }
            } else {
                unmark();
                std::process::exit(1);
            }
        });
        let result = iced_sessionlock::application(Lock::new, update, view_on)
            .subscription(subscription)
            .theme(|s: &Lock| theme::iced_theme(s.mode))
            .style(|s: &Lock, _| iced::theme::Style {
                background_color: s.mode.palette().ground,
                text_color: s.mode.palette().text,
            })
            .default_font(theme::ui())
            .font(theme::INTER_REGULAR)
            .font(theme::INTER_MEDIUM)
            .font(theme::INTER_SEMIBOLD)
            .font(theme::INTER_BOLD)
            .font(theme::MONO_REGULAR)
            .font(theme::MONO_MEDIUM)
            .font(theme::MONO_BOLD)
            .font(theme::MONO_EXTRABOLD)
            .run();
        unmark();
        result?;
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        iced::application(Lock::new, update, view)
            .title("Lock")
            .theme(|s: &Lock| theme::iced_theme(s.mode))
            .font(theme::INTER_REGULAR)
            .font(theme::INTER_MEDIUM)
            .font(theme::INTER_SEMIBOLD)
            .font(theme::INTER_BOLD)
            .font(theme::MONO_REGULAR)
            .font(theme::MONO_MEDIUM)
            .font(theme::MONO_BOLD)
            .font(theme::MONO_EXTRABOLD)
            .default_font(theme::ui())
            .subscription(subscription)
            .window_size((1440.0, 900.0))
            .run()?;
        Ok(())
    }
}

/// What the screen is doing about the password.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Typing,
    Checking,
    Wrong,
}

struct Lock {
    mode: Mode,
    clock: Clock,
    now: Local,
    user: String,
    password: String,
    entry_since: Option<Instant>,
    reveal: Spring,
    phase: Phase,
    /// The field's sideways offset in sheet pixels, and the swings it still has to make.
    shake: Spring,
    swings: Vec<f32>,
    /// Caps lock looks to be on (guessed from the letters typed).
    caps: bool,
}

#[cfg_attr(target_os = "linux", iced_sessionlock::to_session_message)]
#[derive(Debug, Clone)]
enum Msg {
    Tick,
    Frame(Instant),
    Key(keyboard::Event),
    Submit,
    /// The password field's text.
    Pw(String),
    /// Activate the account before accepting password input.
    Focus,
    Checked(bool),
    Run(&'static str),
    Shot(iced::window::Screenshot),
}

impl Lock {
    fn new() -> (Self, Task<Msg>) {
        let mut clock = Clock::new();
        let now = clock.now();
        #[cfg(target_os = "linux")]
        let user = std::process::Command::new("/usr/bin/id")
            .arg("-un")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .map(|u| u.trim().to_owned())
            .unwrap_or_default();
        #[cfg(not(target_os = "linux"))]
        let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "trip".into());
        let lock = Lock {
            mode: Mode::load(),
            clock,
            now,
            user,
            password: String::new(),
            entry_since: None,
            reveal: Spring::with(0., 0.32, 1.),
            phase: Phase::Typing,
            shake: Spring::new(0.0),
            swings: Vec::new(),
            caps: false,
        };
        (lock, crate::shot::take(Msg::Shot))
    }
}

impl Lock {
    fn dismiss(&mut self) {
        self.password.clear();
        self.caps = false;
        self.shake = Spring::new(0.);
        self.swings.clear();
        if self.phase != Phase::Checking {
            self.phase = Phase::Typing;
            self.entry_since = None;
            self.reveal.to(0.);
        }
    }
}

fn update(s: &mut Lock, m: Msg) -> Task<Msg> {
    match m {
        Msg::Tick => {
            s.now = s.clock.now();
            if s.phase != Phase::Checking
                && s.password.is_empty()
                && s.entry_since.is_some_and(|t| t.elapsed() >= Duration::from_secs(15))
            {
                s.dismiss();
            }
        }
        Msg::Frame(now) => {
            s.reveal.tick(now);
            s.shake.tick(now);
            if let Some(&next) = s.swings.first()
                && (s.shake.value - s.shake.target()).abs() < 3.0
            {
                s.swings.remove(0);
                s.shake.to(next);
            }
        }
        Msg::Key(keyboard::Event::KeyPressed { key, text, modifiers, .. }) => {
            if s.entry_since.is_none() {
                if matches!(
                    key.as_ref(),
                    keyboard::Key::Named(keyboard::key::Named::Enter | keyboard::key::Named::Space)
                ) {
                    return update(s, Msg::Focus);
                }
                // The editor is mounted only after activation. Preserve the
                // initial printable key, but never interpret shortcuts as text.
                if !modifiers.control()
                    && !modifiers.logo()
                    && !modifiers.alt()
                    && let Some(first) = text.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
                {
                    s.password.push_str(first);
                    return update(s, Msg::Focus).chain(iced::widget::operation::move_cursor_to_end(field_id()));
                }
                return Task::none();
            }
            // Caps lock: a capital letter without Shift, or a small one with it.
            if let Some(c) = text.as_deref().and_then(|t| t.chars().next()).filter(|c| c.is_alphabetic()) {
                s.caps = c.is_uppercase() != modifiers.shift();
            }
            if matches!(key.as_ref(), keyboard::Key::Named(keyboard::key::Named::Escape)) {
                s.dismiss();
            }
        }
        Msg::Pw(_) if s.entry_since.is_none() => return Task::none(),
        Msg::Pw(v) => {
            s.entry_since = Some(Instant::now());
            // Submit moved the previous attempt into the worker. Accept edits
            // for the next one without queueing a second authentication.
            s.password = v;
            if s.phase != Phase::Checking {
                s.phase = Phase::Typing;
            }
        }
        Msg::Focus => {
            s.reveal.to(1.);
            s.entry_since = Some(Instant::now());
            return iced::widget::operation::focus(field_id());
        }
        Msg::Key(_) => {}
        Msg::Submit => {
            if s.user.is_empty() || s.password.is_empty() || s.phase == Phase::Checking {
                return Task::none();
            }
            s.phase = Phase::Checking;
            let (user, pw) = (s.user.clone(), std::mem::take(&mut s.password));
            return crate::picker::work(move || check(&user, &pw)).map(Msg::Checked);
        }
        Msg::Checked(_) if s.phase != Phase::Checking => return Task::none(),
        Msg::Checked(true) => {
            s.password.clear();
            unmark();
            #[cfg(target_os = "linux")]
            return Task::done(Msg::UnLock);
            #[cfg(not(target_os = "linux"))]
            return iced::exit();
        }
        Msg::Checked(false) if !s.password.is_empty() => {
            s.phase = Phase::Wrong;
            s.entry_since = Some(Instant::now());
            return iced::widget::operation::focus(field_id());
        }
        Msg::Checked(false) => {
            s.phase = Phase::Wrong;
            s.entry_since = Some(Instant::now());
            // Left, right, left, right, settling: each swing starts when the last one is nearly there.
            s.shake.to(-26.0);
            s.swings = vec![20.0, -12.0, 6.0, 0.0];
            return iced::widget::operation::focus(field_id());
        }
        Msg::Run(cmd) => {
            std::thread::spawn(move || {
                let _ = std::process::Command::new("sh")
                    .args(["-c", cmd])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            });
        }
        Msg::Shot(shot) => return crate::shot::save(shot),
        #[cfg(target_os = "linux")]
        Msg::UnLock => return Task::done(Msg::UnLock),
    }
    Task::none()
}

/// Whether `password` is `user`'s.
#[cfg(target_os = "linux")]
fn check(user: &str, password: &str) -> bool {
    use pam_client::conv_mock::Conversation;
    use pam_client::{Context, Flag};
    let Ok(mut ctx) = Context::new("tripppin-lock", Some(user), Conversation::with_credentials(user, password)) else {
        return false;
    };
    ctx.authenticate(Flag::NONE).is_ok() && ctx.acct_mgmt(Flag::NONE).is_ok()
}

/// Preview builds have no PAM: the password is `tripppin`.
#[cfg(not(target_os = "linux"))]
fn check(_user: &str, password: &str) -> bool {
    std::thread::sleep(Duration::from_millis(250));
    password == "tripppin"
}

fn subscription(s: &Lock) -> Subscription<Msg> {
    let mut subs = vec![
        iced::time::every(Duration::from_secs(2)).map(|_| Msg::Tick),
        event::listen_with(|e, _, _| match e {
            iced::Event::Keyboard(k) => Some(Msg::Key(k)),
            _ => None,
        }),
    ];
    if s.reveal.moving() || s.shake.moving() || !s.swings.is_empty() {
        subs.push(iced::time::every(Duration::from_millis(16)).map(Msg::Frame));
    }
    Subscription::batch(subs)
}

/// The session lock asks for a view per screen; they all show the same.
#[cfg(target_os = "linux")]
fn view_on(s: &Lock, _screen: iced::window::Id) -> El<'_, Msg> {
    view(s)
}

fn view(s: &Lock) -> El<'_, Msg> {
    let p = s.mode.palette();
    responsive(move |size| sheet(s, p, size)).into()
}

fn capitalized(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// Measure the login block from the available screen height. Leave room
// for feedback and the power actions even on a short display.
fn login_top(height: f32) -> f32 {
    (height * 0.71 - 40.).min(height - 138. - 64.).max(0.)
}

fn sheet<'a>(s: &'a Lock, p: &'static Palette, size: Size) -> El<'a, Msg> {
    let date = format!(
        "{} {} {}",
        capitalized(WEEKDAYS[s.now.weekday as usize % 7]),
        s.now.day,
        capitalized(MONTHS[(s.now.month as usize + 11) % 12]),
    );
    let time = format!("{:02}:{:02}", s.now.hour, s.now.min);
    // Keep time legible at a distance, with the same sans face as the account.
    let clock_size = (size.width * 0.235).min(size.height * 0.16).clamp(36., 152.);
    let clock = text(time)
        .font(iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::with_name("Inter") })
        .size(clock_size)
        .line_height(iced::widget::text::LineHeight::Relative(1.06))
        .color(p.text);
    let t = s.reveal.value.clamp(0., 1.);
    let fade = ((t - 0.45) / 0.55).clamp(0., 1.);
    let input = text_input("", &s.password)
        .id(field_id())
        .secure(true)
        .on_input(Msg::Pw)
        .on_submit(Msg::Submit)
        .font(theme::ui())
        .size(19.0)
        .align_x(Alignment::Center)
        .padding(Padding::from([9, 4]))
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: p.muted,
            placeholder: p.muted,
            value: p.text.scale_alpha(fade),
            selection: Color { a: 0.35, ..p.signal },
        });
    let line = if s.phase == Phase::Wrong {
        p.danger
    } else if s.password.is_empty() {
        p.line_strong
    } else {
        p.signal
    };
    let hint = match s.phase {
        Phase::Wrong => Some(
            text(if s.password.is_empty() { "Wrong password" } else { "Previous password was incorrect" })
                .font(ui_bold())
                .size(13)
                .color(p.danger),
        ),
        Phase::Checking => Some(text("Checking…").font(theme::ui()).size(13).color(p.muted)),
        Phase::Typing if s.caps => Some(text("Caps Lock is on").font(ui_bold()).size(13).color(p.signal)),
        Phase::Typing => None,
    };
    let shake = s.shake.value.clamp(-24.0, 24.0);
    // Keep the badge at its natural width. Moving one row preserves the
    // optical alignment of the ring and the account name throughout.
    let width = (size.width - 40.).clamp(112., 264.);
    let name = kit::ellipsize(&capitalized(&s.user), ((width - 56.) / 13.) as usize);
    let badge = iced::widget::button(
        iced::widget::row![
            iced::widget::svg(kit::logo(p)).width(25).height(31),
            container(text(name).font(ui_bold()).size(20).color(p.text)).padding(Padding { top: 4., ..Padding::ZERO }),
        ]
        .spacing(11)
        .align_y(Alignment::Center),
    )
    .padding([4, 8])
    .style(move |_, _| iced::widget::button::Style { text_color: p.text, ..Default::default() })
    .on_press(Msg::Focus);
    let identity = container(badge).height(60).padding(Padding { top: 20. * (1. - t), ..Padding::ZERO });

    // The line grows from the centre. The field and arrow keep their final
    // bounds from the first frame so typing never shifts the dots.
    let entry: El<'a, Msg> = if s.entry_since.is_some() {
        let ready = !s.password.is_empty() && s.phase != Phase::Checking;
        let ink = if ready { p.text } else { p.muted };
        let action = iced::widget::button(
            container(kit::icon(kit::Icon::Forward, 18., ink.scale_alpha(fade))).center(theme::HIT),
        )
        .style(move |_, status| iced::widget::button::Style {
            background: matches!(status, iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed)
                .then_some(Background::Color(p.inset)),
            border: iced::border::rounded(theme::HIT / 2.),
            ..Default::default()
        })
        .padding(0)
        .on_press_maybe(ready.then_some(Msg::Submit));
        iced::widget::row![
            Space::new().width(theme::HIT),
            container(input).width(Length::Fill).padding(Padding {
                left: shake.max(0.),
                right: (-shake).max(0.),
                ..Padding::ZERO
            }),
            action,
        ]
        .height(42)
        .align_y(Alignment::Center)
        .into()
    } else {
        Space::new().height(42).into()
    };
    let progress = ((t - 0.18) / 0.82).clamp(0., 1.);
    let underline = container(kit::rule(line.scale_alpha(progress))).width(width * progress);
    let feedback = container(hint).width(Length::Fill).align_x(Alignment::Center).padding([7, 0]);
    let form =
        iced::widget::column![identity, entry, underline, feedback].width(width).height(138).align_x(Alignment::Center);
    let keys = iced::widget::row![
        kit::icon_button(kit::Icon::Sleep, "Sleep", Some(Msg::Run("doas -n /usr/bin/trip-root suspend")), p),
        kit::icon_button(kit::Icon::Restart, "Restart", Some(Msg::Run("doas -n /usr/bin/trip-root reboot")), p),
        kit::icon_button(kit::Icon::Power, "Power off", Some(Msg::Run("doas -n /usr/bin/trip-root poweroff")), p),
    ]
    .spacing(16)
    .wrap();

    // Anchor the clock and power controls independently of the animated row.
    let header = iced::widget::column![
        clock,
        text(date).font(theme::ui()).size(if size.height < 440. { 15 } else { 18 }).color(p.muted)
    ]
    .spacing(8)
    .align_x(Alignment::Center);
    let header_height = login_top(size.height);
    let top = (header_height - clock_size * 1.06 - 34.).clamp(0., size.height * 0.085);
    container(
        iced::widget::column![
            container(header).height(header_height).padding(Padding { top, ..Padding::ZERO }),
            form,
            container(keys)
                .height(Length::Fill)
                .align_y(Alignment::End)
                .padding(Padding { bottom: if size.height < 400. { 8. } else { 24. }, ..Padding::ZERO }),
        ]
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .max_width(720),
    )
    .center(Length::Fill)
    .style(move |_| container::Style { background: Some(Background::Color(p.ground)), ..Default::default() })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_leaves_room_for_feedback_and_power_controls() {
        for height in [360., 480., 580., 760., 864., 1080., 1440.] {
            let top = login_top(height);
            assert!(top + 40. > height * 0.5);
            assert!(top + 138. + 60. <= height);
            assert!(top > height * 0.16 * 1.06 + 34.);
        }
    }

    #[test]
    fn identity_is_quiet_until_activated_and_clears_on_dismiss() {
        let (mut s, _) = Lock::new();
        assert!(s.entry_since.is_none());
        let _ = update(&mut s, Msg::Pw("hidden".into()));
        assert!(s.password.is_empty());
        let _ = update(&mut s, Msg::Focus);
        assert!(s.entry_since.is_some());
        let _ = update(&mut s, Msg::Pw("abc".into()));
        s.dismiss();
        assert!(s.entry_since.is_none() && s.password.is_empty());
        s.entry_since = Some(Instant::now() - Duration::from_secs(17));
        let _ = update(&mut s, Msg::Tick);
        assert!(s.entry_since.is_none());
    }
    #[test]
    fn opening_and_dismissing_reverse_the_same_motion() {
        let (mut s, _) = Lock::new();
        let _ = update(&mut s, Msg::Focus);
        assert_eq!(s.reveal.target(), 1.);
        let _ = update(&mut s, Msg::Frame(Instant::now()));
        let progress = s.reveal.value;
        s.dismiss();
        assert_eq!(s.reveal.value, progress);
        assert_eq!(s.reveal.target(), 0.);
        let _ = update(&mut s, Msg::Focus);
        assert_eq!(s.reveal.target(), 1.);
    }

    #[test]
    fn typing_builds_the_password_and_a_wrong_one_shakes() {
        let (mut s, _) = Lock::new();
        let _ = update(&mut s, Msg::Focus);
        let _ = update(&mut s, Msg::Pw("a".into()));
        let _ = update(&mut s, Msg::Pw("ab".into()));
        assert_eq!(s.password, "ab");
        // Simulate the handoff to PAM without starting a real login attempt.
        s.phase = Phase::Checking;
        let _submitted = std::mem::take(&mut s.password);
        let _ = update(&mut s, Msg::Checked(false));
        assert!(s.phase == Phase::Wrong && s.password.is_empty());
        assert!(s.shake.moving() && !s.swings.is_empty());
    }

    #[test]
    fn pending_edits_are_never_resubmitted_or_lost() {
        let (mut s, _) = Lock::new();
        let _ = update(&mut s, Msg::Focus);
        s.phase = Phase::Checking;
        let _ = update(&mut s, Msg::Pw("next".into()));
        let _ = update(&mut s, Msg::Submit);
        assert!(s.phase == Phase::Checking);
        let _ = update(&mut s, Msg::Checked(false));
        assert_eq!(s.password, "next");
        assert!(s.phase == Phase::Wrong && s.swings.is_empty());
    }

    #[test]
    fn ignores_unexpected_auth_results() {
        let (mut s, _) = Lock::new();
        let _ = update(&mut s, Msg::Checked(false));
        assert!(s.phase == Phase::Typing);
    }
}
