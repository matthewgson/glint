//! Glint — a fast, native macOS launcher.
//!
//! Usage: `glint [--background]`, `glint setup [--undo] [--yes]`, `glint update [--check]`, `glint restart`
//!   --background   start hidden (for login items); press the hotkey to show.
//!   setup          make Glint the ⌘Space launcher (see `setup.rs`).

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

fn main() {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("glint {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    match std::env::args().nth(1).as_deref() {
        Some("setup") => std::process::exit(setup_cli::run(std::env::args().skip(2).collect())),
        Some("update") => std::process::exit(setup_cli::update(std::env::args().skip(2).collect())),
        Some("restart") => std::process::exit(setup_cli::restart()),
        _ => {}
    }

    // One Glint at a time: a second launch just exits. The lock file holds
    // our pid so `glint setup` can restart us.
    let lock_path = glint_core::setup::lock_path();
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).expect("create lock file");
    if lock.try_lock().is_err() {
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
