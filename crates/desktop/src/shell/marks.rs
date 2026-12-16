//! Filled app silhouettes on a transparent canvas. Leave installed artwork untouched.
use iced::widget::svg;
use std::sync::OnceLock;

pub fn builtin(class: &str) -> Option<svg::Handle> {
    let (index, body) = match class {
        "tripppin-ask" => (
            0,
            r##"<path fill="#24ba91" d="M4 5h24v18H15l-8 6v-6H4z"/><path fill="#053932" d="M8 13h4l2-5 4 10 2-5h4v3h-2l-4 7-4-9-1 2H8z"/>"##,
        ),
        "tripppin-trippers" => (
            1,
            r##"<path fill="#8176df" d="m2 17 8-13h12l8 13-8 11H10z"/><path fill="#d5cbff" d="m16 3 8 14-8 12-8-12z"/><path fill="#30245b" d="M11 14h10v5H11z"/>"##,
        ),
        "tripppin-files" => {
            (2, r##"<path fill="#3779b3" d="M2 6h11l4 4h13v16H2z"/><path fill="#79c4f0" d="M2 13h28l-2 13H4z"/>"##)
        }
        "tripppin-widgets" => (
            3,
            r##"<path fill="#eb9371" d="M3 3h12v12H3zm14 14h12v12H17z"/><circle fill="#dfba49" cx="23" cy="9" r="6"/><path fill="#4ca88f" d="M3 17h12v12H3z"/>"##,
        ),
        "tripppin-overview" => (
            4,
            r##"<path fill="#5884da" d="M2 5h13v22H2z"/><path fill="#80c7ee" d="M17 5h13v10H17z"/><path fill="#9f99e9" d="M17 17h13v10H17z"/>"##,
        ),
        "tripppin-apps" => (
            5,
            r##"<path fill="none" stroke="#347785" stroke-width="3" d="M10 13V9a6 6 0 0 1 12 0v4"/><path fill="#39b6a1" d="M5 10h22l2 18H3z"/><path fill="#eafffa" d="M15 14h3v4h4v3h-4v4h-3v-4h-4v-3h4z"/>"##,
        ),
        "tripppin-settings" => (
            6,
            r##"<path fill="#8898b4" fill-rule="evenodd" d="M13 2h6l1 4 4-2 4 4-2 4 4 1v6l-4 1 2 4-4 4-4-2-1 4h-6l-1-4-4 2-4-4 2-4-4-1v-6l4-1-2-4 4-4 4 2zM10 16a6 6 0 1 0 12 0 6 6 0 1 0-12 0"/><circle cx="16" cy="16" r="4" fill="#516585"/>"##,
        ),
        "kitty" => (
            7,
            r##"<path fill="#536074" d="M2 5h28v22H2z"/><path stroke="#a0ffd0" stroke-width="3" fill="none" d="m7 11 5 5-5 5m8 0h9"/>"##,
        ),
        _ => return None,
    };
    static MARKS: [OnceLock<svg::Handle>; 8] = [const { OnceLock::new() }; 8];
    Some(
        MARKS[index]
            .get_or_init(|| {
                svg::Handle::from_memory(
                    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">{body}</svg>"#).into_bytes(),
                )
            })
            .clone(),
    )
}
