//! `glint setup`: make Glint the ⌘Space launcher in one step.
//!
//!     glint setup          # ask, then do it
//!     glint setup --yes    # don't ask
//!     glint setup --undo   # give ⌘Space back to Spotlight, stop starting at login

use std::io::{BufRead, IsTerminal, Write};
use std::process::Command;
use std::time::Duration;

use glint_core::setup::{self, AGENT_LABEL, Setup};
use glint_core::update::{self, Install, Outcome};

pub fn run(args: Vec<String>) -> i32 {
    let undo = args.iter().any(|a| a == "--undo");
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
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
    println!("  • puts Glint in your Applications folder");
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
    let old = setup::running_glint();
    let _ = update::reload_agent(&s.agent, &exe, old.map_or(0, |p| p as u32)).and_then(|mut c| c.wait());
    if started_after(old) {
        println!("✓ Glint is running. Press ⌘Space.");
    } else {
        println!("! Couldn't start Glint now; it will start at your next login (or run `glint`).");
    }
    0
}

/// `glint update [--check]`: install the latest release (Homebrew) and
/// restart a running Glint into it.
pub fn update(args: Vec<String>) -> i32 {
    let check_only = args.iter().any(|a| a == "--check");
    let exe = std::env::current_exe().unwrap_or_default();
    println!("Glint {} — checking GitHub for a newer release…", update::current_version());
    let log = glint_core::paths::data_dir().join("update.log");
    match update::check_and_install(&exe, !check_only, &log) {
        Ok(Outcome::UpToDate(v)) => println!("✓ Up to date ({v})."),
        Ok(Outcome::Available(v)) => match update::install_kind(&exe) {
            Install::Homebrew(_) if check_only => println!("Glint {v} is available: run `glint update`."),
            Install::Homebrew(_) => println!("Glint {v} is released but not in the Homebrew tap yet; try again in a few minutes."),
            Install::Other => println!("Glint {v} is available. Update your checkout: git pull && scripts/bundle.sh --install"),
        },
        Ok(Outcome::Installed(v)) => {
            println!("✓ Installed Glint {v}.");
            if setup::running_glint().is_some() {
                return start_again();
            }
        }
        Err(e) => return fail(&e),
    }
    0
}

/// `glint restart`: restart the running Glint (or start it).
pub fn restart() -> i32 {
    if let Err(e) = setup::refresh_app() {
        eprintln!("! Couldn't update the copy in Applications: {e}");
    }
    start_again()
}

/// Start Glint in place of the one that is running, if any: from its login
/// agent if that is loaded, else from where it runs.
fn start_again() -> i32 {
    let old = setup::running_glint();
    let exe = old
        .and_then(|p| Command::new("/bin/ps").args(["-o", "comm=", "-p", &p.to_string()]).output().ok())
        .map(|o| std::path::PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| std::env::current_exe().unwrap_or_default());
    // Not the folder of one version: an upgrade has just removed that.
    let exe = setup::stable_exe(&exe);
    let agent = Setup::default().agent;
    let job = format!("gui/{}/{AGENT_LABEL}", unsafe { libc_getuid() });
    let loaded = !Setup::sandboxed()
        && agent.exists()
        && Command::new("/bin/launchctl").args(["print", &job]).output().is_ok_and(|o| o.status.success());
    if loaded {
        let _ = update::reload_agent(&agent, &exe, old.map_or(0, |p| p as u32)).and_then(|mut c| c.wait());
    } else if let Some(p) = old {
        update::start_after_exit(&exe, p as u32);
        stop(p);
    } else {
        update::start_after_exit(&exe, 0);
    }
    if !started_after(old) {
        eprintln!("! Glint didn't start; open it from Applications (or run `glint`).");
        return 1;
    }
    println!("{}", if old.is_some() { "✓ Restarted Glint." } else { "✓ Glint wasn't running; started it." });
    0
}

/// Wait (at most ~10 s) until a Glint other than `old` runs.
fn started_after(old: Option<i32>) -> bool {
    (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        setup::running_glint().is_some_and(|p| Some(p) != old)
    })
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
    eprintln!("glint: {e}");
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
