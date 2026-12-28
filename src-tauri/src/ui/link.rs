//! The UI's connection to the daemon, and the two commands that expose it to
//! the webview. WS3 task 3.4.
//!
//! `client` is the protocol half: reply routing, reconnect, skew refusal.
//! This is what hangs it off a Tauri app, so the frontend can reach the daemon
//! without knowing a pipe exists.
//!
//! `quit_app` is the third command: Quit, which only this process can run,
//! because it has to work when there is no recorder to ask.
//!
//! ## Two commands, not thirty
//!
//! `rpc_call` forwards a name and a JSON blob, exactly as `rpc` did when the
//! commands ran in this process. The frontend's transport changes which
//! function it calls and nothing else: the wire shape, the argument spelling
//! and the error strings are the ones `core::dispatch` already produced, so
//! every view keeps working across the move.
//!
//! `rpc_subscribe` is how the webview learns what happened. It does not return
//! a stream: it asks for the current snapshot, and everything after that
//! arrives as the `event` the contract already defines. A window that has just
//! opened therefore does exactly what a reconnecting client does, which is the
//! shape WS2.4 chose the snapshot for.
//!
//! ## The daemon is started, not required
//!
//! `daemon::spawn::connect_or_start` is the connect factory, so a UI launched
//! on a machine with no daemon starts one rather than showing an error. That
//! is the recovery path rather than the normal one: after WS3.5 the Run key
//! starts a daemon at login and this only fires when someone has quit it, it
//! crashed, or this is a first launch.
//!
//! ## No tests live in this file, and none should
//!
//! It names `AppHandle`, `Emitter` and `Manager`, and is reachable only from
//! `lib.rs`'s `run()`, which is dead code in a `cargo test` build and gets
//! stripped. That is what keeps Tauri's Wry window machinery, and with it the
//! whole Win32 GUI import stack, out of the test binary: a `cargo test` binary
//! carries no application manifest, so Windows resolves `comctl32.dll` to the
//! v5 side-by-side assembly and the binary dies at load with
//! `STATUS_ENTRYPOINT_NOT_FOUND` before running anything. `tray.rs` carries the
//! same warning and `state_machine::supervisor` documents the incident.
//!
//! What is worth testing is either side of this file and already is: the
//! protocol and the reconnect are `client`'s tests, against a real server; the
//! routing is `src/lib/transport/pipe.test.ts`. What is left here is the part
//! that needs a window, which is what `docs/windows-verification.md` is for.
//!
//! ## What the UI no longer has
//!
//! No supervisor, no capture backend, no watchers. `lib.rs` used to build all
//! three; killing the window used to kill them with it, which is the whole
//! thing WS3 exists to end. What is left in this process is the window, the
//! tray, the shell commands, and this.

use std::sync::Arc;

use serde_json::Value;
use tauri::{Emitter, Manager};

use crate::contract::snapshot::Snapshot;
use crate::daemon::spawn;
use crate::ui::client::{self, Client, FromDaemon, Health, Places, health_payload};
use crate::ui::quit;
use crate::{info, warn};

/// How many events can be queued for the webview before the reader is
/// considered wedged.
///
/// The daemon's own broadcast is already bounded, and this is the second half
/// of the same argument: a window that has stopped reading must not be able to
/// grow this process's memory while a game is being recorded. A UI that falls
/// behind gets a `Lagged` frame and re-`hello`s, which is the same recovery the
/// daemon's subscribers use.
const EVENT_QUEUE: usize = 256;

/// Managed state: the handle the commands below call through.
pub struct DaemonLink {
    client: Client,
    endpoint: std::path::PathBuf,
    places: Places,
    /// The last snapshot the daemon sent, kept for windows that open later.
    ///
    /// The daemon answers `hello` with one, so the connection has a snapshot
    /// from the moment it is made. A second window opening an hour later missed
    /// that handshake, and re-`hello`ing a live connection to serve it would
    /// drop the first window's subscription. Remembering the last one costs a
    /// few hundred bytes and makes a new window's first paint identical to a
    /// reconnecting client's.
    latest: Arc<tokio::sync::Mutex<Option<Snapshot>>>,
}

impl DaemonLink {
    /// Connects, and keeps connecting, for the life of the process.
    ///
    /// Returns immediately. The first `rpc_call` may well land while the
    /// connection is still being made, which is why `Client::call` answers
    /// `Disconnected` rather than blocking: a window opening during a daemon
    /// restart should render its empty state and recover on the next event.
    pub fn connect(
        app: &tauri::AppHandle,
        endpoint: std::path::PathBuf,
        places: Places,
    ) -> DaemonLink {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<FromDaemon>(EVENT_QUEUE);
        let latest: Arc<tokio::sync::Mutex<Option<Snapshot>>> = Arc::default();

        // Every topic. The main window renders recording state, the LCU strip,
        // the library and the update badge, and the daemon's own lifecycle is
        // what tells it the connection is going away on purpose rather than
        // dying. Narrowing this is a per-window decision nothing has asked for.
        let topics = vec![
            crate::contract::events::Topic::Recording,
            crate::contract::events::Topic::Lcu,
            crate::contract::events::Topic::Library,
            crate::contract::events::Topic::Update,
            crate::contract::events::Topic::Cloud,
            crate::contract::events::Topic::Daemon,
        ];

        // **Entered, because `setup` is not inside a runtime.**
        //
        // `client::spawn` calls `tokio::spawn`, which panics with "there is no
        // reactor running" unless a runtime is entered on the calling thread.
        // Tauri's `setup` hook runs on the main thread before any of that, so
        // the UI aborted on every single launch: the window never appeared and
        // the process died a few milliseconds after writing its first log line.
        //
        // `client` stays runtime-agnostic on purpose — it is a protocol client,
        // and which runtime it runs on is the caller's business, exactly as
        // `daemon::rpc::serve` is called from inside the daemon's. This is the
        // caller doing its half.
        let runtime = tauri::async_runtime::handle();
        let _entered = runtime.inner().enter();
        let probed = endpoint.clone();
        let client = client::spawn(
            move || {
                let endpoint = endpoint.clone();
                async move { spawn::connect_or_start(&endpoint).await }
            },
            topics,
            tx,
        );

        // One task draining the loop's output into Tauri events. The webview is
        // the only consumer, and it gets the same `event` channel the contract
        // already defines, so a view that was listening before the split keeps
        // working after it.
        let app = app.clone();
        let store = Arc::clone(&latest);
        let shown = places.clone();
        tauri::async_runtime::spawn(async move {
            while let Some(message) = rx.recv().await {
                if quit::is_failure(&message) {
                    end_if_unseen(&app);
                }
                match message {
                    FromDaemon::Snapshot(snapshot) => {
                        // A fresh handshake replaces the frontend's world, so
                        // it goes out on its own channel rather than as one
                        // more event: a client that treated it as an event
                        // would apply it in order rather than instead.
                        if let Err(e) = app.emit(SNAPSHOT_EVENT, &*snapshot) {
                            warn!("ui", "failed to emit a snapshot: {e}");
                        }
                        *store.lock().await = Some(*snapshot);
                    }
                    FromDaemon::Event(event) => {
                        // The tray is in the daemon, so its Open and Settings
                        // arrive here rather than as a menu callback. Handled
                        // before the relays because it is a request rather than
                        // news: nothing downstream needs to see it.
                        if let crate::contract::events::Event::ShowUi { view } = &event {
                            crate::tray::show_window(&app, view.as_deref());
                            continue;
                        }
                        // **A daemon that left on purpose must not be replaced.**
                        //
                        // Losing the connection normally means the recorder
                        // crashed, and the right answer is the one WS3.8 built:
                        // say so, start another, reconnect. That answer is
                        // exactly wrong when the recorder was *asked* to stop.
                        // Tray Quit stopped the daemon and this process started
                        // a fresh one seconds later, so the app could not be
                        // quit from its own tray at all.
                        //
                        // The daemon has always said which it was. Nothing read
                        // it until now.
                        //
                        // `Update` exits for a second reason on top of that
                        // one: the installer is about to replace the binary
                        // this process is running from, and a UI still holding
                        // it open, or spawning a daemon out of it mid-install,
                        // is a good way to make an install fail.
                        //
                        // `Error` deliberately falls through to the reconnect.
                        // Nobody asked for that shutdown, so the strip saying
                        // "the recorder is not running" is the truth, and
                        // starting another is worth trying.
                        if let crate::contract::events::Event::DaemonShuttingDown { reason } =
                            &event
                        {
                            use crate::contract::events::ShutdownReason;
                            if matches!(reason, ShutdownReason::Quit | ShutdownReason::Update) {
                                info!(
                                    "ui",
                                    "the recorder is stopping ({reason:?}); closing this window too"
                                );
                                // Or the connect loop could start a recorder
                                // before the process has ended.
                                spawn::hold_starts().keep();
                                end_process(&app);
                                continue;
                            }
                        }
                        // The v1 channels first, because the views that listen
                        // on them have not been rewritten yet.
                        relay_legacy(&app, &event);
                        if let Err(e) = app.emit(crate::CONTRACT_EVENT, &event) {
                            warn!("ui", "failed to emit a contract event: {e}");
                        }
                    }
                    // Already judged above.
                    FromDaemon::StartFailed => {}
                    FromDaemon::Health(health) => {
                        info!("ui", "daemon connection: {health:?}");
                        if health == Health::Connected {
                            spawn::session_connected();
                        }
                        let payload = health_payload(&health, &shown);
                        if let Err(e) = app.emit(HEALTH_EVENT, payload) {
                            warn!("ui", "failed to emit connection health: {e}");
                        }
                    }
                }
            }
        });

        DaemonLink {
            client,
            endpoint: probed,
            places,
            latest,
        }
    }
}

/// Ends this process, and only this one.
///
/// Called on the main thread too, so it must not touch the `Starter` lock
/// (`hold_starts`, `running`, `recorder_about`, `session_connected`): that is
/// held for a whole process launch. Only async code takes a hold.
pub(crate) fn end_process(app: &tauri::AppHandle) {
    // `exit` rather than closing the last window: `RunEvent::ExitRequested`
    // vetoes `code: None`, and an explicit exit arrives as `Some(_)`.
    app.exit(0);
}

/// Ends a process with no visible window when the recorder has failed, because
/// with no recorder there is no tray icon either.
///
/// Decided on the main thread, so that it is ordered against the close handler.
fn end_if_unseen(app: &tauri::AppHandle) {
    let handle = app.clone();
    let queued = app.run_on_main_thread(move || {
        // The window's own visibility, not the page's: a minimised window can
        // be reached from the taskbar. One that cannot be read counts as
        // visible.
        let visible = handle
            .webview_windows()
            .values()
            .any(|window| window.is_visible().unwrap_or(true));
        if quit::ends_unseen(visible, &handle.state::<DaemonLink>().health()) {
            info!(
                "ui",
                "no window is visible and the recorder failed; the window process is exiting"
            );
            end_process(&handle);
        }
    });
    if let Err(e) = queued {
        warn!("ui", "could not look for a window: {e}");
    }
}

/// Re-emits the two v1 events the existing views still listen on.
///
/// `library.ts` rebuilds its grid on `library-changed` and the About block
/// re-reads on `update-status-changed`. Both used to be emitted by the code
/// that did the thing; that code is in the daemon now, and what arrives here
/// instead is a contract event. Without this bridge the library would simply
/// stop refreshing after a game, which is the kind of regression that reads as
/// "the app feels stale" rather than as a broken feature.
///
/// WS4 deletes this along with those listeners: a view driven by the store that
/// the snapshot and the event stream feed has no use for a second channel
/// saying the same thing. Until then, "frontend behaviour unchanged" is the
/// bar, and this is what holds it.
fn relay_legacy(app: &tauri::AppHandle, event: &crate::contract::events::Event) {
    use crate::contract::events::Event;

    let moved_the_library = matches!(
        event,
        Event::LibraryChanged { .. }
            | Event::RetentionRan { .. }
            | Event::MatchSummaryPatched { .. }
            // The finalize writes the row, so the library moved even though the
            // event is about the recording.
            | Event::RecordingStopped { .. }
    );
    if moved_the_library && let Err(e) = app.emit(crate::LIBRARY_CHANGED_EVENT, ()) {
        warn!("ui", "failed to relay library-changed: {e}");
    }

    if let Event::UpdateStatus { .. } = event
        && let Err(e) = app.emit(crate::UPDATE_STATUS_EVENT, ())
    {
        warn!("ui", "failed to relay update-status-changed: {e}");
    }
}

/// The snapshot channel. Separate from `CONTRACT_EVENT` because a snapshot
/// *replaces* state where an event *updates* it, and a frontend that could not
/// tell them apart would fold a fresh world into a stale one.
pub(crate) const SNAPSHOT_EVENT: &str = "snapshot";

/// The connection's health, for the strip that says "reconnecting" or "restart
/// required". Its own channel for the same reason: it is not something that
/// happened in the recorder, it is something that happened to the wire.
pub(crate) const HEALTH_EVENT: &str = "daemon-health";

impl DaemonLink {
    /// What the connection is doing now. Never waits.
    pub fn health(&self) -> Health {
        self.client.health()
    }

    /// Runs one command on the daemon, with the error already rendered.
    ///
    /// The one path a command takes out of this process. `lib.rs`'s `rpc`
    /// forwards through it, and so does `rpc_call`, which is the same thing
    /// under the name the plan gives it (§5, task 3.4).
    pub async fn call(&self, command: &str, args: Value) -> Result<Value, String> {
        self.client
            .call(command, args)
            .await
            .map_err(|e| e.to_string())
    }
}

/// Runs one command on the daemon.
///
/// Deliberately the same shape as the `rpc` it succeeds: a command name and a
/// JSON blob in, the command's success value or an error string out. What
/// changed is which process runs it.
#[tauri::command]
pub async fn rpc_call(
    state: tauri::State<'_, DaemonLink>,
    command: String,
    args: Value,
) -> Result<Value, String> {
    state.call(&command, args).await
}

/// The current snapshot, for a window that has just opened.
///
/// The *subscription* was made when the connection was: `client::spawn`
/// subscribes on every handshake, because a client that had to ask for its
/// subscription would miss whatever happened between connecting and asking. So
/// what a window actually needs on open is the baseline, and this is it.
///
/// `None` means no handshake has completed yet, which is a real state on a
/// cold start: the daemon is being launched and the window is already painting.
/// The frontend renders its empty state and the `snapshot` event replaces it a
/// moment later, which is the same path a reconnect takes.
#[tauri::command]
pub async fn rpc_subscribe(
    state: tauri::State<'_, DaemonLink>,
) -> Result<Option<Snapshot>, String> {
    Ok(state.latest.lock().await.clone())
}

/// Whether the UI is talking to a daemon right now, for the connection strip.
#[tauri::command]
pub async fn rpc_health(state: tauri::State<'_, DaemonLink>) -> Result<Value, String> {
    Ok(health_payload(&state.health(), &state.places))
}

/// Quit: stops the recorder, if there is one, then ends this process.
///
/// Ended from here rather than by the page, so that a page that has gone cannot
/// leave behind a process that starts no recorder.
#[tauri::command]
pub async fn quit_app(
    app: tauri::AppHandle,
    state: tauri::State<'_, DaemonLink>,
    force: bool,
) -> Result<Value, String> {
    // Before anything is looked at, and released on every answer but the one
    // that ends the process.
    let hold = spawn::hold_starts();
    let outcome = quit::run(&state.client, force, quit::WAIT, spawn::running, || {
        spawn::recorder_about(&state.endpoint)
    })
    .await
    .inspect_err(|e| warn!("ui", "could not quit: {e}"))?;
    match outcome {
        quit::Outcome::NoRecorder => info!(
            "ui",
            "no recorder is running, so there is nothing to stop; the window process is exiting"
        ),
        quit::Outcome::Stopped => {
            info!(
                "ui",
                "the recorder is stopping; the window process is exiting"
            );
        }
        quit::Outcome::RecordingInFlight => {
            info!("ui", "a game is being recorded; asking before quitting");
        }
        quit::Outcome::StillStarting => {
            warn!("ui", "the recorder is still starting, so nothing was quit");
        }
    }
    if matches!(outcome, quit::Outcome::NoRecorder | quit::Outcome::Stopped) {
        hold.keep();
        end_process(&app);
    }
    Ok(outcome.payload())
}

/// Attaches the link to the app.
///
/// Called once from `setup`, after the app is built, because `connect` needs an
/// `AppHandle` to emit through.
pub fn attach(app: &tauri::AppHandle, endpoint: std::path::PathBuf, places: Places) {
    app.manage(DaemonLink::connect(app, endpoint, places));
}
