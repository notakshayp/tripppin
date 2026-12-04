//! The model list shared by Settings (AI and models, Cloud) and Ask (the model key): a search
//! field over a scrollable list of a provider's models, each with its context and price and a
//! USE key. The windows own the state; this only draws it and loads the lists.

use crate::kit::{self, El, Icon, Key};
use crate::theme::{self, Palette};
use iced::widget::{column, container, row, scrollable, text, text_input};
use iced::{Alignment, Background, Border, Color, Length, Padding, Task};
use trip::providers::{self, RemoteModel};

/// Rows drawn at once; a longer list says how many more a search would show.
const SHOWN: usize = 60;

/// The search field's id, for focusing it when a popover opens.
pub const SEARCH_ID: &str = "model-search";

/// Runs `f` on its own thread and delivers its result as a message, so the window never waits.
pub fn work<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    Task::future(async move { rx.await.ok() }).then(|v| match v {
        Some(v) => Task::done(v),
        None => Task::none(),
    })
}

/// A provider the person has connected, as the model list offers it.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub label: String,
    /// The endpoint's address.
    pub url: String,
}

/// The connected providers (a saved key, or the one in use), the one in use first.
pub fn sources() -> Vec<Source> {
    let current = trip::model::endpoint().map(|e| e.url);
    let mut urls: Vec<String> = current.into_iter().collect();
    for s in providers::saved() {
        if !urls.contains(&s.url) {
            urls.push(s.url);
        }
    }
    urls.into_iter()
        .map(|url| {
            let p = providers::for_url(&url);
            let label = if p.id == "own" {
                url.split("://").nth(1).unwrap_or(&url).split('/').next().unwrap_or(&url).to_string()
            } else {
                p.name.split(" (").next().unwrap_or(p.name).to_string()
            };
            Source { label, url }
        })
        .collect()
}

/// What a provider offers, from the cache when it is recent (`fresh` asks again). The key comes
/// from the saved keys, so nothing secret passes through a message.
pub fn load(url: String, fresh: bool) -> Result<Vec<RemoteModel>, String> {
    let saved = providers::saved_for(&url);
    let e = trip::model::Endpoint {
        url: url.clone(),
        model: saved.as_ref().map(|s| s.model.clone()).unwrap_or_default(),
        key: saved.map(|s| s.key).unwrap_or_default(),
        context: 0,
    };
    providers::list_models_cached(&e, fresh).map(|(m, _)| m).map_err(|e| format!("{e:#}"))
}

fn search_field<'a, M: Clone + 'a>(query: &str, on_query: impl Fn(String) -> M + 'a, p: &'static Palette) -> El<'a, M> {
    let input = text_input("search models", query)
        .id(SEARCH_ID)
        .on_input(on_query)
        .font(theme::LABEL)
        .size(12)
        .padding(Padding::from([11, 12]))
        .style(move |_, _| text_input::Style {
            background: Background::Color(p.inset),
            border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
            icon: p.muted,
            placeholder: p.dim,
            value: p.text,
            selection: Color { a: 0.35, ..p.signal },
        });
    row![kit::icon(Icon::Search, 16.0, p.muted), container(input).width(Length::Fill)]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
}

/// A search field and the matching models, `height` tall, `current` marked in use. `on_use`
/// gets the model's id.
pub fn list<'a, M: Clone + 'a>(
    models: &'a [RemoteModel],
    query: &str,
    current: &str,
    height: f32,
    on_query: impl Fn(String) -> M + 'a,
    on_use: impl Fn(String) -> M + 'a,
    p: &'static Palette,
) -> El<'a, M> {
    let found = providers::search(models, query);
    let total = found.len();
    let mut rows = column![].width(Length::Fill);
    for m in found.iter().take(SHOWN) {
        let on = m.id == current;
        let title = if m.name.is_empty() { m.id.as_str() } else { m.name.as_str() };
        let mut facts: Vec<String> = Vec::new();
        if m.context > 0 {
            facts.push(format!("{} context", m.context_label()));
        }
        if let Some(price) = m.price_label() {
            facts.push(price);
        }
        let sub = if title == m.id { facts.join(" · ") } else { format!("{} · {}", m.id, facts.join(" · ")) };
        let key: El<'a, M> = if on {
            row![kit::led(p.spark, 8.0), kit::mono("IN USE", theme::T_LABEL, p.text)]
                .spacing(8)
                .align_y(Alignment::Center)
                .into()
        } else {
            kit::ikey(Icon::Check, "Use", Key::Ghost, Some(on_use(m.id.clone())), p)
        };
        let name = column![
            text(kit::ellipsize(title, 60)).font(theme::UI).size(theme::T_BODY).color(p.text),
            text(kit::ellipsize(sub.trim_end_matches(" · "), 90))
                .font(theme::LABEL)
                .size(theme::T_LABEL)
                .color(p.muted)
        ]
        .spacing(3)
        .width(Length::Fill);
        rows = rows.push(
            container(row![name, key].spacing(14).align_y(Alignment::Center))
                .padding(Padding { top: 9.0, bottom: 9.0, left: 12.0, right: 20.0 })
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: on.then_some(Background::Color(p.raised)),
                    ..Default::default()
                }),
        );
        rows = rows.push(kit::rule(p.line));
    }
    let body: El<'a, M> = if total == 0 {
        let why = if models.is_empty() { "no models listed" } else { "nothing matches" };
        container(kit::mono(why.to_uppercase(), theme::T_LABEL, p.muted)).padding(14).into()
    } else {
        let mut c = column![rows].width(Length::Fill);
        if total > SHOWN {
            c = c.push(
                container(kit::mono(
                    format!("{} more: type to narrow the list", total - SHOWN).to_uppercase(),
                    theme::T_LABEL,
                    p.muted,
                ))
                .padding(12),
            );
        }
        c.into()
    };
    column![
        search_field(query, on_query, p),
        container(scrollable(body)).height(height).width(Length::Fill).style(move |_| container::Style {
            background: Some(Background::Color(p.inset)),
            border: Border { color: p.line, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
    ]
    .spacing(10)
    .into()
}
