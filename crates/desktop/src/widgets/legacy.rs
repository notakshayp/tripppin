//! The old GTK + WebKit host (`tripppin-widgets`) for `kind: web` widgets. It is started only while
//! at least one such widget is on the desktop and stopped when none remain, so a desktop of native
//! widgets never pays for a web engine.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Legacy {
    child: Option<Child>,
    started: Option<Instant>,
}

fn program() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("tripppin-widgets")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| "tripppin-widgets".into())
}

impl Legacy {
    /// Whether the host was started and has not been seen to end.
    pub fn is_running(&self) -> bool {
        self.child.is_some()
    }

    pub fn running(&mut self) -> bool {
        match self.child.as_mut().map(Child::try_wait) {
            Some(Ok(None)) => true,
            Some(_) => {
                self.child = None;
                false
            }
            None => false,
        }
    }

    /// Starts or stops the host to match whether any web widget is wanted.
    pub fn want(&mut self, on: bool) {
        let running = self.running();
        if on && !running {
            // A host that keeps dying is retried slowly.
            if self.started.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
                return;
            }
            self.started = Some(Instant::now());
            self.child = Command::new(program())
                .stdin(Stdio::null())
                .process_group(0)
                .spawn()
                .map_err(|e| eprintln!("tripppin-widgets: could not start the web widget host: {e}"))
                .ok();
        } else if !on && running {
            self.stop();
        }
    }

    /// Ends the host and the web processes it supervises (its whole process group).
    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let pid = c.id();
            let _ = Command::new("kill").args(["-TERM", "--", &format!("-{pid}")]).status();
            std::thread::spawn(move || {
                let _ = c.wait();
            });
            self.started = None;
        }
    }
}

impl Drop for Legacy {
    fn drop(&mut self) {
        self.stop();
    }
}
