//! Keeps Windows from shutting down, restarting or signing out over a burn, which would cost the
//! disc. macOS asks through [`quit_guard`](crate::quit_guard) instead.
//!
//! Windows shows its own screen with our reason on it, where the user can wait or go on anyway.
//! It only listens to an app with a visible window, and only takes a reason from the thread that
//! made the window, so all of this happens on the main thread.

use tauri::AppHandle;

/// Holds off the end of the Windows session until dropped. Does nothing on other systems.
pub struct SessionHold {
    #[cfg(target_os = "windows")]
    app: AppHandle,
    #[cfg(target_os = "windows")]
    id: usize,
}

impl SessionHold {
    /// `reason` is what Windows shows the user, in their language.
    #[cfg(target_os = "windows")]
    pub fn new(app: &AppHandle, reason: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tauri::Manager;

        static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let (handle, reason) = (app.clone(), windows::core::HSTRING::from(reason));
        // Not worth giving up the burn for.
        let asked = app.run_on_main_thread(move || {
            // One of the two is on screen: skin mode hides the main window.
            let windows = ["main", "skin-mode"]
                .into_iter()
                .filter_map(|label| handle.get_webview_window(label)?.hwnd().ok())
                // Tauri's handle type is from another version of the crate.
                .map(|window| windows::Win32::Foundation::HWND(window.0))
                .collect();
            windows_hold::take(id, reason, windows);
        });
        if let Err(err) = asked {
            eprintln!("cd burn: can't hold off a shutdown: {err}");
        }
        Self {
            app: app.clone(),
            id,
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn new(_app: &AppHandle, _reason: &str) -> Self {
        Self {}
    }
}

#[cfg(target_os = "windows")]
impl Drop for SessionHold {
    fn drop(&mut self) {
        let id = self.id;
        if let Err(err) = self
            .app
            .run_on_main_thread(move || windows_hold::release(id))
        {
            eprintln!("cd burn: can't let go of the shutdown: {err}");
        }
    }
}

/// Whether to answer "no" to `WM_QUERYENDSESSION` with these flags in its `lParam`. Not when
/// Windows says it won't wait for anyone.
#[cfg(any(target_os = "windows", test))]
fn refuses(flags: isize) -> bool {
    /// `ENDSESSION_CRITICAL`. The flags can be combined.
    const CRITICAL: isize = 0x4000_0000;
    flags & CRITICAL == 0
}

/// Everything in here runs on the thread that made the windows.
#[cfg(target_os = "windows")]
mod windows_hold {
    use std::cell::RefCell;

    use windows::core::HSTRING;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindowVisible, WM_NCDESTROY, WM_QUERYENDSESSION, WM_SHOWWINDOW,
    };

    /// Tells our window procedure from others on the same window.
    const SUBCLASS_ID: usize = 0x5350_4344;

    struct Hold {
        id: usize,
        reason: HSTRING,
        windows: Vec<HWND>,
    }

    thread_local! {
        static HOLD: RefCell<Option<Hold>> = const { RefCell::new(None) };
    }

    pub fn take(id: usize, reason: HSTRING, windows: Vec<HWND>) {
        // A burn that just ended may not have got to this yet.
        if let Some(old) = HOLD.take() {
            let_go(&old);
        }
        HOLD.set(Some(Hold {
            id,
            reason,
            windows: windows.clone(),
        }));
        for window in windows {
            if !unsafe { SetWindowSubclass(window, Some(window_proc), SUBCLASS_ID, 0) }.as_bool() {
                eprintln!("cd burn: can't answer a shutdown for a window");
                continue;
            }
            if unsafe { IsWindowVisible(window) }.as_bool() {
                give_reason(window);
            }
        }
    }

    /// Does nothing if a later burn holds the session now.
    pub fn release(id: usize) {
        let ours = HOLD.with_borrow_mut(|hold| hold.take_if(|hold| hold.id == id));
        if let Some(hold) = ours {
            let_go(&hold);
        }
    }

    fn let_go(hold: &Hold) {
        for &window in &hold.windows {
            // Fails if the window is gone or never had a reason, and then there is nothing to do.
            unsafe {
                let _ = RemoveWindowSubclass(window, Some(window_proc), SUBCLASS_ID);
                let _ = ShutdownBlockReasonDestroy(window);
            }
        }
    }

    fn give_reason(window: HWND) {
        let reason = HOLD.with_borrow(|hold| hold.as_ref().map(|hold| hold.reason.clone()));
        if let Some(reason) = reason {
            if let Err(err) = unsafe { ShutdownBlockReasonCreate(window, &reason) } {
                eprintln!("cd burn: can't give a reason to hold off a shutdown: {err}");
            }
        }
    }

    /// On a window only while a burn is active.
    unsafe extern "system" fn window_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        match message {
            WM_QUERYENDSESSION if super::refuses(lparam.0) => return LRESULT(0),
            // Entering or leaving skin mode: the reason moves to the window on screen.
            WM_SHOWWINDOW if wparam.0 != 0 => give_reason(window),
            WM_SHOWWINDOW => {
                let _ = ShutdownBlockReasonDestroy(window);
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(window, Some(window_proc), SUBCLASS_ID);
            }
            _ => {}
        }
        DefSubclassProc(window, message, wparam, lparam)
    }

    #[cfg(test)]
    mod tests {
        use windows::core::{w, PWSTR};
        use windows::Win32::System::Shutdown::ShutdownBlockReasonQuery;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, ShowWindow, ENDSESSION_CRITICAL,
            ENDSESSION_LOGOFF, SW_HIDE, SW_SHOWNA, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
        };

        use super::*;

        struct TestWindow(HWND);

        impl TestWindow {
            fn new(visible: bool) -> Self {
                let window = unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE::default(),
                        w!("STATIC"),
                        w!("Spiral test"),
                        WS_OVERLAPPEDWINDOW,
                        0,
                        0,
                        100,
                        100,
                        None,
                        None,
                        None,
                        None,
                    )
                }
                .unwrap();
                let window = Self(window);
                if visible {
                    window.show(true);
                }
                window
            }

            fn show(&self, visible: bool) {
                let _ = unsafe { ShowWindow(self.0, if visible { SW_SHOWNA } else { SW_HIDE }) };
            }

            /// What Windows gets to hear when it asks whether the session may end.
            fn lets_session_end(&self, flags: u32) -> bool {
                let flags = LPARAM(flags as isize);
                unsafe { SendMessageW(self.0, WM_QUERYENDSESSION, None, Some(flags)) }.0 != 0
            }

            fn reason(&self) -> Option<String> {
                let mut buffer = [0u16; 256];
                let mut length = buffer.len() as u32;
                let text = PWSTR(buffer.as_mut_ptr());
                unsafe { ShutdownBlockReasonQuery(self.0, Some(text), &mut length) }.ok()?;
                Some(unsafe { text.to_string() }.unwrap())
            }
        }

        impl Drop for TestWindow {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }

        #[test]
        fn holds_the_session_until_released() {
            let window = TestWindow::new(true);
            assert!(window.lets_session_end(0));

            take(1, "Burning".into(), vec![window.0]);
            assert_eq!(window.reason().as_deref(), Some("Burning"));
            assert!(!window.lets_session_end(0));
            assert!(!window.lets_session_end(ENDSESSION_LOGOFF));
            assert!(window.lets_session_end(ENDSESSION_CRITICAL));

            release(1);
            assert_eq!(window.reason(), None);
            assert!(window.lets_session_end(0));
        }

        #[test]
        fn the_reason_moves_to_the_window_on_screen() {
            let (main, skin) = (TestWindow::new(true), TestWindow::new(false));
            take(1, "Burning".into(), vec![main.0, skin.0]);
            assert_eq!(
                (main.reason().is_some(), skin.reason().is_some()),
                (true, false)
            );

            skin.show(true);
            main.show(false);
            assert_eq!(
                (main.reason().is_some(), skin.reason().is_some()),
                (false, true)
            );
            release(1);
            assert_eq!(skin.reason(), None);
        }

        #[test]
        fn a_late_release_leaves_the_next_burn_alone() {
            let window = TestWindow::new(true);
            take(1, "First".into(), vec![window.0]);
            take(2, "Second".into(), vec![window.0]);
            release(1);
            assert_eq!(window.reason().as_deref(), Some("Second"));
            assert!(!window.lets_session_end(0));
            release(2);
            assert!(window.lets_session_end(0));
        }

        #[test]
        fn a_window_can_close_during_a_burn() {
            let window = TestWindow::new(true);
            take(1, "Burning".into(), vec![window.0]);
            drop(window);
            release(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::refuses;

    #[test]
    fn refuses_unless_windows_wont_wait() {
        const CLOSE_APP: isize = 0x1;
        const CRITICAL: isize = 0x4000_0000;
        const LOGOFF: isize = 0x8000_0000;
        for flags in [0, CLOSE_APP, LOGOFF, LOGOFF | CLOSE_APP] {
            assert!(refuses(flags), "{flags:#x}");
        }
        for flags in [CRITICAL, CRITICAL | LOGOFF, CRITICAL | CLOSE_APP] {
            assert!(!refuses(flags), "{flags:#x}");
        }
        // The flags are 32 bits wide, and the top one may arrive as a sign.
        assert!(refuses(0x8000_0000_u32 as i32 as isize));
    }
}
