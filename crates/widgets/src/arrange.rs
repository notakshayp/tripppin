//! Arrange mode: one transparent full-screen surface above the windows, with an orange frame per
//! widget. Drag a frame to move it (snapping to the 40 px grid), the corner to resize in cells, the
//! x to remove. The pointer is followed on this stationary surface, so the widgets underneath can
//! move freely while it is dragged. Esc or Done leaves.

use crate::grid::{self, Cells, Zone};
use crate::host::{self, Host};
use gtk::prelude::*;
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::Rc;
use trip::diag;

struct Frame {
    id: String,
    overlay: gtk::Overlay,
    cells: Cells,
}

pub struct Canvas {
    backdrop: gtk::Window,
    win: gtk::Window,
    fixed: gtk::Fixed,
    frames: RefCell<Vec<Frame>>,
}

impl Canvas {
    /// A widget went away (removed here, or its folder deleted).
    pub fn forget(&self, id: &str) {
        let mut frames = self.frames.borrow_mut();
        if let Some(i) = frames.iter().position(|f| f.id == id) {
            let f = frames.remove(i);
            self.fixed.remove(&f.overlay);
        }
    }
}

fn frame_for(title: &str, c: Cells) -> gtk::Overlay {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.add_css_class("tw-frame");
    let ov = gtk::Overlay::new();
    ov.set_overflow(gtk::Overflow::Hidden);
    ov.set_child(Some(&body));
    let tag = gtk::Label::new(Some(&title.to_uppercase()));
    tag.add_css_class("tw-tag");
    tag.set_ellipsize(gtk::pango::EllipsizeMode::End);
    tag.set_margin_end(28);
    tag.set_halign(gtk::Align::Start);
    tag.set_valign(gtk::Align::Start);
    let x = gtk::Label::new(Some("\u{d7}"));
    x.add_css_class("tw-x");
    x.set_halign(gtk::Align::End);
    x.set_valign(gtk::Align::Start);
    let grip = gtk::Box::new(gtk::Orientation::Vertical, 0);
    grip.add_css_class("tw-grip");
    grip.set_halign(gtk::Align::End);
    grip.set_valign(gtk::Align::End);
    for w in [tag.upcast_ref::<gtk::Widget>(), x.upcast_ref(), grip.upcast_ref()] {
        w.set_can_target(false);
        ov.add_overlay(w);
    }
    body.set_can_target(false);
    ov.set_can_target(false);
    let (_, _, w, h) = c.px();
    ov.set_size_request(w, h);
    ov
}

fn size_in_cells(win: &gtk::Window, host: &Host) -> (i32, i32, i32) {
    let b = host.bounds();
    let c = trip::webwidget::CELL as i32;
    let (w, h) = (win.width() / c, win.height() / c);
    if w > 0 && h > 0 {
        let bottom = (h - (b.rows as i32 - b.bottom_cell)).clamp(b.top_cell + trip::webwidget::MIN_H as i32, h);
        (w, b.top_cell, bottom)
    } else {
        (b.cols as i32, b.top_cell, b.bottom_cell)
    }
}

pub fn enter(host: &Rc<Host>) {
    diag::log("widgets", "ARRANGE", "enter", "");
    // Cover open app windows with a clean backdrop and raise live widgets above it so Win+W
    // opens an uncluttered widgets view instead of floating outlines over app windows.
    let backdrop = gtk::Window::new();
    backdrop.set_decorated(false);
    backdrop.add_css_class("tw");
    backdrop.add_css_class("tw-stage");
    backdrop.init_layer_shell();
    backdrop.set_layer(Layer::Top);
    backdrop.set_namespace(Some("tripppin-widgets-stage"));
    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        backdrop.set_anchor(e, true);
    }
    backdrop.set_exclusive_zone(-1);
    backdrop.set_keyboard_mode(KeyboardMode::None);
    backdrop.present();
    if let Some(d) = gtk::gdk::Display::default() {
        d.sync();
    }

    // Widgets enter Layer::Top after backdrop so they sit above app windows and the stage,
    // while the arrange canvas remains in Layer::Overlay above every widget.
    host.set_layer(Layer::Top);

    let win = gtk::Window::new();
    win.set_decorated(false);
    win.add_css_class("tw");
    win.add_css_class("tw-canvas");
    win.init_layer_shell();
    win.set_layer(Layer::Overlay);
    win.set_namespace(Some("tripppin-widgets-arrange"));
    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        win.set_anchor(e, true);
    }
    win.set_exclusive_zone(-1);
    win.set_keyboard_mode(KeyboardMode::Exclusive);

    let fixed = gtk::Fixed::new();
    let canvas = Rc::new(Canvas { backdrop, win: win.clone(), fixed: fixed.clone(), frames: RefCell::new(Vec::new()) });
    for (id, title, c) in host.placed() {
        let ov = frame_for(&title, c);
        let (x, y, _, _) = c.px();
        fixed.put(&ov, x as f64, y as f64);
        canvas.frames.borrow_mut().push(Frame { id, overlay: ov, cells: c });
    }

    // The note at the top, with a way out for the mouse.
    let banner = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    banner.add_css_class("tw-banner");
    banner.set_halign(gtk::Align::Center);
    banner.set_valign(gtk::Align::Start);
    banner.set_margin_top(56);
    banner.append(&gtk::Label::new(Some(
        "ARRANGING WIDGETS  \u{b7}  DRAG TO MOVE  \u{b7}  CORNER TO RESIZE  \u{b7}  ESC TO FINISH",
    )));
    let done = gtk::Button::with_label("DONE");
    banner.append(&done);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&fixed));
    overlay.add_overlay(&banner);
    win.set_child(Some(&overlay));

    {
        let hw = Rc::downgrade(host);
        done.connect_clicked(move |_| {
            if let Some(h) = hw.upgrade() {
                leave(&h);
            }
        });
        let hw = Rc::downgrade(host);
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        key.connect_key_pressed(move |_, k, _, _| {
            if k == gtk::gdk::Key::Escape
                && let Some(h) = hw.upgrade()
            {
                leave(&h);
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        win.add_controller(key);
    }

    // What is being dragged: the frame, which part, and where it started.
    let state: Rc<RefCell<Option<(usize, Zone, Cells)>>> = Rc::new(RefCell::new(None));
    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    {
        let (canvas, state) = (canvas.clone(), state.clone());
        drag.connect_drag_begin(move |_, x, y| {
            let frames = canvas.frames.borrow();
            let rects: Vec<Cells> = frames.iter().map(|f| f.cells).collect();
            *state.borrow_mut() = grid::hit(&rects, x, y).map(|(i, z)| (i, z, rects[i]));
        });
    }
    {
        let (canvas, state, host) = (canvas.clone(), state.clone(), Rc::downgrade(host));
        drag.connect_drag_update(move |_, dx, dy| {
            let Some((idx, zone, start)) = *state.borrow() else { return };
            let (cols, top, bottom) = host
                .upgrade()
                .map(|h| size_in_cells(&canvas.win, &h))
                .unwrap_or_else(|| (canvas.win.width() / 40, grid::TOP_CELL, canvas.win.height() / 40));
            let target = match zone {
                Zone::Body => grid::moved_in(start, dx, dy, cols, top, bottom),
                Zone::Corner => grid::resized_in(start, dx, dy, cols, bottom),
                Zone::Close => return,
            };
            let mut frames = canvas.frames.borrow_mut();
            if frames[idx].cells == target
                || frames.iter().enumerate().any(|(i, f)| i != idx && f.cells.overlaps(target))
            {
                return;
            }
            frames[idx].cells = target;
            let (x, y, w, h) = target.px();
            canvas.fixed.move_(&frames[idx].overlay, x as f64, y as f64);
            frames[idx].overlay.set_size_request(w, h);
            frames[idx].overlay.queue_draw();
            canvas.fixed.queue_draw();
        });
    }
    {
        let (canvas, state, host) = (canvas.clone(), state.clone(), Rc::downgrade(host));
        drag.connect_drag_end(move |_, dx, dy| {
            let Some((idx, zone, _)) = state.borrow_mut().take() else { return };
            let Some(h) = host.upgrade() else { return };
            let (id, cells) = {
                let frames = canvas.frames.borrow();
                (frames[idx].id.clone(), frames[idx].cells)
            };
            if zone == Zone::Close {
                // A click, not a drag that ended up on the x.
                if dx.abs() < 6.0 && dy.abs() < 6.0 {
                    diag::log("widgets", "ARRANGE", "remove", &id);
                    canvas.forget(&id);
                    h.remove(&id);
                }
            } else {
                if let Some(live) = h.live.borrow().get(&id) {
                    host::apply(live, cells);
                }
                diag::log(
                    "widgets",
                    "ARRANGE",
                    "commit",
                    &format!("id={id} x={} y={} w={} h={}", cells.x, cells.y, cells.w, cells.h),
                );
                h.save_geometry(&id, cells);
            }
            canvas.fixed.queue_draw();
        });
    }
    fixed.add_controller(drag);

    *host.canvas.borrow_mut() = Some(canvas);
    win.present();
}

pub fn leave(host: &Rc<Host>) {
    if let Some(c) = host.canvas.borrow_mut().take() {
        diag::log("widgets", "ARRANGE", "leave", "");
        c.win.destroy();
        c.backdrop.destroy();
        host.set_layer(Layer::Bottom);
    }
}
