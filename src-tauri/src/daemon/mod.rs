//! The headless recorder daemon. WS3 task 3.2.
//!
//! One binary, two roles: `main.rs` reads argv and sends `--daemon` here. This
//! is what the UI's `lib.rs` setup does, minus everything that needs a window
//! — and it is the process that must outlive the UI, because killing a window
//! must not stop a recording or lose a marker (implementation plan §3.1).
//!
//! | File | Task | What it is |
//! |---|---|---|
//! | `mod.rs` | 3.2 | `run()`: paths, single instance, DB, supervisor, runtime, listener |
//! | `rpc.rs` | 3.1 | The protocol, the endpoint, the listener, and the client's way in |
//! | `snapshot.rs` | 3.2 | The event stream's position and the state a `hello` answers with |
//! | `pump.rs` | 3.3 | Win32 message loop + tray, moved off Tauri's event loop |
//! | `spawn.rs` | 3.5 | UI-side helper: start the daemon if no pipe answers |
//! | `library_problem.rs` | | Why the library would not open: exit codes and words |
//!
//! ## No Tauri, and what that costs
//!
//! The daemon builds no `tauri::App`, so everything the UI resolves through an
//! `AppHandle` has to be resolved here instead: the data directory, the
//! recordings folder, ffmpeg. `paths` does that, mirroring
//! Tauri's own rules — see `Paths::resolve`, and the test that pins the one
//! value both sides have to agree on.
//!
//! `tauri::async_runtime` is the exception, and is not a window: it is a thin
//! wrapper over a global tokio runtime, which the supervisor already spawns
//! its watchers onto. `run` points it at the daemon's own runtime rather than
//! letting it build a second one.
//!
//! ## What is not here yet
//!
//! The tray and its message pump (3.3), autostart (3.5), the updater (3.6),
//! and desktop notifications — which the ownership table gives the daemon, and
//! which need a Tauri-free notifier to land with the tray that gives this
//! process a Win32 presence at all. Until 3.5, nothing starts a daemon
//! automatically: `--daemon` is something you run, and the UI still holds its
//! own supervisor. Running both at once means two processes watching for the
//! same game, which is exactly the state 3.5 exists to end.

pub mod autostart;
pub mod library_problem;
mod log_bridge;
pub mod notify;
#[cfg(windows)]
pub mod pipe_acl;
pub mod pump;
pub mod rpc;
pub mod snapshot;
pub mod spawn;
pub mod update;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::contract::events::{Event, LibraryChangeReason, ShutdownReason};
use crate::daemon::library_problem::LibraryProblem;
use crate::recorder::Recorder;
use crate::{core, db, fixtures, log, retention, state_machine, trim};
use crate::{error, info, warn};

/// The release build's identifier: `identifier` in `tauri.conf.json`.
///
/// Also the app's name in the pipe (`rpc::endpoint`), which carries the build
/// separately. That name is each build's single-instance lock and predates
/// the data folders splitting, so it stays what it was.
pub const RELEASE_IDENTIFIER: &str = "gg.kagerec";

/// The devtools build's identifier: `identifier` in `tauri.devtools.conf.json`.
///
/// Its own since #222. The two builds used to share the release identifier so
/// the portal would read the real library, and with it they shared the
/// recordings folder, `library.sqlite3` and the resume sweep: running both at
/// once recorded every game twice into one file and corrupted it
/// (DEVELOPMENT.md §17, "Each build has its own data folder").
pub const DEVTOOLS_IDENTIFIER: &str = "gg.kagerec.devtools";

/// This build's identifier, and the one string the daemon and the UI must
/// resolve identically.
///
/// Tauri derives `app_data_dir()` from `identifier` in the config the CLI
/// merged, and the daemon has no Tauri to ask, so it is repeated here and
/// `the_identifier_matches_tauri_conf` reads both configs back and fails if
/// either differs. Getting this wrong would not crash anything: the daemon
/// would open a *different* database in a *different* folder and record
/// perfectly into a library the UI cannot see.
///
/// The UI resolves its data paths through [`Paths::resolve`] as well, not
/// through `app.path()`, so the two processes of one build agree even when the
/// binary was built without the devtools config overlay (a plain
/// `cargo build --features devtools`, which is what the smoke tests run).
/// Tauri's own copy still decides what only Tauri decides: the asset-protocol
/// scope, the WebView2 profile and the id the installer registers for toasts.
pub const IDENTIFIER: &str = if cfg!(feature = "devtools") {
    DEVTOOLS_IDENTIFIER
} else {
    RELEASE_IDENTIFIER
};

/// The release build's ninja-recorder identifier. It exists only to adopt the
/// old library on the first start (`db::adopt`); nothing else reads that folder.
pub const LEGACY_RELEASE_IDENTIFIER: &str = "com.ninjarecorder.app";

/// The devtools build's ninja-recorder identifier. It exists only to adopt the
/// old library on the first start (`db::adopt`); nothing else reads that folder.
pub const LEGACY_DEVTOOLS_IDENTIFIER: &str = "com.ninjarecorder.app.devtools";

/// This build's ninja-recorder identifier: each build adopts only its own.
const LEGACY_IDENTIFIER: &str = if cfg!(feature = "devtools") {
    LEGACY_DEVTOOLS_IDENTIFIER
} else {
    LEGACY_RELEASE_IDENTIFIER
};

/// The library ninja-recorder left for this build, if the platform has a data
/// directory. Not in [`Paths`]: it is read once, to adopt, and never again.
fn legacy_library() -> Option<PathBuf> {
    Some(
        dirs::data_dir()?
            .join(LEGACY_IDENTIFIER)
            .join("library.sqlite3"),
    )
}

/// Why the daemon could not start.
#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    /// No `dirs::data_dir()`. On Windows that means no `%APPDATA%`, which
    /// means something is wrong with the profile rather than with us.
    #[error("no application data directory on this system")]
    NoDataDir,
    #[error("cannot create {path}: {source}")]
    DataDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot open the VOD library at {path}: {source}")]
    Db {
        path: PathBuf,
        #[source]
        source: db::DbError,
    },
    #[error("cannot start the async runtime: {0}")]
    Runtime(#[source] std::io::Error),
    #[error("cannot listen on {endpoint}: {source}")]
    Listen {
        endpoint: String,
        #[source]
        source: std::io::Error,
    },
}

impl DaemonError {
    /// What `kage --daemon` exits with. A library that cannot be opened has a
    /// code for each reason, which is how a window learns it.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Db { source, .. } => LibraryProblem::of(source).exit_code(),
            _ => 2,
        }
    }
}

/// How long the daemon waits, after saying it is going away, for its sessions
/// to put that on the wire.
///
/// Short because nothing is being waited *for* — the frame is already in each
/// session's channel and a local socket write is microseconds. It is a yield
/// with a floor, not a timeout.
const GOODBYE_GRACE: std::time::Duration = std::time::Duration::from_millis(100);

/// How long a clean stop waits for the capture backend to release its worker
/// before the process exits anyway (#293).
///
/// A bound on the exit, not on the worker: the backend keeps its own
/// timeouts, and a release still running when this runs out is left behind.
/// The process then exits, its job object closes, and the worker is killed,
/// which is how every clean stop ended before this existed. An idle worker
/// answers `Release` in well under a second, and a recording in flight has
/// been finalized before this is asked.
const RELEASE_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Everything the UI would ask an `AppHandle` for.
///
/// Resolved once, at startup, and then owned — the same shape `Ctx` already
/// uses, and for the same reason: a path re-derived per call is a path that
/// can change answer halfway through a session.
///
/// **Both processes use it**, the UI included, so one build's daemon and UI
/// cannot resolve different folders, and each build gets its own: under
/// `gg.kagerec` for release, `gg.kagerec.devtools` for
/// devtools (#222).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// `app_data_dir()`: the database, the logs, the recordings, the caches.
    pub data: PathBuf,
    pub logs: PathBuf,
    pub recordings: PathBuf,
    pub db: PathBuf,
    pub assets: PathBuf,
    pub fixtures: PathBuf,
    /// The bundled ffmpeg, if this build has one. `None` degrades the
    /// faststart remux and stem extraction rather than stopping a recording,
    /// exactly as it does in the UI.
    pub ffmpeg: Option<PathBuf>,
}

impl Paths {
    /// Mirrors what Tauri would resolve, without building a Tauri app.
    ///
    /// Two rules, both taken from Tauri's own source rather than guessed at:
    ///
    /// - `app_data_dir()` is `dirs::data_dir()` joined with the identifier.
    ///   The `dirs` crate is the one Tauri itself uses and is already in the
    ///   tree through it, so this is the same function producing the same
    ///   answer, not a second implementation of the same rule.
    /// - `BaseDirectory::Resource` is the executable's own directory on
    ///   Windows, which is where the bundle stages `ffmpeg/`.
    pub fn resolve() -> Result<Paths, DaemonError> {
        let data = dirs::data_dir()
            .ok_or(DaemonError::NoDataDir)?
            .join(IDENTIFIER);
        Ok(Paths {
            logs: data.join("logs"),
            recordings: data.join("recordings"),
            db: data.join("library.sqlite3"),
            assets: data.join("ddragon"),
            fixtures: data.join("fixtures"),
            ffmpeg: ffmpeg(),
            data,
        })
    }
}

/// The directory the bundle stages resources into, or `None` in the odd case
/// where this process cannot name its own executable.
///
/// Windows-only because nothing is staged anywhere else: off Windows there is
/// no bundled ffmpeg, so there is no resource to find.
#[cfg(target_os = "windows")]
fn resource_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(std::path::Path::to_path_buf)
}

#[cfg(target_os = "windows")]
fn ffmpeg() -> Option<PathBuf> {
    let path = resource_dir()?.join("ffmpeg").join("ffmpeg.exe");
    path.exists().then_some(path)
}

#[cfg(not(target_os = "windows"))]
fn ffmpeg() -> Option<PathBuf> {
    // Nothing is bundled off Windows; a locally installed ffmpeg is what makes
    // the trim and stem paths exercisable on a dev box.
    crate::which_ffmpeg()
}

/// Why the capture backend cannot run here, or `None` when it can: Windows
/// build 19041 or newer (`recorder::own::select::availability`). Whether this
/// machine has an encoder is `prepare`'s question, and its answer is the
/// backend's name: a refusal here is for what cannot change without a new
/// Windows.
///
/// **A devtools build can be told to ignore the floor**, with
/// `KAGE_IGNORE_OS_FLOOR=1` (`select::floor_ignored`), so the backend
/// can be tried below it, on Windows 10 1903 or 1909. A release build never
/// reads it. It is logged every time it lifts a refusal, and again at every
/// start.
#[cfg(target_os = "windows")]
fn capture_unavailable() -> Option<String> {
    use crate::recorder::own::select;
    let refused = match crate::recorder::own::windows_build() {
        Some(build) => select::availability(build),
        None => Some("could not read the Windows build number".to_string()),
    };
    let value = std::env::var(select::IGNORE_FLOOR_ENV).ok();
    match refused {
        Some(floor) if select::floor_ignored(cfg!(feature = "devtools"), value.as_deref()) => {
            warn!(
                "recorder",
                "{}=1: offering the own backend BELOW ITS OS FLOOR, for testing only: {floor}",
                select::IGNORE_FLOOR_ENV
            );
            None
        }
        refused => refused,
    }
}

/// The recorder this daemon records with.
///
/// On Windows it is the own backend, or a `FailedRecorder` carrying the
/// reason where that cannot run, rather than taking the process down: the
/// library, retention and the LCU watchers all work without it. Nothing is
/// ever recorded by something else in its place.
#[cfg(target_os = "windows")]
fn build_recorder() -> Box<dyn Recorder> {
    match capture_unavailable() {
        None => Box::new(crate::recorder::own::OwnRecorder::new(ffmpeg())),
        Some(why) => Box::new(crate::recorder::FailedRecorder(why)),
    }
}

/// Off Windows there is nothing to capture with, so the daemon builds
/// `StubRecorder`, which is what this dev loop has always recorded with on a
/// Linux or macOS box.
#[cfg(not(target_os = "windows"))]
fn build_recorder() -> Box<dyn Recorder> {
    Box::new(crate::recorder::stub::StubRecorder::new())
}

/// Run as the headless recorder daemon. Returns on shutdown, or immediately
/// with the reason it could not start.
///
/// **`Ok(())` also covers "one is already running."** A second `--daemon`
/// launch finds the endpoint owned and leaves quietly, exit code 0: it must
/// never signal the first to quit, because the first might be recording
/// (implementation plan §3.2, startup rule 3). Exiting non-zero would make a
/// perfectly correct login start look like a failure.
pub fn run() -> Result<(), DaemonError> {
    // The one failure with nowhere to go. Everything after this point is
    // recorded in `daemon.log`; a `Paths::resolve` that fails means there is no
    // directory to put a log in, so `main.rs`'s stderr is all there is, and in
    // a release build that is nowhere. It needs `dirs::data_dir()` to return
    // `None`, which on Windows means a profile with no `%APPDATA%`.
    let paths = Paths::resolve()?;

    // The runtime before anything that touches the endpoint: creating a named
    // pipe server registers it with the reactor, so it has to happen inside a
    // runtime context.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(DaemonError::Runtime)?;

    // The supervisor spawns its watchers through `tauri::async_runtime`, which
    // builds a runtime of its own the first time it is used. Pointing it here
    // instead is what keeps the daemon to one runtime rather than two, and is
    // the only line in this file that names `tauri` at all.
    tauri::async_runtime::set(runtime.handle().clone());

    // Setup on the runtime, because binding the endpoint registers it with the
    // reactor. What comes back is everything the rest of this function needs.
    let Some(daemon) = runtime.block_on(start(paths))? else {
        // Another daemon owns the endpoint. Startup rule 3: leave quietly.
        return Ok(());
    };

    // The accept loop runs on the runtime for the daemon's whole life. It ends
    // when `shutdown` fires, which is the only thing that ends it.
    let (shutdown, ends) = tokio::sync::oneshot::channel::<ShutdownReason>();
    let serving = runtime.spawn(accept_until_shutdown(
        daemon.listener,
        Arc::clone(&daemon.ctx),
        daemon.events.clone(),
        ends,
    ));

    // **The main thread belongs to whoever needs it.** On Windows that is the
    // Win32 message pump, because a tray icon's messages arrive on the thread
    // that created it and nothing else may own that thread. Everywhere else
    // there is no tray, so the main thread just waits for Ctrl-C.
    let reason = wait_for_shutdown(&runtime, &daemon.ctx, &daemon.events, shutdown);

    runtime.block_on(async move {
        // Stop taking clients before saying goodbye, so nothing connects
        // between the two and is told nothing.
        let _ = serving.await;
        finish(&daemon.ctx, &daemon.events, reason).await;
    });
    Ok(())
}

/// A daemon that is up: everything the main thread needs a handle on.
struct Started {
    listener: rpc::Listener,
    ctx: Arc<core::Ctx>,
    events: snapshot::Stream,
}

/// Blocks the main thread until something asks the daemon to stop, and returns
/// why.
///
/// Signalling `shutdown` is what ends the accept loop; this owns the only
/// sender, so there is exactly one way out.
fn wait_for_shutdown(
    runtime: &tokio::runtime::Runtime,
    ctx: &Arc<core::Ctx>,
    events: &snapshot::Stream,
    shutdown: tokio::sync::oneshot::Sender<ShutdownReason>,
) -> ShutdownReason {
    let reason = pump_until_quit(runtime, ctx, events);
    let _ = shutdown.send(reason);
    reason
}

/// The tray, on the main thread, until Quit.
///
/// Every menu click arrives here as a `TrayCommand`; the work each one implies
/// is handed elsewhere, because this thread is the message queue and anything
/// slow on it freezes the tray.
///
/// Compiled on every platform, with `pump::run` reporting "no tray here" off
/// Windows and this falling through to the Ctrl-C wait. That is not politeness
/// to other platforms: it is what puts this function in front of the compiler
/// on the box it is written on, which four Windows-only build failures in one
/// day argued for.
fn pump_until_quit(
    runtime: &tokio::runtime::Runtime,
    ctx: &Arc<core::Ctx>,
    events: &snapshot::Stream,
) -> ShutdownReason {
    let (tx, rx) = std::sync::mpsc::channel::<pump::TrayCommand>();

    // The commands are handled on a thread of their own rather than inline in
    // the pump: `pump::run` does not return until `WM_QUIT`, so there is no
    // "after the loop" to drain them in.
    let handler_ctx = Arc::clone(ctx);
    let handler_events = events.clone();
    std::thread::spawn(move || {
        for command in rx {
            match command {
                pump::TrayCommand::ShowUi(view) => {
                    show_ui(&handler_events, view);
                }
                pump::TrayCommand::Quit => {
                    // `is_recording` locks the recorder and returns; no runtime
                    // needed, and no `await` to hold anything across.
                    let recording = crate::core::is_recording(&handler_ctx).unwrap_or(false);
                    if pump::should_confirm_quit(recording) && !pump::confirm_quit_while_recording()
                    {
                        info!("tray", "quit cancelled: a recording is in flight");
                        continue;
                    }
                    pump::stop();
                }
            }
        }
    });

    if let Err(e) = pump::run(tx) {
        // On Windows this is a failure: no tray means no way to reach the app,
        // though the daemon still records, which is the thing worth keeping.
        // Off Windows it is the expected answer and not worth an ERROR in a
        // log someone is reading for real problems.
        if cfg!(windows) {
            error!("tray", "{e}");
        } else {
            info!("tray", "{e}");
        }
        // Without a pump there is nothing to end, so wait the way a
        // trayless platform does.
        match runtime.block_on(tokio::signal::ctrl_c()) {
            Ok(()) => info!("daemon", "interrupted, shutting down"),
            Err(e) => {
                error!("daemon", "cannot listen for Ctrl-C either: {e}");
                runtime.block_on(std::future::pending::<()>());
            }
        }
    }
    ShutdownReason::Quit
}

/// Asks whatever UI is listening to show itself, or starts one.
///
/// Published rather than sent, because the daemon does not track which client
/// is the main window. If nothing is subscribed there is no UI to ask, and the
/// tray's Open has to mean "start one" or it means nothing at all.
fn show_ui(events: &snapshot::Stream, view: Option<String>) {
    if events.has_subscribers() {
        events.publish(Event::ShowUi { view });
        return;
    }

    info!("tray", "no UI is connected; starting one");
    if let Err(e) = spawn::start_ui() {
        error!("tray", "could not start the UI: {e}");
    }
}

/// A notification about a library that would not open, unless the window that
/// started this daemon already says so or notifications are off.
fn tell_library_problem(paths: &Paths, problem: LibraryProblem) {
    let told = crate::launch::library_told(std::env::args().skip(1));
    let prefs = db::read_ui_prefs(&paths.db)
        .map(|prefs| core::NotificationPrefs::from_prefs(&prefs))
        .unwrap_or_default();
    if problem.should_notify(told, prefs) {
        let message = problem.message(
            &db::backup::folder(&paths.db),
            &paths.logs.join(log::Process::Daemon.file_name()),
        );
        notify::show_before_exit(message.title.to_string(), message.body);
    }
}

async fn start(paths: Paths) -> Result<Option<Started>, DaemonError> {
    // Before the endpoint, because on a dev box the endpoint is a socket
    // *inside* this directory and `bind` fails with a bare `No such file or
    // directory` if it is not there — which on a fresh machine is every first
    // run. Fatal if it fails: the database, the logs and the recordings all
    // live here, so there is nothing useful left to do.
    std::fs::create_dir_all(&paths.data).map_err(|source| DaemonError::DataDir {
        path: paths.data.clone(),
        source,
    })?;

    // **The log comes first, before anything that can fail.**
    //
    // It used to come after the bind, so that a second daemon finding the
    // endpoint owned would touch nothing. The cost of that ordering was
    // discovered the hard way: a daemon that died before the bind left no
    // trace anywhere, and on Windows `main.rs`'s stderr goes nowhere in a
    // release build, so the only symptom was a window that flashed and closed.
    // An hour went into finding that out, from a machine that could not run it.
    //
    // Opening the file is not what would have disturbed a running daemon's
    // history anyway. Rotation happens on *write*, past 5 MiB, and the quiet
    // path below writes nothing: it opens the file, finds the endpoint owned,
    // and exits. So the property that ordering protected is kept, and every
    // failure after this line is recorded.
    //
    // **Opened here, announced after the bind.** Saying "logging to ..." at
    // this point would put a line in the file on the quiet path too, which is
    // the property this is meant to keep. Found by checking rather than by
    // reasoning: a second daemon grew the log by 112 bytes.
    let log_file = log::init(&paths.logs, log::Process::Daemon);
    if log_file.is_none() {
        eprintln!("[log] could not open a log file; this session logs to stderr only");
    }
    // A panic on any thread goes into `daemon.log` as well as to stderr, which
    // a release build has nowhere to put. Without this a thread that panics
    // (#299's resume did, in a callback outside the runtime) leaves the daemon
    // quietly doing less, and the log simply stops.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let thread = std::thread::current();
        error!(
            "daemon",
            "thread '{}' panicked: {panic}",
            thread.name().unwrap_or("unnamed")
        );
        report(panic);
    }));

    let endpoint = rpc::endpoint(&paths.data);
    let listener = match rpc::Listener::bind(&endpoint) {
        Ok(Some(listener)) => listener,
        // Another daemon owns it. Nothing is written, which is the whole of
        // what the old ordering was protecting.
        Ok(None) => return Ok(None),
        Err(source) => {
            error!(
                "daemon",
                "cannot listen on {}: {source}",
                endpoint.display()
            );
            return Err(DaemonError::Listen {
                endpoint: endpoint.display().to_string(),
                source,
            });
        }
    };

    if let Some(path) = log_file {
        info!("daemon", "logging to {}", path.display());
    }
    // What our dependencies log through the `log` facade, into our files
    // rather than nowhere (#221). After the bind, like the line above: a
    // second daemon that is about to leave quietly has nothing to receive.
    log_bridge::install();
    // Which binary this session is, on the first line it writes. The file
    // name already separates the builds (#202), but a reinstall, an update or
    // a second daemon of the same build only shows up as a new pid or version.
    info!(
        "daemon",
        "Kage {} ({} build), pid {}",
        env!("CARGO_PKG_VERSION"),
        rpc::BUILD,
        std::process::id()
    );
    info!("daemon", "listening on {}", endpoint.display());

    // Before the supervisor starts polling — see `fixtures::set_base_dir`.
    fixtures::set_base_dir(paths.fixtures.clone());
    fixtures::init_from_env();
    if fixtures::enabled() {
        info!(
            "fixtures",
            "capturing API responses to {}",
            paths.fixtures.display()
        );
    }

    // Before the library is opened: once `Db::open` has migrated an empty file
    // there is no longer "no database yet". Runs once; see `db::adopt`.
    let legacy = legacy_library();
    match db::adopt::adopt_on_first_start(&paths.db, legacy.as_deref()) {
        db::adopt::Outcome::Nothing => {}
        db::adopt::Outcome::Adopted { recordings } => info!(
            "db",
            "adopted {recordings} recording(s) from {}; the recordings stay where they are",
            legacy
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        ),
        db::adopt::Outcome::Failed(reason) => error!(
            "db",
            "could not adopt the library at {}: {reason}; starting with an empty library",
            legacy
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        ),
    }

    let db = Arc::new(db::Db::open(&paths.db).map_err(|source| {
        // Every reason is fatal and none of them is visible without this:
        // `SchemaTooNew` after a downgrade is the one a person can act on, and
        // the daemon has no window to say so in.
        error!(
            "db",
            "cannot open the VOD library at {}: {source}",
            paths.db.display()
        );
        // Still holding the listener, so no second daemon starts meanwhile.
        tell_library_problem(&paths, LibraryProblem::of(&source));
        DaemonError::Db {
            path: paths.db.clone(),
            source,
        }
    })?);

    // **Built once, here.** Which backend you get depends on the OS and on
    // whether the backend can run on it, and the difference decides whether
    // recording works at all, so it is worth a line.
    let backend = build_recorder();
    info!("recorder", "backend: {}", backend.backend_name());
    let recorder: Arc<Mutex<Box<dyn Recorder>>> = Arc::new(Mutex::new(backend));

    let events = snapshot::Stream::new(rpc::Events::new());

    // Startup housekeeping, in the order `lib.rs` does it and for the same
    // reasons: a folder scan the app missed while it was closed, then a
    // retention pass that last session's crash may have skipped.

    // **First, and only here** (#150). A recording in flight when the last
    // daemon died left a row with no `finished_at`, holding the markers
    // written during the game. That row is hidden from the library and from
    // `reconcile`'s orphan sweep, and its file is skipped by the import pass,
    // so nothing else can ever reach it.
    //
    // It runs before the supervisor exists, which is what makes it safe: an
    // in-progress recording looks exactly like an abandoned one from the
    // database, and finishing the wrong one would put a half-written file in
    // the library. At this point in startup there is nothing recording to
    // confuse it with. The on-demand rescan deliberately does not call this.
    match db::reconcile::recover_unfinished(&db, paths.ffmpeg.as_deref()) {
        Ok(report)
            if report.recovered > 0 || report.abandoned_removed > 0 || report.still_writing > 0 =>
        {
            info!(
                "db",
                "startup recovery: finished {} interrupted recording(s), removed {} with no \
                 file, left {} still being written",
                report.recovered,
                report.abandoned_removed,
                report.still_writing
            );
            events.publish(Event::LibraryChanged {
                reason: LibraryChangeReason::Reconciled,
            });
        }
        Ok(_) => {}
        Err(e) => error!("db", "startup recovery failed: {e}"),
    }

    // After recovery and before the folder scan: a trim a kill interrupted
    // leaves its original beside the recording, or in place of it, and the
    // scan would delete the row and import the leftovers as recordings.
    let restored = trim::restore_interrupted_trims(&db);
    if restored > 0 {
        info!(
            "trim",
            "put back the original of {restored} interrupted trim(s)"
        );
    }

    match db::reconcile::reconcile(&db, &paths.recordings, paths.ffmpeg.as_deref()) {
        Ok(report) if report.orphans_removed > 0 || report.imported > 0 => {
            info!(
                "db",
                "startup reconcile: removed {} orphan row(s), imported {} untracked file(s)",
                report.orphans_removed,
                report.imported
            );
            events.publish(Event::LibraryChanged {
                reason: LibraryChangeReason::Reconciled,
            });
        }
        Ok(_) => {}
        Err(e) => error!("db", "startup reconcile failed: {e}"),
    }

    match db.get_retention_policy() {
        Ok(policy) => match retention::enforce_now(&db, &policy) {
            Ok(report) if !report.deleted.is_empty() => {
                info!(
                    "retention",
                    "startup enforcement: removed {} recording(s), freed {} bytes",
                    report.deleted.len(),
                    report.freed_bytes
                );
                events.publish(Event::RetentionRan {
                    deleted: report.deleted.clone(),
                    freed_bytes: report.freed_bytes,
                });
            }
            Ok(_) => {}
            Err(e) => error!("retention", "startup enforcement failed: {e}"),
        },
        Err(e) => error!("retention", "failed to load policy: {e}"),
    }

    let settler = settler(&events, &db, paths.ffmpeg.clone());

    // **`new_cyclic`, because the seams need things that do not exist yet.**
    // The update requester has to reach the supervisor and the database to
    // decide and to install, and `Ctx` owns the closure, so an owning handle
    // would be a cycle that neither end ever drops. The supervisor's notifier
    // needs the `Ctx`, which holds the supervisor, and its settle requester
    // needs the supervisor itself. `new_cyclic` hands out a `Weak` before the
    // value exists, which is the one way to close those loops without leaking
    // them. The supervisor gets all three of its callbacks as it is built, so
    // nothing it does can find one missing.
    let ctx = Arc::new_cyclic(|weak: &std::sync::Weak<core::Ctx>| {
        let supervisor = state_machine::Supervisor::with_callbacks(
            Arc::clone(&recorder),
            paths.recordings.clone(),
            Arc::clone(&db),
            |me| state_machine::supervisor::Callbacks {
                // Every contract event the supervisor produces, onto the wire.
                // This is the whole of what a connected client sees happen.
                on_contract_event: Some({
                    let events = events.clone();
                    Box::new(move |event| events.publish(event))
                }),
                // What a person is told about a game. The daemon's job for the
                // reason the split exists: a notification is for the moment
                // nobody is looking at a window, which is exactly when the UI
                // is not running.
                //
                // **A `Weak`, not an `Arc`.** `Ctx` holds the supervisor and
                // the supervisor holds this closure, so an owning handle would
                // be a cycle: two objects keeping each other alive for the life
                // of the process and dropped by neither. Upgrading per event
                // costs nothing at the rate these fire, and `None` means the
                // daemon is already tearing down, which is not a moment to
                // raise a toast.
                on_event: Some({
                    let ctx = weak.clone();
                    Box::new(move |event| {
                        if let Some(ctx) = ctx.upgrade() {
                            notify::on_supervisor_event(&ctx, event);
                        }
                    })
                }),
                settle_requester: Some(settle_requester(Arc::clone(&settler), me.clone())),
            },
        );
        let mut ctx = core::Ctx::new(
            Arc::clone(&recorder),
            supervisor,
            Arc::clone(&db),
            paths.recordings.clone(),
            paths.assets.clone(),
            paths.ffmpeg.clone(),
        );
        // This build's own folder for a capture check's file, named by the
        // identifier so `kage` and `kage-dev` never share one. Emptied once
        // here: a daemon killed mid-check leaves its file until then.
        let check_dir = std::env::temp_dir().join(format!("{IDENTIFIER}-capture-check"));
        core::clear_check_dir(&check_dir);
        ctx.set_check_dir(check_dir);
        {
            let events = events.clone();
            ctx.set_library_changed_notifier(Box::new(move || {
                // `Edited` because this seam is the one a *command* pulls: the
                // finalize, reconcile and retention paths publish their own
                // reason rather than coming through here.
                events.publish(Event::LibraryChanged {
                    reason: LibraryChangeReason::Edited,
                });
            }));
        }
        if crate::updates_enabled() {
            ctx.set_update_requester(update::requester(weak.clone(), events.clone()));
        }
        // How `quit_recorder` stops this process. Ending the message loop is
        // the whole of it: `pump_until_quit` returns, `wait_for_shutdown`
        // signals the accept loop, and `finish` finalizes whatever is being
        // recorded before the process exits. Exactly the path the tray's own
        // Quit takes, which is the point: there is one way for this daemon to
        // stop and both doors open onto it.
        //
        // Off Windows there is no message loop and `pump::stop` is a no-op, so
        // the command reports that it is shutting down and the daemon carries
        // on waiting for Ctrl-C. That is a dev-box shape rather than a shipped
        // one: `pump::run` already refused on this platform and said so.
        ctx.set_quit_requester(Box::new(pump::stop));
        // The device token goes in Credential Manager. Elsewhere the daemon
        // keeps the in-memory store `Ctx::new` gave it, which forgets the link
        // when the process ends: there is nothing to keep a secret in, and a
        // dev box is not a shipped one.
        //
        // Built as a local and shared afterwards: the upload queue's task
        // holds a second handle on it, and the setters need it unshared.
        let mut account = crate::cloud::account::Account::new();
        #[cfg(target_os = "windows")]
        account.set_store(Box::new(
            crate::cloud::account::credential_manager::CredentialStore::new(),
        ));
        // Said once, when the server stops accepting the token. Only the
        // server's 401 gets here: unlinking by hand does not.
        {
            let weak = weak.clone();
            account.set_on_unlinked(Box::new(move || {
                if let Some(ctx) = weak.upgrade() {
                    // The queue plans again, and the window hears it.
                    if let Some(uploads) = ctx.uploads.get() {
                        uploads.account_changed(None);
                    }
                    notify::notify(
                        &ctx,
                        core::NotifyKind::CloudUnlinked,
                        "Kage account unlinked",
                        "This PC was unlinked from your Kage account. You can link it again in Settings.",
                    );
                }
            }));
        }
        {
            let events = events.clone();
            account.set_on_link_changed(Box::new(move |link| {
                events.publish(Event::CloudLinkChanged { link });
            }));
        }
        ctx.cloud = Arc::new(account);
        // Start-on-login. `None` here is what the settings row renders as
        // "not available in this build", which is what it said on every build
        // between WS3.4 and #151: the commands moved to this process and the
        // seam stayed in the window.
        match autostart::RegistryAutostart::resolve() {
            Ok(autostart) => {
                // Before the seam is handed over, because this is about the
                // entry on disk rather than about the command that reads it:
                // an entry written before WS3.5 still names `--hidden`, which
                // no longer means anything, and this is what stops that
                // costing a window at every login rather than at one (#71).
                autostart.refresh_if_enabled();
                ctx.set_autostart(Box::new(autostart));
            }
            // Left unset rather than failing the daemon. Not being able to
            // name our own executable is not a reason to refuse to record;
            // the row goes back to saying the control is unavailable, which is
            // then true.
            Err(e) => warn!("autostart", "start-on-login is unavailable: {e}"),
        }
        ctx
    });

    // Last, once the `Ctx` is whole: pick up what an earlier run left
    // unsettled, then start the always-on lockfile watch. Both after the
    // callbacks are in place, which they have been since the supervisor was
    // built.
    settler.pick_up_at_start();

    // The upload queue. Before the supervisor starts, so the first phase it
    // publishes is heard. Nothing is stopped on shutdown: dropping the
    // runtime drops the run, and the parts the store holds stay on the row for
    // the resume.
    {
        let (handle, _task) = crate::cloud::queue::spawn(
            Arc::clone(&db),
            Arc::clone(&ctx.cloud),
            Arc::new(crate::cloud::queue::OwnReader),
            paths.recordings.clone(),
            Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            }),
            crate::cloud::queue::Timing::default(),
            Arc::new(
                crate::cloud::report::Report::new({
                    let events = events.clone();
                    // A `Weak`, not an `Arc`: `Ctx` holds the queue's `Handle` and
                    // the queue task holds this `Report`, so an `Arc` here would
                    // be a cycle and the task would never end.
                    //
                    // This relies on every `done` row passing through
                    // `Queue::mark_done` and then `row_written`, which publishes
                    // this event. A repeated `Done` is expected (the wait clears
                    // on the next pass) and harmless: the key is set by then.
                    let weak = Arc::downgrade(&ctx);
                    Arc::new(move |event| {
                        let done = match &event {
                            Event::UploadStateChanged {
                                recording_id,
                                state: Some(db::UploadState::Done),
                                ..
                            } => Some(*recording_id),
                            _ => None,
                        };
                        events.publish(event);
                        if let Some(id) = done
                            && let Some(ctx) = weak.upgrade()
                        {
                            notify::on_upload_done(&ctx, id);
                        }
                    })
                })
                .on_notice({
                    let weak = Arc::downgrade(&ctx);
                    Arc::new(move |notice| {
                        if let Some(ctx) = weak.upgrade() {
                            match notice {
                                crate::cloud::report::Notice::UploadFinished => {
                                    notify::on_upload_finished(&ctx);
                                }
                                crate::cloud::report::Notice::StorageFull => {
                                    notify::on_storage_full(&ctx);
                                }
                            }
                        }
                    })
                }),
            ),
            Arc::new(crate::cloud::metered::connection_is_metered),
            Arc::new(crate::cloud::audio::FfmpegCopy {
                ffmpeg: paths.ffmpeg.clone(),
            }),
        );
        // Windows says when the network changes; the queue also asks again
        // every minute while an upload is live. The guard lives as long as the
        // daemon.
        let network = handle.clone();
        Box::leak(Box::new(crate::cloud::metered::watch(move || {
            network.network_changed()
        })));
        let heard = handle.clone();
        events.set_tap(Box::new(move |event| heard.on_event(event)));
        // A rewritten scoreboard or gold curve of an uploaded recording is
        // sent again; `client_connected` reports them through this.
        let review = handle.clone();
        settler.set_on_review_data_changed(Box::new(move |ids| review.review_changed(ids)));

        // Recordings an older extraction wrote are re-derived from their
        // archived documents (#349), and a missing platform is read from the
        // archived match document: locally, no client, no network. Off the
        // runtime and not awaited, so a large library never delays the pipe
        // coming up; rows update in the open library through the event, like
        // any other edit. After the queue exists, so a rewritten scoreboard
        // can be sent again for an upload that is done.
        //
        // Recordings stored with a wrong start are repaired first
        // (`db::start_repair`), those recovered above among them, so one that
        // both change normally makes one send.
        {
            let db = db.clone();
            let events = events.clone();
            let queue = handle.clone();
            tokio::task::spawn_blocking(move || {
                let repaired = crate::db::start_repair::repair_starts(&db);
                let rederived = crate::derive::rederive_outdated(&db);
                if repaired > 0 || rederived.changed > 0 {
                    events.publish(Event::LibraryChanged {
                        reason: LibraryChangeReason::Edited,
                    });
                }
                queue.review_changed(rederived.scoreboards);
                // Always plans a pass, which sends an owed review and the skin
                // the pass above read for a VOD uploaded before it was kept.
                queue.review_owed();
            });
        }
        if ctx.uploads.set(handle).is_err() {
            warn!("cloud", "the upload queue was already set");
        }
    }
    ctx.supervisor.start();

    // The update check, which belongs here for the reason the whole split
    // does: whether an install may run is decided by whether a game is being
    // recorded, and this is the process that knows.
    update::spawn_checks(Arc::clone(&ctx), events.clone());

    Ok(Some(Started {
        listener,
        ctx,
        events,
    }))
}

/// Says goodbye and finalizes, in that order.
///
/// The plan's shutdown order: stop taking clients (the caller has already), say
/// why, then finalize. A recording in flight is worth more than a fast exit,
/// because losing it would leave a fragmented MP4 with no row, recoverable only
/// by the next startup's reconcile and stripped of its markers.
async fn finish(ctx: &Arc<core::Ctx>, events: &snapshot::Stream, reason: ShutdownReason) {
    events.publish(Event::DaemonShuttingDown { reason });
    // Long enough for the session tasks to write that frame. They each own
    // their own connection and are dropped with the runtime the moment this
    // returns, so without a pause the goodbye is a frame that was published and
    // never sent, and a UI that is told nothing shows a dead pipe instead of a
    // reason.
    tokio::time::sleep(GOODBYE_GRACE).await;

    let supervisor = Arc::clone(&ctx.supervisor);
    let finalized = tokio::task::spawn_blocking(move || supervisor.finalize_for_shutdown())
        .await
        .unwrap_or(false);
    if finalized {
        info!("daemon", "finalized an in-flight recording before exiting");
    }

    // **Release the capture backend rather than leaving its worker to the job
    // object** (#293). The worker sits in a kill-on-close job this process
    // owns, so exiting without this ends it anyway, but as a kill:
    // the worker never runs its own `Release`, and the logs cannot tell a
    // clean quit from a crash. `release` sends the worker `Release` and waits
    // for it to exit on its own, as it does when the League client closes; the
    // job stays as the backstop for a worker that will not go.
    //
    // After the finalize, because `release` is a no-op while recording.
    if !release_before_exit(Arc::clone(&ctx.recorder), RELEASE_GRACE) {
        warn!(
            "daemon",
            "the capture backend did not release within {RELEASE_GRACE:?}; exiting anyway, \
             and the job object ends its worker"
        );
    }
    info!("daemon", "stopped");
}

/// Releases `recorder` on a thread of its own and waits up to `grace` for it:
/// `true` if the release finished in time.
///
/// A plain thread rather than `spawn_blocking`, because dropping the runtime
/// waits for every blocking task: a release that outlived `grace` there would
/// hold the process open for as long as it liked, which is what the bound is
/// for. A thread still running when `main` returns is not waited for.
fn release_before_exit(
    recorder: Arc<Mutex<Box<dyn Recorder>>>,
    grace: std::time::Duration,
) -> bool {
    let (done, finished) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("release-on-exit".to_string())
        .spawn(move || {
            match recorder.lock() {
                Ok(mut backend) => backend.release(),
                Err(e) => warn!("daemon", "could not release the capture backend: {e}"),
            }
            let _ = done.send(());
        });
    match spawned {
        Ok(_) => finished.recv_timeout(grace).is_ok(),
        Err(e) => {
            warn!(
                "daemon",
                "could not start a thread to release the capture backend: {e}"
            );
            false
        }
    }
}

/// Serves clients until something asks the process to stop.
///
/// **What "something" is belongs to the caller**, which owns the main thread
/// and therefore knows: a tray Quit on Windows, Ctrl-C everywhere else, and
/// WS3.6's "an installer is about to replace this binary". This loop only needs
/// to hear that it happened.
async fn accept_until_shutdown(
    mut listener: rpc::Listener,
    ctx: Arc<core::Ctx>,
    events: snapshot::Stream,
    ends: tokio::sync::oneshot::Receiver<ShutdownReason>,
) {
    let ctx = &ctx;
    let events = &events;
    tokio::pin!(ends);
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(stream) => {
                    let ctx = Arc::clone(ctx);
                    let subscription = events.events();
                    let source = events.source(Arc::clone(&ctx));
                    // One task per connection, and nothing shared but the
                    // context: a client that stops reading stalls itself.
                    tokio::spawn(async move {
                        if let Err(e) = rpc::serve(stream, ctx, subscription, source).await {
                            warn!("rpc", "session ended: {e}");
                        }
                    });
                }
                // Not fatal: one refused connection is not a reason to stop
                // recording. A listener that fails every time spins, which the
                // log makes visible.
                Err(e) => warn!("rpc", "could not accept a client: {e}"),
            },
            // A closed channel means the sender went away without sending,
            // which nothing does on purpose; treat it as a stop rather than
            // looping on a dead future.
            _ = &mut ends => return,
        }
    }
}

/// Builds what settles a recording: the `Settler`, which picks up what an
/// earlier run left unsettled once `pick_up_at_start` is called.
///
/// **The `Settler` spawns through a handle taken here, never `tokio::spawn`.**
/// A finalize is not always on the runtime: the one a lost capture triggers
/// (#299) runs on a plain thread, where `tokio::spawn` panics for want of a
/// runtime, under the recorder lock. A panic there still costs that finalize,
/// and the supervisor recovers the lock it poisoned rather than refusing every
/// later start, but the handle is what keeps the finalize from panicking at
/// all. Must be called on the runtime, as `start` does, and is not awaited.
fn settler(
    events: &snapshot::Stream,
    db: &Arc<db::Db>,
    ffmpeg: Option<PathBuf>,
) -> Arc<crate::settle::run::Settler> {
    let publisher = {
        let events = events.clone();
        Arc::new(move |event| events.publish(event))
    };
    crate::settle::run::Settler::new(
        Arc::clone(db),
        publisher,
        ffmpeg,
        tokio::runtime::Handle::current(),
    )
}

/// What the supervisor calls to ask for settling.
///
/// It must return immediately: it is called from inside `stop_recording`, under
/// the recorder lock, where blocking would hold up the 1 Hz status poll and the
/// start of the next game. It only spawns, through the `Settler`'s handle, and
/// takes no supervisor lock when called.
///
/// `supervisor` is a `Weak` because the closure lives inside the supervisor, and
/// a strong reference back to it would be a cycle neither could drop.
fn settle_requester(
    settler: Arc<crate::settle::run::Settler>,
    supervisor: std::sync::Weak<state_machine::Supervisor>,
) -> state_machine::supervisor::SettleRequester {
    use state_machine::supervisor::SettleRequest;

    Box::new(move |request| match request {
        SettleRequest::Finalized {
            recording_id,
            summary,
        } => settler.finalized(recording_id, summary.map(|request| *request)),
        SettleRequest::ClientConnected(lockfile) => {
            let supervisor = supervisor.clone();
            settler.client_connected(lockfile, move || {
                supervisor.upgrade().is_some_and(|s| {
                    matches!(
                        s.status().state,
                        state_machine::GameState::Idle | state_machine::GameState::ClientRunning
                    )
                })
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one value the daemon and the UI must resolve identically, pinned
    /// against the files Tauri reads: each build's constant against its own
    /// config, and this build's `IDENTIFIER` against what the CLI would merge
    /// (`tauri.devtools.conf.json` layered over `tauri.conf.json` for devtools).
    ///
    /// A mismatch is not a crash but something worse: two processes, two data
    /// directories, two databases, and a daemon recording flawlessly into a
    /// library the UI has never heard of.
    #[test]
    fn the_identifier_matches_tauri_conf() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let devtools: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.devtools.conf.json")).unwrap();
        assert_eq!(
            conf["identifier"].as_str(),
            Some(RELEASE_IDENTIFIER),
            "RELEASE_IDENTIFIER and tauri.conf.json's identifier decide the same directory"
        );
        assert_eq!(
            devtools["identifier"].as_str(),
            Some(DEVTOOLS_IDENTIFIER),
            "DEVTOOLS_IDENTIFIER and tauri.devtools.conf.json's identifier decide the same directory"
        );

        let merged = if cfg!(feature = "devtools") {
            &devtools
        } else {
            &conf
        };
        assert_eq!(
            merged["identifier"].as_str(),
            Some(IDENTIFIER),
            "daemon::IDENTIFIER must be the identifier this build's bundle is made with"
        );
    }

    /// Each build may play the recordings in its own ninja-recorder folder and
    /// no other. The devtools overlay repeats the whole scope because the CLI's
    /// `--config` merge replaces arrays wholesale. Nothing is served from the
    /// old `audio-tracks`: stems are extracted into Kage's own folder.
    #[test]
    fn each_build_may_play_its_own_old_recordings() {
        let scope = |conf: &str| -> Vec<String> {
            let v: serde_json::Value = serde_json::from_str(conf).unwrap();
            v["app"]["security"]["assetProtocol"]["scope"]
                .as_array()
                .expect("an assetProtocol scope")
                .iter()
                .map(|e| e.as_str().unwrap().to_owned())
                .collect()
        };
        let release = scope(include_str!("../../tauri.conf.json"));
        let devtools = scope(include_str!("../../tauri.devtools.conf.json"));
        let old = |id: &str| format!("$DATA/{id}/recordings/*");

        assert!(release.contains(&old(LEGACY_RELEASE_IDENTIFIER)));
        assert!(!release.contains(&old(LEGACY_DEVTOOLS_IDENTIFIER)));

        assert!(devtools.contains(&old(LEGACY_DEVTOOLS_IDENTIFIER)));
        assert!(!devtools.contains(&old(LEGACY_RELEASE_IDENTIFIER)));
        for entry in release.iter().filter(|e| e.starts_with("$APPDATA")) {
            assert!(devtools.contains(entry), "devtools scope lacks {entry}");
        }
        for entry in release.iter().chain(&devtools) {
            assert!(
                !(entry.starts_with("$DATA") && entry.contains("audio-tracks")),
                "nothing is served from an old audio-tracks folder: {entry}"
            );
        }
    }

    /// The two builds keep their data apart (#222). While they shared one
    /// folder, running both recorded every game twice into one file, wrote one
    /// `recordings` table and ran one resume sweep from two daemons.
    #[test]
    fn the_two_builds_have_separate_data_directories() {
        assert_eq!(RELEASE_IDENTIFIER, "gg.kagerec");
        assert_eq!(DEVTOOLS_IDENTIFIER, "gg.kagerec.devtools");
        assert_eq!(
            IDENTIFIER,
            if cfg!(feature = "devtools") {
                DEVTOOLS_IDENTIFIER
            } else {
                RELEASE_IDENTIFIER
            }
        );

        let Ok(paths) = Paths::resolve() else {
            // No `dirs::data_dir()` on this machine; nothing to check.
            return;
        };
        let other = if cfg!(feature = "devtools") {
            RELEASE_IDENTIFIER
        } else {
            DEVTOOLS_IDENTIFIER
        };
        let other_data = paths
            .data
            .parent()
            .expect("the data dir has a parent")
            .join(other);
        assert_ne!(paths.data, other_data);
        // Component-wise, so `gg.kagerec.devtools` is not "inside"
        // `gg.kagerec`, which a string prefix would claim it was.
        for path in [
            &paths.data,
            &paths.logs,
            &paths.recordings,
            &paths.db,
            &paths.assets,
            &paths.fixtures,
        ] {
            assert!(
                !path.starts_with(&other_data),
                "{} is inside the other build's data directory",
                path.display()
            );
        }
    }

    /// ffmpeg is found by path, and that path is spelled three times: in
    /// `ffmpeg()` here, in `lib.rs::ffmpeg_path` and in the bundle's resource
    /// map, which is the one this can read. It is optional at run time, so a
    /// build that staged it somewhere the daemon does not look would pass
    /// every other gate and show up as recordings that cannot be scrubbed.
    #[test]
    fn the_bundle_stages_ffmpeg_where_it_is_looked_for() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.windows.conf.json")).unwrap();
        assert_eq!(
            conf["bundle"]["resources"]["target/ffmpeg"].as_str(),
            Some("ffmpeg"),
            "ffmpeg is looked for at <resources>/ffmpeg/ffmpeg.exe"
        );
    }

    /// Every path the daemon uses hangs off the data directory, which is what
    /// makes "the UI and the daemon agree" a single question rather than six.
    #[test]
    fn every_path_sits_under_the_data_directory() {
        let Ok(paths) = Paths::resolve() else {
            // No `dirs::data_dir()` on this machine; nothing to check.
            return;
        };
        assert_eq!(
            paths.data.file_name().and_then(|n| n.to_str()),
            Some(IDENTIFIER)
        );
        for path in [
            &paths.logs,
            &paths.recordings,
            &paths.db,
            &paths.assets,
            &paths.fixtures,
        ] {
            assert!(
                path.starts_with(&paths.data),
                "{} escaped the data directory",
                path.display()
            );
        }
    }

    /// A recorder that only answers `release`: after `delay`, then telling
    /// `released`.
    struct Releasing {
        delay: std::time::Duration,
        released: std::sync::mpsc::Sender<()>,
    }

    impl Recorder for Releasing {
        fn start(
            &mut self,
            _: crate::recorder::RecordConfig,
        ) -> Result<(), crate::recorder::RecorderError> {
            unreachable!("nothing here records")
        }
        fn stop(
            &mut self,
        ) -> Result<crate::recorder::RecordingOutput, crate::recorder::RecorderError> {
            unreachable!("nor stops")
        }
        fn is_recording(&self) -> bool {
            false
        }
        fn backend_name(&self) -> String {
            "releasing".to_string()
        }
        fn release(&mut self) {
            std::thread::sleep(self.delay);
            let _ = self.released.send(());
        }
    }

    fn releasing(
        delay: std::time::Duration,
    ) -> (Arc<Mutex<Box<dyn Recorder>>>, std::sync::mpsc::Receiver<()>) {
        let (released, heard) = std::sync::mpsc::channel();
        let recorder: Box<dyn Recorder> = Box::new(Releasing { delay, released });
        (Arc::new(Mutex::new(recorder)), heard)
    }

    /// A clean stop releases the backend, which is what sends its worker
    /// `Release` instead of leaving it to the job object's kill (#293).
    #[test]
    fn a_clean_stop_releases_the_capture_backend() {
        let (recorder, heard) = releasing(std::time::Duration::ZERO);
        assert!(release_before_exit(
            recorder,
            std::time::Duration::from_secs(5)
        ));
        heard.try_recv().expect("release was never called");
    }

    /// A release that will not finish does not hold the exit: the daemon
    /// gives up at the grace, and the job object is left to end the worker.
    #[test]
    fn a_release_that_hangs_does_not_hold_the_exit() {
        let (recorder, _heard) = releasing(std::time::Duration::from_secs(30));
        let started = std::time::Instant::now();
        assert!(!release_before_exit(
            recorder,
            std::time::Duration::from_millis(100)
        ));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "waited for the release"
        );
    }
}
