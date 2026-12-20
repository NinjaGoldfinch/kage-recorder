//! Every written audio track while a recording runs: each source's thread,
//! the packets each sends, and the [`TrackMix`] that aligns and mixes each
//! track from them once the origin is known. The session thread holds one of
//! these and calls it on each pass of its loop; the decisions are all in
//! `own::mix`, `own::feed` and `own::plan`, which are tested on any host.
//!
//! **Each source is captured once and fed to every track that sums it.**
//! Game + mic + Discord opens three sources and mixes four tracks:
//! track 0 sums all three, and each stem is one of them alone
//! (`own::mix::TrackMix`).
//!
//! **A source that cannot open costs itself, not the recording.** No
//! microphone, Discord not running, a game tree that cannot be found: each is
//! logged, left out, and dropped from the layout `stop` reports along with
//! any stem it alone fed (`plan::realised_layout`). Only when nothing opens is
//! the file video only. **A source that dies mid-recording** (a process
//! loopback that fails) is logged once, with the reason its thread gave, and is silence
//! from then on, in the mix and in its stem: the mixer's watermark is what
//! stops it holding anything up.
//!
//! **Which of those the user is told about** is `own::problem`'s decision:
//! a source that was there and would not open, and one that died part-way,
//! are `CaptureProblem`s, carried back with the start and the stop; one that
//! was simply not there (Discord not running) is only logged.
//!
//! **The game's source follows the game.** A game that crashes and is
//! reconnected is a new `League of Legends.exe`, and process loopback is
//! bound to a PID, so when the session captures the new game window it asks
//! [`AudioTracks::restart_game`] to capture the new process into the same
//! input. The track does not notice beyond a gap: the mixer's watermark
//! carried it as silence while the game was gone, and the new source's
//! packets are placed on the same timeline after it, re-anchored at its first
//! real stamp rather than walked there one slipped frame at a time.
//!
//! **A microphone or desktop whose device is away waits for it**, mid-game or
//! at the start. Its thread keeps its channel open and reopens the device when
//! it is back (`audio::capture`), so here it is only a quiet stretch; the gaps
//! come back in the thread's summary at stop, and `problem::outages` turns
//! them into a problem naming each silent span, `from 0:08 to 0:21`, or `from
//! 0:08 on` for a device that never came back.
//!
//! **A chosen microphone always has its track.** One with nothing to use yet
//! counts as opened, so its stem and its place in the mix are in the file
//! from tick 0, silent until it joins, and the start line says it is waiting.
//! When another device stood in for it, one `SourceSubstituted` problem says
//! so: at the start, or from `finish` for a stand-in that began mid-game.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;

use super::super::{device, process};
use super::{Configured, Opening, SAMPLE_RATE, Source, Summary, Target};
use crate::recorder::CaptureProblem;
use crate::recorder::audio::{AudioLayout, AudioSourceKind, MicIdentity};
use crate::recorder::own::clock::{self, AudioClock};
use crate::recorder::own::feed::{Feed, Packet};
use crate::recorder::own::mix::TrackMix;
use crate::recorder::own::plan::{self, CapturePlan, source_name};
use crate::recorder::own::problem::{self, SourceError};
use crate::recorder::own::reattach;
use crate::recorder::own::root::{self, Proc};
use crate::recorder::own::stats::{AudioStop, Opened, Outcome, SourceStop};
use crate::{info, warn};

/// How long a stop waits for the audio packets of the last video tick,
/// which are still in flight when the stop arrives. Whatever has not come
/// by then is padded with silence.
const TAIL_WAIT: Duration = Duration::from_millis(200);

/// One opened source.
struct Input {
    /// `game`, `microphone`, `desktop`, or the application's executable.
    name: String,
    /// `None` once stopped. Dropping the tracks stops every one.
    source: Option<Source>,
    packets: Receiver<Packet>,
    /// Set once the channel has closed, so a source that died is logged once.
    ended: bool,
    /// How the thread ended, if it has: kept for the line at stop.
    summary: Option<Result<Summary, String>>,
    /// The game's own audio, which a reconnected game restarts
    /// ([`AudioTracks::restart_game`]).
    game: bool,
    /// The process a process-loopback source captures.
    pid: Option<u32>,
    /// A source restarted on a new process, not yet handed to the mix as
    /// one: its aligners re-anchor on its first real stamp
    /// ([`TrackMix::restart`]), rather than slipping towards it.
    restarted: bool,
}

impl Input {
    fn stop(&mut self) {
        if let Some(source) = self.source.take() {
            self.summary = Some(source.stop());
        }
    }
}

/// Every audio track of a recording.
pub struct AudioTracks {
    /// The sources that opened, in the realised layout's source order.
    inputs: Vec<Input>,
    /// The realised layout: which of `inputs` each track sums, and its label.
    layout: AudioLayout,
    /// Made when the origin arrives; until then packets wait in the channels.
    mix: Option<TrackMix>,
    /// The sources that stopped before the recording did, in the order they
    /// were noticed (`problem::ended`).
    ended: Vec<CaptureProblem>,
    /// Tick 0 on the performance counter, once it has arrived: where the
    /// spans a lost device was silent for are counted from.
    origin: Option<i64>,
    /// Whether a `SourceSubstituted` has been reported for the recording,
    /// which has at most one.
    told_substitution: bool,
}

/// What [`AudioTracks::start`] came back with.
pub struct AudioStart {
    /// The tracks, or `None` if no source opened.
    pub tracks: Option<AudioTracks>,
    /// The layout the file will hold.
    pub layout: AudioLayout,
    /// What became of each planned source, for the start line.
    pub opened: Vec<Opened>,
    /// The failures and substitutions the user should hear about.
    pub problems: Vec<CaptureProblem>,
    /// The chosen microphone, when it was found again under another id.
    pub found_microphone: Option<MicIdentity>,
}

/// Resolves `kind` to what its thread captures, and says what that is for
/// the start line. `procs` is the process snapshot, taken on first use and
/// shared by every process source.
///
/// A process tree that cannot be found is a `Find` failure, which for an
/// application means it is not running; a snapshot that cannot be taken is
/// an `Open` one, because it is a Windows call failing (`own::problem`).
fn target(
    kind: &AudioSourceKind,
    hwnd: HWND,
    game_pid: Option<u32>,
    procs: &mut Option<Vec<Proc>>,
) -> Result<(Target, String), SourceError> {
    let mut snapshot = || -> Result<Vec<Proc>, SourceError> {
        if procs.is_none() {
            *procs = Some(process::snapshot()?);
        }
        Ok(procs.clone().unwrap_or_default())
    };
    match kind {
        // The capture check's window belongs to the worker, so its "game" is
        // the worker's own process, as `process_loopback_activates` uses.
        AudioSourceKind::Game if game_pid.is_some() => {
            let pid = game_pid.unwrap_or_default();
            Ok((
                Target::Process(pid),
                format!("PID {pid} (this process, for a check)"),
            ))
        }
        AudioSourceKind::Game => {
            let root = root::game_root(&snapshot()?, process::window_owner(hwnd))
                .map_err(SourceError::find)?;
            info!(
                "recorder",
                "own backend: game audio from PID {}, {}", root.pid, root.how
            );
            Ok((
                Target::Process(root.pid),
                format!("PID {} ({})", root.pid, root.how),
            ))
        }
        AudioSourceKind::Application { exe } => {
            let root = root::application_root(&snapshot()?, exe).map_err(SourceError::find)?;
            info!(
                "recorder",
                "own backend: {exe} audio from PID {}, {}", root.pid, root.how
            );
            Ok((
                Target::Process(root.pid),
                format!("PID {} ({})", root.pid, root.how),
            ))
        }
        AudioSourceKind::Microphone {
            device_id,
            name,
            container_id,
        } => Ok((
            Target::Microphone(device_id.as_ref().map(|id| Configured {
                id: id.clone(),
                name: name.clone(),
                container_id: container_id.clone(),
            })),
            device_id.clone().unwrap_or_else(|| "default".to_string()),
        )),
        AudioSourceKind::Desktop => Ok((Target::Desktop, "default output".to_string())),
    }
}

impl AudioTracks {
    /// Opens every source `plan` names, for the game window `hwnd`; with
    /// `game_pid` the game source captures that process instead of finding
    /// the game's (the capture check). Returns
    /// the tracks, or `None` if no source opened; the layout the file will
    /// hold, `plan`'s less whatever did not open; what became of each
    /// source, for the start line (`own::stats`); and the ones whose failure
    /// the user should hear about (`problem::not_opened`).
    pub fn start(hwnd: HWND, plan: &CapturePlan, game_pid: Option<u32>) -> AudioStart {
        let mut procs = None;
        let mut inputs = Vec::new();
        let mut opened = Vec::with_capacity(plan.sources.len());
        let mut report = Vec::with_capacity(plan.sources.len());
        let mut problems = Vec::new();
        let mut found_microphone = None;
        let mut told_substitution = false;
        for kind in &plan.sources {
            let name = source_name(kind);
            let (tx, packets) = channel();
            let source = target(kind, hwnd, game_pid, &mut procs).and_then(|(target, what)| {
                let pid = match target {
                    Target::Process(pid) => Some(pid),
                    _ => None,
                };
                super::start(&name, target, tx)
                    .map(|(source, opening)| (source, what, pid, opening))
            });
            // Not there is not a failure: an absence is left out, said at
            // INFO, and never called failed.
            let failed = source
                .as_ref()
                .err()
                .is_some_and(|e| problem::is_failure(kind, e.stage));
            report.push(Opened {
                name: name.clone(),
                outcome: match &source {
                    Ok((
                        _,
                        _,
                        _,
                        Opening {
                            waiting: Some(who), ..
                        },
                    )) => Outcome::Waiting(who.clone()),
                    Ok((_, what, _, opening)) => {
                        Outcome::Opened(opening.description.clone().unwrap_or_else(|| what.clone()))
                    }
                    Err(e) if failed => Outcome::Failed(e.reason.clone()),
                    Err(e) => Outcome::Absent(e.reason.clone()),
                },
            });
            if let Err(e) = &source
                && let Some(problem) = problem::not_opened(kind, e)
            {
                warn!("recorder", "own backend: {}: {e}", problem.headline());
                problems.push(problem);
            }
            if let Ok((_, _, _, opening)) = &source {
                if let (Some(stand_in), AudioSourceKind::Microphone { .. }) =
                    (&opening.stand_in, kind)
                {
                    let problem = problem::substituted(
                        stand_in.saved_name.as_deref(),
                        &stand_in.saved_id,
                        &stand_in.used_name,
                        &stand_in.used_id,
                        &stand_in.why,
                        None,
                    );
                    warn!(
                        "recorder",
                        "own backend: {}: {}",
                        problem.headline(),
                        problem.reason()
                    );
                    problems.push(problem);
                    told_substitution = true;
                }
                if opening.found.is_some() {
                    found_microphone = opening.found.clone();
                }
            }
            match source {
                Ok((source, _, pid, _)) => {
                    inputs.push(Input {
                        name,
                        source: Some(source),
                        packets,
                        ended: false,
                        summary: None,
                        game: matches!(kind, AudioSourceKind::Game),
                        pid,
                        restarted: false,
                    });
                    opened.push(true);
                }
                Err(e) if failed => {
                    warn!(
                        "recorder",
                        "own backend: no {name} audio; it is left out of the recording: {e}"
                    );
                    opened.push(false);
                }
                Err(e) => {
                    info!(
                        "recorder",
                        "own backend: no {name} audio, which is not there to capture; it is \
                         left out of the recording: {e}"
                    );
                    opened.push(false);
                }
            }
        }
        let layout = plan::realised_layout(&plan.layout(), &opened);
        // The realised layout's sources are the ones that opened, in plan
        // order, which is the order `inputs` was filled in: source `i` of the
        // layout is `inputs[i]`.
        let tracks = (!inputs.is_empty()).then(|| AudioTracks {
            inputs,
            layout: layout.clone(),
            mix: None,
            ended: Vec::new(),
            origin: None,
            told_substitution,
        });
        AudioStart {
            tracks,
            layout,
            opened: report,
            problems,
            found_microphone,
        }
    }

    /// The origin has arrived: packets can be placed from here on.
    pub fn begin(&mut self, origin: i64) {
        self.mix = Some(TrackMix::new(SAMPLE_RATE, origin, &self.layout));
        self.origin = Some(origin);
    }

    /// Moves every packet that has arrived into the mixdown of each track
    /// that sums its source, and notices a source that has stopped on its
    /// own.
    fn receive(&mut self) {
        let Some(mix) = self.mix.as_mut() else {
            return;
        };
        for (i, input) in self.inputs.iter_mut().enumerate() {
            if input.restarted {
                input.restarted = false;
                mix.restart(i);
            }
            loop {
                match input.packets.try_recv() {
                    Ok(packet) => mix.push(i, packet),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if !input.ended {
                            input.ended = true;
                            // The thread has returned, so this join is
                            // immediate, and it is what says why.
                            input.stop();
                            let why = match &input.summary {
                                Some(Err(e)) => e.clone(),
                                _ => "it stopped delivering".to_string(),
                            };
                            warn!(
                                "recorder",
                                "own backend: the {} audio capture ended before the recording \
                                 did ({why}); it is silence in every track it feeds from here",
                                input.name
                            );
                            self.ended.push(problem::ended(&input.name, &why));
                        }
                        break;
                    }
                }
            }
        }
    }

    /// Captures the game's audio from the process that owns `hwnd`, a game
    /// window the session has just attached to after losing the last one.
    /// Returns what happened, for the log, or `None` when there is
    /// nothing to do: no game source opened at start (so the file has no
    /// place for one), or it already captures that process.
    ///
    /// The old source is stopped first, and whatever it sent before it
    /// stopped is placed; the new one feeds the same input, so every track
    /// that summed the game still does, and the time between is the silence
    /// the mixer's watermark already wrote. A new source that will not start
    /// leaves the input ended, silent to the stop, and is reported as a
    /// source that stopped part-way.
    pub fn restart_game(&mut self, hwnd: HWND) -> Option<String> {
        let i = self.inputs.iter().position(|input| input.game)?;
        let (target, what) = match target(&AudioSourceKind::Game, hwnd, None, &mut None) {
            Ok(found) => found,
            Err(e) => {
                return Some(format!(
                    "its audio was not found ({e}); the game track stays silent"
                ));
            }
        };
        let Target::Process(pid) = target else {
            return None;
        };
        if self.inputs[i].pid == Some(pid) && !self.inputs[i].ended {
            return None;
        }
        // Everything the old source sent goes in before it is replaced.
        self.receive();
        let input = &mut self.inputs[i];
        let old = input.pid;
        input.stop();
        if let Some(mix) = self.mix.as_mut() {
            while let Ok(packet) = input.packets.try_recv() {
                mix.push(i, packet);
            }
        }
        let (tx, packets) = channel();
        input.packets = packets;
        input.pid = Some(pid);
        match super::start(&input.name, target, tx) {
            Ok((source, _)) => {
                input.source = Some(source);
                input.ended = false;
                input.summary = None;
                input.restarted = true;
                Some(format!(
                    "its audio is captured again from {what}{}",
                    old.map_or_else(String::new, |old| format!(", after PID {old}"))
                ))
            }
            Err(e) => {
                let why = format!("could not restart it on PID {pid}: {e}");
                if !input.ended {
                    self.ended.push(problem::ended(&input.name, &why));
                }
                input.ended = true;
                Some(format!("its audio {why}; the game track stays silent"))
            }
        }
    }

    /// One pass: receives what has arrived and writes whatever each track's
    /// mix has ready, never past `video_end_rel`, as `write(track, pcm,
    /// position)`. `now_rel` is the performance counter now; both are
    /// relative to the origin.
    pub fn write<W>(
        &mut self,
        video_end_rel: i64,
        now_rel: i64,
        write: &mut W,
    ) -> Result<(), String>
    where
        W: FnMut(usize, &[i16], u64) -> Result<(), String>,
    {
        self.receive();
        match self.mix.as_mut() {
            Some(mix) => mix.write(video_end_rel, now_rel, write),
            None => Ok(()),
        }
    }

    /// Ends every track at `end_rel`, the end of the last video tick: waits
    /// briefly for the packets still in flight, stops every source, writes
    /// what came, pads each source and each mix to `end_rel`, and logs what
    /// each source's clock did and what each track's mixer did. Errors are
    /// logged rather than returned, because the file is finalized either way.
    /// A recording with nothing to write to drops the tracks instead, which
    /// stops the sources. Returns what the stop line sums up, if anything
    /// was placed: each source's clock, and what track 0, the mix, clipped;
    /// and every source that stopped before the recording did.
    pub fn finish<W>(
        mut self,
        end_rel: i64,
        write: &mut W,
    ) -> (Option<AudioStop>, Vec<CaptureProblem>)
    where
        W: FnMut(usize, &[i16], u64) -> Result<(), String>,
    {
        if self.mix.is_some() {
            let deadline = Instant::now() + TAIL_WAIT;
            loop {
                self.receive();
                let reached = self.inputs.iter().enumerate().all(|(i, input)| {
                    input.ended
                        || self
                            .mix
                            .as_ref()
                            .and_then(|mix| mix.feed(i))
                            .is_none_or(|feed| feed.reaches(end_rel))
                });
                if reached || Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        for input in &mut self.inputs {
            input.stop();
            // A thread that had already ended on an error of its own, and
            // was not noticed before the stop, died too: it is a problem, not
            // the stop.
            if !input.ended
                && let Some(Err(why)) = &input.summary
            {
                self.ended.push(problem::ended(&input.name, why));
            }
            // A device that went away: the spans it was silent for.
            if let (Some(Ok(summary)), Some(origin)) = (&input.summary, self.origin)
                && let Some(problem) = problem::outages(&input.name, &summary.outages, origin)
            {
                self.ended.push(problem);
            }
            // Another device stood in for the chosen microphone after the
            // start: said once, from when.
            if let (Some(Ok(summary)), Some(origin)) = (&input.summary, self.origin)
                && let Some(standing) = &summary.stand_in
                && !self.told_substitution
            {
                self.told_substitution = true;
                let since = problem::clock((standing.at - origin) as f64 / 10_000_000.0);
                self.ended.push(problem::substituted(
                    standing.who.saved_name.as_deref(),
                    &standing.who.saved_id,
                    &standing.who.used_name,
                    &standing.who.used_id,
                    &standing.who.why,
                    Some(&since),
                ));
            }
            // Stopped on purpose: the channel closing now is not the source
            // dying.
            input.ended = true;
        }
        self.receive();
        let ended = std::mem::take(&mut self.ended);
        let Some(mut mix) = self.mix.take() else {
            return (None, ended);
        };

        let finished = mix.finish(end_rel, write);
        for (t, result) in finished.iter().enumerate() {
            if let Err(e) = result {
                warn!(
                    "recorder",
                    "own backend: the end of audio track {t} ({}) was not written: {e}",
                    self.layout.tracks[t].label
                );
            }
        }
        // Each source once, from the first track that sums it.
        let mut sources = Vec::with_capacity(self.inputs.len());
        for (i, input) in self.inputs.iter_mut().enumerate() {
            let Some((t, lane)) = mix.first_lane(i) else {
                continue;
            };
            let pad = finished[t]
                .as_ref()
                .ok()
                .and_then(|p| p.get(lane))
                .copied()
                .unwrap_or(0);
            let mixdown = mix.track(t);
            let failed = match &input.summary {
                Some(Err(_)) => true,
                Some(Ok(summary)) => summary.outages.last().is_some_and(|o| o.back.is_none()),
                None => false,
            };
            let mut stop =
                SourceStop::from_aligner(&input.name, mixdown.feed(lane).aligner(), failed);
            if let Some(Ok(summary)) = &input.summary {
                stop.packets = summary.packets;
                stop.silent_packets = summary.silent_packets;
                stop.peak_millionths = (summary.peak.clamp(0.0, 1.0) * 1_000_000.0) as u32;
            }
            sources.push(stop);
            let (late, missing) = (mixdown.mixer().late(lane), mixdown.mixer().missing(lane));
            log_source(input, mixdown.feed(lane), pad, late, missing);
        }
        for (t, track) in self.layout.tracks.iter().enumerate() {
            let names: Vec<&str> = track
                .sources
                .iter()
                .filter_map(|&s| self.inputs.get(s).map(|input| input.name.as_str()))
                .collect();
            let mixer = mix.track(t).mixer();
            info!(
                "recorder",
                "own backend: audio track {t} ({}), {}: {} blocks, {} released by the watermark \
                 with a source short, {} samples clipped; {:.3} s written",
                track.label,
                names.join(" + "),
                mixer.stats.blocks,
                mixer.stats.released,
                mixer.stats.clipped,
                mixer.emitted() as f64 / f64::from(SAMPLE_RATE)
            );
        }
        let clipped = if mix.tracks() > 0 {
            mix.track(0).mixer().stats.clipped
        } else {
            0
        };
        (Some(AudioStop { sources, clipped }), ended)
    }
}

impl Drop for AudioTracks {
    fn drop(&mut self) {
        for input in &mut self.inputs {
            input.stop();
        }
    }
}

/// One source's line at stop: its clock, what its aligner did, what the
/// mixer did with it, and what its capture counted.
fn log_source(input: &mut Input, feed: &Feed, padded: u64, late: u64, missing: u64) {
    let a = feed.aligner();
    let s = &a.stats;
    let rate = a.rate();
    let ms = |samples: i64| clock::samples_to_ms(samples, rate);
    let hold = clock::STEP_HOLD_MS;
    let clock_line = match a.clock() {
        AudioClock::Qpc => format!(
            "clock qpc: raw drift {} ({:.2} ms at the end, worst {:.2} ms); written residual worst \
             {:.2} ms; slips {} dropped, {} repeated",
            a.raw_ppm().map_or_else(
                || "not measured".to_string(),
                |ppm| format!("{ppm:+.2} ppm")
            ),
            ms(s.raw_drift_last),
            ms(s.raw_drift_worst),
            ms(s.residual_worst),
            s.slips_dropped,
            s.slips_repeated
        ),
        AudioClock::Device => {
            "clock device: stamped from the sample count, so raw drift is not measured".to_string()
        }
    };
    let source_line = match input.summary.take() {
        Some(Ok(sum)) => format!(
            "{} packets, {} flagged silent, {} discontinuities, {} stamps substituted, {} \
             re-anchors; device lost {} times ({:.1} s silent{}), moved to a new default {} times",
            sum.packets,
            sum.silent_packets,
            sum.discontinuities,
            sum.substituted,
            sum.reanchors,
            sum.outages.len(),
            reattach::silent_for(&sum.outages, device::qpc_hns()).as_secs_f64(),
            if sum.outages.last().is_some_and(|o| o.back.is_none()) {
                ", the last never came back"
            } else {
                ""
            },
            sum.moves
        ),
        Some(Err(e)) => format!("the capture ended with an error: {e}"),
        None => "the capture had already stopped".to_string(),
    };
    info!(
        "recorder",
        "own backend: {} audio {clock_line}; gaps {} ({:.1} ms), overlaps {} ({:.1} ms), of them \
         {} jumps in the stamps ({:.1} ms) that held {hold} ms, filled or cut then and not \
         counted as drift; {} steps past 5 ms came back sooner, {} of them at a flagged packet, \
         the longest {:.1} ms; held {} times ({:.1} ms); lead silence {:.1} ms, lead dropped {:.1} ms; padded {:.1} ms \
         at the end; {:.3} s written; in the mix, {:.1} ms late and dropped, {:.1} ms silent for \
         want of a packet; {source_line}",
        input.name,
        s.gaps,
        ms(s.gap_samples as i64),
        s.overlaps,
        ms(s.overlap_samples as i64),
        s.jumps,
        ms(s.jump_samples as i64),
        s.steps_returned,
        s.steps_returned_flagged,
        ms(s.step_longest as i64),
        s.holds,
        ms(s.held_samples as i64),
        ms(s.lead_silence as i64),
        ms(s.lead_dropped as i64),
        ms(padded as i64),
        a.written() as f64 / f64::from(rate),
        ms(late as i64),
        ms(missing as i64)
    );
}
