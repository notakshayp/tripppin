//! `tripppin-desktop lock`: the lock screen. On Linux it is a real Wayland session lock
//! (ext-session-lock-v1: the compositor hides everything else until we say so) and the
//! password is checked with PAM. Elsewhere it is an ordinary window, so it can be previewed
//! (`--shot`); there the password is `tripppin`.
//!
//! The picture is the Lock mock: the mark drawn huge on a construction grid, the clock, a
//! readout, and the sign-in field. It is laid out on the mock's 1440x900 sheet and scaled to
//! whatever the screen is.

use crate::kit::{self, El, Key};
use crate::spring::Spring;
use crate::theme::{self, LABEL, LABEL_BOLD, Mode, Palette, UI};
use iced::widget::{Space, button, canvas, container, responsive, stack, svg, text};
use iced::{Alignment, Background, Border, Color, Length, Padding, Point, Rectangle, Size, Subscription, Task};
use iced::{event, keyboard, mouse};
use std::time::{Duration, Instant};
use trip::timex::{Clock, Local, MONTHS, WEEKDAYS};

/// The mock's sheet.
const W: f32 = 1440.0;
const H: f32 = 900.0;

pub fn run() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        iced_sessionlock::application(Lock::new, update, view_on)
            .subscription(subscription)
            .theme(|s: &Lock| theme::iced_theme(s.mode))
            .style(|s: &Lock, _| iced::theme::Style {
                background_color: s.mode.palette().ground,
                text_color: s.mode.palette().text,
            })
            .default_font(theme::UI)
            .font(theme::INTER)
            .font(theme::MONO)
            .run()?;
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        iced::application(Lock::new, update, view)
            .title("Lock")
            .theme(|s: &Lock| theme::iced_theme(s.mode))
            .font(theme::INTER)
            .font(theme::MONO)
            .default_font(theme::UI)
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
    phase: Phase,
    /// The field's sideways offset in sheet pixels, and the swings it still has to make.
    shake: Spring,
    swings: Vec<f32>,
    readout: Readout,
}

/// The four rows under the clock.
#[derive(Clone, Debug)]
struct Readout {
    system: String,
    model: String,
    next: String,
    power: String,
}

fn readout() -> Readout {
    let (model, local) = trip::models::model_label();
    let model = format!("{} · {}", model.to_uppercase(), if local { "LOCAL" } else { "CLOUD" });
    let power = match trip::sysx::battery() {
        Some((pct, charging, hours)) => {
            let rest = match (charging, hours) {
                (true, _) => " · CHARGING".to_string(),
                (false, Some(h)) => format!(" · {}H {:02}M", h as u32, ((h.fract()) * 60.0) as u32),
                _ => String::new(),
            };
            format!("BAT {pct}{rest}")
        }
        None => "MAINS".into(),
    };
    // No calendar is connected yet, so there is never a next event to show.
    Readout { system: "NOMINAL · 0 ERRORS".into(), model, next: "NOTHING SCHEDULED".into(), power }
}

#[cfg_attr(target_os = "linux", iced_sessionlock::to_session_message)]
#[derive(Debug, Clone)]
enum Msg {
    Tick,
    Frame(Instant),
    Key(keyboard::Event),
    Submit,
    Checked(bool),
    Run(&'static str),
    Shot(iced::window::Screenshot),
}

impl Lock {
    fn new() -> (Self, Task<Msg>) {
        let mut clock = Clock::new();
        let now = clock.now();
        let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "trip".into());
        let lock = Lock {
            mode: Mode::load(),
            clock,
            now,
            user,
            password: String::new(),
            phase: Phase::Typing,
            shake: Spring::new(0.0),
            swings: Vec::new(),
            readout: readout(),
        };
        (lock, crate::shot::take(Msg::Shot))
    }
}

fn update(s: &mut Lock, m: Msg) -> Task<Msg> {
    match m {
        Msg::Tick => {
            s.now = s.clock.now();
            s.readout = readout();
        }
        Msg::Frame(now) => {
            s.shake.tick(now);
            if let Some(&next) = s.swings.first()
                && (s.shake.value - s.shake.target()).abs() < 3.0
            {
                s.swings.remove(0);
                s.shake.to(next);
            }
        }
        Msg::Key(keyboard::Event::KeyPressed { key, text, .. }) if s.phase != Phase::Checking => {
            use keyboard::key::Named;
            match key.as_ref() {
                keyboard::Key::Named(Named::Enter) => return update(s, Msg::Submit),
                keyboard::Key::Named(Named::Backspace) => {
                    s.password.pop();
                    s.phase = Phase::Typing;
                }
                keyboard::Key::Named(Named::Escape) => {
                    s.password.clear();
                    s.phase = Phase::Typing;
                }
                _ => {
                    if let Some(t) = text {
                        let t: String = t.chars().filter(|c| !c.is_control()).collect();
                        if !t.is_empty() {
                            s.password.push_str(&t);
                            s.phase = Phase::Typing;
                        }
                    }
                }
            }
        }
        Msg::Key(_) => {}
        Msg::Submit => {
            if s.password.is_empty() || s.phase == Phase::Checking {
                return Task::none();
            }
            s.phase = Phase::Checking;
            let (user, pw) = (s.user.clone(), s.password.clone());
            return Task::perform(async move { check(&user, &pw) }, Msg::Checked);
        }
        Msg::Checked(true) => {
            s.password.clear();
            #[cfg(target_os = "linux")]
            return Task::done(Msg::UnLock);
            #[cfg(not(target_os = "linux"))]
            return iced::exit();
        }
        Msg::Checked(false) => {
            s.password.clear();
            s.phase = Phase::Wrong;
            // Left, right, left, right, settling: each swing starts when the last one is nearly there.
            s.shake.to(-26.0);
            s.swings = vec![20.0, -12.0, 6.0, 0.0];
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
    if s.shake.moving() || !s.swings.is_empty() {
        subs.push(iced::time::every(Duration::from_millis(16)).map(Msg::Frame));
    }
    Subscription::batch(subs)
}

// ---- drawing ----------------------------------------------------------------------------

fn hex(c: Color) -> String {
    let [r, g, b, _] = c.into_rgba8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The mark: the ring in the text colour and the spark in green. (The mock's dotted line on the
/// ring is left out; it is a construction detail too fine to read.)
fn mark(p: &Palette) -> svg::Handle {
    svg::Handle::from_memory(
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="27 12 146 175"><path d="M58.32 70.84 A60 60 0 1 0 141.68 70.84" fill="none" stroke="{}" stroke-width="22"/><path d="M100 14 106.11 43.89 136 50 106.11 56.11 100 86 93.89 56.11 64 50 93.89 43.89Z" fill="{}"/></svg>"#,
            hex(p.text),
            hex(p.spark)
        )
        .into_bytes(),
    )
}

/// The grid and the dashed construction frame.
struct Backdrop {
    p: &'static Palette,
    k: f32,
    ox: f32,
    oy: f32,
}

impl<M> canvas::Program<M> for Backdrop {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut f = canvas::Frame::new(renderer, bounds.size());
        let step = 40.0 * self.k;
        let grid = canvas::Stroke::default().with_color(self.p.grid).with_width(1.0);
        let mut x = self.ox.rem_euclid(step);
        while x < bounds.width {
            f.stroke(&canvas::Path::line(Point::new(x, 0.0), Point::new(x, bounds.height)), grid);
            x += step;
        }
        let mut y = self.oy.rem_euclid(step);
        while y < bounds.height {
            f.stroke(&canvas::Path::line(Point::new(0.0, y), Point::new(bounds.width, y)), grid);
            y += step;
        }
        let k = self.k;
        let frame = canvas::Path::rectangle(
            Point::new(self.ox + 60.0 * k, self.oy + 50.0 * k),
            Size::new(660.0 * k, 784.0 * k),
        );
        let dashed = canvas::Stroke {
            line_dash: canvas::LineDash { segments: &[4.0, 3.0], offset: 0 },
            ..canvas::Stroke::default().with_color(self.p.line_strong).with_width(1.0)
        };
        f.stroke(&frame, dashed);
        vec![f.into_geometry()]
    }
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

fn sheet<'a>(s: &'a Lock, p: &'static Palette, size: Size) -> El<'a, Msg> {
    let k = (size.width / W).min(size.height / H);
    let (ox, oy) = ((size.width - W * k) / 2.0, (size.height - H * k) / 2.0);
    let at = |x: f32, y: f32, e: El<'a, Msg>| -> El<'a, Msg> {
        container(e).padding(Padding { left: ox + x * k, top: oy + y * k, right: 0.0, bottom: 0.0 }).into()
    };
    let small = |t: &str, size: f32, c: Color| -> El<'a, Msg> {
        text(t.to_string()).font(LABEL).size(size * k).color(c).into()
    };

    let backdrop = canvas(Backdrop { p, k, ox, oy }).width(Length::Fill).height(Length::Fill);
    let logo = svg(mark(p)).width(620.0 * k).height(744.0 * k);

    let date = format!(
        "{} {:02} {} {}",
        WEEKDAYS[s.now.weekday as usize % 7],
        s.now.day,
        MONTHS[(s.now.month as usize + 11) % 12],
        s.now.year
    )
    .to_uppercase();
    let clock = text(format!("{:02}:{:02}", s.now.hour, s.now.min))
        .font(iced::Font { weight: iced::font::Weight::Light, ..UI })
        .size(176.0 * k)
        .color(p.text);

    let row_of = |label: &str, value: El<'a, Msg>, first: bool| -> El<'a, Msg> {
        let line = |c| container(Space::new().width(Length::Fill).height(1)).style(move |_| kit_fill(c));
        let r = iced::widget::row![
            container(small(label, 12.0, p.dim)).width(140.0 * k),
            container(value).width(Length::Fill)
        ]
        .align_y(Alignment::Center)
        .padding(Padding::from([10.0 * k, 0.0]));
        let mut col = iced::widget::column![];
        if first {
            col = col.push(line(p.line));
        }
        col.push(r).push(line(p.line)).into()
    };
    let system = iced::widget::row![
        kit::led(p.spark, 7.0 * k),
        Space::new().width(8.0 * k),
        small(&s.readout.system, 12.0, p.text)
    ]
    .align_y(Alignment::Center);
    let readout = container(iced::widget::column![
        row_of("SYSTEM", system.into(), true),
        row_of("MODEL", small(&s.readout.model, 12.0, p.text), false),
        row_of("NEXT", small(&s.readout.next, 12.0, p.text), false),
        row_of("POWER", small(&s.readout.power, 12.0, p.text), false),
    ])
    .width(520.0 * k);

    // The password field: dots, and the orange arrow key.
    let dots: String = "•".repeat(s.password.chars().count());
    let shown: El<'a, Msg> = if s.password.is_empty() {
        text("PASSWORD").font(LABEL).size(14.0 * k).color(p.dim).into()
    } else {
        text(dots).font(LABEL).size(14.0 * k).color(p.text).into()
    };
    let arrow = button(container(text("→").font(LABEL_BOLD).size(18.0 * k).color(p.on_signal)).center(Length::Fill))
        .width(52.0 * k)
        .height(Length::Fill)
        .padding(0)
        .style(move |_, _| button::Style {
            background: Some(Background::Color(p.signal)),
            text_color: p.on_signal,
            border: Border { color: p.text, width: 0.0, radius: 0.0.into() },
            ..Default::default()
        })
        .on_press(Msg::Submit);
    let field = container(
        iced::widget::row![
            container(shown).padding(Padding::from([0.0, 16.0 * k])).center_y(Length::Fill).width(Length::Fill),
            container(Space::new().width(1).height(Length::Fill)).style(move |_| kit_fill(p.text)),
            arrow,
        ]
        .height(Length::Fill),
    )
    .width(520.0 * k)
    .height(52.0 * k)
    .style(move |_| container::Style {
        background: Some(Background::Color(p.inset)),
        border: Border { color: p.text, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    let hint = match s.phase {
        Phase::Wrong => text("WRONG PASSWORD").font(LABEL_BOLD).size(11.0 * k).color(p.signal),
        Phase::Checking => text("CHECKING…").font(LABEL).size(11.0 * k).color(p.muted),
        Phase::Typing => {
            text("OR FINGERPRINT · OR SAY \"UNLOCK\" (VOICE MATCH OFF)").font(LABEL).size(11.0 * k).color(p.dim)
        }
    };
    // The field shakes; the label and hint stay put.
    let shake = s.shake.value;

    let keys = iced::widget::row![
        kit::key("SLEEP", Key::Ghost, Some(Msg::Run("loginctl suspend || doas -n /usr/sbin/zzz")), p),
        kit::key("RESTART", Key::Ghost, Some(Msg::Run("doas -n /sbin/reboot")), p),
        kit::key("OFF", Key::Ghost, Some(Msg::Run("doas -n /sbin/poweroff")), p),
    ];

    stack![
        backdrop,
        at(80.0, 70.0, logo.into()),
        at(60.0, 28.0, small("FIG. 01 — POWER, WITH INTELLIGENCE INSIDE", 10.5, p.muted)),
        at(60.0, 842.0, small("R60 · STROKE 22 · GAP 44° · SPARK 4PT", 10.5, p.muted)),
        at(800.0, 120.0, small(&date, 12.0, p.muted)),
        at(800.0, 142.0, clock.into()),
        at(800.0, 380.0, readout.into()),
        at(800.0, 610.0, small(&format!("USER 01 / {}", s.user.to_uppercase()), 11.0, p.dim)),
        at(800.0 + shake, 634.0, field.into()),
        at(800.0, 696.0, hint.into()),
        at(800.0, 826.0, keys.into()),
    ]
    .into()
}

fn kit_fill(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(c)), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_builds_the_password_and_a_wrong_one_shakes() {
        let (mut s, _) = Lock::new();
        let press = |c: &str| keyboard::Event::KeyPressed {
            key: keyboard::Key::Character(c.into()),
            modified_key: keyboard::Key::Character(c.into()),
            physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::default(),
            text: Some(c.into()),
            repeat: false,
        };
        let _ = update(&mut s, Msg::Key(press("a")));
        let _ = update(&mut s, Msg::Key(press("b")));
        assert_eq!(s.password, "ab");
        let _ = update(&mut s, Msg::Checked(false));
        assert!(s.phase == Phase::Wrong && s.password.is_empty());
        assert!(s.shake.moving() && !s.swings.is_empty());
    }

    #[test]
    fn the_readout_has_four_rows_of_text() {
        let r = readout();
        assert!(r.model.contains('·') && !r.power.is_empty() && !r.next.is_empty());
    }
}
