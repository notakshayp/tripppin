//! Screensaver and lock timing (`~/.config/tripppin/idle.conf`) and the accent colours the
//! desktop and the logo screensaver share.

use std::path::PathBuf;

/// The accent ("signal") colours, in the order Settings → Appearance lists them.
pub const DEFAULT_SIGNAL: usize = 5;
pub const SIGNALS: [(&str, u32); 6] = [
    ("Signal orange", 0xff5a1f),
    ("Spark green", 0x3ddc84),
    ("Cobalt", 0x3b5bdb),
    ("Sodium", 0xfcc419),
    ("Bone", 0xe8e4dc),
    ("Mint", 0x89d7ae),
];

/// Minutes offered for the screensaver (0 = off).
pub const SAVER_CHOICES: [u32; 5] = [0, 2, 5, 10, 15];
/// Minutes offered for the lock (0 = off).
pub const LOCK_CHOICES: [u32; 5] = [0, 5, 10, 15, 30];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Idle {
    pub screensaver: u32,
    pub lock: u32,
}

impl Default for Idle {
    fn default() -> Self {
        Idle { screensaver: 5, lock: 10 }
    }
}

pub fn path() -> PathBuf {
    crate::paths::config_dir().join("idle.conf")
}

/// Reads `key=minutes` lines (valid shell, so the launcher can source the same file).
pub fn parse(s: &str) -> Idle {
    let mut i = Idle::default();
    for l in s.lines() {
        if let Some((k, v)) = l.split_once('=')
            && let Ok(n) = v.trim().parse::<u32>()
        {
            match k.trim() {
                "screensaver" => i.screensaver = n,
                "lock" => i.lock = n,
                _ => {}
            }
        }
    }
    i
}

pub fn load() -> Idle {
    std::fs::read_to_string(path()).map(|s| parse(&s)).unwrap_or_default()
}

pub fn save(i: Idle) {
    let _ = std::fs::create_dir_all(crate::paths::config_dir());
    let _ = std::fs::write(path(), format!("screensaver={}\nlock={}\n", i.screensaver, i.lock));
}

/// Restarts the idle watcher so new timeouts apply.
pub fn restart() {
    let _ =
        std::process::Command::new("sh").arg("-c").arg("setsid /usr/libexec/tripppin/idle >/dev/null 2>&1 &").status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_defaults() {
        assert_eq!(parse(""), Idle { screensaver: 5, lock: 10 });
        assert_eq!(parse("screensaver=0\nlock=30\n"), Idle { screensaver: 0, lock: 30 });
        assert_eq!(parse("screensaver=x\nbogus\n"), Idle::default());
    }
}
