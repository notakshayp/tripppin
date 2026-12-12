//! Arrange mode's drawing and pointer handling: a full-screen canvas with a frame per widget (drag
//! to move on the 40 px grid, corner to resize, x to hide), a note with DONE and ADD WIDGET, and
//! the ADD WIDGET panel that lists hidden and built-in widgets.

use crate::kit::{self, El, Key};
use crate::theme::Caps;
use crate::theme::{Palette, label_bold};
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Frame as Cv, Path, Stroke, Text};
use iced::widget::text::Alignment as TextAlign;
use iced::widget::{Space, column, container, mouse_area, row, scrollable, text};
use iced::{Alignment, Background, Border, Length, Padding, Pixels, Point, Rectangle, Renderer, Size, Theme};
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
    /// A frame was dragged to this place or size (the host checks it is free).
    Drag(usize, Cells),
    /// The pointer was let go after a move or a resize.
    Drop(usize),
    /// The x was clicked.
    Hide(usize),
    Done,
    OpenPanel,
    ClosePanel,
    Add(String),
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
        let off = self.scroll as f32;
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
                let at = at?;
                let rects: Vec<Cells> = self.frames.iter().map(|f| f.cells).collect();
                let (i, z) = grid::hit(&rects, f64::from(at.x), f64::from(at.y))?;
                st.held = Some((i, z, rects[i], at));
                st.moved = false;
                Some(canvas::Action::request_redraw().and_capture())
            }
            Mouse(mouse::Event::CursorMoved { .. }) => {
                let (i, z, start, from) = st.held?;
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
                Some(canvas::Action::publish(Ar::Drag(i, target)).and_capture())
            }
            Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let (i, z, ..) = st.held.take()?;
                let msg = match z {
                    Zone::Close if !st.moved => Ar::Hide(i),
                    Zone::Close => return None,
                    _ => Ar::Drop(i),
                };
                Some(canvas::Action::publish(msg).and_capture())
            }
            _ => None,
        }
    }

    fn draw(&self, st: &Grab, renderer: &Renderer, _: &Theme, area: Rectangle, _: Cursor) -> Vec<canvas::Geometry> {
        let mut f = Cv::new(renderer, area.size());
        let p = self.p;
        for (i, fr) in self.frames.iter().enumerate() {
            let (x, y, w, h) = fr.cells.px();
            let (x, y, w, h) = (x as f32, (y - self.scroll) as f32, w as f32, h as f32);
            let held = st.held.is_some_and(|(j, ..)| j == i);
            let rect = Path::rectangle(Point::new(x, y), Size::new(w, h));
            f.fill(&rect, iced::Color { a: if held { 0.10 } else { 0.03 }, ..p.signal });
            f.stroke(&rect, Stroke::default().with_color(p.signal).with_width(2.0));
            // The name tag, the x and the corner grip.
            let tag = fr.title.caps();
            let tw = (tag.chars().count() as f32 * 6.6 + 12.0).min(w - HANDLE as f32);
            f.fill_rectangle(Point::new(x, y), Size::new(tw.max(0.0), 18.0), p.signal);
            f.fill_text(Text {
                content: tag,
                position: Point::new(x + 6.0, y + 2.0),
                color: p.on_signal,
                size: Pixels(11.0),
                font: label_bold(),
                ..Text::default()
            });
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
    let note = kit::mono(
        "ARRANGING WIDGETS  \u{b7}  DRAG TO MOVE  \u{b7}  CORNER TO RESIZE  \u{b7}  ESC TO FINISH",
        11.0,
        p.text,
    );
    let bar = row![
        note,
        kit::key("+ ADD WIDGET", Key::Ghost, Some(Ar::OpenPanel), p),
        kit::key("DONE", Key::Signal, Some(Ar::Done), p),
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    container(kit::panel(container(bar).padding([8, 14]), p.panel, p.line_strong))
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .padding(Padding { top: 56.0, ..Padding::ZERO })
        .into()
}

fn thumb<'a>(e: &Entry, p: &'static Palette) -> El<'a, Ar> {
    let (w, h) = (e.w as f32 * 5.0, e.h as f32 * 5.0);
    let initials: String = e.title.chars().take(2).collect::<String>().caps();
    container(kit::mono(initials, 11.0, p.muted))
        .width(w)
        .height(h)
        .center_x(w)
        .center_y(h)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.inset)),
            border: Border { color: p.line_strong, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .into()
}

/// The ADD WIDGET panel: what is hidden or built in, with ADD and (for hidden ones) a trash key
/// that asks before it deletes the widget for good.
pub fn panel<'a>(entries: &[Entry], confirm: Option<&str>, p: &'static Palette) -> El<'a, Ar> {
    let mut list = column![].spacing(10);
    if entries.is_empty() {
        list = list.push(kit::mono("NOTHING HIDDEN \u{b7} EVERYTHING IS ON THE DESKTOP", 11.0, p.muted));
    }
    for e in entries {
        let what = format!("{} \u{b7} {}x{} \u{b7} {}", e.kind, e.w, e.h, if e.hidden { "hidden" } else { "built in" });
        let mut r = row![
            thumb(e, p),
            column![
                text(crate::theme::shown(e.title.clone())).font(label_bold()).size(13.0).color(p.text),
                kit::mono(what.caps(), 10.0, p.muted)
            ]
            .spacing(4)
            .width(Length::Fill),
            kit::key("ADD", Key::Signal, Some(Ar::Add(e.id.clone())), p),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if e.hidden {
            r = if confirm == Some(e.id.as_str()) {
                r.push(kit::key("DELETE?", Key::Solid, Some(Ar::Delete(e.id.clone())), p)).push(kit::key(
                    "NO",
                    Key::Ghost,
                    Some(Ar::CancelDelete),
                    p,
                ))
            } else {
                r.push(kit::key("TRASH", Key::Ghost, Some(Ar::AskDelete(e.id.clone())), p))
            };
        }
        list = list.push(r);
    }
    let head = row![
        kit::mono("ADD WIDGET", 12.0, p.text),
        Space::new().width(Length::Fill),
        kit::key("CLOSE", Key::Ghost, Some(Ar::ClosePanel), p)
    ]
    .align_y(Alignment::Center);
    let body = column![head, kit::rule(p.line), scrollable(list).height(Length::Fill)].spacing(12);
    let card = kit::panel(container(body).padding(16).width(380).height(Length::Fill), p.inset, p.text);
    // Swallows clicks so they do not start a drag on a frame underneath.
    container(mouse_area(card).on_press(Ar::Noop))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .padding(Padding { top: 110.0, right: 24.0, bottom: 110.0, left: 0.0 })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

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
