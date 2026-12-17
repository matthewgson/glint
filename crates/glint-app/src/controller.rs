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
use glint_core::commands::CommandId;
use glint_core::{Action, Config, Engine, Item, Kind, Results, paths};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadOnly, Message, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions, NSView, NSApplication, NSBackingStoreType, NSBox, NSBoxType, NSColor, NSEvent, NSEventMask, NSEventModifierFlags,
    NSFocusRingType, NSGlassEffectView, NSImage, NSImageSymbolConfiguration, NSImageView, NSLineBreakMode,
    NSMenu, NSMenuItem, NSMutableParagraphStyle, NSScreen, NSScrollView, NSStatusBar, NSStatusWindowLevel,
    NSTextField, NSTextView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString, ns_string,
};

use crate::delegate::GlintDelegate;
use crate::hotkey;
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

const SEARCH_PLACEHOLDER: &str = "Search apps, files, settings — ⇥ to ask Claude";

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
}

impl Chat {
    fn busy(&self) -> bool {
        self.handle.is_some()
    }
}

struct State {
    mode: Mode,
    results: Results,
    /// One entry per drawn row; `None` for section headers.
    rows: Vec<Option<Item>>,
    /// The search text to restore when leaving Claude mode.
    search_text: String,
    chat: Chat,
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
    width: f64,
    max_list_height: f64,
    hiding: Cell<bool>,
    /// How far to move the placeholder so it sits where typed text does
    /// (see `placeholder_shift`); measured once.
    placeholder_shift: Cell<Option<f64>>,
    /// A newer version is installed: restart into it once the panel hides.
    restart_pending: Cell<bool>,
    /// The user moved the selection by hand since the last keystroke; async
    /// file results then keep it instead of jumping back to the top hit.
    user_moved: Cell<bool>,
    _delegate: Retained<GlintDelegate>,
    _hotkey: RefCell<Option<hotkey::Registration>>,
    _monitor: RefCell<Option<Retained<AnyObject>>>,
    _status_item: RefCell<Option<Retained<objc2_app_kit::NSStatusItem>>>,
}

/// Build everything. Called once from `applicationDidFinishLaunching:`.
pub fn start(mtm: MainThreadMarker, delegate: &GlintDelegate) {
    debug!("start");
    // No config yet: a first launch, worth offering ⌘Space.
    let first_run = !Config::path().exists();
    let (config, config_error) = Config::load();
    let system_dark = NSApplication::sharedApplication(mtm).effectiveAppearance().name().to_string().contains("Dark");
    style::init(&config.appearance, system_dark);
    let hotkey_spec = config.hotkey.clone();
    let controller = Rc::new(Controller::new(mtm, delegate, config));
    CONTROLLER.with(|c| {
        let _ = c.set(controller.clone());
    });

    controller.set_placeholder(SEARCH_PLACEHOLDER);
    install_main_menu(mtm);
    controller.install_key_monitor();
    controller.install_status_item(delegate);

    let mut notice = config_error.map(|e| format!("Config error, using defaults — {e}"));
    // `GLINT_NO_HOTKEY=1`: run without claiming the shortcut (benchmarks).
    if !passive_debug() && std::env::var_os("GLINT_NO_HOTKEY").is_none() {
        match glint_core::hotkey::parse(&hotkey_spec).and_then(|hk| hotkey::register(hk, on_hotkey)) {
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
            "Glint can take ⌘Space over from Spotlight and start at login. \
             Spotlight keeps working from the menu bar.\n\n\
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
                let notice = match glint_core::hotkey::parse(setup::HOTKEY).and_then(|hk| hotkey::register(hk, on_hotkey)) {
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
/// `type <text>`, `clear`, `down`, `up`, `tab`, `ask`, `esc`, `wait <ms>`,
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
        let engine = Engine::new(config, notify);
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
                chat: Chat { handle: None, session_id: None, cwd: claude_cwd, blocks: Vec::new(), started: None },
            }),
            icons: RefCell::new(HashMap::new()),
            width,
            max_list_height: row_block,
            hiding: Cell::new(false),
            placeholder_shift: Cell::new(None),
            restart_pending: Cell::new(false),
            user_moved: Cell::new(false),
            _delegate: delegate.retain(),
            _hotkey: RefCell::new(None),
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
        if let Some(prompt) = q.strip_prefix('?') {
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
        if passive_debug() {
            // Visible for screenshots, but never steals keyboard focus.
            self.panel.orderFrontRegardless();
            return;
        }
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
        self.engine.borrow_mut().save();
        self.hiding.set(false);
        if self.restart_pending.get() {
            self.restart_into_update();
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
                    self.restart_into_update();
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

    fn restart_into_update(&self) {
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
        self.icons.borrow_mut().clear();
        self.update_footer();
    }

    pub fn open_config(&self) {
        self.hide();
        crate::actions::open_in_text_editor(&Config::path());
    }

    // ------------------------------------------------------------------
    // Search
    // ------------------------------------------------------------------

    pub fn on_text_changed(&self) {
        if self.st.borrow().mode != Mode::Search {
            return;
        }
        let q = self.field.stringValue().to_string();
        self.user_moved.set(false);
        let t = Instant::now();
        let results = self.engine.borrow_mut().search(&q);
        debug!("search {q:?}: {:?}", t.elapsed());
        self.show_results(results);
    }

    fn refresh_files(&self) {
        if self.st.borrow().mode != Mode::Search {
            return;
        }
        let refreshed = self.engine.borrow_mut().refresh_files();
        if let Some(results) = refreshed {
            // Keep a hand-picked selection if that item is still listed.
            let keep = if self.user_moved.get() { self.selected_item().and_then(|i| i.path().cloned()) } else { None };
            self.show_results(results);
            if let Some(path) = keep {
                let idx = self.st.borrow().rows.iter().position(|r| r.as_ref().and_then(|i| i.path()) == Some(&path));
                if let Some(idx) = idx {
                    let rows = self.build_rows();
                    self.results.set_rows(rows, Some(idx));
                }
            }
        }
        self.update_footer();
    }

    fn show_results(&self, results: Results) {
        {
            let mut st = self.st.borrow_mut();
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
        self.update_footer();
    }

    fn build_rows(&self) -> Vec<Row> {
        let st = self.st.borrow();
        let mut out = Vec::with_capacity(st.rows.len());
        let mut section_titles = st.results.sections.iter().map(|s| s.title);
        for row in &st.rows {
            match row {
                None => out.push(Row::Header(section_titles.next().unwrap_or("").to_string())),
                Some(item) => out.push(Row::Item {
                    title: item.title.clone(),
                    highlights: item.highlights.clone(),
                    subtitle: item.subtitle.clone(),
                    accessory: accessory(item),
                    icon: self.icon_for(item),
                }),
            }
        }
        out
    }

    fn icon_for(&self, item: &Item) -> Icon {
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
            Action::OpenUrl(url) => a::open_url(url),
            Action::Command(id) => match id {
                CommandId::ReloadIndex => self.reload(),
                CommandId::OpenConfig => return self.open_config(),
                CommandId::QuitGlint => NSApplication::sharedApplication(self.mtm).terminate(None),
                CommandId::CheckForUpdates => {
                    // Keep the panel open to show the answer.
                    self.field.setStringValue(ns_string!(""));
                    self.on_text_changed();
                    self.set_placeholder("Checking for updates…");
                    std::thread::spawn(|| check_for_update(true));
                    return;
                }
                CommandId::OpenClaudeInTerminal => {
                    let cwd = self.st.borrow().chat.cwd.clone();
                    a::open_terminal(&terminal, &cwd, Some("claude"));
                }
                other => a::run_system_command(*other),
            },
            Action::Open(path) => {
                if mods.cmd {
                    a::reveal_in_finder(path);
                } else if mods.alt && item.kind == Kind::Folder {
                    a::open_terminal(&terminal, path, None);
                } else if mods.alt {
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
        {
            let mut st = self.st.borrow_mut();
            if let Some(h) = st.chat.handle.take() {
                h.cancel();
            }
            st.chat = Chat { handle: None, session_id: None, cwd, blocks: Vec::new(), started: None };
        }
        self.enter_claude_mode();
        if !prompt.trim().is_empty() {
            self.ask(prompt);
        }
    }

    fn ask(&self, prompt: String) {
        let (cfg, req) = {
            let st = self.st.borrow();
            if st.chat.busy() {
                return;
            }
            let req = claude::Request { prompt: prompt.clone(), session_id: st.chat.session_id.clone(), cwd: st.chat.cwd.clone() };
            (self.engine.borrow().config.claude.clone(), req)
        };
        let result = claude::ask(&cfg, req, |ev| {
            DispatchQueue::main().exec_async(move || {
                with(|c| c.on_claude_event(ev));
            });
        });
        {
            let mut st = self.st.borrow_mut();
            st.chat.blocks.push(Block::User(prompt));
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

    fn continue_in_terminal(&self) {
        let (cwd, id, terminal) = {
            let st = self.st.borrow();
            (st.chat.cwd.clone(), st.chat.session_id.clone(), self.engine.borrow().config.claude.terminal.clone())
        };
        let cmd = match id {
            Some(id) => format!("claude --resume {}", crate::actions::sh_quote(&id)),
            None => "claude".into(),
        };
        crate::actions::open_terminal(&terminal, &cwd, Some(&cmd));
        self.hide();
    }

    // ------------------------------------------------------------------
    // Keyboard
    // ------------------------------------------------------------------

    /// Returns `true` if the key was handled (and must not reach the field).
    fn handle_key(&self, ev: &NSEvent) -> bool {
        if !self.panel.isKeyWindow() {
            return false;
        }
        let mods = Mods::from(ev.modifierFlags());
        let chars = ev.charactersIgnoringModifiers().map(|s| s.to_string().to_lowercase()).unwrap_or_default();
        let mode = self.st.borrow().mode;
        match (ev.keyCode(), mode) {
            (125, Mode::Search) => self.move_selection(1),
            (126, Mode::Search) => self.move_selection(-1),
            (36 | 76, Mode::Search) => {
                if let Some(item) = self.selected_item() {
                    self.activate(&item, mods);
                }
            }
            (36 | 76, Mode::Claude) => {
                if mods.cmd {
                    self.continue_in_terminal();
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
                if self.st.borrow().mode == Mode::Search {
                    self.on_text_changed();
                }
            }
            "clear" => {
                self.field.setStringValue(ns_string!(""));
                if self.st.borrow().mode == Mode::Search {
                    self.on_text_changed();
                }
            }
            "down" => self.move_selection(1),
            "up" => self.move_selection(-1),
            "tab" => self.tab(),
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
            "n" | "j" if mods.ctrl && mode == Mode::Search => self.move_selection(1),
            "p" | "k" if mods.ctrl && mode == Mode::Search => self.move_selection(-1),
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
            "," if mods.cmd => self.open_config(),
            "w" if mods.cmd => self.hide(),
            d if mods.cmd && mode == Mode::Search && d.len() == 1 && ('1'..='9').contains(&d.chars().next().unwrap()) => {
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
            Mode::Search if has_results => {
                (self.results.content_height().min(self.max_list_height) + 2.0 * pad, true, false)
            }
            Mode::Search => (0.0, false, false),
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
        self.footer_left.setFrame(r(16.0, fy + (footer - lh) / 2.0, w * 0.7, lh));
        self.footer_right.setFrame(r(w * 0.7, fy + (footer - lh) / 2.0, w * 0.3 - 16.0, lh));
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

    fn update_footer(&self) {
        let st = self.st.borrow();
        let (hints, right): (Vec<(&str, &str)>, String) = match st.mode {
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
        let ui = style::ui();
        let keys = style::attrs(&ui.small_font(), &ui.accent, None);
        let labels = style::attrs(&ui.small_font(), &ui.dim, None);
        let out = NSMutableAttributedString::new();
        for (i, (key, label)) in hints.iter().enumerate() {
            if i > 0 {
                out.appendAttributedString(&style::attributed("   ", &labels));
            }
            out.appendAttributedString(&style::attributed(key, &keys));
            out.appendAttributedString(&style::attributed(&format!(" {label}"), &labels));
        }
        self.footer_left.setAttributedStringValue(&out);
        self.footer_right.setStringValue(&NSString::from_str(&right));
        self.footer_right.setTextColor(Some(&ui.faint));
    }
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
    }
}

fn hints(item: &Item) -> Vec<(&'static str, &'static str)> {
    match item.kind {
        Kind::Application => vec![("↩", "open"), ("⌥↩", "new instance"), ("⌘↩", "reveal"), ("⇥", "ask claude")],
        Kind::Folder => vec![("↩", "open"), ("⌥↩", "terminal here"), ("⌘↩", "reveal"), ("⇥", "ask claude here")],
        Kind::File => vec![("↩", "open"), ("⌥↩", "new instance"), ("⌘↩", "reveal"), ("⇧⌘C", "copy path")],
        Kind::Calculator => vec![("↩", "copy result")],
        Kind::Setting | Kind::Command => vec![("↩", "run")],
        Kind::Claude => vec![("↩", "ask claude code"), ("⇥", "ask claude code")],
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
