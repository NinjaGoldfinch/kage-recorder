//! Desktop notifications, the UI's half.
//!
//! **One kind lives here now: `CloseToTray`.** It is about the window, so it
//! belongs to the process that has one. The three about recordings moved to
//! `daemon::notify` in WS3.3, because a notification exists to say what
//! happened while nobody was looking at a window, and the daemon is what is
//! still running then.
//!
//! Like `tray.rs`, this carries **no tests and should never grow any** — it is
//! reachable only from `lib.rs`'s `run()`, which is dead code in a test build
//! and gets stripped, keeping the Win32 GUI import stack out of the `cargo
//! test` binary. The testable half — which notifications are enabled, and
//! whether a one-time notice has fired — lives in `core`.
//!
//! **Everything here is best-effort and must stay that way.** A notification
//! that fails to show is a logged warning, never an error that propagates: it
//! is feedback about a recording, and it must not be able to affect the
//! recording. `?` does not belong in this file.
//!
//! ## What works where
//!
//! - **Windows, installed build.** The plugin sets the notification's
//!   `System.AppUserModel.ID` to the bundle identifier, which Windows resolves
//!   through the Start-menu shortcut the NSIS installer creates. This is the
//!   real path and it can only be checked on an installed build
//!   ([docs/windows-verification.md](../../docs/windows-verification.md)).
//! - **Windows, `cargo run` / `tauri dev`.** The plugin detects an exe under
//!   `target/debug` or `target/release` and deliberately *skips* the AUMID, so
//!   a toast may appear unattributed or not at all. Not a bug, and not worth
//!   working around.
//! - **macOS dev.** The plugin sets the application to `com.apple.Terminal`,
//!   so notifications do appear, attributed to Terminal. That makes the wiring
//!   testable here even though the Windows presentation cannot be.
//!
//! **Display-only, by design.** Nothing here promises that clicking a toast
//! does anything — the tray icon is the way back into the app.
//!
//! The blocker is the plugin, not, as this comment used to claim, the lack of
//! a COM notification activator CLSID. A CLSID is only needed to activate an
//! app that *isn't running*; `ToastNotification.Activated` is an in-process
//! handler and needs none, and this app is always running. But
//! `tauri-plugin-notification`'s Actions API is mobile-only, and its desktop
//! path discards the `NotificationHandle` — the object carrying activation
//! events — inside a spawned task, so there is nothing to subscribe to.
//! Full reasoning, and why bypassing the plugin was judged not worth it:
//! DEVELOPMENT.md's "Notifications" section.

use crate::core::{self, Ctx, NotifyKind};
use crate::ui::link::DaemonLink;
use crate::warn;
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

/// Shows a notification if the user's preferences allow that kind.
///
/// Reads the preferences per call rather than caching them: they are two
/// SQLite reads on a path that fires a handful of times per game, and a cache
/// would go stale the moment the settings form was touched.
pub(crate) fn notify(app: &AppHandle, ctx: &Ctx, kind: NotifyKind, title: &str, body: &str) {
    if !core::notification_prefs(ctx).allows(kind) {
        return;
    }
    show(app, title, body);
}

/// Shows the one-time "still running in the tray" notice, at most once ever.
///
/// The first time the window is closed the app appears to have quit while it
/// is in fact still recording. Saying so once is the difference between a
/// feature and a bug report.
///
/// The mark goes through the recorder, because this process's connection to
/// the library is read-only. Call it only while one is connected.
pub(crate) fn close_to_tray_notice(app: &AppHandle, ctx: Arc<Ctx>) {
    if core::notice_seen(&ctx, core::NOTICE_CLOSE_TO_TRAY_KEY) {
        return;
    }
    // Marked before showing, not after: if the notification backend is broken
    // we would otherwise retry on every single close forever.
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let args = serde_json::json!({ "key": core::NOTICE_CLOSE_TO_TRAY_KEY, "value": "1" });
        if let Err(e) = app.state::<DaemonLink>().call("set_ui_pref", args).await {
            warn!("notify", "could not record the notice as seen: {e}");
        }
        notify(
            &app,
            &ctx,
            NotifyKind::CloseToTray,
            "Kage is still running",
            "It stays in the tray and keeps recording your games. Quit from the tray icon to stop it.",
        );
    });
}

fn show(app: &AppHandle, title: &str, body: &str) {
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        warn!("notify", "could not show a notification: {e}");
    }
}
