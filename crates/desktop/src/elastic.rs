//! Elastic over-scroll: wrap a scrollable and the wheel can pull it a little past its ends; the
//! content follows less the further it goes (the rubber band) and springs back when the wheel
//! stops. It asks the scrollable inside where it is, so nothing else needs to know.

use crate::spring::{Spring, rubber};
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, Widget, operation::Scrollable, tree};
use iced::advanced::{Clipboard, Shell, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Vector};
use std::time::{Duration, Instant};

/// How long after the last wheel step the band lets go.
const LET_GO: Duration = Duration::from_millis(110);

pub struct Elastic<'a, M> {
    content: Element<'a, M>,
    wheel: Option<Box<dyn Fn(bool) -> M + 'a>>,
}

pub fn elastic<'a, M>(content: impl Into<Element<'a, M>>) -> Elastic<'a, M> {
    Elastic { content: content.into(), wheel: None }
}

/// Own scrolling for transcripts containing selectable text editors.
/// Only a user's gesture changes follow mode, never a layout notification.
pub fn transcript<'a, M>(content: impl Into<Element<'a, M>>, wheel: impl Fn(bool) -> M + 'a) -> Elastic<'a, M> {
    Elastic { content: content.into(), wheel: Some(Box::new(wheel)) }
}

struct State {
    /// How far the wheel has gone past the end (negative: past the top).
    over: f32,
    /// What shows: the rubber band of `over`, then the spring home.
    band: Spring,
    last: Option<Instant>,
}

impl Default for State {
    fn default() -> Self {
        State { over: 0.0, band: Spring::with(0.0, 0.4, 1.0), last: None }
    }
}

/// Finds the first scrollable inside and where it is scrolled to.
#[derive(Default)]
struct Probe {
    delta: Option<f32>,
    found: Option<(Rectangle, Rectangle, Vector)>,
}

impl Operation for Probe {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        if self.found.is_none() {
            operate(self);
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&iced::advanced::widget::Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        if self.found.is_none() {
            if let Some(y) = self.delta {
                state.scroll_by(iced::widget::scrollable::AbsoluteOffset { x: 0.0, y }, bounds, content);
            }
            self.found = Some((bounds, content, translation));
        }
    }
}

/// The wheel's step in content pixels (positive scrolls down), as iced's scrollable reads it.
fn step(d: &mouse::ScrollDelta) -> f32 {
    match *d {
        mouse::ScrollDelta::Lines { y, .. } => -y * 60.0,
        mouse::ScrollDelta::Pixels { y, .. } => -y,
    }
}

/// What a wheel step does to the over-scroll `over`: `Some(new)` when the band takes it, `None`
/// when the scrollable should. `top`/`bottom` say whether the content is at that end.
pub fn take(over: f32, dy: f32, top: bool, bottom: bool) -> Option<f32> {
    if over != 0.0 {
        // Already pulled: going on pulls further, going back eases it home first.
        let next = over + dy;
        return Some(if next.signum() != over.signum() { 0.0 } else { next });
    }
    ((dy < 0.0 && top) || (dy > 0.0 && bottom)).then_some(dy)
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Elastic<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        let child = self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(child.size(), vec![child])
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let st = tree.state.downcast_ref::<State>();
        let child = layout.children().next().unwrap_or(layout);
        let dy = -st.band.value;
        if dy.abs() < 0.25 {
            self.content.as_widget().draw(&tree.children[0], renderer, theme, style, child, cursor, viewport);
            return;
        }
        let bounds = layout.bounds();
        renderer.with_layer(bounds, |r| {
            r.with_translation(Vector::new(0.0, dy), |r| {
                self.content.as_widget().draw(&tree.children[0], r, theme, style, child, cursor, viewport);
            });
        });
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let child = layout.children().next().unwrap_or(layout);
        self.content.as_widget_mut().operate(&mut tree.children[0], child, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let child = layout.children().next().unwrap_or(layout);
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(layout.bounds()) => {
                let mut probe = Probe { delta: self.wheel.as_ref().map(|_| step(delta)), ..Probe::default() };
                self.content.as_widget_mut().operate(&mut tree.children[0], child, renderer, &mut probe);
                if let Some((b, c, t)) = probe.found {
                    let max = (c.height - b.height).max(0.0);
                    if let Some(wheel) = &self.wheel {
                        if max > 0.0 && step(delta) != 0.0 {
                            shell.publish(wheel(t.y + step(delta) < max - 2.0));
                            shell.capture_event();
                            shell.request_redraw();
                        }
                        return;
                    }
                    let st = tree.state.downcast_mut::<State>();
                    if let Some(over) = take(st.over, step(delta), t.y <= 0.5, t.y >= max - 0.5) {
                        st.over = over;
                        st.band.set(rubber(over, b.height));
                        st.last = Some(Instant::now());
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                }
            }
            Event::Window(iced::window::Event::RedrawRequested(now)) => {
                let st = tree.state.downcast_mut::<State>();
                if st.over != 0.0 && st.last.is_some_and(|l| now.saturating_duration_since(l) >= LET_GO) {
                    st.over = 0.0;
                    st.band.to(0.0);
                }
                st.band.tick(*now);
                if st.over != 0.0 || st.band.moving() {
                    shell.request_redraw();
                }
            }
            _ => {}
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            child,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let child = layout.children().next().unwrap_or(layout);
        self.content.as_widget().mouse_interaction(&tree.children[0], child, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        let child = layout.children().next().unwrap_or(layout);
        self.content.as_widget_mut().overlay(&mut tree.children[0], child, renderer, viewport, translation)
    }
}

impl<'a, M: 'a> From<Elastic<'a, M>> for Element<'a, M> {
    fn from(e: Elastic<'a, M>) -> Self {
        Element::new(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_band_takes_the_wheel_only_past_an_end() {
        assert_eq!(take(0.0, -40.0, true, false), Some(-40.0));
        assert_eq!(take(0.0, -40.0, false, false), None);
        assert_eq!(take(0.0, 40.0, true, false), None);
        assert_eq!(take(0.0, 40.0, false, true), Some(40.0));
        // Pulled: more pulls further, back eases it home and stops at zero.
        assert_eq!(take(-40.0, -20.0, true, false), Some(-60.0));
        assert_eq!(take(-40.0, 30.0, true, false), Some(-10.0));
        assert_eq!(take(-40.0, 90.0, true, false), Some(0.0));
    }
}
