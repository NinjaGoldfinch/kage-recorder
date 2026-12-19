//! What the daemon and the capture worker say to each other, and how it is
//! framed. Both sides use this module and nothing else to speak the protocol.
//!
//! **One JSON value per line**, daemon to worker on the worker's stdin and
//! worker to daemon on its stdout. `serde_json` escapes every newline inside a
//! string, so a line is always exactly one message. Nothing else may be
//! written to the worker's stdout: the worker takes the handle for itself and
//! points the process's standard output somewhere harmless before anything
//! else runs (`worker::run`), which is the bug #221 found in an earlier
//! worker, where a library's own logging shared the channel.
//!
//! The messages are the session thread's `Command`s (`own/win/session.rs`)
//! and their answers, one for one. `Start` is the one that takes two lines
//! from the daemon: the path, the audio plan and the video parameters, and then, once the worker has said the capture
//! is up, the `Origin`, which is the QPC instant the file's t = 0 is. QPC is
//! one clock for the whole machine, so the daemon reads it and the worker's
//! session uses it unchanged.
//!
//! **Not the UI contract.** Nothing here crosses to the frontend, so none of it
//! derives `ts_rs::TS` and none of it is in `contract/`. Both ends are always
//! the same binary; the `Hello` exchange is there to catch the day they are
//! not (a daemon from before an update spawning a replaced executable).

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::recorder::CaptureProblem;
use crate::recorder::audio::{AudioLayout, MicIdentity};
use crate::recorder::own::status::Status;
use crate::recorder::video::VideoParams;

/// Bumped on any change to the messages below that one side could not read
/// from the other. The worker refuses a daemon that says another number, and
/// the daemon refuses a worker that answers with one. An optional field that
/// defaults when absent and is left out when empty (the `summary` lines, and
/// the `problems` since #10) is not such a change: each side reads the other's
/// messages with or without it, and `optional_fields_read_both_ways` pins
/// that.
///
/// Version 2: `Start` carries the video parameters. A worker that ignored them
/// would record at its own bitrate and the diagnostics would name another.
///
/// Version 3: `Check` and `Checked`, the capture check's one round trip. An
/// older worker would answer it as garbage and be buried as out of step.
///
/// Version 4: a failed start says whether the game window was not ready, so
/// the daemon can try again. An older worker would answer a plain string.
pub const PROTOCOL_VERSION: u32 = 4;

/// Daemon to worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// The first line, always. Answered with [`Reply::Hello`].
    Hello { protocol: u32 },
    /// The pre-warm. Answered with [`Reply::Prepared`].
    Prepare,
    /// Start recording to `path`, capturing the sources `plan` names.
    /// Answered with [`Reply::Started`], and on success followed by exactly
    /// one [`Request::Origin`].
    ///
    /// The capture plan (`own::plan::CapturePlan`) travels as the layout it
    /// describes: its sources and the tracks that sum them, which is all a
    /// plan is (`CapturePlan::layout` and its inverse).
    ///
    /// `video` is what the encoder is asked for, read by the daemon from the
    /// setting at this recording's start (`recorder::video`).
    Start {
        path: PathBuf,
        plan: AudioLayout,
        video: VideoParams,
    },
    /// The file's t = 0, in QPC 100 ns units, read by the daemon as the last
    /// thing its `start` does. No answer.
    Origin { qpc_hns: i64 },
    /// Stop and finalize. Answered with [`Reply::Stopped`].
    Stop,
    /// Finalize anything in flight, tear down and exit. No answer: the
    /// worker's exit is the answer.
    Release,
    /// The capture check: record a window of the worker's own to `path` for
    /// `seconds`, with the sources `plan` names and the encoder `video` asks
    /// for, then stop. One request, one [`Reply::Checked`]; the worker reads
    /// the performance counter itself for the origin, because nothing waits
    /// on the daemon in between.
    Check {
        path: PathBuf,
        plan: AudioLayout,
        video: VideoParams,
        seconds: u32,
    },
}

/// Worker to daemon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    /// The worker's side of the handshake.
    Hello {
        protocol: u32,
        pid: u32,
        version: String,
    },
    /// The ranked status, or why nothing could be brought up.
    Prepared { result: Result<Status, String> },
    /// The capture is up and waiting for its origin, or why it is not.
    Started {
        result: Result<Started, StartFailure>,
    },
    /// `Ok(None)` for a clean stop, `Ok(Some(_))` for a recording that ended
    /// early but was finalized, `Err` when the finalize itself failed.
    ///
    /// `summary` is the stop line the worker logged to `worker.log`
    /// (`own::stats`), for the daemon to log a copy of in `daemon.log`;
    /// `None` when no recording was finalized.
    ///
    /// `problems` are the audio sources that stopped before the recording did
    /// (`own::problem::ended`), for the daemon to tell the user about. An
    /// early end of the whole recording is `result`'s `Ok(Some(_))`, as it
    /// always was.
    Stopped {
        result: Result<Option<String>, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        problems: Vec<CaptureProblem>,
    },
    /// What the capture check saw, or why it could not run.
    Checked { result: Result<CheckRun, String> },
    /// A line the worker could not act on: not JSON, the wrong version, or a
    /// message out of order. The daemon treats it as a broken worker.
    Refused { reason: String },
}

/// Why a start failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum StartFailure {
    /// The game window is not ready to record: it has no real size yet, is
    /// below the floor (`own::status::READY_FLOOR`), or gave no first frame.
    /// The daemon tries again while the game runs.
    NotReady(String),
    /// Any other failure. Final.
    Failed(String),
}

impl std::fmt::Display for StartFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotReady(reason) | Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl From<String> for StartFailure {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

impl From<&str> for StartFailure {
    fn from(reason: &str) -> Self {
        Self::Failed(reason.to_string())
    }
}

impl From<StartFailure> for String {
    fn from(failure: StartFailure) -> Self {
        failure.to_string()
    }
}

/// What a start answers with: the session's `Started`, as plain data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    /// The status for the encoder that actually loaded.
    pub status: Status,
    /// The audio layout the file holds: the plan's, less every source that
    /// could not open. No tracks when none did.
    pub audio: AudioLayout,
    /// The start line the worker logged to `worker.log` (`own::stats`), for
    /// the daemon to log a copy of in `daemon.log`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The sources that should have opened and did not
    /// (`own::problem::not_opened`): not the ones that were simply not there.
    /// The daemon keeps them with the recording and reports them at its end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<CaptureProblem>,
    /// The chosen microphone, when it was found again under another endpoint
    /// id. The daemon saves it as the microphone. An older worker sends none;
    /// an older daemon ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_microphone: Option<MicIdentity>,
}

/// What a capture check measured, as plain data. Integers only: `Request` and
/// `Reply` derive `Eq`, so the peak is millionths of full scale.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRun {
    /// The encoder that loaded.
    pub status: Status,
    /// The picture's size.
    pub width: u32,
    pub height: u32,
    /// Ticks written, and how many of them showed a new frame from WGC.
    pub ticks: u64,
    pub frames: u64,
    /// Each planned source, by what became of it and what it delivered.
    pub sources: Vec<SourceCheck>,
    /// The layout the file holds.
    pub audio: AudioLayout,
    /// What the start and the stop reported as lost or substituted.
    pub problems: Vec<CaptureProblem>,
    /// The stop's answer: `Ok(None)` for a clean finalize.
    pub finalized: Result<Option<String>, String>,
}

/// One audio source of a check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCheck {
    /// `game`, `microphone`, `desktop` or the application's name.
    pub name: String,
    /// Captured by process loopback (the game, an application) rather than
    /// from an endpoint.
    pub process: bool,
    pub outcome: SourceOutcome,
    pub packets: u64,
    pub silent_packets: u64,
    /// The largest absolute sample, in millionths of full scale.
    pub peak_millionths: u32,
    pub ended_early: bool,
}

/// `own::stats::Outcome`, as plain data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "what", rename_all = "snake_case")]
pub enum SourceOutcome {
    Opened(String),
    Absent(String),
    Failed(String),
    Waiting(String),
}

/// Writes one message and flushes it: the other side is waiting on the line.
pub fn write_line<T: Serialize>(writer: &mut impl Write, message: &T) -> io::Result<()> {
    let line = serde_json::to_string(message).map_err(io::Error::other)?;
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// What reading one line produced.
#[derive(Debug)]
pub enum Line<T> {
    Message(T),
    /// The line was not a message of this type; kept for the refusal.
    Garbled(String),
    /// The other end closed its side.
    Eof,
}

/// Reads one message. A read error is reported as `Eof`: on a pipe it means
/// the same thing, that the other end has gone.
pub fn read_line<T: for<'de> Deserialize<'de>>(reader: &mut impl BufRead) -> Line<T> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => Line::Eof,
        Ok(_) => parse(&line),
    }
}

/// One line, already read, as a message.
pub fn parse<T: for<'de> Deserialize<'de>>(line: &str) -> Line<T> {
    match serde_json::from_str(line.trim_end()) {
        Ok(message) => Line::Message(message),
        Err(e) => Line::Garbled(format!("{e}: {}", line.trim_end())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T>(message: T)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        let mut bytes = Vec::new();
        write_line(&mut bytes, &message).unwrap();
        assert_eq!(
            bytes.iter().filter(|&&b| b == b'\n').count(),
            1,
            "one line per message"
        );
        assert_eq!(*bytes.last().unwrap(), b'\n');
        match read_line::<T>(&mut &bytes[..]) {
            Line::Message(back) => assert_eq!(back, message),
            other => panic!("{other:?}"),
        }
    }

    fn refused() -> CaptureProblem {
        CaptureProblem::SourceFailed {
            source: "game".into(),
            reason: "process-loopback activation for PID 1 was refused: (0x80070005)".into(),
            explained: None,
        }
    }

    fn ended() -> CaptureProblem {
        CaptureProblem::SourceEnded {
            source: "microphone".into(),
            reason: "unplugged".into(),
            explained: crate::recorder::own::problem::explain("microphone", "(0x88890004)"),
        }
    }

    use crate::recorder::video::{VideoQuality, params};

    fn discord() -> AudioLayout {
        crate::recorder::audio::AudioPreset::GameMicDiscord {
            mic_device_id: Some("{0.0.1}".into()),
            mic_name: None,
            mic_container_id: None,
        }
        .layout()
    }

    #[test]
    fn every_request_round_trips() {
        for request in [
            Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
            Request::Check {
                path: "c.mp4".into(),
                plan: discord(),
                video: params(VideoQuality::Smaller),
                seconds: 3,
            },
            Request::Prepare,
            Request::Start {
                path: PathBuf::from(r"C:\Users\a b\recordings\x.mp4"),
                plan: discord(),
                video: params(VideoQuality::Smaller),
            },
            Request::Start {
                path: "y.mp4".into(),
                plan: AudioLayout {
                    sources: Vec::new(),
                    tracks: Vec::new(),
                },
                video: params(VideoQuality::Sharper),
            },
            Request::Origin {
                qpc_hns: i64::MAX - 1,
            },
            Request::Origin { qpc_hns: -5 },
            Request::Stop,
            Request::Release,
        ] {
            round_trip(request);
        }
    }

    #[test]
    fn every_reply_round_trips() {
        let software = Status::Software {
            encoder: "MS".into(),
            reason: "no hardware\nencoder".into(),
        };
        for reply in [
            Reply::Hello {
                protocol: 1,
                pid: 42,
                version: "0.8.0".into(),
            },
            Reply::Prepared {
                result: Ok(Status::Ready {
                    encoder: "NVENC [VEN_10DE]".into(),
                }),
            },
            Reply::Prepared {
                result: Ok(software.clone()),
            },
            Reply::Prepared {
                result: Ok(Status::Idle),
            },
            Reply::Checked {
                result: Err("no window".into()),
            },
            Reply::Checked {
                result: Ok(CheckRun {
                    status: software.clone(),
                    width: 640,
                    height: 360,
                    ticks: 600,
                    frames: 300,
                    sources: vec![SourceCheck {
                        name: "microphone".into(),
                        process: false,
                        outcome: SourceOutcome::Waiting("Yeti ({0.0.1})".into()),
                        packets: 0,
                        silent_packets: 0,
                        peak_millionths: 1500,
                        ended_early: false,
                    }],
                    audio: discord(),
                    problems: vec![refused(), ended()],
                    finalized: Ok(None),
                }),
            },
            Reply::Prepared {
                result: Ok(Status::Unavailable { reason: "x".into() }),
            },
            Reply::Prepared {
                result: Err("MFStartup failed".into()),
            },
            Reply::Started {
                result: Ok(Started {
                    status: software.clone(),
                    audio: discord(),
                    summary: None,
                    problems: Vec::new(),
                    found_microphone: None,
                }),
            },
            Reply::Started {
                result: Ok(Started {
                    status: software,
                    audio: discord(),
                    summary: Some("own: recording x.mp4: 2x2 from a, encoder e (hardware)".into()),
                    problems: vec![refused()],
                    found_microphone: Some(MicIdentity {
                        id: "{0.0.1}.{new}".into(),
                        name: Some("Blue Yeti".into()),
                        container_id: None,
                    }),
                }),
            },
            Reply::Started {
                result: Err(StartFailure::NotReady("no game window".into())),
            },
            Reply::Started {
                result: Err(StartFailure::Failed("no encoder".into())),
            },
            Reply::Stopped {
                result: Ok(None),
                summary: None,
                problems: Vec::new(),
            },
            Reply::Stopped {
                result: Ok(Some("the game window closed".into())),
                summary: Some("own: stopped x.mp4: 0.000 s, no ticks written".into()),
                problems: vec![ended()],
            },
            Reply::Stopped {
                result: Err("finalize failed".into()),
                summary: None,
                problems: Vec::new(),
            },
            Reply::Refused {
                reason: "what".into(),
            },
        ] {
            round_trip(reply);
        }
    }

    /// A message carrying a newline in a string is still one line, or the
    /// framing would split it in two.
    #[test]
    fn a_newline_inside_a_message_does_not_end_the_line() {
        let reply = Reply::Refused {
            reason: "one\ntwo\r\nthree".into(),
        };
        let mut bytes = Vec::new();
        write_line(&mut bytes, &reply).unwrap();
        assert_eq!(bytes.iter().filter(|&&b| b == b'\n').count(), 1);
    }

    /// The wire shape, pinned: the Windows CI test and anything reading a
    /// capture by hand speak it as text.
    #[test]
    fn the_wire_shape_is_tagged_snake_case() {
        let hello = serde_json::to_string(&Request::Hello { protocol: 2 }).unwrap();
        assert_eq!(hello, r#"{"type":"hello","protocol":2}"#);
        assert_eq!(
            serde_json::to_string(&Request::Release).unwrap(),
            r#"{"type":"release"}"#
        );
        let stopped = serde_json::to_string(&Reply::Stopped {
            result: Ok(None),
            summary: None,
            problems: Vec::new(),
        })
        .unwrap();
        assert_eq!(stopped, r#"{"type":"stopped","result":{"Ok":null}}"#);
    }

    /// The summary lines, and then the problems (#10), were added without a
    /// version bump, so a reply without them still reads, and one with them
    /// reads on a side that does not know them (serde skips a field it does
    /// not know).
    #[test]
    fn optional_fields_read_both_ways() {
        let old = r#"{"type":"stopped","result":{"Ok":null}}"#;
        let old: Reply = serde_json::from_str(old).unwrap();
        assert_eq!(
            old,
            Reply::Stopped {
                result: Ok(None),
                summary: None,
                problems: Vec::new()
            }
        );
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum OldReply {
            Stopped {
                result: Result<Option<String>, String>,
            },
        }
        let new = serde_json::to_string(&Reply::Stopped {
            result: Ok(None),
            summary: Some("own: stopped x.mp4".into()),
            problems: vec![ended()],
        })
        .unwrap();
        assert!(new.contains("sourceEnded"), "{new}");
        let OldReply::Stopped { result } = serde_json::from_str(&new).unwrap();
        assert_eq!(result, Ok(None));
    }

    /// The same, both ways, for a start: a worker from before #10 answers
    /// without `problems`, and a daemon from before it reads an answer that
    /// has them.
    #[test]
    fn start_problems_read_both_ways() {
        let status = Status::Ready {
            encoder: "e".into(),
        };
        let without = Started {
            status: status.clone(),
            audio: discord(),
            summary: None,
            problems: Vec::new(),
            found_microphone: None,
        };
        let old = serde_json::json!({
            "type": "started",
            "result": {"Ok": {"status": status, "audio": discord()}}
        });
        let old: Reply = serde_json::from_value(old).unwrap();
        assert_eq!(
            old,
            Reply::Started {
                result: Ok(without.clone())
            }
        );
        // Empty is left out, so an old daemon reads exactly the old shape.
        let empty = serde_json::to_value(&without).unwrap();
        assert!(empty.get("problems").is_none(), "{empty}");
        assert!(empty.get("found_microphone").is_none(), "{empty}");

        #[derive(Deserialize)]
        struct OldStarted {
            status: Status,
            audio: AudioLayout,
        }
        let found = MicIdentity {
            id: "{0.0.1}.{new}".into(),
            name: None,
            container_id: None,
        };
        let with = Started {
            problems: vec![refused()],
            found_microphone: Some(found.clone()),
            ..without
        };
        let line = serde_json::to_string(&with).unwrap();
        assert!(line.contains("found_microphone"), "{line}");
        let back: Started = serde_json::from_str(&line).unwrap();
        assert_eq!(back.found_microphone, Some(found));
        assert!(
            line.contains("sourceFailed") && line.contains("0x80070005"),
            "{line}"
        );
        let OldStarted {
            status: read,
            audio,
        } = serde_json::from_str(&line).unwrap();
        assert_eq!((read, audio), (status, discord()));
    }

    #[test]
    fn a_closed_stream_is_eof_and_garbage_is_garbled() {
        assert!(matches!(read_line::<Request>(&mut &b""[..]), Line::Eof));
        assert!(matches!(
            read_line::<Request>(&mut &b"not json\n"[..]),
            Line::Garbled(_)
        ));
        assert!(matches!(
            read_line::<Request>(&mut &br#"{"type":"launch_missiles"}"#[..]),
            Line::Garbled(_)
        ));
        // A last line with no newline is still a message.
        assert!(matches!(
            read_line::<Request>(&mut &br#"{"type":"stop"}"#[..]),
            Line::Message(Request::Stop)
        ));
    }
}
