//! The model list shared by Settings (AI and models, Cloud) and Ask (the model key): a search
//! field over a scrollable list of a provider's models, each with its context and price and a
//! USE key. The windows own the state; this only draws it and loads the lists.

use crate::kit::{self, El, Icon};
use crate::theme::Caps;
use crate::theme::{self, Palette};
use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Background, Color, Length, Padding, Task};
use trip::providers::{self, RemoteModel};

/// Trusted local marks only. A custom server never gets an automatic network lookup.
fn brand(id: &str) -> Option<&'static [u8]> {
    Some(match id {
        "anthropic" => include_bytes!("../assets/providers/anthropic.svg"),
        "openai" => include_bytes!("../assets/providers/openai.svg"),
        "google" => include_bytes!("../assets/providers/google.svg"),
        "gemini" => include_bytes!("../assets/providers/googlegemini.svg"),
        "openrouter" => include_bytes!("../assets/providers/openrouter.svg"),
        "huggingface" => include_bytes!("../assets/providers/huggingface.svg"),
        "mistral" => include_bytes!("../assets/providers/mistralai.svg"),
        "deepseek" => include_bytes!("../assets/providers/deepseek.svg"),
        "sarvam" => include_bytes!("../assets/providers/sarvam.svg"),
        "meta" => include_bytes!("../assets/providers/meta.svg"),
        "nvidia" => include_bytes!("../assets/providers/nvidia.svg"),
        "alibaba" => include_bytes!("../assets/providers/alibaba.svg"),
        "qwen" => include_bytes!("../assets/providers/qwen.svg"),
        "groq" => include_bytes!("../assets/providers/groq.svg"),
        "xai" => include_bytes!("../assets/providers/xai.svg"),
        "together" => include_bytes!("../assets/providers/together.svg"),
        _ => return None,
    })
}

/// A locally embedded mark inferred from a model ID. Unknown or custom models have no mark.
/// This keeps the picker useful for OpenRouter and other catalogs that mix model makers.
fn model_brand(id: &str) -> Option<&'static [u8]> {
    let id = id.to_ascii_lowercase();
    // A catalog namespace identifies the maker even when the base model is from another family.
    if let Some((maker, name)) = id.split_once('/') {
        match maker {
            "meta-llama" | "meta" => return brand("meta"),
            "google" if name.contains("gemini") => return brand("gemini"),
            "mistralai" => return brand("mistral"),
            "x-ai" => return brand("xai"),
            "sarvam-ai" => return brand("sarvam"),
            "nvidia" | "google" | "openai" | "anthropic" | "deepseek" | "qwen" => return brand(maker),
            _ => {}
        }
    }
    let provider = if id.contains("llama") || id.contains("meta-") || id.starts_with("meta/") {
        "meta"
    } else if id.contains("nvidia") || id.contains("nemotron") {
        "nvidia"
    } else if id.contains("gemma") {
        "google"
    } else if id.contains("gemini") {
        "gemini"
    } else if id.contains("gpt-")
        || id.starts_with("openai/")
        || id.contains("chatgpt")
        || ["o1", "o3", "o4"].iter().any(|family| id == *family || id.starts_with(&format!("{family}-")))
    {
        "openai"
    } else if id.contains("sarvam") {
        "sarvam"
    } else if id.contains("claude") || id.starts_with("anthropic/") {
        "anthropic"
    } else if id.contains("deepseek") {
        "deepseek"
    } else if id.contains("mistral") || id.contains("mixtral") {
        "mistral"
    } else if id.contains("grok") {
        "xai"
    } else if id.contains("qwen") {
        "qwen"
    } else {
        return None;
    };
    brand(provider)
}

/// Model maker mark for model picker rows. Falls back to the neutral terminal glyph.
pub fn model_mark<'a, M: 'a>(id: &str, size: f32, p: &'static Palette) -> El<'a, M> {
    use iced::widget::svg;
    match model_brand(id) {
        Some(bytes) => container(
            svg(svg::Handle::from_memory(bytes))
                .content_fit(iced::ContentFit::Contain)
                .width(size)
                .height(size)
                .style(move |_, _| svg::Style { color: Some(p.text) }),
        )
        .center(size)
        .into(),
        None => kit::icon(Icon::Terminal, size, p.muted),
    }
}

pub fn provider_mark<'a, M: 'a>(id: &str, size: f32, p: &'static Palette) -> El<'a, M> {
    use iced::widget::svg;
    use std::sync::OnceLock;
    static MARKS: OnceLock<std::collections::HashMap<&'static str, svg::Handle>> = OnceLock::new();
    let marks = MARKS.get_or_init(|| {
        providers::PROVIDERS.iter().filter_map(|pr| Some((pr.id, svg::Handle::from_memory(brand(pr.id)?)))).collect()
    });
    match marks.get(id) {
        Some(mark) => {
            svg(mark.clone()).width(size).height(size).style(move |_, _| svg::Style { color: Some(p.text) }).into()
        }
        None => kit::icon(Icon::Terminal, size, p.muted),
    }
}

#[test]
fn common_catalog_models_have_marks() {
    for (id, maker) in [
        ("meta-llama/llama-3", "meta"),
        ("nvidia/nemotron", "nvidia"),
        ("nvidia/llama-3.1-nemotron", "nvidia"),
        ("deepseek/deepseek-r1-distill-llama-70b", "deepseek"),
        ("nemotron-4", "nvidia"),
        ("google/gemini-2", "gemini"),
        ("google/gemma-3", "google"),
        ("o3-mini", "openai"),
        ("openai/gpt-4", "openai"),
        ("sarvam-ai/sarvam", "sarvam"),
        ("qwen/qwen3", "qwen"),
    ] {
        assert_eq!(model_brand(id), brand(maker), "{id}");
    }
    assert_ne!(brand("qwen"), brand("alibaba"));
    assert_eq!(model_brand("custom-unknown"), None);
}
#[test]
fn every_named_service_has_an_embedded_mark() {
    for pr in providers::PROVIDERS {
        assert_eq!(brand(pr.id).is_some(), pr.id != "own", "{}", pr.id);
    }
}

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
        ..Default::default()
    };
    providers::list_models_cached(&e, fresh).map(|(m, _)| m).map_err(|e| format!("{e:#}"))
}

/// How the list is ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    /// Cheapest first; models without a price last.
    Price,
    /// Longest first; models without a context last.
    Context,
}

impl Sort {
    const ALL: [Sort; 3] = [Sort::Name, Sort::Price, Sort::Context];

    fn word(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Price => "price",
            Sort::Context => "context",
        }
    }
}

/// The sort and filters, remembered between openings and between the two places the list
/// appears (Ask's popover and Settings, Cloud).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    pub sort: Sort,
    pub free: bool,
    pub tools: bool,
    pub reasoning: bool,
    /// Shortest context shown, in tokens; 0 shows all.
    pub min_context: usize,
}

/// One key pressed in the filter bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pref {
    Sort(Sort),
    Free,
    Tools,
    Reasoning,
    /// Pressing the one already on turns it off.
    MinContext(usize),
}

const MIN_CONTEXTS: [(usize, &str); 3] = [(32_768, "32K+"), (131_072, "128K+"), (1_000_000, "1M+")];

fn prefs_file() -> std::path::PathBuf {
    trip::paths::config_dir().join("picker")
}

fn parse_prefs(text: &str) -> Prefs {
    let mut p = Prefs::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let on = v.trim() == "yes";
        match k.trim() {
            "sort" => p.sort = Sort::ALL.into_iter().find(|s| s.word() == v.trim()).unwrap_or_default(),
            "free" => p.free = on,
            "tools" => p.tools = on,
            "reasoning" => p.reasoning = on,
            "min_context" => p.min_context = v.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    p
}

fn prefs_text(p: &Prefs) -> String {
    let yes = |b: bool| if b { "yes" } else { "no" };
    format!(
        "sort={}\nfree={}\ntools={}\nreasoning={}\nmin_context={}\n",
        p.sort.word(),
        yes(p.free),
        yes(p.tools),
        yes(p.reasoning),
        p.min_context
    )
}

static PREFS: std::sync::Mutex<Option<Prefs>> = std::sync::Mutex::new(None);

/// The remembered sort and filters.
pub fn prefs() -> Prefs {
    let mut g = PREFS.lock().unwrap_or_else(|e| e.into_inner());
    *g.get_or_insert_with(|| std::fs::read_to_string(prefs_file()).map(|t| parse_prefs(&t)).unwrap_or_default())
}

/// Applies a key press to the remembered prefs and saves them.
pub fn apply(pref: Pref) {
    let mut p = prefs();
    match pref {
        Pref::Sort(s) => p.sort = s,
        Pref::Free => p.free = !p.free,
        Pref::Tools => p.tools = !p.tools,
        Pref::Reasoning => p.reasoning = !p.reasoning,
        Pref::MinContext(n) => p.min_context = if p.min_context == n { 0 } else { n },
    }
    *PREFS.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
    let file = prefs_file();
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(file, prefs_text(&p));
}

/// The models matching the search words and filters, in the chosen order. `TOOLS` and
/// `REASONING` keep only models the provider says have them; a minimum context drops models
/// whose context is unknown.
pub fn visible<'a>(models: &'a [RemoteModel], query: &str, p: &Prefs) -> Vec<&'a RemoteModel> {
    let mut found: Vec<&RemoteModel> = providers::search(models, query)
        .into_iter()
        .filter(|m| !p.free || m.is_free())
        .filter(|m| !p.tools || m.tools == Some(true))
        .filter(|m| !p.reasoning || m.reasoning == Some(true))
        .filter(|m| m.context >= p.min_context)
        .collect();
    let name = |m: &RemoteModel| if m.name.is_empty() { m.id.to_lowercase() } else { m.name.to_lowercase() };
    match p.sort {
        Sort::Name => found.sort_by_key(|m| name(m)),
        Sort::Price => found.sort_by(|a, b| {
            // Unknown prices last.
            let key = |m: &RemoteModel| m.price_in.map_or((1, 0.0), |v| (0, v + m.price_out.unwrap_or(v) * 1e-6));
            let (ka, kb) = (key(a), key(b));
            ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1)).then_with(|| name(a).cmp(&name(b)))
        }),
        Sort::Context => found.sort_by(|a, b| {
            let (ka, kb) = (a.context, b.context);
            // Unknown (0) last, then longest first.
            (ka == 0).cmp(&(kb == 0)).then(kb.cmp(&ka)).then_with(|| name(a).cmp(&name(b)))
        }),
    }
    found
}

/// The sort keys and filter toggles under the search field.
fn filter_bar<'a, M: Clone + 'a>(p: &Prefs, on_pref: &impl Fn(Pref) -> M, pal: &'static Palette) -> El<'a, M> {
    let chip = |label: &str, active: bool, msg: M| -> El<'a, M> {
        button(
            text(label.to_owned())
                .font(if active { theme::ui_bold() } else { theme::ui() })
                .size(13)
                .color(if active { pal.selected_ink() } else { pal.muted }),
        )
        .padding(Padding::from([5, 8]))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if active {
                pal.selected()
            } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                pal.raised
            } else {
                Color::TRANSPARENT
            })),
            border: iced::border::rounded(8),
            ..Default::default()
        })
        .on_press(msg)
        .into()
    };
    let mut sort = row![text("Sort").font(theme::ui()).size(13).color(pal.muted)].spacing(4).align_y(Alignment::Center);
    for s in Sort::ALL {
        let label = match s {
            Sort::Name => "Name",
            Sort::Price => "Price",
            Sort::Context => "Context",
        };
        sort = sort.push(chip(label, p.sort == s, on_pref(Pref::Sort(s))));
    }
    let mut filters =
        row![text("Show").font(theme::ui()).size(13).color(pal.muted)].spacing(4).align_y(Alignment::Center);
    filters = filters.push(chip("Free only", p.free, on_pref(Pref::Free)));
    filters = filters.push(chip("Tools", p.tools, on_pref(Pref::Tools)));
    filters = filters.push(chip("Reasoning", p.reasoning, on_pref(Pref::Reasoning)));
    for (n, label) in MIN_CONTEXTS {
        filters = filters.push(chip(label, p.min_context == n, on_pref(Pref::MinContext(n))));
    }
    column![sort.wrap(), filters.wrap()].spacing(6).into()
}

fn search_field<'a, M: Clone + 'a>(query: &str, on_query: impl Fn(String) -> M + 'a, p: &'static Palette) -> El<'a, M> {
    let input = text_input("Search models…", query)
        .id(SEARCH_ID)
        .on_input(on_query)
        .font(theme::ui())
        .size(15)
        .padding(Padding::from([10, 1]))
        .style(move |_, status| kit::field_style(p, status));
    row![kit::icon(Icon::Search, 16.0, p.muted), container(input).width(Length::Fill)]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
}

/// A search field and the matching models, `height` tall, `current` marked in use. `on_use`
/// gets the model's id.
#[allow(clippy::too_many_arguments)]
pub fn list<'a, M: Clone + 'a>(
    models: &'a [RemoteModel],
    query: &str,
    current: &str,
    height: f32,
    on_query: impl Fn(String) -> M + 'a,
    on_use: impl Fn(String) -> M + 'a,
    on_pref: impl Fn(Pref) -> M + 'a,
    p: &'static Palette,
) -> El<'a, M> {
    let prefs = prefs();
    let found = visible(models, query, &prefs);
    let total = found.len();
    let mut rows = column![].width(Length::Fill);
    for m in found.iter().take(SHOWN) {
        let on = m.id == current;
        let title = if m.name.is_empty() { m.id.as_str() } else { m.name.as_str() };
        let facts = m.badges();
        let sub = facts
            .iter()
            .map(|fact| {
                if let Some(n) = fact.strip_prefix("CTX ") {
                    format!("{n} context")
                } else if let Some(n) = fact.strip_prefix("OUT ") {
                    format!("{n} output")
                } else {
                    fact.to_lowercase()
                }
            })
            .collect::<Vec<_>>()
            .join("  ·  ");
        let key: El<'a, M> = if on {
            row![kit::led(p.spark, 8.0), text("In use").font(theme::ui()).size(13).color(p.muted)]
                .spacing(8)
                .align_y(Alignment::Center)
                .into()
        } else {
            button(text("Use").font(theme::ui_bold()).size(14).color(p.selected_ink()))
                .padding(Padding::from([8, 12]))
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                            p.raised
                        } else {
                            Color::TRANSPARENT
                        },
                    )),
                    border: iced::border::rounded(8),
                    ..Default::default()
                })
                .on_press(on_use(m.id.clone()))
                .into()
        };
        let name = column![
            text(title).wrapping(text::Wrapping::WordOrGlyph).font(theme::ui()).size(theme::T_BODY).color(p.text),
            text(crate::theme::shown(sub.trim_end_matches(" · ")))
                .font(theme::label_font())
                .size(theme::T_LABEL)
                .color(p.muted)
                .wrapping(text::Wrapping::WordOrGlyph)
        ]
        .spacing(3)
        .width(Length::Fill);
        let mark = container(model_mark(&m.id, 20.0, p)).center(28);
        let identity =
            row![mark, container(name).width(Length::Fill)].spacing(10).align_y(Alignment::Center).width(Length::Fill);
        let content: El<'a, M> = if kit::stacked() {
            column![identity, key].spacing(6).width(Length::Fill).into()
        } else {
            row![identity, key].spacing(10).align_y(Alignment::Center).into()
        };
        rows = rows.push(container(content).padding([10, 2]).width(Length::Fill));
        rows = rows.push(kit::rule(p.line));
    }
    let body: El<'a, M> = if total == 0 {
        let why = if models.is_empty() {
            "no models listed"
        } else if prefs != Prefs::default() && !visible(models, query, &Prefs::default()).is_empty() {
            "nothing matches these filters"
        } else {
            "nothing matches"
        };
        container(kit::mono(why.caps(), theme::T_LABEL, p.muted)).padding(14).into()
    } else {
        let mut c = column![rows].width(Length::Fill);
        if total > SHOWN {
            c = c.push(
                container(kit::mono(
                    format!("{} more: type to narrow the list", total - SHOWN).caps(),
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
        filter_bar(&prefs, &on_pref, p),
        kit::rule(p.line),
        container(crate::kit::scroll(body)).height(height).width(Length::Fill)
    ]
    .spacing(10)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, context: usize, price: Option<f64>, tools: Option<bool>, reasoning: Option<bool>) -> RemoteModel {
        RemoteModel { context, price_in: price, price_out: price, tools, reasoning, ..RemoteModel::new(id, id) }
    }

    fn ids(v: Vec<&RemoteModel>) -> Vec<&str> {
        v.into_iter().map(|m| m.id.as_str()).collect()
    }

    fn list() -> Vec<RemoteModel> {
        vec![
            m("b-free", 32_768, Some(0.0), Some(true), None),
            m("a-big", 1_000_000, Some(3.0), Some(true), Some(true)),
            m("c-cheap", 131_072, Some(0.3), None, Some(true)),
            m("d-unknown", 0, None, None, None),
        ]
    }

    #[test]
    fn sorts_by_name_price_or_context() {
        let l = list();
        let by = |sort| ids(visible(&l, "", &Prefs { sort, ..Default::default() }));
        assert_eq!(by(Sort::Name), ["a-big", "b-free", "c-cheap", "d-unknown"]);
        assert_eq!(by(Sort::Price), ["b-free", "c-cheap", "a-big", "d-unknown"]);
        assert_eq!(by(Sort::Context), ["a-big", "c-cheap", "b-free", "d-unknown"]);
    }

    #[test]
    fn filters_by_what_the_provider_reports() {
        let l = list();
        let with = |p: Prefs| ids(visible(&l, "", &p));
        assert_eq!(with(Prefs { free: true, ..Default::default() }), ["b-free"]);
        assert_eq!(with(Prefs { tools: true, ..Default::default() }), ["a-big", "b-free"]);
        assert_eq!(with(Prefs { reasoning: true, ..Default::default() }), ["a-big", "c-cheap"]);
        assert_eq!(with(Prefs { min_context: 131_072, ..Default::default() }), ["a-big", "c-cheap"]);
        assert_eq!(with(Prefs { min_context: 1_000_000, tools: true, ..Default::default() }), ["a-big"]);
        // Search words narrow it too.
        assert_eq!(ids(visible(&l, "cheap", &Prefs::default())), ["c-cheap"]);
    }

    #[test]
    fn remembers_sort_and_filters() {
        let p = Prefs { sort: Sort::Price, free: true, tools: false, reasoning: true, min_context: 131_072 };
        assert_eq!(parse_prefs(&prefs_text(&p)), p);
        assert_eq!(parse_prefs("nonsense"), Prefs::default());
        assert_eq!(parse_prefs("sort=sideways").sort, Sort::Name);
    }
}
