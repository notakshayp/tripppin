//! The handles a widget shows when the pointer is over it, no arrange mode needed: a strip along
//! the top (drag to move, x to remove) and a signal-coloured corner (drag to resize). Dragging
//! snaps to the 40 px grid, live; the new place and size are saved on release.
//!
//! The surface itself moves while it is dragged, so the pointer is read from Hyprland (absolute
//! screen position, sampled every frame) rather than from the surface's own coordinates. While
//! dragging, the widget's surface is lifted to the top layer so nothing covers it.

use crate::grid::{self, Cells, Zone};
use crate::host::{self, Host};
use crate::policy;
use gtk::prelude::*;
use gtk4 as gtk;
use gtk4_layer_shell::{Layer, LayerShell};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::rc::{Rc, Weak};
use std::time::Duration;
use trip::diag;
use webkit6::{WebView, glib};

/// The strip's height and the corner's size, in pixels.
const STRIP: i32 = 18;

thread_local! {
    /// The strip labels with their titles, so a change of Letter case can redraw them.
    static LABELS: RefCell<Vec<(gtk::glib::WeakRef<gtk::Label>, String)>> = const { RefCell::new(Vec::new()) };
}

fn upper() -> bool {
    policy::upper_of(&std::fs::read_to_string(trip::paths::config_dir().join("appearance.json")).unwrap_or_default())
}

fn cased(title: &str) -> String {
    if upper() { title.to_uppercase() } else { title.to_string() }
}

/// Sets every strip label to the saved Letter case.
pub fn recase() {
    LABELS.with(|l| {
        l.borrow_mut().retain(|(w, t)| {
            let Some(w) = w.upgrade() else { return false };
            w.set_text(&cased(t));
            true
        })
    });
}
const GRIP: i32 = 14;

/// The pointer's place on the screen, from Hyprland.
pub fn cursor() -> Option<(f64, f64)> {
    let path = std::path::Path::new(&std::env::var_os("XDG_RUNTIME_DIR")?)
        .join("hypr")
        .join(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?)
        .join(".socket.sock");
    let mut s = std::os::unix::net::UnixStream::connect(path).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(200))).ok()?;
    s.write_all(b"j/cursorpos").ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    let v: serde_json::Value = serde_json::from_str(&out).ok()?;
    Some((v["x"].as_f64()?, v["y"].as_f64()?))
}

/// The screen's work area in cells (`cols, bottom`) from cached bounds (zero subprocess spawns).
pub fn screen_cells(host: &Host, win: &gtk::Window) -> (i32, i32) {
    let b = host.bounds();
    let c = trip::webwidget::CELL as i32;
    let geo = WidgetExt::display(win)
        .monitors()
        .item(0)
        .and_then(|m| m.downcast::<gtk::gdk::Monitor>().ok())
        .map(|m| m.geometry());
    match geo {
        Some(g) if g.width() > 0 => {
            let cols = g.width() / c;
            let rows = g.height() / c;
            let reserved_bottom = (b.rows as i32 - b.bottom_cell).max(0);
            (cols, (rows - reserved_bottom).max(b.top_cell + trip::webwidget::MIN_H as i32).max(host.bottom()))
        }
        _ => (b.cols as i32, host.bottom()),
    }
}

struct Drag {
    zone: Zone,
    start: Cells,
    from: (f64, f64),
    moved: bool,
    timer: Option<glib::SourceId>,
}

/// Wraps `view` with the hover handles and hooks the drags.
pub fn wrap(host: &Rc<Host>, id: &str, title: &str, win: &gtk::Window, view: &WebView) -> gtk::Overlay {
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(view));

    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    strip.add_css_class("tw-strip");
    strip.set_halign(gtk::Align::Fill);
    strip.set_valign(gtk::Align::Start);
    strip.set_size_request(-1, STRIP);
    let label = gtk::Label::new(Some(&cased(title)));
    LABELS.with(|l| l.borrow_mut().push((label.downgrade(), title.to_string())));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.add_css_class("tw-striptext");
    let close = gtk::Label::new(Some("\u{d7}"));
    close.add_css_class("tw-x");
    close.set_size_request(STRIP + 6, STRIP);
    strip.append(&label);
    strip.append(&close);

    let grip = gtk::Box::new(gtk::Orientation::Vertical, 0);
    grip.add_css_class("tw-handle");
    grip.set_halign(gtk::Align::End);
    grip.set_valign(gtk::Align::End);
    grip.set_size_request(GRIP, GRIP);
    for w in [strip.upcast_ref::<gtk::Widget>(), grip.upcast_ref()] {
        w.set_visible(false);
        overlay.add_overlay(w);
    }

    let dragging = Rc::new(RefCell::new(false));
    // Whether the pointer is over the widget (it may still be, when a drag ends).
    let inside = Rc::new(std::cell::Cell::new(false));
    let hover = gtk::EventControllerMotion::new();
    hover.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let (s2, g2, i2) = (strip.clone(), grip.clone(), inside.clone());
        hover.connect_enter(move |_, _, _| {
            i2.set(true);
            s2.set_visible(true);
            g2.set_visible(true);
        });
        let (strip, grip, dragging, i2) = (strip.clone(), grip.clone(), dragging.clone(), inside.clone());
        hover.connect_leave(move |_| {
            i2.set(false);
            if !*dragging.borrow() {
                strip.set_visible(false);
                grip.set_visible(false);
            }
        });
    }
    overlay.add_controller(hover);

    let state: Rc<RefCell<Option<Drag>>> = Rc::new(RefCell::new(None));
    for (w, zone_of) in [(strip.upcast_ref::<gtk::Widget>(), None), (grip.upcast_ref(), Some(Zone::Corner))] {
        let g = gtk::GestureDrag::new();
        g.set_button(1);
        {
            let (host, state, id, win, dragging, strip, close) = (
                Rc::downgrade(host),
                state.clone(),
                id.to_string(),
                win.clone(),
                dragging.clone(),
                strip.clone(),
                close.clone(),
            );
            g.connect_drag_begin(move |_, x, _| {
                let Some(h) = host.upgrade() else { return };
                let Some(live) = h.live.borrow().get(&id).cloned() else { return };
                let zone = zone_of.unwrap_or(if x >= (strip.width() - close.width()) as f64 {
                    Zone::Close
                } else {
                    Zone::Body
                });
                *dragging.borrow_mut() = true;
                win.set_layer(Layer::Top);
                let start = host::cells(&live.meta.borrow());
                let from = cursor().unwrap_or((0.0, 0.0));
                let timer = (zone != Zone::Close).then(|| {
                    let (host, state, id, win) = (Rc::downgrade(&h), state.clone(), id.clone(), win.clone());
                    glib::timeout_add_local(Duration::from_millis(16), move || {
                        follow(&host, &state, &id, &win);
                        glib::ControlFlow::Continue
                    })
                });
                *state.borrow_mut() = Some(Drag { zone, start, from, moved: false, timer });
            });
        }
        {
            let (host, state, id, win, dragging, strip, grip, inside) = (
                Rc::downgrade(host),
                state.clone(),
                id.to_string(),
                win.clone(),
                dragging.clone(),
                strip.clone(),
                grip.clone(),
                inside.clone(),
            );
            g.connect_drag_end(move |_, dx, dy| {
                let Some(d) = state.borrow_mut().take() else { return };
                if let Some(t) = d.timer {
                    t.remove();
                }
                *dragging.borrow_mut() = false;
                win.set_layer(Layer::Bottom);
                strip.set_visible(inside.get());
                grip.set_visible(inside.get());
                let Some(h) = host.upgrade() else { return };
                if d.zone == Zone::Close {
                    // A click on the x, not a drag that ended on it.
                    if dx.abs() < 6.0 && dy.abs() < 6.0 {
                        h.remove(&id);
                    }
                    return;
                }
                if let Some(live) = h.live.borrow().get(&id) {
                    let c = host::cells(&live.meta.borrow());
                    if d.moved {
                        h.save_geometry(&id, c);
                    }
                }
            });
        }
        w.add_controller(g);
    }
    overlay
}

/// One frame of a drag: where the pointer is now, and the snapped place or size it means.
fn follow(host: &Weak<Host>, state: &Rc<RefCell<Option<Drag>>>, id: &str, win: &gtk::Window) {
    let _span = diag::Span::start("widgets", "chrome_follow", id, 10);
    let Some(h) = host.upgrade() else { return };
    let (zone, start, from) = match state.borrow().as_ref() {
        Some(d) => (d.zone, d.start, d.from),
        None => return,
    };
    let Some((x, y)) = cursor() else { return };
    let (cols, rows) = screen_cells(&h, win);
    let (dx, dy) = (x - from.0, y - from.1);
    let target = match zone {
        Zone::Body => grid::moved(start, dx, dy, cols, rows),
        Zone::Corner => grid::resized(start, dx, dy, cols, rows),
        Zone::Close => return,
    };
    let live = h.live.borrow();
    let Some(me) = live.get(id) else { return };
    if host::cells(&me.meta.borrow()) == target {
        return;
    }
    if live.iter().any(|(k, l)| k != id && target.overlaps(host::cells(&l.meta.borrow()))) {
        return;
    }
    me.meta.borrow_mut().x = target.x;
    me.meta.borrow_mut().y = target.y;
    me.meta.borrow_mut().w = target.w;
    me.meta.borrow_mut().h = target.h;
    host::apply(me, target);
    if let Some(d) = state.borrow_mut().as_mut() {
        d.moved = true;
    }
}
