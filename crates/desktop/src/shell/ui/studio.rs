//! Compact running-app strip and pointer handles confined to compositor gaps.
use super::*;
use crate::shell::edge;
use iced::widget::column;

pub(super) fn sync(s: &mut Shell, tasks: &mut Vec<Task<Msg>>) {
    if s.wm.drag.is_some() && s.divider_until.is_none() {
        return;
    }
    let wants =
        if s.locked || s.divider_until.is_some() || s.wm.shelf_visible() { vec![] } else { edge::seams(&s.wm.f) };
    let mut remaining = wants;
    s.handles.retain(|id, h| {
        if let Some(i) = remaining.iter().position(|n| h.same_pair(n)) {
            let next = remaining.swap_remove(i);
            if (h.x, h.y) != (next.x, next.y) {
                tasks.push(Task::done(Msg::MarginChange { id: *id, margin: (next.y, 0, 0, next.x) }));
            }
            *h = next;
            true
        } else {
            tasks.push(window::close(*id));
            false
        }
    });
    for h in remaining {
        let id = Id::unique();
        let settings = NewLayerShellSettings {
            size: Some((h.width, h.height)),
            layer: Layer::Top,
            anchor: Anchor::Top | Anchor::Left,
            exclusive_zone: Some(-1),
            margin: Some((h.y, 0, 0, h.x)),
            namespace: Some("tripppin-divider".into()),
            keyboard_interactivity: KeyboardInteractivity::None,
            ..Default::default()
        };
        s.handles.insert(id, h);
        s.surfaces.insert(id, Kind::Handle);
        tasks.push(Task::done(Msg::NewLayerShell { settings, id }));
    }
}
fn mark<'a>(s: &'a Shell, w: &wm::Win, size: f32) -> El<'a, Msg> {
    let p = s.p();
    if let Some(handle) = crate::shell::marks::builtin(&w.class) {
        return svg(handle).width(size).height(size).into();
    }
    if let Some(Some(path)) = s.icons.get(&w.class.to_lowercase()) {
        if path.extension().is_some_and(|x| x == "svg") {
            return svg(svg::Handle::from_path(path)).width(size).height(size).into();
        }
        return image(image::Handle::from_path(path)).width(size).height(size).into();
    }
    text(wm::short_name(&w.class).chars().take(1).collect::<String>())
        .font(crate::theme::ui_bold())
        .size(size - 2.)
        .color(p.text)
        .into()
}
pub(super) fn handle(s: &Shell, id: Id) -> El<'_, Msg> {
    let Some(h) = s.handles.get(&id) else { return Space::new().into() };
    let near = s.divider_hover == Some(id);
    let key = |src: &str, other: &str| -> El<'_, Msg> {
        let Some(w) = s.wm.win(src) else { return Space::new().into() };
        let size = (h.width.min(h.height) as f32 - 2.).min(18.);
        let icon = mark(s, w, size);
        mouse_area(container(icon).center(Length::Fill))
            .interaction(iced::mouse::Interaction::Pointer)
            .on_press(Msg::Grip(src.to_owned(), other.to_owned()))
            .on_right_press(Msg::WindowMenu(src.to_owned()))
            .into()
    };
    let a = key(&h.a, &h.b);
    let b = key(&h.b, &h.a);
    let content: El<'_, Msg> = if h.across { column![a, b].spacing(3).into() } else { row![a, b].spacing(3).into() };
    let p = s.p();
    let content = container(content).center(Length::Fill).style(move |_| container::Style {
        background: Some(Background::Color(if near { p.line_strong.scale_alpha(0.30) } else { p.inset })),
        border: Border::default().rounded(8),
        ..Default::default()
    });
    mouse_area(content).on_enter(Msg::DividerHover(id, true)).on_exit(Msg::DividerHover(id, false)).into()
}
fn name(w: &wm::Win) -> String {
    let n = match w.class.to_lowercase().as_str() {
        "tripppin-ask" => "Ask",
        "tripppin-settings" => "Settings",
        "tripppin-files" => "Files",
        "tripppin-trippers" => "Trippers",
        "tripppin-apps" => "Apps",
        "google-chrome" => "Chrome",
        "chromium" => "Chromium",
        "code" => "VS Code",
        "bitwarden" => "Bitwarden",
        "kitty" | "foot" => "Terminal",
        "firefox" => "Firefox",
        _ => return kit::ellipsize(if w.class.is_empty() { &w.title } else { &w.class }, 18),
    };
    n.into()
}
pub(super) fn apps(s: &Shell) -> El<'_, Msg> {
    let p = s.p();
    let mut wins = s.wm.f.wins.iter().filter(|w| w.ws == s.wm.f.ws && w.ws > 0).collect::<Vec<_>>();
    wins.sort_by_key(|w| (w.at.0, w.at.1));
    let budget = (s.wm.f.mon.w * 0.46).max(36.);
    let mut strip = row![].spacing(3).align_y(Alignment::Center);
    for w in wins.into_iter().take((budget / 38.) as usize) {
        let active = s.wm.f.active.as_ref() == Some(&w.addr);
        let item = mark(s, w, 19.);
        let dot = container(Space::new().width(4).height(4)).style(move |_| container::Style {
            background: Some(Background::Color(if active { p.signal } else { p.dim })),
            border: iced::border::rounded(2.),
            ..Default::default()
        });
        let face = column![item, dot].spacing(2).align_x(Alignment::Center);
        let b = flat(container(face).padding([0, 8]).center_y(36), p, Some(Msg::Activate(w.addr.clone())));
        strip = strip.push(mouse_area(b).on_right_press(Msg::WindowMenu(w.addr.clone())));
    }
    strip.into()
}
pub(super) fn menu(s: &Shell) -> El<'_, Msg> {
    let Some(w) = s.context_app.as_ref().and_then(|a| s.wm.win(a)) else { return Space::new().into() };
    let p = s.p();
    let action = |what: &str, act: wm::Act| {
        let caption = format!("{what} {}", kit::ellipsize(&name(w), 16));
        flat(
            container(text(caption).font(ui()).size(14).color(p.text))
                .padding([0, 12])
                .center_y(36)
                .width(Length::Fill),
            p,
            Some(Msg::WindowAction(w.addr.clone(), act)),
        )
        .width(Length::Fill)
    };
    kit::floating(
        column![
            action(if w.fullscreen == 1 { "Restore" } else { "Maximise" }, wm::Act::Maximise),
            action("Minimise", wm::Act::Minimise),
            kit::rule(p.line),
            action("Quit", wm::Act::Close)
        ]
        .padding(6)
        .spacing(2),
        p,
    )
    .width(216)
    .into()
}

/// Hyprland emits no window event for a border resize. Watch geometry only on split
/// desktops, leave the UI asleep between changes and sample faster during movement.
pub(super) fn geometry() -> impl iced::futures::Stream<Item = Msg> {
    let (mut tx, rx) = iced::futures::channel::mpsc::channel(1);
    std::thread::spawn(move || {
        let mut last = None;
        let mut hot = 0_u8;
        let mut last_sample = Instant::now();
        let mut previous = String::new();
        while !tx.is_closed() {
            if let Some(c) = wm::cursor() {
                if last != Some(c) {
                    hot = 10;
                    last = Some(c);
                }
                // Keyboard moves and delayed client commits have no cursor motion.
                if hot > 0 || last_sample.elapsed() >= std::time::Duration::from_millis(350) {
                    hot = hot.saturating_sub(1);
                    last_sample = Instant::now();
                    if let Ok(raw) = hypr::request("j/clients")
                        && raw != previous
                    {
                        let wins = wm::parse_wins(&raw);
                        if tx.try_send(Msg::Geometry(wins)).is_ok() {
                            previous = raw;
                        }
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(if hot > 0 { 16 } else { 64 }));
        }
    });
    rx
}
