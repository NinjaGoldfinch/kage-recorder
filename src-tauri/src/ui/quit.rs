//! What Quit and the close button do, given what the recorder is doing.
//!
//! The decisions are pure, and the one loop takes what it asks the world as
//! arguments, because `ui::link` and `lib.rs`, which act on them, can hold no
//! tests. Nothing here names a `tauri` type.

use std::future::Future;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::core::CloseAction;
use crate::ui::client::{Client, ClientError, FromDaemon, Health};

/// How long Quit waits for a recorder that is starting. Chosen, not measured:
/// three times what a start is given.
pub const WAIT: Duration = Duration::from_secs(30);

/// Between one look at the health and the next while waiting.
const ROUND: Duration = Duration::from_millis(200);

/// Between one probe of the endpoint and the next. A probe that reaches a
/// recorder is a session opened and dropped, and on Windows it takes the pipe
/// instance the client's own reconnect wants.
const PROBE_EVERY: Duration = Duration::from_secs(1);

/// What a Quit does next.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// Ask the recorder to stop.
    Ask,
    /// A recorder from another build is running, and may be recording.
    Refuse {
        ours: u32,
        theirs: u32,
    },
    /// No recorder: only this process is left to end.
    End,
    Wait,
    GiveUp,
}

fn step(health: &Health, recorder_about: bool, out_of_time: bool) -> Step {
    match *health {
        Health::Connected => Step::Ask,
        Health::Skewed { ours, theirs } => Step::Refuse { ours, theirs },
        Health::Reconnecting | Health::Library(_) if !recorder_about => Step::End,
        Health::Reconnecting | Health::Library(_) if out_of_time => Step::GiveUp,
        Health::Reconnecting | Health::Library(_) => Step::Wait,
    }
}

/// How a Quit ended, when it was not refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// There is no recorder, and the window's process should end.
    NoRecorder,
    /// The recorder is stopping, and the window's process should end.
    Stopped,
    /// A game is being recorded: ask the person, then quit with `force`.
    RecordingInFlight,
    /// The recorder did not finish starting in time. Nothing was ended.
    StillStarting,
}

impl Outcome {
    /// What the page reads.
    pub fn payload(self) -> Value {
        let outcome = match self {
            Self::NoRecorder | Self::Stopped => "ending",
            Self::RecordingInFlight => "recordingInFlight",
            Self::StillStarting => "stillStarting",
        };
        serde_json::json!({ "outcome": outcome })
    }
}

/// One Quit, to its end. The caller holds back new starts for as long as this
/// runs.
///
/// `within` limits only the time spent not connected, and starts again after a
/// connection lost while the recorder was being asked. `force` does not survive
/// that loss: the next recorder asks its own question.
pub async fn run<F>(
    client: &Client,
    mut force: bool,
    within: Duration,
    started_running: impl Fn() -> bool,
    recorder_about: impl Fn() -> F,
) -> Result<Outcome, String>
where
    F: Future<Output = bool>,
{
    let mut waiting_since: Option<Instant> = None;
    let mut probed: Option<Instant> = None;
    loop {
        let health = client.health();
        let about = match health {
            Health::Connected | Health::Skewed { .. } => true,
            // A probe that found nothing ends the loop, so one not repeated
            // here had found something.
            Health::Reconnecting | Health::Library(_) => {
                if started_running() || probed.is_some_and(|at| at.elapsed() < PROBE_EVERY) {
                    true
                } else {
                    probed = Some(Instant::now());
                    recorder_about().await
                }
            }
        };
        let out_of_time = waiting_since.is_some_and(|since| since.elapsed() >= within);
        match step(&health, about, out_of_time) {
            Step::Ask => {
                let args = serde_json::json!({ "force": force });
                match client.call_while_connected("quit_recorder", args).await {
                    Ok(answer) => {
                        return match answer["outcome"].as_str() {
                            Some("shuttingDown") => Ok(Outcome::Stopped),
                            Some("recordingInFlight") => Ok(Outcome::RecordingInFlight),
                            _ => Err("the recorder would not stop".to_string()),
                        };
                    }
                    Err(ClientError::Disconnected) => {
                        force = false;
                        waiting_since = None;
                        probed = None;
                        tokio::time::sleep(ROUND).await;
                    }
                    Err(e) => return Err(e.to_string()),
                }
            }
            Step::Refuse { ours, theirs } => {
                return Err(ClientError::ProtocolSkew { ours, theirs }.to_string());
            }
            Step::End => return Ok(Outcome::NoRecorder),
            Step::GiveUp => return Ok(Outcome::StillStarting),
            Step::Wait => {
                waiting_since.get_or_insert_with(Instant::now);
                tokio::time::sleep(ROUND).await;
            }
        }
    }
}

/// What the main window's close button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnClose {
    /// The close setting is Quit, which the page runs.
    AskThePage,
    /// Close or hide the window and keep the process. `tell` says whether to
    /// show that Kage is still running.
    KeepRunning { tell: bool },
    /// End the process: there would be nothing left on screen to end it with.
    End,
}

pub fn on_close(action: CloseAction, health: &Health) -> OnClose {
    if action == CloseAction::Quit {
        return OnClose::AskThePage;
    }
    match health {
        Health::Connected => OnClose::KeepRunning { tell: true },
        Health::Library(_) => OnClose::End,
        // A recorder that crashed during a game has to come back.
        Health::Reconnecting | Health::Skewed { .. } => OnClose::KeepRunning { tell: false },
    }
}

/// Whether a message from the connection says that the recorder failed. A
/// disconnect is not a failure, and neither is waiting for a start.
pub fn is_failure(message: &FromDaemon) -> bool {
    matches!(
        message,
        FromDaemon::Health(Health::Library(_)) | FromDaemon::StartFailed
    )
}

/// Whether a failure ends this process. `health` is read when the decision is
/// taken, not when the failure was sent.
pub fn ends_unseen(window_visible: bool, health: &Health) -> bool {
    !window_visible && matches!(health, Health::Reconnecting | Health::Library(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::library_problem::LibraryProblem;
    use crate::daemon::rpc::PROTOCOL;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::mpsc;

    const LIBRARY: Health = Health::Library(LibraryProblem::CopyFailed);
    const SKEWED: Health = Health::Skewed { ours: 1, theirs: 2 };

    #[test]
    fn what_a_quit_does_next() {
        for about in [true, false] {
            for late in [true, false] {
                assert_eq!(step(&Health::Connected, about, late), Step::Ask);
                assert_eq!(
                    step(&SKEWED, about, late),
                    Step::Refuse { ours: 1, theirs: 2 }
                );
            }
        }
        for health in [Health::Reconnecting, LIBRARY] {
            assert_eq!(step(&health, false, false), Step::End);
            assert_eq!(step(&health, false, true), Step::End);
            assert_eq!(step(&health, true, false), Step::Wait);
            assert_eq!(step(&health, true, true), Step::GiveUp);
        }
    }

    #[test]
    fn what_the_close_button_does() {
        let keep = |tell| OnClose::KeepRunning { tell };
        for health in [Health::Connected, Health::Reconnecting, LIBRARY, SKEWED] {
            assert_eq!(on_close(CloseAction::Quit, &health), OnClose::AskThePage);
        }
        for action in [CloseAction::CloseWindow, CloseAction::Hide] {
            assert_eq!(on_close(action, &Health::Connected), keep(true));
            assert_eq!(on_close(action, &LIBRARY), OnClose::End);
            assert_eq!(on_close(action, &Health::Reconnecting), keep(false));
            assert_eq!(on_close(action, &SKEWED), keep(false));
        }
    }

    #[test]
    fn a_failure_ends_only_a_process_with_nothing_on_screen() {
        for health in [Health::Reconnecting, LIBRARY] {
            assert!(ends_unseen(false, &health));
            assert!(!ends_unseen(true, &health));
        }
        for health in [Health::Connected, SKEWED] {
            assert!(!ends_unseen(false, &health));
        }
        assert!(is_failure(&FromDaemon::StartFailed));
        assert!(is_failure(&FromDaemon::Health(LIBRARY)));
        assert!(!is_failure(&FromDaemon::Health(Health::Reconnecting)));
    }

    /// What a stand-in daemon does with `quit_recorder`.
    #[derive(Clone, Copy)]
    enum Quits {
        Answers,
        /// Hangs up on the first one, after this long, and answers the next.
        DropsFirst(Duration),
    }

    /// A daemon that says `hello` and reports each `force` it is asked with.
    fn serve(listener: TcpListener, quits: Quits) -> mpsc::UnboundedReceiver<bool> {
        let (asked, asks) = mpsc::unbounded_channel();
        let count = Arc::new(AtomicUsize::new(0));
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (r, mut w) = tokio::io::split(stream);
                let mut lines = BufReader::new(r).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let frame: Value = serde_json::from_str(&line).unwrap();
                    let reply = if frame["method"] == "hello" {
                        serde_json::json!({
                            "type": "hello", "id": frame["id"],
                            "protocol": PROTOCOL, "snapshot": {},
                        })
                    } else {
                        let force = frame["args"]["force"].as_bool().unwrap();
                        asked.send(force).unwrap();
                        let first = count.fetch_add(1, Ordering::Relaxed) == 0;
                        if let Quits::DropsFirst(after) = quits
                            && first
                        {
                            tokio::time::sleep(after).await;
                            break;
                        }
                        let outcome = if force {
                            "shuttingDown"
                        } else {
                            "recordingInFlight"
                        };
                        serde_json::json!({
                            "type": "ok", "id": frame["id"],
                            "value": { "outcome": outcome },
                        })
                    };
                    let _ = w.write_all(format!("{reply}\n").as_bytes()).await;
                }
            }
        });
        asks
    }

    /// A client that reaches `addr` except on the attempts, counted from 0,
    /// that `fails` picks.
    fn client(
        addr: std::net::SocketAddr,
        fails: impl Fn(usize) -> bool + Send + Sync + 'static,
    ) -> Client {
        let attempts = AtomicUsize::new(0);
        let connect = move || {
            let failing = fails(attempts.fetch_add(1, Ordering::Relaxed));
            async move {
                if failing {
                    Err(std::io::ErrorKind::NotConnected.into())
                } else {
                    TcpStream::connect(addr).await
                }
            }
        };
        let (tx, mut rx) = mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        crate::ui::client::spawn(connect, vec![], tx)
    }

    async fn daemon(quits: Quits) -> (std::net::SocketAddr, mpsc::UnboundedReceiver<bool>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        (addr, serve(listener, quits))
    }

    const LONG: Duration = Duration::from_secs(10);

    #[tokio::test]
    async fn with_no_recorder_there_is_nothing_to_stop() {
        let (addr, _asks) = daemon(Quits::Answers).await;
        let client = client(addr, |_| true);
        let outcome = run(&client, false, LONG, || false, || async { false }).await;
        assert_eq!(outcome, Ok(Outcome::NoRecorder));
    }

    #[tokio::test]
    async fn a_recorder_that_connects_late_is_waited_for_and_asked() {
        let (addr, mut asks) = daemon(Quits::Answers).await;
        let client = client(addr, |attempt| attempt < 3);
        let outcome = run(&client, false, LONG, || true, || async { true }).await;
        assert_eq!(outcome, Ok(Outcome::RecordingInFlight));
        assert_eq!(asks.recv().await, Some(false));
        let outcome = run(&client, true, LONG, || true, || async { true }).await;
        assert_eq!(outcome, Ok(Outcome::Stopped));
    }

    #[tokio::test]
    async fn a_recorder_that_ends_while_waited_for_leaves_nothing_to_stop() {
        let (addr, _asks) = daemon(Quits::Answers).await;
        let client = client(addr, |_| true);
        let looks = AtomicUsize::new(0);
        let running = || looks.fetch_add(1, Ordering::Relaxed) < 2;
        let outcome = run(&client, false, LONG, running, || async { false }).await;
        assert_eq!(outcome, Ok(Outcome::NoRecorder));
    }

    #[tokio::test]
    async fn the_wait_runs_out_and_the_endpoint_is_not_probed_every_round() {
        let (addr, _asks) = daemon(Quits::Answers).await;
        let client = client(addr, |_| true);
        let probes = AtomicUsize::new(0);
        let probe = || {
            probes.fetch_add(1, Ordering::Relaxed);
            async { true }
        };
        let within = Duration::from_millis(500);
        let outcome = run(&client, false, within, || false, probe).await;
        assert_eq!(outcome, Ok(Outcome::StillStarting));
        assert_eq!(probes.load(Ordering::Relaxed), 1);
    }

    /// Waited for first, so that the wait has begun. The recorder asked with
    /// `force` then goes, after longer than the whole limit, and the next one
    /// takes a while: that wait is counted afresh, and the question is asked
    /// again.
    #[tokio::test]
    async fn a_connection_lost_during_the_quit_starts_the_wait_again() {
        let within = Duration::from_millis(1500);
        let slow = Duration::from_millis(1600);
        let (addr, mut asks) = daemon(Quits::DropsFirst(slow)).await;
        // Three failures before the first session and three after it, each run
        // about 700 ms of backoff.
        let client = client(addr, |attempt| attempt != 3 && attempt < 7);

        let outcome = run(&client, true, within, || true, || async { true }).await;
        assert_eq!(outcome, Ok(Outcome::RecordingInFlight));
        assert_eq!(asks.recv().await, Some(true));
        assert_eq!(asks.recv().await, Some(false));
    }
}
