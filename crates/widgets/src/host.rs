//! The host: the widget surfaces, the custom `tripppin://` scheme that serves their files, the
//! folder watch, the live theme, and the Hyprland arrange event.

use crate::grid::Cells;
use crate::{arrange, bridge, builtins, chrome, policy};
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use trip::diag;
use trip::webwidget::{self, Bounds, Permissions, WebWidget};
use webkit6::prelude::*;
use webkit6::{NavigationPolicyDecision, PolicyDecisionType, UserContentManager, WebContext, WebView, gdk, gio, glib};

/// Every file of a widget folder with its modified time: a change means reload.
type Stamp = Vec<(String, Option<SystemTime>)>;

pub struct Live {
    pub win: gtk::Window,
    pub view: WebView,
    pub meta: RefCell<WebWidget>,
    perms: Rc<RefCell<Permissions>>,
    stamp: RefCell<Stamp>,
    timers: RefCell<Vec<glib::SourceId>>,
}

pub struct Host {
    ctx: WebContext,
    pub live: RefCell<HashMap<String, Rc<Live>>>,
    pub canvas: RefCell<Option<Rc<arrange::Canvas>>>,
    css: gtk::CssProvider,
    theme: Cell<&'static str>,
    signal: Cell<usize>,
    bounds: Cell<Bounds>,
}

fn theme_css(theme: &str, signal: usize) -> String {
    let (sig, on_sig) = policy::signal_colors(theme, signal);
    let light = theme == "light";
    let stage = if light { "rgba(230, 227, 220, 0.92)" } else { "rgba(16, 16, 16, 0.92)" };
    let banner_bg = if light { "#f4f2ed" } else { "#151515" };
    let banner_bd = if light { "#b3aea4" } else { "#3a3a3a" };
    let banner_fg = if light { "#121212" } else { "#e8e4dc" };
    format!(
        "window.tw {{ background: transparent; }}\n\
         window.tw-stage {{ background: {stage}; }}\n\
         window.tw-canvas {{ background: transparent; }}\n\
         .tw-strip {{ background: {sig}; }}\n\
         .tw-striptext {{ color: {on_sig}; font: 700 10px monospace; padding: 0 8px; }}\n\
         .tw-strip .tw-x {{ color: {on_sig}; font: 700 14px monospace; }}\n\
         .tw-handle {{ background: {sig}; border: 1px solid {on_sig}; }}\n\
         .tw-frame {{ border: 2px solid {sig}; background: alpha({sig}, 0.08); }}\n\
         .tw-tag {{ background: {sig}; color: {on_sig}; font: 600 10px monospace; padding: 2px 6px; }}\n\
         .tw-x {{ background: {sig}; color: {on_sig}; font: 700 16px monospace; padding: 0 8px; margin: 2px; }}\n\
         .tw-grip {{ background: {sig}; min-width: 16px; min-height: 16px; margin: 2px; }}\n\
         .tw-banner {{ background: {banner_bg}; border: 1px solid {banner_bd}; padding: 8px 14px; color: {banner_fg}; font: 600 11px monospace; }}\n\
         .tw-banner button {{ background: {sig}; color: {on_sig}; border: 0; border-radius: 0; padding: 4px 12px; font: 700 11px monospace; }}\n"
    )
}

fn current_look() -> (&'static str, usize) {
    let raw = std::fs::read_to_string(trip::paths::config_dir().join("appearance.json")).unwrap_or_default();
    policy::look_of(&raw)
}

fn theme_js(theme: &str, signal: usize) -> String {
    let (sig, on_sig) = policy::signal_colors(theme, signal);
    format!("window.tripppin&&tripppin._theme('{theme}','{sig}','{on_sig}')")
}

fn stamp_of(id: &str) -> Stamp {
    let mut out: Stamp = std::fs::read_dir(webwidget::dir_of(id))
        .map(|d| {
            d.flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| (e.file_name().to_string_lossy().into_owned(), e.metadata().and_then(|m| m.modified()).ok()))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// What the `tripppin://<id>/<path>` scheme answers with.
fn serve(uri: &str, theme: &str, signal: usize) -> Option<(Vec<u8>, &'static str)> {
    let rest = uri.strip_prefix("tripppin://")?;
    let (id, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !webwidget::valid_id(id) {
        return None;
    }
    let rel = policy::safe_rel(path)?;
    if let Some(name) = rel.strip_prefix("_/") {
        return policy::asset(name).map(|b| (b.to_vec(), policy::content_type(name)));
    }
    let bytes = std::fs::read(webwidget::dir_of(id).join(&rel)).ok()?;
    if rel == "index.html" {
        let w = webwidget::read(id)?;
        let html = policy::inject(&String::from_utf8_lossy(&bytes), &policy::head(&w.permissions.net, theme, signal));
        return Some((html.into_bytes(), policy::content_type(&rel)));
    }
    Some((bytes, policy::content_type(&rel)))
}

impl Host {
    fn new(css: gtk::CssProvider) -> Rc<Host> {
        let (t0, s0) = current_look();
        let ctx = WebContext::new();
        if let Some(sm) = ctx.security_manager() {
            sm.register_uri_scheme_as_secure("tripppin");
            sm.register_uri_scheme_as_cors_enabled("tripppin");
        }
        ctx.register_uri_scheme("tripppin", |req| {
            let uri = req.uri().map(|s| s.to_string()).unwrap_or_default();
            let (t, s) = current_look();
            match serve(&uri, t, s) {
                Some((bytes, ct)) => {
                    let len = bytes.len() as i64;
                    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
                    req.finish(&stream, len, Some(ct));
                }
                None => req.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, "no such widget file")),
            }
        });
        css.load_from_string(&theme_css(t0, s0));
        if let Some(gs) = gtk::Settings::default() {
            gs.set_gtk_application_prefer_dark_theme(t0 == "dark");
        }
        Rc::new(Host {
            ctx,
            live: RefCell::new(HashMap::new()),
            canvas: RefCell::new(None),
            css,
            theme: Cell::new(t0),
            signal: Cell::new(s0),
            bounds: Cell::new(webwidget::desktop_bounds()),
        })
    }

    fn create(self: &Rc<Self>, meta: WebWidget) {
        let id = meta.id.clone();
        let perms = Rc::new(RefCell::new(meta.permissions.clone()));
        let ucm = UserContentManager::new();
        ucm.register_script_message_handler("trip", None);
        let view = WebView::builder().web_context(&self.ctx).user_content_manager(&ucm).build();
        view.set_background_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
        if let Some(s) = WebViewExt::settings(&view) {
            s.set_enable_developer_extras(false);
            s.set_enable_write_console_messages_to_stdout(true);
            s.set_enable_back_forward_navigation_gestures(false);
        }
        view.connect_context_menu(|_, _, _| true);
        // A widget page stays on its own files; links and new windows go nowhere (use tripppin.open).
        view.connect_decide_policy(|_, decision, kind| {
            if !matches!(kind, PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction) {
                return false;
            }
            let uri = decision
                .downcast_ref::<NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
                .and_then(|mut a| a.request())
                .and_then(|r| r.uri())
                .map(|u| u.to_string())
                .unwrap_or_default();
            if kind == PolicyDecisionType::NavigationAction && uri.starts_with("tripppin://") {
                return false;
            }
            decision.ignore();
            true
        });
        bridge::listen(&ucm, &view, &meta.title, perms.clone());

        let win = gtk::Window::new();
        win.set_decorated(false);
        win.add_css_class("tw");
        win.init_layer_shell();
        win.set_layer(if self.canvas.borrow().is_some() { Layer::Top } else { Layer::Bottom });
        win.set_namespace(Some("tripppin-widget"));
        win.set_anchor(Edge::Top, true);
        win.set_anchor(Edge::Left, true);
        win.set_exclusive_zone(-1);
        win.set_keyboard_mode(KeyboardMode::OnDemand);
        win.set_child(Some(&chrome::wrap(self, &id, &meta.title, &win, &view)));

        let live = Rc::new(Live {
            win,
            view,
            meta: RefCell::new(meta),
            perms,
            stamp: RefCell::new(stamp_of(&id)),
            timers: RefCell::new(Vec::new()),
        });
        let b = self.bounds.get();
        apply(&live, cells(&live.meta.borrow()).clamp_in(b.cols as i32, b.top_cell, b.bottom_cell));
        {
            let (l, host_w) = (Rc::downgrade(&live), Rc::downgrade(self));
            live.view.connect_load_changed(move |_, ev| {
                if ev == webkit6::LoadEvent::Finished
                    && let Some(l) = l.upgrade()
                {
                    if let Some(h) = host_w.upgrade() {
                        bridge::js(&l.view, &theme_js(h.theme.get(), h.signal.get()));
                    }
                    bridge::start_sources(&l.view, &l.perms.borrow(), l.meta.borrow().refresh_secs, &l.timers);
                }
            });
        }
        {
            let wid = id.clone();
            let restarts = Rc::new(RefCell::new((0u8, Instant::now())));
            live.view.connect_web_process_terminated(move |view, reason| {
                eprintln!("tripppin-widgets: web process terminated for {wid}: {reason:?}");
                diag::log("widgets", "WEB", "process_terminated", &format!("id={wid} reason={reason:?}"));
                let mut state = restarts.borrow_mut();
                if state.1.elapsed() > Duration::from_secs(60) {
                    state.0 = 0;
                }
                state.1 = Instant::now();
                if state.0 >= 3 {
                    eprintln!("tripppin-widgets: too many web process crashes for {wid}; giving up");
                    return;
                }
                state.0 += 1;
                let v = view.downgrade();
                glib::timeout_add_local_once(Duration::from_millis(500), move || {
                    if let Some(v) = v.upgrade() {
                        v.reload();
                    }
                });
            });
        }
        live.view.load_uri(&format!("tripppin://{id}/index.html"));
        live.win.present();
        self.live.borrow_mut().insert(id, live);
    }

    fn destroy(&self, id: &str) {
        if let Some(l) = self.live.borrow_mut().remove(id) {
            for t in l.timers.borrow_mut().drain(..) {
                t.remove();
            }
            l.win.destroy();
        }
    }

    /// Notices added, removed and changed widget folders and theme updates without blocking on
    /// compositor subprocesses.
    fn sync(self: &Rc<Self>) {
        let _span = diag::Span::start("widgets", "sync", "", 20);
        let b = self.bounds.get();
        let want = webwidget::load_placed_in(b);
        let gone: Vec<String> =
            self.live.borrow().keys().filter(|id| !want.iter().any(|w| &w.id == *id)).cloned().collect();
        for id in gone {
            self.destroy(&id);
            if let Some(c) = self.canvas.borrow().as_ref() {
                c.forget(&id);
            }
        }
        for w in want {
            let live = self.live.borrow().get(&w.id).cloned();
            let Some(live) = live else {
                self.create(w);
                continue;
            };
            let st = stamp_of(&w.id);
            if *live.stamp.borrow() == st {
                continue;
            }
            // Only widget.json changed, or the page too?
            let json_only = {
                let strip = |s: &Stamp| s.iter().filter(|(n, _)| n != "widget.json").cloned().collect::<Stamp>();
                strip(&st) == strip(&live.stamp.borrow())
            };
            *live.stamp.borrow_mut() = st;
            let old = live.meta.replace(w.clone());
            apply(&live, cells(&w).clamp_in(b.cols as i32, b.top_cell, b.bottom_cell));
            if !json_only || old.permissions != w.permissions || old.refresh_secs != w.refresh_secs {
                *live.perms.borrow_mut() = w.permissions.clone();
                live.view.reload();
            }
        }
        self.apply_look(false);
    }

    /// Re-reads `appearance.json` and updates GTK CSS, the arrange stage, and all live widgets.
    pub fn apply_look(&self, force: bool) {
        let (t, s) = current_look();
        if !force && t == self.theme.get() && s == self.signal.get() {
            return;
        }
        self.theme.set(t);
        self.signal.set(s);
        diag::log("widgets", "THEME", "apply", &format!("{t} sig={s}"));
        self.css.load_from_string(&theme_css(t, s));
        if let Some(gs) = gtk::Settings::default() {
            gs.set_gtk_application_prefer_dark_theme(t == "dark");
        }
        let code = theme_js(t, s);
        for l in self.live.borrow().values() {
            bridge::js(&l.view, &code);
        }
    }

    /// Writes a widget's new place and size to its `widget.json`.
    pub fn save_geometry(&self, id: &str, c: Cells) {
        let Some(live) = self.live.borrow().get(id).cloned() else { return };
        let mut m = live.meta.borrow().clone();
        (m.x, m.y, m.w, m.h) = (c.x, c.y, c.w, c.h);
        if webwidget::save(&m).is_ok() {
            *live.meta.borrow_mut() = m;
            *live.stamp.borrow_mut() = stamp_of(id);
        }
    }

    pub fn remove(&self, id: &str) {
        if webwidget::remove(id) {
            self.destroy(id);
        }
    }

    pub fn toggle_arrange(self: &Rc<Self>) {
        if self.canvas.borrow().is_some() {
            arrange::leave(self);
        } else {
            arrange::enter(self);
        }
    }

    pub fn bounds(&self) -> Bounds {
        self.bounds.get()
    }

    /// Moves every live widget surface to `layer` (raised while arranging, bottom normally).
    pub fn set_layer(&self, layer: Layer) {
        for live in self.live.borrow().values() {
            live.win.set_layer(layer);
        }
    }

    /// Updates cached monitor bounds from a background event and reclamps live widgets if needed.
    fn update_bounds(&self, b: Bounds) {
        if b == self.bounds.get() {
            return;
        }
        self.bounds.set(b);
        diag::log(
            "widgets",
            "BOUNDS",
            "update",
            &format!("cols={} rows={} top={} bottom={}", b.cols, b.rows, b.top_cell, b.bottom_cell),
        );
        for live in self.live.borrow().values() {
            apply(live, cells(&live.meta.borrow()).clamp_in(b.cols as i32, b.top_cell, b.bottom_cell));
        }
    }

    /// The widgets' places, clamped to the current work area, in drawing order.
    pub fn placed(&self) -> Vec<(String, String, Cells)> {
        let b = self.bounds.get();
        let mut all: Vec<(String, String, Cells)> = self
            .live
            .borrow()
            .values()
            .map(|l| {
                let m = l.meta.borrow();
                (m.id.clone(), m.title.clone(), cells(&m).clamp_in(b.cols as i32, b.top_cell, b.bottom_cell))
            })
            .collect();
        all.sort_by_key(|a| (a.2.y, a.2.x));
        all
    }
}

pub fn cells(w: &WebWidget) -> Cells {
    Cells { x: w.x, y: w.y, w: w.w, h: w.h }
}

/// Moves and sizes a widget's surface.
pub fn apply(live: &Live, c: Cells) {
    let (x, y, w, h) = c.px();
    live.win.set_margin(Edge::Left, x);
    live.win.set_margin(Edge::Top, y);
    live.win.set_default_size(w, h);
    live.view.set_size_request(w, h);
}

fn sock_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|r| Path::new(&r).join("tripppin-widgets.sock"))
}

/// Asks a running widget host to toggle arrange mode over `$XDG_RUNTIME_DIR/tripppin-widgets.sock`.
pub fn signal_arrange() -> bool {
    let Some(path) = sock_path() else { return false };
    for _ in 0..4 {
        if let Ok(mut s) = UnixStream::connect(&path) {
            return s.write_all(b"arrange\n").is_ok();
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    false
}

enum HostEvent {
    Arrange,
    Look,
    Bounds(Bounds),
}

/// Control socket requests (arrange toggle or live look reload from Settings / Shell).
fn sock_events(tx: async_channel::Sender<HostEvent>) {
    std::thread::spawn(move || {
        let Some(path) = sock_path() else { return };
        let _ = std::fs::remove_file(&path);
        let Ok(listener) = UnixListener::bind(&path) else { return };
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            let mut r = BufReader::new(stream);
            if r.read_line(&mut line).is_ok() {
                match line.trim() {
                    "arrange" => {
                        let _ = tx.send_blocking(HostEvent::Arrange);
                    }
                    "look" => {
                        let _ = tx.send_blocking(HostEvent::Look);
                    }
                    _ => {}
                }
            }
        }
    });
}

/// Lines from Hyprland's event socket: triggers arrange mode and refreshes monitor bounds off the
/// GTK main thread whenever monitors or config change.
fn hypr_events(tx: async_channel::Sender<HostEvent>) {
    std::thread::spawn(move || {
        use std::io::BufRead;
        loop {
            let path = std::env::var_os("XDG_RUNTIME_DIR")
                .zip(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE"))
                .map(|(run, sig)| std::path::Path::new(&run).join("hypr").join(sig).join(".socket2.sock"));
            if let Some(path) = path
                && let Ok(s) = std::os::unix::net::UnixStream::connect(path)
            {
                for line in std::io::BufReader::new(s).lines().map_while(Result::ok) {
                    let t = line.trim();
                    if t == "submap>>arrange" {
                        if tx.send_blocking(HostEvent::Arrange).is_err() {
                            return;
                        }
                    } else if t.starts_with("monitor") || t == "configreloaded>>" {
                        let b = webwidget::desktop_bounds();
                        if tx.send_blocking(HostEvent::Bounds(b)).is_err() {
                            return;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

pub fn run() -> ExitCode {
    let app = gtk::Application::builder().application_id("in.trippp.widgets").build();
    app.connect_activate(|app| {
        let Some(display) = gdk::Display::default() else { return };
        // Widgets are drawn for 96 dpi like the rest of the desktop; WebKit would otherwise scale pages by the
        // system font dpi (the whole page grew 1.6x on the laptop).
        if let Some(s) = gtk::Settings::default() {
            s.set_gtk_xft_dpi(96 * 1024);
        }
        let css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        builtins::ensure();
        let host = Host::new(css);
        let heartbeat = Arc::new(Mutex::new((Instant::now(), "init")));
        let hb_ui = heartbeat.clone();
        host.sync();
        let h = host.clone();
        glib::timeout_add_local(Duration::from_millis(1500), move || {
            if let Ok(mut state) = hb_ui.lock() {
                *state = (Instant::now(), "sync");
            }
            h.sync();
            if let Ok(mut state) = hb_ui.lock() {
                *state = (Instant::now(), "idle");
            }
            glib::ControlFlow::Continue
        });
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let stall = heartbeat.lock().ok().and_then(|s| {
                    let e = s.0.elapsed();
                    (e > Duration::from_secs(30)).then_some((e, s.1))
                });
                if let Some((elapsed, phase)) = stall {
                    diag::log(
                        "widgets",
                        "STALL",
                        "main_loop_stalled",
                        &format!("elapsed={:.1}s last_phase={phase}", elapsed.as_secs_f64()),
                    );
                    eprintln!(
                        "tripppin-widgets: main loop stalled >30s (last_phase={phase}); exiting for supervisor restart"
                    );
                    std::process::exit(1);
                }
            }
        });
        let (tx, rx) = async_channel::unbounded();
        sock_events(tx.clone());
        hypr_events(tx);
        let h = host.clone();
        glib::spawn_future_local(async move {
            while let Ok(ev) = rx.recv().await {
                match ev {
                    HostEvent::Arrange => h.toggle_arrange(),
                    HostEvent::Look => h.apply_look(true),
                    HostEvent::Bounds(b) => h.update_bounds(b),
                }
            }
        });
        // Note: do NOT install a GLib SIGUSR1 handler here; JavaScriptCore uses SIGUSR1
        // internally to suspend threads during GC and overwriting it deadlocks JSC.
        // Keep the host alive with no windows (every widget may have been removed).
        std::mem::forget(app.hold());
        std::mem::forget(host);
    });
    app.run_with_args::<&str>(&[]);
    ExitCode::SUCCESS
}
