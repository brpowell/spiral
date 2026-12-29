//! Keeps Spiral from quitting in the middle of a burn, which would ruin the disc without a word.
//!
//! Every way out that can be refused ends up here. The main window then asks the user, and quits
//! once they agree and the burn has stopped.

use tauri::{AppHandle, Emitter};

use crate::cd::burn::job;

const QUIT_HELD_EVENT: &str = "cd-burn-quit-held";

/// Whether quitting has to wait. If so, the main window has been told to ask the user.
pub fn holds_quit(app: &AppHandle) -> bool {
    if !job::is_active() {
        return false;
    }
    if let Err(err) = app.emit_to("main", QUIT_HELD_EVENT, ()) {
        eprintln!("quit guard: emit failed: {err}");
    }
    true
}

/// Cmd+Q, Quit in the Dock and logging out all end the app through AppKit, past the window's
/// close handler. AppKit first asks the app delegate, but tao's doesn't answer, so teach it to.
#[cfg(target_os = "macos")]
pub fn install(app: &AppHandle) {
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{msg_send, sel, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    use std::sync::OnceLock;

    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// `NSTerminateCancel` and `NSTerminateNow`.
    const CANCEL: usize = 0;
    const NOW: usize = 1;

    extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        match APP.get() {
            Some(app) if holds_quit(app) => CANCEL,
            _ => NOW,
        }
    }

    let _ = APP.set(app.clone());
    let Some(main_thread) = MainThreadMarker::new() else {
        eprintln!("quit guard: not installed off the main thread");
        return;
    };
    let application = NSApplication::sharedApplication(main_thread);
    let delegate: *mut AnyObject = unsafe { msg_send![&application, delegate] };
    let Some(delegate) = (unsafe { delegate.as_ref() }) else {
        eprintln!("quit guard: the app has no delegate");
        return;
    };
    let class: &AnyClass = delegate.class();
    // An unsigned integer from (self, selector, sender).
    let added = unsafe {
        let should_terminate: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize =
            should_terminate;
        let imp: Imp = std::mem::transmute(should_terminate);
        objc2::ffi::class_addMethod(
            (class as *const AnyClass).cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            c"Q@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        eprintln!("quit guard: tao answers applicationShouldTerminate itself now");
    }
}
