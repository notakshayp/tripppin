//! Draws a widget's ui tree with the desktop's kit in the current theme. Pure view code: the
//! tree and its data go in, elements that send `W` come out.

use super::chart;
use crate::kit::{self, El, Key};
use crate::theme::Caps;
use crate::theme::{Palette, T_BODY, T_SMALL, label_font, ui, ui_bold};
use iced::widget::{Space, canvas, column, container, row, text, text_input};
use iced::{Alignment, Background, Color, Length};
use serde_json::Value;
use trip::widgetspec::{Action, Align, Body, Node, Scope, Size, Tmpl, Tone, num, nums, show};

/// The shipped tiles have a quiet heading and a small, distinct colour cue. Custom
/// widgets supply their own headings in their UI tree.
pub fn builtin_heading<'a, M: 'a>(
    id: &str,
    title: &str,
    data: &serde_json::Map<String, Value>,
    content: El<'a, M>,
    p: &'static Palette,
) -> El<'a, M> {
    use crate::kit::Icon;
    let light = p.panel.r > 0.5;
    let (icon, color) = match id {
        "clock" => (Icon::History, p.signal),
        "weather" => (Icon::Spark, if light { Color::from_rgb8(151, 82, 25) } else { Color::from_rgb8(255, 187, 112) }),
        "system" => {
            (Icon::Display, if light { Color::from_rgb8(77, 87, 151) } else { Color::from_rgb8(166, 182, 255) })
        }
        "trippers" => (Icon::Trippers, p.signal),
        _ => return content,
    };
    if id == "clock" {
        return content;
    }
    let mark = if id == "weather" || id == "system" {
        let svg = if id == "system" { ACTIVITY } else { GLOBE };
        iced::widget::svg(iced::widget::svg::Handle::from_memory(svg.as_bytes()))
            .width(18)
            .height(18)
            .style(move |_, _| iced::widget::svg::Style { color: Some(color) })
            .into()
    } else {
        kit::icon(icon, 18.0, color)
    };
    let content = if id == "weather" {
        let condition =
            data.get("w").and_then(|v| v.pointer("/current_condition/0/weatherDesc/0/value")).and_then(Value::as_str);
        if let Some(condition) = condition {
            row![
                container(content).width(Length::FillPortion(3)),
                container(weather_art(condition, p.text)).width(Length::FillPortion(1))
            ]
            .align_y(Alignment::Center)
            .spacing(8)
            .into()
        } else {
            content
        }
    } else {
        content
    };
    let heading = if id == "weather" {
        data.get("w")
            .and_then(|v| v.pointer("/nearest_area/0/areaName/0/value"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(title)
    } else if id == "system" {
        "CPU"
    } else {
        title
    };
    column![
        row![mark, text(kit::ellipsize(heading, 32)).font(ui_bold()).size(14).color(p.muted)]
            .spacing(8)
            .align_y(Alignment::Center),
        content
    ]
    .spacing(10)
    .width(Length::Fill)
    .into()
}

const ACTIVITY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M2 12h5l3-8 4 16 3-8h5"/></svg>"#;
const GLOBE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7"><circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/></svg>"#;

/// Draw the reported conditions using the same stroke as the desktop icons.
fn weather_art<'a, M: 'a>(condition: &str, color: Color) -> El<'a, M> {
    let c = condition.to_ascii_lowercase();
    const CLEAR: &str = r#"<circle cx="24" cy="24" r="9"/><path d="M24 5v5m0 28v5M5 24h5m28 0h5M10 10l4 4m20 20 4 4M38 10l-4 4M14 34l-4 4"/>"#;
    const CLOUD: &str = r#"<path d="M13 35a7 7 0 0 1-1-14 11 11 0 0 1 21 2 6 6 0 0 1 1 12Z"/>"#;
    const PART: &str = r#"<path d="M23 16a7 7 0 1 1 10 7M30 5v4m10 0-3 4m7 6h-4M18 8l3 4"/>"#;
    const RAIN: &str = r#"<path d="m17 38-2 5m11-5-2 5m11-5-2 5"/>"#;
    const SNOW: &str = r#"<path d="M16 40h.1m9 3h.1m9-3h.1" stroke-width="3"/>"#;
    const FOG: &str = r#"<path d="M13 39h22m-18 5h14"/>"#;
    let art = if c.contains("thunder") {
        format!(r#"{CLOUD}<path d="m25 34-5 7h5l-2 6 8-10h-6l3-3"/>"#)
    } else if c.contains("snow") || c.contains("sleet") || c.contains("ice") {
        format!("{CLOUD}{SNOW}")
    } else if c.contains("rain") || c.contains("drizzle") || c.contains("shower") {
        format!("{CLOUD}{RAIN}")
    } else if c.contains("fog") || c.contains("mist") || c.contains("haze") {
        format!("{CLOUD}{FOG}")
    } else if c.contains("partly") || c.contains("sunny") && c.contains("cloud") {
        format!("{PART}{CLOUD}")
    } else if c.contains("cloud") || c.contains("overcast") {
        CLOUD.into()
    } else if c.contains("sun") || c.contains("clear") {
        CLEAR.into()
    } else {
        return Space::new().into();
    };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">{art}</svg>"#
    );
    iced::widget::svg(iced::widget::svg::Handle::from_memory(svg.into_bytes()))
        .width(52)
        .height(52)
        .style(move |_, _| iced::widget::svg::Style { color: Some(color) })
        .into()
}

/// An action with its bindings resolved (what the host runs).
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Refresh(Option<String>),
    Run { command: String, refresh: Option<String> },
    Open(String),
    SetState(String, Value),
}

/// What a widget's elements send.
#[derive(Clone, Debug)]
pub enum W {
    Do(Do),
    /// A bound input changed.
    Set(String, String),
}

pub fn resolve(a: &Action, sc: &Scope) -> Do {
    match a {
        Action::Refresh(s) => Do::Refresh(s.clone()),
        Action::Run { command, refresh } => Do::Run { command: command.clone(), refresh: refresh.clone() },
        Action::Open(t) => Do::Open(t.text(sc)),
        Action::SetState { key, value } => Do::SetState(key.clone(), value.eval(sc)),
    }
}

fn tone_color(t: Tone, p: &Palette) -> Color {
    match t {
        Tone::Text => p.text,
        Tone::Muted => p.muted,
        Tone::Dim => p.dim,
        Tone::Signal => p.signal,
        Tone::Warn => p.warning,
        Tone::Ok => p.spark,
        Tone::Bad => p.danger,
    }
}

fn tone_of(t: &Tmpl, sc: &Scope) -> Tone {
    Tone::parse(&t.text(sc)).unwrap_or(Tone::Text)
}

fn px(s: Size) -> f32 {
    match s {
        Size::Small => T_SMALL,
        Size::Body => T_BODY,
        Size::Big => 30.0,
        Size::Huge => 60.0,
    }
}

fn fill(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(c)), ..Default::default() }
}

/// The element for one node.
pub fn node<'a>(n: &Node, sc: &Scope, p: &'static Palette) -> El<'a, W> {
    body(n, sc, p)
}

fn child<'a>(n: &Node, sc: &Scope, p: &'static Palette, horizontal: bool) -> El<'a, W> {
    let el = node(n, sc, p);
    if n.grow == 0 {
        return el;
    }
    let c = container(el);
    if horizontal { c.width(Length::FillPortion(n.grow)).into() } else { c.height(Length::FillPortion(n.grow)).into() }
}

fn align(a: Align) -> Alignment {
    match a {
        Align::Start => Alignment::Start,
        Align::Center => Alignment::Center,
        Align::End => Alignment::End,
    }
}

fn body<'a>(n: &Node, sc: &Scope, p: &'static Palette) -> El<'a, W> {
    match &n.body {
        Body::Col(s) => {
            let kids = s.children.iter().map(|c| child(c, sc, p, false));
            column(kids).spacing(f32::from(s.gap)).align_x(align(s.align)).width(Length::Fill).into()
        }
        Body::Row(s) => {
            let kids = s.children.iter().map(|c| child(c, sc, p, true));
            row(kids).spacing(f32::from(s.gap)).align_y(align(s.align)).width(Length::Fill).into()
        }
        Body::Label { text: t, size, tone, mono } => {
            let c = tone_color(tone_of(tone, sc), p);
            let value = t.text(sc);
            // A time readout can use the width of its own tile without changing other metrics.
            if matches!(size, Size::Huge)
                && let Some(face) = kit::readout(&value, c, p.signal)
            {
                return iced::widget::svg(face)
                    .content_fit(iced::ContentFit::Contain)
                    .width(Length::Fill)
                    .height(92)
                    .into();
            }
            let face = if *mono { crate::theme::code_font() } else { ui() };
            let big = matches!(size, Size::Big | Size::Huge);
            text(if *mono { value.caps() } else { value })
                .font(if big && !*mono { ui_bold() } else { face })
                .size(px(*size))
                .color(c)
                .into()
        }
        Body::Metric { label, value, unit, tone } => {
            let c = tone_color(tone_of(tone, sc), p);
            let mut v =
                row![text(value.text(sc)).font(ui_bold()).size(34.0).color(c)].align_y(Alignment::End).spacing(6);
            if let Some(u) = unit {
                v = v.push(text(crate::theme::shown(u.text(sc))).font(label_font()).size(T_SMALL).color(p.muted));
            }
            column![text(label.text(sc)).font(ui()).size(T_SMALL).color(p.muted), v].spacing(7).into()
        }
        Body::Badge { text: t, tone } => {
            let c = tone_color(tone_of(tone, sc), p);
            text(t.text(sc)).font(ui_bold()).size(12.0).color(c).into()
        }
        Body::Bar { label, value, max, warn, bad } => {
            let v = num(&value.eval(sc)).unwrap_or(0.0);
            let frac = (v / max).clamp(0.0, 1.0);
            let c = if frac >= *bad {
                p.danger
            } else if frac >= *warn {
                p.warning
            } else {
                p.spark
            };
            let bar = bar_of(frac, c, p);
            match label {
                None => bar,
                Some(l) => column![
                    row![
                        kit::label(l.text(sc), p),
                        Space::new().width(Length::Fill),
                        kit::mono(format!("{:.0}%", frac * 100.0), 12.0, p.text)
                    ],
                    bar
                ]
                .spacing(6)
                .into(),
            }
        }
        Body::Cells { value, max, count } => {
            let v = num(&value.eval(sc)).unwrap_or(0.0);
            let filled = ((v / max).clamp(0.0, 1.0) * *count as f64).round() as usize;
            kit::cells(*count, filled, p.signal, p)
        }
        Body::Spark { values, height, max } => spark(&nums(&values.eval(sc)), f32::from(*height), *max, p),
        Body::LineChart { values, height, unit } => {
            let program = chart::Line {
                vals: nums(&values.eval(sc)),
                unit: unit.as_ref().map(|u| u.text(sc)).unwrap_or_default(),
                p,
            };
            canvas(program).width(Length::Fill).height(f32::from(*height)).into()
        }
        Body::List { items, template, max } => {
            let v = items.eval(sc);
            let arr: Vec<Value> = match v {
                Value::Array(a) => a,
                Value::Null => Vec::new(),
                other => vec![other],
            };
            let rows = arr.iter().take(*max).enumerate().map(|(i, it)| {
                let inner = Scope { data: sc.data, state: sc.state, item: Some((it, i)) };
                node(template, &inner, p)
            });
            column(rows).spacing(6).width(Length::Fill).into()
        }
        Body::Button { text: t, on_press } => kit::key(t.text(sc), Key::Ghost, Some(W::Do(resolve(on_press, sc))), p),
        Body::Input { bind, placeholder, on_submit } => {
            let cur = sc.state.get(bind).map(show).unwrap_or_default();
            let key = bind.clone();
            let mut i = text_input(placeholder.as_deref().unwrap_or(""), &cur)
                .font(ui())
                .size(T_BODY)
                .padding(8)
                .on_input(move |s| W::Set(key.clone(), s))
                .style(move |_, status| kit::field_style(p, status));
            if let Some(a) = on_submit {
                i = i.on_submit(W::Do(resolve(a, sc)));
            }
            i.into()
        }
        Body::Select { bind, options, .. } => {
            let cur = sc.state.get(bind).map(show).unwrap_or_default();
            let mut r = row![].spacing(0);
            for o in options {
                let msg = W::Set(bind.clone(), o.clone());
                r = r.push(kit::key(o, if *o == cur { Key::Solid } else { Key::Ghost }, Some(msg), p));
            }
            r.wrap().into()
        }
    }
}

fn bar_of<'a>(frac: f64, c: Color, p: &'static Palette) -> El<'a, W> {
    let n = (frac * 1000.0).round() as u16;
    let mut r = row![].height(8);
    if n > 0 {
        r = r.push(container(Space::new()).width(Length::FillPortion(n)).height(8).style(move |_| fill(c)));
    }
    if n < 1000 {
        r = r.push(Space::new().width(Length::FillPortion(1000 - n)));
    }
    container(r).width(Length::Fill).style(move |_| fill(p.line)).into()
}

fn spark<'a>(vals: &[f64], height: f32, max: Option<f64>, p: &'static Palette) -> El<'a, W> {
    let hi = max.unwrap_or_else(|| vals.iter().cloned().fold(0.0, f64::max)).max(1e-9);
    let lo = if max.is_some() { 0.0 } else { vals.iter().cloned().fold(f64::MAX, f64::min).min(0.0) };
    let mut r = row![].spacing(2).height(height).align_y(Alignment::End);
    for v in vals.iter().take(60) {
        let h = (((v - lo) / (hi - lo)).clamp(0.02, 1.0) * 1000.0) as u16;
        r = r.push(
            column![
                Space::new().height(Length::FillPortion(1000 - h.min(999))),
                container(Space::new())
                    .height(Length::FillPortion(h))
                    .width(Length::Fill)
                    .style(move |_| container::Style { border: iced::border::rounded(2), ..fill(p.spark) })
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        );
    }
    r.width(Length::Fill).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use trip::widgetspec::Declarative;

    #[test]
    fn a_whole_tree_builds_and_actions_resolve_with_the_item() {
        let ui = json!({"type": "col", "children": [
            {"type": "metric", "label": "X", "value": "$a.v", "unit": "%"},
            {"type": "bar", "value": "$a.v", "label": "load"},
            {"type": "cells", "value": "$a.v"},
            {"type": "spark", "values": "$a.xs"},
            {"type": "line_chart", "values": "$a.xs"},
            {"type": "list", "items": "$a.xs", "template": {"type": "button", "text": "$item", "on_press": {"do": "open", "target": "https://x.com/$item"}}},
            {"type": "input", "bind": "q", "on_submit": "refresh"},
            {"type": "select", "bind": "q", "options": ["a", "b"]},
            {"type": "badge", "text": "ok", "tone": "ok"}]});
        let d = Declarative::parse(
            Some(&json!([{"name": "a", "cmd": "echo 1"}])),
            Some(&json!({"q": "a"})),
            Some(&ui),
            &Default::default(),
        )
        .unwrap();
        let data = json!({"a": {"v": 42, "xs": [1, 2, 3]}});
        let sc = Scope { data: data.as_object().unwrap(), state: &d.state, item: None };
        let _ = node(&d.ui, &sc, &crate::theme::DARK);
        let item = json!(7);
        let sc2 = Scope { item: Some((&item, 0)), ..sc };
        let a = trip::widgetspec::Action::Open(Tmpl::parse("https://x.com/$item"));
        assert_eq!(resolve(&a, &sc2), Do::Open("https://x.com/7".into()));
    }
}
