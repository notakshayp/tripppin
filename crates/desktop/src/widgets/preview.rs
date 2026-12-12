//! `tripppin-desktop widget-preview`: draws one widget card with the data `trip check` read, the
//! same way the host draws it, and saves it as a PNG (`--shot`). No widget host needs to run.

use super::chart;
use super::render;
use crate::kit::{self, El};
use crate::shot;
use crate::theme::{self, Palette, ui};
use iced::widget::{canvas, column, container, text};
use iced::{Background, Border, Length, Task};
use serde_json::{Map, Value};
use trip::webwidget::{Kind, WebWidget};
use trip::widgetspec::{self, Canvas, Node, Scope};

/// What the card shows.
enum Content {
    Tree(Node),
    Canvas(Canvas),
    Bad(String),
}

struct Preview {
    title: String,
    /// The card's size in logical pixels; a tiling compositor may give the window more.
    card: (f32, f32),
    data: Map<String, Value>,
    state: Map<String, Value>,
    content: Content,
    p: &'static Palette,
}

#[derive(Clone, Debug)]
enum Msg {
    Shot(iced::window::Screenshot),
    Nothing,
}

fn content_of(w: &WebWidget, out: Option<&Value>) -> Result<(Content, Map<String, Value>), String> {
    let (sources, state) = widgetspec::parse_data(w.sources.as_ref(), w.state.as_ref(), &w.permissions)?;
    let tree = |v: &Value| widgetspec::parse_tree(v, &sources, &state, &w.permissions).map(Content::Tree);
    let c = match (w.kind, out) {
        (Kind::Script, Some(o)) => match o.get("canvas") {
            Some(c) => widgetspec::parse_canvas(c).map(Content::Canvas)?,
            None => tree(o)?,
        },
        (Kind::Declarative, _) => tree(w.ui.as_ref().ok_or("the widget has no \"ui\"")?)?,
        _ => return Err("nothing to draw".into()),
    };
    Ok((c, state))
}

pub fn run(file: &std::path::Path) -> anyhow::Result<()> {
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(file)?)?;
    let w: WebWidget = serde_json::from_value(raw["widget"].clone())?;
    let data = raw["data"].as_object().cloned().unwrap_or_default();
    let (content, state) = match content_of(&w, raw.get("out").filter(|v| !v.is_null())) {
        Ok(x) => x,
        Err(e) => (Content::Bad(e), Map::new()),
    };
    let mode = theme::Mode::load();
    let p = mode.palette_for(theme::load_signal());
    let size = shot::size((w.w as f32 * 40.0, w.h as f32 * 40.0));
    let pv = std::cell::RefCell::new(Some(Preview { title: w.title.clone(), card: size, data, state, content, p }));
    iced::application(move || (pv.borrow_mut().take().expect("booted once"), shot::take(Msg::Shot)), update, view)
        .theme(move |_: &Preview| theme::iced_theme_for(mode, theme::load_signal()))
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(theme::MONO_REGULAR)
        .font(theme::MONO_MEDIUM)
        .font(theme::MONO_BOLD)
        .font(theme::MONO_EXTRABOLD)
        .default_font(theme::ui())
        .window_size(size)
        .run()?;
    Ok(())
}

fn update(v: &mut Preview, m: Msg) -> Task<Msg> {
    match m {
        Msg::Shot(s) => {
            let k = s.scale_factor;
            let (cw, ch) = ((v.card.0 * k) as u32, (v.card.1 * k) as u32);
            let rect = iced::Rectangle { x: 0, y: 0, width: cw.min(s.size.width), height: ch.min(s.size.height) };
            shot::save(s.crop(rect).unwrap_or(s))
        }
        Msg::Nothing => Task::none(),
    }
}

fn view(v: &Preview) -> El<'_, Msg> {
    let p = v.p;
    let sc = Scope { data: &v.data, state: &v.state, item: None };
    let content: El<'_, Msg> = match &v.content {
        Content::Bad(e) => text(format!("This widget cannot run: {e}")).font(ui()).size(12.0).color(chart::BAD).into(),
        Content::Tree(n) => render::node(n, &sc, p).map(|_| Msg::Nothing),
        Content::Canvas(c) => El::from(canvas(chart::Script { canvas: c, p }).width(Length::Fill).height(Length::Fill))
            .map(|_| Msg::Nothing),
    };
    let body = column![kit::label(&v.title, p), content].spacing(12);
    container(body)
        .padding(16)
        .width(v.card.0)
        .height(v.card.1)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.panel)),
            border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .into()
}
