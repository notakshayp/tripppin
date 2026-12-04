//! 12 Battery: charge, time left and the power profile.

use super::ui::{self, work};
use crate::kit::{self, El};
use crate::theme::Palette;
use iced::widget::row;
use iced::{Alignment, Task};
use trip::sysx;

const PROFILES: [(&str, &str); 3] =
    [("performance", "Performance"), ("balanced", "Balanced"), ("power-saver", "Saver")];

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub battery: Option<(u8, bool, Option<f32>)>,
    pub profile: Option<String>,
}

#[derive(Default)]
pub struct State {
    data: Data,
    loaded: bool,
    msg: String,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Loaded(Data),
    Profile(usize),
    Done(String),
}

/// 3.4 hours as "3 H 24 MIN".
pub fn hours_words(h: f32) -> String {
    let mins = (h * 60.0).round() as u32;
    if mins >= 60 { format!("{} h {} min", mins / 60, mins % 60) } else { format!("{mins} min") }
}

pub fn open() -> Task<Msg> {
    work(|| Data { battery: sysx::battery(), profile: sysx::power_profile() }).map(Msg::Loaded)
}

pub fn update(s: &mut State, m: Msg) -> Task<Msg> {
    match m {
        Msg::Loaded(d) => {
            s.data = d;
            s.loaded = true;
            Task::none()
        }
        Msg::Profile(i) => {
            let id = PROFILES[i].0;
            s.data.profile = Some(id.into());
            work(move || if sysx::set_power_profile(id) { String::new() } else { "couldn't change the profile".into() })
                .map(Msg::Done)
        }
        Msg::Done(t) => {
            s.msg = t;
            Task::none()
        }
    }
}

pub fn view<'a>(s: &'a State, p: &'static Palette) -> El<'a, Msg> {
    let charge: El<'_, Msg> = match s.data.battery {
        Some((pct, charging, _)) => {
            let lit = if pct < 20 && !charging { p.signal } else { p.spark };
            row![
                iced::widget::container(kit::cells(20, (usize::from(pct) * 20 + 50) / 100, lit, p))
                    .width(iced::Length::Fill)
                    .max_width(360),
                ui::value(format!("{pct}%{}", if charging { " · charging" } else { "" }), p),
            ]
            .spacing(16)
            .align_y(Alignment::Center)
            .into()
        }
        None => ui::muted(if s.loaded { "no battery in this machine" } else { "reading..." }, p),
    };
    let left = match s.data.battery {
        Some((_, true, _)) => "plugged in".to_string(),
        Some((_, false, Some(h))) => hours_words(h),
        Some(_) => "working it out".to_string(),
        None => "–".to_string(),
    };
    let profile: El<'_, Msg> = match &s.data.profile {
        Some(cur) => {
            let i = PROFILES.iter().position(|(id, _)| id == cur).unwrap_or(1);
            kit::segmented(&PROFILES.map(|x| x.1), i, Msg::Profile, p)
        }
        None => ui::muted(if s.loaded { "not available on this machine" } else { "reading..." }, p),
    };
    ui::page(
        &s.msg,
        vec![
            ui::spec("Charge", charge, p),
            ui::spec("Time left", ui::value(left, p), p),
            ui::spec("Power profile", profile, p),
        ],
        p,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_in_words() {
        assert_eq!(hours_words(3.4), "3 h 24 min");
        assert_eq!(hours_words(0.5), "30 min");
    }
}
