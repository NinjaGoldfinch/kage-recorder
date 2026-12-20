//! The session thread: the one thread that holds the own backend's COM
//! objects, and everything it does with them.
//!
//! It runs in the capture worker process (`own::worker`, #241), not the
//! daemon. `host.rs` sends [`Command`]s here over a channel and waits for the
//! reply, translating each from a line on the worker's stdin; the daemon's
//! `OwnRecorder` (in `mod.rs`) is the other end of that pipe and holds none of
//! this. So a fault in anything this thread calls, an encoder MFT's driver
//! above all, ends the worker and not the daemon.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Media::MediaFoundation::{MFSTARTUP_FULL, MFShutdown, MFStartup};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use super::audio::{AudioStart, AudioTracks};
use super::capture::{self, Capture, Slot};
use super::device::{self, Device};
use super::encode;
use super::output::{Output, VideoFormat};
use super::process;
use super::scale::{self, Fitter};
use crate::recorder::CaptureProblem;
use crate::recorder::audio::{AudioLayout, MicIdentity};
use crate::recorder::own::clock;
use crate::recorder::own::fit::{self, Insets, Size};
use crate::recorder::own::pacing::Pacing;
use crate::recorder::own::plan::{self, CapturePlan};
use crate::recorder::own::root;
use crate::recorder::own::select::{self, Choice};
use crate::recorder::own::slots;
use crate::recorder::own::stats;
use crate::recorder::own::status::{self, Status};
use crate::recorder::own::watch::{self, Candidate, Due, Lost, Verdict, Watch};
use crate::recorder::own::worker::protocol::StartFailure;
use crate::recorder::video::VideoParams;
use crate::recorder::window;
use crate::{info, warn};

/// The grid every recording is written on (DEVELOPMENT.md §2.4's 60 fps).
pub const FPS: u32 = 60;

/// How many changes of the window's frame one recording logs. It changes
/// when the game switches between Windowed and borderless, or moves to a
/// monitor of another scale; not when it is merely dragged.
const FRAME_LINES: u32 = 8;

/// How long `start` waits for the game window to report a real size and for
/// WGC's first frame, together. `start` runs under the recorder lock on the
/// supervisor's path, so this bounds how long that path can stall. A game
/// window that is not ready in that time is answered as not ready
/// ([`StartFailure::NotReady`]), and the daemon tries again while the game
/// runs.
const START_WAIT: Duration = Duration::from_secs(3);

/// How long the session waits for `start`'s caller to send the origin. The
/// caller does nothing between the reply and the send, so this only fires if
/// it has gone.
const ORIGIN_WAIT: Duration = Duration::from_secs(5);

/// What a start answers with.
pub struct Started {
    /// The status for the encoder that actually loaded.
    pub status: Status,
    /// The audio layout the file holds: the plan's, less every source that
    /// could not open (`plan::realised_layout`). No tracks when none did, in
    /// which case the recording is video only and says so, rather than no
    /// recording at all: lose the audio, not the whole recording.
    pub audio: AudioLayout,
    /// The start line, as logged (`own::stats`).
    pub summary: String,
    /// The sources that should have opened and did not
    /// (`own::problem::not_opened`), and a microphone that another device
    /// stands in for, for the daemon to report.
    pub problems: Vec<CaptureProblem>,
    /// The chosen microphone, when it was found again under another endpoint
    /// id: the daemon saves it as the microphone.
    pub found_microphone: Option<MicIdentity>,
    /// What became of each planned source, as the start line reports it.
    pub opened: Vec<stats::Opened>,
    /// The recorded picture's size.
    pub size: (u32, u32),
}

/// What a stop answers with.
pub struct Stopped {
    /// `Ok(None)` for a clean stop, `Ok(Some(_))` for a recording that ended
    /// early but was finalized, and `Err` when the finalize itself failed.
    pub result: Result<Option<String>, String>,
    /// The stop line, as logged (`own::stats`), when a recording was
    /// finalized.
    pub summary: Option<String>,
    /// The sources that stopped before the recording did
    /// (`own::problem::ended`).
    pub problems: Vec<CaptureProblem>,
    /// The counters the stop line is made from, for the capture check.
    pub counted: stats::Stop,
}

impl Stopped {
    fn not_recording() -> Stopped {
        Stopped {
            result: Err("not recording".to_string()),
            summary: None,
            problems: Vec::new(),
            counted: stats::Stop::default(),
        }
    }
}

/// What a recording captures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The game's window, found by its class.
    Game,
    /// The capture check's own window, by handle (as an integer, so the
    /// command stays `Send`). Nothing else is ever looked for: a check whose
    /// window closes is a video problem, not a reason to capture whatever
    /// window is there.
    Check(isize),
}

/// What `OwnRecorder` asks of the session thread. Every variant that expects
/// an answer carries the channel to send it on.
pub enum Command {
    /// The pre-warm: COM, Media Foundation, the adapters and encoders, the
    /// ranking, the device. Answers with the ranked status.
    Prepare(Sender<Result<Status, String>>),
    /// Start recording to `path`, capturing the sources `plan` names. Answers
    /// once the window, the first frame, the audio sources and the encoder
    /// are all up, and then waits on `origin` for the QPC instant that is the
    /// file's t = 0.
    Start {
        path: PathBuf,
        plan: CapturePlan,
        /// The video encoder's parameters for this recording.
        video: VideoParams,
        /// The window to capture.
        target: Target,
        reply: Sender<Result<Started, StartFailure>>,
        origin: Receiver<i64>,
    },
    /// Stop and finalize. Answers with how that went ([`Stopped`]).
    Stop(Sender<Stopped>),
    /// Tear down and exit. A recording in flight is finalized first.
    Release,
}

/// Runs the session thread until [`Command::Release`] or until the sender
/// is dropped. Spawned by the worker's `host::SessionHost`; everything it creates is dropped
/// here, on this thread, before COM is uninitialised.
pub fn run(commands: Receiver<Command>) {
    // MTA for the thread's life: WGC's free-threaded pool and Media
    // Foundation both accept it, and this thread has no window to need an
    // STA. WASAPI runs on each audio source's own thread, also MTA.
    // SAFETY: once, on this thread, before any COM use; paired below.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok();
    let mut session = Session {
        warm: None,
        mf_started: false,
        ended: None,
    };
    match &com {
        Ok(()) => session.serve(&commands),
        Err(e) => refuse_all(&commands, &format!("CoInitializeEx failed: {e}")),
    }
    session.warm = None;
    if session.mf_started {
        // SAFETY: pairs the successful MFStartup; every MF object is dropped.
        let _ = unsafe { MFShutdown() };
    }
    if com.is_ok() {
        // SAFETY: pairs CoInitializeEx; every COM object has been dropped.
        unsafe { CoUninitialize() };
    }
}

/// Answers every command with `why`, for a thread that could not set up COM.
fn refuse_all(commands: &Receiver<Command>, why: &str) {
    while let Ok(command) = commands.recv() {
        match command {
            Command::Prepare(reply) => {
                let _ = reply.send(Err(why.into()));
            }
            Command::Start { reply, .. } => {
                let _ = reply.send(Err(why.into()));
            }
            Command::Stop(reply) => {
                let _ = reply.send(Stopped::not_recording());
            }
            Command::Release => return,
        }
    }
}

/// Everything `prepare` brings up, kept until `release`.
struct Warm {
    adapters: Vec<select::Adapter>,
    encoders: Vec<select::Encoder>,
    choice: Choice,
    device: Device,
    /// The adapter the capture runs on, for the start line.
    adapter: String,
    /// The dedicated video memory of the adapter the device is on, in bytes;
    /// 0 on WARP, which has none to speak of. Caps the slot pool's growth.
    video_memory: u64,
    /// The slots a recording starts with: [`slots::START`], or the devtools
    /// override of it.
    pool_start: usize,
}

struct Session {
    warm: Option<Warm>,
    mf_started: bool,
    /// The answer for the next `Stop`, when the recording ended on its own
    /// (a write failed, or the GPU device was lost) and was finalized then.
    ended: Option<Stopped>,
}

/// How a recording's loop ended.
enum Ended {
    /// `stop` asked.
    Stop(Sender<Stopped>),
    /// `release`, or `OwnRecorder` dropped: finalize and exit.
    Exit,
    /// The recording cannot go on (a write failed, or the GPU device was
    /// lost). The game window closing is not one: see [`Recording::run`].
    Problem(String),
}

impl Session {
    fn serve(&mut self, commands: &Receiver<Command>) {
        while let Ok(command) = commands.recv() {
            match command {
                Command::Prepare(reply) => {
                    let _ = reply.send(self.warm_up().map(status_of));
                }
                Command::Start {
                    path,
                    plan,
                    video,
                    target,
                    reply,
                    origin,
                } => {
                    self.ended = None;
                    if self.record(path, &plan, video, target, reply, origin, commands) {
                        return;
                    }
                }
                Command::Stop(reply) => {
                    let _ = reply.send(self.ended.take().unwrap_or_else(Stopped::not_recording));
                }
                Command::Release => return,
            }
        }
    }

    /// The pre-warm, idempotent. `Err` leaves nothing warm, so the next call
    /// tries again from the start.
    fn warm_up(&mut self) -> Result<&Warm, String> {
        if self.warm.is_none() {
            self.warm = Some(self.bring_up()?);
        }
        Ok(self.warm.as_ref().expect("just set"))
    }

    fn bring_up(&mut self) -> Result<Warm, String> {
        if !self.mf_started {
            // Asked before MFStartup, which is the first delay-loaded call.
            device::media_foundation()?;
            // SAFETY: plain call; paired with MFShutdown when the thread exits.
            unsafe { MFStartup(mf_version(), MFSTARTUP_FULL) }
                .map_err(|e| format!("MFStartup failed: {e}"))?;
            self.mf_started = true;
        }
        let adapters = device::adapters()?;
        let encoders = encode::h264_encoders()?;
        let infos: Vec<select::Adapter> = adapters.iter().map(|a| a.info.clone()).collect();
        // A devtools build can be told to take the software fallback anyway
        // (`select::FORCE_SOFTWARE_ENV`); a release build never reads it.
        let forced = select::software_forced_in_this_build(|name| std::env::var(name).ok());
        let choice = select::choose(&infos, &encoders, forced);
        if forced {
            warn!(
                "recorder",
                "{}=1: using the SOFTWARE H.264 encoder although {}, for testing only",
                select::FORCE_SOFTWARE_ENV,
                match select::rank(&infos, &encoders) {
                    Choice::Hardware { encoder, .. } =>
                        format!("{} would have been used", encoders[encoder].name),
                    _ => "no hardware encoder was usable anyway".to_string(),
                }
            );
        }
        let pool_start = slots::start_override_in_this_build(|name| std::env::var(name).ok());
        if let Some(n) = pool_start {
            warn!(
                "recorder",
                "{}={n}: each recording starts with {n} slots instead of {}, for testing only",
                slots::START_ENV,
                slots::START
            );
        }
        let adapter = match &choice {
            Choice::Unavailable { reason } => return Err(reason.clone()),
            Choice::Hardware { adapter, .. } => &adapters[*adapter],
            // The software MFT encodes from system memory, so any adapter
            // will do for the capture; a hardware one if there is one.
            Choice::SoftwareFallback { .. } => adapters
                .iter()
                .find(|a| !a.info.software)
                .or(adapters.first())
                .ok_or("DXGI reports no adapter at all")?,
        };
        // The device, in `select::next_device`'s order: this is only the I/O.
        let mut refused: Vec<(select::DeviceAsk, String)> = Vec::new();
        let (device, got) = loop {
            let asked: Vec<select::DeviceAsk> = refused.iter().map(|(a, _)| *a).collect();
            let Some(ask) = select::next_device(&choice, &asked) else {
                // The hardware path asks once: its error, as it always was.
                return Err(match refused.as_slice() {
                    [(_, error)] => error.clone(),
                    _ => select::join_refusals(&refused),
                });
            };
            let made = match (ask.source, ask.video) {
                (select::DeviceSource::ChosenAdapter, true) => {
                    device::create_device(&adapter.adapter)
                }
                (select::DeviceSource::ChosenAdapter, false) => {
                    device::create_device_without_video(&adapter.adapter)
                }
                (select::DeviceSource::Warp, _) => device::create_warp_device_without_video(),
            };
            match made {
                Ok(device) => break (device, ask),
                Err(error) => refused.push((ask, error)),
            }
        };
        let video_memory = match got.source {
            select::DeviceSource::ChosenAdapter => adapter.dedicated,
            select::DeviceSource::Warp => 0,
        };
        info!(
            "recorder",
            "own backend warm: capture on {} ({} MB dedicated video memory); encoder {}; \
             offered: {}",
            select::describe_device(&adapter.info.name, got, &refused),
            video_memory / 1_000_000,
            Status::from_choice(&choice, &encoders).backend_name(),
            offered(&encoders)
        );
        if !refused.is_empty() {
            warn!(
                "recorder",
                "own backend: the device was made without asking for video support, because the \
                 adapter refused it with; if the device has no video processor, frames are \
                 converted on the CPU and a resized window is cropped from its top-left corner \
                 over black, not scaled"
            );
        }
        let adapter = select::device_label(&adapter.info.name, got);
        Ok(Warm {
            adapters: infos,
            encoders,
            choice,
            device,
            adapter,
            video_memory,
            pool_start: pool_start.unwrap_or(slots::START),
        })
    }

    /// One recording, from `Start` to the command that ends it. Returns true
    /// if the thread should exit.
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        path: PathBuf,
        plan: &CapturePlan,
        video: VideoParams,
        target: Target,
        reply: Sender<Result<Started, StartFailure>>,
        origin: Receiver<i64>,
        commands: &Receiver<Command>,
    ) -> bool {
        let warm = match self.warm_up() {
            Ok(warm) => warm,
            Err(e) => {
                let _ = reply.send(Err(e.into()));
                return false;
            }
        };
        let mut recording = match Recording::begin(warm, &path, plan, video, target) {
            Ok(recording) => recording,
            Err(e) => {
                let _ = reply.send(Err(e));
                return false;
            }
        };
        let started = Started {
            status: recording.status.clone(),
            audio: recording.layout.clone(),
            summary: recording.started.clone(),
            problems: std::mem::take(&mut recording.problems),
            found_microphone: recording.found_microphone.take(),
            opened: std::mem::take(&mut recording.opened),
            size: recording.size,
        };
        if reply.send(Ok(started)).is_err() {
            // `start`'s caller has gone. Nothing will ever stop this, so do
            // not begin.
            recording.abandon(&path);
            return false;
        }
        let origin = match origin.recv_timeout(ORIGIN_WAIT) {
            Ok(origin) => origin,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                recording.abandon(&path);
                return false;
            }
        };

        // 1 ms scheduler resolution while recording, so the loop's sleeps
        // land within a millisecond of the tick they wait for rather than
        // within 15.6.
        // SAFETY: plain call, paired with timeEndPeriod below.
        unsafe { timeBeginPeriod(1) };
        let ended = recording.run(&self.warm.as_ref().expect("warm").device, origin, commands);
        // SAFETY: pairs timeBeginPeriod(1).
        unsafe { timeEndPeriod(1) };

        let (finalized, summary, problems) = recording.finish();
        let summary_counts = summary.clone();
        let bytes = std::fs::metadata(&path).ok().map(|m| m.len());
        let line = stats::render_stop(&path, FPS, &summary, &finalized, bytes);
        info!("recorder", "{line}");
        let summary = Some(line);
        // A lost device stays lost, and everything warm was made on it: the
        // next `start` warms up again from scratch, on whatever GPU is there.
        if self
            .warm
            .as_ref()
            .is_some_and(|warm| device::removed(&warm.device).is_some())
        {
            warn!(
                "recorder",
                "own backend: the GPU device was lost; the next start rebuilds it"
            );
            self.warm = None;
        }
        match ended {
            Ended::Stop(reply) => {
                let _ = reply.send(Stopped {
                    result: finalized.map(|()| None),
                    summary,
                    problems,
                    counted: summary_counts,
                });
                false
            }
            Ended::Exit => {
                if let Err(e) = finalized {
                    warn!("recorder", "own backend: finalizing on exit failed: {e}");
                }
                true
            }
            Ended::Problem(problem) => {
                warn!(
                    "recorder",
                    "own backend: the recording ended early: {problem}"
                );
                let result = match finalized {
                    Ok(()) => Ok(Some(problem)),
                    Err(e) => Err(format!("{problem}; then {e}")),
                };
                self.ended = Some(Stopped {
                    result,
                    summary,
                    problems,
                    counted: summary_counts,
                });
                false
            }
        }
    }
}

/// Logs what the capture takes of the game window: the client area alone,
/// with how far in it sits, or the whole window. The rectangles' sizes are
/// beside the frame's, which is how the box confirms that a WGC frame covers
/// the window's extended frame bounds (`capture::window_rects`).
fn log_frame(
    measured: Option<(fit::ScreenRect, fit::ScreenRect)>,
    insets: Option<Insets>,
    frame: Size,
) {
    let Some((window, client)) = measured else {
        info!(
            "recorder",
            "own backend: the game window's frame could not be measured; recording the whole \
             {}x{} window",
            frame.width,
            frame.height
        );
        return;
    };
    let size = |r: fit::ScreenRect| {
        let width = i64::from(r.right) - i64::from(r.left);
        let height = i64::from(r.bottom) - i64::from(r.top);
        format!("{width}x{height}")
    };
    let what = match insets {
        Some(i) => format!(
            "recording only its client area, inset {} left, {} top, {} right, {} bottom",
            i.left, i.top, i.right, i.bottom
        ),
        None => "no title bar or border to crop; recording the whole window".to_string(),
    };
    info!(
        "recorder",
        "own backend: the game window's frame bounds are {}, its client area {}, WGC's frame {}x{}: \
         {what}",
        size(window),
        size(client),
        frame.width,
        frame.height
    );
}

/// `MF_VERSION`, which windows-rs does not expose as a constant:
/// `(MF_SDK_VERSION << 16) | MF_API_VERSION`, both fixed.
pub fn mf_version() -> u32 {
    const MF_SDK_VERSION: u32 = 0x0002;
    const MF_API_VERSION: u32 = 0x0070;
    (MF_SDK_VERSION << 16) | MF_API_VERSION
}

/// `problem`, or why the device was lost if it was: a failing call on a lost
/// device reports its own symptom, and the removal is the cause.
fn lost_or(device: &Device, problem: String) -> String {
    match device::removed(device) {
        Some(reason) => format!("the GPU device was lost ({reason}): {problem}"),
        None => problem,
    }
}

fn status_of(warm: &Warm) -> Status {
    Status::from_choice(&warm.choice, &warm.encoders)
}

fn offered(encoders: &[select::Encoder]) -> String {
    if encoders.is_empty() {
        return "(no H.264 encoder)".to_string();
    }
    let names: Vec<String> = encoders
        .iter()
        .map(|e| match &e.vendor {
            Some(v) => format!("{} [{v}]", e.name),
            None => format!(
                "{} [{}]",
                e.name,
                if e.hardware { "hardware" } else { "software" }
            ),
        })
        .collect();
    names.join("; ")
}

/// One recording in flight.
struct Recording {
    capture: Capture,
    /// The encoders and the file. `None` once finalized.
    output: Option<Output>,
    slots: Vec<Slot>,
    /// The most slots the pool may grow to, which is its size when it may
    /// not, and what it is set to when a growth fails (`grow_pool`).
    slot_cap: usize,
    /// A frame found no slot free since the pool was last considered.
    grow_wanted: bool,
    /// What happens to the frames between WGC and the file, per window.
    pacing: Pacing,
    /// The slot holding the frame the next tick shows.
    latest: usize,
    next_slot: usize,
    status: Status,
    /// Puts each frame into a slot, scaling it if the window has changed
    /// size since `start`.
    fitter: Fitter,
    /// The window's frame as last measured (`fit::client_insets`), which
    /// the fitter takes off every frame; and the content size of the last
    /// frame, so a resize is measured again at once rather than at the next
    /// poll.
    insets: Option<Insets>,
    last_content: Option<Size>,
    /// Frame changes logged so far, up to [`FRAME_LINES`].
    frame_lines: u32,
    /// Whether the game window is still there, and when to look for a new
    /// one once it is not (`own::watch`).
    watch: Watch,
    /// The slot every tick shows is black now, or has stopped trying to be.
    black: bool,
    /// Every audio track, the mix and the stems, over every source that
    /// opened, or `None` for a video-only recording.
    audio: Option<AudioTracks>,
    /// What the file holds, for `Started`.
    layout: AudioLayout,
    /// Ticks written so far: tick `ticks` is the next one due.
    ticks: u64,
    /// What the stop line sums up (`own::stats`).
    summary: stats::Stop,
    /// The start line, for `Started`.
    started: String,
    /// The sources that should have opened and did not, for `Started`.
    problems: Vec<CaptureProblem>,
    /// The microphone found again, for `Started`.
    found_microphone: Option<MicIdentity>,
    /// What became of each planned source, for `Started`.
    opened: Vec<stats::Opened>,
    /// The picture's size, for `Started`.
    size: (u32, u32),
    /// This recording is the capture check's: nothing looks for a game window.
    check: bool,
}

impl Recording {
    /// Finds the window, starts WGC, waits for the first frame, then brings
    /// the encoder up and checks it. Everything that can fail does so before
    /// `start` returns, so a start that succeeds is one that is recording.
    ///
    /// For the game, a window that is not ready is
    /// [`StartFailure::NotReady`]: no window with a real size in time, no
    /// area to capture, a picture below [`status::READY_FLOOR`], or no first
    /// frame. Everything else, and all of the capture check's failures, are
    /// [`StartFailure::Failed`].
    fn begin(
        warm: &Warm,
        path: &std::path::Path,
        plan: &CapturePlan,
        video: VideoParams,
        target: Target,
    ) -> Result<Recording, StartFailure> {
        let game = matches!(target, Target::Game);
        let unready = |why: String| {
            if game {
                StartFailure::NotReady(why)
            } else {
                StartFailure::Failed(why)
            }
        };
        let deadline = Instant::now() + START_WAIT;
        let hwnd = loop {
            let found = match target {
                Target::Game => window::find_by_class(),
                Target::Check(raw) => Some(HWND(raw as *mut std::ffi::c_void)),
            };
            if let Some(hwnd) = found
                && window::client_size(hwnd).is_some()
            {
                break hwnd;
            }
            if Instant::now() >= deadline {
                return Err(unready(match target {
                    Target::Game => format!(
                        "no League game window with a real size within {} s (class {})",
                        START_WAIT.as_secs(),
                        window::WINDOW_CLASS
                    ),
                    Target::Check(_) => format!(
                        "the test window had no real size within {} s",
                        START_WAIT.as_secs()
                    ),
                }));
            }
            std::thread::sleep(Duration::from_millis(50));
        };

        let mut capture = Capture::start(&warm.device, hwnd)?;
        let window = watch::Window {
            handle: hwnd.0 as isize,
            owner: process::window_owner(hwnd),
        };
        let size = capture.size();
        // The recording is the client area's size: a Windowed game's title
        // bar and borders are cropped off every frame (#314), so they are
        // not part of what the encoder is sized for either.
        let measured = capture::window_rects(hwnd);
        let insets = measured.and_then(|(window, client)| fit::client_insets(window, client));
        let item = Size::from_i32(size.Width, size.Height);
        let picture = fit::source_rect(item, insets);
        log_frame(measured, insets, item);
        let Some((width, height)) = status::even_size(picture.width as i32, picture.height as i32)
        else {
            return Err(unready(
                "the game window has no area to capture (minimised?)".to_string(),
            ));
        };
        // Before the first frame, the slots, the audio and the encoder: a
        // picture this small is answered at once, not after a wait.
        if game && !status::ready_to_record(width, height) {
            let (floor_width, floor_height) = status::READY_FLOOR;
            return Err(StartFailure::NotReady(format!(
                "the game window is {width}x{height}, below the \
                 {floor_width}x{floor_height} a recording needs"
            )));
        }
        info!("recorder", "own backend: WGC border {}", capture.border);

        // WGC sends a frame on start for anything visible; a minimised window
        // sends none. At least a second, even if finding the window took most
        // of the budget.
        let frame_deadline = deadline.max(Instant::now() + Duration::from_secs(1));
        let first = loop {
            if let Some(frame) = capture.newest_frame(&mut |_| {}) {
                break frame;
            }
            if Instant::now() >= frame_deadline {
                return Err(unready(
                    "no frame from WGC for the game window: a minimised window produces none, \
                     and exclusive fullscreen may produce none"
                        .to_string(),
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let slots = capture::create_slots(&warm.device.device, width, height, warm.pool_start)?;
        let mut fitter = Fitter::new(Size::new(width, height));
        fitter.set_insets(insets);
        let (texture, content) = capture.texture(&warm.device, &first)?;
        // Black first: a new texture's contents are undefined, and a first
        // frame the fitter skips would otherwise show them.
        scale::fill_black(&warm.device, &slots[0].texture)?;
        fitter.place(
            &warm.device,
            &texture,
            Size::from_i32(content.Width, content.Height),
            &slots[0].texture,
        )?;
        let last_content = Some(Size::from_i32(content.Width, content.Height));
        drop(first);

        // Every source the plan names: the game from the process that owns
        // the window being recorded, and the microphone, the desktop or an
        // application beside it. Started before the encoders, because there
        // is an AAC encoder and a track for each track that kept a source; a
        // source that fails costs itself (and any stem it alone fed), not the
        // recording, and the reported layout says which it was.
        let AudioStart {
            tracks: audio,
            layout,
            opened,
            problems,
            found_microphone,
        } = AudioTracks::start(
            hwnd,
            plan,
            // The check's window is the worker's own, so its "game" is
            // this process.
            matches!(target, Target::Check(_)).then(std::process::id),
        );
        if audio.is_none() && !plan.sources.is_empty() {
            warn!(
                "recorder",
                "own backend: no audio source opened, recording video only"
            );
        }

        let chosen = match &warm.choice {
            Choice::Hardware { encoder, .. } | Choice::SoftwareFallback { encoder, .. } => warm
                .encoders
                .get(*encoder)
                .ok_or("the ranked encoder is not in the list")?,
            Choice::Unavailable { reason } => return Err(reason.clone().into()),
        };
        // Nothing is on disk yet: the file is created at the first keyframe.
        let size = Size::new(width, height);
        let tracks = layout.tracks.len();
        let format = VideoFormat {
            size,
            fps: FPS,
            params: video,
        };
        let output = Output::create(path, &warm.device, format, chosen, warm.pool_start, tracks)?;
        let per_slot = slots::slot_bytes(width, height, output.per_slot());
        let slot_cap = if output.per_slot() {
            slots::cap(warm.video_memory, per_slot).max(warm.pool_start)
        } else {
            warm.pool_start
        };
        if !output.per_slot() {
            info!(
                "recorder",
                "own backend: slot pool {}, stays at {}: the encoder takes system memory and \
                 never holds a slot",
                warm.pool_start,
                warm.pool_start
            );
        } else if slot_cap <= warm.pool_start {
            info!(
                "recorder",
                "own backend: slot pool {}, stays at {} (dedicated video memory {} MB, {} MB a \
                 slot)",
                warm.pool_start,
                warm.pool_start,
                warm.video_memory / 1_000_000,
                per_slot / 1_000_000
            );
        } else {
            info!(
                "recorder",
                "own backend: slot pool {}, may grow to {slot_cap} (dedicated video memory {} MB, \
                 {} MB a slot)",
                warm.pool_start,
                warm.video_memory / 1_000_000,
                per_slot / 1_000_000
            );
        }
        let (status, warning) = status::check_loaded(
            &warm.choice,
            &warm.adapters,
            &warm.encoders,
            output.loaded(),
        )?;
        if let Some(warning) = warning {
            warn!("recorder", "own backend: {warning}");
        }
        info!(
            "recorder",
            "own backend: {width}x{height} at {FPS} fps, H.264 {} Mbps CBR, GOP {}, no B-frames, \
             {}; AAC {} kbps per track, {}; into {} (one fragment per GOP)",
            video.bitrate_bps / 1_000_000,
            video.gop_frames,
            output.describe(),
            encode::AAC_BYTES_PER_SECOND * 8 / 1000,
            plan::describe(&layout),
            path.display()
        );
        let started = stats::render_start(
            path,
            (width, height),
            &warm.adapter,
            &status,
            &opened,
            &layout,
        );
        info!("recorder", "{started}");
        Ok(Recording {
            capture,
            output: Some(output),
            slots,
            slot_cap,
            grow_wanted: false,
            pacing: Pacing::new(FPS, warm.pool_start),
            latest: 0,
            next_slot: 1,
            status,
            fitter,
            insets,
            last_content,
            frame_lines: 1,
            watch: Watch::new(window, Instant::now()),
            black: false,
            audio,
            layout,
            ticks: 0,
            summary: stats::Stop::default(),
            started,
            problems,
            found_microphone,
            opened,
            size: (width, height),
            check: matches!(target, Target::Check(_)),
        })
    }

    /// The cadence loop: take the newest frame WGC has, and write every tick
    /// that is due on the 60 fps grid laid from `origin`. A tick with no new
    /// frame repeats the last one, which is what holds the file at CFR.
    ///
    /// **What the game window can do meanwhile** (#240):
    ///
    /// - *Resize*: WGC's frames change size, the pool is recreated at the new
    ///   one, and the fitter scales each frame into the size the encoder was
    ///   set up for, letterboxed (`fit`, `scale`).
    /// - *Be Windowed*: the title bar and borders are cropped off every frame
    ///   (#314). The frame is measured at `start`, whenever a frame arrives at
    ///   a new size, and on the quarter-second window poll, which catches a
    ///   move to a monitor of another scale; borderless and fullscreen have
    ///   none, and are recorded whole.
    /// - *Minimise*: WGC delivers nothing at all, so `take_frame` finds no
    ///   frame and every tick repeats the last one until the window comes
    ///   back. Nothing here waits on WGC, so nothing stalls: the file keeps
    ///   its cadence, frozen on the last picture.
    /// - *Close* (the game ended or crashed): noticed by polling the window
    ///   every quarter second (`IsWindow`, and that its owner is the same
    ///   process), because WGC's `Closed` never fired on the box (#302);
    ///   `Closed` is still a second signal. Either is logged once, and the
    ///   loop keeps ticking, black, until `stop`. The supervisor finalizes
    ///   when the Live Client API goes away, about five seconds later; ending
    ///   the recording here instead would leave the file shorter than the
    ///   state machine's idea of it.
    /// - *Come back* (the game crashed and the player reconnected): while
    ///   black, the loop looks for a game window every second, by the same
    ///   lookup `begin` used, and captures one it finds that has a size and
    ///   belongs to `League of Legends.exe`. The picture returns, letterboxed
    ///   if the new window is another size, and the game's audio source is
    ///   restarted on the new process; the tracks carry silence across the
    ///   gap. A normal game end finds nothing, and the black runs to `stop`.
    /// - *Lose the GPU* (a driver update, a TDR): the loop ends and what was
    ///   written is finalized; `stop` returns the file and logs why.
    fn run(&mut self, device: &Device, origin: i64, commands: &Receiver<Command>) -> Ended {
        if let Some(audio) = self.audio.as_mut() {
            audio.begin(origin);
        }
        loop {
            match commands.try_recv() {
                Ok(Command::Stop(reply)) => {
                    // Whatever is due up to now goes in before the finalize.
                    if let Err(e) = self.write_due(device, origin) {
                        warn!(
                            "recorder",
                            "own backend: the last ticks were not written: {e}"
                        );
                    }
                    return Ended::Stop(reply);
                }
                Ok(Command::Release) | Err(TryRecvError::Disconnected) => return Ended::Exit,
                Ok(Command::Prepare(reply)) => {
                    let _ = reply.send(Ok(self.status.clone()));
                }
                Ok(Command::Start { reply, .. }) => {
                    let _ = reply.send(Err("already recording".into()));
                }
                Err(TryRecvError::Empty) => {}
            }
            if let Some(reason) = device::removed(device) {
                return Ended::Problem(format!("the GPU device was lost ({reason})"));
            }
            self.watch_window(device);
            let busy = self.slots.iter().filter(|slot| slot.busy()).count();
            self.pacing.busy(busy);
            if self.watch.is_lost() {
                self.go_black(device);
            } else if let Err(e) = self.take_frame(device) {
                return Ended::Problem(lost_or(device, e));
            }
            if let Err(e) = self.write_due(device, origin) {
                return Ended::Problem(lost_or(device, format!("{e} (at tick {})", self.ticks)));
            }
            // A hardware encoder finishes frames between ticks: collect them.
            if let Some(output) = self.output.as_mut()
                && let Err(e) = output.poll()
            {
                return Ended::Problem(lost_or(device, format!("{e} (at tick {})", self.ticks)));
            }
            // After the due tick is written, so the cost of the textures
            // lands in the time before the next one.
            if self.grow_wanted {
                self.grow_pool(device);
            }
            for line in self.pacing.roll(device::qpc_hns() - origin) {
                info!("recorder", "{line}");
            }
            // Audio keeps flowing after the window closes, under the black
            // frames: a crashed game goes quiet, and the mixer's watermark
            // carries it as silence until `stop`.
            if let Err(e) = self.write_audio(origin) {
                return Ended::Problem(format!("{e} (audio, at tick {})", self.ticks));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Writes whatever each track's mix has ready, as far as the video has
    /// been written, into that track's encoder: every source that has
    /// delivered, and the rest as silence once the mixer's watermark has
    /// passed (`own::mix`).
    fn write_audio(&mut self, origin: i64) -> Result<(), String> {
        let (Some(output), Some(audio)) = (self.output.as_mut(), self.audio.as_mut()) else {
            return Ok(());
        };
        let video_end = clock::tick_time(self.ticks, FPS);
        let now = device::qpc_hns() - origin;
        audio.write(
            video_end,
            now,
            &mut |track: usize, pcm: &[i16], position: u64| {
                output.write_audio(track, pcm, position)
            },
        )
    }

    /// Puts WGC's newest frame, if there is one, into a free slot. No frame
    /// (a minimised window sends none) leaves the last one showing.
    fn take_frame(&mut self, device: &Device) -> Result<(), String> {
        let pacing = &mut self.pacing;
        let Some(frame) = self
            .capture
            .newest_frame(&mut |time| pacing.delivered(time))
        else {
            return Ok(());
        };
        let (texture, content) = self.capture.texture(device, &frame)?;
        let content = Size::from_i32(content.Width, content.Height);
        // A resize, a mode switch or a move to another monitor: measure the
        // window's frame again now, not at the next poll, so the first
        // frame of the new size loses the right strips.
        if self.last_content != Some(content) {
            self.last_content = Some(content);
            if !content.is_too_small() {
                self.measure(content);
            }
        }
        // No free slot means the encoder is holding every one: the frame is
        // dropped, which is counted, and the pool grows once the due tick is
        // written (`grow_pool`). The tick repeats the last, which is what CFR
        // asks for.
        if let Some(i) = self.free_slot() {
            let placed = self
                .fitter
                .place(device, &texture, content, &self.slots[i].texture)?;
            if placed != scale::Placed::Skipped {
                self.latest = i;
                self.next_slot = i + 1;
                self.summary.cadence.frame();
                self.pacing.placed();
            } else {
                self.pacing.skipped();
            }
        } else {
            self.pacing.no_slot();
            self.grow_wanted = true;
        }
        Ok(())
    }

    /// Adds slots to the pool, if the cap allows: the BGRA textures and the
    /// encoder's per-slot frames together, or neither. Run between ticks,
    /// after the due one was written; the time it takes is logged, because
    /// what it costs a recording is not known until it is measured. A failure
    /// stops the growth for the rest of the recording and leaves it going.
    fn grow_pool(&mut self, device: &Device) {
        self.grow_wanted = false;
        let len = self.slots.len();
        let Some(to) = slots::grow(len, self.slot_cap) else {
            return;
        };
        let Some(output) = self.output.as_mut() else {
            return;
        };
        let started = Instant::now();
        let (width, height) = self.size;
        let made = capture::create_slots(&device.device, width, height, to - len)
            .and_then(|added| output.grow_slots(device, to - len).map(|()| added));
        match made {
            Ok(added) => {
                self.slots.extend(added);
                self.pacing.pool(to);
                info!(
                    "recorder",
                    "own backend: no free slot for a frame; slot pool grown from {len} to {to} \
                     (cap {}) in {:.1} ms",
                    self.slot_cap,
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
            Err(e) => {
                self.slot_cap = len;
                warn!(
                    "recorder",
                    "own backend: could not grow the slot pool from {len} to {to} ({e}); it stays \
                     at {len} for this recording"
                );
            }
        }
    }

    /// Asks whatever `watch` says is due: whether the window is still there,
    /// or, once it is not, whether a game window has appeared to capture
    /// instead; and notices WGC's `Closed` either way.
    fn watch_window(&mut self, device: &Device) {
        let now = Instant::now();
        let lost = match self.watch.due(now) {
            Due::Nothing => None,
            Due::Check => {
                let hwnd = self.capture.window();
                let then = self.watch.window().owner;
                let gone = watch::gone(process::is_window(hwnd), process::window_owner(hwnd), then);
                // The window's frame, on the same quarter-second poll: cheap,
                // and what catches a change that brought no new frame size.
                if !gone && let Some(content) = self.last_content {
                    self.measure(content);
                }
                gone.then_some(Lost::Destroyed)
            }
            Due::Search => {
                self.search(device, now);
                None
            }
        };
        let lost = lost.or_else(|| self.capture.closed().then_some(Lost::Closed));
        let logging = self.watch.logging();
        if let Some(how) = lost.and_then(|how| self.watch.lose(how, now))
            && logging
        {
            info!(
                "recorder",
                "own backend: the game window closed (the game ended or crashed; {}); recording \
                 black until stop, or until a game window comes back",
                how.describe()
            );
        }
    }

    /// Looks for a game window once the last one has gone, by the lookup
    /// `begin` used, and captures it if `watch` says to: the black ends at
    /// its first frame, and the game's audio moves to its process.
    fn search(&mut self, device: &Device, now: Instant) {
        // A check never looks for a game: its window is its own, and one that
        // is lost stays lost, which the report says as a video problem.
        if self.check {
            return;
        }
        let Some(hwnd) = window::find_by_class() else {
            return;
        };
        let owner = process::window_owner(hwnd);
        let sized = window::client_size(hwnd).is_some();
        // The snapshot only for a window worth capturing.
        let game = sized
            && owner.is_some_and(|pid| {
                process::snapshot().is_ok_and(|procs| root::is_game(&procs, pid))
            });
        let window = watch::Window {
            handle: hwnd.0 as isize,
            owner,
        };
        let found = Candidate {
            window,
            sized,
            game,
        };
        let Verdict::Attach(window) = self.watch.consider(Some(found)) else {
            return;
        };
        let capture = match Capture::start(device, hwnd) {
            Ok(capture) => capture,
            Err(e) => {
                if self.watch.attach_failed(window) {
                    warn!(
                        "recorder",
                        "own backend: a game window came back (PID {}) and could not be \
                         captured ({e}); still black, trying again each second",
                        owner.map_or_else(|| "unknown".to_string(), |pid| pid.to_string())
                    );
                }
                return;
            }
        };
        // The old capture goes here; the new pool is at the new window's
        // size, and the fitter letterboxes that into the encoder's.
        self.capture = capture;
        // Its frames' times are not comparable with the old capture's.
        self.pacing.reset_gap();
        self.watch.attached(window, now);
        self.black = false;
        // A new window: its frame is measured at its first frame.
        self.last_content = None;
        if self.watch.logging() || self.watch.last_logged() {
            info!(
                "recorder",
                "own backend: the game window came back (PID {}); capturing it again (reattach \
                 {} this recording){}",
                owner.map_or_else(|| "unknown".to_string(), |pid| pid.to_string()),
                self.watch.reattached(),
                if self.watch.last_logged() {
                    "; further closes and returns are not logged"
                } else {
                    ""
                }
            );
        }
        if let Some(audio) = self.audio.as_mut()
            && let Some(what) = audio.restart_game(hwnd)
        {
            info!("recorder", "own backend: the game came back: {what}");
        }
    }

    /// Measures the captured window's frame and hands it to the fitter, and
    /// logs it when it changed. A window that cannot be measured just now
    /// (minimised, or closing) keeps the last measurement: its frames are
    /// skipped or it is about to be noticed gone, either way unaffected.
    fn measure(&mut self, content: Size) {
        let Some((window, client)) = capture::window_rects(self.capture.window()) else {
            return;
        };
        let insets = fit::client_insets(window, client);
        if insets == self.insets {
            return;
        }
        self.insets = insets;
        self.fitter.set_insets(insets);
        self.frame_lines += 1;
        if self.frame_lines <= FRAME_LINES {
            log_frame(Some((window, client)), insets, content);
        }
    }

    /// The game window has gone: every tick from here on is black, until a
    /// game window comes back. Retried each pass until a slot is free.
    fn go_black(&mut self, device: &Device) {
        if self.black {
            return;
        }
        let Some(i) = self.free_slot() else {
            return;
        };
        match scale::fill_black(device, &self.slots[i].texture) {
            Ok(()) => {
                self.latest = i;
                self.next_slot = i + 1;
                self.summary.cadence.frame();
            }
            // Not worth ending a recording over: the last frame repeats.
            Err(e) => warn!("recorder", "own backend: could not write black ({e})"),
        }
        self.black = true;
    }

    /// A slot the encoder has let go of and no tick is about to show.
    fn free_slot(&self) -> Option<usize> {
        (0..self.slots.len())
            .map(|o| (self.next_slot + o) % self.slots.len())
            .find(|&i| i != self.latest && !self.slots[i].busy())
    }

    /// Writes every tick from the next one up to the one due now.
    fn write_due(&mut self, device: &Device, origin: i64) -> Result<(), String> {
        let Some(output) = self.output.as_mut() else {
            return Ok(());
        };
        let now = device::qpc_hns() - origin;
        if let Some(due) = clock::ticks_due(now, FPS) {
            while self.ticks <= due {
                let t = clock::tick_time(self.ticks, FPS);
                let d = clock::tick_time(self.ticks + 1, FPS) - t;
                output.write(device, &self.slots, self.latest, t, d)?;
                self.pacing.queue(output.queued());
                self.ticks += 1;
                let repeated = self.summary.cadence.tick(now - t);
                self.pacing.tick(repeated, self.watch.is_lost(), now - t);
            }
        }
        Ok(())
    }

    /// Finalizes the file. The capture stops first; each audio track is
    /// written up to the last video tick and padded to it exactly, as the
    /// spike did, so any A/V offset in the file was added downstream of here;
    /// then every encoder drains into the file and it gets its `mfra`, and
    /// only then do the slots go: every sample made from a slot has to be
    /// released before its callback is, which the encoder's shutdown does.
    ///
    /// With the GPU device lost this still runs: the encoder's drain fails
    /// rather than waits (or gives up after five seconds), and the fragments
    /// already on disk are the recording (`stop` bounds the wait regardless).
    ///
    /// Returns the finalize's result, the counters for the stop line, and the
    /// sources that stopped before the recording did.
    fn finish(mut self) -> (Result<(), String>, stats::Stop, Vec<CaptureProblem>) {
        drop(self.capture);
        let end = clock::tick_time(self.ticks, FPS);
        for line in self.pacing.finish(end) {
            info!("recorder", "{line}");
        }
        self.summary.frames = self.pacing.totals();
        let mut problems = Vec::new();
        if let Some(audio) = self.audio.take() {
            match self.output.as_mut() {
                Some(output) => {
                    let (stop, ended) = audio.finish(end, &mut |track, pcm, position| {
                        output.write_audio(track, pcm, position)
                    });
                    self.summary.audio = stop;
                    problems = ended;
                }
                None => drop(audio),
            }
        }
        let fragments = &mut self.summary.fragments;
        let result = match self.output.take() {
            Some(output) => output.finalize().map(|stats| {
                *fragments = Some(stats.fragments);
                info!(
                    "recorder",
                    "own backend: file closed: {} video frames ({} keyframes, {} dropped before \
                     the first), AAC frames per track {:?}, {} fragments",
                    stats.video_frames,
                    stats.keyframes,
                    stats.dropped_before_keyframe,
                    stats.audio_frames,
                    stats.fragments
                );
            }),
            None => Ok(()),
        };
        drop(self.slots);
        (result, self.summary, problems)
    }
}

impl Recording {
    /// A recording that never got its origin: nothing was encoded, so there
    /// is normally no file, and one that exists goes too.
    fn abandon(self, path: &std::path::Path) {
        let _ = self.finish();
        let _ = std::fs::remove_file(path);
    }
}
