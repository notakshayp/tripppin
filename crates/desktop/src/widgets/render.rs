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
    let el = body(n, sc, p);
    if n.grow == 0 {
        return el;
    }
    container(el).width(Length::FillPortion(n.grow)).height(Length::FillPortion(n.grow)).into()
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
            let kids = s.children.iter().map(|c| node(c, sc, p));
            column(kids).spacing(f32::from(s.gap)).align_x(align(s.align)).width(Length::Fill).into()
        }
        Body::Row(s) => {
            let kids = s.children.iter().map(|c| node(c, sc, p));
            row(kids).spacing(f32::from(s.gap)).align_y(align(s.align)).width(Length::Fill).into()
        }
        Body::Label { text: t, size, tone, mono } => {
            let c = tone_color(tone_of(tone, sc), p);
            let value = t.text(sc);
            // A time readout can use the width of its own tile without changing other metrics.
            if matches!(size, Size::Huge)
                && value.len() == 5
                && value.as_bytes()[2] == b':'
                && value.bytes().enumerate().all(|(i, b)| i == 2 || b.is_ascii_digit())
            {
                return iced::widget::responsive(move |bounds| {
                    let size = (bounds.width / 3.25).min(bounds.height / 1.25).clamp(24., 120.);
                    text(value.clone()).font(ui_bold()).size(size).color(c).into()
                })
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
        Body::Spark { values, height } => spark(&nums(&values.eval(sc)), f32::from(*height), p),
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
                .style(move |_, st| text_input::Style {
                    background: Background::Color(p.inset),
                    border: iced::Border {
                        color: if matches!(st, text_input::Status::Focused { .. }) { p.signal } else { p.line_strong },
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    icon: p.muted,
                    placeholder: p.dim,
                    value: p.text,
                    selection: Color { a: 0.24, ..p.signal },
                });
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
            r.into()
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

fn spark<'a>(vals: &[f64], height: f32, p: &'static Palette) -> El<'a, W> {
    let hi = vals.iter().cloned().fold(0.0, f64::max).max(1e-9);
    let lo = vals.iter().cloned().fold(f64::MAX, f64::min).min(0.0);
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
