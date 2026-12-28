//! UI-side helper: start the daemon if none is listening. WS3 task 3.5.
//!
//! The daemon is normally already running by the time the UI looks for it,
//! because the `Run` key starts one at login. This is the other path: a first
//! launch on a machine where autostart was never turned on, a daemon that
//! crashed, or a user who quit it and then opened the app. None of those should
//! be a dialog telling someone to go and start a background process.
//!
//! ## Probing is connecting
//!
//! There is no "is it running" call, and there should not be: any answer other
//! than an open connection is a guess that can be stale by the time it is
//! acted on. So the probe *is* `rpc::connect`, and its success is the thing the
//! caller wanted anyway. A daemon that answers is a daemon that is up, and the
//! connection is already made.
//!
//! ## Why this lives in `daemon/` rather than `ui/`
//!
//! The two sides have to agree on the address and the argument list. The
//! address they already share through `rpc::endpoint` and `rpc::connect`; this
//! file is the other half, and it sits beside them so a change to one is a
//! change in front of the other. `launch::DAEMON_FLAG` is the same agreement
//! written a third time, into the registry, by whichever build the user had
//! when they ticked the box.
//!
//! ## Nothing calls this yet
//!
//! The UI has no transport wired to its webview until the rest of WS3.4 lands,
//! so the only caller today is the tests, which drive it against a real
//! listener. Same treatment, and the same reason, as `ui::client`.

use std::io;
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::daemon::library_problem::LibraryProblem;
use crate::daemon::rpc::{self, ClientStream};
use crate::launch::{DAEMON_FLAG, LIBRARY_TOLD_FLAG};
use crate::{info, warn};

/// How long to keep trying after asking for a daemon.
///
/// Generous because the first launch after an install is the slow one: a cold
/// binary, a database that may have migrations to run, and a folder scan before
/// the endpoint is answering. Being told "the recorder would not start" when it
/// was four seconds from ready would be the worse failure.
#[cfg_attr(not(test), allow(dead_code))]
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// How long to leave a started daemon alone before starting another.
///
/// **The bug this exists for.** `connect_or_start` is handed to
/// `ui::client::spawn` as its *connect factory*, and that factory is called
/// again on every reconnect: a connect with a side effect, which was a mistake.
/// With a daemon that starts, nothing notices. With one that fails to start,
/// the UI spawned a fresh process every backoff round, each of which flashed a
/// console window and died, forever.
///
/// Fifteen seconds is long enough that a person sees at most one flash rather
/// than a strobe, and short enough that a daemon killed mid-game is back before
/// the next one starts. Between attempts the client's own backoff keeps trying
/// to *connect*, which is what recovers when the daemon is merely slow.
const RESTART_COOLDOWN: Duration = Duration::from_secs(15);

/// The gap after a daemon first fails on the library, doubling each time it
/// fails again, and where it stops.
///
/// Every retry after a failed migration copies the whole library again, and the
/// process retrying outlives its window.
const LIBRARY_COOLDOWN: Duration = Duration::from_secs(60);
const LIBRARY_COOLDOWN_MAX: Duration = Duration::from_secs(30 * 60);

/// How long a daemon whose connection failed is given to exit, so that its exit
/// code can be read. The endpoint closes a moment before the process ends.
const EXIT_WAIT: Duration = Duration::from_secs(1);

/// The gap between attempts while waiting for it to come up.
///
/// Flat rather than exponential, unlike `ui::client`'s reconnect backoff, and
/// the difference is deliberate: that loop runs forever against a daemon that
/// may never return, so it has to back off. This one runs against a process we
/// just started, for ten seconds, and the only thing a growing delay would buy
/// is a slower first launch.
const RETRY_EVERY: Duration = Duration::from_millis(100);

/// Connects to the daemon, starting one if nothing answers.
///
/// A daemon that could not open the library comes back as an `io::Error` that
/// carries its [`LibraryProblem`].
#[cfg_attr(not(test), allow(dead_code))]
pub async fn connect_or_start(endpoint: &Path) -> io::Result<impl ClientStream + use<>> {
    connect_or_start_with(endpoint, START_TIMEOUT, &STARTER, start_daemon).await
}

/// A session with a daemon got as far as `hello`, so whatever was wrong with
/// the library is over.
pub fn session_connected() {
    lock(&STARTER).forget_problem();
}

/// What this process remembers of the daemons it has started.
struct Starter {
    /// Kept after a connection succeeds: the endpoint is bound before the
    /// library is opened, so a daemon that cannot open it exits afterwards.
    child: Option<Child>,
    /// Why the last started daemon to end could not open the library.
    problem: Option<LibraryProblem>,
    /// How many in a row have ended that way.
    failures: u32,
    /// The last start, or the last library failure if that came later.
    since: Option<Instant>,
}

static STARTER: Mutex<Starter> = Mutex::new(Starter::new());

/// A poisoned lock means a panic while holding it, which nothing on this path
/// can do. The state is plain values, so it is used as it is.
fn lock(held: &Mutex<Starter>) -> MutexGuard<'_, Starter> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long to wait before another start, after `failures` library problems
/// in a row.
fn restart_gap(failures: u32) -> Duration {
    match failures.checked_sub(1) {
        None => RESTART_COOLDOWN,
        Some(doublings) => LIBRARY_COOLDOWN
            .saturating_mul(2u32.saturating_pow(doublings))
            .min(LIBRARY_COOLDOWN_MAX),
    }
}

impl Starter {
    const fn new() -> Self {
        Self {
            child: None,
            problem: None,
            failures: 0,
            since: None,
        }
    }

    /// Whether enough time has passed to start another daemon.
    ///
    /// Records the attempt as a side effect, so two callers racing cannot both
    /// get `true`. See `RESTART_COOLDOWN` for the failure this prevents.
    fn may_start(&mut self, now: Instant) -> bool {
        let due = self
            .since
            .is_none_or(|since| now.duration_since(since) >= restart_gap(self.failures));
        if due {
            self.since = Some(now);
        }
        due
    }

    /// Takes in the exit of the held daemon, if it has ended.
    fn reap(&mut self, now: Instant) -> Option<ExitStatus> {
        let status = match self.child.as_mut()?.try_wait() {
            Ok(None) => return None,
            Ok(Some(status)) => status,
            Err(e) => {
                warn!(
                    "daemon",
                    "cannot ask after the daemon that was started: {e}"
                );
                self.child = None;
                return None;
            }
        };
        self.child = None;
        match status.code().and_then(LibraryProblem::from_exit_code) {
            Some(problem) => {
                warn!("daemon", "the daemon exited ({status}): {problem}");
                self.problem = Some(problem);
                self.failures = self.failures.saturating_add(1);
                self.since = Some(now);
            }
            None => self.forget_problem(),
        }
        Some(status)
    }

    fn forget_problem(&mut self) {
        self.problem = None;
        self.failures = 0;
    }
}

/// The testable half: the same logic, with the deadline, the state and the
/// spawn supplied.
///
/// A test cannot launch the real executable, because the thing running it is
/// `cargo test` rather than `kage`. Injecting the spawn is what lets
/// the decision — probe, start, wait, give up — be exercised without one.
/// `start` is given what the person has already been told.
async fn connect_or_start_with<F>(
    endpoint: &Path,
    within: Duration,
    held: &Mutex<Starter>,
    start: F,
) -> io::Result<impl ClientStream + use<F>>
where
    F: FnOnce(Option<LibraryProblem>) -> io::Result<Option<Child>>,
{
    // The common case, and the only one that costs nothing: a daemon started at
    // login is already listening.
    if let Ok(stream) = rpc::connect(endpoint).await {
        return Ok(stream);
    }

    // A daemon this process started may be on its way out, and its exit code
    // decides how long to wait before the next one.
    let patience = Instant::now() + EXIT_WAIT;
    loop {
        let running = {
            let mut held = lock(held);
            held.reap(Instant::now());
            held.child.is_some()
        };
        if !running || Instant::now() >= patience {
            break;
        }
        tokio::time::sleep(RETRY_EVERY).await;
    }

    // Nothing answered, but something was started recently enough that another
    // would just be a second process racing the first to the same endpoint.
    // Report why and let the caller's backoff come round again.
    let (due, told) = {
        let mut held = lock(held);
        (held.may_start(Instant::now()), held.problem)
    };
    if !due {
        return Err(match told {
            Some(problem) => io::Error::other(problem),
            None => io::Error::new(
                io::ErrorKind::NotConnected,
                "no daemon is listening, and one was started too recently to start another",
            ),
        });
    }

    info!(
        "daemon",
        "no daemon is listening on {}; starting one",
        endpoint.display()
    );
    if let Some(child) = start(told)? {
        lock(held).child = Some(child);
    }

    // `Instant` rather than a fixed attempt count: what matters is how long a
    // person has been waiting, and an attempt that takes a moment to fail
    // should not buy extra tries.
    let deadline = Instant::now() + within;
    let mut last: Option<io::Error> = None;
    let mut exited: Option<ExitStatus> = None;
    while Instant::now() < deadline {
        match rpc::connect(endpoint).await {
            Ok(stream) => return Ok(stream),
            Err(e) => last = Some(e),
        }
        {
            let mut held = lock(held);
            if let Some(status) = held.reap(Instant::now()) {
                if let Some(problem) = held.problem {
                    return Err(io::Error::other(problem));
                }
                exited = Some(status);
            }
        }
        tokio::time::sleep(RETRY_EVERY).await;
    }

    // The daemon was asked for and never answered. A daemon that *exited* is a
    // different problem from one that is slow, and its exit code is the only
    // thing this side can learn about why.
    //
    // Without this the symptom is a console window that flashes and closes,
    // and nothing anywhere saying what happened. With it there is a line naming
    // the code, which points at the daemon's log and the reason it recorded.
    // Named through `log`, because the file is per build (#202).
    if let Some(status) = exited {
        let log_name = crate::log::Process::Daemon.file_name();
        warn!(
            "daemon",
            "the daemon exited immediately ({status}); see {log_name}"
        );
        return Err(io::Error::other(format!(
            "the recorder exited straight away ({status}). Its log is in \
             app_data_dir()/logs/{log_name}"
        )));
    }

    // Still running, but not answering. Reported rather than retried forever:
    // something is wrong that waiting will not fix, and the caller can say so
    // while the reconnect loop keeps trying in the background.
    let why = last.unwrap_or_else(|| io::Error::other("no connection attempt was made"));
    warn!("daemon", "a daemon was started but never answered: {why}");
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!("started a daemon but it did not answer within {within:?}: {why}"),
    ))
}

/// What a started daemon is given: `--daemon`, and what the person has already
/// been told, so that it does not notify about the same thing again.
fn daemon_args(told: Option<LibraryProblem>) -> Vec<String> {
    let mut args = vec![DAEMON_FLAG.to_string()];
    args.extend(told.map(|problem| format!("{LIBRARY_TOLD_FLAG}{}", problem.exit_code())));
    args
}

/// Launches this same executable with `--daemon`, detached.
///
/// One binary in two roles, so the path is our own
/// ([DEVELOPMENT.md §12](../../../DEVELOPMENT.md)). That also means the daemon
/// and the UI can never be different builds by accident, which is the failure
/// `hello`'s protocol check exists to catch and would rather not have to.
#[cfg_attr(not(test), allow(dead_code))]
fn start_daemon(told: Option<LibraryProblem>) -> io::Result<Option<Child>> {
    let exe = std::env::current_exe()?;
    let mut command = std::process::Command::new(exe);
    command
        .args(daemon_args(told))
        // All three, because the child outlives us. A daemon holding the UI's
        // stdout keeps that pipe open after the UI is gone, and a daemon
        // writing to a console the UI owned writes into a window that is about
        // to close.
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // `DETACHED_PROCESS`: the daemon gets no console at all, rather than
        // inheriting the one a `tauri dev` run is using. Spelled out for the
        // same reason `ffmpeg_command`'s `CREATE_NO_WINDOW` is — it lives
        // behind a `windows` crate feature this build does not otherwise need,
        // and the value is fixed ABI.
        //
        // Not `CREATE_NO_WINDOW`, which asks for a new console and then hides
        // it. The two are contradictory and the daemon wants neither: a
        // release build is a Windows-subsystem binary with no console to begin
        // with.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(DETACHED_PROCESS);
    }

    // The handle is **kept**, so that a daemon which exits can be asked what
    // its exit code was rather than leaving a console flash as the only
    // evidence. Nothing here waits on the daemon and nothing should.
    Ok(Some(command.spawn()?))
}

/// Starts the UI, from the daemon.
///
/// The other direction of this module: `connect_or_start` is the UI starting a
/// daemon, and this is the daemon's tray opening a window. Same executable,
/// same reasoning about which flags mean what, so it lives beside it rather
/// than in `pump`.
///
/// **No flag at all**, which is the whole argument: `Launch::Ui` is the default
/// and it is what creates a window. `--hidden` would start a UI with no window,
/// which is the opposite of what a person clicking Open wants.
///
/// Nothing here checks whether a UI is already running. The caller does, by
/// asking whether anything is subscribed to the daemon's events, because a UI
/// that is running is by definition connected.
pub fn start_ui() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut command = std::process::Command::new(exe);
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // Same flag and the same reason as `start_daemon`: no console, rather
        // than a new hidden one. The UI is a Windows-subsystem binary in
        // release and has no console to begin with.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(DETACHED_PROCESS);
    }

    command.spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::rpc::Listener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A unique endpoint per test, for the reason `rpc`'s own tests spell out:
    /// on Windows the namespace is shared with any daemon already running on
    /// the machine.
    fn test_endpoint() -> std::path::PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let unique = format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );

        #[cfg(windows)]
        {
            std::path::PathBuf::from(format!(r"\\.\pipe\kage-spawn-test.{unique}"))
        }
        #[cfg(unix)]
        {
            let dir = std::env::temp_dir().join(format!("kage-spawn-test-{unique}"));
            std::fs::create_dir_all(&dir).unwrap();
            dir.join("daemon.sock")
        }
    }

    fn fresh() -> Mutex<Starter> {
        Mutex::new(Starter::new())
    }

    /// A process that ends at once with `code`, standing in for a daemon.
    fn exits_with(code: i32) -> io::Result<Option<Child>> {
        #[cfg(windows)]
        let child = std::process::Command::new("cmd")
            .args(["/C", "exit", &code.to_string()])
            .spawn()?;
        #[cfg(unix)]
        let child = std::process::Command::new("sh")
            .args(["-c", &format!("exit {code}")])
            .spawn()?;
        Ok(Some(child))
    }

    /// The path taken at every login after the first: a daemon is already up,
    /// and starting a second would mean two processes racing for one recorder
    /// before the single-instance check sent one of them away.
    #[tokio::test]
    async fn a_daemon_that_answers_is_not_started_again() {
        let endpoint = test_endpoint();
        let _listener = Listener::bind(&endpoint)
            .unwrap()
            .expect("a fresh endpoint is free");

        let started = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&started);
        let stream =
            connect_or_start_with(&endpoint, Duration::from_secs(5), &fresh(), move |_| {
                counter.fetch_add(1, Ordering::Relaxed);
                Ok(None)
            })
            .await;

        assert!(
            stream.is_ok(),
            "an answering daemon should just be connected to"
        );
        assert_eq!(
            started.load(Ordering::Relaxed),
            0,
            "nothing should have been started"
        );
    }

    /// The recovery path: nothing is listening, so one is started and then
    /// waited for. The stand-in binds the endpoint from inside the spawn, which
    /// is what a real daemon does a moment after being launched.
    #[tokio::test]
    async fn nothing_listening_starts_one_and_waits_for_it() {
        let endpoint = test_endpoint();
        let bound = endpoint.clone();
        let held = Arc::new(std::sync::Mutex::new(None));
        let keep = Arc::clone(&held);

        let stream =
            connect_or_start_with(&endpoint, Duration::from_secs(5), &fresh(), move |_| {
                // Held for the length of the test: a listener dropped here would
                // take the endpoint away again before the retry could reach it.
                *keep.lock().unwrap() = Listener::bind(&bound)?;
                Ok(None)
            })
            .await;

        assert!(
            stream.is_ok(),
            "the daemon came up and should have been connected to"
        );
        assert!(
            held.lock().unwrap().is_some(),
            "the stand-in daemon bound the endpoint"
        );
    }

    /// A spawn that cannot even be launched is reported straight away rather
    /// than waited out. The usual cause is an executable that has been moved or
    /// deleted, and ten seconds of retrying would not find it.
    #[tokio::test]
    async fn a_spawn_that_fails_is_reported_immediately() {
        let endpoint = test_endpoint();
        let started = std::time::Instant::now();

        let result = connect_or_start_with(&endpoint, Duration::from_secs(30), &fresh(), |_| {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no such executable",
            ))
        })
        .await;

        let error = result.err().expect("a failed spawn is an error");
        assert_eq!(
            error.kind(),
            io::ErrorKind::NotFound,
            "the spawn's own error survives"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a failed spawn must not wait out the timeout"
        );
    }

    /// The gate itself, which is what stops the UI spawning a daemon every
    /// backoff round when one cannot start.
    #[test]
    fn a_second_start_is_refused_until_the_cooldown_passes() {
        let mut starter = Starter::new();
        let now = Instant::now();
        assert!(starter.may_start(now), "the first attempt is allowed");
        assert!(!starter.may_start(now), "a second straight away is not");
        assert!(!starter.may_start(now + Duration::from_secs(14)));
        assert!(starter.may_start(now + Duration::from_secs(15)));
    }

    #[test]
    fn the_gap_grows_after_a_library_problem_and_stops_growing() {
        assert_eq!(restart_gap(0), Duration::from_secs(15));
        for (failures, minutes) in [(1, 1), (2, 2), (3, 4), (4, 8), (5, 16), (6, 30), (99, 30)] {
            assert_eq!(restart_gap(failures), Duration::from_secs(minutes * 60));
        }
    }

    /// A daemon that exits over the library is reported at once, the reason is
    /// kept while no start is due, and the next start is told of it.
    #[tokio::test]
    async fn a_library_problem_is_returned_kept_and_passed_on() {
        let endpoint = test_endpoint();
        let held = fresh();
        let began = Instant::now();

        let result = connect_or_start_with(&endpoint, Duration::from_secs(30), &held, |told| {
            assert_eq!(told, None, "the first start has nothing to pass on");
            exits_with(4)
        })
        .await;
        assert_eq!(
            result.err().as_ref().and_then(LibraryProblem::carried),
            Some(LibraryProblem::CopyFailed)
        );
        assert!(began.elapsed() < Duration::from_secs(10));

        let result = connect_or_start_with(&endpoint, Duration::from_secs(30), &held, |_| {
            panic!("no start is due")
        })
        .await;
        assert_eq!(
            result.err().as_ref().and_then(LibraryProblem::carried),
            Some(LibraryProblem::CopyFailed)
        );

        lock(&held).since = None;
        let mut passed = None;
        let _ = connect_or_start_with(&endpoint, Duration::from_millis(100), &held, |told| {
            passed = told;
            Ok(None)
        })
        .await;
        assert_eq!(passed, Some(LibraryProblem::CopyFailed));
    }

    /// The connection succeeds first, because the endpoint is bound before the
    /// library is opened, and the daemon exits afterwards.
    #[tokio::test]
    async fn a_daemon_that_answered_and_then_exited_still_says_why() {
        let endpoint = test_endpoint();
        let held = fresh();
        {
            let mut held = lock(&held);
            held.since = Some(Instant::now());
            held.child = exits_with(5).unwrap();
            // `cmd` on a loaded Windows machine can take longer than
            // `EXIT_WAIT` to end. Elsewhere the wait is left to the code.
            #[cfg(windows)]
            held.child.as_mut().unwrap().wait().unwrap();
        }

        let result = connect_or_start_with(&endpoint, Duration::from_secs(30), &held, |_| {
            panic!("no start is due")
        })
        .await;

        assert_eq!(
            result.err().as_ref().and_then(LibraryProblem::carried),
            Some(LibraryProblem::MigrationFailed)
        );
    }

    #[test]
    fn a_retry_tells_the_next_daemon_what_was_already_said() {
        assert_eq!(daemon_args(None), ["--daemon"]);
        assert_eq!(
            daemon_args(Some(LibraryProblem::CopyFailed)),
            ["--daemon", "--library-told=4"]
        );
        for told in [None].into_iter().chain(LibraryProblem::ALL.map(Some)) {
            assert_eq!(crate::launch::library_told(daemon_args(told)), told);
        }
    }

    /// Otherwise a later start would pass on a problem that is over, and a new
    /// failure would be silent.
    #[test]
    fn a_problem_that_is_over_is_forgotten() {
        let failed = || Starter {
            problem: Some(LibraryProblem::CopyFailed),
            failures: 3,
            ..Starter::new()
        };
        let mut connected = failed();
        connected.forget_problem();
        assert_eq!((connected.problem, connected.failures), (None, 0));

        let mut other = failed();
        other.child = exits_with(2).unwrap();
        other.child.as_mut().unwrap().wait().unwrap();
        assert!(other.reap(Instant::now()).is_some());
        assert_eq!((other.problem, other.failures), (None, 0));
    }

    /// Any other exit is reported as it always was.
    #[tokio::test]
    async fn another_exit_code_is_not_a_library_problem() {
        let endpoint = test_endpoint();

        let result = connect_or_start_with(&endpoint, Duration::from_secs(3), &fresh(), |_| {
            exits_with(2)
        })
        .await;

        let error = result.err().expect("nothing listened");
        assert_eq!(LibraryProblem::carried(&error), None);
        assert!(
            error.to_string().contains("exited straight away"),
            "{error}"
        );
    }

    /// Asking, and being refused, still refuses rather than waiting out the
    /// timeout: the caller's own backoff is what tries again, and blocking here
    /// would stall the reconnect loop behind a daemon nobody started.
    #[tokio::test]
    async fn a_refused_start_reports_at_once() {
        let endpoint = test_endpoint();
        let started = std::time::Instant::now();

        let held = fresh();
        lock(&held).since = Some(Instant::now());
        let result = connect_or_start_with(&endpoint, Duration::from_secs(30), &held, |_| {
            panic!("nothing should be started while the cooldown holds")
        })
        .await;

        assert_eq!(
            result.err().map(|e| e.kind()),
            Some(io::ErrorKind::NotConnected)
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "it must not wait out the timeout"
        );
    }

    /// And a daemon that was started but never came up gives up, rather than
    /// leaving the UI waiting on a process that is not going to answer.
    #[tokio::test]
    async fn a_daemon_that_never_answers_gives_up_and_says_so() {
        let endpoint = test_endpoint();

        let result = connect_or_start_with(&endpoint, Duration::from_millis(300), &fresh(), |_| {
            Ok(None)
        })
        .await;

        let error = result.err().expect("nothing ever listened");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(
            error.to_string().contains("did not answer"),
            "the error should say what happened: {error}"
        );
    }
}
