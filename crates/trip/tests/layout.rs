//! Widget placement never leaves the monitor or lands on the bar and dock, at the sizes the
//! laptop and the common test screens use: 1280x720 (1080p at 1.5x), 1920x1080, 1366x768.

use trip::webwidget::{self, Bounds, CELL, Kind, Permissions, WebWidget};

fn monitors(w: u32, h: u32, scale: f64) -> String {
    // The reserved area is what the shell's bar (top) and dock (bottom) claim, in logical pixels.
    format!(r#"[{{"focused":true,"width":{w},"height":{h},"scale":{scale},"reserved":[0,40,0,88]}}]"#)
}

fn widget(id: usize, x: i32, y: i32, w: u32, h: u32) -> WebWidget {
    WebWidget {
        id: format!("w{id}"),
        title: format!("w{id}"),
        w,
        h,
        x,
        y,
        refresh_secs: None,
        permissions: Permissions::default(),
        hidden: false,
        kind: Kind::Web,
        sources: None,
        state: None,
        ui: None,
    }
}

fn screens() -> Vec<(&'static str, Bounds)> {
    [
        ("1280x720 (1080p at 1.5x)", monitors(1920, 1080, 1.5)),
        ("1920x1080", monitors(1920, 1080, 1.0)),
        ("1366x768", monitors(1366, 768, 1.0)),
        ("1280x720 at 1x", monitors(1280, 720, 1.0)),
    ]
    .into_iter()
    .map(|(n, j)| (n, webwidget::parse_bounds(&j).unwrap_or_else(|| panic!("{n}: no bounds"))))
    .collect()
}

#[test]
fn bounds_keep_clear_of_the_bar_and_dock_and_inside_the_screen() {
    for (name, b) in screens() {
        let logical_h = b.rows * CELL;
        assert!(b.top_cell >= 1, "{name}: widgets would sit under the bar: {b:?}");
        assert!(b.bottom_cell <= b.rows as i32, "{name}: widgets would leave the screen: {b:?}");
        // The dock's 88 px (and a margin) stay free.
        assert!(
            (b.bottom_cell as u32 * CELL) + 88 <= logical_h + CELL,
            "{name}: widgets would sit under the dock: {b:?}"
        );
        assert!(b.bottom_cell - b.top_cell >= 2, "{name}: no room at all: {b:?}");
    }
}

#[test]
fn placing_widgets_one_after_another_stays_inside_bounds_and_never_overlaps() {
    for (name, b) in screens() {
        let mut placed: Vec<WebWidget> = Vec::new();
        for i in 0..40 {
            let (w, h) = [(8, 4), (4, 4), (6, 3), (2, 2)][i % 4];
            let (x, y) = webwidget::place_in(&placed, w, h, b);
            assert!(x >= 0 && y >= b.top_cell, "{name}: #{i} at ({x},{y}) is above the work area {b:?}");
            let fits = x + w as i32 <= b.cols as i32 && y + h as i32 <= b.bottom_cell;
            let free = !placed
                .iter()
                .any(|o| x < o.x + o.w as i32 && o.x < x + w as i32 && y < o.y + o.h as i32 && o.y < y + h as i32);
            if free {
                assert!(fits, "{name}: #{i} {w}x{h} at ({x},{y}) leaves the work area {b:?}");
            } else {
                // The screen is full: the fallback is the top-left corner, still inside.
                assert!(x >= 0 && y == b.top_cell, "{name}: full-screen fallback is off: ({x},{y}) {b:?}");
                break;
            }
            placed.push(widget(i, x, y, w, h));
        }
        assert!(placed.len() >= 4, "{name}: only {} widgets fit", placed.len());
    }
}

#[test]
fn the_fixed_grid_helper_keeps_two_rows_for_the_bar() {
    let (_, y) = webwidget::place(&[], 8, 4, 32);
    assert!(y >= 2);
}
