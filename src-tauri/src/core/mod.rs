//! Every command's actual logic, with no `tauri::` in a single signature.
//!
//! Until now these bodies lived in `lib.rs` as `#[tauri::command]`
//! functions, which meant the only way to run one was for a webview to
//! invoke it. That is a problem for the process split
//! ([DEVELOPMENT.md §12](../../../DEVELOPMENT.md)): the recorder daemon has
//! no webview, and Tauri v2 offers no way to call a registered command by
//! name from Rust. So the logic moves here, behind a plain `Ctx`, and
//! `lib.rs` keeps only thin `#[tauri::command]` wrappers over it.
//!
//! **Nothing in this module may name a `tauri` type.** That is not tidiness:
//! this module is unit-testable, and `state_machine::supervisor` documents
//! at length what happens when Wry becomes reachable from a module with
//! tests — the Win32 GUI stack lands in the `cargo test` binary, which has
//! no application manifest, and the binary dies at load with
//! `STATUS_ENTRYPOINT_NOT_FOUND`. Paths that used to come from
//! `AppHandle` are resolved once at startup and handed over in `Ctx`; the
//! one place that needs to emit a Tauri event does it through a type-erased
//! closure, exactly as `Supervisor::set_library_changed_notifier` does.
//!
//! Two commands deliberately stay behind in `lib.rs` rather than moving
//! here: `open_recordings_folder` and the dev portal's `dev_open_portal`.
//! Both drive the desktop shell — an opener call and a window — which only
//! the UI process can meaningfully do.

pub mod dispatch;

#[cfg_attr(not(feature = "devtools"), allow(unused_imports))]
pub use dispatch::{command_names, dispatch, dispatch_blocking, is_async_command};

mod cloud;
pub use cloud::{
    cloud_delete_vod, cloud_get_policy, cloud_link_cancel, cloud_link_start, cloud_link_status,
    cloud_link_with_token, cloud_set_policy, cloud_status, cloud_unlink, upload_cancel,
    upload_enqueue, upload_list, upload_pause_all, upload_resume_all, upload_retry,
};

mod review;
pub use review::{
    add_note, add_takeaway, create_objective, delete_note, delete_takeaway, get_game_review,
    import_review_rows, list_objectives, merge_blocks, open_game_for_recording, promote_takeaway,
    save_game_review, set_objective_status, set_objective_ticked, split_block, update_note,
    update_objective, update_takeaway,
};

use crate::db;
use crate::lcu;
use crate::recorder::audio::{AudioInputDevice, AudioPreset};
use crate::recorder::{CaptureStatus, RecordConfig, Recorder};
use crate::state_machine;
use crate::update::{self, CheckResult, UpdateRequest, UpdateStatus};
use crate::{audio_tracks, retention};
use crate::{info, warn};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Everything a command needs, resolved once at startup.
///
/// Deliberately owns `recordings_dir` and `ffmpeg` as plain paths rather
/// than re-deriving them from an `AppHandle` per call, which is what the
/// three commands that used to take one were doing.
pub struct Ctx {
    pub recorder: Arc<Mutex<Box<dyn Recorder>>>,
    pub supervisor: Arc<state_machine::Supervisor>,
    pub db: Arc<db::Db>,
    pub recordings_dir: PathBuf,
    /// Where Data Dragon art is cached. Nothing is bundled and nothing is
    /// pre-fetched: files land here the first time a champion is asked for
    /// (`crate::ddragon`).
    pub assets_dir: PathBuf,
    /// The bundled (or locally installed) ffmpeg, if there is one. Optional
    /// by design — a failed CI download degrades stem extraction and the
    /// faststart remux rather than breaking recording.
    pub ffmpeg: Option<PathBuf>,
    /// Type-erased so this module stays `tauri`-free; see the module header.
    /// `None` simply means nothing is emitted, which is what the unit tests
    /// want.
    /// `Arc` rather than `Box` so a background task can hold one.
    ///
    /// The dev portal's replay runs for the length of a simulated game and
    /// writes rows as it goes, so it needs to say the library moved *after* the
    /// command that started it has returned. See `library_notifier`.
    on_library_changed: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The capture check's folder (`set_check_dir`).
    check_dir: Option<PathBuf>,
    /// Start-on-login control, behind a trait for the same reason: the only
    /// implementation wraps `tauri-plugin-autostart`, whose manager is
    /// reached through an `AppHandle`.
    ///
    /// **`None` means the tests cannot reach the real registry.** `Ctx::new`
    /// leaves it unset, so `set_autostart` in a unit test fails loudly
    /// instead of writing a `Run` entry on whatever machine ran `cargo
    /// test` — which on a developer's Windows box would be an app that
    /// starts itself on login forever after.
    autostart: Option<Box<dyn Autostart>>,
    /// The last thing the background update check found, or `Pending` until
    /// something writes to it.
    ///
    /// A cell rather than a return value because the check is *async* and
    /// every command here is not. Keeping the network half in `lib.rs` — the
    /// one place that can hold an `AppHandle` — and leaving this side a plain
    /// read is what lets `every_command_round_trips` exercise the update
    /// commands without the test suite reaching GitHub.
    ///
    /// Only the raw finding lives here. Whether it is *installable* is
    /// recomputed per read against live state, because that answer changes
    /// while nothing here does (`crate::update::decide`).
    update: Mutex<CheckResult>,
    /// Asks the background half to check, or to install. Type-erased for the
    /// same reason as `on_library_changed`.
    ///
    /// `None` — which is what `Ctx::new` leaves — means no updater in this
    /// build, and `install_update` refuses loudly rather than pretending. The
    /// unit tests rely on that: an `install_update` that worked under `cargo
    /// test` would try to restart the test binary into an installer.
    on_update_request: Option<Box<dyn Fn(UpdateRequest) + Send + Sync>>,
    /// How this process stops itself. Set by the daemon to end its message
    /// loop; `None` everywhere else, including the UI and every unit test.
    ///
    /// Type-erased for the same reason as the others, and unset by default for
    /// a sharper one: a `quit_recorder` that worked under `cargo test` would
    /// shut down the test binary partway through the suite.
    on_quit_request: Option<Box<dyn Fn() + Send + Sync>>,
    /// The device account. `Ctx::new` gives it the in-memory token store, for
    /// the same reason `autostart` starts out unset: no unit test may reach
    /// the real Credential Manager. The daemon swaps the real store in.
    ///
    /// Shared with the upload queue's task, which is why it is an `Arc`.
    pub cloud: Arc<crate::cloud::account::Account>,
    /// The upload queue's handle, set once by the daemon. Unset in the window
    /// and in every unit test, where nothing uploads.
    pub uploads: std::sync::OnceLock<crate::cloud::queue::Handle>,
}

impl Ctx {
    pub fn new(
        recorder: Arc<Mutex<Box<dyn Recorder>>>,
        supervisor: Arc<state_machine::Supervisor>,
        db: Arc<db::Db>,
        recordings_dir: PathBuf,
        assets_dir: PathBuf,
        ffmpeg: Option<PathBuf>,
    ) -> Self {
        Self {
            recorder,
            supervisor,
            db,
            recordings_dir,
            assets_dir,
            ffmpeg,
            on_library_changed: None,
            autostart: None,
            update: Mutex::new(CheckResult::Pending),
            on_update_request: None,
            on_quit_request: None,
            check_dir: None,
            cloud: Arc::new(crate::cloud::account::Account::new()),
            uploads: std::sync::OnceLock::new(),
        }
    }

    /// Called once from `lib.rs`'s `setup`, after the app is built — the
    /// same shape as `Supervisor::set_library_changed_notifier`, and for
    /// the same reason.
    pub fn set_library_changed_notifier(&mut self, notify: Box<dyn Fn() + Send + Sync>) {
        self.on_library_changed = Some(Arc::from(notify));
    }

    /// A handle on the same seam that a spawned task can keep.
    ///
    /// `None` means nothing is listening, which is what a unit test looks like
    /// and is not an error: the caller simply has nobody to tell.
    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
    pub(crate) fn library_notifier(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.on_library_changed.clone()
    }

    /// Called once from `lib.rs`'s `setup`, for the same reason as
    /// `set_library_changed_notifier`: the implementation needs an
    /// `AppHandle`, which cannot be named here.
    pub fn set_autostart(&mut self, autostart: Box<dyn Autostart>) {
        self.autostart = Some(autostart);
    }

    /// Called once from `lib.rs`'s `setup`, for the same reason as
    /// How the daemon is asked to stop. Set once, by the daemon, to whatever
    /// ends its message loop. See `quit_recorder`.
    pub fn set_quit_requester(&mut self, request: Box<dyn Fn() + Send + Sync>) {
        self.on_quit_request = Some(request);
    }

    /// Where a capture check writes its file: this build's own folder, never
    /// under the recordings folder. `None` (what `Ctx::new` leaves, so the
    /// tests that call every command never open a window) means no check is
    /// available in this process.
    pub fn set_check_dir(&mut self, dir: PathBuf) {
        self.check_dir = Some(dir);
    }

    /// `set_library_changed_notifier`.
    pub fn set_update_requester(&mut self, request: Box<dyn Fn(UpdateRequest) + Send + Sync>) {
        self.on_update_request = Some(request);
    }

    /// Records what a check found. Called from the background task in
    /// `lib.rs`, never from a command — hence `&self` and the mutex.
    pub fn set_update_check_result(&self, found: CheckResult) {
        match self.update.lock() {
            Ok(mut cell) => *cell = found,
            // A poisoned lock here means a panic while holding it, which
            // nothing in this path can do. Dropping the result loses one
            // check; the next one is six hours away and the manual button
            // is always there.
            Err(e) => warn!("update", "could not record the check result: {e}"),
        }
    }

    /// Tells whoever is listening that the library moved under them.
    ///
    /// `pub(crate)` since WS3.7: the dev portal's write commands used to emit
    /// the Tauri event themselves through an `AppHandle`, which is precisely
    /// the thing that kept them in the UI process. Going through the same seam
    /// every other command uses is what lets them run in the daemon, where it
    /// publishes a contract event instead.
    pub(crate) fn notify_library_changed(&self) {
        if let Some(notify) = self.on_library_changed.as_ref() {
            notify();
        }
    }
}

/// `settings_kv` key holding the `CloseAction`. A missing key means "use the
/// default", which is how every pref in that table works — adding one needs no
/// migration (DEVELOPMENT.md §5.1).
pub const CLOSE_ACTION_KEY: &str = "closeAction";

/// What the main window's close button does.
///
/// The default is `CloseWindow` rather than `Hide` because a *hidden* window
/// keeps WebView2 fully resident and reclaims nothing; destroying it while the
/// process lives on is what actually gets the idle footprint down, and the
/// recording is unaffected either way (DEVELOPMENT.md §12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseAction {
    /// Destroy the webview, keep the process and the recording running.
    #[default]
    CloseWindow,
    /// Keep the webview resident so reopening is instant. Costs its full
    /// memory the whole time.
    Hide,
    /// Quit everything, finalizing an in-flight recording first.
    Quit,
}

impl CloseAction {
    /// Parses the stored preference.
    ///
    /// Anything unrecognised falls back to the default rather than erroring.
    /// `settings_kv` is schemaless and shared across versions, so a build that
    /// is *older* than the one that wrote the value will read a variant it has
    /// never heard of — a downgrade must not brick the close button.
    pub fn from_pref(value: Option<&str>) -> Self {
        match value {
            Some("hide") => CloseAction::Hide,
            Some("quit") => CloseAction::Quit,
            Some("close-window") => CloseAction::CloseWindow,
            _ => CloseAction::default(),
        }
    }

    /// The string written back to `settings_kv`; round-trips `from_pref`.
    ///
    /// Test-only: the settings *form* writes these values, from TypeScript,
    /// so nothing in Rust ever needs them at runtime. Kept because it is
    /// what pins `from_pref` to the exact strings the frontend sends, and
    /// clippy runs without `--all-targets`, so an unused non-test method
    /// would fail `-D warnings`.
    #[cfg(test)]
    pub fn as_pref(self) -> &'static str {
        match self {
            CloseAction::CloseWindow => "close-window",
            CloseAction::Hide => "hide",
            CloseAction::Quit => "quit",
        }
    }
}

/// Whether the main window's page has to change between shown and hidden:
/// `Some` with what it should be, or `None` when it already is.
///
/// `shown` is what the page is now. It should be shown exactly while the window
/// is visible and not minimised. A resize arrives for every step of a drag, so
/// an unchanged answer asks for no call.
pub fn page_change(shown: bool, window_visible: bool, minimised: bool) -> Option<bool> {
    let wanted = window_visible && !minimised;
    (wanted != shown).then_some(wanted)
}

/// The user's close-button preference, or the default if unset or unreadable.
///
/// A database error is treated as "unset": this is read on the window-close
/// path, where failing would leave the user unable to close the window at all.
pub fn close_action(ctx: &Ctx) -> CloseAction {
    let prefs = match ctx.db.get_ui_prefs() {
        Ok(prefs) => prefs,
        Err(e) => {
            warn!(
                "core",
                "could not read {CLOSE_ACTION_KEY}, using the default: {e}"
            );
            return CloseAction::default();
        }
    };
    CloseAction::from_pref(prefs.get(CLOSE_ACTION_KEY).map(String::as_str))
}

/// `settings_kv` keys for the notification preferences. All default to
/// something sensible when absent, so none of them needs a migration.
pub const NOTIFY_MASTER_KEY: &str = "notifications";
pub const NOTIFY_STARTED_KEY: &str = "notifyRecordingStarted";
pub const NOTIFY_FINISHED_KEY: &str = "notifyRecordingFinished";
pub const NOTIFY_FAILED_KEY: &str = "notifyRecordingFailed";
/// Set once the "still running in the tray" notice has been shown.
pub const NOTICE_CLOSE_TO_TRAY_KEY: &str = "notice.closeToTray.seen";
/// Set once the first upload on this install has finished. Written by the
/// daemon only, and not blanked by "Reset one-time notices", which clears
/// the close-to-tray key alone.
pub const FIRST_UPLOAD_KEY: &str = "cloud.firstUpload.seen";
/// Set once the "cloud storage is full" notice has been shown, and blanked
/// when an upload finishes. Written by the daemon only, and not blanked by
/// "Reset one-time notices".
pub const STORAGE_FULL_KEY: &str = "cloud.storageFull.said";

/// What a notification is about.
///
/// Seven of these are raised by the **daemon** (`daemon::notify`), because a
/// notification exists to say what happened while nobody was looking at a
/// window. `CloseToTray` is the exception and stays in the UI: it is about the
/// window, so it belongs to the process that has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    /// A recording began. Off by default — the header already shows it, and
    /// the user is in-game and does not want a popup over it.
    RecordingStarted,
    /// A VOD was written. On by default: this is the one piece of feedback
    /// worth having when the window is closed.
    RecordingFinished,
    /// Recording failed, or the disk is full. On by default, and the only
    /// kind the user cannot find out about any other way while in a game.
    RecordingFailed,
    /// The one-time "we are still running in the tray" notice.
    CloseToTray,
    /// The server stopped accepting this PC's device token, so it was
    /// unlinked. Raised once, by the daemon.
    CloudUnlinked,
    /// The first upload on this install reached `done`. Raised once, by the
    /// daemon.
    CloudFirstUpload,
    /// Creating an upload was refused with `QUOTA_EXCEEDED`. Raised once
    /// until an upload finishes, by the daemon.
    CloudStorageFull,
    /// The library could not be opened, so Kage is not recording. Raised by
    /// the daemon as it gives up starting.
    LibraryClosed,
}

/// Which notifications the user wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationPrefs {
    master: bool,
    started: bool,
    finished: bool,
    failed: bool,
}

impl Default for NotificationPrefs {
    fn default() -> Self {
        Self {
            master: true,
            started: false,
            finished: true,
            failed: true,
        }
    }
}

impl NotificationPrefs {
    pub fn from_prefs(prefs: &HashMap<String, String>) -> Self {
        let defaults = Self::default();
        let read = |key: &str, default: bool| match prefs.get(key).map(String::as_str) {
            Some("on") => true,
            Some("off") => false,
            // Unrecognised or absent: keep the default. Same reasoning as
            // `CloseAction::from_pref` — this table is schemaless and shared
            // across versions.
            _ => default,
        };
        Self {
            master: read(NOTIFY_MASTER_KEY, defaults.master),
            started: read(NOTIFY_STARTED_KEY, defaults.started),
            finished: read(NOTIFY_FINISHED_KEY, defaults.finished),
            failed: read(NOTIFY_FAILED_KEY, defaults.failed),
        }
    }

    /// The master switch gates everything, including the one-time notice —
    /// turning notifications off has to mean off.
    pub fn allows(&self, kind: NotifyKind) -> bool {
        if !self.master {
            return false;
        }
        match kind {
            NotifyKind::RecordingStarted => self.started,
            NotifyKind::RecordingFinished => self.finished,
            NotifyKind::RecordingFailed => self.failed,
            // Not separately configurable: it fires at most once, and a
            // "reset one-time notices" action is what re-arms it.
            NotifyKind::CloseToTray => true,
            // Not separately configurable: it says uploads have stopped, and
            // the person has no other way to find out.
            NotifyKind::CloudUnlinked => true,
            // Success feedback about a recording, like "Recording saved", so
            // someone who turned that off does not want this either. Unlike
            // `CloudUnlinked`, it is not news they cannot learn another way.
            NotifyKind::CloudFirstUpload => self.finished,
            // Governed by "Recording problems", whose hint already covers a
            // disk too full to record.
            NotifyKind::CloudStorageFull => self.failed,
            // Not separately configurable: nothing is being recorded, and a
            // person with no window open has no other way to find out.
            NotifyKind::LibraryClosed => true,
        }
    }
}

/// What to do when an upload reaches `done`, for the first-upload notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstUpload {
    /// Already handled: do nothing.
    Nothing,
    /// Record that the first upload has happened, and show nothing.
    MarkQuietly,
    /// Record it, then show the notification.
    MarkAndShow,
}

/// Decides the first-upload notice. Pure: no I/O and no clock.
///
/// `done_before` is whether another recording's upload had already finished,
/// which is an install that uploaded before this notice existed. When the
/// notification is not allowed, the first upload is still the first, so it is
/// recorded: turning notifications on later must not announce a "first" upload
/// that is really the tenth.
pub fn first_upload_notice(seen: bool, done_before: bool, prefs: NotificationPrefs) -> FirstUpload {
    if seen {
        FirstUpload::Nothing
    } else if done_before || !prefs.allows(NotifyKind::CloudFirstUpload) {
        FirstUpload::MarkQuietly
    } else {
        FirstUpload::MarkAndShow
    }
}

/// Decides whether to raise the "cloud storage is full" notice. Pure: no I/O
/// and no clock.
///
/// Raised once per quota refusal until an upload finishes (`said` is cleared).
/// Unlike the first-upload notice, a refusal silenced by settings is not
/// recorded as said, so turning the setting back on announces the next refusal.
pub fn storage_full_notice(said: bool, prefs: NotificationPrefs) -> bool {
    !said && prefs.allows(NotifyKind::CloudStorageFull)
}

/// The user's notification preferences, or the defaults if unreadable.
pub fn notification_prefs(ctx: &Ctx) -> NotificationPrefs {
    match ctx.db.get_ui_prefs() {
        Ok(prefs) => NotificationPrefs::from_prefs(&prefs),
        Err(e) => {
            warn!(
                "core",
                "could not read notification prefs, using defaults: {e}"
            );
            NotificationPrefs::default()
        }
    }
}

/// Whether a one-time notice has already been shown.
///
/// An **empty value counts as unseen**, which is what makes "reset one-time
/// notices" possible: `set_ui_pref` can only write, there is no delete
/// command, and adding one would mean editing the dispatch table and the dev
/// registry for a button. Blanking the key is the reset.
///
/// Errs on the side of "already shown" if the database can't be read — staying
/// quiet beats nagging on every close.
pub fn notice_seen(ctx: &Ctx, key: &str) -> bool {
    match ctx.db.get_ui_prefs() {
        Ok(prefs) => prefs.get(key).is_some_and(|value| !value.is_empty()),
        Err(_) => true,
    }
}

/// Records that a one-time notice has been shown.
pub fn mark_notice_seen(ctx: &Ctx, key: &str) {
    if let Err(e) = ctx.db.set_ui_pref(key, "1") {
        warn!("core", "could not record notice {key} as seen: {e}");
    }
}

#[derive(serde::Serialize, ts_rs::TS)]
pub struct DiskUsage {
    pub total_bytes: i64,
    pub recording_count: i64,
    pub free_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct LcuStatus {
    pub connected: bool,
    pub phase: Option<String>,
    pub summoner: Option<String>,
    /// The account's profile icon, as an id for `resolve_icons` rather than
    /// a path: resolving it can mean a CDN round trip, and this is polled.
    pub profile_icon_id: Option<i64>,
    pub error: Option<String>,
}

// ---------------------------------------------------------------- recorder

pub fn start_recording(ctx: &Ctx) -> Result<(), String> {
    // Read once: the floor and the bitrate come from the same level.
    let quality = ctx.db.get_video_quality().map_err(|e| e.to_string())?;
    if !retention::has_room_to_record(&ctx.recordings_dir, quality) {
        return Err("Not enough free disk space to start recording".to_string());
    }
    let config = RecordConfig {
        output_dir: ctx.recordings_dir.clone(),
        file_stem: format!("recording-{}", chrono_stamp()),
        audio: ctx.db.get_audio_preset().map_err(|e| e.to_string())?,
        video: crate::recorder::video::params(quality),
    };
    ctx.recorder
        .lock()
        .map_err(|e| e.to_string())?
        .start(config)
        .map_err(|e| e.to_string())
}

/// The name of every file a capture check writes, which is how a leftover is
/// told from anything else in its folder.
const CHECK_FILE_PREFIX: &str = "check-";

/// Removes what a killed daemon left in the capture check's folder: files of
/// the check's own name, the per-check folders that held them, and then the
/// folder itself, which stays if anything else is in it. Called once when the
/// daemon starts.
pub fn clear_check_dir(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with(CHECK_FILE_PREFIX) {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                if let Ok(inner) = std::fs::read_dir(&path) {
                    for file in inner.flatten() {
                        if file.file_name().to_string_lossy().ends_with(".mp4") {
                            let _ = std::fs::remove_file(file.path());
                        }
                    }
                }
                let _ = std::fs::remove_dir(&path);
            } else if name.ends_with(".mp4") {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// Removes the check's file and then its own folder when it goes out of scope,
/// on every path out of the check, a panic included. Each check has a folder
/// of its own inside the shared one, and only this guard removes it: the guard
/// runs after the recorder is released, when a second check may already be
/// using the shared folder.
struct CheckFile<'a> {
    path: &'a Path,
    dir: &'a Path,
}

impl Drop for CheckFile<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.path);
        let _ = std::fs::remove_dir(self.dir);
    }
}

/// Records about ten seconds of a test window with the encoder and the audio
/// sources a game would use, reads the file back, deletes it, and answers with
/// what each part did (`capture_check::judge`). Keeps the report as the last
/// one (`captureCheck`, written here and nowhere else).
///
/// **It holds the recorder for its whole length**, about fifteen seconds, so a
/// game that starts meanwhile waits for it rather than racing it, and two
/// checks cannot overlap. Everything that takes the recorder waits too:
/// `sync_capture_backend` after each dispatch (so the lockfile watch, the
/// gameflow watch and the Live Client poll each park on their first event),
/// `is_recording`, `get_capture_status`, the dev health view, the update gate,
/// `quit_recorder` and the release at exit. A quit or an install during a
/// check waits for it. The daemon's RPC also serves one connection's requests
/// in order and forwards no event while one is answered, so the window's other
/// calls and its events wait the same fifteen seconds, as they do for
/// `backfill_match_metadata`.
///
/// Refused, as an answer and not an error, unless the state is `Idle` or
/// `ClientRunning` with nothing recording (`capture_check::admit`), decided
/// while the recorder is held. The worker is released afterwards only if the
/// state is `Idle`, the supervisor's own rule; with the client open it is left
/// warm for the next game.
pub async fn capture_check(ctx: &Ctx) -> Result<crate::capture_check::CaptureCheckOutcome, String> {
    let dir = ctx
        .check_dir
        .clone()
        .ok_or("this process cannot run a capture check")?;
    let supervisor = Arc::clone(&ctx.supervisor);
    let db = Arc::clone(&ctx.db);
    tauri::async_runtime::spawn_blocking(move || run_capture_check(&supervisor, &db, &dir))
        .await
        .map_err(|e| format!("the capture check stopped unexpectedly: {e}"))?
}

/// The last capture check's report, or `None` when none has run.
pub fn get_capture_check(
    ctx: &Ctx,
) -> Result<Option<crate::capture_check::CaptureCheckReport>, String> {
    ctx.db.get_capture_check().map_err(|e| e.to_string())
}

/// `capture_check`, synchronously: the I/O around the pure decisions.
fn run_capture_check(
    supervisor: &state_machine::Supervisor,
    db: &db::Db,
    dir: &Path,
) -> Result<crate::capture_check::CaptureCheckOutcome, String> {
    use crate::capture_check::{self as check, CaptureCheckOutcome, CaptureCheckReport};

    // Read before the lock, so the database is never asked under it.
    let audio = db.get_audio_preset().unwrap_or_else(|e| {
        warn!(
            "capture-check",
            "could not read the audio preset ({e}), using the default"
        );
        Default::default()
    });
    let quality = db.get_video_quality().unwrap_or_else(|e| {
        warn!(
            "capture-check",
            "could not read the video quality ({e}), using the default"
        );
        Default::default()
    });
    let video = crate::recorder::video::params(quality);
    let ran_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    // Two checks can start in the same millisecond, before either holds the
    // recorder, so the name carries a counter as well.
    static CHECKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = CHECKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("{CHECK_FILE_PREFIX}{ran_at_ms}-{n}");
    let own_dir = dir.join(&name);
    let path = own_dir.join(format!("{name}.mp4"));
    let config = crate::recorder::CheckConfig {
        path: path.clone(),
        audio: audio.clone(),
        video,
        seconds: check::CHECK_SECONDS,
    };

    let _file = CheckFile {
        path: &path,
        dir: &own_dir,
    };
    // Made before the lock, which holds only the state read, `admit` and the
    // recorder's calls; the guard removes it on a refusal too.
    let made = std::fs::create_dir_all(&own_dir)
        .map_err(|e| format!("could not make the capture check's folder: {e}"));
    let ran = supervisor.with_recorder_and_state(|recorder, state| {
        check::admit(&state(), recorder.is_recording())?;
        if let Err(e) = made {
            return Ok(Err(e));
        }
        let ran = recorder.capture_check(config).map_err(|e| e.to_string());
        // The supervisor's own rule: nothing is plausible at Idle, so the
        // worker the check brought up goes. A client that is open keeps it.
        if state() == state_machine::GameState::Idle {
            recorder.release();
        }
        Ok::<_, String>(ran)
    });
    let ran = match ran {
        Ok(ran) => ran,
        Err(reason) => return Ok(CaptureCheckOutcome::Refused { reason }),
    };

    // The recorder's call has returned, so nothing holds the file: a worker
    // that timed out has been killed and reaped by now.
    let file = std::fs::File::open(&path)
        .and_then(|mut f| crate::mp4::read::summarize(&mut f))
        .map_err(|e| e.to_string());
    let deleted = match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", path.display()))
        }
        _ => Ok(()),
    };
    let parts = check::judge(ran, file, deleted);
    let report = CaptureCheckReport {
        ran_at_ms,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        windows_build: crate::recorder::problem::windows_build(),
        level: quality.word().to_string(),
        bitrate_bps: video.bitrate_bps,
        audio_preset: serde_json::to_value(&audio)
            .ok()
            .and_then(|v| v.get("preset").and_then(|p| p.as_str().map(String::from)))
            .unwrap_or_default(),
        seconds: check::CHECK_SECONDS,
        verdict: check::verdict(&parts),
        parts,
    };
    if let Err(e) = db.set_capture_check(&report) {
        warn!("capture-check", "could not keep the report: {e}");
    }
    info!(
        "capture-check",
        "capture check, Kage {}, {} at {} bps, {}: {}",
        report.app_version,
        report.level,
        report.bitrate_bps,
        report.audio_preset,
        report.verdict
    );
    for part in &report.parts {
        info!(
            "capture-check",
            "  {}: {:?}: {}", part.label, part.state, part.detail
        );
    }
    Ok(CaptureCheckOutcome::Ran { report })
}

pub fn stop_recording(ctx: &Ctx) -> Result<String, String> {
    let output = ctx
        .recorder
        .lock()
        .map_err(|e| e.to_string())?
        .stop()
        .map_err(|e| e.to_string())?;
    Ok(output.path.display().to_string())
}

pub fn is_recording(ctx: &Ctx) -> Result<bool, String> {
    Ok(ctx
        .recorder
        .lock()
        .map_err(|e| e.to_string())?
        .is_recording())
}

// ----------------------------------------------------------------- library

pub fn list_recordings(ctx: &Ctx) -> Result<Vec<db::RecordingRow>, String> {
    ctx.db.list_recordings().map_err(|e| e.to_string())
}

/// Re-runs folder-scan reconciliation on demand (also runs once at
/// startup). DEVELOPMENT.md §4 — "the library must survive users touching
/// the folder."
pub fn rescan_recordings(ctx: &Ctx) -> Result<db::reconcile::ReconcileReport, String> {
    db::reconcile::reconcile(&ctx.db, &ctx.recordings_dir, ctx.ffmpeg.as_deref())
        .map_err(|e| e.to_string())
}

/// Labels the recordings that predate the metadata pipeline, by matching
/// them against the client's match history on the clock.
///
/// Manual on purpose — never on startup. It is a bulk read against the
/// user's running client, and when to do that is theirs to choose. The
/// frontend refreshes the library itself when this returns rather than the
/// backend emitting `library-changed`: the caller is right there, and one
/// refresh at the end beats one per patched row.
///
/// Async, so `rpc` awaits it on an async worker rather than handing it to
/// `spawn_blocking` — and it does its SQLite work there, which the dispatch
/// table's own comment warns about. Accepted rather than wrapped: this runs
/// when a person clicks a button in settings, at most once in a while, and
/// the awaits between the writes are the long part. Making it a background
/// job with progress would be the fix if it ever walks thousands of rows.
pub async fn backfill_match_metadata(ctx: &Ctx) -> Result<crate::backfill::BackfillReport, String> {
    let (report, written) = crate::backfill::run(&ctx.db).await?;
    // A recording already uploaded carries the curve and the scoreboard.
    if !written.is_empty()
        && let Some(queue) = ctx.uploads.get()
    {
        queue.review_changed(written);
    }
    Ok(report)
}

/// Cached art for a page of rows — champions, items, summoner spells and
/// runes — fetched on first use.
///
/// Returns paths for the frontend to hand to `convertFileSrc`. Anything
/// that could not be resolved is **absent** rather than null: offline, an
/// unknown id, an unwritable cache. None of those is an error, because the
/// row renders the text it always did, which is why this cannot fail
/// loudly.
///
/// One call for a whole page rather than one per icon: a row carries up to
/// seven items, two spells, three runes and a champion, so a library of
/// forty rows would otherwise be several hundred round trips.
pub async fn resolve_icons(
    ctx: &Ctx,
    request: crate::ddragon::IconRequest,
) -> Result<crate::ddragon::IconSet, String> {
    Ok(crate::ddragon::resolve_icons(&ctx.assets_dir, &request).await)
}

/// Markers for the review timeline.
pub fn get_recording_markers(ctx: &Ctx, recording_id: i64) -> Result<Vec<db::MarkerRow>, String> {
    ctx.db.get_markers(recording_id).map_err(|e| e.to_string())
}

/// Advantage-curve samples for the review timeline's graph. Returns an
/// empty vec for any recording made before sampling existed — the frontend
/// treats that as "no metric data" rather than an error.
pub fn get_recording_samples(ctx: &Ctx, recording_id: i64) -> Result<Vec<db::SampleRow>, String> {
    ctx.db.get_samples(recording_id).map_err(|e| e.to_string())
}

/// Usage summary for the library UI (DEVELOPMENT.md §6) — shown
/// alongside the retention policy so nothing gets deleted as a surprise.
pub fn get_disk_usage(ctx: &Ctx) -> Result<DiskUsage, String> {
    let total_bytes = ctx.db.total_size_bytes().map_err(|e| e.to_string())?;
    let recording_count = ctx.db.list_recordings().map_err(|e| e.to_string())?.len() as i64;
    let free_bytes = retention::free_space_bytes(&ctx.recordings_dir).unwrap_or(0) as i64;
    Ok(DiskUsage {
        total_bytes,
        recording_count,
        free_bytes,
    })
}

pub fn get_recordings_dir(ctx: &Ctx) -> String {
    ctx.recordings_dir.display().to_string()
}

/// User-initiated delete of a single recording — file first, then row.
/// Unlike retention's sweep this reports a file it couldn't remove instead
/// of dropping the row anyway, so the library still shows what's on disk.
pub fn delete_recording(ctx: &Ctx, recording_id: i64) -> Result<(), String> {
    let row = ctx
        .db
        .get_recording(recording_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("recording {recording_id} not found"))?;
    retention::delete_recording_and_file(&ctx.db, &row).map_err(|e| e.to_string())
}

pub fn set_pinned(ctx: &Ctx, recording_id: i64, pinned: bool) -> Result<(), String> {
    ctx.db
        .set_pinned(recording_id, pinned)
        .map_err(|e| e.to_string())?;
    // A pin is a trigger under "pinned only"; an unpin cancels nothing.
    if pinned && let Some(uploads) = ctx.uploads.get() {
        uploads.pinned(recording_id);
    }
    Ok(())
}

// --------------------------------------------------------------- retention

pub fn get_retention_policy(ctx: &Ctx) -> Result<db::RetentionPolicy, String> {
    ctx.db.get_retention_policy().map_err(|e| e.to_string())
}

/// Saves the policy and immediately re-enforces it — otherwise a
/// newly-tightened limit wouldn't take effect until the next finalize or
/// app restart, which would leave the UI's own usage number stale.
pub fn set_retention_policy(
    ctx: &Ctx,
    policy: db::RetentionPolicy,
) -> Result<retention::EnforcementReport, String> {
    ctx.db
        .set_retention_policy(&policy)
        .map_err(|e| e.to_string())?;
    let report = retention::enforce_now(&ctx.db, &policy).map_err(|e| e.to_string())?;
    if !report.deleted.is_empty() {
        ctx.notify_library_changed();
    }
    Ok(report)
}

/// Dry run for the settings form: what `set_retention_policy` would delete
/// if saved with `policy`. Nothing is written.
pub fn preview_retention_policy(
    ctx: &Ctx,
    policy: db::RetentionPolicy,
) -> Result<retention::EnforcementReport, String> {
    retention::preview(&ctx.db, &policy).map_err(|e| e.to_string())
}

// ------------------------------------------------------------- preferences

/// Every UI preference in one call — the frontend reads the whole set at
/// boot. Missing keys are absent rather than defaulted: the defaults live
/// in the frontend, so adding a pref needs no migration.
pub fn get_ui_prefs(ctx: &Ctx) -> Result<HashMap<String, String>, String> {
    ctx.db.get_ui_prefs().map_err(|e| e.to_string())
}

pub fn set_ui_pref(ctx: &Ctx, key: String, value: String) -> Result<(), String> {
    ctx.db.set_ui_pref(&key, &value).map_err(|e| e.to_string())
}

// -------------------------------------------------------------- autostart

/// Registering the app to run at login.
///
/// A trait rather than a direct call because the only implementation wraps
/// `tauri-plugin-autostart`, whose manager comes off an `AppHandle` — and
/// nothing here may name a `tauri` type (module header). It also makes the
/// commands below testable without a login item existing anywhere.
///
/// Every method returns the platform's own answer. On Windows all three are
/// registry operations against `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`,
/// which the user can also edit from Task Manager's Startup tab or a policy
/// can forbid outright, so none of them is assumed to succeed.
pub trait Autostart: Send + Sync {
    /// Whether a login entry for *this* executable exists right now.
    fn is_enabled(&self) -> Result<bool, String>;
    fn enable(&self) -> Result<(), String>;
    fn disable(&self) -> Result<(), String>;
}

/// What the settings screen needs to render the start-on-login row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
pub struct AutostartStatus {
    /// The platform's answer, re-read after any change — never what was
    /// asked for.
    pub enabled: bool,
    /// False when this build has no autostart control at all, which is the
    /// signal to show the row disabled rather than a checkbox that lies.
    pub supported: bool,
}

/// Whether the app is registered to start on login.
///
/// **Read live from the platform, not mirrored into `settings_kv`.** Every
/// other preference here is ours alone, but this one has a second owner: the
/// user can delete the entry from Task Manager's Startup tab, an installer or
/// a group policy can remove it, and a copy in SQLite would then be a
/// checkbox confidently describing something that will not happen. The
/// registry is the truth; this just reports it.
pub fn get_autostart(ctx: &Ctx) -> Result<AutostartStatus, String> {
    let Some(autostart) = ctx.autostart.as_ref() else {
        return Ok(AutostartStatus {
            enabled: false,
            supported: false,
        });
    };
    Ok(AutostartStatus {
        enabled: autostart.is_enabled()?,
        supported: true,
    })
}

/// Turns start-on-login on or off, and reports what the platform says
/// afterwards.
///
/// The re-read is the point. A `Run` entry write can be silently overruled —
/// by policy, by permissions, by another copy of the app owning the same key
/// — and returning `enabled` on the strength of "the call didn't error" would
/// leave the checkbox ticked for a machine that will never launch us.
pub fn set_autostart(ctx: &Ctx, enabled: bool) -> Result<AutostartStatus, String> {
    let autostart = ctx
        .autostart
        .as_ref()
        .ok_or("start-on-login is not available in this build")?;

    if enabled {
        autostart.enable()?;
    } else {
        autostart.disable()?;
    }

    Ok(AutostartStatus {
        enabled: autostart.is_enabled()?,
        supported: true,
    })
}

// ---------------------------------------------------------------- updates

/// Whether the app can safely exit into an installer right now, as the two
/// halves that know see it.
///
/// A poisoned recorder lock counts as *recording*. The supervisor carries on
/// with such a lock and leaves it poisoned (see `Supervisor`), so this reads
/// "busy" until the daemon restarts. The failure mode is asymmetric: guessing
/// "idle" wrong ends a game's capture, and guessing "busy" wrong costs a
/// click.
fn update_gate(ctx: &Ctx) -> Result<(), String> {
    let busy = is_recording(ctx).unwrap_or(true);
    update::installable(&ctx.supervisor.status().state, busy)
}

/// What the About block renders.
///
/// The installability half is recomputed here rather than stored with the
/// check: the check runs every six hours, and whether a game is in progress
/// changes rather more often than that.
pub fn get_update_status(ctx: &Ctx) -> Result<UpdateStatus, String> {
    let found = ctx.update.lock().map_err(|e| e.to_string())?.clone();
    let busy = is_recording(ctx).unwrap_or(true);
    Ok(update::decide(&found, &ctx.supervisor.status().state, busy))
}

/// Asks for a check now, rather than waiting for the six-hourly one.
///
/// Returns as soon as the request is handed over — the result arrives later,
/// in the cell, and the frontend hears about it through the
/// `update-status-changed` event. Nothing here blocks on the network.
pub fn check_for_update(ctx: &Ctx) -> Result<(), String> {
    let request = ctx
        .on_update_request
        .as_ref()
        .ok_or("updates are not available in this build")?;
    request(UpdateRequest::Check);
    Ok(())
}

/// Downloads the offered installer and hands the machine over to it.
///
/// **This ends the process.** The gate is re-checked here and not merely in
/// the UI, because the button was rendered at some earlier moment and a game
/// can start between a glance and a click.
pub fn install_update(ctx: &Ctx) -> Result<(), String> {
    let request = ctx
        .on_update_request
        .as_ref()
        .ok_or("updates are not available in this build")?;
    if let Err(why) = update_gate(ctx) {
        return Err(format!("not installing an update while {why}"));
    }
    request(UpdateRequest::Install);
    Ok(())
}

/// What `quit_recorder` did, or declined to do.
///
/// An outcome rather than an error, because "a game is being recorded" is an
/// answer to the question and not a failure to answer it: the caller's next
/// move is to ask the person, and an `Err` would have it render a red box
/// instead.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum QuitOutcome {
    /// The recorder is going down. Any recording in flight is finalized on the
    /// way out, which is why this can take a few seconds to finish happening.
    ShuttingDown,
    /// Nothing was stopped: a game is being recorded and `force` was not set.
    RecordingInFlight,
}

/// Stops the recorder, and with it any chance of recording in the background.
///
/// **This is the whole app, not this window.** Since WS3 the recorder is a
/// separate process that outlives the window, so a window that exited on its
/// own left the daemon recording and its tray icon sitting there, which is
/// what made the `Quit` close action a lie (#136).
///
/// `force` is the answer to the question this returns. Called with `false` it
/// refuses while a game is being recorded and says so; the caller asks the
/// person and calls again with `true` if they accept. The check is here rather
/// than only in the caller for `install_update`'s reason: the button was
/// rendered at some earlier moment, and a game can start between a glance and
/// a click.
///
/// Returns as soon as the request is handed over. The shutdown itself is the
/// daemon's, runs on its own thread, and finalizes before it exits.
pub fn quit_recorder(ctx: &Ctx, force: bool) -> Result<QuitOutcome, String> {
    let request = ctx
        .on_quit_request
        .as_ref()
        .ok_or("this process does not own the recorder, so it cannot stop it")?;

    // `unwrap_or(true)` so a recorder that cannot be asked counts as busy. The
    // safe side of this trade is refusing to quit, which costs a second click;
    // the other side loses a game.
    if !force && is_recording(ctx).unwrap_or(true) {
        return Ok(QuitOutcome::RecordingInFlight);
    }

    request();
    Ok(QuitOutcome::ShuttingDown)
}

/// The audio capture preset, read and written through `serde` rather than
/// as a raw `settings_kv` string like `theme` is.
///
/// The distinction matters: a bad theme value looks wrong, but a bad audio
/// preset changes what gets recorded — including whether the microphone is
/// live. Validating on this side keeps that decision next to the recorder
/// that acts on it instead of trusting the frontend.
pub fn get_audio_preset(ctx: &Ctx) -> Result<AudioPreset, String> {
    ctx.db.get_audio_preset().map_err(|e| e.to_string())
}

pub fn set_audio_preset(ctx: &Ctx, preset: AudioPreset) -> Result<(), String> {
    // Rejected here rather than at record time: the user is looking at the
    // settings screen right now and can act on the message. Only a `Custom`
    // layout can actually fail this.
    preset.layout().validate()?;
    // The name and container come from Windows, asked here, never from what the
    // window sent: they are how the microphone is found again when its endpoint
    // id changes. A lookup that fails never fails the save.
    let looked_up = preset
        .mic_device_id()
        .and_then(crate::recorder::devices::describe_input);
    let previous = ctx.db.get_audio_preset().unwrap_or_default();
    let preset = preset.remember_mic(looked_up, &previous);
    if let Some(id) = preset.mic_device_id() {
        match &preset {
            AudioPreset::GameMic {
                mic_name,
                mic_container_id,
                ..
            }
            | AudioPreset::GameMicDiscord {
                mic_name,
                mic_container_id,
                ..
            } => crate::info!(
                "settings",
                "saved microphone {id}: name {}, container {}",
                mic_name.as_deref().unwrap_or("(not read)"),
                mic_container_id.as_deref().unwrap_or("(could not be read)")
            ),
            _ => {}
        }
    }
    ctx.db.set_audio_preset(&preset).map_err(|e| e.to_string())
}

// ----------------------------------------------------------- capture status

/// The backend actually live, whether it is encoding in software, and why it
/// will record nothing if it will not. The Settings row renders all of it.
///
/// Read from the recorder itself, so it answers for whichever process runs
/// it. Every command runs in the daemon, which is the one that records.
pub fn get_capture_status(ctx: &Ctx) -> Result<CaptureStatus, String> {
    let recorder = ctx.recorder.lock().map_err(|e| e.to_string())?;
    Ok(CaptureStatus {
        active: recorder.backend_name(),
        software_encoding: recorder.software_encoding(),
        unavailable: recorder.unavailable(),
    })
}

// -------------------------------------------------------------------- audio

/// Audio inputs for the microphone picker, default first. Empty off Windows,
/// where nothing can be captured anyway.
///
/// Blocking, deliberately: the caller decides how to get off the current
/// thread. The Tauri wrapper uses `spawn_blocking`; the daemon will do the
/// same from its own per-request task, and neither has to agree with the
/// other about which async runtime is in play.
pub fn list_audio_inputs() -> Result<Vec<AudioInputDevice>, String> {
    crate::recorder::devices::list_audio_inputs()
}

/// Extracts one audio track out of a recording into a standalone file the
/// review player can play alongside the (muted) video.
///
/// This exists because WebView2 gives us no way to select among the audio
/// tracks of a single `<video>`: `HTMLMediaElement.audioTracks` sits behind
/// an experimental Blink flag on a runtime whose version we don't control.
/// Track 0 is the combined mix and needs none of this — only stem selection
/// comes through here, so the cost is paid by the rare case.
///
/// Cheap despite appearances: `-c copy` on one audio stream rewrites tens of
/// megabytes, not the multi-gigabyte video. Cached, so switching back to a
/// stem already extracted is free. See DEVELOPMENT.md §2.5. Blocking, for
/// the same reason as `list_audio_inputs`.
pub fn extract_audio_track(
    ctx: &Ctx,
    recording_path: String,
    track_index: usize,
) -> Result<String, String> {
    if track_index == 0 {
        return Err("track 0 is the combined mix and plays from the video itself".into());
    }
    let ffmpeg = ctx
        .ffmpeg
        .as_ref()
        .ok_or("ffmpeg was not bundled with this build, so audio stems can't be extracted")?;

    audio_tracks::extract(
        ffmpeg,
        &ctx.recordings_dir,
        Path::new(&recording_path),
        track_index,
    )
    .map(|path| path.display().to_string())
}

// ------------------------------------------------------------------ status

/// Current game state and the most recently finished recording (if any).
/// The real, always-on driver is `Supervisor::start`, spawned once at app
/// startup — this just reads its status.
pub fn game_state_status(ctx: &Ctx) -> state_machine::SupervisorStatus {
    ctx.supervisor.status()
}

/// One-shot LCU status check: is the client running, and if so, what's its
/// current gameflow phase / summoner. The state machine is what keeps this
/// live continuously via `lcu::gameflow::watch`; this is a smoke test that
/// the client + auth + parsing work.
///
/// The one genuinely async command, and the only one that touches the
/// network — it takes no `Ctx` because it discovers the lockfile itself.
pub async fn lcu_status() -> LcuStatus {
    let unreachable = |error: Option<String>| LcuStatus {
        connected: false,
        phase: None,
        summoner: None,
        profile_icon_id: None,
        error,
    };

    let lockfile = match lcu::lockfile::discover() {
        Ok(Some(lf)) => lf,
        Ok(None) => return unreachable(None),
        Err(e) => return unreachable(Some(e.to_string())),
    };

    let client = match lcu::LcuHttpClient::new(&lockfile) {
        Ok(c) => c,
        Err(e) => return unreachable(Some(e.to_string())),
    };

    let phase = client
        .get_json::<lcu::GameflowPhase>("/lol-gameflow/v1/gameflow-phase")
        .await;
    let summoner = client
        .get_json::<lcu::match_data::CurrentSummoner>("/lol-summoner/v1/current-summoner")
        .await;

    let summoner = summoner.ok();
    LcuStatus {
        connected: true,
        phase: phase.ok().map(|p| format!("{p:?}")),
        profile_icon_id: summoner.as_ref().and_then(|s| s.profile_icon_id),
        summoner: summoner.and_then(|s| s.display()),
        error: None,
    }
}

/// Timestamp for default filenames. Only used by the manual `start_recording`
/// path — the state machine has its own copy, since it drives recording from
/// gameflow events rather than a button click.
fn chrono_stamp() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}
