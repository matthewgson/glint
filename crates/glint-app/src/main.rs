//! Glint — a fast, native macOS launcher.
//!
//! Usage: `glint [--background]`
//!   --background   start hidden (for login items); press the hotkey to show.

mod actions;
mod controller;
mod delegate;
mod hotkey;
mod markdown;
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

    // One Glint at a time: a second launch just exits.
    let lock_path = glint_core::paths::data_dir().join("glint.lock");
    let lock = std::fs::File::create(&lock_path).expect("create lock file");
    if lock.try_lock().is_err() {
        eprintln!("Glint is already running.");
        return;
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
