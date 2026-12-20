//! The capture worker's [`Host`]: the session thread, driven by the worker's
//! pipe loop instead of by `OwnRecorder`.
//!
//! This is the half of `OwnRecorder` that used to sit on the daemon's side of
//! the channel, moved into the worker unchanged. The session thread
//! (`session.rs`) does not know it moved: it still receives `Command`s on a
//! channel and answers on the senders they carry. What changed is only who
//! holds the other end, which is now `worker::serve`'s loop, reading the
//! same requests off stdin.

use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use super::check_window::CheckWindow;
use super::device;
use super::session::{self, Command, Target};
use crate::recorder::audio::AudioLayout;
use crate::recorder::own::plan::CapturePlan;
use crate::recorder::own::stats::Outcome;
use crate::recorder::own::status::Status;
use crate::recorder::own::worker::protocol::{
    CheckRun, SourceCheck, SourceOutcome, StartFailure, Started,
};
use crate::recorder::own::worker::serve::{Host, Stopped};
use crate::recorder::video::VideoParams;
use crate::warn;

/// The session thread, started on the first request and ended by `release`.
#[derive(Default)]
pub struct SessionHost {
    session: Option<SessionThread>,
    /// The origin for a start that has been answered and not yet begun.
    origin: Option<Sender<i64>>,
}

struct SessionThread {
    commands: Sender<Command>,
    thread: JoinHandle<()>,
}

impl SessionHost {
    /// Sends `command` to the session thread, starting it if it is not
    /// running, and waits for the answer on the channel `make` was given.
    /// A session thread that has gone (it panicked) is started afresh on the
    /// next request.
    fn ask<T>(&mut self, make: impl FnOnce(Sender<T>) -> Command) -> Result<T, String> {
        if self.session.is_none() {
            let (commands, receiver) = channel();
            let thread = std::thread::Builder::new()
                .name("own-capture".to_string())
                .spawn(move || session::run(receiver))
                .map_err(|e| format!("could not start the capture thread: {e}"))?;
            self.session = Some(SessionThread { commands, thread });
        }
        let (reply, answer) = channel();
        let session = self.session.as_ref().expect("just started");
        if session.commands.send(make(reply)).is_err() {
            self.session = None;
            return Err("the capture thread has exited".to_string());
        }
        answer.recv().map_err(|_| {
            self.session = None;
            "the capture thread exited before answering".to_string()
        })
    }
}

impl Host for SessionHost {
    fn prepare(&mut self) -> Result<Status, String> {
        self.origin = None;
        self.ask(Command::Prepare)?
    }

    fn start(
        &mut self,
        path: PathBuf,
        plan: AudioLayout,
        video: VideoParams,
    ) -> Result<Started, StartFailure> {
        self.origin = None;
        // The plan arrived as the layout it describes (`protocol::Request`).
        let plan = CapturePlan {
            sources: plan.sources,
            tracks: plan.tracks,
        };
        let (origin, receiver) = channel();
        let started = self.ask(|reply| Command::Start {
            path,
            plan,
            video,
            target: Target::Game,
            reply,
            origin: receiver,
        })??;
        self.origin = Some(origin);
        let summary = Some(started.summary);
        let problems = started.problems;
        Ok(Started {
            status: started.status,
            audio: started.audio,
            summary,
            problems,
            found_microphone: started.found_microphone,
        })
    }

    fn origin(&mut self, qpc_hns: i64) {
        if let Some(origin) = self.origin.take() {
            // A session that has gone will say so at the next request.
            let _ = origin.send(qpc_hns);
        }
    }

    fn stop(&mut self) -> Stopped {
        // A start whose origin never came is abandoned by the session when
        // this sender goes: it finds the channel closed.
        self.origin = None;
        match self.ask(Command::Stop) {
            Ok(stopped) => Stopped {
                result: stopped.result,
                summary: stopped.summary,
                problems: stopped.problems,
            },
            Err(e) => Stopped::failed(e),
        }
    }

    /// The capture check: opens a window of this process's own, records it
    /// for `seconds` with the sources `plan` names, and reports what was
    /// counted. The origin is read here, the instant the start has answered,
    /// because nothing else is waiting on it.
    fn check(
        &mut self,
        path: PathBuf,
        plan: AudioLayout,
        video: VideoParams,
        seconds: u32,
    ) -> Result<CheckRun, String> {
        self.origin = None;
        let plan = CapturePlan {
            sources: plan.sources,
            tracks: plan.tracks,
        };
        // Closed when this returns, on every path, by its drop.
        let window = CheckWindow::open()?;
        let target = Target::Check(window.handle());
        let (origin, receiver) = channel();
        let started = self.ask(|reply| Command::Start {
            path,
            plan,
            video,
            target,
            reply,
            origin: receiver,
        })??;
        let _ = origin.send(device::qpc_hns());
        std::thread::sleep(std::time::Duration::from_secs(u64::from(seconds)));
        let stopped = self.ask(Command::Stop)?;
        drop(window);

        let counted = &stopped.counted;
        let sources = started
            .opened
            .iter()
            .map(|opened| {
                let stop = counted
                    .audio
                    .as_ref()
                    .and_then(|audio| audio.sources.iter().find(|s| s.name == opened.name));
                SourceCheck {
                    name: opened.name.clone(),
                    process: !matches!(opened.name.as_str(), "microphone" | "desktop"),
                    outcome: match &opened.outcome {
                        Outcome::Opened(what) => SourceOutcome::Opened(what.clone()),
                        Outcome::Absent(why) => SourceOutcome::Absent(why.clone()),
                        Outcome::Failed(why) => SourceOutcome::Failed(why.clone()),
                        Outcome::Waiting(who) => SourceOutcome::Waiting(who.clone()),
                    },
                    packets: stop.map_or(0, |s| s.packets),
                    silent_packets: stop.map_or(0, |s| s.silent_packets),
                    peak_millionths: stop.map_or(0, |s| s.peak_millionths),
                    ended_early: stop.is_some_and(|s| s.ended_early),
                }
            })
            .collect();
        let mut problems = started.problems;
        problems.extend(stopped.problems);
        Ok(CheckRun {
            status: started.status,
            width: started.size.0,
            height: started.size.1,
            ticks: counted.cadence.ticks,
            frames: counted
                .cadence
                .ticks
                .saturating_sub(counted.cadence.repeated),
            sources,
            audio: started.audio,
            problems,
            finalized: stopped.result,
        })
    }

    /// Ends the session thread, finalizing anything it is still recording,
    /// and waits for it: every COM object is released by the time this
    /// returns.
    fn release(&mut self) {
        self.origin = None;
        if let Some(session) = self.session.take() {
            let _ = session.commands.send(Command::Release);
            if session.thread.join().is_err() {
                warn!("recorder", "own backend: the capture thread panicked");
            }
        }
    }
}
