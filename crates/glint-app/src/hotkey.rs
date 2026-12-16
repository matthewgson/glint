//! System-wide hotkey via Carbon's `RegisterEventHotKey`.
//!
//! Still the right tool on macOS 26: it needs no Accessibility permission,
//! costs nothing while idle (no event tap), and delivers on the main thread.

use std::ffi::c_void;
use std::ptr;

use glint_core::hotkey::Hotkey;

type OSStatus = i32;
type EventTargetRef = *mut c_void;
type EventHandlerCallRef = *mut c_void;
type EventRef = *mut c_void;
type EventHandlerRef = *mut c_void;
type EventHotKeyRef = *mut c_void;
type EventHandlerUPP = extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
const SIGNATURE: u32 = u32::from_be_bytes(*b"GLNT");

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandlerUPP,
        num_types: u32,
        list: *const EventTypeSpec,
        user_data: *mut c_void,
        out_ref: *mut EventHandlerRef,
    ) -> OSStatus;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: EventTargetRef,
        options: u32,
        out_ref: *mut EventHotKeyRef,
    ) -> OSStatus;
    fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> OSStatus;
}

static mut CALLBACK: Option<fn()> = None;

extern "C" fn on_hotkey(_: EventHandlerCallRef, _: EventRef, _: *mut c_void) -> OSStatus {
    // SAFETY: written once on the main thread before any hotkey can fire;
    // Carbon delivers hotkey events on the main thread.
    if let Some(cb) = unsafe { CALLBACK } {
        cb();
    }
    0
}

pub struct Registration {
    hot_key: EventHotKeyRef,
}

impl Drop for Registration {
    fn drop(&mut self) {
        unsafe { UnregisterEventHotKey(self.hot_key) };
    }
}

/// Must be called on the main thread. Only one hotkey is supported (all Glint needs).
pub fn register(hotkey: Hotkey, callback: fn()) -> Result<Registration, String> {
    unsafe {
        CALLBACK = Some(callback);
        static mut INSTALLED: bool = false;
        if !INSTALLED {
            let spec = EventTypeSpec { event_class: K_EVENT_CLASS_KEYBOARD, event_kind: K_EVENT_HOT_KEY_PRESSED };
            let status = InstallEventHandler(GetApplicationEventTarget(), on_hotkey, 1, &spec, ptr::null_mut(), ptr::null_mut());
            if status != 0 {
                return Err(format!("InstallEventHandler failed ({status})"));
            }
            INSTALLED = true;
        }
        let mut hot_key = ptr::null_mut();
        let status = RegisterEventHotKey(
            hotkey.key_code,
            hotkey.modifiers,
            EventHotKeyID { signature: SIGNATURE, id: 1 },
            GetApplicationEventTarget(),
            0,
            &mut hot_key,
        );
        if status != 0 {
            return Err(format!(
                "couldn't register the hotkey (error {status}); another app is probably using it"
            ));
        }
        Ok(Registration { hot_key })
    }
}
