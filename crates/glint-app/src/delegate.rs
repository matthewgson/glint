//! The one Objective-C delegate object: app lifecycle, panel focus, search
//! field edits and status-bar menu actions, all forwarded to the controller.

use objc2::runtime::AnyObject;
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSControlTextEditingDelegate, NSTextFieldDelegate, NSWindowDelegate};
use objc2_foundation::{MainThreadMarker, NSNotification, NSObject, NSObjectProtocol};

use crate::controller;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GlintDelegate"]
    pub struct GlintDelegate;

    unsafe impl NSObjectProtocol for GlintDelegate {}

    unsafe impl NSApplicationDelegate for GlintDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _n: &NSNotification) {
            controller::start(self.mtm(), self);
        }

        /// Opened again (double-clicked in Applications) while running.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            controller::with(|c| c.show());
            false
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _n: &NSNotification) {
            controller::with(|c| c.save());
        }
    }

    unsafe impl NSWindowDelegate for GlintDelegate {
        #[unsafe(method(windowDidResignKey:))]
        fn did_resign_key(&self, _n: &NSNotification) {
            // GLINT_DEBUG_PIN keeps the panel up for screenshots/debugging.
            if !controller::passive_debug() {
                controller::with(|c| c.hide());
            }
        }
    }

    unsafe impl NSControlTextEditingDelegate for GlintDelegate {
        #[unsafe(method(controlTextDidChange:))]
        fn text_did_change(&self, _n: &NSNotification) {
            controller::with(|c| c.on_text_changed());
        }
    }

    unsafe impl NSTextFieldDelegate for GlintDelegate {}

    // Status-bar menu actions.
    impl GlintDelegate {
        #[unsafe(method(showPanel:))]
        fn show_panel(&self, _sender: Option<&AnyObject>) {
            controller::with(|c| c.show());
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            controller::with(|c| c.open_config());
        }

        #[unsafe(method(reloadIndex:))]
        fn reload_index(&self, _sender: Option<&AnyObject>) {
            controller::with(|c| c.reload());
        }

        #[unsafe(method(restartGlint:))]
        fn restart_glint(&self, _sender: Option<&AnyObject>) {
            controller::with(|c| c.restart());
        }
    }
);

impl GlintDelegate {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}
