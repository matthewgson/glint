//! Custom AppKit classes: the floating panel and the results list.
//!
//! The results list draws its rows directly (no NSTableView, no per-row
//! views): with at most a few dozen rows that is both the fastest and the
//! most controllable way to get a polished look.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAttributedStringNSStringDrawing, NSBezierPath, NSColor, NSCompositingOperation, NSEvent, NSImage, NSLineBreakMode,
    NSMutableParagraphStyle, NSPanel, NSResponder, NSStringDrawing, NSView, NSWindow,
};
use objc2_foundation::{MainThreadMarker, NSMutableAttributedString, NSPoint, NSRect, NSSize, NSString};

use crate::style;

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

define_class!(
    /// A borderless, non-activating panel that can still take keyboard focus,
    /// so the app you came from stays frontmost (like Spotlight).
    #[unsafe(super(NSPanel, NSWindow, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GlintPanel"]
    pub struct GlintPanel;

    impl GlintPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            // In passive debug mode the panel must never take the keyboard.
            !crate::controller::passive_debug()
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            false
        }
    }
);

// ---------------------------------------------------------------------------
// Flipped container (top-left origin makes layout code read naturally)
// ---------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GlintFlippedView"]
    pub struct FlippedView;

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl FlippedView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

// ---------------------------------------------------------------------------
// Results list
// ---------------------------------------------------------------------------

pub enum Icon {
    /// A real file/app icon.
    Image(Retained<NSImage>),
    /// An SF Symbol on a colored rounded tile.
    Symbol { glyph: Retained<NSImage>, tile: Retained<NSColor> },
}

pub enum Row {
    Header(String),
    Item { title: String, highlights: Vec<u32>, subtitle: String, accessory: String, icon: Icon },
}

impl Row {
    fn height(&self) -> f64 {
        let ui = style::ui();
        match self {
            Row::Header(_) => ui.header_height,
            Row::Item { .. } => ui.row_height,
        }
    }
}

#[derive(Default)]
pub struct ResultsIvars {
    rows: RefCell<Vec<Row>>,
    selected: Cell<Option<usize>>,
    offset: Cell<f64>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GlintResultsView"]
    #[ivars = ResultsIvars]
    pub struct ResultsView;

    impl ResultsView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            if let Some(i) = self.row_at(p.y) {
                self.ivars().selected.set(Some(i));
                self.setNeedsDisplay(true);
                crate::controller::row_clicked(i, event.modifierFlags());
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let dy = if event.hasPreciseScrollingDeltas() {
                event.scrollingDeltaY()
            } else {
                event.scrollingDeltaY() * style::ui().row_height
            };
            self.set_offset(self.ivars().offset.get() - dy);
        }
    }
);

impl ResultsView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ResultsIvars::default());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub fn set_rows(&self, rows: Vec<Row>, selected: Option<usize>) {
        *self.ivars().rows.borrow_mut() = rows;
        self.ivars().selected.set(selected);
        self.reveal_selected();
    }

    /// Scroll to the top, then just enough to show the selection. Call
    /// again once the view has its final size (it may still have the old
    /// results' height, even zero, when the rows are set).
    pub fn reveal_selected(&self) {
        self.ivars().offset.set(0.0);
        if let Some(i) = self.selected()
            && self.bounds().size.height >= style::ui().row_height
        {
            self.scroll_to(i);
        }
        self.setNeedsDisplay(true);
    }

    pub fn content_height(&self) -> f64 {
        self.ivars().rows.borrow().iter().map(Row::height).sum()
    }

    pub fn selected(&self) -> Option<usize> {
        self.ivars().selected.get()
    }

    /// Move the selection by `delta` selectable rows, skipping headers, and
    /// scroll it into view.
    pub fn move_selection(&self, delta: isize) {
        let rows = self.ivars().rows.borrow();
        let items: Vec<usize> = rows.iter().enumerate().filter(|(_, r)| matches!(r, Row::Item { .. })).map(|(i, _)| i).collect();
        if items.is_empty() {
            return;
        }
        let pos = self.selected().and_then(|s| items.iter().position(|&i| i == s)).unwrap_or(0) as isize;
        let next = (pos + delta).clamp(0, items.len() as isize - 1) as usize;
        let row = items[next];
        drop(rows);
        self.ivars().selected.set(Some(row));
        self.scroll_to(row);
        self.setNeedsDisplay(true);
    }

    /// Row index of the `n`th item (0-based), skipping headers.
    pub fn nth_item(&self, n: usize) -> Option<usize> {
        let rows = self.ivars().rows.borrow();
        rows.iter().enumerate().filter(|(_, r)| matches!(r, Row::Item { .. })).nth(n).map(|(i, _)| i)
    }

    fn row_top(&self, index: usize) -> f64 {
        self.ivars().rows.borrow().iter().take(index).map(Row::height).sum()
    }

    fn scroll_to(&self, index: usize) {
        let ui = style::ui();
        let top = self.row_top(index);
        let visible = self.bounds().size.height;
        let offset = self.ivars().offset.get();
        // Keep the section header above the first item visible too.
        let header = if index > 0 && matches!(self.ivars().rows.borrow()[index - 1], Row::Header(_)) { ui.header_height } else { 0.0 };
        if top - header < offset {
            self.set_offset(top - header);
        } else if top + ui.row_height > offset + visible {
            self.set_offset(top + ui.row_height - visible);
        }
    }

    fn set_offset(&self, offset: f64) {
        let max = (self.content_height() - self.bounds().size.height).max(0.0);
        self.ivars().offset.set(offset.clamp(0.0, max));
        self.setNeedsDisplay(true);
    }

    fn row_at(&self, y: f64) -> Option<usize> {
        let mut top = -self.ivars().offset.get();
        for (i, row) in self.ivars().rows.borrow().iter().enumerate() {
            let h = row.height();
            if y >= top && y < top + h {
                return matches!(row, Row::Item { .. }).then_some(i);
            }
            top += h;
        }
        None
    }

    fn draw(&self) {
        let ui = style::ui();
        let bounds = self.bounds();
        let width = bounds.size.width;
        let rows = self.ivars().rows.borrow();
        let selected = self.ivars().selected.get();

        let tail = Some(NSLineBreakMode::ByTruncatingTail);
        let title_attrs = style::attrs(&ui.title_font(false), &ui.fg, tail);
        let match_attrs = style::attrs(&ui.title_font(true), &ui.highlight, tail);
        let subtitle_attrs = style::attrs(&ui.subtitle_font(), &ui.dim, Some(NSLineBreakMode::ByTruncatingMiddle));
        let accessory_attrs = style::attrs(&ui.small_font(), &ui.faint, tail);
        let header_attrs = style::attrs(&ui.small_font(), &ui.dim, tail);
        let icon = ui.icon_size;
        let line_h = ui.title_font(false).boundingRectForFont().size.height.ceil().max(16.0);
        let sub_h = ui.subtitle_font().boundingRectForFont().size.height.ceil().max(14.0);

        let mut y = -self.ivars().offset.get();
        for (i, row) in rows.iter().enumerate() {
            let h = row.height();
            if y + h < 0.0 {
                y += h;
                continue;
            }
            if y > bounds.size.height {
                break;
            }
            match row {
                Row::Header(text) => {
                    let label = if ui.terminal { text.to_lowercase() } else { text.clone() };
                    let tw = measure(&label, &header_attrs);
                    let ty = y + h - line_h.min(h) - 3.0;
                    draw_text(&label, NSRect::new(NSPoint::new(12.0, ty), NSSize::new(width - 24.0, line_h)), &header_attrs);
                    if ui.terminal {
                        // ── a faint rule after the section name, like a TUI divider.
                        let ly = (ty + line_h / 2.0).round() + 0.5;
                        ui.faint.setFill();
                        NSBezierPath::fillRect(NSRect::new(NSPoint::new(12.0 + tw + 8.0, ly), NSSize::new((width - tw - 32.0).max(0.0), 1.0)));
                    }
                }
                Row::Item { title, highlights, subtitle, accessory, icon: img } => {
                    let is_sel = selected == Some(i);
                    if is_sel {
                        ui.selection.setFill();
                        let r = NSRect::new(NSPoint::new(0.0, y), NSSize::new(width, h));
                        let radius = if ui.terminal { 5.0 } else { 10.0 };
                        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius).fill();
                        if ui.terminal {
                            // fzf-style pointer bar.
                            ui.accent.setFill();
                            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                                NSRect::new(NSPoint::new(0.0, y + 6.0), NSSize::new(3.0, h - 12.0)),
                                1.5,
                                1.5,
                            )
                            .fill();
                        }
                    }
                    let x0 = if ui.terminal { 14.0 } else { 10.0 };
                    draw_icon(img, NSRect::new(NSPoint::new(x0, y + (h - icon) / 2.0), NSSize::new(icon, icon)));

                    let x = x0 + icon + if ui.terminal { 10.0 } else { 12.0 };
                    let acc_w = if accessory.is_empty() { 0.0 } else { measure(accessory, &accessory_attrs).min(160.0) + 12.0 };
                    let avail = width - x - acc_w - 12.0;
                    let title_str = highlighted(title, highlights, &title_attrs, &match_attrs);
                    let title_w = title_str.size().width.ceil().min(avail);
                    title_str.drawInRect(NSRect::new(NSPoint::new(x, y + (h - line_h) / 2.0), NSSize::new(title_w + 1.0, line_h)));
                    let gap = if ui.terminal { 12.0 } else { 10.0 };
                    let sub_w = avail - title_w - gap;
                    if !subtitle.is_empty() && sub_w > 40.0 {
                        draw_text(subtitle, NSRect::new(NSPoint::new(x + title_w + gap, y + (h - sub_h) / 2.0 + 0.5), NSSize::new(sub_w, sub_h)), &subtitle_attrs);
                    }
                    if !accessory.is_empty() {
                        let w = acc_w - 12.0;
                        draw_text(accessory, NSRect::new(NSPoint::new(width - 12.0 - w, y + (h - sub_h) / 2.0 + 0.5), NSSize::new(w, sub_h)), &accessory_attrs);
                    }
                }
            }
            y += h;
        }
    }
}

/// Title with matched characters emphasised.
fn highlighted(text: &str, hl: &[u32], normal: &style::Attrs, matched: &style::Attrs) -> Retained<NSMutableAttributedString> {
    let out = NSMutableAttributedString::new();
    let mut run = String::new();
    let mut run_hl = false;
    let flush = |run: &mut String, is_hl: bool| {
        if !run.is_empty() {
            out.appendAttributedString(&style::attributed(run, if is_hl { matched } else { normal }));
            run.clear();
        }
    };
    for (i, ch) in text.chars().enumerate() {
        let h = hl.binary_search(&(i as u32)).is_ok();
        if h != run_hl {
            flush(&mut run, run_hl);
            run_hl = h;
        }
        run.push(ch);
    }
    flush(&mut run, run_hl);
    // Single-line tail truncation for the whole string.
    let para = NSMutableParagraphStyle::new();
    para.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    unsafe {
        out.addAttribute_value_range(objc2_app_kit::NSParagraphStyleAttributeName, &para, objc2_foundation::NSRange::new(0, out.length()));
    }
    out
}

fn measure(text: &str, attrs: &style::Attrs) -> f64 {
    unsafe { NSString::from_str(text).sizeWithAttributes(Some(attrs)) }.width.ceil()
}

fn draw_text(text: &str, rect: NSRect, attrs: &style::Attrs) {
    unsafe { NSString::from_str(text).drawInRect_withAttributes(rect, Some(attrs)) };
}

fn draw_icon(icon: &Icon, rect: NSRect) {
    match icon {
        Icon::Image(img) => draw_image(img, rect),
        Icon::Symbol { glyph, tile } => {
            tile.setFill();
            let r = rect.size.width * 0.25;
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, r, r).fill();
            // Fit the glyph inside ~58% of the tile, preserving its aspect ratio.
            let s = glyph.size();
            let k = rect.size.width * 0.58 / s.width.max(s.height).max(1.0);
            let (w, h) = (s.width * k, s.height * k);
            let r = NSRect::new(
                NSPoint::new(rect.origin.x + (rect.size.width - w) / 2.0, rect.origin.y + (rect.size.height - h) / 2.0),
                NSSize::new(w, h),
            );
            draw_image(glyph, r);
        }
    }
}

fn draw_image(img: &NSImage, rect: NSRect) {
    unsafe {
        img.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
            rect,
            NSRect::ZERO,
            NSCompositingOperation::SourceOver,
            1.0,
            true,
            None,
        )
    };
}
