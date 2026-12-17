//! Talking to other apps: the selected text (Accessibility), synthetic ⌘C /
//! ⌘V (Quartz events), and the pasteboard.
//!
//! Reading another app's selection and pressing keys in it need the
//! Accessibility permission (System Settings › Privacy & Security ›
//! Accessibility). Without it Glint still copies; you paste yourself.

use std::ffi::c_void;
use std::ptr;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSRunningApplication, NSWorkspace};
use objc2_foundation::{NSArray, NSData, NSNumber, NSString};

type CFTypeRef = *const c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> bool;
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementCopyAttributeValue(element: CFTypeRef, attribute: CFTypeRef, value: *mut CFTypeRef) -> i32;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    static kAXTrustedCheckOptionPrompt: CFTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceCreate(state: i32) -> CFTypeRef;
    fn CGEventCreateKeyboardEvent(source: CFTypeRef, key: u16, down: bool) -> CFTypeRef;
    fn CGEventSetFlags(event: CFTypeRef, flags: u64);
    fn CGEventPost(tap: u32, event: CFTypeRef);
}

const COMBINED_SESSION_STATE: i32 = 0;
const SESSION_EVENT_TAP: u32 = 1;
const FLAG_COMMAND: u64 = 0x0010_0000;
pub const KEY_C: u16 = 8;
pub const KEY_V: u16 = 9;

/// Whether Glint may read other apps' selections and press keys. With
/// `prompt`, macOS asks for the permission (once) if it is missing.
pub fn trusted(prompt: bool) -> bool {
    unsafe {
        if !prompt {
            return AXIsProcessTrusted();
        }
        let key: &NSString = &*kAXTrustedCheckOptionPrompt.cast::<NSString>();
        let yes = NSNumber::new_bool(true);
        let dict = objc2_foundation::NSDictionary::<NSString, AnyObject>::from_slices(&[key], &[&*yes as &AnyObject]);
        AXIsProcessTrustedWithOptions(Retained::as_ptr(&dict).cast())
    }
}

/// The text selected in the focused app, via Accessibility. Blocks for at
/// most ~0.2 s (an app that doesn't answer): call off the main thread.
pub fn selected_text() -> Option<String> {
    if !trusted(false) {
        return None;
    }
    unsafe {
        let system = AXUIElementCreateSystemWide();
        AXUIElementSetMessagingTimeout(system, 0.2);
        let focused = copy_attr(system, "AXFocusedUIElement");
        CFRelease(system);
        let focused = focused?;
        let value = copy_attr(focused, "AXSelectedText");
        CFRelease(focused);
        let value = value?;
        if CFGetTypeID(value) != CFStringGetTypeID() {
            CFRelease(value);
            return None;
        }
        // Toll-free bridged; takes over the +1 from Copy.
        let s: Retained<NSString> = Retained::from_raw(value as *mut NSString)?;
        let s = s.to_string();
        (!s.trim().is_empty()).then_some(s)
    }
}

unsafe fn copy_attr(element: CFTypeRef, name: &str) -> Option<CFTypeRef> {
    let attr = NSString::from_str(name);
    let mut out: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(element, Retained::as_ptr(&attr).cast(), &mut out) };
    (err == 0 && !out.is_null()).then_some(out)
}

/// Press ⌘`key` in the frontmost app.
pub fn press_cmd(key: u16) {
    unsafe {
        let source = CGEventSourceCreate(COMBINED_SESSION_STATE);
        for down in [true, false] {
            let ev = CGEventCreateKeyboardEvent(source, key, down);
            if ev.is_null() {
                continue;
            }
            CGEventSetFlags(ev, FLAG_COMMAND);
            CGEventPost(SESSION_EVENT_TAP, ev);
            CFRelease(ev);
        }
        if !source.is_null() {
            CFRelease(source);
        }
    }
}

/// The app in front (where the selection is and where a paste goes).
pub fn frontmost_app() -> Option<Retained<NSRunningApplication>> {
    NSWorkspace::sharedWorkspace().frontmostApplication()
}

/// Everything on the pasteboard, to put back after borrowing it.
pub struct Snapshot(Vec<Vec<(Retained<NSString>, Retained<NSData>)>>);

pub fn snapshot(pb: &NSPasteboard) -> Snapshot {
    let mut items = Vec::new();
    for item in pb.pasteboardItems().iter().flat_map(|a| a.to_vec()) {
        let mut v = Vec::new();
        for t in item.types().to_vec() {
            if let Some(d) = item.dataForType(&t) {
                v.push((t, d));
            }
        }
        items.push(v);
    }
    Snapshot(items)
}

pub fn restore(pb: &NSPasteboard, snap: &Snapshot) {
    pb.clearContents();
    let items: Vec<Retained<NSPasteboardItem>> = snap
        .0
        .iter()
        .map(|types| {
            let item = NSPasteboardItem::new();
            for (t, d) in types {
                item.setData_forType(d, t);
            }
            item
        })
        .collect();
    if !items.is_empty() {
        let objs: Vec<&objc2::runtime::ProtocolObject<dyn objc2_app_kit::NSPasteboardWriting>> =
            items.iter().map(|i| objc2::runtime::ProtocolObject::from_ref(&**i)).collect();
        pb.writeObjects(&NSArray::from_slice(&objs));
    }
}
