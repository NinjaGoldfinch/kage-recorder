//! Hides the main window's page while the window is away.
//!
//! WebView2 leaves it to its host to say that nobody can see the page: until
//! the controller's `IsVisible` is cleared, a minimised window's page stays
//! `visible` and plays on. Hiding the webview (not the window) clears it, and
//! the page then hears `visibilitychange`. The other webviews follow their own
//! toolkit, so nothing is done for them.
//!
//! The answer is read from the window and the controller each time rather than
//! remembered. A failed `hide()` or `show()` is not reported to the caller, and
//! a remembered "shown" would then leave a blank window for good.
//!
//! **No tests live in this file, and none should**, for the reason `tray.rs`
//! gives: naming a `tauri` window type from the test binary stops it loading on
//! Windows (`comctl32.dll`). The decision is `core::page_change`.

use crate::{core, warn};
use tauri::{AppHandle, Manager, WebviewWindow};

/// Brings the page's visibility in line with the window's. Called whenever the
/// window may have been minimised, restored, hidden or shown.
pub(crate) fn follow_window(app: &AppHandle) {
    if !cfg!(windows) {
        return;
    }
    let handle = app.clone();
    // On the main thread, so that reads and writes happen in one order, and
    // because the controller can only be asked there.
    let queued = app.run_on_main_thread(move || apply(&handle));
    if let Err(e) = queued {
        warn!("ui", "could not follow the window's visibility: {e}");
    }
}

fn apply(app: &AppHandle) {
    let Some(window) = app.get_webview_window(crate::MAIN_WINDOW_LABEL) else {
        return;
    };
    let (Ok(visible), Ok(minimised)) = (window.is_visible(), window.is_minimized()) else {
        warn!("ui", "could not read the window's state");
        return;
    };
    let change = match page_shown(&window) {
        Some(shown) => core::page_change(shown, visible, minimised),
        // Unknown, so make whichever call the window's state asks for.
        None => core::page_change(true, visible, minimised)
            .or_else(|| core::page_change(false, visible, minimised)),
    };
    let Some(wanted) = change else {
        return;
    };

    let webview: &tauri::Webview = window.as_ref();
    let called = if wanted {
        webview.show()
    } else {
        webview.hide()
    };
    if let Err(e) = called {
        warn!("ui", "could not set the page's visibility: {e}");
    }
    if page_shown(&window).is_some_and(|shown| shown != wanted) {
        // The next event finds the difference and tries again.
        warn!(
            "ui",
            "the page did not become {}",
            if wanted { "visible" } else { "hidden" }
        );
    }

    // Hiding the page can take the keyboard focus from it. It is given back
    // only to a window that is in front, never taken from another application.
    // A window activated after this is handled by wry's own `WM_SETFOCUS`.
    if wanted
        && is_foreground(&window)
        && let Err(e) = webview.set_focus()
    {
        warn!("ui", "could not give the page the focus: {e}");
    }
}

/// The controller's `IsVisible`, or `None` if it could not be read. Answers at
/// once only on the main thread.
#[cfg(windows)]
fn page_shown(window: &WebviewWindow) -> Option<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    window
        .with_webview(move |webview| {
            let mut shown = Default::default();
            // SAFETY: a getter on a live controller, on the thread that owns it.
            let read = unsafe { webview.controller().IsVisible(&mut shown) };
            let _ = tx.send(read.ok().map(|()| shown.as_bool()));
        })
        .ok()?;
    rx.try_recv().ok().flatten()
}

#[cfg(not(windows))]
fn page_shown(_window: &WebviewWindow) -> Option<bool> {
    None
}

/// Whether the window is the one in front. Not `is_focused()`, which turns
/// false once the webview inside the window holds the focus.
#[cfg(windows)]
fn is_foreground(window: &WebviewWindow) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: takes nothing and only returns a handle.
    let front = unsafe { GetForegroundWindow() };
    // Compared as raw pointers: Tauri's `HWND` is from its own `windows`.
    window.hwnd().is_ok_and(|hwnd| hwnd.0 == front.0)
}

#[cfg(not(windows))]
fn is_foreground(_window: &WebviewWindow) -> bool {
    false
}
