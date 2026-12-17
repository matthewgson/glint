//! Look & feel. Two styles:
//!
//! * **terminal** (default): monospace everything, your terminal's palette
//!   (read from Ghostty), fzf-style pointer and match highlights, dense rows.
//! * **glass**: native macOS 26 Liquid Glass with system fonts and semantic colors.
//!
//! The active [`Ui`] is created once at startup and read from anywhere on
//! the main thread via [`ui()`].

use std::cell::OnceCell;
use std::rc::Rc;

use glint_core::config::AppearanceConfig;
use glint_core::theme::{self, Rgb, Theme};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSFontManager, NSFontTraitMask, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSLineBreakMode, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName,
};
use objc2_foundation::{MainThreadMarker, NSAttributedString, NSAttributedStringKey, NSDictionary, NSString};

/// Claude's brand terracotta.
pub fn claude_color() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(0.851, 0.467, 0.341, 1.0)
}

fn rgb(c: Rgb) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0, 1.0)
}

pub struct Ui {
    pub terminal: bool,
    pub dark: bool,
    pub blur: bool,
    /// Panel background (terminal style only), alpha = opacity.
    pub background: Retained<NSColor>,
    pub fg: Retained<NSColor>,
    pub dim: Retained<NSColor>,
    pub faint: Retained<NSColor>,
    pub accent: Retained<NSColor>,
    pub highlight: Retained<NSColor>,
    pub selection: Retained<NSColor>,
    pub code: Retained<NSColor>,
    pub green: Retained<NSColor>,
    pub red: Retained<NSColor>,
    pub cursor: Retained<NSColor>,
    family: Option<String>,
    size: f64,
    // Metrics.
    pub search_bar_height: f64,
    pub row_height: f64,
    pub header_height: f64,
    pub footer_height: f64,
    pub icon_size: f64,
    pub corner_radius: f64,
    pub list_padding: f64,
    pub liquid_glass: bool,
}

/// Maximum height of the Claude transcript before it scrolls.
pub const CLAUDE_PANE_HEIGHT: f64 = 520.0;

thread_local! {
    static UI: OnceCell<Rc<Ui>> = const { OnceCell::new() };
}

pub fn ui() -> Rc<Ui> {
    UI.with(|u| u.get().cloned()).expect("style::init must run first")
}

pub fn init(cfg: &AppearanceConfig, system_dark: bool) {
    let ui = if cfg.style.eq_ignore_ascii_case("glass") { Ui::glass(cfg) } else { Ui::terminal(cfg, system_dark) };
    UI.with(|u| {
        let _ = u.set(Rc::new(ui));
    });
}

fn font_exists(name: &str) -> bool {
    NSFont::fontWithName_size(&NSString::from_str(name), 12.0).is_some()
}

impl Ui {
    fn terminal(cfg: &AppearanceConfig, system_dark: bool) -> Self {
        let t: Theme = if cfg.theme.is_empty() || cfg.theme.eq_ignore_ascii_case("ghostty") {
            theme::from_ghostty(system_dark)
        } else {
            theme::named(&cfg.theme).unwrap_or_default()
        };
        let opacity = if cfg.opacity > 0.0 { cfg.opacity.clamp(0.3, 1.0) } else { t.opacity.max(0.85) };
        let family = if !cfg.font.is_empty() {
            Some(cfg.font.clone())
        } else {
            t.font_families.iter().find(|f| font_exists(f)).cloned()
        };
        Self {
            terminal: true,
            dark: t.is_dark(),
            blur: t.blur,
            background: rgb(t.background).colorWithAlphaComponent(opacity),
            fg: rgb(t.foreground),
            dim: rgb(t.dim()),
            faint: rgb(t.faint()),
            accent: rgb(t.accent()),
            highlight: rgb(t.highlight()),
            selection: rgb(t.selection()),
            code: rgb(t.code()),
            green: rgb(t.green()),
            red: rgb(t.red()),
            cursor: rgb(t.cursor.unwrap_or(t.foreground)),
            family,
            size: cfg.font_size.clamp(10.0, 24.0),
            search_bar_height: 52.0,
            row_height: 34.0,
            header_height: 26.0,
            footer_height: 30.0,
            icon_size: 20.0,
            corner_radius: 12.0,
            list_padding: 6.0,
            liquid_glass: false,
        }
    }

    fn glass(cfg: &AppearanceConfig) -> Self {
        Self {
            terminal: false,
            dark: false,
            blur: true,
            background: NSColor::clearColor(),
            fg: NSColor::labelColor(),
            dim: NSColor::secondaryLabelColor(),
            faint: NSColor::tertiaryLabelColor(),
            accent: NSColor::controlAccentColor(),
            highlight: NSColor::labelColor(),
            selection: NSColor::labelColor().colorWithAlphaComponent(0.085),
            code: claude_color(),
            green: NSColor::systemGreenColor(),
            red: NSColor::systemRedColor(),
            cursor: NSColor::controlAccentColor(),
            family: None,
            size: cfg.font_size.clamp(10.0, 24.0),
            search_bar_height: 60.0,
            row_height: 42.0,
            header_height: 28.0,
            footer_height: 34.0,
            icon_size: 26.0,
            corner_radius: 22.0,
            list_padding: 6.0,
            liquid_glass: cfg.liquid_glass,
        }
    }

    /// A font of the UI's family at `size`; `bold` for emphasis.
    pub fn font(&self, size: f64, bold: bool) -> Retained<NSFont> {
        if !self.terminal {
            let w = unsafe { if bold { NSFontWeightSemibold } else { NSFontWeightRegular } };
            return NSFont::systemFontOfSize_weight(size, w);
        }
        let base = self
            .family
            .as_deref()
            .and_then(|f| NSFont::fontWithName_size(&NSString::from_str(f), size))
            .unwrap_or_else(|| NSFont::monospacedSystemFontOfSize_weight(size, unsafe { NSFontWeightRegular }));
        if bold {
            let fm = NSFontManager::sharedFontManager(MainThreadMarker::new().expect("main thread"));
            fm.convertFont_toHaveTrait(&base, NSFontTraitMask::BoldFontMask)
        } else {
            base
        }
    }

    pub fn mono(&self, size: f64) -> Retained<NSFont> {
        if self.terminal { self.font(size, false) } else { NSFont::monospacedSystemFontOfSize_weight(size, unsafe { NSFontWeightRegular }) }
    }

    // Roles.
    pub fn search_font(&self) -> Retained<NSFont> {
        if self.terminal { self.font(self.size + 4.0, false) } else { self.font(22.0, false) }
    }
    pub fn title_font(&self, bold: bool) -> Retained<NSFont> {
        if self.terminal {
            self.font(self.size, bold)
        } else {
            NSFont::systemFontOfSize_weight(14.0, unsafe { if bold { NSFontWeightSemibold } else { NSFontWeightMedium } })
        }
    }
    pub fn subtitle_font(&self) -> Retained<NSFont> {
        self.font(if self.terminal { self.size - 1.5 } else { 12.5 }, false)
    }
    pub fn small_font(&self) -> Retained<NSFont> {
        self.font(if self.terminal { self.size - 2.5 } else { 11.5 }, false)
    }
    pub fn body_font(&self, bold: bool) -> Retained<NSFont> {
        self.font(if self.terminal { self.size - 0.5 } else { 13.5 }, bold)
    }
    /// A dictionary headword.
    pub fn headword_font(&self) -> Retained<NSFont> {
        self.font(if self.terminal { self.size + 5.0 } else { 21.0 }, true)
    }
    pub fn heading_font(&self) -> Retained<NSFont> {
        self.font(if self.terminal { self.size } else { 15.0 }, true)
    }
    pub fn code_font(&self) -> Retained<NSFont> {
        self.mono(if self.terminal { self.size - 0.5 } else { 12.5 })
    }
}

pub type Attrs = Retained<NSDictionary<NSAttributedStringKey, AnyObject>>;

/// Text attributes: font, color, and an optional single-line truncation mode.
pub fn attrs(font: &NSFont, color: &NSColor, truncate: Option<NSLineBreakMode>) -> Attrs {
    let para = NSMutableParagraphStyle::new();
    if let Some(mode) = truncate {
        para.setLineBreakMode(mode);
    }
    attrs_with_para(font, color, &para)
}

pub fn attrs_with_para(font: &NSFont, color: &NSColor, para: &NSMutableParagraphStyle) -> Attrs {
    let keys: [&NSAttributedStringKey; 3] =
        unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [font.as_ref(), color.as_ref(), para.as_ref()];
    NSDictionary::from_slices(&keys, &values)
}

/// [`attrs`] with the glyphs moved up (positive) or down by `offset` points.
pub fn attrs_shifted(font: &NSFont, color: &NSColor, truncate: Option<NSLineBreakMode>, offset: f64) -> Attrs {
    let para = NSMutableParagraphStyle::new();
    if let Some(mode) = truncate {
        para.setLineBreakMode(mode);
    }
    let shift = objc2_foundation::NSNumber::new_f64(offset);
    let keys: [&NSAttributedStringKey; 4] = unsafe {
        [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName, objc2_app_kit::NSBaselineOffsetAttributeName]
    };
    let values: [&AnyObject; 4] = [font.as_ref(), color.as_ref(), para.as_ref(), shift.as_ref()];
    NSDictionary::from_slices(&keys, &values)
}

pub fn attributed(text: &str, attrs: &Attrs) -> Retained<NSAttributedString> {
    unsafe { NSAttributedString::new_with_attributes(&NSString::from_str(text), attrs) }
}
