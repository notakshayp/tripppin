//! `trip-root`: see `trip::rootcmd`. Installed root-owned at /usr/bin/trip-root and allowed
//! without a password in doas.conf, so it trusts nothing it is given: each word is checked,
//! the program it runs is fixed, and the environment and working directory are reset.

use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use trip::rootcmd;

fn main() -> ExitCode {
    let Some(args) = std::env::args_os().skip(1).map(|a| a.into_string().ok()).collect::<Option<Vec<String>>>() else {
        eprintln!("trip-root: arguments must be plain text");
        return ExitCode::from(2);
    };
    let req = match rootcmd::parse(&args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("trip-root: {e}");
            return ExitCode::from(2);
        }
    };
    let Some((prog, argv)) = rootcmd::argv(&req) else {
        println!("{}", rootcmd::USAGE);
        return ExitCode::SUCCESS;
    };
    if trip::quiet::my_uid() != 0 {
        eprintln!("trip-root: run it through doas: doas -n {} {}", rootcmd::HELPER, args.join(" "));
        return ExitCode::from(1);
    }
    let err = Command::new(prog)
        .args(&argv)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LANG", "C.UTF-8")
        .current_dir("/")
        .exec();
    eprintln!("trip-root: couldn't run {prog}: {err}");
    ExitCode::from(1)
}
