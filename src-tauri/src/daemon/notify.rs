//! Desktop notifications, from the process that knows.
//!
//! These belong to the daemon: a notification exists to tell someone what
//! happened while they were not looking, which is precisely when there is no
//! window to look at. The notifier is built on `notify-rust` directly, because
//! `tauri-plugin-notification` needs an `AppHandle` and the daemon has none.
//!
//! `on_supervisor_event` says what happened to a game, `on_upload_done` raises
//! the one-time notification for the first finished upload, and
//! `on_storage_full` / `on_upload_finished` manage the storage-full notice.
//!
//! ## Everything here is best-effort and must stay that way
//!
//! A notification that fails to show is a logged warning and nothing else. It
//! is feedback *about* a recording and must never be able to affect one. `?`
//! does not belong in this file, exactly as it does not in `crate::notify`.
//!
//! ## The AppUserModelID, and where a toast actually appears
//!
//! Windows attributes a toast to an application id, which it resolves through a
//! Start-menu shortcut. The plugin set that to the bundle identifier for an
//! installed build and deliberately skipped it for one running out of `target/`,
//! where there is no shortcut and the toast would be attributed to nothing.
//! `app_id` below does the same, for the same reason, because the rule is about
//! Windows rather than about Tauri.
//!
//! So: an installed build shows toasts, and a `cargo run` build on Windows may
//! show them unattributed or not at all. That is not a bug and not worth
//! working around ([docs/windows-verification.md](../../../docs/windows-verification.md)).
//!
//! ## Tests
//!
//! The decision halves are `core::notification_prefs`,
//! `core::first_upload_notice` and `core::storage_full_notice`, all pure and
//! tested in `core::dispatch`, where the tests for `on_upload_done`,
//! `take_storage_full`, `on_storage_full` and `on_upload_finished` also live.
//! What is left here is a call into the OS, which has nothing to assert about
//! that would not be asserting that `notify-rust` works.

use crate::core::{self, Ctx, NotifyKind};
use crate::state_machine::SupervisorEvent;
use crate::warn;

/// Shows a notification if the user's preferences allow that kind.
///
/// Reads the preferences per call rather than caching them: they are two SQLite
/// reads on a path that fires a handful of times per game, and a cache would go
/// stale the moment the settings form was touched.
pub fn notify(ctx: &Ctx, kind: NotifyKind, title: &str, body: &str) {
    if !core::notification_prefs(ctx).allows(kind) {
        return;
    }
    show(title, body);
}

/// How long a daemon that is giving up waits for its notification.
const SHOW_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Shows a notification for a daemon that is about to exit and has no `Ctx`.
/// The caller has already asked the preferences.
///
/// On a thread of its own, so a notification backend that does not answer
/// cannot keep the daemon, and the endpoint it holds, alive.
pub fn show_before_exit(title: String, body: String) {
    let (done, shown) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        show(&title, &body);
        let _ = done.send(());
    });
    if shown.recv_timeout(SHOW_WAIT).is_err() {
        warn!("notify", "the notification was not shown in time");
    }
}

fn show(title: &str, body: &str) {
    let mut notification = notify_rust::Notification::new();
    notification.summary(title).body(body);

    // `app_id` exists only on Windows, because the concept does: on Linux the
    // desktop attributes a notification by the bus name it arrived on, and on
    // macOS by the bundle. This is the one place the daemon's notifications
    // differ by platform, and it is the crate's own `cfg` rather than a choice.
    #[cfg(target_os = "windows")]
    if let Some(id) = app_id() {
        notification.app_id(&id);
    }

    if let Err(e) = notification.show() {
        warn!("notify", "could not show a notification: {e}");
    }
}

/// Raises the first-upload notification when an upload reaches `done`.
///
/// Best-effort, like everything here. The fact that it has been handled is the
/// `settings_kv` key `FIRST_UPLOAD_KEY`, written before anything is shown, so a
/// restart, a relink or a deleted cloud copy never repeats it. Every later
/// upload costs one read of that key.
pub fn on_upload_done(ctx: &Ctx, recording_id: i64) {
    let seen = core::notice_seen(ctx, core::FIRST_UPLOAD_KEY);
    if seen {
        return;
    }
    // An unreadable queue counts as an earlier upload: staying quiet beats
    // nagging.
    let done_before = match ctx.db.upload_queue_rows() {
        Ok(rows) => rows.iter().any(|r| {
            r.upload.state == crate::db::UploadState::Done && r.upload.recording_id != recording_id
        }),
        Err(e) => {
            warn!("notify", "could not read the upload queue: {e}");
            true
        }
    };
    let decision = core::first_upload_notice(seen, done_before, core::notification_prefs(ctx));
    if decision == core::FirstUpload::Nothing {
        return;
    }
    // Written before showing, so a database that cannot be written never
    // raises this on every upload.
    if let Err(e) = ctx.db.set_ui_pref(core::FIRST_UPLOAD_KEY, "1") {
        warn!("notify", "could not record the first upload: {e}");
        return;
    }
    if decision == core::FirstUpload::MarkAndShow {
        notify(
            ctx,
            NotifyKind::CloudFirstUpload,
            "First upload finished",
            "Your first recording is in the cloud. Later ones upload without a notification.",
        );
    }
}

/// Decides and records whether to show the "cloud storage is full" notice.
///
/// Separated from [`on_storage_full`] so tests can verify the read-decide-write
/// cycle without showing a desktop toast. A refusal silenced by settings does
/// not write the key, so turning the setting on announces the next refusal.
pub fn take_storage_full(ctx: &Ctx) -> bool {
    let said = core::notice_seen(ctx, core::STORAGE_FULL_KEY);
    if !core::storage_full_notice(said, core::notification_prefs(ctx)) {
        return false;
    }
    // Written before showing, so a database that cannot be written never
    // raises this on every attempt.
    if let Err(e) = ctx.db.set_ui_pref(core::STORAGE_FULL_KEY, "1") {
        warn!("notify", "could not record storage-full notice: {e}");
        return false;
    }
    true
}

/// Raises the "cloud storage is full" notification once until an upload
/// finishes.
pub fn on_storage_full(ctx: &Ctx) {
    if take_storage_full(ctx) {
        notify(
            ctx,
            NotifyKind::CloudStorageFull,
            "Cloud storage is full",
            "There is not enough room left to upload a recording. Kage tries again when there is room.",
        );
    }
}

/// Clears the storage-full marker when an upload finishes so a later quota
/// refusal is announced again.
pub fn on_upload_finished(ctx: &Ctx) {
    if !core::notice_seen(ctx, core::STORAGE_FULL_KEY) {
        return;
    }
    if let Err(e) = ctx.db.set_ui_pref(core::STORAGE_FULL_KEY, "") {
        warn!("notify", "could not clear storage-full notice: {e}");
    }
}

/// The application id a toast is attributed to, or `None` when there is
/// nothing to attribute it to.
///
/// Windows-only, like the setter it feeds.
#[cfg(target_os = "windows")]
///
/// `None` for a binary running out of `target/debug` or `target/release`: that
/// build has no Start-menu shortcut, so the id would resolve to nothing. The
/// plugin made the same check and this keeps it.
fn app_id() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?.file_name()?.to_string_lossy().into_owned();
    if parent == "debug" || parent == "release" {
        return None;
    }
    Some(super::IDENTIFIER.to_string())
}

/// The supervisor's notifier: what a person is told about a game.
///
/// Installed in `daemon::start`, which is the daemon's equivalent of the
/// `lib.rs` setup this was lifted from. The bodies are unchanged from the
/// version that ran in the UI, because what is worth saying about a recording
/// did not change when the process did.
///
/// `LibraryChanged` is deliberately absent. In the UI it emitted a Tauri event;
/// here the contract sink already publishes what moved, and a second
/// announcement of the same fact is how two channels start to disagree.
pub fn on_supervisor_event(ctx: &Ctx, event: SupervisorEvent) {
    match event {
        SupervisorEvent::LibraryChanged => {}
        SupervisorEvent::RecordingStarted => notify(
            ctx,
            NotifyKind::RecordingStarted,
            "Recording started",
            "Kage is capturing this game.",
        ),
        SupervisorEvent::Finalized(finalized, problems) => {
            let name = std::path::Path::new(&finalized.path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| finalized.path.clone());
            // A recording that lost something says so **instead of** the
            // plain "Recording saved", so one game is one toast (#10). It is
            // a problem, so it is the "failed" preference that governs it;
            // someone who turned those off still gets the ordinary toast.
            if core::notification_prefs(ctx).allows(NotifyKind::RecordingFailed)
                && let Some((title, body)) = crate::recorder::problem::notification(
                    &name,
                    &problems,
                    crate::recorder::problem::windows_build(),
                )
            {
                notify(ctx, NotifyKind::RecordingFailed, &title, &body);
                return;
            }
            let markers = finalized.markers.len();
            // No champion or KDA here: those columns are still NULL on real
            // recordings (DEVELOPMENT.md §3.4), so the toast says what is
            // actually known.
            let body = if markers == 1 {
                format!("{name}: 1 marker")
            } else {
                format!("{name}: {markers} markers")
            };
            notify(ctx, NotifyKind::RecordingFinished, "Recording saved", &body);
        }
        SupervisorEvent::RecordingFailed(message) => notify(
            ctx,
            NotifyKind::RecordingFailed,
            "Recording problem",
            &message,
        ),
    }
}
