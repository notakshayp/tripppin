//! Arrange mode's drawing and pointer handling: a full-screen canvas with a frame per widget (drag
//! to move on the 40 px grid, corner to resize, x to hide), a note with DONE and ADD WIDGET, and
//! the ADD WIDGET panel that lists hidden and built-in widgets.

use crate::kit::{self, El, Key};
use crate::theme::{Palette, label_bold};
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Frame as Cv, Path, Stroke, Text};
use iced::widget::text::Alignment as TextAlign;
use iced::widget::{Space, column, container, mouse_area, row, text};
use iced::{Alignment, Length, Padding, Pixels, Point, Rectangle, Renderer, Size, Theme};
use trip::builtins::Entry;
use trip::webwidget::{Bounds, CELL};
use trip::widgetgrid::{self as grid, Cells, HANDLE, Zone};

#[derive(Clone, Debug)]
pub struct Frame {
    pub id: String,
    pub title: String,
    pub cells: Cells,
}

#[derive(Clone, Debug)]
pub enum Ar {
    /// A frame was dragged to this place or size, with the pointer's screen position.
    Drag(usize, Cells, Zone, f32),
    /// The pointer was let go after a move or a resize.
    Drop(usize),
    /// The x was clicked.
    Hide(usize),
    Done,
    OpenPanel,
    ClosePanel,
    Add(String),
    StartAdd(String),
    Pointer(Point),
    Release,
    CancelDrag,

    AskDelete(String),
    CancelDelete,
    Delete(String),
    /// The wheel moved the canvas by this many pixels.
    Scroll(i32),
    Noop,
}

/// The vertical part of a wheel turn, in pixels; a horizontal wheel gives 0 and is ignored.
pub fn scroll_px(d: mouse::ScrollDelta) -> i32 {
    match d {
        mouse::ScrollDelta::Lines { y, .. } => (y * 60.0) as i32,
        mouse::ScrollDelta::Pixels { y, .. } => y as i32,
    }
}

/// The 40 px grid the widgets snap to, drawn under the widgets.
pub struct Grid {
    pub p: &'static Palette,
    pub scroll: i32,
}

impl canvas::Program<Ar> for Grid {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, area: Rectangle, _: Cursor) -> Vec<canvas::Geometry> {
        let mut f = Cv::new(renderer, area.size());
        let p = self.p;
        let c = CELL as f32;
        for i in 0..=(area.width / c) as i32 {
            let x = i as f32 * c;
            f.stroke(
                &Path::line(Point::new(x, 0.0), Point::new(x, area.height)),
                Stroke::default().with_color(p.grid).with_width(1.0),
            );
        }
        let off = (self.scroll % CELL as i32) as f32;
        for j in 0..=((area.height + off) / c) as i32 {
            let y = j as f32 * c - off;
            f.stroke(
                &Path::line(Point::new(0.0, y), Point::new(area.width, y)),
                Stroke::default().with_color(p.grid).with_width(1.0),
            );
        }
        vec![f.into_geometry()]
    }
}

pub struct Program<'a> {
    pub frames: &'a [Frame],
    pub bounds: Bounds,
    pub scroll: i32,
    pub p: &'static Palette,
}

#[derive(Default)]
pub struct Grab {
    /// Frame, which part, where it started, where the pointer went down.
    held: Option<(usize, Zone, Cells, Point)>,
    moved: bool,
    last_tap: Option<(usize, Point, std::time::Instant)>,
    carrying: bool,
    hover: Option<usize>,
}

impl canvas::Program<Ar> for Program<'_> {
    type State = Grab;

    fn update(
        &self,
        st: &mut Grab,
        event: &iced::Event,
        area: Rectangle,
        cursor: Cursor,
    ) -> Option<canvas::Action<Ar>> {
        use iced::Event::Mouse;
        let at = cursor.position_in(area).map(|a| Point::new(a.x, a.y + self.scroll as f32));
        match event {
            Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(area) && scroll_px(*delta) != 0 => {
                Some(canvas::Action::publish(Ar::Scroll(-scroll_px(*delta))).and_capture())
            }
            Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if st.carrying {
                    st.carrying = false;
                    let (i, ..) = st.held.take()?;
                    return Some(canvas::Action::publish(Ar::Drop(i)).and_capture());
                }
                let at = at?;
                let rects: Vec<Cells> = self.frames.iter().map(|f| f.cells).collect();
                let (i, z) = grid::hit(&rects, f64::from(at.x), f64::from(at.y))?;
                st.held = Some((i, z, rects[i], at));
                st.moved = false;
                Some(canvas::Action::request_redraw().and_capture())
            }
            Mouse(mouse::Event::CursorMoved { .. }) => {
                let Some((i, z, start, from)) = st.held else {
                    let hover = at.and_then(|pos| {
                        self.frames.iter().position(|fr| {
                            let (x, y, w, h) = fr.cells.px();
                            pos.x >= x as f32 && pos.x < (x + w) as f32 && pos.y >= y as f32 && pos.y < (y + h) as f32
                        })
                    });
                    if hover == st.hover {
                        return None;
                    }
                    st.hover = hover;
                    return Some(canvas::Action::request_redraw());
                };
                let at = at.unwrap_or(from);
                let (dx, dy) = (f64::from(at.x - from.x), f64::from(at.y - from.y));
                if dx.abs() > 3.0 || dy.abs() > 3.0 {
                    st.moved = true;
                }
                let cols = (area.width / CELL as f32) as i32;
                let b = self.bounds;
                let target = match z {
                    Zone::Body => grid::moved_in(start, dx, dy, cols.max(b.cols as i32), b.top_cell, b.bottom_cell),
                    Zone::Corner => grid::resized_in(start, dx, dy, cols.max(b.cols as i32), b.bottom_cell),
                    Zone::Close => return None,
                };
                Some(canvas::Action::publish(Ar::Drag(i, target, z, at.y - self.scroll as f32)).and_capture())
            }
            Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let (i, z, _, from) = st.held?;
                let last = st.last_tap.take();
                if !st.moved && z == Zone::Body {
                    if last.is_some_and(|(j, pos, time)| {
                        j == i && time.elapsed().as_millis() <= 400 && pos.distance(from) <= 8.0
                    }) {
                        // A double tap picks up the widget until the next click.
                        st.carrying = true;
                        return Some(canvas::Action::request_redraw().and_capture());
                    }
                    st.last_tap = Some((i, from, std::time::Instant::now()));
                }
                st.held = None;
                let msg = match z {
                    Zone::Close if !st.moved => Ar::Hide(i),
                    Zone::Close => return None,
                    _ => Ar::Drop(i),
                };
                Some(canvas::Action::publish(msg).and_capture())
            }
            Mouse(mouse::Event::CursorLeft) => {
                st.carrying = false;
                st.last_tap = None;
                let (i, zone, ..) = st.held.take()?;
                if zone == Zone::Close {
                    return Some(canvas::Action::request_redraw());
                }
                Some(canvas::Action::publish(Ar::Drop(i)))
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        st: &Grab,
        renderer: &Renderer,
        _: &Theme,
        area: Rectangle,
        cursor: Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut f = Cv::new(renderer, area.size());
        let p = self.p;
        let mut ordered: Vec<_> = self.frames.iter().enumerate().collect();
        ordered.sort_by_key(|(i, _)| st.held.is_some_and(|(j, ..)| j == *i));
        for (i, fr) in ordered {
            let (x, y, w, h) = fr.cells.px();
            let (x, y, w, h) = (x as f32, (y - self.scroll) as f32, w as f32, h as f32);
            let held = st.held.is_some_and(|(j, ..)| j == i);
            let hot =
                cursor.position_in(area).is_some_and(|pos| pos.x >= x && pos.x < x + w && pos.y >= y && pos.y < y + h);
            if !held && !hot {
                continue;
            }
            // Use filled geometry only. The software backend can leave the outer half
            // of a stroked path behind after the next frame changes its damage bounds.
            // Keep the widget's own heading readable when the pointer is over it.
            f.fill_rectangle(
                Point::new(x, y),
                Size::new(w, h),
                iced::Color { a: if held { 0.10 } else { 0.035 }, ..p.signal },
            );
            for dy in [2., h - 4.] {
                f.fill_rectangle(Point::new(x + 2., y + dy), Size::new(w - 4., 2.), p.signal);
            }
            for dx in [2., w - 4.] {
                f.fill_rectangle(Point::new(x + dx, y + 4.), Size::new(2., h - 8.), p.signal);
            }
            f.fill_rectangle(Point::new(x + w - HANDLE as f32, y), Size::new(HANDLE as f32, HANDLE as f32), p.signal);
            f.fill_text(Text {
                content: "\u{d7}".into(),
                position: Point::new(x + w - HANDLE as f32 / 2.0, y + 4.0),
                color: p.on_signal,
                size: Pixels(18.0),
                font: label_bold(),
                align_x: TextAlign::Center,
                ..Text::default()
            });
            f.fill_rectangle(Point::new(x + w - 18.0, y + h - 18.0), Size::new(16.0, 16.0), p.signal);
        }
        vec![f.into_geometry()]
    }

    fn mouse_interaction(&self, st: &Grab, area: Rectangle, cursor: Cursor) -> mouse::Interaction {
        if st.held.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let rects: Vec<Cells> = self.frames.iter().map(|f| f.cells).collect();
        match cursor
            .position_in(area)
            .and_then(|c| grid::hit(&rects, f64::from(c.x), f64::from(c.y) + f64::from(self.scroll)))
        {
            Some((_, Zone::Body)) => mouse::Interaction::Grab,
            Some((_, Zone::Corner)) => mouse::Interaction::ResizingDiagonallyDown,
            Some((_, Zone::Close)) => mouse::Interaction::Pointer,
            None => mouse::Interaction::default(),
        }
    }
}

/// The note at the top, with a way out for the mouse.
pub fn banner<'a>(p: &'static Palette) -> El<'a, Ar> {
    let bar = row![
        text("Drag to move · Resize from a corner").font(crate::theme::ui()).size(13).color(p.text),
        kit::key("Add widget", Key::Ghost, Some(Ar::OpenPanel), p),
        kit::key("Done", Key::Signal, Some(Ar::Done), p),
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    container(bar)
        .height(40)
        .align_y(Alignment::Center)
        .style(move |_| container::Style { background: Some(p.panel.into()), ..Default::default() })
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .into()
}

/// Drag the icon or title onto the desktop, or use Add for automatic placement.
pub fn panel<'a>(entries: &[Entry], confirm: Option<&str>, p: &'static Palette) -> El<'a, Ar> {
    let mut list = column![].spacing(8);
    if entries.is_empty() {
        list = list.push(text("No widgets available.").size(14).color(p.muted));
    }
    for e in entries {
        let mut name = column![
            text(e.title.clone()).font(label_bold()).size(14).color(p.text).wrapping(text::Wrapping::WordOrGlyph)
        ]
        .width(Length::Fill);
        if e.hidden {
            name = name.push(text("Hidden").size(12).color(p.muted));
        }
        let identity =
            row![kit::widget_mark(&e.id, p), name].spacing(12).width(Length::Fill).align_y(Alignment::Center);
        let identity = mouse_area(identity).on_press(Ar::StartAdd(e.id.clone())).interaction(mouse::Interaction::Grab);
        let mut item = row![identity].spacing(4).align_y(Alignment::Center).width(Length::Fill);
        if e.hidden {
            item = item.push(kit::icon_button(kit::Icon::Trash, "Delete widget", Some(Ar::AskDelete(e.id.clone())), p));
        }
        item = item.push(kit::icon_button(kit::Icon::Plus, "Add widget", Some(Ar::Add(e.id.clone())), p));
        list = list.push(item);
        if e.hidden && confirm == Some(e.id.as_str()) {
            list = list.push(
                row![
                    kit::key("Delete permanently", Key::Solid, Some(Ar::Delete(e.id.clone())), p),
                    kit::key("Cancel", Key::Ghost, Some(Ar::CancelDelete), p)
                ]
                .spacing(6)
                .wrap(),
            );
        }
    }
    let head = row![
        text("Widget library").font(crate::theme::ui_bold()).size(18).color(p.text),
        Space::new().width(Length::Fill),
        kit::icon_button(kit::Icon::Close, "Close", Some(Ar::ClosePanel), p)
    ]
    .align_y(Alignment::Center);
    let body = column![
        head,
        text("Drag to place or use + to add.").size(13).color(p.muted),
        kit::rule(p.line),
        crate::kit::scroll(list).height(Length::Fill)
    ]
    .spacing(12);
    let card = kit::panel(container(body).padding(16).width(340).height(Length::Fill), p.panel, p.line_strong);
    container(mouse_area(card).on_press(Ar::Noop))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .padding(Padding { top: 120.0, right: 24.0, bottom: 64.0, left: 0.0 })
        .into()
}

// A drop at the foot of the first screen must keep its column. Otherwise
// load_placed_in treats it as unplaced and moves it to the first free slot.
pub(super) fn settle_drop(mut rects: Vec<Cells>, i: usize, b: Bounds, room: Bounds) -> Vec<Cells> {
    let Some(anchor) = rects.get_mut(i) else { return rects };
    let below = b.rows as i32;
    let above = b.bottom_cell - anchor.h as i32;
    if anchor.y > above && anchor.y < below {
        anchor.y = if above >= b.top_cell && anchor.y - above <= below - anchor.y { above } else { below };
    }
    // Include the Ask strip as occupied so displaced neighbours avoid it too.
    rects.push(Cells { x: 0, y: b.bottom_cell, w: b.cols, h: (below - b.bottom_cell).max(0) as u32 });
    let bottom = room.bottom_cell.max(below) + rects.iter().map(|r| r.h as i32).sum::<i32>();
    let mut settled = grid::settle(&rects, i, room.cols as i32, room.top_cell, bottom);
    settled.pop();
    settled
}

#[cfg(test)]
mod tests {
    use super::*;
    const B: Bounds = Bounds { cols: 27, rows: 19, top_cell: 1, bottom_cell: 16 };

    #[test]
    fn moving_near_ask_keeps_column_and_reflows_neighbours() {
        let tile = Cells { x: 9, y: 13, w: 8, h: 4 };
        let result = settle_drop(vec![tile, Cells { y: 12, ..tile }], 0, B, B);
        assert_eq!(result[0], Cells { y: 12, ..tile });
        assert!(!result[0].overlaps(result[1]));
        assert!(result[1].y + 4 <= 16 || result[1].y >= 19);
        assert_eq!(settle_drop(result.clone(), 0, B, B), result);
    }

    #[test]
    fn drop_past_the_strip_is_still_reachable_below_the_fold() {
        let tile = Cells { x: 7, y: 18, w: 8, h: 4 };
        assert_eq!(settle_drop(vec![tile], 0, B, B), [Cells { y: 19, ..tile }]);
        let lower = Cells { y: 34, ..tile };
        assert_eq!(settle_drop(vec![lower], 0, B, B), [lower]);
    }

    #[test]
    fn the_panel_builds_for_hidden_and_built_in_rows() {
        let e = vec![
            Entry { id: "a".into(), title: "Alpha".into(), kind: "declarative", w: 8, h: 4, hidden: true },
            Entry { id: "clock".into(), title: "Clock".into(), kind: "declarative", w: 8, h: 4, hidden: false },
        ];
        let _ = panel(&e, Some("a"), &crate::theme::DARK);
        let _ = panel(&[], None, &crate::theme::LIGHT);
        let _ = banner(&crate::theme::DARK);
    }
}
