//! Settings survive a reboot: what a page saves is written to settings.conf, and the session's
//! `ensure()` brings the file back from the saved JSON when it is gone or stale.
//! Runs in a child process with its own home (environment variables can't be changed safely
//! inside a running test).

use super::persist::{self, Screens};

fn isolated(name: &str, body: impl FnOnce()) {
    if std::env::var_os("TRIP_PERSIST_CHILD").is_some() {
        body();
        return;
    }
    let home = std::env::temp_dir().join(format!("trip-persist-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("settings::persist_tests::{name}"), "--nocapture", "--test-threads=1"])
        .env("TRIP_PERSIST_CHILD", "1")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&home);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn settings_written_before_a_reboot_are_there_after_it() {
    isolated("settings_written_before_a_reboot_are_there_after_it", || {
        let mut s = Screens::default();
        s.set_scale(["eDP-1"], 1.5);
        s.set_mode(["HDMI-A-1"], "1920x1080@60", 1.0);
        s.save();
        persist::write();
        let before = std::fs::read_to_string(persist::path()).unwrap();
        assert!(before.contains("monitor = eDP-1, preferred, auto, 1.5\n"), "{before}");
        assert!(before.contains("monitor = HDMI-A-1, 1920x1080@60, auto, 1\n"), "{before}");

        // Reboot: the generated file is gone (or was never written); the saved JSON is not.
        std::fs::remove_file(persist::path()).unwrap();
        assert_eq!(Screens::load(), s);
        persist::ensure();
        assert_eq!(std::fs::read_to_string(persist::path()).unwrap(), before);

        // A stale file is replaced, not trusted.
        std::fs::write(persist::path(), "# stale\n").unwrap();
        persist::ensure();
        assert_eq!(std::fs::read_to_string(persist::path()).unwrap(), before);
    });
}

#[test]
fn a_corrupt_saved_file_falls_back_to_defaults_instead_of_failing() {
    isolated("a_corrupt_saved_file_falls_back_to_defaults_instead_of_failing", || {
        let dir = trip::paths::config_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("display.json"), "{ not json").unwrap();
        assert_eq!(Screens::load(), Screens::default());
        persist::ensure();
        let t = std::fs::read_to_string(persist::path()).unwrap();
        assert!(!t.contains("monitor ="));
    });
}
