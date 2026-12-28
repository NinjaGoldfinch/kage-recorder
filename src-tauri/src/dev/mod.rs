//! Dev portal backend (`dev.html`). Everything under this module is
//! compiled only with the `devtools` Cargo feature, which is off by
//! default — see `Cargo.toml`. That matters: these commands execute
//! arbitrary SQL, write rows straight past the typed `db` API, delete
//! files, and drive the state machine, none of which belongs in a shipped
//! installer.
//!
//! The portal exists because the backend has outgrown what the app's UI
//! can reach. Most of `state_machine::supervisor`, all of the marker and
//! sample pipeline, and every retention path either need a live League
//! client or need a library that only a real recording session produces.
//! DEVELOPMENT.md §3.3 asked for a fixture replay mode; this is it.

mod dispatch;
mod events;
pub mod fake_server;
mod fixtures_api;
mod info;
mod log_api;
pub mod recording_actions;
mod recording_api;
mod retention_api;
mod seed;
mod simulate;
mod sql;
mod trim;
pub(crate) mod webview;

pub(crate) use dispatch::{dispatch_dev, dispatch_dev_blocking, is_async_dev_command};

// Glob re-exports, not a named list: `#[tauri::command]` expands to the
// function *plus* hidden `__cmd__*` / `__tauri_command_name_*` items that
// `generate_handler!` resolves through the same path, and naming only the
// function leaves those behind in the submodule.
pub use events::*;
pub use fake_server::*;
pub use fixtures_api::*;
pub use info::*;
pub use log_api::*;
pub use recording_actions::*;
pub use recording_api::*;
pub use retention_api::*;
pub use seed::*;
pub use simulate::*;
pub use sql::*;
pub use trim::*;

use std::sync::Mutex;

/// Portal-owned state, managed alongside `AppState`. Kept separate so
/// nothing in the production `AppState` has to know the portal exists.
#[derive(Default)]
pub struct DevState {
    pub(crate) replay: Mutex<Option<simulate::ReplayHandle>>,
    pub(crate) fake_server: Mutex<Option<fake_server::Running>>,
}

/// The portal's own process state, which is not the daemon's and not the
/// library's.
///
/// A global rather than Tauri managed state since WS3.7. The replay handle has
/// to be reachable from a command running in the daemon, which has no
/// `tauri::State` to fetch it from and no `App` to have managed it. It is
/// per-process by nature anyway: a replay is a task this process is running,
/// and the handle is how it gets aborted.
///
/// Behind the `devtools` feature with the rest of this module, so a shipped
/// build carries neither the state nor the commands that reach it.
pub(crate) fn dev_state() -> &'static DevState {
    static STATE: std::sync::OnceLock<DevState> = std::sync::OnceLock::new();
    STATE.get_or_init(DevState::default)
}

/// The window label the portal runs in. Matches
/// `capabilities/devtools.json`.
const PORTAL_LABEL: &str = "devtools";

/// `tray::show_window`, for the player check: a window the close button hid has
/// no other way back that a test can reach. `async`, so that it is called off
/// the main thread, as the tray's Open is.
#[tauri::command]
pub async fn dev_show_window(app: tauri::AppHandle) {
    crate::tray::show_window(&app, None);
}

/// Opens the dev portal, or focuses it if it is already open. Created
/// from Rust rather than JS so the main window doesn't need
/// `core:webview:allow-create-webview-window` in its capability set.
///
/// The main window calls this unconditionally and hides its own button
/// when the call is rejected — in a build without `devtools` this command
/// simply isn't registered, so "is the portal available" needs no second
/// flag to keep in sync.
///
/// `async` on purpose, and load-bearing on Windows. Tauri runs a
/// *synchronous* command on the main thread, which means a sync version of
/// this ran `build()` re-entrantly from inside WebView2's own IPC callback
/// — the Win32 window got created, because that part is synchronous, but
/// the WebView2 controller needs the message loop to pump and never
/// attached. `build()` still returned `Ok`, so the portal came up as a bare
/// white window with no webview in it at all: no page, no context menu,
/// and `open_devtools()` below silently doing nothing. macOS never showed
/// it because WKWebView is created synchronously.
///
/// An async command runs on the async runtime instead, so `build()`
/// dispatches to the event loop from off the main thread and waits for it
/// properly.
#[tauri::command]
pub async fn dev_open_portal(
    app: tauri::AppHandle,
    recording_id: Option<i64>,
) -> Result<(), String> {
    use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

    // The portal routes off `location.hash`, so a target is a fragment. Built
    // here from an **integer** rather than taking a path from the caller:
    // nothing string-shaped then crosses into a URL, and there is no escaping
    // to get wrong.
    let fragment = recording_id
        .map(|id| format!("#/library/{id}"))
        .unwrap_or_default();

    if let Some(existing) = app.get_webview_window(PORTAL_LABEL) {
        existing.show().map_err(|e| e.to_string())?;
        existing.set_focus().map_err(|e| e.to_string())?;
        // Already open, so the fragment has to be pushed rather than built
        // into the URL. `hashchange` is what the portal's router listens on,
        // and assigning the same value fires nothing at all.
        //
        // That is *not* the same as "the panel is already showing that
        // recording", which is what this used to assume. The Library panel's
        // own list moves its selection without touching the hash, so the hash
        // can name 12 while the panel shows 7 — and then this button would
        // assign an identical value, fire nothing, and read as dead. The
        // synthetic event forces the route in exactly that case.
        if !fragment.is_empty() {
            existing
                .eval(format!(
                    "if (location.hash === '{fragment}')                        window.dispatchEvent(new HashChangeEvent('hashchange'));                      else location.hash = '{fragment}';"
                ))
                .map_err(|e| e.to_string())?;
        }
        return Ok(());
    }

    let window = WebviewWindowBuilder::new(
        &app,
        PORTAL_LABEL,
        WebviewUrl::App(format!("dev.html{fragment}").into()),
    )
    .title("Kage — dev portal")
    .inner_size(1280.0, 860.0)
    .min_inner_size(900.0, 600.0)
    .build()
    .map_err(|e| e.to_string())?;

    // Opened with the window rather than left to a right-click. The case
    // that most needs a console is the page failing to load at all, and a
    // blank webview gives you nothing to right-click on — so the portal
    // that cannot explain itself is precisely the one where the inspector
    // is unreachable. Relies on tauri's own `devtools` feature, which this
    // crate's `devtools` feature pulls in (Cargo.toml); a release build
    // has no inspector at all without it.
    window.open_devtools();
    Ok(())
}
