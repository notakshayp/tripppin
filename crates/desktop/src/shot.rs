//! `--shot FILE`: draw the window once, save it as a PNG and quit. For previews and docs.

use iced::Task;
use iced::window;

static TARGET: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Asks for a capture to `path` (from `--shot`).
pub fn set(path: std::path::PathBuf) {
    let _ = TARGET.set(path);
}

/// Where to save, when a capture was asked for.
pub fn target() -> Option<std::path::PathBuf> {
    TARGET.get().cloned()
}

/// A task that waits for the first frames, then captures the window and hands it to `done`.
pub fn take<M: Send + 'static>(done: fn(window::Screenshot) -> M) -> Task<M> {
    if target().is_none() {
        return Task::none();
    }
    Task::future(async {
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let _ = tx.send(());
        });
        let _ = rx.await;
    })
    .then(|_| window::latest())
    .then(move |id| match id {
        Some(id) => window::screenshot(id).map(done),
        None => Task::none(),
    })
}

/// Saves the capture and ends the program.
pub fn save<M: 'static>(s: window::Screenshot) -> Task<M> {
    if let Some(path) = target() {
        let file = std::fs::File::create(&path).map(std::io::BufWriter::new);
        if let Ok(w) = file {
            let mut enc = png::Encoder::new(w, s.size.width, s.size.height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            if let Ok(mut w) = enc.write_header() {
                let _ = w.write_image_data(&s.rgba);
            }
        }
    }
    iced::exit()
}
