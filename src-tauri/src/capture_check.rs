//! The capture check's decisions, pure: whether a check may start, what each
//! part of a finished one says, and the one-line verdict.
//!
//! The I/O is `core::capture_check` (the recorder lock, the file, the stored
//! report) and the capture worker (the window and the recording). Nothing here
//! reads a clock, a file or a lock, so each decision is tested with plain
//! values on any platform.

use serde::{Deserialize, Serialize};

use crate::mp4::read::Summary;
use crate::recorder::CaptureProblem;
use crate::recorder::own::problem::NOT_CONNECTED_FIX;
use crate::recorder::own::status::Status;
use crate::recorder::own::worker::protocol::{CheckRun, SourceCheck, SourceOutcome};
use crate::state_machine::GameState;

/// The `settings_kv` key the daemon keeps the last report under. Written by
/// the daemon only; the window reads it through `get_capture_check`.
pub const CAPTURE_CHECK_KEY: &str = "captureCheck";

/// How long a check records.
pub const CHECK_SECONDS: u32 = 10;

/// WGC must have sent at least this many new frames for the video to count as
/// captured. Two is "more than the first frame": a window that changes at all
/// sends more.
pub const MIN_FRAMES: u64 = 2;

/// The loudest sample, in millionths of full scale, at which an endpoint
/// counts as having a signal: 0.001, which is -60 dBFS.
pub const SIGNAL_MILLIONTHS: u32 = 1_000;

/// What a check found, kept as the last result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct CaptureCheckReport {
    /// When it ran, in milliseconds since the epoch.
    pub ran_at_ms: i64,
    /// The app's version, so a report in a bug report names its build.
    pub app_version: String,
    pub windows_build: Option<u32>,
    /// The video level the check used: `smaller`, `standard` or `sharper`.
    pub level: String,
    pub bitrate_bps: u32,
    /// The audio preset's name, as stored.
    pub audio_preset: String,
    /// How long it was meant to record.
    pub seconds: u32,
    /// One line: `No problems` or `1 problem: the encoder fell back to software`.
    pub verdict: String,
    pub parts: Vec<CheckPart>,
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct CheckPart {
    pub part: PartKind,
    /// The line's name: `Video capture`, `Encoder`, `Game audio`, `Written file`.
    pub label: String,
    pub state: PartState,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PartKind {
    Video,
    Encoder,
    Audio { source: String },
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum PartState {
    Ok,
    /// Working, but nothing was heard in these seconds. Never a problem.
    Quiet,
    /// Not there to capture: the application is not running, no microphone is
    /// connected. Not a problem, as `own::problem` decides.
    Absent,
    /// An earlier part failed, so this one was never reached.
    NotReached,
    Problem,
}

/// What `capture_check` answers: a report, or why nothing was run. A refusal
/// is an answer and not an error, so the card can say it in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum CaptureCheckOutcome {
    Ran { report: CaptureCheckReport },
    Refused { reason: String },
}

/// Whether a check may start now. Only with the client open or nothing running
/// at all, and nothing recording: a game that is starting or recording owns the
/// capture.
pub fn admit(state: &GameState, recording: bool) -> Result<(), String> {
    match state {
        GameState::WaitingForGame => {
            Err("A game is starting. Try again once it is running.".into())
        }
        GameState::Recording | GameState::Finalizing => {
            Err("A game is being recorded. Try again once it has been saved.".into())
        }
        GameState::Idle | GameState::ClientRunning if recording => {
            Err("A game is being recorded. Try again once it has been saved.".into())
        }
        GameState::Idle | GameState::ClientRunning => Ok(()),
    }
}

fn part(kind: PartKind, label: &str, state: PartState, detail: impl Into<String>) -> CheckPart {
    CheckPart {
        part: kind,
        label: label.to_string(),
        state,
        detail: detail.into(),
    }
}

/// Each part's verdict, from what the worker saw, what the file reads back as
/// and whether it was deleted. `file` is `Err` when the file could not be
/// read at all.
pub fn judge(
    run: Result<CheckRun, String>,
    file: Result<Summary, String>,
    deleted: Result<(), String>,
) -> Vec<CheckPart> {
    let run = match run {
        Ok(run) => run,
        Err(reason) => {
            return vec![
                part(PartKind::Video, "Video capture", PartState::Problem, reason),
                part(
                    PartKind::Encoder,
                    "Encoder",
                    PartState::NotReached,
                    "Not reached.",
                ),
                part(
                    PartKind::File,
                    "Written file",
                    PartState::NotReached,
                    "Not reached.",
                ),
            ];
        }
    };
    let mut parts = vec![video(&run), encoder(&run.status)];
    parts.extend(run.sources.iter().map(|source| audio(source, &run)));
    parts.push(written_file(&run, file, deleted));
    parts
}

fn video(run: &CheckRun) -> CheckPart {
    let seconds = run.ticks / 60;
    if run.frames >= MIN_FRAMES {
        part(
            PartKind::Video,
            "Video capture",
            PartState::Ok,
            format!(
                "{} new frames in {seconds} s, {}x{}",
                run.frames, run.width, run.height
            ),
        )
    } else {
        part(
            PartKind::Video,
            "Video capture",
            PartState::Problem,
            format!(
                "Windows sent {} new frame(s) in {seconds} s; the test window was not captured",
                run.frames
            ),
        )
    }
}

fn encoder(status: &Status) -> CheckPart {
    let kind = PartKind::Encoder;
    match status {
        Status::Ready { encoder } => part(
            kind,
            "Encoder",
            PartState::Ok,
            format!("Hardware: {encoder}"),
        ),
        Status::Software { encoder, reason } => part(
            kind,
            "Encoder",
            PartState::Problem,
            format!("{encoder}: fell back to software because {reason}"),
        ),
        Status::Unavailable { reason } => part(
            kind,
            "Encoder",
            PartState::Problem,
            format!("No encoder: {reason}"),
        ),
        Status::Idle => part(
            kind,
            "Encoder",
            PartState::Problem,
            "No encoder was brought up",
        ),
    }
}

/// The words for a source's problem, from the worker's own list.
fn told(run: &CheckRun, name: &str, ended: bool) -> Option<String> {
    run.problems.iter().find_map(|p| match p {
        CaptureProblem::SourceFailed {
            source,
            reason,
            explained,
        } if source == name && !ended => Some(
            explained
                .as_ref()
                .map_or_else(|| reason.clone(), |e| e.text.clone()),
        ),
        CaptureProblem::SourceEnded {
            source,
            reason,
            explained,
        } if source == name && ended => Some(
            explained
                .as_ref()
                .map_or_else(|| reason.clone(), |e| e.text.clone()),
        ),
        _ => None,
    })
}

/// A microphone that another device stood in for, as a note.
fn stood_in(run: &CheckRun, name: &str) -> Option<String> {
    run.problems.iter().find_map(|p| match p {
        CaptureProblem::SourceSubstituted {
            source,
            reason,
            explained,
        } if source == name => Some(
            explained
                .as_ref()
                .map_or_else(|| reason.clone(), |e| e.text.clone()),
        ),
        _ => None,
    })
}

fn label_of(name: &str) -> String {
    match name {
        "game" => "Game audio".to_string(),
        "microphone" => "Microphone".to_string(),
        "desktop" => "Desktop audio".to_string(),
        other => format!("{other} audio"),
    }
}

fn audio(source: &SourceCheck, run: &CheckRun) -> CheckPart {
    let kind = PartKind::Audio {
        source: source.name.clone(),
    };
    let label = label_of(&source.name);
    match &source.outcome {
        SourceOutcome::Absent(reason) => part(kind, &label, PartState::Absent, reason.clone()),
        SourceOutcome::Waiting(who) => part(
            kind,
            &label,
            PartState::Absent,
            format!("Not connected ({who}). {NOT_CONNECTED_FIX}"),
        ),
        SourceOutcome::Failed(reason) => {
            let text = told(run, &source.name, false).unwrap_or_else(|| reason.clone());
            part(
                kind,
                &label,
                PartState::Problem,
                format!("Did not open: {text}"),
            )
        }
        SourceOutcome::Opened(_) if source.ended_early => {
            let text = told(run, &source.name, true).unwrap_or_else(|| "it stopped".to_string());
            part(
                kind,
                &label,
                PartState::Problem,
                format!("Stopped before the end: {text}"),
            )
        }
        SourceOutcome::Opened(what) => {
            let note = stood_in(run, &source.name)
                .map(|n| format!(" Note: {n}."))
                .unwrap_or_default();
            if source.process {
                // Nothing in a check plays sound, so a process source is judged
                // on activation alone.
                return part(
                    kind,
                    &label,
                    PartState::Ok,
                    format!(
                        "Activated ({what}); nothing plays during a check, so no signal is expected.{note}"
                    ),
                );
            }
            if source.packets == 0 {
                part(
                    kind,
                    &label,
                    PartState::Problem,
                    format!(
                        "Opened, but no audio arrived in the {} s.{note}",
                        run.ticks / 60
                    ),
                )
            } else if source.peak_millionths >= SIGNAL_MILLIONTHS {
                part(
                    kind,
                    &label,
                    PartState::Ok,
                    format!("Signal present ({what}).{note}"),
                )
            } else {
                part(
                    kind,
                    &label,
                    PartState::Quiet,
                    format!(
                        "Working, but silent in these seconds; nothing was playing or said ({what}).{note}"
                    ),
                )
            }
        }
    }
}

fn written_file(
    run: &CheckRun,
    file: Result<Summary, String>,
    deleted: Result<(), String>,
) -> CheckPart {
    let kind = PartKind::File;
    let label = "Written file";
    if let Err(e) = run.finalized.as_ref() {
        return part(
            kind,
            label,
            PartState::Problem,
            format!("The file could not be finished: {e}"),
        );
    }
    let summary = match file {
        Ok(summary) => summary,
        Err(e) => {
            return part(
                kind,
                label,
                PartState::Problem,
                format!("The file could not be read back: {e}"),
            );
        }
    };
    let expected = 1 + run.audio.tracks.len() as u32;
    let mut faults = Vec::new();
    if !summary.structurally_playable() {
        faults.push("not playable (no whole fragment after the header)".to_string());
    }
    if summary.tracks != expected {
        faults.push(format!(
            "{} track(s) where {expected} were expected",
            summary.tracks
        ));
    }
    if let Err(e) = deleted {
        faults.push(format!("it could not be deleted: {e}"));
    }
    if faults.is_empty() {
        part(
            kind,
            label,
            PartState::Ok,
            format!(
                "Playable: {} track(s), {} fragments, {} bytes; deleted",
                summary.tracks, summary.complete_fragments, summary.file_len
            ),
        )
    } else {
        part(kind, label, PartState::Problem, faults.join("; "))
    }
}

/// The report's first line.
pub fn verdict(parts: &[CheckPart]) -> String {
    let problems: Vec<String> = parts
        .iter()
        .filter(|p| p.state == PartState::Problem)
        .map(|p| match &p.part {
            PartKind::Video => "video capture failed".to_string(),
            PartKind::Encoder if p.detail.contains("fell back to software") => {
                "the encoder fell back to software".to_string()
            }
            PartKind::Encoder => "no encoder".to_string(),
            PartKind::Audio { source } => {
                // The part's own label, as the report names it, with a lower-case start.
                let label = label_of(source);
                let mut chars = label.chars();
                let lowered = chars
                    .next()
                    .map(|c| c.to_lowercase().chain(chars).collect::<String>());
                format!("{} failed", lowered.unwrap_or(label))
            }
            PartKind::File => "the written file is not good".to_string(),
        })
        .collect();
    match problems.len() {
        0 => "No problems".to_string(),
        1 => format!("1 problem: {}", problems[0]),
        n => format!("{n} problems: {}", problems.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::audio::{AudioLayout, AudioTrackSpec};

    fn run(sources: Vec<SourceCheck>) -> CheckRun {
        CheckRun {
            status: Status::Ready {
                encoder: "NVENC".into(),
            },
            width: 640,
            height: 360,
            ticks: 600,
            frames: 300,
            sources,
            audio: AudioLayout {
                sources: Vec::new(),
                tracks: vec![AudioTrackSpec {
                    label: "Mix".into(),
                    sources: Vec::new(),
                }],
            },
            problems: Vec::new(),
            finalized: Ok(None),
        }
    }

    fn source(
        name: &str,
        process: bool,
        outcome: SourceOutcome,
        packets: u64,
        peak: u32,
    ) -> SourceCheck {
        SourceCheck {
            name: name.into(),
            process,
            outcome,
            packets,
            silent_packets: 0,
            peak_millionths: peak,
            ended_early: false,
        }
    }

    fn playable(tracks: u32) -> Summary {
        Summary {
            file_len: 1000,
            ftyp: true,
            moov_offset: Some(10),
            moov_complete: true,
            mvex: true,
            tracks,
            first_moof_offset: Some(100),
            complete_fragments: 5,
            ..Summary::default()
        }
    }

    fn state_of(parts: &[CheckPart], label: &str) -> PartState {
        parts
            .iter()
            .find(|p| p.label == label)
            .unwrap_or_else(|| panic!("{label}"))
            .state
    }

    #[test]
    fn a_check_is_admitted_only_with_nothing_starting_or_recording() {
        assert_eq!(admit(&GameState::Idle, false), Ok(()));
        assert_eq!(admit(&GameState::ClientRunning, false), Ok(()));
        assert!(
            admit(&GameState::WaitingForGame, false)
                .unwrap_err()
                .contains("starting")
        );
        for state in [GameState::Recording, GameState::Finalizing] {
            assert!(admit(&state, false).unwrap_err().contains("being recorded"));
        }
        // A recorder that is busy while the machine says otherwise.
        assert!(
            admit(&GameState::ClientRunning, true)
                .unwrap_err()
                .contains("being recorded")
        );
        assert!(admit(&GameState::Idle, true).is_err());
    }

    #[test]
    fn a_healthy_run_has_no_problems() {
        let sources = vec![
            source("game", true, SourceOutcome::Opened("PID 1".into()), 0, 0),
            source(
                "microphone",
                false,
                SourceOutcome::Opened("Yeti".into()),
                900,
                40_000,
            ),
        ];
        let parts = judge(Ok(run(sources)), Ok(playable(2)), Ok(()));
        assert_eq!(verdict(&parts), "No problems");
        assert_eq!(parts.len(), 5);
        assert!(parts.iter().all(|p| p.state == PartState::Ok), "{parts:?}");
    }

    #[test]
    fn software_fallback_is_a_problem_with_its_reason() {
        let mut r = run(Vec::new());
        r.status = Status::Software {
            encoder: "MS".into(),
            reason: "forced by the environment".into(),
        };
        r.audio.tracks.clear();
        let parts = judge(Ok(r), Ok(playable(1)), Ok(()));
        assert_eq!(state_of(&parts, "Encoder"), PartState::Problem);
        assert!(parts[1].detail.contains("forced by the environment"));
        assert_eq!(
            verdict(&parts),
            "1 problem: the encoder fell back to software"
        );
    }

    #[test]
    fn a_failed_start_marks_the_rest_not_reached() {
        let parts = judge(Err("no frame from WGC".into()), Err("gone".into()), Ok(()));
        assert_eq!(state_of(&parts, "Video capture"), PartState::Problem);
        assert!(parts[0].detail.contains("no frame from WGC"));
        assert_eq!(state_of(&parts, "Encoder"), PartState::NotReached);
        assert_eq!(state_of(&parts, "Written file"), PartState::NotReached);
    }

    #[test]
    fn too_few_frames_is_a_video_problem() {
        let mut r = run(Vec::new());
        r.frames = 1;
        r.audio.tracks.clear();
        let parts = judge(Ok(r), Ok(playable(1)), Ok(()));
        assert_eq!(state_of(&parts, "Video capture"), PartState::Problem);
        assert_eq!(verdict(&parts), "1 problem: video capture failed");
    }

    #[test]
    fn a_quiet_room_is_quiet_and_not_broken() {
        let sources = vec![source(
            "microphone",
            false,
            SourceOutcome::Opened("Yeti".into()),
            900,
            12,
        )];
        let parts = judge(Ok(run(sources)), Ok(playable(2)), Ok(()));
        assert_eq!(state_of(&parts, "Microphone"), PartState::Quiet);
        assert_eq!(verdict(&parts), "No problems");
        assert!(parts[2].detail.contains("silent"));
    }

    #[test]
    fn an_endpoint_that_delivered_nothing_is_a_problem() {
        let sources = vec![source(
            "desktop",
            false,
            SourceOutcome::Opened("speakers".into()),
            0,
            0,
        )];
        let parts = judge(Ok(run(sources)), Ok(playable(2)), Ok(()));
        assert_eq!(state_of(&parts, "Desktop audio"), PartState::Problem);
    }

    #[test]
    fn what_is_not_there_is_absent_and_a_waiting_microphone_says_so() {
        let sources = vec![
            source(
                "Discord",
                true,
                SourceOutcome::Absent("Discord is not running".into()),
                0,
                0,
            ),
            source(
                "microphone",
                false,
                SourceOutcome::Waiting("Yeti ({1})".into()),
                0,
                0,
            ),
        ];
        let parts = judge(Ok(run(sources)), Ok(playable(2)), Ok(()));
        assert_eq!(state_of(&parts, "Discord audio"), PartState::Absent);
        assert_eq!(state_of(&parts, "Microphone"), PartState::Absent);
        assert!(parts[3].detail.contains("Not connected"));
        assert!(parts[3].detail.contains(NOT_CONNECTED_FIX));
        assert_eq!(verdict(&parts), "No problems");
    }

    #[test]
    fn a_failed_or_ended_source_is_a_problem_in_the_problems_words() {
        let mut failed = run(vec![source(
            "game",
            true,
            SourceOutcome::Failed("0x80070005".into()),
            0,
            0,
        )]);
        failed.problems.push(CaptureProblem::SourceFailed {
            source: "game".into(),
            reason: "0x80070005".into(),
            explained: Some(crate::recorder::problem::Explained {
                text: "Windows refused the game's audio".into(),
                fix: None,
                report: true,
            }),
        });
        let parts = judge(Ok(failed), Ok(playable(1)), Ok(()));
        assert_eq!(state_of(&parts, "Game audio"), PartState::Problem);
        assert!(parts[2].detail.contains("Windows refused"));

        let mut ended = source(
            "microphone",
            false,
            SourceOutcome::Opened("Yeti".into()),
            100,
            5000,
        );
        ended.ended_early = true;
        let parts = judge(Ok(run(vec![ended])), Ok(playable(2)), Ok(()));
        assert_eq!(state_of(&parts, "Microphone"), PartState::Problem);
    }

    #[test]
    fn a_stand_in_microphone_is_a_note_not_a_problem() {
        let mut r = run(vec![source(
            "microphone",
            false,
            SourceOutcome::Opened("Headset".into()),
            900,
            9000,
        )]);
        r.problems.push(CaptureProblem::SourceSubstituted {
            source: "microphone".into(),
            reason: "x".into(),
            explained: None,
        });
        let parts = judge(Ok(r), Ok(playable(2)), Ok(()));
        assert_eq!(state_of(&parts, "Microphone"), PartState::Ok);
        assert!(parts[2].detail.contains("Note:"));
    }

    #[test]
    fn the_file_must_play_hold_the_tracks_and_be_deleted() {
        let r = || run(Vec::new());
        let one = |r: CheckRun| {
            let mut r = r;
            r.audio.tracks.clear();
            r
        };
        let good = judge(Ok(one(r())), Ok(playable(1)), Ok(()));
        assert_eq!(state_of(&good, "Written file"), PartState::Ok);
        let wrong_tracks = judge(Ok(one(r())), Ok(playable(3)), Ok(()));
        assert_eq!(state_of(&wrong_tracks, "Written file"), PartState::Problem);
        let torn = judge(
            Ok(one(r())),
            Ok(Summary {
                tracks: 1,
                ..Summary::default()
            }),
            Ok(()),
        );
        assert_eq!(state_of(&torn, "Written file"), PartState::Problem);
        let kept = judge(Ok(one(r())), Ok(playable(1)), Err("access denied".into()));
        assert!(kept.last().unwrap().detail.contains("access denied"));
        let unread = judge(Ok(one(r())), Err("no such file".into()), Ok(()));
        assert_eq!(state_of(&unread, "Written file"), PartState::Problem);
        let mut unfinished = one(r());
        unfinished.finalized = Err("disk full".into());
        let parts = judge(Ok(unfinished), Ok(playable(1)), Ok(()));
        assert!(parts.last().unwrap().detail.contains("disk full"));
    }

    #[test]
    fn the_verdict_counts_and_names_the_problems() {
        let bad = |part: PartKind, detail: &str| CheckPart {
            part,
            label: "x".into(),
            state: PartState::Problem,
            detail: detail.into(),
        };
        assert_eq!(verdict(&[]), "No problems");
        let two = [
            bad(PartKind::Video, ""),
            bad(
                PartKind::Audio {
                    source: "game".into(),
                },
                "",
            ),
        ];
        assert_eq!(
            verdict(&two),
            "2 problems: video capture failed, game audio failed"
        );
    }
}
