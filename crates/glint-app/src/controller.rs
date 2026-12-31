//! Owns the panel, its views and the search engine; implements search mode,
//! Claude mode, keyboard handling and layout.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use glint_core::claude::{self, Event as ClaudeEvent};
use glint_core::clipboard::{self as clips, ClipKind, History};
use glint_core::history::{self, History as Past};
use glint_core::dictionary::{self, Entry as DictEntry, Sty};
use glint_core::vim::{self, Cmd as VimCmd, Ex};
use glint_core::commands::CommandId;
use glint_core::{Action, Config, Engine, Item, Kind, Results, paths};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, MainThreadOnly, Message, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions, NSView, NSApplication, NSBackingStoreType, NSBox, NSBoxType, NSColor, NSEvent, NSEventMask, NSEventModifierFlags,
    NSFocusRingType, NSGlassEffectView, NSImage, NSImageSymbolConfiguration, NSImageView, NSLineBreakMode,
    NSMenu, NSMenuItem, NSMutableParagraphStyle, NSScreen, NSScrollView, NSStatusBar, NSStatusWindowLevel,
    NSTextField, NSTextView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask, NSAttributedStringNSStringDrawing,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString, ns_string,
};

use crate::delegate::GlintDelegate;
use crate::hotkey;
use crate::system;
use crate::markdown::{self, Style};
use crate::style::{self, CLAUDE_PANE_HEIGHT};
use crate::views::{FlippedView, GlintPanel, Icon, ResultsView, Row};

/// `GLINT_DEBUG=1` logs lifecycle and timing to stderr.
macro_rules! debug {
    ($($t:tt)*) => {
        if std::env::var_os("GLINT_DEBUG").is_some() {
            eprintln!("[glint] {}", format!($($t)*));
        }
    };
}

/// `GLINT_DEBUG_PIN=1`: show the panel without keyboard focus or a global
/// hotkey, and never auto-hide. For screenshots and UI work while you keep
/// using your Mac.
pub fn passive_debug() -> bool {
    std::env::var_os("GLINT_DEBUG_PIN").is_some() || std::env::var_os("GLINT_DEMO").is_some()
}

const SEARCH_PLACEHOLDER: &str = "Search apps, files, settings — ⇥ ask Claude · ↑ history";
const HISTORY_PLACEHOLDER: &str = "Search what you asked and searched for…";

thread_local! {
    static CONTROLLER: OnceCell<Rc<Controller>> = const { OnceCell::new() };
}

/// Run `f` with the controller, if it exists. Main thread only.
pub fn with<R>(f: impl FnOnce(&Controller) -> R) -> Option<R> {
    let c = CONTROLLER.with(|c| c.get().cloned())?;
    Some(f(&c))
}

pub fn row_clicked(row: usize, flags: NSEventModifierFlags) {
    with(|c| c.activate_row(row, Mods::from(flags)));
}

fn on_hotkey() {
    with(|c| c.toggle());
}

fn on_clipboard_hotkey() {
    with(|c| c.toggle_clipboard());
}

#[derive(Clone, Copy, Default)]
struct Mods {
    cmd: bool,
    alt: bool,
    shift: bool,
    ctrl: bool,
}

impl From<NSEventModifierFlags> for Mods {
    fn from(f: NSEventModifierFlags) -> Self {
        Self {
            cmd: f.contains(NSEventModifierFlags::Command),
            alt: f.contains(NSEventModifierFlags::Option),
            shift: f.contains(NSEventModifierFlags::Shift),
            ctrl: f.contains(NSEventModifierFlags::Control),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Search,
    Claude,
    /// Browsing clipboard history (the search field filters it).
    Clipboard,
    /// Browsing what you asked and searched for (the search field filters it).
    History,
}

/// A Claude action running on selected text: its answer can replace the selection.
#[derive(Clone)]
struct TextRun {
    replaces: bool,
}

enum Block {
    User(String),
    Assistant(String),
    Tool { name: String, detail: String },
    Info(String),
    Error(String),
}

struct Chat {
    handle: Option<claude::Handle>,
    session_id: Option<String>,
    cwd: PathBuf,
    blocks: Vec<Block>,
    started: Option<Instant>,
    /// Claude has begun answering the last question (so it is saved).
    answering: bool,
    /// Set for a text action's conversation.
    text: Option<TextRun>,
}

impl Chat {
    fn busy(&self) -> bool {
        self.handle.is_some()
    }

    fn last_question(&self) -> Option<&str> {
        self.blocks.iter().rev().find_map(|b| if let Block::User(q) = b { Some(q.as_str()) } else { None })
    }
}

struct State {
    mode: Mode,
    results: Results,
    /// One entry per drawn row; `None` for section headers.
    rows: Vec<Option<Item>>,
    /// The search text to restore when leaving Claude mode.
    search_text: String,
    /// The history was opened from the chat: what was typed there.
    chat_draft: Option<String>,
    chat: Chat,
    /// `define …`: the entries shown instead of the results list.
    dict: Option<DictView>,
    /// A one-word query's definition, found in the background, kept so
    /// later (file) results for the same query still show it.
    dict_hint: Option<(String, Item)>,
    /// The key cheat sheet (`?`) is shown instead of the results list.
    help: bool,
}

struct DictView {
    word: String,
    entries: Vec<DictEntry>,
    suggestions: Vec<String>,
}

pub struct Controller {
    mtm: MainThreadMarker,
    panel: Retained<GlintPanel>,
    content: Retained<FlippedView>,
    search_icon: Retained<NSImageView>,
    /// Terminal style: a `❯` prompt instead of the magnifying glass.
    prompt: Retained<NSTextField>,
    field: Retained<NSTextField>,
    divider: Retained<NSBox>,
    results: Retained<ResultsView>,
    claude_scroll: Retained<NSScrollView>,
    claude_text: Retained<NSTextView>,
    footer_divider: Retained<NSBox>,
    footer_left: Retained<NSTextField>,
    footer_right: Retained<NSTextField>,
    engine: RefCell<Engine>,
    st: RefCell<State>,
    icons: RefCell<HashMap<PathBuf, Retained<NSImage>>>,
    /// Widths of footer texts, measured once each.
    footer_widths: RefCell<HashMap<String, f64>>,
    width: f64,
    max_list_height: f64,
    hiding: Cell<bool>,
    /// How far to move the placeholder so it sits where typed text does
    /// (see `placeholder_shift`); measured once.
    placeholder_shift: Cell<Option<f64>>,
    /// A newer version is installed: restart into it once the panel hides.
    restart_pending: Cell<bool>,
    /// Clipboard history, and the pasteboard change count last looked at.
    clips: RefCell<History>,
    clip_seen: Cell<isize>,
    /// What you asked and searched for.
    past: RefCell<Past>,
    /// Don't record pasteboard changes (Glint borrowing it for ⌘C).
    clip_paused: Cell<bool>,
    /// The pasteboard as it was before Glint borrowed it.
    clip_snapshot: RefCell<Option<system::Snapshot>>,
    /// Text selected in the app Glint was opened over (Accessibility).
    selection: RefCell<Option<String>>,
    /// Asked macOS for the Accessibility permission already (once per run).
    asked_ax: Cell<bool>,
    /// Latest question to Claude: what a cancelled one still sends must not
    /// end up in the next chat.
    claude_run: Cell<u64>,
    /// Latest background dictionary lookup (older answers are dropped).
    dict_gen: Cell<u64>,
    /// Vim keys: on (config, `:set novim`), in Normal mode, pending keys,
    /// typing a `:` command (and the query to restore after it).
    vim_on: Cell<bool>,
    vim_normal: Cell<bool>,
    vim_keys: RefCell<vim::Keys>,
    ex_mode: Cell<bool>,
    ex_saved: RefCell<String>,
    /// A short note in the status line until the next key ("yanked").
    flash: RefCell<Option<String>>,
    /// The user moved the selection by hand since the last keystroke; async
    /// file results then keep it instead of jumping back to the top hit.
    user_moved: Cell<bool>,
    _delegate: Retained<GlintDelegate>,
    _hotkey: RefCell<Option<hotkey::Registration>>,
    _clip_hotkey: RefCell<Option<hotkey::Registration>>,
    _clip_timer: RefCell<Option<Retained<objc2_foundation::NSTimer>>>,
    _monitor: RefCell<Option<Retained<AnyObject>>>,
    _status_item: RefCell<Option<Retained<objc2_app_kit::NSStatusItem>>>,
}

/// Build everything. Called once from `applicationDidFinishLaunching:`.
pub fn start(mtm: MainThreadMarker, delegate: &GlintDelegate) {
    debug!("start");
    // No config yet: a first launch, worth offering ⌘Space.
    let first_run = !Config::path().exists();
    let (config, config_error) = Config::load();
    let config_ok = config_error.is_none();
    let system_dark = NSApplication::sharedApplication(mtm).effectiveAppearance().name().to_string().contains("Dark");
    style::init(&config.appearance, system_dark);
    let hotkey_spec = config.hotkey.clone();
    let controller = Rc::new(Controller::new(mtm, delegate, config));
    CONTROLLER.with(|c| {
        let _ = c.set(controller.clone());
    });

    controller.vim_on.set(controller.engine.borrow().config.vim.enabled);
    controller.set_placeholder(SEARCH_PLACEHOLDER);
    install_main_menu(mtm);
    controller.install_key_monitor();
    controller.install_status_item(delegate);

    let mut notice = config_error.map(|e| format!("Config error, using defaults — {e}"));
    // `GLINT_NO_HOTKEY=1`: run without claiming the shortcut (benchmarks).
    if !passive_debug() && std::env::var_os("GLINT_NO_HOTKEY").is_none() {
        match glint_core::hotkey::parse(&hotkey_spec).and_then(|hk| hotkey::register(hk, hotkey::MAIN, on_hotkey)) {
            Ok(reg) => *controller._hotkey.borrow_mut() = Some(reg),
            Err(e) => notice = Some(format!("Hotkey {hotkey_spec:?}: {e}")),
        }
    }
    // Started from a terminal: show right away. Started as an app (Finder,
    // Login Items): stay out of the way until the hotkey.
    use std::io::IsTerminal;
    let background = std::env::args().any(|a| a == "--background") || !std::io::stderr().is_terminal();
    if !background || notice.is_some() || passive_debug() {
        controller.show();
    }
    if let Some(n) = notice {
        eprintln!("glint: {n}");
        controller.set_placeholder(&format!("⚠︎ {n}"));
    }

    if let Ok(script) = std::env::var("GLINT_DEMO") {
        run_demo(script);
    }

    // With a broken config the defaults apply, and a day is not what you may
    // have chosen: leave the history alone until it is fixed.
    if config_ok {
        let keep = controller.engine.borrow().config.history.keep;
        *controller.past.borrow_mut() = Past::load(paths::data_dir().join("history.jsonl"), keep);
    } else {
        controller.past.borrow_mut().keep = history::Keep::OFF;
    }

    // Clipboard history. With a broken config, neither its limits nor the
    // apps to ignore are known: show what is there, delete and record nothing.
    let mut clip_cfg = controller.engine.borrow().config.clipboard.clone();
    if !config_ok {
        (clip_cfg.max_items, clip_cfg.keep_days) = (usize::MAX, u64::MAX);
    }
    if clip_cfg.enabled {
        *controller.clips.borrow_mut() = History::load(paths::data_dir().join("clipboard.jsonl"), clip_cfg.max_items, clip_cfg.keep_days);
        controller.clip_seen.set(objc2_app_kit::NSPasteboard::generalPasteboard().changeCount());
    }
    // Debug runs never record your real clipboard.
    if clip_cfg.enabled && !passive_debug() {
        let block = RcBlock::new(|_: NonNull<objc2_foundation::NSTimer>| {
            with(|c| c.poll_clipboard());
        });
        if config_ok {
            let timer = unsafe { objc2_foundation::NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.4, true, &block) };
            timer.setTolerance(0.2);
            *controller._clip_timer.borrow_mut() = Some(timer);
        }
        if !clip_cfg.hotkey.is_empty() && !passive_debug() && std::env::var_os("GLINT_NO_HOTKEY").is_none() {
            match glint_core::hotkey::parse(&clip_cfg.hotkey).and_then(|hk| hotkey::register(hk, hotkey::CLIPBOARD, on_clipboard_hotkey)) {
                Ok(reg) => *controller._clip_hotkey.borrow_mut() = Some(reg),
                Err(e) => eprintln!("glint: clipboard hotkey {:?}: {e}", clip_cfg.hotkey),
            }
        }
    }

    // Auto-update (not for sandboxed or debug runs).
    if controller.engine.borrow().config.update.auto && !passive_debug() && std::env::var_os("GLINT_HOME").is_none() {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(90));
            loop {
                check_for_update(false);
                std::thread::sleep(std::time::Duration::from_secs(glint_core::update::CHECK_EVERY));
            }
        });
    }

    if first_run && !passive_debug() && std::env::var_os("GLINT_NO_HOTKEY").is_none() && hotkey_spec != glint_core::setup::HOTKEY {
        // After launch finishes, so the dialog comes up in front.
        DispatchQueue::main().exec_async(|| {
            with(|c| c.offer_setup());
        });
    }

    // Development aid: `GLINT_DEBUG_QUERY="saf"` types a query after launch;
    // a leading `?` asks Claude instead (`GLINT_DEBUG_QUERY="?what is 2+2"`).
    if let Ok(q) = std::env::var("GLINT_DEBUG_QUERY") {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            DispatchQueue::main().exec_async(move || {
                with(|c| c.debug_query(&q));
            });
        });
    }
}

impl Controller {
    /// First launch: offer to take ⌘Space over from Spotlight (what
    /// `glint setup` does). One click; undo with `glint setup --undo`.
    fn offer_setup(&self) {
        use glint_core::setup::{self, Setup};
        let alert = objc2_app_kit::NSAlert::new(self.mtm);
        alert.setMessageText(ns_string!("Use ⌘Space for Glint?"));
        alert.setInformativeText(ns_string!(
            "Glint can move to your Applications folder, take ⌘Space over \
             from Spotlight and start at login. Spotlight keeps working from the menu bar.\n\n\
             Undo any time: run `glint setup --undo` in a terminal."
        ));
        alert.addButtonWithTitle(ns_string!("Use ⌘Space"));
        alert.addButtonWithTitle(ns_string!("Keep ⌥Space"));
        #[allow(deprecated)]
        NSApplication::sharedApplication(self.mtm).activateIgnoringOtherApps(true);
        if alert.runModal() != objc2_app_kit::NSAlertFirstButtonReturn {
            return;
        }
        let exe = std::env::current_exe().map(|p| setup::stable_exe(&p)).unwrap_or_default();
        match Setup::default().apply(&exe) {
            Ok(report) => {
                // Take the new hotkey now; no restart needed.
                *self._hotkey.borrow_mut() = None;
                let notice = match glint_core::hotkey::parse(setup::HOTKEY).and_then(|hk| hotkey::register(hk, hotkey::MAIN, on_hotkey)) {
                    Ok(reg) => {
                        *self._hotkey.borrow_mut() = Some(reg);
                        report.warnings.first().map_or("Glint is on ⌘Space now".to_string(), |w| format!("⚠︎ {w}"))
                    }
                    Err(e) => format!("⚠︎ Hotkey ⌘Space: {e}"),
                };
                self.set_placeholder(&notice);
                self.show();
            }
            Err(e) => {
                self.set_placeholder(&format!("⚠︎ Setup failed: {e}"));
                self.show();
            }
        }
    }
}

/// macOS's spelling suggestions for a word no dictionary knows.
fn spelling_guesses(word: &str) -> Vec<String> {
    let checker = objc2_app_kit::NSSpellChecker::sharedSpellChecker();
    let s = NSString::from_str(word);
    let range = NSRange::new(0, s.length());
    checker
        .guessesForWordRange_inString_language_inSpellDocumentWithTag(range, &s, None, 0)
        .map(|a| a.iter().map(|g| g.to_string()).filter(|g| dictionary::knows(g)).collect())
        .unwrap_or_default()
}

/// Press ⌘V in the app in front once the panel is gone.
fn paste_soon() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(90));
        system::press_cmd(system::KEY_V);
    });
}

/// Check (and with Homebrew, install) an update; report on the main thread.
/// Blocking: run on a background thread.
fn check_for_update(manual: bool) {
    let exe = std::env::current_exe().unwrap_or_default();
    let log = paths::data_dir().join("update.log");
    let result = glint_core::update::check_and_install(&exe, true, &log);
    DispatchQueue::main().exec_async(move || {
        with(|c| c.update_result(result, manual));
    });
}

/// The search field's height for `font`.
fn search_field_height(font: &objc2_app_kit::NSFont) -> f64 {
    objc2_app_kit::NSLayoutManager::new().defaultLineHeightForFont(font).ceil() + 4.0
}

/// AppKit draws the placeholder of a `usesSingleLineMode` text field higher
/// than the text you type into it (about 5 pt with Menlo or a Nerd Font,
/// focused or not); typed text sits at the reported first baseline. Render a
/// placeholder "H" off-screen in an identically configured field, find where
/// its ink lands, and return the baseline offset (points; negative = down)
/// that puts it where typed text goes. 0 if it can't be measured.
fn placeholder_shift(mtm: MainThreadMarker, font: &objc2_app_kit::NSFont) -> f64 {
    let h = search_field_height(font);
    let field = NSTextField::new(mtm);
    field.setBezeled(false);
    field.setBordered(false);
    field.setDrawsBackground(false);
    field.setFont(Some(font));
    if let Some(cell) = field.cell() {
        cell.setScrollable(true);
        cell.setWraps(false);
        cell.setUsesSingleLineMode(true);
    }
    field.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(4.0 * h, h)));
    let attrs = style::attrs(font, &NSColor::blackColor(), None);
    field.setPlaceholderAttributedString(Some(&style::attributed("H", &attrs)));
    let bounds = field.bounds();
    let Some(rep) = field.bitmapImageRepForCachingDisplayInRect(bounds) else { return 0.0 };
    field.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    let (pw, ph) = (rep.pixelsWide(), rep.pixelsHigh());
    let ink = |y: isize| (0..pw).any(|x| rep.colorAtX_y(x, y).is_some_and(|c| c.alphaComponent() > 0.5));
    let rows: Vec<isize> = (0..ph).filter(|&y| ink(y)).collect();
    let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) else { return 0.0 };
    let scale = ph as f64 / h;
    let drawn_mid = (top + bottom + 1) as f64 / 2.0 / scale;
    // Where typed text's capitals are centred (the field editor follows the
    // reported first baseline).
    let typed_mid = field.firstBaselineOffsetFromTop() - font.capHeight() / 2.0;
    drawn_mid - typed_mid
}

/// `GLINT_DEMO=<file>` plays a script against the (unfocused) panel, for
/// recording demos (see `scripts/demo.sh`). One command per line:
/// `type <text>`, `clear`, `down`, `up`, `tab`, `ask`, `terminal`, `esc`, `key <cmd+shift+g>`, `wait <ms>`,
/// `wait_claude`, `mark <caption>` (printed with a Unix timestamp), `quit`.
fn run_demo(script: String) {
    let text = std::fs::read_to_string(&script).unwrap_or_default();
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        let step = |cmd: &'static str, arg: String| -> bool {
            let (tx, rx) = std::sync::mpsc::channel();
            DispatchQueue::main().exec_async(move || {
                let busy = with(|c| c.demo_step(cmd, &arg)).unwrap_or(false);
                let _ = tx.send(busy);
            });
            rx.recv().unwrap_or(false)
        };
        let pause = |ms: u64| std::thread::sleep(std::time::Duration::from_millis(ms));
        pause(800);
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (cmd, arg) = line.split_once(' ').unwrap_or((line, ""));
            match cmd {
                "type" => {
                    for ch in arg.chars() {
                        step("char", ch.to_string());
                        pause(if ch == ' ' { 140 } else { 95 });
                    }
                }
                "wait" => pause(arg.parse().unwrap_or(500)),
                "wait_claude" => {
                    pause(300);
                    while step("noop", String::new()) && start.elapsed().as_secs() < 300 {
                        pause(100);
                    }
                }
                "mark" => eprintln!("DEMO {:.3} {arg}", now()),
                "quit" => {
                    eprintln!("DEMO {:.3} END", now());
                    DispatchQueue::main().exec_async(|| {
                        let mtm = MainThreadMarker::new().unwrap();
                        NSApplication::sharedApplication(mtm).terminate(None);
                    });
                    return;
                }
                "clear" => drop(step("clear", String::new())),
                "down" => drop(step("down", String::new())),
                "up" => drop(step("up", String::new())),
                "tab" => drop(step("tab", String::new())),
                "ask" => drop(step("ask", String::new())),
                "terminal" => drop(step("terminal", String::new())),
                "key" => drop(step("key", arg.to_string())),
                "esc" => drop(step("esc", String::new())),
                other => eprintln!("glint demo: unknown command {other:?}"),
            }
        }
    });
}

fn install_main_menu(mtm: MainThreadMarker) {
    // An accessory app shows no menu bar, but ⌘C/⌘V/⌘A/⌘Z in the search field
    // are dispatched through the main menu's key equivalents.
    let app = NSApplication::sharedApplication(mtm);
    let main = NSMenu::new(mtm);
    let edit_item = NSMenuItem::new(mtm);
    let edit = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Edit"));
    for (title, action, key, shift) in [
        ("Undo", sel!(undo:), "z", false),
        ("Redo", sel!(redo:), "z", true),
        ("Cut", sel!(cut:), "x", false),
        ("Copy", sel!(copy:), "c", false),
        ("Paste", sel!(paste:), "v", false),
        ("Select All", sel!(selectAll:), "a", false),
    ] {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str(key))
        };
        if shift {
            item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
        }
        edit.addItem(&item);
    }
    edit_item.setSubmenu(Some(&edit));
    main.addItem(&edit_item);
    app.setMainMenu(Some(&main));
}

fn symbol(name: &str, size: f64, weight: f64) -> Option<Retained<NSImage>> {
    let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, weight);
    img.imageWithSymbolConfiguration(&cfg)
}

fn label(mtm: MainThreadMarker, size: f64, color: &NSColor) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(ns_string!(""), mtm);
    let _ = size;
    l.setFont(Some(&style::ui().small_font()));
    l.setTextColor(Some(color));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l
}

impl Controller {
    fn new(mtm: MainThreadMarker, delegate: &GlintDelegate, config: Config) -> Self {
        let width = config.appearance.width.clamp(480.0, 1400.0);
        let max_rows = config.appearance.max_rows.clamp(3, 20) as f64;
        let ui = style::ui();
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, ui.search_bar_height));

        // --- Panel -------------------------------------------------------
        let panel: Retained<GlintPanel> = unsafe {
            msg_send![
                super(GlintPanel::alloc(mtm).set_ivars(())),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setLevel(NSStatusWindowLevel);
        panel.setFloatingPanel(true);
        panel.setHidesOnDeactivate(false);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::MoveToActiveSpace
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Transient,
        );
        panel.setDelegate(Some(ProtocolObject::from_ref(delegate)));

        // --- Background ----------------------------------------------------
        let content = FlippedView::new(mtm, frame);
        content.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        let round = |view: &NSView, radius: f64| unsafe {
            view.setWantsLayer(true);
            let layer: *mut AnyObject = msg_send![view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setCornerRadius: radius];
                let _: () = msg_send![layer, setMasksToBounds: true];
            }
        };
        if ui.terminal {
            // Terminal look: your terminal's background color (and opacity),
            // optionally over a blur, with a hairline border.
            let appearance_name = unsafe { if ui.dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
            if let Some(appearance) = NSAppearance::appearanceNamed(appearance_name) {
                panel.setAppearance(Some(&appearance));
            }
            let root: Retained<NSView> = if ui.blur {
                let fx = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
                fx.setMaterial(NSVisualEffectMaterial::HUDWindow);
                fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                fx.setState(NSVisualEffectState::Active);
                Retained::into_super(fx)
            } else {
                Retained::into_super(FlippedView::new(mtm, frame))
            };
            round(&root, ui.corner_radius);
            let bg = NSBox::new(mtm);
            bg.setBoxType(NSBoxType::Custom);
            bg.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
            bg.setFillColor(&ui.background);
            bg.setBorderColor(&ui.faint);
            bg.setBorderWidth(1.0);
            bg.setCornerRadius(ui.corner_radius);
            bg.setContentViewMargins(NSSize::new(0.0, 0.0));
            bg.setFrame(frame);
            bg.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
            root.addSubview(&bg);
            root.addSubview(&content);
            panel.setContentView(Some(&root));
        } else if ui.liquid_glass && objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some() {
            let glass = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
            glass.setCornerRadius(ui.corner_radius);
            glass.setContentView(Some(&content));
            panel.setContentView(Some(&glass));
        } else {
            let fx = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
            fx.setMaterial(NSVisualEffectMaterial::Popover);
            fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            fx.setState(NSVisualEffectState::Active);
            round(&fx, ui.corner_radius);
            fx.addSubview(&content);
            panel.setContentView(Some(&fx));
        }

        // --- Search bar ----------------------------------------------------
        let search_icon = NSImageView::new(mtm);
        if let Some(img) = symbol("magnifyingglass", 19.0, 0.23) {
            search_icon.setImage(Some(&img));
        }
        search_icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        search_icon.setHidden(ui.terminal);
        content.addSubview(&search_icon);

        let prompt = NSTextField::labelWithString(ns_string!("❯"), mtm);
        prompt.setFont(Some(&ui.font(ui.search_font().pointSize(), true)));
        prompt.setTextColor(Some(&ui.accent));
        prompt.setHidden(!ui.terminal);
        content.addSubview(&prompt);

        let field = NSTextField::new(mtm);
        field.setBezeled(false);
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setFont(Some(&ui.search_font()));
        field.setTextColor(Some(&ui.fg));
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(delegate))) };
        if let Some(cell) = field.cell() {
            cell.setScrollable(true);
            cell.setWraps(false);
            cell.setUsesSingleLineMode(true);
        }
        content.addSubview(&field);

        let divider = NSBox::new(mtm);
        divider.setBoxType(NSBoxType::Separator);
        content.addSubview(&divider);

        // --- Results -------------------------------------------------------
        let results = ResultsView::new(mtm, NSRect::ZERO);
        results.setClipsToBounds(true);
        content.addSubview(&results);

        // --- Claude pane ---------------------------------------------------
        let claude_scroll = NSTextView::scrollableTextView(mtm);
        claude_scroll.setDrawsBackground(false);
        claude_scroll.setHasVerticalScroller(true);
        claude_scroll.setAutohidesScrollers(true);
        let claude_text = claude_scroll
            .documentView()
            .and_then(|v| v.downcast::<NSTextView>().ok())
            .expect("scrollableTextView has a text view");
        claude_text.setEditable(false);
        claude_text.setSelectable(true);
        claude_text.setDrawsBackground(false);
        claude_text.setRichText(true);
        claude_text.setTextContainerInset(NSSize::new(16.0, 14.0));
        claude_scroll.setHidden(true);
        content.addSubview(&claude_scroll);

        // --- Footer --------------------------------------------------------
        let footer_divider = NSBox::new(mtm);
        footer_divider.setBoxType(NSBoxType::Separator);
        content.addSubview(&footer_divider);
        let footer_left = label(mtm, 11.5, &NSColor::secondaryLabelColor());
        let footer_right = label(mtm, 11.5, &NSColor::tertiaryLabelColor());
        footer_right.setAlignment(objc2_app_kit::NSTextAlignment::Right);
        content.addSubview(&footer_left);
        content.addSubview(&footer_right);

        // --- Engine ----------------------------------------------------------
        static PENDING: AtomicBool = AtomicBool::new(false);
        let notify = Arc::new(|| {
            if !PENDING.swap(true, Ordering::AcqRel) {
                DispatchQueue::main().exec_async(|| {
                    PENDING.store(false, Ordering::Release);
                    with(|c| c.refresh_files());
                });
            }
        });
        let claude_cwd = paths::expand(&config.claude.cwd);
        let mut engine = Engine::new(config, notify);
        engine.sync_bookmarks(crate::actions::default_browser().as_deref());
        // Warm the login-shell PATH lookup so the first question starts instantly.
        std::thread::spawn(|| {
            claude::login_path();
        });

        let row_block = ui.row_height * max_rows + ui.header_height * 2.0;
        Self {
            mtm,
            panel,
            content,
            search_icon,
            prompt,
            field,
            divider,
            results,
            claude_scroll,
            claude_text,
            footer_divider,
            footer_left,
            footer_right,
            engine: RefCell::new(engine),
            st: RefCell::new(State {
                mode: Mode::Search,
                results: Results::default(),
                rows: Vec::new(),
                search_text: String::new(),
                chat_draft: None,
                dict: None,
                dict_hint: None,
                help: false,
                chat: Chat { handle: None, session_id: None, cwd: claude_cwd, blocks: Vec::new(), started: None, answering: false, text: None },
            }),
            icons: RefCell::new(HashMap::new()),
            footer_widths: RefCell::new(HashMap::new()),
            width,
            max_list_height: row_block,
            hiding: Cell::new(false),
            placeholder_shift: Cell::new(None),
            restart_pending: Cell::new(false),
            clips: RefCell::new(History::default()),
            clip_seen: Cell::new(-1),
            past: RefCell::new(Past::default()),
            clip_paused: Cell::new(false),
            clip_snapshot: RefCell::new(None),
            selection: RefCell::new(None),
            asked_ax: Cell::new(false),
            claude_run: Cell::new(0),
            dict_gen: Cell::new(0),
            vim_on: Cell::new(false),
            vim_normal: Cell::new(false),
            vim_keys: RefCell::new(vim::Keys::default()),
            ex_mode: Cell::new(false),
            ex_saved: RefCell::new(String::new()),
            flash: RefCell::new(None),
            user_moved: Cell::new(false),
            _delegate: delegate.retain(),
            _hotkey: RefCell::new(None),
            _clip_hotkey: RefCell::new(None),
            _clip_timer: RefCell::new(None),
            _monitor: RefCell::new(None),
            _status_item: RefCell::new(None),
        }
    }

    fn install_key_monitor(&self) {
        let block = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
            let ev = unsafe { event.as_ref() };
            if with(|c| c.handle_key(ev)).unwrap_or(false) { ptr::null_mut() } else { event.as_ptr() }
        });
        let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &block) };
        *self._monitor.borrow_mut() = monitor;
    }

    fn install_status_item(&self, delegate: &GlintDelegate) {
        let mtm = self.mtm;
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(objc2_app_kit::NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            if let Some(img) = symbol("sparkle.magnifyingglass", 14.0, 0.0) {
                img.setTemplate(true);
                button.setImage(Some(&img));
            }
        }
        let menu = NSMenu::new(mtm);
        for (title, action, key) in [
            ("Open Glint", sel!(showPanel:), ""),
            ("Reload Index", sel!(reloadIndex:), ""),
            ("Restart Glint", sel!(restartGlint:), "r"),
            ("Settings…", sel!(openSettings:), ","),
        ] {
            let mi = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str(key))
            };
            unsafe { mi.setTarget(Some(delegate)) };
            menu.addItem(&mi);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let quit = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), ns_string!("Quit Glint"), Some(sel!(terminate:)), ns_string!("q"))
        };
        menu.addItem(&quit);
        item.setMenu(Some(&menu));
        *self._status_item.borrow_mut() = Some(item);
    }

    fn set_placeholder(&self, text: &str) {
        let ui = style::ui();
        let color = if ui.terminal { ui.faint.clone() } else { NSColor::placeholderTextColor() };
        let font = ui.search_font();
        let shift = match self.placeholder_shift.get() {
            Some(s) => s,
            None => {
                let s = placeholder_shift(self.mtm, &font);
                debug!("placeholder shift {s:.2} pt");
                self.placeholder_shift.set(Some(s));
                s
            }
        };
        let attrs = style::attrs_shifted(&font, &color, Some(NSLineBreakMode::ByTruncatingTail), shift);
        self.field.setPlaceholderAttributedString(Some(&style::attributed(text, &attrs)));
    }

    fn debug_query(&self, q: &str) {
        debug!("debug query {q:?}");
        if let Some(rest) = q.strip_prefix("clip:") {
            self.enter_clipboard_mode();
            self.field.setStringValue(&NSString::from_str(rest));
            self.on_text_changed();
        } else if let Some(rest) = q.strip_prefix("hist:") {
            self.enter_history_mode();
            self.set_field(rest);
            self.on_text_changed();
        } else if let Some((query, keys)) = q.strip_prefix("vim:").and_then(|r| r.split_once('|')) {
            // `vim:saf|j j y y`: type a query, esc to Normal mode, then the keys.
            self.field.setStringValue(&NSString::from_str(query));
            self.on_text_changed();
            self.set_vim_normal(true);
            for key in keys.split(' ').filter(|k| !k.is_empty()) {
                if key == ":" {
                    self.enter_ex();
                    continue;
                }
                if self.ex_mode.get() && key == "<CR>" {
                    self.run_ex();
                    continue;
                }
                if self.ex_mode.get() {
                    let line = format!("{}{}", self.field.stringValue(), key.replace('_', " "));
                    self.field.setStringValue(&NSString::from_str(&line));
                    continue;
                }
                let cmd = self.vim_keys.borrow_mut().feed(key);
                let mode = self.st.borrow().mode;
                match cmd {
                    Some(cmd) => self.vim_cmd(cmd, mode),
                    None => self.update_footer(),
                }
            }
        } else if let Some((title, text)) = q.strip_prefix("act:").and_then(|r| r.split_once('|')) {
            *self.selection.borrow_mut() = Some(text.to_string());
            self.run_text_action(title);
        } else if let Some(text) = q.strip_prefix("sel:") {
            self.field.setStringValue(ns_string!(""));
            self.got_selection(Some(text.to_string()), String::new());
        } else if let Some(prompt) = q.strip_prefix('?') {
            let cwd = paths::expand(&self.engine.borrow().config.claude.cwd);
            self.start_chat(prompt.to_string(), cwd);
        } else {
            self.field.setStringValue(&NSString::from_str(q));
            self.on_text_changed();
        }
    }

    // ------------------------------------------------------------------
    // Show / hide
    // ------------------------------------------------------------------

    pub fn toggle(&self) {
        if self.panel.isVisible() && self.panel.isKeyWindow() {
            self.hide();
        } else {
            self.show();
        }
    }

    pub fn show(&self) {
        debug!("show");
        let mtm = self.mtm;
        let mouse = NSEvent::mouseLocation();
        let screens = NSScreen::screens(mtm);
        let screen = screens
            .iter()
            .find(|s| {
                let f = s.frame();
                mouse.x >= f.origin.x && mouse.x < f.origin.x + f.size.width && mouse.y >= f.origin.y && mouse.y < f.origin.y + f.size.height
            })
            .or_else(|| NSScreen::mainScreen(mtm));
        if let Some(screen) = screen {
            let vf = screen.visibleFrame();
            let x = vf.origin.x + (vf.size.width - self.width) / 2.0;
            let top = vf.origin.y + vf.size.height * 0.78;
            self.panel.setFrameTopLeftPoint(NSPoint::new(x.round(), top.round()));
        }
        self.layout();
        self.engine.borrow_mut().refresh_bookmarks();
        if passive_debug() {
            // Visible for screenshots, but never steals keyboard focus.
            self.panel.orderFrontRegardless();
            return;
        }
        self.capture_selection();
        // Always open ready to type.
        if self.ex_mode.get() {
            self.cancel_ex();
        }
        self.set_vim_normal(false);
        self.panel.makeKeyAndOrderFront(None);
        self.panel.makeFirstResponder(Some(&self.field));
        // Select the previous query so typing replaces it (Spotlight behaviour).
        if let Some(editor) = unsafe { self.panel.fieldEditor_forObject(false, Some(&self.field)) } {
            unsafe { editor.selectAll(None) };
            if let Ok(tv) = editor.downcast::<NSTextView>() {
                tv.setInsertionPointColor(Some(&style::ui().cursor));
            }
        }
    }

    pub fn hide(&self) {
        debug!("hide (visible={})\n{}", self.panel.isVisible(), std::backtrace::Backtrace::force_capture());
        if self.hiding.replace(true) {
            return;
        }
        if self.panel.isVisible() {
            self.panel.orderOut(None);
        }
        // Half a `:` command: put the query back before anything looks at it.
        if self.ex_mode.get() {
            self.cancel_ex();
        }
        let (mode, text_run) = {
            let st = self.st.borrow();
            (st.mode, st.chat.text.is_some())
        };
        if matches!(mode, Mode::Clipboard | Mode::History) {
            self.leave_list_mode(None);
        }
        if let Err(e) = self.past.borrow_mut().prune() {
            eprintln!("glint: history: {e}");
        }
        // A text action is done with once you leave: open on search next time.
        if mode == Mode::Claude && text_run {
            self.st.borrow_mut().chat.text = None;
            self.leave_claude_mode();
        }
        self.engine.borrow_mut().save();
        self.hiding.set(false);
        if self.restart_pending.get() {
            // Not at once: what you just chose may still have to press ⌘V
            // or open a terminal. (Opened again by then: the next time.)
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(2));
                DispatchQueue::main().exec_async(|| {
                    with(|c| {
                        if c.restart_pending.get() && !c.panel.isVisible() {
                            c.restart();
                        }
                    });
                });
            });
        }
    }

    /// Show what an update check found (`manual`: from the command, so say
    /// so even when there is nothing new).
    fn update_result(&self, result: Result<glint_core::update::Outcome, String>, manual: bool) {
        use glint_core::update::{Install, Outcome, install_kind};
        let note = match result {
            Ok(Outcome::Installed(v)) => {
                if self.panel.isVisible() {
                    self.restart_pending.set(true);
                    Some(format!("Glint {v} installed — it restarts when you close this panel"))
                } else {
                    self.restart();
                    None
                }
            }
            Ok(Outcome::Available(v)) => Some(match std::env::current_exe().map(|e| install_kind(&e)) {
                Ok(Install::Homebrew(_)) => format!("Glint {v} is out; Homebrew doesn't have it yet, trying again later"),
                _ => format!("Glint {v} is out: git pull && scripts/bundle.sh --install"),
            }),
            Ok(Outcome::UpToDate(v)) => manual.then(|| format!("Glint {v} is up to date")),
            Err(e) => {
                debug!("update check: {e}");
                manual.then(|| format!("⚠︎ Update check failed: {e}"))
            }
        };
        if let Some(n) = note {
            self.set_placeholder(&n);
        }
    }

    /// Quit and start again (a new version, a changed config, or just a
    /// fresh start): ⌘R, "Restart Glint", the menu bar, `glint restart`.
    pub fn restart(&self) {
        self.save();
        let exe = std::env::current_exe().unwrap_or_default();
        if glint_core::update::relaunch(&exe) {
            NSApplication::sharedApplication(self.mtm).terminate(None);
        }
    }

    pub fn save(&self) {
        self.engine.borrow_mut().save();
        if let Some(h) = self.st.borrow_mut().chat.handle.take() {
            h.cancel();
        }
    }

    pub fn reload(&self) {
        self.engine.borrow_mut().reload();
        self.engine.borrow_mut().sync_bookmarks(crate::actions::default_browser().as_deref());
        self.icons.borrow_mut().clear();
        self.update_footer();
    }

    pub fn open_config(&self) {
        self.hide();
        crate::actions::open_in_text_editor(&Config::path());
    }

    fn field_selection_empty(&self) -> bool {
        self.field.currentEditor().is_none_or(|e| e.selectedRange().length == 0)
    }

    /// Ask macOS for the Accessibility permission (once per run).
    fn ensure_accessibility(&self) -> bool {
        if system::trusted(false) {
            return true;
        }
        if !self.asked_ax.replace(true) {
            system::trusted(true);
        }
        false
    }

    // ------------------------------------------------------------------
    // Vim keys
    // ------------------------------------------------------------------

    /// A key with vim keys on. `None`: not a vim key here, handle as usual.
    fn vim_key(&self, ev: &NSEvent, mods: Mods, chars: &str, mode: Mode) -> Option<bool> {
        let code = ev.keyCode();
        if self.ex_mode.get() {
            return match code {
                53 => {
                    self.cancel_ex();
                    Some(true)
                }
                36 | 76 => {
                    self.run_ex();
                    Some(true)
                }
                _ => None,
            };
        }
        if !self.vim_normal.get() {
            // Insert mode: esc → Normal; ⌃w / ⌃u edit like a shell.
            return match code {
                53 => {
                    self.set_vim_normal(true);
                    Some(true)
                }
                _ if mods.ctrl && (chars == "w" || chars == "u") => {
                    if let Some(editor) = self.field.currentEditor() {
                        let action = if chars == "w" { sel!(deleteWordBackward:) } else { sel!(deleteToBeginningOfLine:) };
                        let _: () = unsafe { msg_send![&*editor, performSelector: action, withObject: ptr::null::<AnyObject>()] };
                    }
                    Some(true)
                }
                _ => None,
            };
        }
        // Normal mode: every key is a command (or swallowed).
        if code == 53 {
            self.vim_keys.borrow_mut().reset();
            if self.in_subview() {
                self.vim_back();
            } else {
                self.hide();
            }
            return Some(true);
        }
        let key = match code {
            36 | 76 => "<CR>".to_string(),
            48 if mods.shift => return Some(self.vim_back_bool()),
            48 => "<Tab>".to_string(),
            125 => "<Down>".to_string(),
            126 => "<Up>".to_string(),
            51 => "<BS>".to_string(),
            _ if mods.ctrl => format!("<C-{chars}>"),
            _ => {
                let typed = ev.characters().map(|s| s.to_string()).unwrap_or_default();
                let key = latin(ev, typed.clone());
                if mods.shift && key != typed { key.to_uppercase() } else { key }
            }
        };
        if key.is_empty() {
            return Some(true);
        }
        let cmd = self.vim_keys.borrow_mut().feed(&key);
        match cmd {
            Some(cmd) => self.vim_cmd(cmd, mode),
            None => self.update_footer(),
        }
        Some(true)
    }

    fn vim_back_bool(&self) -> bool {
        self.vim_back();
        true
    }

    /// Showing something other than the search results.
    fn in_subview(&self) -> bool {
        let st = self.st.borrow();
        st.mode != Mode::Search || st.dict.is_some() || st.help
    }

    /// Reading (Claude, a definition, help) rather than choosing from a list.
    fn in_document(&self) -> bool {
        let st = self.st.borrow();
        st.mode == Mode::Claude || (st.mode == Mode::Search && (st.dict.is_some() || st.help))
    }

    fn set_vim_normal(&self, normal: bool) {
        let normal = normal && self.vim_on.get();
        self.vim_normal.set(normal);
        self.vim_keys.borrow_mut().reset();
        if let Some(editor) = self.field.currentEditor()
            && let Ok(tv) = editor.downcast::<NSTextView>()
        {
            // No blinking caret in Normal mode: typing doesn't type.
            let color = if normal { NSColor::clearColor() } else { style::ui().cursor.clone() };
            tv.setInsertionPointColor(Some(&color));
        }
        self.refresh_prompt();
        self.update_footer();
    }

    /// The prompt glyph shows the mode, starship-style: ❯ Insert, ❮ Normal.
    fn refresh_prompt(&self) {
        let ui = style::ui();
        let normal = self.vim_normal.get();
        let (glyph, color) = match (self.st.borrow().mode, normal, self.ex_mode.get()) {
            (_, _, true) => (":", ui.accent.clone()),
            (Mode::Claude, false, _) => ("✻", style::claude_color()),
            (Mode::Claude, true, _) => ("✻", ui.green.clone()),
            (Mode::Clipboard, false, _) => ("⧉", ui.accent.clone()),
            (Mode::Clipboard, true, _) => ("⧉", ui.green.clone()),
            (Mode::History, false, _) => ("↺", ui.accent.clone()),
            (Mode::History, true, _) => ("↺", ui.green.clone()),
            (Mode::Search, false, _) => ("❯", ui.accent.clone()),
            (Mode::Search, true, _) => ("❮", ui.green.clone()),
        };
        self.prompt.setStringValue(&NSString::from_str(glyph));
        self.prompt.setTextColor(Some(&color));
    }

    fn mode_placeholder(&self) -> &'static str {
        match self.st.borrow().mode {
            Mode::Search => SEARCH_PLACEHOLDER,
            Mode::Claude => "Ask Claude Code…",
            Mode::Clipboard => "Search what you copied…",
            Mode::History => HISTORY_PLACEHOLDER,
        }
    }

    fn vim_cmd(&self, cmd: VimCmd, mode: Mode) {
        let doc = self.in_document();
        let ui = style::ui();
        let page_rows = ((self.results.bounds().size.height / ui.row_height).floor() as isize).max(1);
        let page_px = self.claude_scroll.contentView().bounds().size.height;
        let line_px = ui.body_font(false).boundingRectForFont().size.height.ceil() + 3.0;
        match cmd {
            VimCmd::Down(n) if doc => self.scroll_doc(line_px * n as f64),
            VimCmd::Up(n) if doc => self.scroll_doc(-line_px * n as f64),
            VimCmd::Down(n) => self.move_selection(n as isize),
            VimCmd::Up(n) => self.move_selection(-(n as isize)),
            VimCmd::Top if doc => self.scroll_doc(-1e9),
            VimCmd::Bottom if doc => self.scroll_doc(1e9),
            VimCmd::Top | VimCmd::Row(1) => self.move_selection(-100_000),
            VimCmd::Bottom => self.move_selection(100_000),
            VimCmd::Row(n) => {
                self.move_selection(-100_000);
                self.move_selection(n as isize - 1);
            }
            VimCmd::HalfDown if doc => self.scroll_doc(page_px / 2.0),
            VimCmd::HalfUp if doc => self.scroll_doc(-page_px / 2.0),
            VimCmd::PageDown if doc => self.scroll_doc(page_px - line_px),
            VimCmd::PageUp if doc => self.scroll_doc(-(page_px - line_px)),
            VimCmd::HalfDown => self.move_selection(page_rows / 2),
            VimCmd::HalfUp => self.move_selection(-page_rows / 2),
            VimCmd::PageDown => self.move_selection(page_rows),
            VimCmd::PageUp => self.move_selection(-page_rows),
            VimCmd::Open => match mode {
                Mode::Claude => {
                    let text_done = self.st.borrow().chat.text.is_some() && !self.st.borrow().chat.busy();
                    if text_done {
                        self.use_text_result(true);
                    } else {
                        self.set_vim_normal(false);
                    }
                }
                Mode::Clipboard => {
                    if let Some(id) = self.selected_clip() {
                        self.paste_clip(id, Mods::default());
                    }
                }
                Mode::History => self.open_past(),
                Mode::Search if self.st.borrow().dict.is_some() => self.definition_return(),
                Mode::Search => {
                    if let Some(item) = self.selected_item() {
                        self.activate(&item, Mods::default());
                    }
                }
            },
            VimCmd::OpenAlt | VimCmd::Reveal if mode == Mode::Search && !doc => {
                if let Some(item) = self.selected_item() {
                    let alt = cmd == VimCmd::Reveal;
                    self.activate(&item, Mods { cmd: !alt, alt, ..Mods::default() });
                }
            }
            VimCmd::Yank => self.yank(),
            VimCmd::Put if mode == Mode::Clipboard => {
                if let Some(id) = self.selected_clip() {
                    self.paste_clip(id, Mods::default());
                }
            }
            VimCmd::Put if mode == Mode::Search && !doc => {
                let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
                if let Some(s) = pb.stringForType(unsafe { objc2_app_kit::NSPasteboardTypeString }) {
                    let line = s.to_string().lines().next().unwrap_or("").trim().to_string();
                    self.field.setStringValue(&NSString::from_str(&line));
                    self.on_text_changed();
                }
            }
            VimCmd::Delete if mode == Mode::Clipboard => self.delete_clip(),
            VimCmd::Delete if mode == Mode::History => self.forget_past(),
            VimCmd::History => self.enter_history_mode(),
            VimCmd::Claude if mode == Mode::History => {
                self.ask_past();
                self.set_vim_normal(false);
            }
            VimCmd::Mark if mode == Mode::Clipboard => self.pin_clip(),
            VimCmd::Insert | VimCmd::Append | VimCmd::InsertStart | VimCmd::AppendEnd => {
                self.set_vim_normal(false);
                if let Some(editor) = self.field.currentEditor() {
                    let len = self.field.stringValue().length();
                    match cmd {
                        VimCmd::InsertStart => editor.setSelectedRange(NSRange::new(0, 0)),
                        VimCmd::Append | VimCmd::AppendEnd => editor.setSelectedRange(NSRange::new(len, 0)),
                        _ => {}
                    }
                }
            }
            VimCmd::Change | VimCmd::Search => {
                if cmd == VimCmd::Search && self.in_subview() {
                    self.vim_back();
                }
                self.field.setStringValue(ns_string!(""));
                self.on_text_changed();
                self.set_vim_normal(false);
            }
            VimCmd::Ex => self.enter_ex(),
            VimCmd::Help => self.show_help(),
            VimCmd::Back => self.vim_back(),
            VimCmd::Quit => self.hide(),
            VimCmd::Claude if mode == Mode::Search => {
                self.tab();
                self.set_vim_normal(false);
            }
            _ => {}
        }
        self.refresh_prompt();
        self.update_footer();
    }

    /// `h`: back to the search results from wherever you are.
    fn vim_back(&self) {
        let (mode, dict, help) = {
            let st = self.st.borrow();
            (st.mode, st.dict.is_some(), st.help)
        };
        match mode {
            Mode::Claude => self.leave_claude_mode(),
            Mode::Clipboard | Mode::History => self.leave_list_mode(None),
            Mode::Search if help => {
                self.st.borrow_mut().help = false;
                self.on_text_changed();
                self.layout();
            }
            Mode::Search if dict => {
                self.field.setStringValue(ns_string!(""));
                self.on_text_changed();
            }
            Mode::Search => {}
        }
        self.refresh_prompt();
        self.update_footer();
    }

    /// `yy`: copy what's in front of you — the selected result's path or
    /// value, Claude's answer, the definition.
    fn yank(&self) {
        let (mode, dict_text) = {
            let st = self.st.borrow();
            (st.mode, st.dict.as_ref().and_then(|d| d.entries.first().map(|e| e.text.clone())))
        };
        let text = match mode {
            Mode::Claude => self.st.borrow().chat.blocks.iter().rev().find_map(|b| match b {
                Block::Assistant(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                _ => None,
            }),
            Mode::Clipboard => {
                if let Some(id) = self.selected_clip() {
                    let clip = self.clips.borrow().get(id).cloned();
                    if let Some(c) = clip {
                        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
                        crate::clipwatch::write(&pb, &c);
                        self.clip_seen.set(pb.changeCount());
                        *self.flash.borrow_mut() = Some("yanked".into());
                    }
                }
                return;
            }
            Mode::Search if dict_text.is_some() => dict_text,
            Mode::Search | Mode::History => self.selected_item().map(|item| match &item.action {
                Action::Open(p) => p.to_string_lossy().into_owned(),
                Action::Copy(t) => t.clone(),
                Action::OpenUrl(url) | Action::Search { url, .. } => url.clone(),
                _ => item.title.clone(),
            }),
        };
        if let Some(t) = text {
            crate::actions::copy_to_clipboard(&t);
            let lines = t.lines().count();
            *self.flash.borrow_mut() = Some(if lines > 1 { format!("{lines} lines yanked") } else { "yanked".into() });
        }
    }

    fn scroll_doc(&self, dy: f64) {
        let clip = self.claude_scroll.contentView();
        let mut p = clip.bounds().origin;
        let max = (self.claude_text.frame().size.height - clip.bounds().size.height).max(0.0);
        p.y = (p.y + dy).clamp(0.0, max);
        clip.scrollToPoint(p);
        self.claude_scroll.reflectScrolledClipView(&clip);
    }

    fn enter_ex(&self) {
        *self.ex_saved.borrow_mut() = self.field.stringValue().to_string();
        self.ex_mode.set(true);
        self.vim_normal.set(false);
        self.field.setStringValue(ns_string!(""));
        self.set_placeholder("q · qa · restart · e · clip · his · define word · update · reload · 42 · set novim · h");
        if let Some(editor) = self.field.currentEditor()
            && let Ok(tv) = editor.downcast::<NSTextView>()
        {
            tv.setInsertionPointColor(Some(&style::ui().cursor));
        }
        self.refresh_prompt();
        self.update_footer();
    }

    /// Leave the command line, putting the query back.
    fn cancel_ex(&self) {
        self.ex_mode.set(false);
        let saved = std::mem::take(&mut *self.ex_saved.borrow_mut());
        self.field.setStringValue(&NSString::from_str(&saved));
        self.set_placeholder(self.mode_placeholder());
        self.set_vim_normal(true);
    }

    fn run_ex(&self) {
        let line = self.field.stringValue().to_string();
        self.cancel_ex();
        match vim::parse_ex(&line) {
            Ex::Close => self.hide(),
            Ex::QuitGlint => NSApplication::sharedApplication(self.mtm).terminate(None),
            Ex::Restart => self.restart(),
            Ex::Config => self.open_config(),
            Ex::Clipboard => self.enter_clipboard_mode(),
            Ex::History => self.enter_history_mode(),
            Ex::Define(word) => {
                if self.st.borrow().mode != Mode::Search {
                    self.vim_back();
                }
                self.field.setStringValue(&NSString::from_str(&format!("define {word}")));
                self.on_text_changed();
            }
            Ex::Update => {
                self.set_placeholder("Checking for updates…");
                std::thread::spawn(|| check_for_update(true));
            }
            Ex::Reload => {
                self.reload();
                *self.flash.borrow_mut() = Some("reloaded".into());
            }
            Ex::Help => self.show_help(),
            Ex::Row(n) => {
                let mode = self.st.borrow().mode;
                self.vim_cmd(VimCmd::Row(n), mode);
            }
            Ex::Vim(on) => {
                self.vim_on.set(on);
                *self.flash.borrow_mut() = Some(if on { "vim keys on" } else { "vim keys off (this session; [vim] in the config)" }.into());
                self.set_vim_normal(on);
            }
            Ex::Unknown(c) => *self.flash.borrow_mut() = Some(format!("E492: Not an editor command: {c}")),
        }
        self.update_footer();
    }

    /// The key cheat sheet, in place of the results.
    fn show_help(&self) {
        if self.st.borrow().mode != Mode::Search {
            self.vim_back();
        }
        {
            let mut st = self.st.borrow_mut();
            st.help = true;
            st.dict = None;
            st.rows.clear();
        }
        self.results.set_rows(Vec::new(), None);
        let ui = style::ui();
        let out = NSMutableAttributedString::new();
        let para = NSMutableParagraphStyle::new();
        para.setParagraphSpacing(4.0);
        // ~14 characters for the keys column (font metrics' max width is
        // useless with Nerd Fonts' wide icon glyphs).
        let key_w = (ui.body_font(true).pointSize() * 0.62 * 14.0).round();
        para.setHeadIndent(key_w);
        let tab = unsafe {
            objc2_app_kit::NSTextTab::initWithTextAlignment_location_options(
                objc2_app_kit::NSTextTab::alloc(),
                objc2_app_kit::NSTextAlignment::Left,
                key_w,
                &objc2_foundation::NSDictionary::new(),
            )
        };
        para.setTabStops(Some(&NSArray::from_retained_slice(&[tab])));
        let push = |t: &str, font: &objc2_app_kit::NSFont, color: &NSColor| {
            out.appendAttributedString(&style::attributed(t, &style::attrs_with_para(font, color, &para)));
        };
        let intro = NSMutableParagraphStyle::new();
        intro.setParagraphSpacing(4.0);
        out.appendAttributedString(&style::attributed("Vim keys\n", &style::attrs_with_para(&ui.headword_font(), &ui.fg, &intro)));
        out.appendAttributedString(&style::attributed(
            "The panel opens in Insert mode, so you can just type. Turn them off with :set novim, or [vim] enabled = false in the config.\n",
            &style::attrs_with_para(&ui.small_font(), &ui.dim, &intro),
        ));
        for (section, keys) in vim::HELP {
            push(&format!("\n{}\n", section.to_uppercase()), &ui.small_font(), &ui.green);
            for (k, what) in *keys {
                push(k, &ui.body_font(true), &ui.accent);
                push(&format!("\t{what}\n"), &ui.body_font(false), &ui.fg);
            }
        }
        if let Some(storage) = unsafe { self.claude_text.textStorage() } {
            storage.setAttributedString(&out);
        }
        self.claude_text.scrollRangeToVisible(NSRange::new(0, 0));
        self.layout();
        self.update_footer();
    }

    fn vim_hints(&self, st: &State) -> Vec<(&'static str, &'static str)> {
        match st.mode {
            Mode::Claude if st.chat.text.is_some() && !st.chat.busy() => vec![("↩", "use result"), ("yy", "yank"), ("j/k", "scroll"), ("i", "refine"), ("h", "back")],
            Mode::Claude => vec![("j/k", "scroll"), ("i", "reply"), ("yy", "yank"), ("h", "back"), ("q", "close")],
            Mode::Clipboard => vec![("j/k", "move"), ("p", "paste"), ("yy", "copy"), ("dd", "delete"), ("m", "pin"), ("h", "back")],
            Mode::History if past_selected(st, &self.results) => {
                vec![("j/k", "move"), ("↩", "reuse"), ("⇥", "claude"), ("dd", "forget"), ("yy", "copy"), ("h", "back")]
            }
            Mode::History => vec![("j/k", "move"), ("↩", "change"), ("h", "back")],
            Mode::Search if st.help => vec![("j/k", "scroll"), ("h", "back"), ("q", "close")],
            Mode::Search if st.dict.is_some() => vec![("j/k", "scroll"), ("yy", "yank"), ("↩", "Dictionary.app"), ("⇥", "ask claude"), ("h", "back")],
            Mode::Search => vec![("j/k", "move"), ("l", "open"), ("O", "new"), ("-", "reveal"), ("yy", "yank"), ("/", "search"), (":", "cmd"), ("?", "help")],
        }
    }

    // ------------------------------------------------------------------
    // Dictionary
    // ------------------------------------------------------------------

    /// `define word`: every dictionary's entry, formatted, in place of the list.
    fn show_definition(&self, word: String) {
        let entries = dictionary::lookup(&word, 3);
        let suggestions = if entries.is_empty() { spelling_guesses(&word) } else { Vec::new() };
        {
            let mut st = self.st.borrow_mut();
            st.rows.clear();
            st.dict = Some(DictView { word, entries, suggestions });
        }
        self.results.set_rows(Vec::new(), None);
        self.render_definition();
        self.layout();
        self.update_footer();
    }

    fn render_definition(&self) {
        let st = self.st.borrow();
        let Some(d) = &st.dict else { return };
        let ui = style::ui();
        let out = NSMutableAttributedString::new();
        let para = |indent: u8, space_before: f64| {
            let p = NSMutableParagraphStyle::new();
            let x = 18.0 * indent as f64;
            p.setFirstLineHeadIndent(x);
            p.setHeadIndent(x + if indent > 0 { 18.0 } else { 0.0 });
            p.setParagraphSpacingBefore(space_before);
            p.setParagraphSpacing(3.0);
            p.setLineSpacing(if ui.terminal { 2.0 } else { 1.5 });
            p
        };
        let push = |text: &str, font: &objc2_app_kit::NSFont, color: &NSColor, p: &NSMutableParagraphStyle| {
            out.appendAttributedString(&style::attributed(text, &style::attrs_with_para(font, color, p)));
        };
        if d.entries.is_empty() {
            let p = para(0, 0.0);
            push(&format!("No entry for “{}”
", d.word), &ui.heading_font(), &ui.fg, &p);
            if d.suggestions.is_empty() {
                push("Not in any dictionary enabled in Dictionary.app (Settings › Dictionaries adds more, Korean included).", &ui.small_font(), &ui.dim, &p);
            } else {
                push("Did you mean  ", &ui.body_font(false), &ui.dim, &p);
                for (i, s) in d.suggestions.iter().take(6).enumerate() {
                    if i > 0 {
                        push("  ·  ", &ui.body_font(false), &ui.faint, &p);
                    }
                    push(s, &ui.body_font(i == 0), if i == 0 { &ui.accent } else { &ui.fg }, &p);
                }
            }
        }
        let mut last_dict = "";
        for (n, e) in d.entries.iter().enumerate() {
            if e.dictionary != last_dict {
                let p = para(0, if n == 0 { 0.0 } else { 14.0 });
                push(&format!("{}
", e.dictionary.to_uppercase()), &ui.small_font(), &ui.faint, &p);
                last_dict = &e.dictionary;
            }
            for (i, line) in dictionary::format(e).iter().enumerate() {
                let p = para(line.indent, if i == 0 && n > 0 && e.dictionary == d.entries[n - 1].dictionary { 8.0 } else { 0.0 });
                for (text, sty) in &line.spans {
                    let (font, color) = match sty {
                        Sty::Headword if i == 0 => (ui.headword_font(), ui.fg.clone()),
                        Sty::Headword => (ui.body_font(true), ui.fg.clone()),
                        Sty::Pronunciation => (ui.body_font(false), ui.dim.clone()),
                        Sty::PartOfSpeech => (ui.body_font(true), ui.accent.clone()),
                        Sty::SenseNumber => (ui.body_font(true), ui.accent.clone()),
                        Sty::Body => (ui.body_font(false), ui.fg.clone()),
                        Sty::Example => (ui.body_font(false), ui.dim.clone()),
                        Sty::Section => (ui.small_font(), ui.green.clone()),
                        Sty::Label => (ui.small_font(), ui.code.clone()),
                    };
                    push(text, &font, &color, &p);
                }
                push("\n", &ui.body_font(false), &ui.fg, &p);
            }
        }
        drop(st);
        if let Some(storage) = unsafe { self.claude_text.textStorage() } {
            storage.setAttributedString(&out);
        }
        self.claude_text.scrollRangeToVisible(NSRange::new(0, 0));
    }

    /// ↩ in the definition view.
    fn definition_return(&self) {
        let (word, first_guess) = {
            let st = self.st.borrow();
            let Some(d) = &st.dict else { return };
            (d.word.clone(), if d.entries.is_empty() { d.suggestions.first().cloned() } else { None })
        };
        if let Some(g) = first_guess {
            self.field.setStringValue(&NSString::from_str(&format!("define {g}")));
            if let Some(editor) = self.field.currentEditor() {
                editor.setSelectedRange(NSRange::new(self.field.stringValue().length(), 0));
            }
            return self.on_text_changed();
        }
        crate::actions::open_url(&format!("dict://{}", glint_core::shortcuts::encode(&word)));
        self.hide();
    }

    /// A one-word query: look it up off the main thread, then add the
    /// definition to the results if the query is still the same.
    fn lookup_in_background(&self, word: String) {
        let generation = self.dict_gen.get() + 1;
        self.dict_gen.set(generation);
        std::thread::spawn(move || {
            let entries = dictionary::lookup(&word, 1);
            let item = dictionary::summary_item(&word, &entries);
            let Some(item) = item else { return };
            DispatchQueue::main().exec_async(move || {
                with(|c| {
                    if c.dict_gen.get() != generation || c.st.borrow().mode != Mode::Search {
                        return;
                    }
                    let q = c.field.stringValue().to_string();
                    if q.trim() != word {
                        return;
                    }
                    let results = {
                        let mut st = c.st.borrow_mut();
                        st.dict_hint = Some((st.results.query.clone(), item));
                        st.results.clone()
                    };
                    if !c.user_moved.get() {
                        c.show_results(results);
                    }
                });
            });
        });
    }

    // ------------------------------------------------------------------
    // Selected text → Claude actions
    // ------------------------------------------------------------------

    /// Read the selection of the app Glint opens over, in the background;
    /// if the search field is still untouched, list the Claude actions.
    fn capture_selection(&self) {
        *self.selection.borrow_mut() = None;
        if !system::trusted(false) || std::env::var_os("GLINT_HOME").is_some() {
            return;
        }
        let shown_with = self.field.stringValue().to_string();
        std::thread::spawn(move || {
            let text = system::selected_text();
            DispatchQueue::main().exec_async(move || {
                with(|c| c.got_selection(text, shown_with));
            });
        });
    }

    fn got_selection(&self, text: Option<String>, shown_with: String) {
        let Some(text) = text else { return };
        debug!("selection: {} chars", text.chars().count());
        *self.selection.borrow_mut() = Some(text);
        // Only take over if nothing was typed since the panel opened.
        if self.panel.isVisible() && self.st.borrow().mode == Mode::Search && self.field.stringValue().to_string() == shown_with {
            self.field.setStringValue(ns_string!(""));
            self.on_text_changed();
        }
    }

    fn run_text_action(&self, title: &str) {
        let Some(action) = self.engine.borrow().text_actions.iter().find(|a| a.title == *title).cloned() else { return };
        let selection = self.selection.borrow().clone();
        match selection {
            Some(text) => self.start_text_chat(action, text),
            None => self.copy_selection_then(action),
        }
    }

    /// No selection via Accessibility (some apps don't expose it): press ⌘C
    /// in the app, take the text, put the clipboard back as it was.
    fn copy_selection_then(&self, action: glint_core::textactions::TextAction) {
        if !self.ensure_accessibility() {
            self.set_placeholder("⚠︎ Allow Glint in System Settings › Privacy & Security › Accessibility (macOS 27: System & App Protection Override), then try again");
            self.field.setStringValue(ns_string!(""));
            return;
        }
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        let before = pb.changeCount();
        *self.clip_snapshot.borrow_mut() = Some(system::snapshot(&pb));
        self.clip_paused.set(true);
        self.panel.orderOut(None);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(60));
            system::press_cmd(system::KEY_C);
            std::thread::sleep(std::time::Duration::from_millis(250));
            DispatchQueue::main().exec_async(move || {
                with(|c| {
                    let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
                    let copied = (pb.changeCount() != before)
                        .then(|| pb.stringForType(unsafe { objc2_app_kit::NSPasteboardTypeString }))
                        .flatten()
                        .map(|s| s.to_string())
                        .filter(|s| !s.trim().is_empty());
                    if let Some(snap) = c.clip_snapshot.borrow_mut().take()
                        && pb.changeCount() != before
                    {
                        system::restore(&pb, &snap);
                    }
                    c.clip_seen.set(pb.changeCount());
                    c.clip_paused.set(false);
                    c.panel.makeKeyAndOrderFront(None);
                    c.panel.makeFirstResponder(Some(&c.field));
                    match copied {
                        Some(text) => {
                            *c.selection.borrow_mut() = Some(text.clone());
                            c.start_text_chat(action, text);
                        }
                        None => {
                            c.field.setStringValue(ns_string!(""));
                            c.on_text_changed();
                            c.set_placeholder("Select some text first, then open Glint");
                        }
                    }
                });
            });
        });
    }

    fn start_text_chat(&self, action: glint_core::textactions::TextAction, text: String) {
        self.start_chat(String::new(), paths::data_dir());
        self.st.borrow_mut().chat.text = Some(TextRun { replaces: action.replaces });
        let excerpt: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect();
        let more = if text.chars().count() > 160 { "…" } else { "" };
        self.ask_shown(action.prompt(&text), format!("{} · “{excerpt}{more}”", action.title));
        self.set_placeholder("Refine it: “more formal”, “shorter”… — ↩ on empty uses the result");
    }

    /// The answer of a text action: paste it over the selection (`paste`,
    /// for actions that replace it), or copy it.
    fn use_text_result(&self, paste: bool) {
        let (result, replaces) = {
            let st = self.st.borrow();
            let text = st.chat.blocks.iter().rev().find_map(|b| match b {
                Block::Assistant(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                _ => None,
            });
            (text, st.chat.text.as_ref().is_some_and(|r| r.replaces))
        };
        let Some(result) = result else { return };
        crate::actions::copy_to_clipboard(&result);
        self.hide();
        if paste && replaces && self.ensure_accessibility() {
            paste_soon();
        }
    }

    // ------------------------------------------------------------------
    // Clipboard history
    // ------------------------------------------------------------------

    fn poll_clipboard(&self) {
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        let n = pb.changeCount();
        if n == self.clip_seen.replace(n) || self.clip_paused.get() {
            return;
        }
        let front = system::frontmost_app();
        let bundle = front.as_ref().and_then(|a| a.bundleIdentifier()).map(|s| s.to_string()).unwrap_or_default();
        let app = front.as_ref().and_then(|a| a.localizedName()).map(|s| s.to_string()).unwrap_or_default();
        let ignore = self.engine.borrow().config.clipboard.ignore_apps.clone();
        if clips::should_skip(&crate::clipwatch::types(&pb), &bundle, &ignore) {
            debug!("clipboard: skipped a concealed copy");
            return;
        }
        let dir = self.clips.borrow().image_dir();
        let Some((kind, text)) = crate::clipwatch::read(&pb, dir.as_deref()) else { return };
        let mut h = self.clips.borrow_mut();
        h.add(kind, &text, &app);
        let _ = h.save();
        drop(h);
        if self.panel.isVisible() && self.st.borrow().mode == Mode::Clipboard {
            self.show_clips();
        }
    }

    pub fn toggle_clipboard(&self) {
        if self.panel.isVisible() && self.panel.isKeyWindow() && self.st.borrow().mode == Mode::Clipboard {
            return self.hide();
        }
        if !self.panel.isVisible() || !self.panel.isKeyWindow() {
            self.show();
        }
        if self.ex_mode.get() {
            self.cancel_ex();
        }
        self.enter_clipboard_mode();
    }

    fn enter_clipboard_mode(&self) {
        if !self.engine.borrow().config.clipboard.enabled {
            self.set_placeholder("Clipboard history is off — [clipboard] enabled = true in the config");
            self.field.setStringValue(ns_string!(""));
            return self.on_text_changed();
        }
        if self.st.borrow().mode == Mode::History {
            self.leave_list_mode(None);
        }
        if self.st.borrow().mode == Mode::Claude {
            self.leave_claude_mode();
        }
        let empty = self.clips.borrow().is_empty();
        let placeholder = if empty { "Nothing copied yet — copy something and it shows up here" } else { "Search what you copied…" };
        self.enter_list_mode(Mode::Clipboard, placeholder, "doc.on.clipboard");
        self.show_clips();
    }

    // ------------------------------------------------------------------
    // Lists of their own: clipboard history, history
    // ------------------------------------------------------------------

    fn enter_list_mode(&self, mode: Mode, placeholder: &str, icon: &str) {
        {
            let mut st = self.st.borrow_mut();
            if st.mode == Mode::Search {
                st.search_text = self.field.stringValue().to_string();
            }
            st.mode = mode;
        }
        self.field.setStringValue(ns_string!(""));
        self.set_placeholder(placeholder);
        if let Some(img) = symbol(icon, 19.0, 0.23) {
            self.search_icon.setImage(Some(&img));
        }
        self.search_icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        self.refresh_prompt();
    }

    /// Back to where the list was opened, the search or the chat, with
    /// `text` in the field (`None`: what was there before).
    fn leave_list_mode(&self, text: Option<String>) {
        let draft = self.st.borrow_mut().chat_draft.take();
        if let Some(draft) = draft {
            self.enter_claude_mode();
            self.set_field(&text.unwrap_or(draft));
        } else {
            let text = {
                let mut st = self.st.borrow_mut();
                st.mode = Mode::Search;
                text.unwrap_or_else(|| st.search_text.clone())
            };
            self.set_field(&text);
            self.set_placeholder(SEARCH_PLACEHOLDER);
            if let Some(img) = symbol("magnifyingglass", 19.0, 0.23) {
                self.search_icon.setImage(Some(&img));
            }
            self.on_text_changed();
        }
        self.refresh_prompt();
    }

    /// Put `text` in the search field with the cursor after it.
    fn set_field(&self, text: &str) {
        self.field.setStringValue(&NSString::from_str(text));
        if let Some(editor) = self.field.currentEditor() {
            editor.setSelectedRange(NSRange::new(self.field.stringValue().length(), 0));
        }
    }

    /// After deleting the entry at `row`: the cursor stays there.
    fn reselect(&self, row: Option<usize>) {
        if let (Some(row), Some(first)) = (row, self.results.selected()) {
            let last = self.st.borrow().rows.len().saturating_sub(1);
            self.results.move_selection(row.min(last) as isize - first as isize);
        }
        self.update_footer();
    }

    // ------------------------------------------------------------------
    // History: what you asked and searched for
    // ------------------------------------------------------------------

    /// Remember that you sent `text` to `place`.
    fn remember(&self, text: &str, place: &str) {
        // Debug runs never write to your real history.
        if passive_debug() && std::env::var_os("GLINT_HOME").is_none() {
            return;
        }
        if let Err(e) = self.past.borrow_mut().add(text, place) {
            eprintln!("glint: history: {e}");
        }
    }

    /// ↑ before anything else, ⌃R anywhere, or "History" in the search.
    fn enter_history_mode(&self) {
        match self.st.borrow().mode {
            Mode::History => return,
            Mode::Search | Mode::Clipboard => {}
            // Not from a text action: its chat ends when you leave it.
            Mode::Claude if self.st.borrow().chat.text.is_some() => return,
            Mode::Claude => {}
        }
        if self.st.borrow().mode == Mode::Clipboard {
            self.leave_list_mode(None);
        }
        if self.st.borrow().mode == Mode::Claude {
            let draft = self.field.stringValue().to_string();
            self.st.borrow_mut().chat_draft = Some(draft);
        }
        let empty = self.past.borrow().search("", 1).is_empty();
        let placeholder = if empty { "Questions and web searches show up here" } else { HISTORY_PLACEHOLDER };
        self.enter_list_mode(Mode::History, placeholder, "clock.arrow.circlepath");
        self.show_history();
    }

    fn show_history(&self) {
        let q = self.field.stringValue().to_string();
        let now = glint_core::frecency::now();
        let past = self.past.borrow();
        let item = |(e, highlights): (&history::Entry, Vec<u32>)| Item {
            kind: Kind::Past,
            title: e.text.clone(),
            subtitle: e.subtitle(now),
            action: Action::Fill(e.text.clone()),
            icon_path: None,
            symbol: Some("clock.arrow.circlepath"),
            score: 0,
            highlights,
        };
        let items: Vec<Item> = past.search(&q, 300).into_iter().map(item).collect();
        let mut sections = Vec::new();
        if !items.is_empty() {
            sections.push(glint_core::Section { title: Kind::Past.section_title(), items });
        }
        if q.trim().is_empty() {
            let keep = Item {
                kind: Kind::Command,
                title: past.keep.title(),
                subtitle: format!("↩ {}", past.keep.next().title().to_lowercase()),
                action: Action::Command(CommandId::KeepHistory),
                icon_path: None,
                symbol: Some("clock"),
                score: 0,
                highlights: Vec::new(),
            };
            sections.push(glint_core::Section { title: "Settings", items: vec![keep] });
        }
        drop(past);
        self.user_moved.set(false);
        self.show_results(Results { query: q, sections });
    }

    fn selected_past(&self) -> Option<String> {
        match self.selected_item()? {
            Item { kind: Kind::Past, action: Action::Fill(text), .. } => Some(text),
            _ => None,
        }
    }

    fn open_past(&self) {
        if let Some(item) = self.selected_item() {
            self.activate(&item, Mods::default());
        }
    }

    /// ⇥: ask Claude this, in a new chat.
    fn ask_past(&self) {
        if let Some(text) = self.selected_past() {
            self.st.borrow_mut().chat_draft = None;
            let cwd = paths::expand(&self.engine.borrow().config.claude.cwd);
            self.start_chat(text, cwd);
        }
    }

    fn forget_past(&self) {
        if let Some(text) = self.selected_past() {
            let row = self.results.selected();
            if let Err(e) = self.past.borrow_mut().remove(&text) {
                eprintln!("glint: history: {e}");
            }
            self.show_history();
            self.reselect(row);
        }
    }

    /// The last row of the history: keep it for a week instead of a day, …
    /// What is now too old is hidden, and deleted when the panel closes.
    fn change_keep(&self) {
        let keep = self.past.borrow().keep.next();
        self.past.borrow_mut().keep = keep;
        self.engine.borrow_mut().config.history.keep = keep;
        if let Err(e) = glint_core::config::set_value(&Config::path(), "history", "keep", &keep.value()) {
            eprintln!("glint: {e}");
            *self.flash.borrow_mut() = Some("E: the config couldn't be changed, so this lasts until Glint restarts".into());
        }
        self.show_history();
        self.move_selection(100_000);
    }

    /// What ⌘G, ⇧⌘G and ⌘Y search for: what you typed; in a chat, your last
    /// question if you typed nothing; in the history, the selected entry.
    fn web_text(&self) -> String {
        let typed = self.field.stringValue().to_string();
        let st = self.st.borrow();
        match st.mode {
            Mode::Search => typed,
            Mode::Claude if st.chat.text.is_some() => String::new(),
            Mode::Claude if !typed.trim().is_empty() => typed,
            Mode::Claude => st.chat.last_question().unwrap_or_default().to_string(),
            Mode::History => {
                drop(st);
                self.selected_past().unwrap_or_default()
            }
            Mode::Clipboard => String::new(),
        }
    }

    fn show_clips(&self) {
        let q = self.field.stringValue().to_string();
        let now = glint_core::frecency::now();
        let h = self.clips.borrow();
        let hits = h.search(&q, 300);
        let to_item = |c: &clips::Clip| Item {
            kind: Kind::Clip,
            title: c.title(),
            subtitle: c.subtitle(now),
            action: Action::Paste(c.id),
            icon_path: match c.kind {
                ClipKind::Image => Some(PathBuf::from(&c.text)),
                ClipKind::Files => c.text.lines().next().map(PathBuf::from),
                ClipKind::Text => None,
            },
            symbol: Some(if c.kind == ClipKind::Text { "doc.plaintext" } else { "doc" }),
            score: 0,
            highlights: Vec::new(),
        };
        let mut sections = Vec::new();
        if q.trim().is_empty() {
            let pinned: Vec<Item> = hits.iter().filter(|c| c.pinned).map(|c| to_item(c)).collect();
            if !pinned.is_empty() {
                sections.push(glint_core::Section { title: "Pinned", items: pinned });
            }
            let rest: Vec<Item> = hits.iter().filter(|c| !c.pinned).map(|c| to_item(c)).collect();
            if !rest.is_empty() {
                sections.push(glint_core::Section { title: Kind::Clip.section_title(), items: rest });
            }
        } else if !hits.is_empty() {
            sections.push(glint_core::Section { title: Kind::Clip.section_title(), items: hits.iter().map(|c| to_item(c)).collect() });
        }
        drop(h);
        self.user_moved.set(false);
        self.show_results(Results { query: q, sections });
    }

    fn selected_clip(&self) -> Option<u64> {
        match self.selected_item()?.action {
            Action::Paste(id) => Some(id),
            _ => None,
        }
    }

    /// ↩ pastes the entry into the app Glint was opened over; ⌘ only copies.
    fn paste_clip(&self, id: u64, mods: Mods) {
        let Some(clip) = self.clips.borrow().get(id).cloned() else { return };
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        crate::clipwatch::write(&pb, &clip);
        // Move it to the top ourselves, keeping where it came from.
        self.clip_seen.set(pb.changeCount());
        {
            let mut h = self.clips.borrow_mut();
            h.add(clip.kind, &clip.text, &clip.app);
            let _ = h.save();
        }
        self.hide();
        if !mods.cmd && self.ensure_accessibility() {
            paste_soon();
        }
    }

    fn pin_clip(&self) {
        if let Some(id) = self.selected_clip() {
            let mut h = self.clips.borrow_mut();
            h.toggle_pin(id);
            let _ = h.save();
            drop(h);
            self.show_clips();
        }
    }

    fn delete_clip(&self) {
        if let Some(id) = self.selected_clip() {
            let row = self.results.selected();
            let mut h = self.clips.borrow_mut();
            h.remove(id);
            let _ = h.save();
            drop(h);
            self.show_clips();
            self.reselect(row);
        }
    }

    // ------------------------------------------------------------------
    // Search
    // ------------------------------------------------------------------

    pub fn on_text_changed(&self) {
        if self.ex_mode.get() {
            return;
        }
        if std::mem::take(&mut self.st.borrow_mut().help) {
            self.layout();
        }
        let mode = self.st.borrow().mode;
        match mode {
            Mode::Search => {}
            Mode::Clipboard => return self.show_clips(),
            Mode::History => return self.show_history(),
            Mode::Claude => return,
        }
        let q = self.field.stringValue().to_string();
        self.user_moved.set(false);
        if let Some(word) = dictionary::parse_query(&q) {
            return self.show_definition(word.to_string());
        }
        if self.st.borrow_mut().dict.take().is_some() {
            self.layout();
        }
        if self.engine.borrow().config.dictionary.inline && dictionary::looks_like_word(&q) {
            self.lookup_in_background(q.trim().to_string());
        }
        if q.trim().is_empty() {
            let sel = self.selection.borrow().clone();
            if let Some(sel) = sel {
                let results = self.engine.borrow_mut().selection_results(&sel);
                return self.show_results(results);
            }
        }
        let t = Instant::now();
        let results = self.engine.borrow_mut().search(&q);
        debug!("search {q:?}: {:?} (favorites: {:?})", t.elapsed(), self.engine.borrow().bookmark_count());
        self.show_results(results);
    }

    fn refresh_files(&self) {
        if self.st.borrow().mode != Mode::Search {
            return;
        }
        let refreshed = self.engine.borrow_mut().refresh_files();
        if let Some(results) = refreshed {
            // Keep a hand-picked selection if that item is still listed.
            let keep = if self.user_moved.get() { self.selected_item().map(|i| i.action) } else { None };
            self.show_results(results);
            if let Some(action) = keep {
                let idx = self.st.borrow().rows.iter().position(|r| r.as_ref().is_some_and(|i| i.action == action));
                if let Some(idx) = idx {
                    let rows = self.build_rows();
                    self.results.set_rows(rows, Some(idx));
                }
            }
        }
        self.update_footer();
    }

    fn show_results(&self, mut results: Results) {
        {
            let mut st = self.st.borrow_mut();
            if let Some((q, item)) = &st.dict_hint
                && *q == results.query
                && !results.sections.iter().any(|s| s.title == Kind::Dictionary.section_title())
            {
                // First when nothing is named like the word (no strong app,
                // command or file hit); otherwise just above "Ask Claude".
                let best = results.sections.iter().filter(|s| s.title != Kind::Claude.section_title()).flat_map(|s| s.items.first()).map(|i| i.score).max().unwrap_or(0);
                let at = if best < 200 { 0 } else { results.sections.iter().position(|s| s.title == Kind::Claude.section_title()).unwrap_or(results.sections.len()) };
                results.sections.insert(at, glint_core::Section { title: Kind::Dictionary.section_title(), items: vec![item.clone()] });
            }
            st.rows.clear();
            for section in &results.sections {
                st.rows.push(None);
                st.rows.extend(section.items.iter().cloned().map(Some));
            }
            st.results = results;
        }
        let rows = self.build_rows();
        let first = self.st.borrow().rows.iter().position(Option::is_some);
        self.results.set_rows(rows, first);
        self.layout();
        self.results.reveal_selected();
        self.update_footer();
    }

    fn build_rows(&self) -> Vec<Row> {
        let st = self.st.borrow();
        let mut out = Vec::with_capacity(st.rows.len());
        let mut section_titles = st.results.sections.iter().map(|s| s.title);
        for row in &st.rows {
            match row {
                None => out.push(Row::Header(section_titles.next().unwrap_or("").to_string())),
                Some(item) => {
                    // History: the time goes to the right, where a long
                    // question can't push it out.
                    let (subtitle, accessory) = match item.subtitle.rsplit_once(" · ") {
                        Some((places, when)) if item.kind == Kind::Past => (places.to_string(), when.to_string()),
                        _ => (item.subtitle.clone(), accessory(item)),
                    };
                    out.push(Row::Item {
                        title: item.title.clone(),
                        highlights: item.highlights.clone(),
                        subtitle,
                        accessory,
                        icon: self.icon_for(item),
                    })
                }
            }
        }
        out
    }

    fn icon_for(&self, item: &Item) -> Icon {
        // Copied images show themselves.
        if item.kind == Kind::Clip
            && let Some(path) = item.icon_path.as_ref().filter(|p| p.extension().is_some_and(|e| e == "png") && p.starts_with(paths::data_dir()))
        {
            let mut cache = self.icons.borrow_mut();
            let img = cache
                .entry(path.clone())
                .or_insert_with(|| {
                    NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(&path.to_string_lossy())).unwrap_or_default()
                })
                .clone();
            return Icon::Image(img);
        }
        if let Some(path) = &item.icon_path {
            let mut cache = self.icons.borrow_mut();
            if cache.len() > 4000 {
                cache.clear();
            }
            let img = cache
                .entry(path.clone())
                .or_insert_with(|| {
                    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                    objc2_app_kit::NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&real.to_string_lossy()))
                })
                .clone();
            return Icon::Image(img);
        }
        let tile = match item.kind {
            Kind::Calculator => NSColor::systemOrangeColor(),
            Kind::Claude => style::claude_color(),
            Kind::Setting => NSColor::systemGrayColor(),
            Kind::Command if item.subtitle == "Glint" => NSColor::systemIndigoColor(),
            Kind::Command if item.subtitle == "Claude Code" => style::claude_color(),
            Kind::TextAction => style::claude_color(),
            Kind::Web => NSColor::systemTealColor(),
            Kind::Site => NSColor::systemYellowColor(),
            Kind::Address => NSColor::systemBlueColor(),
            Kind::Dictionary => NSColor::systemBrownColor(),
            Kind::Clip => NSColor::systemGrayColor(),
            Kind::Past => NSColor::systemIndigoColor(),
            _ => NSColor::systemBlueColor(),
        };
        let glyph = symbol(item.symbol.unwrap_or("questionmark"), 13.0, 0.3)
            .map(|img| {
                let white = NSColor::whiteColor();
                let palette = NSImageSymbolConfiguration::configurationWithPaletteColors(&NSArray::from_retained_slice(&[white]));
                img.imageWithSymbolConfiguration(&palette).unwrap_or(img)
            })
            .unwrap_or_else(NSImage::new);
        Icon::Symbol { glyph, tile }
    }

    fn move_selection(&self, delta: isize) {
        self.user_moved.set(true);
        self.results.move_selection(delta);
        self.update_footer();
    }

    fn selected_item(&self) -> Option<Item> {
        let row = self.results.selected()?;
        self.st.borrow().rows.get(row).cloned().flatten()
    }

    // ------------------------------------------------------------------
    // Actions
    // ------------------------------------------------------------------

    fn activate_row(&self, row: usize, mods: Mods) {
        let item = self.st.borrow().rows.get(row).cloned().flatten();
        if let Some(item) = item {
            self.activate(&item, mods);
        }
    }

    fn activate(&self, item: &Item, mods: Mods) {
        use crate::actions as a;
        let terminal = self.engine.borrow().config.claude.terminal.clone();
        // Learn the pick (apps, files, folders, commands, settings) before
        // acting: some actions below quit or reload.
        self.engine.borrow_mut().record_open(item);
        match &item.action {
            Action::AskClaude(q) => {
                let cwd = paths::expand(&self.engine.borrow().config.claude.cwd);
                self.start_chat(q.clone(), cwd);
                return;
            }
            Action::Copy(text) => a::copy_to_clipboard(text),
            Action::Fill(text) if item.kind == Kind::Past => return self.leave_list_mode(Some(text.clone())),
            Action::Fill(text) => {
                self.set_field(text);
                return self.on_text_changed();
            }
            Action::TextAction(title) => return self.run_text_action(title),
            Action::Paste(id) => return self.paste_clip(*id, mods),
            Action::OpenUrl(url) => a::open_url(url),
            Action::Search { place, query, url } => {
                self.remember(query, place);
                a::open_url(url);
            }
            Action::Command(id) => match id {
                CommandId::ReloadIndex => self.reload(),
                CommandId::OpenConfig => return self.open_config(),
                CommandId::QuitGlint => NSApplication::sharedApplication(self.mtm).terminate(None),
                CommandId::ClipboardHistory => return self.enter_clipboard_mode(),
                CommandId::History => return self.enter_history_mode(),
                CommandId::KeepHistory => return self.change_keep(),
                CommandId::RestartGlint => return self.restart(),
                CommandId::CheckForUpdates => {
                    // Keep the panel open to show the answer.
                    self.field.setStringValue(ns_string!(""));
                    self.on_text_changed();
                    self.set_placeholder("Checking for updates…");
                    std::thread::spawn(|| check_for_update(true));
                    return;
                }
                CommandId::AllowBookmarks => {
                    a::open_url("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles");
                }
                CommandId::OpenClaudeInTerminal => {
                    let cwd = self.st.borrow().chat.cwd.clone();
                    let cfg = self.engine.borrow().config.claude.clone();
                    let (cmd, cwd) = claude::continue_in_terminal(&cfg, claude::Continue { session_id: None, cwd: &cwd, say: "" });
                    a::open_terminal(&terminal, &cwd, Some(&cmd));
                }
                other => a::run_system_command(*other),
            },
            Action::Open(path) => {
                if mods.alt {
                    a::reveal_in_finder(path);
                } else if mods.cmd && item.kind == Kind::Folder {
                    a::open_terminal(&terminal, path, None);
                } else if mods.cmd {
                    a::open_new_instance(path);
                } else {
                    a::open(path);
                }
            }
        }
        self.hide();
    }

    // ------------------------------------------------------------------
    // Claude
    // ------------------------------------------------------------------

    fn enter_claude_mode(&self) {
        {
            let mut st = self.st.borrow_mut();
            if st.mode == Mode::Search {
                st.search_text = self.field.stringValue().to_string();
            }
            st.mode = Mode::Claude;
        }
        self.field.setStringValue(ns_string!(""));
        self.set_placeholder("Ask Claude Code…");
        if let Some(img) = symbol("sparkles", 19.0, 0.23) {
            self.search_icon.setImage(Some(&img));
        }
        self.search_icon.setContentTintColor(Some(&style::claude_color()));
        // Claude Code's own glyph.
        self.prompt.setStringValue(ns_string!("✻"));
        self.prompt.setTextColor(Some(&style::claude_color()));
        self.render_chat();
        self.layout();
        self.update_footer();
    }

    fn leave_claude_mode(&self) {
        let text = {
            let mut st = self.st.borrow_mut();
            st.mode = Mode::Search;
            st.search_text.clone()
        };
        self.field.setStringValue(&NSString::from_str(&text));
        self.set_placeholder(SEARCH_PLACEHOLDER);
        if let Some(img) = symbol("magnifyingglass", 19.0, 0.23) {
            self.search_icon.setImage(Some(&img));
        }
        self.search_icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        self.prompt.setStringValue(ns_string!("❯"));
        self.prompt.setTextColor(Some(&style::ui().accent));
        self.on_text_changed();
        self.layout();
    }

    /// Start a fresh conversation (optionally in a specific folder) and ask `prompt`.
    fn start_chat(&self, prompt: String, cwd: PathBuf) {
        self.claude_run.set(self.claude_run.get() + 1);
        {
            let mut st = self.st.borrow_mut();
            if let Some(h) = st.chat.handle.take() {
                h.cancel();
            }
            st.chat = Chat { handle: None, session_id: None, cwd, blocks: Vec::new(), started: None, answering: false, text: None };
        }
        self.enter_claude_mode();
        if !prompt.trim().is_empty() {
            self.ask(prompt);
        }
    }

    fn ask(&self, prompt: String) {
        if self.st.borrow().chat.text.is_none() {
            self.remember(&prompt, "Claude");
        }
        self.ask_shown(prompt.clone(), prompt);
    }

    /// Ask `prompt`, showing `shown` for it in the transcript.
    fn ask_shown(&self, prompt: String, shown: String) {
        let (cfg, req) = {
            let st = self.st.borrow();
            if st.chat.busy() {
                return;
            }
            let base = self.engine.borrow().config.claude.clone();
            let (cfg, extra_args) = if st.chat.text.is_some() { glint_core::textactions::claude_config(&base) } else { (base, Vec::new()) };
            let req = claude::Request { prompt, session_id: st.chat.session_id.clone(), cwd: st.chat.cwd.clone(), extra_args };
            (cfg, req)
        };
        let run = self.claude_run.get() + 1;
        self.claude_run.set(run);
        let result = claude::ask(&cfg, req, move |ev| {
            DispatchQueue::main().exec_async(move || {
                with(|c| {
                    if c.claude_run.get() == run {
                        c.on_claude_event(ev);
                    }
                });
            });
        });
        {
            let mut st = self.st.borrow_mut();
            st.chat.answering = false;
            st.chat.blocks.push(Block::User(shown));
            match result {
                Ok(handle) => {
                    st.chat.handle = Some(handle);
                    st.chat.started = Some(Instant::now());
                    st.chat.blocks.push(Block::Assistant(String::new()));
                }
                Err(e) => st.chat.blocks.push(Block::Error(e)),
            }
        }
        self.render_chat();
        self.update_footer();
    }

    fn on_claude_event(&self, ev: ClaudeEvent) {
        {
            let mut st = self.st.borrow_mut();
            let chat = &mut st.chat;
            match ev {
                ClaudeEvent::Session(id) => {
                    chat.session_id = Some(id);
                    chat.answering = true;
                }
                ClaudeEvent::Text(t) => match chat.blocks.last_mut() {
                    Some(Block::Assistant(s)) => s.push_str(&t),
                    _ => chat.blocks.push(Block::Assistant(t)),
                },
                ClaudeEvent::MessageBreak => {
                    if !matches!(chat.blocks.last(), Some(Block::Assistant(s)) if s.is_empty()) {
                        chat.blocks.push(Block::Assistant(String::new()));
                    }
                }
                ClaudeEvent::ToolUse { name, detail } => {
                    if matches!(chat.blocks.last(), Some(Block::Assistant(s)) if s.trim().is_empty()) {
                        chat.blocks.pop();
                    }
                    chat.blocks.push(Block::Tool { name, detail });
                }
                ClaudeEvent::Done { session_id, cost_usd, duration_ms, is_error } => {
                    if session_id.is_some() {
                        chat.session_id = session_id;
                    }
                    chat.handle = None;
                    let secs = duration_ms.map(|ms| ms as f64 / 1000.0).or_else(|| chat.started.map(|s| s.elapsed().as_secs_f64()));
                    let mut info = if is_error { "Finished with an error".to_string() } else { "Done".to_string() };
                    if let Some(s) = secs {
                        info.push_str(&format!(" · {s:.1}s"));
                    }
                    if let Some(c) = cost_usd {
                        info.push_str(&format!(" · ${c:.3}"));
                    }
                    chat.blocks.push(Block::Info(info));
                    if let Some(run) = &chat.text
                        && !is_error
                    {
                        let what = if run.replaces { "↩ replace the selection" } else { "↩ copy" };
                        chat.blocks.push(Block::Info(format!("{what} · ⌘C copy · or type to refine")));
                    }
                }
                ClaudeEvent::Error(e) => {
                    chat.handle = None;
                    chat.blocks.push(Block::Error(e));
                }
            }
        }
        if self.st.borrow().mode == Mode::Claude {
            self.render_chat();
        }
        self.update_footer();
    }

    fn render_chat(&self) {
        let st = self.st.borrow();
        let out = NSMutableAttributedString::new();
        let ui = style::ui();
        let para = NSMutableParagraphStyle::new();
        para.setParagraphSpacing(5.0);
        para.setLineSpacing(if ui.terminal { 2.5 } else { 1.5 });
        let body = style::attrs_with_para(&ui.body_font(false), &ui.fg, &para);
        let bold = style::attrs_with_para(&ui.body_font(true), &ui.fg, &para);
        let heading = style::attrs_with_para(&ui.heading_font(), &ui.fg, &para);
        let code = style::attrs_with_para(&ui.code_font(), &ui.code, &para);
        let code_block = style::attrs_with_para(&ui.code_font(), &ui.fg, &para);
        let user = style::attrs_with_para(&ui.body_font(true), &ui.fg, &para);
        let user_prompt = style::attrs_with_para(&ui.body_font(true), &ui.accent, &para);
        let tool = style::attrs_with_para(&ui.code_font(), &ui.dim, &para);
        let tool_dot = style::attrs_with_para(&ui.code_font(), &ui.green, &para);
        let info = style::attrs_with_para(&ui.small_font(), &ui.dim, &para);
        let error = style::attrs_with_para(&ui.body_font(false), &ui.red, &para);
        let push = |text: &str, attrs: &style::Attrs| out.appendAttributedString(&style::attributed(text, attrs));

        if st.chat.blocks.is_empty() {
            push("Ask Claude Code anything.\n", &heading);
            push(&format!("Runs `claude` in {} — follow-ups continue the same session.\n", paths::abbreviate(&st.chat.cwd)), &info);
            push("Tip: select a folder in search and press ⇥ to ask about that project.", &info);
        }
        let mut first = true;
        for block in &st.chat.blocks {
            match block {
                Block::User(q) => {
                    if !first {
                        push("\n", &body);
                    }
                    push("❯ ", &user_prompt);
                    push(&format!("{q}\n"), &user);
                }
                Block::Assistant(text) => {
                    for (span, s) in markdown::spans(text) {
                        let a = match s {
                            Style::Body | Style::Italic => &body,
                            Style::Bold => &bold,
                            Style::Heading => &heading,
                            Style::Code => &code,
                            Style::CodeBlock => &code_block,
                        };
                        push(&span, a);
                    }
                    if !text.is_empty() && !text.ends_with('\n') {
                        push("\n", &body);
                    }
                }
                Block::Tool { name, detail } => {
                    push("⏺ ", &tool_dot);
                    push(&format!("{name}  {detail}\n"), &tool);
                }
                Block::Info(i) => push(&format!("{i}\n"), &info),
                Block::Error(e) => push(&format!("{e}\n"), &error),
            }
            first = false;
        }
        if st.chat.busy() && matches!(st.chat.blocks.last(), Some(Block::Assistant(s)) if s.is_empty()) {
            push("Thinking…", &info);
        }
        drop(st);
        if let Some(storage) = unsafe { self.claude_text.textStorage() } {
            storage.setAttributedString(&out);
        }
        self.layout();
        let len = out.length();
        self.claude_text.scrollRangeToVisible(NSRange::new(len, 0));
    }

    /// ⌘↩: the same chat in your terminal, with what you had typed. An
    /// answer in progress stops here and goes on there.
    fn continue_in_terminal(&self) {
        let mut say = self.field.stringValue().to_string();
        if self.st.borrow().chat.text.is_none() {
            self.remember(&say, "Claude");
        }
        let running = self.st.borrow_mut().chat.handle.take();
        let interrupted = running.is_some();
        if let Some(h) = running {
            h.cancel();
        }
        let st = self.st.borrow();
        let chat = &st.chat;
        if interrupted && !chat.answering {
            // Too early to be in the session: ask it again there.
            say = format!("{}\n\n{say}", chat.last_question().unwrap_or(""));
        } else if interrupted && say.trim().is_empty() {
            say = "Continue.".into();
        }
        let cfg = self.engine.borrow().config.claude.clone();
        let (cmd, cwd) =
            claude::continue_in_terminal(&cfg, claude::Continue { session_id: chat.session_id.as_deref(), cwd: &chat.cwd, say: &say });
        drop(st);
        crate::actions::open_terminal(&cfg.terminal, &cwd, Some(&cmd));
        self.field.setStringValue(ns_string!(""));
        self.hide();
    }

    // ------------------------------------------------------------------
    // Keyboard
    // ------------------------------------------------------------------

    /// Returns `true` if the key was handled (and must not reach the field).
    fn handle_key(&self, ev: &NSEvent) -> bool {
        self.panel.isKeyWindow() && self.on_key(ev)
    }

    fn on_key(&self, ev: &NSEvent) -> bool {
        let mods = Mods::from(ev.modifierFlags());
        // An input method is offering candidates: ↩, esc, ⇥ and the arrows are its.
        if !mods.cmd && self.marked_text().is_some_and(|t| picks_candidates(&t)) {
            return false;
        }
        let mut chars = ev.charactersIgnoringModifiers().map(|s| s.to_string().to_lowercase()).unwrap_or_default();
        if mods.cmd || mods.ctrl {
            chars = latin(ev, chars);
        }
        let mode = self.st.borrow().mode;
        if self.flash.borrow_mut().take().is_some() {
            self.update_footer();
        }
        if self.vim_on.get()
            && !mods.cmd
            && let Some(handled) = self.vim_key(ev, mods, &chars, mode)
        {
            return handled;
        }
        match (ev.keyCode(), mode) {
            (125 | 126, Mode::Search) if self.st.borrow().dict.is_some() => {
                let clip = self.claude_scroll.contentView();
                let mut p = clip.bounds().origin;
                p.y = (p.y + if ev.keyCode() == 125 { 60.0 } else { -60.0 }).max(0.0);
                let max = (self.claude_text.frame().size.height - clip.bounds().size.height).max(0.0);
                p.y = p.y.min(max);
                clip.scrollToPoint(p);
                self.claude_scroll.reflectScrolledClipView(&clip);
            }
            (36 | 76, Mode::Search) if self.st.borrow().dict.is_some() => self.definition_return(),
            // Nowhere to go up to: back in time, as in a shell.
            (126, Mode::Search) if !self.user_moved.get() && !ev.isARepeat() && !self.in_subview() => self.enter_history_mode(),
            (126, Mode::Claude) if self.field.stringValue().length() == 0 => self.enter_history_mode(),
            (125, Mode::Search | Mode::Clipboard | Mode::History) => self.move_selection(1),
            (126, Mode::Search | Mode::Clipboard | Mode::History) => self.move_selection(-1),
            (36 | 76, Mode::History) => self.open_past(),
            (48, Mode::History) if !mods.shift => self.ask_past(),
            (53, Mode::History) if self.field.stringValue().length() == 0 => self.leave_list_mode(None),
            (53, Mode::History) => {
                self.field.setStringValue(ns_string!(""));
                self.show_history();
            }
            (51 | 117, Mode::History) if mods.cmd => self.forget_past(),
            (36 | 76, Mode::Clipboard) => {
                if let Some(Item { action: Action::Paste(id), .. }) = self.selected_item() {
                    self.paste_clip(id, mods);
                }
            }
            (53, Mode::Clipboard) => {
                if self.field.stringValue().length() > 0 {
                    self.field.setStringValue(ns_string!(""));
                    self.on_text_changed();
                } else {
                    self.hide();
                }
            }
            (51 | 117, Mode::Clipboard) if mods.cmd => self.delete_clip(),
            (36 | 76, Mode::Search) => {
                if let Some(item) = self.selected_item() {
                    self.activate(&item, mods);
                }
            }
            (36 | 76, Mode::Claude) => {
                let text_done = self.st.borrow().chat.text.is_some() && !self.st.borrow().chat.busy();
                if mods.cmd {
                    self.continue_in_terminal();
                } else if text_done && self.field.stringValue().length() == 0 {
                    self.use_text_result(true);
                } else {
                    let text = self.field.stringValue().to_string();
                    if !text.trim().is_empty() && !self.st.borrow().chat.busy() {
                        self.field.setStringValue(ns_string!(""));
                        self.ask(text);
                    }
                }
            }
            (53, Mode::Claude) => self.leave_claude_mode(),
            (53, Mode::Search) => {
                if self.field.stringValue().length() > 0 {
                    self.field.setStringValue(ns_string!(""));
                    self.on_text_changed();
                } else {
                    self.hide();
                }
            }
            (48, Mode::Search) if !mods.shift => self.tab(),
            (48, Mode::Claude) if mods.shift => self.leave_claude_mode(),
            _ => return self.handle_shortcut(&chars, mods, mode),
        }
        true
    }

    /// What an input method is composing in the search field.
    fn marked_text(&self) -> Option<String> {
        let tv = self.field.currentEditor()?.downcast::<NSTextView>().ok()?;
        let range: NSRange = unsafe { msg_send![&*tv, markedRange] };
        (range.length > 0 && range.location != objc2_foundation::NSNotFound as usize).then(|| tv.string().substringWithRange(range).to_string())
    }

    /// ⇥ in search mode: ask Claude about the query (or inside the selected
    /// folder), or go back to the current conversation.
    fn tab(&self) {
        let q = self.field.stringValue().to_string();
        let has_chat = !self.st.borrow().chat.blocks.is_empty();
        if q.trim().is_empty() && has_chat {
            self.enter_claude_mode();
        } else {
            let cwd = match self.selected_item() {
                Some(item) if item.kind == Kind::Folder => item.path().cloned().unwrap(),
                _ => paths::expand(&self.engine.borrow().config.claude.cwd),
            };
            // Asking "about" a selected folder: the query isn't the question.
            let folder_selected = self.selected_item().is_some_and(|i| i.kind == Kind::Folder);
            self.start_chat(if folder_selected { String::new() } else { q }, cwd);
        }
    }

    /// One step of a `GLINT_DEMO` script. Returns whether Claude is busy.
    fn demo_step(&self, cmd: &str, arg: &str) -> bool {
        match cmd {
            "char" => {
                let text = format!("{}{arg}", self.field.stringValue());
                self.field.setStringValue(&NSString::from_str(&text));
                // Caret at the end, as if typed (not a selected block).
                if let Some(editor) = self.field.currentEditor() {
                    editor.setSelectedRange(objc2_foundation::NSRange::new(self.field.stringValue().length(), 0));
                }
                // Asking Claude starts with ↩, not with a letter.
                if self.st.borrow().mode != Mode::Claude {
                    self.on_text_changed();
                }
            }
            "clear" => {
                self.field.setStringValue(ns_string!(""));
                // Asking Claude starts with ↩, not with a letter.
                if self.st.borrow().mode != Mode::Claude {
                    self.on_text_changed();
                }
            }
            "down" => self.move_selection(1),
            "up" => self.move_selection(-1),
            "tab" => self.tab(),
            "terminal" => self.continue_in_terminal(),
            "key" => {
                if let Some(ev) = demo_key(arg)
                    && !self.on_key(&ev)
                {
                    eprintln!("glint demo: nothing handles {arg}");
                }
            }
            "ask" => {
                let text = self.field.stringValue().to_string();
                self.field.setStringValue(ns_string!(""));
                self.ask(text);
            }
            "esc" => {
                if self.st.borrow().mode == Mode::Claude {
                    self.leave_claude_mode();
                }
            }
            _ => {}
        }
        self.st.borrow().chat.busy()
    }

    fn handle_shortcut(&self, chars: &str, mods: Mods, mode: Mode) -> bool {
        match chars {
            "n" | "j" if mods.ctrl && mode != Mode::Claude => self.move_selection(1),
            "p" | "k" if mods.ctrl && mode != Mode::Claude => self.move_selection(-1),
            "p" if mods.cmd && mode == Mode::Clipboard => self.pin_clip(),
            "r" if mods.ctrl && !self.ex_mode.get() => self.enter_history_mode(),
            "c" if mods.cmd && !mods.shift && mode == Mode::Search && self.st.borrow().dict.is_some() && self.field_selection_empty() => {
                let text = self.st.borrow().dict.as_ref().and_then(|d| d.entries.first().map(|e| e.text.clone()));
                if let Some(t) = text {
                    crate::actions::copy_to_clipboard(&t);
                    self.hide();
                }
            }
            "c" if mods.cmd && !mods.shift && mode == Mode::Clipboard && self.field_selection_empty() => {
                if let Some(Item { action: Action::Paste(id), .. }) = self.selected_item() {
                    self.paste_clip(id, Mods { cmd: true, ..Mods::default() });
                }
            }
            "c" if mods.cmd && !mods.shift && mode == Mode::History && self.field_selection_empty() => {
                if let Some(text) = self.selected_past() {
                    crate::actions::copy_to_clipboard(&text);
                    self.hide();
                }
            }
            "c" if mods.cmd
                && !mods.shift
                && mode == Mode::Claude
                && self.st.borrow().chat.text.is_some()
                && !self.st.borrow().chat.busy()
                && self.field_selection_empty() =>
            {
                self.use_text_result(false);
            }
            "n" if mods.cmd && mode == Mode::Claude => {
                let cwd = self.st.borrow().chat.cwd.clone();
                self.start_chat(String::new(), cwd);
            }
            "." if mods.cmd && mode == Mode::Claude => {
                if let Some(h) = self.st.borrow_mut().chat.handle.take() {
                    h.cancel();
                }
            }
            "c" if mods.cmd && mods.shift && mode == Mode::Search => {
                if let Some(p) = self.selected_item().and_then(|i| i.path().cloned()) {
                    crate::actions::copy_to_clipboard(&p.to_string_lossy());
                    self.hide();
                }
            }
            // Straight to the web, whatever the list shows: ⌘G, ⇧⌘G and ⌘Y
            // (`WEB_KEYS`) run the first three of `[web] fallback`.
            "g" | "y" if mods.cmd && !(chars == "y" && mods.shift) && mode != Mode::Clipboard && !self.ex_mode.get() => {
                let n = if chars == "y" { 2 } else { mods.shift as usize };
                let item = self.engine.borrow().web_search(n, &self.web_text());
                if let Some(item) = item {
                    self.activate(&item, Mods::default());
                }
            }
            // A browser's own key for its address bar.
            "l" if mods.cmd && !mods.shift && mode == Mode::Search && !self.ex_mode.get() => {
                let item = self.engine.borrow().go_to(&self.field.stringValue().to_string());
                if let Some(item) = item {
                    self.activate(&item, Mods::default());
                }
            }
            "," if mods.cmd => self.open_config(),
            "r" if mods.cmd && !mods.shift => self.restart(),
            "w" if mods.cmd => self.hide(),
            d if mods.cmd && mode != Mode::Claude && d.len() == 1 && ('1'..='9').contains(&d.chars().next().unwrap()) => {
                let n = d.parse::<usize>().unwrap() - 1;
                if let Some(row) = self.results.nth_item(n) {
                    self.activate_row(row, Mods::default());
                }
            }
            _ => return false,
        }
        true
    }

    // ------------------------------------------------------------------
    // Layout & footer
    // ------------------------------------------------------------------

    fn layout(&self) {
        let ui = style::ui();
        let (bar, pad, footer) = (ui.search_bar_height, ui.list_padding, ui.footer_height);
        let mode = self.st.borrow().mode;
        let w = self.width;
        let has_results = !self.st.borrow().rows.is_empty();
        let (body_h, show_list, show_claude) = match mode {
            Mode::Claude => (self.claude_content_height(), false, true),
            Mode::Search if self.st.borrow().dict.is_some() || self.st.borrow().help => (self.claude_content_height(), false, true),
            Mode::Search | Mode::Clipboard | Mode::History if has_results => {
                (self.results.content_height().min(self.max_list_height) + 2.0 * pad, true, false)
            }
            Mode::Search | Mode::Clipboard | Mode::History => (0.0, false, false),
        };
        let expanded = body_h > 0.0;
        let h = bar + if expanded { 1.0 + body_h + footer } else { 0.0 };

        // Grow/shrink downwards, keeping the search bar where it is.
        let old = self.panel.frame();
        let top = old.origin.y + old.size.height;
        self.panel.setFrame_display(NSRect::new(NSPoint::new(old.origin.x, top - h), NSSize::new(w, h)), true);

        let r = |x: f64, y: f64, w: f64, h: f64| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        self.content.setFrame(r(0.0, 0.0, w, h));
        self.search_icon.setFrame(r(20.0, (bar - 24.0) / 2.0, 24.0, 24.0));
        // Centre what the eye centres on: the capital letters, not the font's
        // bounding box (which Nerd Fonts inflate with tall icon glyphs).
        let prompt_w = if ui.terminal { 28.0 } else { 0.0 };
        let fx = if ui.terminal { 18.0 + prompt_w + 4.0 } else { 54.0 };
        let font = ui.search_font();
        let field_h = search_field_height(&font);
        self.prompt.setFrame(r(18.0, 0.0, prompt_w, field_h));
        self.field.setFrame(r(fx, 0.0, w - fx - 20.0, field_h));
        // Then move both so the middle of the capital letters sits on the
        // bar's centre line. Ask AppKit where it draws the baseline: fonts
        // disagree with their own metrics (Nerd Fonts by several points).
        let baseline = bar / 2.0 + font.capHeight() / 2.0;
        for view in [&*self.field, &*self.prompt] {
            let y = (baseline - view.firstBaselineOffsetFromTop()).round();
            view.setFrameOrigin(NSPoint::new(view.frame().origin.x, y));
        }
        self.divider.setHidden(!expanded);
        self.divider.setFrame(r(0.0, bar, w, 1.0));
        self.results.setHidden(!show_list);
        self.results.setFrame(r(pad, bar + 1.0 + pad, w - 2.0 * pad, (body_h - 2.0 * pad).max(0.0)));
        self.claude_scroll.setHidden(!show_claude);
        self.claude_scroll.setFrame(r(0.0, bar + 1.0, w, body_h));
        let fy = bar + 1.0 + body_h;
        self.footer_divider.setHidden(!expanded);
        self.footer_left.setHidden(!expanded);
        self.footer_right.setHidden(!expanded);
        self.footer_divider.setFrame(r(0.0, fy, w, 1.0));
        let lh = ui.small_font().boundingRectForFont().size.height.ceil() + 1.0;
        self.footer_left.setFrame(r(16.0, fy + (footer - lh) / 2.0, w - 32.0, lh));
        self.footer_right.setFrame(r(w * 0.4, fy + (footer - lh) / 2.0, w * 0.6 - 16.0, lh));
        self.panel.invalidateShadow();
    }

    /// Height the transcript needs, so short answers get a compact panel and
    /// long ones grow up to `CLAUDE_PANE_HEIGHT` and then scroll.
    fn claude_content_height(&self) -> f64 {
        // Measure at the final width.
        let f = self.claude_scroll.frame();
        self.claude_scroll.setFrame(NSRect::new(f.origin, NSSize::new(self.width, f.size.height.max(100.0))));
        let used = unsafe {
            match (self.claude_text.layoutManager(), self.claude_text.textContainer()) {
                (Some(lm), Some(tc)) => {
                    lm.ensureLayoutForTextContainer(&tc);
                    lm.usedRectForTextContainer(&tc).size.height
                }
                _ => CLAUDE_PANE_HEIGHT,
            }
        };
        (used + 2.0 * 14.0 + 4.0).clamp(150.0, CLAUDE_PANE_HEIGHT)
    }

    fn footer_width(&self, text: &str) -> f64 {
        if let Some(w) = self.footer_widths.borrow().get(text) {
            return *w;
        }
        let ui = style::ui();
        let w = style::attributed(text, &style::attrs(&ui.small_font(), &ui.dim, None)).size().width;
        let mut cache = self.footer_widths.borrow_mut();
        if cache.len() > 500 {
            cache.clear(); // file counts change
        }
        cache.insert(text.to_string(), w);
        w
    }

    fn update_footer(&self) {
        let st = self.st.borrow();
        let (hints, right): (Vec<(&str, &str)>, String) = match st.mode {
            Mode::Search if st.dict.is_some() => {
                let d = st.dict.as_ref().unwrap();
                let hints = if d.entries.is_empty() && !d.suggestions.is_empty() {
                    vec![("↩", "look up the first suggestion"), ("⇥", "ask claude"), ("esc", "clear")]
                } else {
                    vec![("↩", "open in Dictionary"), ("⌘C", "copy"), ("↑↓", "scroll"), ("⇥", "ask claude"), ("esc", "clear")]
                };
                let n = d.entries.iter().map(|e| e.dictionary.as_str()).collect::<std::collections::BTreeSet<_>>().len();
                (hints, if n > 0 { format!("{n} dictionar{}", if n == 1 { "y" } else { "ies" }) } else { String::new() })
            }
            Mode::Search => {
                let hints = match self.results.selected().and_then(|r| st.rows.get(r).cloned().flatten()) {
                    Some(item) => hints(&item),
                    None => Vec::new(),
                };
                let engine = self.engine.borrow();
                let right = if engine.is_indexing() {
                    format!("indexing… {}", thousands(engine.indexed_files()))
                } else {
                    format!("{} files · {} apps", thousands(engine.indexed_files()), engine.app_count())
                };
                (hints, right)
            }
            Mode::Clipboard => (
                vec![("↩", "paste"), ("⌘C", "copy"), ("⌘P", "pin"), ("⌘⌫", "delete"), ("esc", "close")],
                format!("{} copied items", self.clips.borrow().len()),
            ),
            Mode::History => {
                let hints = if past_selected(&st, &self.results) {
                    vec![("↩", "reuse"), ("⇥", "claude"), ("⌘⌫", "forget"), ("esc", "back")]
                } else {
                    vec![("↩", "change"), ("esc", "back")]
                };
                (hints, self.past.borrow().keep.title().to_lowercase().replace("keep", "kept"))
            }
            Mode::Claude if st.chat.text.is_some() => {
                let hints = if st.chat.busy() { vec![("⌘.", "stop"), ("esc", "back")] } else { vec![("↩", "use result"), ("⌘C", "copy"), ("esc", "back")] };
                (hints, format!("{}claude · selected text", if st.chat.busy() { "● working · " } else { "" }))
            }
            Mode::Claude => {
                let hints = if st.chat.busy() {
                    vec![("⌘.", "stop"), ("⌘↩", "continue in terminal"), ("esc", "back")]
                } else {
                    vec![("↩", "send"), ("⌘↩", "continue in terminal"), ("⌘N", "new chat"), ("esc", "back")]
                };
                let state = if st.chat.busy() { "● working · " } else { "" };
                (hints, format!("{state}claude · {}", paths::abbreviate(&st.chat.cwd)))
            }
        };
        let mut hints = hints;
        let normal = self.vim_on.get() && self.vim_normal.get();
        if normal {
            hints = self.vim_hints(&st);
        } else if self.ex_mode.get() {
            hints = vec![("↩", "run"), ("esc", "cancel"), (":h", "help")];
        } else if self.vim_on.get() {
            hints.retain(|h| h.0 != "esc");
            hints.push(("esc", "normal"));
        }
        let mut hints: Vec<(&str, String)> = hints.into_iter().map(|(k, l)| (k, l.to_string())).collect();
        let mode = st.mode;
        let web = !st.help && !self.ex_mode.get() && (mode != Mode::Search || st.dict.is_some() || !st.rows.is_empty());
        drop(st);
        let web_text = if web { self.web_text() } else { String::new() };
        let ui = style::ui();
        // The web keys go before `esc`, as many as fit; the file count shows
        // when there is room left, any other status always.
        let gap = self.footer_width("  ");
        let room = self.width - 32.0 - 4.0; // a label pads its text by 2 pt a side
        let tag_w = if normal { self.footer_width("NORMAL 2g") + gap } else { 0.0 };
        let right_w = self.footer_width(&right) + 2.0 * gap;
        let mut used = tag_w + hints.iter().map(|(k, l)| self.footer_width(&format!("{k} {l}")) + gap).sum::<f64>();
        let status = mode != Mode::Search || right.starts_with("indexing");
        if !web_text.trim().is_empty() {
            let at = hints.iter().position(|h| h.0 == "esc" || h.0 == "⌘⌫").unwrap_or(hints.len());
            let engine = self.engine.borrow();
            let mut keys: Vec<(&str, String)> = engine.web_keys().map(|(key, name)| (key, name.to_lowercase())).collect();
            // ⌘L, saying where it goes (several words: Google, like ⇧⌘G).
            if mode == Mode::Search
                && let Some(item) = engine.go_to(&web_text)
                && let (Kind::Address, Action::OpenUrl(url)) = (item.kind, &item.action)
            {
                keys.push(("⌘L", glint_core::shortcuts::short_url(url).to_string()));
            }
            let width = |key: &str, label: &str| self.footer_width(&format!("{key} {label}")) + gap;
            let room = room + gap - if status { right_w } else { 0.0 };
            for (i, (key, mut label)) in keys.into_iter().enumerate() {
                if key == "⌘L" && used + width(key, &label) > room {
                    label = "site".into(); // the address is too long to show
                }
                let w = width(key, &label);
                if used + w > room {
                    break;
                }
                used += w;
                hints.insert(at + i, (key, label));
            }
        }
        let flash_w = self.flash.borrow().as_ref().map(|f| self.footer_width(f) + tag_w);
        let right = if flash_w.unwrap_or(used - gap) + right_w <= room { right } else { String::new() };
        let keys = style::attrs(&ui.small_font(), &ui.accent, None);
        let labels = style::attrs(&ui.small_font(), &ui.dim, None);
        let out = NSMutableAttributedString::new();
        let flash = self.flash.borrow().clone();
        if let Some(f) = &flash {
            // Messages go where Vim puts them: bottom left, until the next key.
            let color = if f.starts_with('E') && f.contains(':') { &ui.red } else { &ui.accent };
            out.appendAttributedString(&style::attributed(f, &style::attrs(&ui.small_font(), color, None)));
        }
        for (i, (key, label)) in hints.iter().enumerate().filter(|_| flash.is_none()) {
            if i > 0 {
                out.appendAttributedString(&style::attributed("  ", &labels));
            }
            out.appendAttributedString(&style::attributed(key, &keys));
            out.appendAttributedString(&style::attributed(&format!(" {label}"), &labels));
        }
        self.footer_left.setAttributedStringValue(&out);
        // Right: [NORMAL 2g] or a flash note, then the usual status.
        let para = NSMutableParagraphStyle::new();
        para.setAlignment(objc2_app_kit::NSTextAlignment::Right);
        para.setLineBreakMode(NSLineBreakMode::ByTruncatingHead);
        let faint = style::attrs_with_para(&ui.small_font(), &ui.faint, &para);
        let status = NSMutableAttributedString::new();
        if normal {
            let pending = self.vim_keys.borrow().pending().to_string();
            let tag = if pending.is_empty() { "NORMAL".to_string() } else { format!("NORMAL {pending}") };
            status.appendAttributedString(&style::attributed(&tag, &style::attrs_with_para(&ui.small_font(), &ui.green, &para)));
            if !right.is_empty() {
                status.appendAttributedString(&style::attributed(" · ", &faint));
            }
        }
        status.appendAttributedString(&style::attributed(&right, &faint));
        self.footer_right.setAttributedStringValue(&status);
    }
}

/// The key event for `cmd+l`, `cmd+shift+g`, `return`…, for scripted checks.
fn demo_key(combo: &str) -> Option<objc2::rc::Retained<NSEvent>> {
    let mut flags = NSEventModifierFlags::empty();
    let mut key = "";
    for part in combo.split('+') {
        match part {
            "cmd" => flags |= NSEventModifierFlags::Command,
            "shift" => flags |= NSEventModifierFlags::Shift,
            "opt" => flags |= NSEventModifierFlags::Option,
            "ctrl" => flags |= NSEventModifierFlags::Control,
            k => key = k,
        }
    }
    let (chars, code) = match key {
        "return" => ("\r", 36),
        "tab" => ("\t", 48),
        "esc" => ("\u{1b}", 53),
        "delete" => ("\u{7f}", 51),
        "up" => ("\u{f700}", 126),
        "down" => ("\u{f701}", 125),
        k => (k, 0), // letters are matched by character
    };
    let chars = NSString::from_str(chars);
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        objc2_app_kit::NSEventType::KeyDown,
        NSPoint::new(0.0, 0.0),
        flags,
        0.0,
        0,
        None,
        &chars,
        &chars,
        false,
        code,
    )
}

/// The letter of a key where the layout types another script (ㅎ, п on G): what
/// it is with ⌘ held, as in every app's shortcuts. Otherwise `typed`.
fn latin(ev: &NSEvent, typed: String) -> String {
    if typed.is_ascii() {
        return typed;
    }
    let with_cmd = ev.charactersByApplyingModifiers(NSEventModifierFlags::Command).map(|s| s.to_string());
    with_cmd.filter(|s| !s.is_empty() && s.is_ascii()).map_or(typed, |s| s.to_lowercase())
}

/// Is `marked` text an input method turns into something else (かな, pinyin)?
/// Not Hangul, a syllable that is already what it will be, nor a lone accent.
fn picks_candidates(marked: &str) -> bool {
    let hangul = |c: char| matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7ff}');
    marked.chars().any(|c| c.is_alphabetic() && !matches!(c, '\u{2b0}'..='\u{2ff}')) && !marked.chars().any(hangul)
}

/// In the history: an entry is selected, not the last row (how long to keep it).
fn past_selected(st: &State, results: &ResultsView) -> bool {
    results.selected().and_then(|r| st.rows.get(r)?.as_ref()).is_some_and(|i| i.kind == Kind::Past)
}

fn accessory(item: &Item) -> String {
    let text = accessory_label(item);
    if style::ui().terminal { text.to_lowercase() } else { text }
}

fn accessory_label(item: &Item) -> String {
    match item.kind {
        Kind::Application => "Application".into(),
        Kind::Folder => "Folder".into(),
        Kind::File => item
            .path()
            .and_then(|p| p.extension())
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_else(|| "File".into()),
        Kind::Setting => "Settings".into(),
        Kind::Command => "Command".into(),
        Kind::Calculator => "Copy".into(),
        Kind::Claude => "⇥".into(),
        Kind::Web => "Web".into(),
        Kind::Site => "Site".into(),
        Kind::Address => "Address".into(),
        Kind::TextAction => "Claude".into(),
        Kind::Clip | Kind::Past => String::new(),
        Kind::Dictionary => "Define".into(),
    }
}

fn hints(item: &Item) -> Vec<(&'static str, &'static str)> {
    match item.kind {
        // Short, to leave room for the web keys.
        Kind::Application => vec![("↩", "open"), ("⌘↩", "new"), ("⌥↩", "reveal"), ("⇥", "claude")],
        Kind::Folder => vec![("↩", "open"), ("⌘↩", "terminal"), ("⌥↩", "reveal"), ("⇥", "claude")],
        Kind::File => vec![("↩", "open"), ("⌘↩", "new"), ("⌥↩", "reveal"), ("⇧⌘C", "copy path")],
        Kind::Web if matches!(item.action, Action::Fill(_)) => vec![("↩", "then type your search")],
        Kind::Web => vec![("↩", "search in browser")],
        Kind::Site | Kind::Address => vec![("↩", "open in browser"), ("⇥", "claude")],
        Kind::TextAction => vec![("↩", "run on the selected text")],
        Kind::Clip => vec![("↩", "paste"), ("⌘C", "copy")],
        Kind::Past => vec![("↩", "reuse")],
        Kind::Dictionary => vec![("↩", "full entry"), ("⇥", "ask claude")],
        Kind::Calculator => vec![("↩", "copy result")],
        Kind::Setting | Kind::Command => vec![("↩", "run")],
        Kind::Claude => vec![("↩", "ask claude code")],
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_methods() {
        for text in ["にほん", "日本", "ni hao", "ㄋㄧˇ"] {
            assert!(picks_candidates(text), "{text}");
        }
        for text in ["", "한", "ㅎ", "´", "ˆ"] {
            assert!(!picks_candidates(text), "{text}");
        }
    }
}
