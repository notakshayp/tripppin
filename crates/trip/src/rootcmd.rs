//! `trip-root`: the only program the desktop runs as root without a password. doas.conf lets
//! the wheel group run it with `nopass`; everything else through doas asks for the password.
//! It accepts a few fixed requests, checks every word, and runs a fixed program with a clean
//! environment:
//!
//! ```text
//! trip-root add NAME...        apk add (signed repositories only; names, never flags)
//! trip-root update NAME...     apk add -u
//! trip-root del NAME...        apk del (not the packages the system needs to start)
//! trip-root refresh            apk update
//! trip-root upgrade            trip-update (apk update && apk upgrade -a, with a snapshot)
//! trip-root service NAME start|stop|restart    allowlisted OpenRC services only
//! trip-root reboot | poweroff | suspend
//! ```

use std::process::Command;

/// Where the helper is installed. doas.conf and every caller use this exact path.
pub const HELPER: &str = "/usr/bin/trip-root";

/// Services the helper may start, stop or restart.
pub const SERVICES: &[&str] =
    &["tripppin-llm", "tripd", "bluetooth", "iwd", "dhcpcd", "chronyd", "cupsd", "power-profiles-daemon", "docker"];

/// Packages the helper won't remove: without them the computer doesn't start, or can't
/// update or ask for a password again. Removing them still works with the password.
const KEEP: &[&str] =
    &["alpine-base", "apk-tools", "busybox", "doas", "musl", "openrc", "tripppin-base", "trip", "grub", "grub-efi"];

const MAX_NAMES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Add(Vec<String>),
    Update(Vec<String>),
    Del(Vec<String>),
    Refresh,
    Upgrade,
    Service(String, String),
    Reboot,
    Poweroff,
    Suspend,
    Help,
}

/// A package name: `^[a-z0-9][a-z0-9._+-]*$`, at most 128 characters. No flags, paths, URLs,
/// versions or repository tags.
pub fn valid_package(n: &str) -> bool {
    n.len() <= 128
        && n.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._+-".contains(c))
}

fn names(words: &[String], removing: bool) -> Result<Vec<String>, String> {
    if words.is_empty() {
        return Err("no package names given".into());
    }
    if words.len() > MAX_NAMES {
        return Err(format!("at most {MAX_NAMES} packages at once"));
    }
    for w in words {
        if !valid_package(w) {
            return Err(format!("\"{}\" isn't a package name", w.escape_debug()));
        }
        if removing && (KEEP.contains(&w.as_str()) || w.starts_with("linux-")) {
            return Err(format!("{w} is part of the system; removing it needs your password (doas apk del {w})"));
        }
    }
    Ok(words.to_vec())
}

/// Reads the words after `trip-root`.
pub fn parse(args: &[String]) -> Result<Request, String> {
    let (verb, rest) = args.split_first().ok_or("nothing asked (try: trip-root help)")?;
    let none = |r: Request| if rest.is_empty() { Ok(r) } else { Err(format!("{verb} takes nothing after it")) };
    match verb.as_str() {
        "add" => names(rest, false).map(Request::Add),
        "update" => names(rest, false).map(Request::Update),
        "del" => names(rest, true).map(Request::Del),
        "refresh" => none(Request::Refresh),
        "upgrade" => none(Request::Upgrade),
        "reboot" => none(Request::Reboot),
        "poweroff" => none(Request::Poweroff),
        "suspend" => none(Request::Suspend),
        "help" => none(Request::Help),
        "service" => match rest {
            [name, action]
                if SERVICES.contains(&name.as_str()) && ["start", "stop", "restart"].contains(&action.as_str()) =>
            {
                Ok(Request::Service(name.clone(), action.clone()))
            }
            [name, _] if !SERVICES.contains(&name.as_str()) => Err(format!(
                "\"{}\" isn't a service this can change without your password (it can: {})",
                name.escape_debug(),
                SERVICES.join(", ")
            )),
            _ => Err("usage: trip-root service NAME start|stop|restart".into()),
        },
        v => Err(format!("unknown request \"{}\" (try: trip-root help)", v.escape_debug())),
    }
}

/// The program and arguments a request runs, as root. `None` for help.
pub fn argv(r: &Request) -> Option<(&'static str, Vec<String>)> {
    let apk = |pre: &[&str], names: &[String]| {
        let mut v: Vec<String> = pre.iter().map(|s| s.to_string()).collect();
        v.extend(names.iter().cloned());
        Some(("/sbin/apk", v))
    };
    match r {
        Request::Add(n) => apk(&["add", "--no-progress"], n),
        Request::Update(n) => apk(&["add", "-u", "--no-progress"], n),
        Request::Del(n) => apk(&["del", "--no-progress"], n),
        Request::Refresh => apk(&["update"], &[]),
        Request::Upgrade => Some(("/usr/bin/trip-update", vec![])),
        Request::Service(n, a) => Some(("/sbin/rc-service", vec![n.clone(), a.clone()])),
        Request::Reboot => Some(("/sbin/reboot", vec![])),
        Request::Poweroff => Some(("/sbin/poweroff", vec![])),
        Request::Suspend => Some(("/usr/share/acpid/zzz", vec![])),
        Request::Help => None,
    }
}

pub const USAGE: &str = "trip-root: the few things Tripppin does as root without a password.
  trip-root add|update|del NAME...
  trip-root refresh | upgrade
  trip-root service NAME start|stop|restart
  trip-root reboot | poweroff | suspend
Anything else: doas, with your password.";

fn as_root() -> bool {
    crate::quiet::my_uid() == 0
}

/// The helper with `args`, as a command: directly when already root, else `doas -n` (never
/// asks for a password; doas.conf allows the helper without one).
pub fn command(args: &[&str]) -> Command {
    let mut c = if as_root() {
        crate::quiet::command(HELPER)
    } else {
        let mut c = crate::quiet::command("doas");
        c.args(["-n", HELPER]);
        c
    };
    c.args(args);
    c
}

/// The helper with `args` as a shell command line. Only for words [`parse`] accepts, which
/// have no characters a shell treats specially.
pub fn shell(args: &[&str]) -> String {
    let prefix = if as_root() { String::new() } else { "doas -n ".into() };
    format!("{prefix}{HELPER} {}", args.join(" "))
}

/// A plain power command the AI might type (`sudo reboot`, `doas poweroff`, `shutdown -r now`,
/// `systemctl suspend`, `zzz`...) as the helper line that runs it without a password pop-up.
pub fn power_line(command: &str) -> Option<String> {
    let words: Vec<&str> = command.split_whitespace().collect();
    let mut w = words.as_slice();
    while let Some((first, rest)) = w.split_first() {
        match *first {
            "sudo" | "doas" | "-n" => w = rest,
            _ => break,
        }
    }
    let name = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
    let verb = match w.iter().map(|s| name(s)).collect::<Vec<_>>().join(" ").as_str() {
        "reboot" | "shutdown -r now" | "systemctl reboot" | "loginctl reboot" => "reboot",
        "poweroff" | "halt" | "shutdown -h now" | "shutdown now" | "systemctl poweroff" | "loginctl poweroff" => {
            "poweroff"
        }
        "zzz" | "systemctl suspend" | "loginctl suspend" => "suspend",
        _ => return None,
    };
    Some(shell(&[verb]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_commands_go_through_the_helper() {
        for (c, v) in [
            ("sudo reboot", "reboot"),
            ("sudo /sbin/reboot", "reboot"),
            ("shutdown -h now", "poweroff"),
            ("systemctl suspend", "suspend"),
        ] {
            assert!(power_line(c).is_some_and(|l| l.ends_with(&format!("{HELPER} {v}"))), "{c}");
        }
        for c in ["reboot; rm -rf /", "sudo reboot now please", "echo reboot", "apk add x"] {
            assert_eq!(power_line(c), None, "{c}");
        }
    }

    fn p(s: &str) -> Result<Request, String> {
        parse(&s.split(' ').filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>())
    }

    fn words(v: &[&str]) -> Result<Request, String> {
        parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn accepts_the_fixed_requests() {
        assert_eq!(
            p("add vlc-qt py3-pip gtk+3.0 libstdc++"),
            Ok(Request::Add(vec!["vlc-qt".into(), "py3-pip".into(), "gtk+3.0".into(), "libstdc++".into()]))
        );
        assert_eq!(p("del firefox"), Ok(Request::Del(vec!["firefox".into()])));
        assert_eq!(p("update 7zip"), Ok(Request::Update(vec!["7zip".into()])));
        assert_eq!(p("upgrade"), Ok(Request::Upgrade));
        assert_eq!(p("refresh"), Ok(Request::Refresh));
        assert_eq!(p("service tripppin-llm restart"), Ok(Request::Service("tripppin-llm".into(), "restart".into())));
        assert_eq!(p("reboot"), Ok(Request::Reboot));
        assert_eq!(p("poweroff"), Ok(Request::Poweroff));
        assert_eq!(p("suspend"), Ok(Request::Suspend));
    }

    #[test]
    fn refuses_flags_paths_urls_and_repositories() {
        for bad in [
            "add --allow-untrusted evil",
            "add evil --allow-untrusted",
            "add --repository http://evil.example/repo evil",
            "add -X http://evil.example evil",
            "add --root /mnt evil",
            "add -p /mnt evil",
            "add ./evil.apk",
            "add /tmp/evil.apk",
            "add evil.apk/../../x",
            "add http://evil.example/evil.apk",
            "add https://x/y",
            "add file:///tmp/evil.apk",
            "add Evil",
            "add evil=1.0",
            "add evil@testing",
            "add evil>1",
            "add evil<1",
            "add evil~1",
            "add .hidden",
            "add -evil",
            "add _evil",
            "add",
            "del --force-broken-world musl",
            "update -a",
            "del",
        ] {
            assert!(p(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn refuses_shell_and_control_characters() {
        for bad in [
            "evil;id",
            "evil&&id",
            "evil|id",
            "evil`id`",
            "$(id)",
            "evil$IFS",
            "evil\nid",
            "evil\0",
            "evil id",
            "evil\tid",
            "'evil'",
            "\"evil\"",
            "evil*",
            "evil?",
            "évil",
            "evil\u{202e}",
            "",
        ] {
            assert!(words(&["add", bad]).is_err(), "accepted {bad:?}");
        }
        assert!(words(&["add", &"a".repeat(129)]).is_err());
        assert!(words(&["add", &"a".repeat(128)]).is_ok());
        let many: Vec<String> = std::iter::once("add".to_string()).chain((0..65).map(|i| format!("p{i}"))).collect();
        assert!(parse(&many).is_err());
    }

    #[test]
    fn refuses_removing_what_the_system_needs() {
        for keep in ["musl", "doas", "apk-tools", "tripppin-base", "linux-lts", "linux-firmware", "openrc"] {
            assert!(p(&format!("del {keep}")).is_err(), "would remove {keep}");
            // Installing or updating them is fine.
            assert!(p(&format!("update {keep}")).is_ok());
        }
    }

    #[test]
    fn services_are_an_allowlist_of_three_verbs() {
        for bad in [
            "service sshd start",
            "service tripppin-llm status",
            "service tripppin-llm zap",
            "service tripppin-llm --ifstarted restart",
            "service ../../tmp/x start",
            "service /etc/init.d/sshd start",
            "service tripppin-llm",
            "service tripppin-llm restart extra",
            "service",
        ] {
            assert!(p(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn verbs_without_arguments_take_none() {
        for bad in
            ["upgrade --channel beta", "upgrade --restore pre-update-x", "reboot now", "refresh -X x", "poweroff -f"]
        {
            assert!(p(bad).is_err(), "accepted {bad:?}");
        }
        for bad in ["", "apk add x", "sh -c id", "--help", "ADD x", "exec x"] {
            assert!(p(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn runs_fixed_programs() {
        let (prog, args) = argv(&p("add vlc-qt").unwrap()).unwrap();
        assert_eq!((prog, args), ("/sbin/apk", vec!["add".into(), "--no-progress".into(), "vlc-qt".into()]));
        assert_eq!(argv(&Request::Upgrade).unwrap(), ("/usr/bin/trip-update", vec![]));
        assert_eq!(argv(&Request::Refresh).unwrap(), ("/sbin/apk", vec!["update".to_string()]));
        assert!(argv(&Request::Help).is_none());
    }

    #[test]
    fn every_shell_line_it_builds_parses() {
        let line = shell(&["add", "vlc-qt", "curl"]);
        assert!(line.ends_with("/usr/bin/trip-root add vlc-qt curl"), "{line}");
        let words: Vec<String> =
            line.split_whitespace().skip_while(|w| *w != HELPER).skip(1).map(String::from).collect();
        assert!(parse(&words).is_ok());
    }
}
