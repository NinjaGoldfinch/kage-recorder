//! Capture backend abstraction. Every recording implementation — the real
//! backend in `own` (Windows) and the stub used everywhere else — lives behind
//! this trait. Nothing above this module may depend on a backend's own types
//! directly; see DEVELOPMENT.md §2.2.

pub mod audio;
pub mod devices;
// The capture backend: WGC → D3D11 → Media Foundation. Compiled on every
// platform so its pure core is tested everywhere; only `own::win` is gated to
// Windows.
pub mod own;
// The game window's lookup.
#[cfg(target_os = "windows")]
pub mod window;
// The kill-on-close job the backend puts its capture worker in (#307).
#[cfg(target_os = "windows")]
pub mod job;
// The faststart remux. Not behind a backend's `cfg`: startup recovery
// remuxes a killed recording whichever backend wrote it.
pub mod remux;
// What a recording lost to a failure, and how a person is told (#10).
pub mod problem;
// The video quality setting and the encoder parameters it means.
pub mod video;
// Also compiled on Windows under `cfg(test)`: `state_machine::supervisor`'s
// unit tests use `StubRecorder` as a platform-agnostic dummy `Recorder`
// regardless of which real backend the current platform ships.
#[cfg(any(test, not(target_os = "windows")))]
pub mod stub;

use audio::{AudioLayout, AudioPreset};
use own::worker::protocol::CheckRun;
pub use problem::{CaptureProblem, Explained};
use std::path::PathBuf;
use std::sync::Arc;
use video::VideoParams;

/// Called by a backend, from whatever thread noticed, when the recording in
/// flight may have lost its capture: see `Recorder::watch_capture`. Must
/// return at once, and must not take the recorder lock itself.
pub type CaptureWatch = Arc<dyn Fn() + Send + Sync>;

/// Parameters for a single recording. Still minimal: resolution and encoder
/// are the backend's business, not the caller's. Audio is the exception —
/// what gets captured is a user-facing product decision (whose microphone,
/// on which track), so it's chosen above the trait and passed down. See
/// DEVELOPMENT.md §2.5.
#[derive(Debug, Clone, Default)]
pub struct RecordConfig {
    pub output_dir: PathBuf,
    /// Filename without extension; the backend chooses the container.
    pub file_stem: String,
    /// Only the Windows backend acts on this — `StubRecorder` captures
    /// nothing — so it's legitimately unread on every other platform, same
    /// as `RecorderError::Backend` below.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub audio: AudioPreset,
    /// The video encoder's parameters, read from the setting when the
    /// recording starts. Only the Windows backend acts on it.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub video: VideoParams,
}

impl RecordConfig {
    /// Where the backend is expected to write, so that a caller can name the
    /// file before it exists.
    ///
    /// **A prediction, not a promise.** The trait lets a backend choose its
    /// own container, and only `Recorder::stop`'s `RecordingOutput::path`
    /// says what was actually written. The shipped backend derives the path
    /// exactly this way and calls this method to do it, which is the point:
    /// the `{stem}.mp4` rule now lives in one place instead of three.
    ///
    /// The supervisor uses it to insert a `recordings` row when recording
    /// starts (#150), so markers have somewhere to go before the finalize a
    /// killed daemon never reaches. That row is corrected **by id** at
    /// finalize, from `stop`'s path, so a backend that writes somewhere else
    /// costs a row that is briefly wrong about its own filename and nothing
    /// more.
    pub fn expected_output_path(&self) -> PathBuf {
        self.output_dir.join(format!("{}.mp4", self.file_stem))
    }
}

/// What `Recorder::stop` produced.
///
/// The track layout is reported by the backend rather than assumed from the
/// `RecordConfig` that started the recording: a microphone can be unplugged
/// between the settings screen and the end of the game, and the row we write
/// has to describe the file that actually exists.
#[derive(Debug, Clone)]
pub struct RecordingOutput {
    pub path: PathBuf,
    pub audio: AudioLayout,
    /// What the recording lost to a failure: a source that should have
    /// opened and did not, one that stopped part-way, an early end. Empty for
    /// a clean recording, and for a source the preset names that simply was
    /// not there (Discord not running), which is not a failure. The
    /// supervisor stores these with the row and tells the user (`problem`).
    pub problems: Vec<CaptureProblem>,
    /// The file's own length, in seconds, when the backend knows the
    /// recording stopped before `stop` was called (a capture worker that
    /// died, a recording that ended on its own) and could read it. The
    /// supervisor stores this in place of the time between `start` and
    /// `stop`, which would count the minutes nothing was recorded (#299).
    /// `None` for a clean stop, where the two agree.
    pub duration_s: Option<f64>,
    /// How the faststart remux of the file came out. The remux runs inside
    /// `stop`, before the row exists, so its outcome is carried here and
    /// written with the row (`settle`). `NotNeeded` for a backend with no
    /// file to remux.
    pub remux: crate::settle::StepState,
    /// The video bitrate the encoder was asked for, in bits per second: the
    /// daemon's figure, sent in `Start`. Not a measurement of the file, and
    /// an encoder can refuse the `ICodecAPI` property, which the worker's
    /// start line in `worker.log` then names. `None` for a backend that wrote
    /// no video.
    pub video_bitrate_bps: Option<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error("recorder is already recording")]
    AlreadyRecording,
    #[error("recorder is not currently recording")]
    NotRecording,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Capture-backend failure that isn't one of the above — a capture
    /// worker or IPC error, an encoder that would not start, etc. Carries a
    /// message rather than the backend's own error type so this enum (and
    /// every caller matching on it) stays backend-free per this module's
    /// header.
    /// Only constructed by the Windows backend — `StubRecorder` never
    /// fails this way — so it's legitimately dead code on every other
    /// platform.
    #[error("recorder backend error: {0}")]
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Backend(String),
    /// The game window is not ready to record: it has no real size yet, is
    /// below the floor (`own::status::READY_FLOOR`), or gave no first frame.
    /// The only start failure the supervisor retries, while the game runs.
    #[error("the game window is not ready to record: {0}")]
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    NotReady(String),
}

pub trait Recorder: Send {
    fn start(&mut self, config: RecordConfig) -> Result<(), RecorderError>;
    /// Finalizes the recording and reports the file it produced, along
    /// with the audio track layout that actually made it into that file.
    fn stop(&mut self) -> Result<RecordingOutput, RecorderError>;
    fn is_recording(&self) -> bool;
    /// Which backend is actually live, for diagnostics. Which one you get
    /// is decided at runtime (`daemon::build_recorder`) by target OS *and*
    /// by whether the backend can be built here, so it can't be inferred
    /// from `cfg!` at the call site — the dev portal and the Settings row
    /// both need to ask the object itself. `FailedRecorder` folds its init
    /// error in here, which is why this returns an owned `String`.
    fn backend_name(&self) -> String;

    /// Why this backend is encoding video in software, or `None` when it is
    /// not, which the UI shows as a notice about the extra CPU
    /// (DEVELOPMENT.md §2.4). A value beside `backend_name` rather than a parse of
    /// it, so the wording of that string stays free to change; the reason is
    /// the same one it names, so the two cannot disagree about why (#296).
    ///
    /// Default `None`.
    fn software_encoding(&self) -> Option<String> {
        None
    }

    /// Why this backend will refuse every recording, or `None` when it can
    /// record. Only `FailedRecorder` answers: the UI shows the reason as a
    /// warning that nothing will be recorded. A value beside `backend_name`
    /// for the reason `software_encoding` is one.
    ///
    /// Default `None`.
    fn unavailable(&self) -> Option<String> {
        None
    }

    /// The file the recording in flight is being written to, or `None` when
    /// nothing is. For diagnostics: the dev portal's Recorder panel shows it,
    /// and nothing decides anything from it. The row's path comes from
    /// `stop`, which is the fact; this is what `start` was told.
    ///
    /// Default `None`, which a backend that cannot say leaves in place.
    fn current_file(&self) -> Option<PathBuf> {
        None
    }

    /// The audio layout the recording in flight is writing, or `None` when
    /// nothing is recording or the backend cannot say.
    ///
    /// Known from the moment `start` returns, and stored with the row the
    /// supervisor opens then (#311), so a recording that startup recovery
    /// finishes after a daemon crash still has a track menu. `stop`'s
    /// `RecordingOutput::audio` is still the fact the finalize writes over
    /// it: a backend may learn more between the two.
    ///
    /// Default `None`, which leaves the row's layout NULL until finalize,
    /// as it always was.
    fn current_audio(&self) -> Option<AudioLayout> {
        None
    }

    /// The chosen microphone, when the recording that has just started found
    /// it again under another endpoint id. The supervisor saves it as the
    /// microphone, read under the same lock as `current_audio`. Default
    /// `None`: no backend but the own one resolves a microphone.
    fn found_microphone(&self) -> Option<audio::MicIdentity> {
        None
    }

    /// Whether this backend's out-of-process capture worker is up: `None`
    /// for a backend that has no worker (the stub, a `FailedRecorder`).
    ///
    /// As of the last call the backend handled. A worker that died since is
    /// noticed by `capture_lost` (at once, mid-recording) or on the next
    /// `prepare`, `start` or `stop`, not here, because this takes `&self` and
    /// must not wait on anything: the dev portal asks it once a second,
    /// under the recorder lock.
    fn worker_running(&self) -> Option<bool> {
        None
    }

    /// Hands the backend something to call the moment it notices that the
    /// recording in flight may have lost its capture: for the own backend,
    /// the capture worker's pipe closing (#299). The supervisor installs it
    /// before every `start`, and on a call asks `capture_lost` under the
    /// recorder lock, so a call that turns out to mean nothing (a worker
    /// ending because it was released) costs nothing.
    ///
    /// Default no-op: a backend that cannot lose its capture mid-recording,
    /// or cannot tell, never calls it, and the recording ends at `stop` as
    /// it always did.
    fn watch_capture(&mut self, _watch: CaptureWatch) {}

    /// Whether the recording in flight has lost its capture: `Some` with how,
    /// **once** per recording, and `None` otherwise (nothing recording, a
    /// capture that is fine, or a loss already reported). The supervisor
    /// then stops the recording at once, rather than at the end of the game
    /// (`StateEvent::CaptureLost`).
    ///
    /// Must not wait on anything for long: it is asked under the recorder
    /// lock, from the watch above and from the Live Client poll. Default
    /// `None`.
    fn capture_lost(&mut self) -> Option<String> {
        None
    }

    /// Bring the backend up ahead of time, because a recording now looks
    /// plausible — the supervisor calls this on entering `ClientRunning`.
    ///
    /// Purely a pre-warm: `start` brings the backend up itself if this was
    /// never called or failed, so nothing depends on it having run. That
    /// matters because the two can race — a client that goes straight into
    /// a game gets `prepare` and `start` back to back — and correctness
    /// must not hinge on which wins.
    ///
    /// Default no-op: only a backend with expensive resident state needs
    /// to care.
    fn prepare(&mut self) -> Result<(), RecorderError> {
        Ok(())
    }

    /// Drop whatever `prepare` acquired, because no game is plausible any
    /// more — the supervisor calls this on returning to `Idle`.
    ///
    /// Must be a no-op while a recording is in flight, and infallible: it
    /// runs on a path where there is nothing useful to do with an error.
    fn release(&mut self) {}

    /// Collect whatever diagnostic output the backend has queued since it was
    /// last asked — the supervisor calls this every few Live Client polls
    /// while a recording runs.
    ///
    /// For a backend whose worker's output is only read while a command
    /// waits for its reply, this is what moves it mid-game. The shipped
    /// backend's worker writes its own log, so it leaves the default.
    ///
    /// Infallible and best-effort, like `release`: it must never be the
    /// reason a recording stops. Default no-op.
    fn collect_output(&mut self) {}

    /// The capture check: records a window of the backend's own for a few
    /// seconds, with the encoder and the audio sources a game would use, and
    /// says what it saw. Writes only the file `config` names; the caller
    /// reads it back and deletes it.
    ///
    /// Refuses while a recording is in flight. Brings the capture worker up if
    /// there is none, and leaves it up: ending it is the caller's decision
    /// (`release`), because only the caller knows whether a game is plausible.
    fn capture_check(&mut self, _config: CheckConfig) -> Result<CheckRun, RecorderError> {
        Err(RecorderError::Backend(
            "this capture backend has no capture check".to_string(),
        ))
    }
}

/// What a capture check records.
#[derive(Debug, Clone)]
pub struct CheckConfig {
    /// The file to write; outside the recordings folder.
    pub path: PathBuf,
    pub audio: AudioPreset,
    pub video: VideoParams,
    pub seconds: u32,
}

/// What Settings shows about capture: the backend that is live, and anything
/// about it a person should know before a game.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
pub struct CaptureStatus {
    /// What the live backend says it is (`Recorder::backend_name`), e.g.
    /// `own (ready: …)` or `unavailable (…)`.
    pub active: String,
    /// Why the live backend is encoding video in software, or `null` when it
    /// is not (`Recorder::software_encoding`): recording then costs
    /// noticeably more CPU, and Settings shows a notice with this reason
    /// while it is set (DEVELOPMENT.md §2.4). The same reason `active` gives
    /// after "because", so the two lines cannot disagree (#296).
    pub software_encoding: Option<String>,
    /// Why nothing will be recorded here, or `null` when capture can run
    /// (`Recorder::unavailable`): a Windows below the backend's floor. A
    /// reason rather than a flag, because a bare "unavailable" gives nobody
    /// anything to act on.
    pub unavailable: Option<String>,
}

/// A backend that refuses, and says why.
///
/// Two callers. It stands in for the real backend where that cannot be built
/// (`daemon::build_recorder`: a Windows below the backend's OS floor), because
/// startup must not fail just because capture is unavailable: LCU polling, the
/// VOD library and the review UI do not depend on it, so the app should open
/// and say why nothing will be recorded.
///
/// And it is what the **UI process** holds, where refusing is the correct
/// behaviour rather than a degraded one: that process does not record, and
/// `StubRecorder` would fabricate a file instead of saying so.
pub struct FailedRecorder(pub String);

impl Recorder for FailedRecorder {
    fn start(&mut self, _config: RecordConfig) -> Result<(), RecorderError> {
        Err(RecorderError::Backend(self.0.clone()))
    }

    fn stop(&mut self) -> Result<RecordingOutput, RecorderError> {
        Err(RecorderError::NotRecording)
    }

    fn is_recording(&self) -> bool {
        false
    }

    fn backend_name(&self) -> String {
        format!("unavailable ({})", self.0)
    }

    fn unavailable(&self) -> Option<String> {
        Some(self.0.clone())
    }

    fn capture_check(&mut self, _config: CheckConfig) -> Result<CheckRun, RecorderError> {
        Err(RecorderError::Backend(self.0.clone()))
    }
}
