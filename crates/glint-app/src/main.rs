//! Glint — a fast, native macOS launcher.
//!
//! `glint --help` lists the arguments (`USAGE`). `--background` starts hidden
//! (for login items); `setup` makes Glint the ⌘Space launcher (see `setup.rs`).

mod actions;
mod clipwatch;
mod controller;
mod delegate;
mod hotkey;
mod system;
mod markdown;
mod setup_cli;
mod style;
mod views;

use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::MainThreadMarker;

const USAGE: &str = "\
usage: glint [--background]           start Glint (--background: hidden, until the hotkey)
       glint setup [--yes] [--undo]   make Glint the ⌘Space launcher, or give ⌘Space back
       glint update [--check]         install the latest release (--check: only look)
       glint restart                  restart Glint, or start it
       glint --version | --help";

/// What the arguments ask for instead of starting Glint: `Ok(Some(…))` is a
/// text to print. An argument nobody knows is an error, not ignored: `glint
/// update --help` must not update.
fn check_args(args: &[String]) -> Result<Option<String>, String> {
    if args.iter().any(|a| a == "--help" || a == "-h") || args.first().is_some_and(|a| a == "help") {
        return Ok(Some(USAGE.into()));
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        return Ok(Some(format!("glint {}", env!("CARGO_PKG_VERSION"))));
    }
    let (known, rest): (&[&str], &[String]) = match args.first().map(String::as_str) {
        Some("setup") => (&["--yes", "-y", "--undo"], &args[1..]),
        Some("update") => (&["--check"], &args[1..]),
        Some("restart") => (&[], &args[1..]),
        _ => (&["--background"], args),
    };
    let mut rest = rest.iter();
    while let Some(a) = rest.next() {
        if a.starts_with("-NS") || a.starts_with("-Apple") {
            rest.next(); // `open Glint.app --args -AppleLanguages "(ko)"`: for AppKit
        } else if !known.contains(&a.as_str()) && !a.starts_with("-psn_") {
            return Err(format!("glint: unknown argument {a:?}\n{USAGE}"));
        }
    }
    Ok(None)
}

fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match check_args(&args) {
        Ok(None) => {}
        Ok(Some(text)) => return println!("{text}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }

    match args.first().map(String::as_str) {
        Some("setup") => std::process::exit(setup_cli::run(args[1..].to_vec())),
        Some("update") => std::process::exit(setup_cli::update(args[1..].to_vec())),
        Some("restart") => std::process::exit(setup_cli::restart()),
        _ => {}
    }

    // One Glint at a time: a second launch just exits. The lock file holds
    // our pid so `glint setup` can restart us.
    let lock_path = glint_core::setup::lock_path();
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).expect("create lock file");
    // `running_glint` (setup, restart) takes the lock for an instant to look.
    let ours = (0..10).any(|i| {
        std::thread::sleep(std::time::Duration::from_millis(if i == 0 { 0 } else { 30 }));
        lock.try_lock().is_ok()
    });
    if !ours {
        eprintln!("Glint is already running.");
        return;
    }
    {
        use std::io::Write;
        let _ = lock.set_len(0);
        let _ = (&lock).write_all(std::process::id().to_string().as_bytes());
    }

    let mtm = MainThreadMarker::new().expect("must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    // No Dock icon, no menu bar: Glint lives behind its hotkey.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let delegate = delegate::GlintDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
    drop(lock);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let check = |line: &str| check_args(&line.split_whitespace().map(String::from).collect::<Vec<_>>());
        for ok in ["", "--background", "setup", "setup --yes --undo", "setup -y", "update --check", "restart", "-psn_0_123", "-AppleLanguages (ko) --background"] {
            assert_eq!(check(ok), Ok(None), "{ok}");
        }
        for help in ["--help", "-h", "help", "setup --help", "update --help", "restart -h"] {
            assert!(check(help).unwrap().unwrap().starts_with("usage:"), "{help}");
        }
        assert!(check("--version").unwrap().unwrap().starts_with("glint "));
        for wrong in ["--backgruond", "frobnicate", "setup --undoo", "update --chekc", "update now", "restart --force", "--check"] {
            assert!(check(wrong).unwrap_err().contains("unknown argument"), "{wrong}");
        }
    }
}
