//! `glint setup`: make Glint the ⌘Space launcher in one step.
//!
//!     glint setup          # ask, then do it
//!     glint setup --yes    # don't ask
//!     glint setup --undo   # give ⌘Space back to Spotlight, stop starting at login

use std::io::{BufRead, IsTerminal, Write};
use std::process::Command;
use std::time::Duration;

use glint_core::setup::{self, AGENT_LABEL, Setup};

pub fn run(args: Vec<String>) -> i32 {
    let undo = args.iter().any(|a| a == "--undo");
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("usage: glint setup [--yes] [--undo]");
        return 0;
    }
    let s = Setup::default();
    let domain = format!("gui/{}", unsafe { libc_getuid() });
    if undo && Setup::sandboxed() {
        return match s.undo() {
            Ok(r) => {
                print_report(&r);
                0
            }
            Err(e) => fail(&e),
        };
    }
    if undo {
        // Stop the login-started Glint first; its agent file is about to go.
        let _ = Command::new("/bin/launchctl").args(["bootout", &format!("{domain}/{AGENT_LABEL}")]).output();
        return match s.undo() {
            Ok(r) => {
                print_report(&r);
                if let Some(pid) = setup::running_glint() {
                    stop(pid);
                    println!("Stopped the running Glint; open it again to use the old hotkey.");
                }
                0
            }
            Err(e) => fail(&e),
        };
    }

    println!("This makes Glint your ⌘Space launcher:");
    println!("  • turns off Spotlight's ⌘Space shortcut (Spotlight itself keeps working)");
    println!("  • sets Glint's hotkey to ⌘Space");
    println!("  • starts Glint now and at login");
    println!("Undo any time with: glint setup --undo");
    if !yes && std::io::stdin().is_terminal() {
        print!("Continue? [Y/n] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().lock().read_line(&mut answer);
        if answer.trim().to_lowercase().starts_with('n') {
            println!("Nothing changed.");
            return 1;
        }
    }

    let exe = match std::env::current_exe() {
        Ok(p) => setup::stable_exe(&p),
        Err(e) => return fail(&e.to_string()),
    };
    let report = match s.apply(&exe) {
        Ok(r) => r,
        Err(e) => return fail(&e),
    };
    println!();
    print_report(&report);

    if Setup::sandboxed() {
        println!("(GLINT_HOME sandbox: Glint not started)");
        return 0;
    }
    // Restart Glint under launchd so it picks up the new hotkey.
    if let Some(pid) = setup::running_glint() {
        stop(pid);
    }
    let _ = Command::new("/bin/launchctl").args(["bootout", &format!("{domain}/{AGENT_LABEL}")]).output();
    let started = Command::new("/bin/launchctl")
        .args(["bootstrap", &domain, &s.agent.to_string_lossy()])
        .output()
        .is_ok_and(|o| o.status.success());
    if started {
        println!("✓ Glint is running. Press ⌘Space.");
    } else {
        println!("! Couldn't start Glint now; it will start at your next login (or run `glint`).");
    }
    0
}

fn print_report(r: &setup::Report) {
    for l in &r.lines {
        println!("✓ {l}");
    }
    for w in &r.warnings {
        println!("! {w}");
    }
}

fn fail(e: &str) -> i32 {
    eprintln!("glint setup: {e}");
    1
}

/// Ask a running Glint to quit and wait for it (at most ~2 s).
fn stop(pid: i32) {
    if pid as u32 == std::process::id() {
        return;
    }
    let _ = Command::new("/bin/kill").arg(pid.to_string()).status();
    for _ in 0..40 {
        if setup::running_glint().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

unsafe extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}
