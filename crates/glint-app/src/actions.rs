//! Side effects: opening things, new app instances, Finder, clipboard,
//! system commands and terminals.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use glint_core::claude::sh_quote;
use glint_core::commands::CommandId;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};

fn file_url(path: &Path) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// Open with the default handler (launches/activates apps, opens files and folders).
pub fn open(path: &Path) {
    NSWorkspace::sharedWorkspace().openURL(&file_url(path));
}

pub fn open_url(url: &str) {
    // Unattended checks say what would open, and leave your browser alone.
    if std::env::var_os("GLINT_DEBUG_PIN").is_some() {
        return eprintln!("[glint] open {url}");
    }
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// Bundle id of the browser web pages open in.
pub fn default_browser() -> Option<String> {
    let page = NSURL::URLWithString(&NSString::from_str("https://example.com"))?;
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&page)?;
    Some(NSBundle::bundleWithURL(&app)?.bundleIdentifier()?.to_string())
}

/// Launch a *new* instance of an application, even if it is already running
/// (`open -n`). For documents, opens them in a new instance of their default app.
pub fn open_new_instance(path: &Path) {
    let ws = NSWorkspace::sharedWorkspace();
    let config = NSWorkspaceOpenConfiguration::configuration();
    config.setCreatesNewApplicationInstance(true);
    config.setActivates(true);
    let url = file_url(path);
    if path.extension().is_some_and(|e| e == "app") {
        ws.openApplicationAtURL_configuration_completionHandler(&url, &config, None);
    } else if let Some(app) = ws.URLForApplicationToOpenURL(&url) {
        ws.openURLs_withApplicationAtURL_configuration_completionHandler(&NSArray::from_retained_slice(&[url]), &app, &config, None);
    } else {
        open(path);
    }
}

pub fn reveal_in_finder(path: &Path) {
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file_url(path)]));
}

pub fn copy_to_clipboard(text: &str) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
}

fn spawn(program: &str, args: &[&str]) {
    let _ = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

fn osascript(script: &str) {
    spawn("/usr/bin/osascript", &["-e", script]);
}

/// Lock immediately via the same private call the menu-bar "Lock Screen" uses.
fn lock_screen() {
    unsafe extern "C" {
        fn dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut std::ffi::c_void;
        fn dlsym(handle: *mut std::ffi::c_void, symbol: *const std::ffi::c_char) -> *mut std::ffi::c_void;
    }
    unsafe {
        let h = dlopen(c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login".as_ptr(), 1);
        if !h.is_null() {
            let f = dlsym(h, c"SACLockScreenImmediate".as_ptr());
            if !f.is_null() {
                let f: extern "C" fn() -> i32 = std::mem::transmute(f);
                f();
                return;
            }
        }
    }
    // Fallback: sleeping the display locks if "require password immediately" is on.
    spawn("/usr/bin/pmset", &["displaysleepnow"]);
}

/// Run a system command. Glint-internal commands (reload, quit, ...) are
/// handled by the controller and never reach here.
pub fn run_system_command(id: CommandId) {
    match id {
        CommandId::LockScreen => lock_screen(),
        CommandId::Sleep => spawn("/usr/bin/pmset", &["sleepnow"]),
        CommandId::SleepDisplays => spawn("/usr/bin/pmset", &["displaysleepnow"]),
        CommandId::Restart => osascript("tell application \"System Events\" to restart"),
        CommandId::ShutDown => osascript("tell application \"System Events\" to shut down"),
        CommandId::LogOut => osascript("tell application \"System Events\" to log out"),
        CommandId::EmptyTrash => osascript("tell application \"Finder\" to empty trash"),
        CommandId::ToggleDarkMode => osascript(
            "tell application \"System Events\" to tell appearance preferences to set dark mode to not dark mode",
        ),
        CommandId::ShowDesktop => spawn("/System/Applications/Mission Control.app/Contents/MacOS/Mission Control", &["1"]),
        _ => {}
    }
}

fn applescript_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn resolve_terminal(preference: &str) -> String {
    if !preference.is_empty() && !preference.eq_ignore_ascii_case("auto") {
        return preference.to_string();
    }
    for t in ["Ghostty", "iTerm", "WezTerm", "kitty", "Alacritty"] {
        if Path::new(&format!("/Applications/{t}.app")).exists() {
            return t.to_string();
        }
    }
    "Terminal".into()
}

/// A window in the Ghostty that is already open (1.3 or later). Fails if none
/// is, or if you don't let Glint control Ghostty.
const GHOSTTY_WINDOW: &str = r#"on run argv
  if application id "com.mitchellh.ghostty" is not running then error "not running"
  tell application id "com.mitchellh.ghostty"
    set c to new surface configuration
    set initial working directory of c to item 1 of argv
    if item 2 of argv is not "" then set command of c to item 2 of argv
    new window with configuration c
    activate
  end tell
end run"#;

/// Open a new terminal window in `cwd`, optionally running `command` (a
/// shell command line) in the user's shell. It is an interactive login
/// shell, like the one in any terminal window, so `.zshrc` and the PATH set
/// there apply.
pub fn open_terminal(preference: &str, cwd: &Path, command: Option<&str>) {
    let terminal = resolve_terminal(preference);
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let cwd_s = cwd.to_string_lossy().to_string();
    // Run the command, then keep the shell open afterwards. Going to the
    // folder here too: a Ghostty started with `open` ignores its option for it.
    let stay = format!("exec {} -il", sh_quote(&shell));
    let script = command.map(|c| format!("cd {} && {c}; {stay}", sh_quote(&cwd_s)));
    match terminal.to_ascii_lowercase().as_str() {
        "ghostty" => {
            let alone = script.clone().unwrap_or_else(|| format!("cd {}; {stay}", sh_quote(&cwd_s)));
            let args = ["-na", "Ghostty", "--args", "-e", &shell, "-ilc", &alone].map(String::from);
            let line = script.map_or(String::new(), |s| format!("{} -ilc {}", sh_quote(&shell), sh_quote(&s)));
            // Off the main thread: macOS may first ask to let Glint do this.
            std::thread::spawn(move || {
                let opened = Command::new("/usr/bin/osascript")
                    .args(["-e", GHOSTTY_WINDOW, &cwd_s, &line])
                    .stdin(Stdio::null())
                    .output()
                    .is_ok_and(|o| o.status.success());
                if !opened {
                    let _ = Command::new("/usr/bin/open").args(&args).status(); // a Ghostty of its own
                }
            });
        }
        "wezterm" => {
            let bin = "/Applications/WezTerm.app/Contents/MacOS/wezterm";
            let mut args = vec!["start".to_string(), "--cwd".into(), cwd_s];
            if let Some(s) = &script {
                args.extend(["--".into(), shell.clone(), "-ilc".into(), s.clone()]);
            }
            let _ = Command::new(bin).args(&args).spawn();
        }
        "kitty" => {
            let mut args = vec!["-na".to_string(), "kitty".into(), "--args".into(), "--directory".into(), cwd_s];
            if let Some(s) = &script {
                args.extend([shell.clone(), "-ilc".into(), s.clone()]);
            }
            let _ = Command::new("/usr/bin/open").args(&args).spawn();
        }
        "alacritty" => {
            let mut args = vec!["-na".to_string(), "Alacritty".into(), "--args".into(), "--working-directory".into(), cwd_s];
            if let Some(s) = &script {
                args.extend(["-e".into(), shell.clone(), "-ilc".into(), s.clone()]);
            }
            let _ = Command::new("/usr/bin/open").args(&args).spawn();
        }
        "iterm" | "iterm2" => {
            let line = format!("cd {}{}", sh_quote(&cwd_s), command.map(|c| format!(" && {c}")).unwrap_or_default());
            osascript(&format!(
                "tell application \"iTerm\"\n set w to (create window with default profile)\n tell current session of w to write text {}\n activate\nend tell",
                applescript_quote(&line)
            ));
        }
        _ => {
            let line = format!("cd {}{}", sh_quote(&cwd_s), command.map(|c| format!(" && {c}")).unwrap_or_default());
            osascript(&format!(
                "tell application \"Terminal\"\n do script {}\n activate\nend tell",
                applescript_quote(&line)
            ));
        }
    }
}

/// Open the config file in the user's default text editor.
pub fn open_in_text_editor(path: &PathBuf) {
    spawn("/usr/bin/open", &["-t", &path.to_string_lossy()]);
}
