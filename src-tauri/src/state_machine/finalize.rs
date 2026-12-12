//! What the finalize writes, decided from what the stop produced.
//!
//! Pure: no clock, file, lock or log. The file's size, the time, the Windows
//! build and the supervisor's own copy of the game identity come in through
//! [`Context`]; what to log comes back in [`ToStore::warnings`]. The I/O side
//! is `Supervisor::stop_recording`, which reads those, calls [`decide`], and
//! stores the result with `Db::finalize_recording`.

use super::supervisor::{
    RecordingDiagnostics, SessionMarker, SessionSample, marker_row, sample_row,
};
use crate::db::{self, finalize::Finalize};
use crate::lcu::GameIdentity;
use crate::live_client::{LiveSummary, Scoreboard};
use crate::recorder::{CaptureProblem, RecordingOutput};
use crate::settle::{States, StepState};
use std::sync::Arc;

/// What the recording session established, with the markers and samples
/// already resolved against the final alignment.
#[derive(Debug, Clone, Default)]
pub struct SessionRecord {
    /// The row opened when recording started, if it could be.
    pub recording_id: Option<i64>,
    pub game_id: Option<i64>,
    pub started_at_millis: i64,
    pub markers: Vec<SessionMarker>,
    pub samples: Vec<SessionSample>,
    pub live: LiveSummary,
    pub scoreboard: Option<Scoreboard>,
    pub game: GameIdentity,
    pub polls: usize,
    pub first_game_time_s: Option<f64>,
    pub last_game_time_s: Option<f64>,
    pub ever_matched: bool,
    pub alignment_offset_s: Option<f64>,
    pub unreadable_polls: usize,
    pub unreadable_at_end: bool,
    /// The last live snapshot, as it arrived.
    pub live_document: Option<Arc<str>>,
}

/// What the caller read from outside the session.
#[derive(Debug, Clone)]
pub struct Context {
    /// Seconds from capture start to the stop request, read **before** the
    /// stop: stopping runs the recorder's shutdown and remux, which would
    /// otherwise be counted as footage. `None` with no session.
    pub elapsed_s: Option<f64>,
    pub backend: String,
    /// The output file's size, 0 when it cannot be read.
    pub size_bytes: i64,
    /// The one reading of the clock this finalize uses.
    pub now_ms: i64,
    pub windows_build: Option<u32>,
    /// The supervisor's copy of the game identity, which is what a recording
    /// with no successful poll has instead of the session's.
    pub pending_game: GameIdentity,
}

#[derive(Debug)]
pub enum Decision {
    /// The recorder could not finish the file; nothing is written.
    NotSaved(CaptureProblem),
    Store(Box<ToStore>),
}

/// A recording to store, and what the events after it need.
#[derive(Debug)]
pub struct ToStore {
    pub write: Finalize,
    pub path: String,
    /// The markers as resolved, kept for `last_finalized`.
    pub session_markers: Vec<SessionMarker>,
    pub problems: Vec<CaptureProblem>,
    pub windows_build: Option<u32>,
    pub game: GameIdentity,
    pub live: LiveSummary,
    pub live_document: Option<Arc<str>>,
    /// Things that went wrong without costing the row, for the caller to log.
    pub warnings: Vec<String>,
}

/// The steps a finalized recording owes, from what the finalize knows.
fn settle_states(remux: StepState, has_samples: bool, has_game: bool) -> States {
    let pending = |owed| {
        if owed {
            StepState::Pending
        } else {
            StepState::NotNeeded
        }
    };
    States {
        remux,
        trim: pending(has_samples),
        summary: pending(has_game),
    }
}

pub(super) fn decide(
    session: Option<SessionRecord>,
    stopped: Result<RecordingOutput, String>,
    ctx: &Context,
) -> Decision {
    let output = match stopped {
        Ok(output) => output,
        Err(reason) => return Decision::NotSaved(CaptureProblem::NotSaved { reason }),
    };
    let mut warnings = Vec::new();
    let session = session.as_ref();

    // The file's own length when the backend knows the recording stopped
    // short of this stop: a capture worker that died at 2:58 of a game stopped
    // at 3:46 made a 2:58 file, and the library should say so.
    let duration_s = output.duration_s.or(ctx.elapsed_s);
    let path = output.path.display().to_string();
    let problems = output.problems;
    let markers = session.map(|s| s.markers.clone()).unwrap_or_default();
    let samples = session.map(|s| s.samples.clone()).unwrap_or_default();
    let started_at = session.map_or(ctx.now_ms, |s| s.started_at_millis);
    // Every field is independently optional, so a game that ended before the
    // poller came up still writes a row, just an emptier one.
    let live = session.map(|s| s.live.clone()).unwrap_or_default();
    let scoreboard = session.and_then(|s| s.scoreboard.clone());
    // The session's copy first, because it absorbed every read taken while
    // the game ran; the supervisor's is what a recording with no successful
    // poll has instead. Neither can erase the other, which is `absorb`.
    let game = {
        let mut identity = session.map(|s| s.game).unwrap_or_default();
        identity.absorb(ctx.pending_game);
        identity
    };

    // From what the backend reports it wrote, not from the preset asked for.
    let audio_tracks_json = match serde_json::to_string(&output.audio) {
        Ok(json) => Some(json),
        Err(e) => {
            warnings.push(format!("could not encode the audio track layout: {e}"));
            None
        }
    };

    // What was seen while recording, as against what the file holds.
    let diagnostics = RecordingDiagnostics {
        game_id: game.game_id,
        queue_id: game.queue_id,
        is_custom: game.is_custom,
        polls: session.map_or(0, |s| s.polls),
        first_game_time_s: session.and_then(|s| s.first_game_time_s),
        last_game_time_s: session.and_then(|s| s.last_game_time_s),
        ever_matched: session.is_some_and(|s| s.ever_matched),
        alignment_offset_s: session.and_then(|s| s.alignment_offset_s),
        backend: ctx.backend.clone(),
        markers: markers.len(),
        samples: samples.len(),
        capture_problems: problems.clone(),
        windows_build: ctx.windows_build,
        unreadable_polls: session.map_or(0, |s| s.unreadable_polls),
        unreadable_at_end: session.map(|s| s.unreadable_at_end),
        video_bitrate_bps: output.video_bitrate_bps,
    };
    // A row without diagnostics is worth strictly more than no row, so an
    // encoding failure never fails the finalize.
    let diagnostics_json = match serde_json::to_string(&diagnostics) {
        Ok(json) => Some(json),
        Err(e) => {
            warnings.push(format!("could not encode the recording diagnostics: {e}"));
            None
        }
    };

    let row = db::NewRecording {
        path: path.clone(),
        started_at,
        duration_s,
        game_id: game.game_id,
        queue: game.queue_id,
        champion: live.champion.clone(),
        role: live.role.clone(),
        win: live.win,
        kda_k: live.kda.map(|k| k.kills),
        kda_d: live.kda.map(|k| k.deaths),
        kda_a: live.kda.map(|k| k.assists),
        game_mode: live.game_mode.clone(),
        size_bytes: ctx.size_bytes,
        audio_tracks_json,
        diagnostics_json,
        // Serialization failing costs the scoreboard and nothing else.
        scoreboard_json: scoreboard
            .as_ref()
            .and_then(|s| serde_json::to_string(s).ok()),
        cs: scoreboard
            .as_ref()
            .and_then(|s| s.players.iter().find(|p| p.is_us))
            .map(|p| p.cs),
        // **This is what puts the row in the library.** A row exists from the
        // moment recording starts so markers have somewhere to go; until this
        // is set it is hidden, which keeps a half-written file and a
        // recording a killed daemon abandoned out of the grid.
        finished_at: Some(ctx.now_ms),
        ..Default::default()
    };

    let ended_at = duration_s
        .map(|d| started_at + (d * 1000.0) as i64)
        .unwrap_or(ctx.now_ms);
    // What the recording still owes. The remux already ran, inside the stop.
    // The trim needs samples, because they are what says where the game
    // began. The summary needs a game to ask the client about.
    let settle = settle_states(output.remux, !samples.is_empty(), game.game_id.is_some());
    let facts = db::review::GameFacts {
        // Filled in by `finalize_recording`, from the row it writes.
        recording_id: None,
        riot_game_id: game.game_id,
        champion: live.champion.clone(),
        matchup: scoreboard.as_ref().and_then(db::review::lane_opponent),
        result: live.win.map(|w| {
            if w {
                db::review::GameResult::Win
            } else {
                db::review::GameResult::Loss
            }
        }),
        ended_at: Some(ended_at),
    };

    Decision::Store(Box::new(ToStore {
        write: Finalize {
            opened: session.and_then(|s| s.recording_id),
            game_id: session.and_then(|s| s.game_id),
            row,
            markers: markers.iter().map(marker_row).collect(),
            samples: samples.iter().map(sample_row).collect(),
            facts,
            settle,
        },
        path,
        session_markers: markers,
        problems,
        windows_build: ctx.windows_build,
        game,
        live,
        live_document: session.and_then(|s| s.live_document.clone()),
        warnings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_client::events::{Kda, ScoreboardPlayer};
    use crate::live_client::{Marker, MarkerKind};
    use crate::recorder::audio::AudioLayout;
    use std::path::PathBuf;

    const NOW: i64 = 5_000_000;
    const STARTED: i64 = 1_000_000;

    fn output() -> RecordingOutput {
        RecordingOutput {
            path: PathBuf::from("out/game.mp4"),
            audio: AudioLayout {
                sources: vec![],
                tracks: vec![],
            },
            problems: vec![],
            duration_s: None,
            remux: StepState::NotNeeded,
            video_bitrate_bps: None,
        }
    }

    fn ctx() -> Context {
        Context {
            elapsed_s: Some(120.0),
            backend: "stub".into(),
            size_bytes: 4096,
            now_ms: NOW,
            windows_build: None,
            pending_game: GameIdentity::default(),
        }
    }

    fn session() -> SessionRecord {
        SessionRecord {
            recording_id: Some(7),
            game_id: Some(3),
            started_at_millis: STARTED,
            markers: vec![SessionMarker {
                marker: Marker {
                    kind: MarkerKind::Kill,
                    game_time_s: 50.0,
                    payload: serde_json::json!({"victim": "Zed"}),
                },
                video_time_s: 62.0,
            }],
            samples: vec![SessionSample {
                game_time_s: 50.0,
                video_time_s: 62.0,
                diff: None,
                our_gold: 1500.0,
                our_level: 6,
            }],
            polls: 40,
            ever_matched: true,
            alignment_offset_s: Some(12.0),
            ..Default::default()
        }
    }

    fn stored(d: Decision) -> ToStore {
        match d {
            Decision::Store(s) => *s,
            Decision::NotSaved(p) => panic!("expected a recording to store, got {p:?}"),
        }
    }

    fn diagnostics(s: &ToStore) -> RecordingDiagnostics {
        serde_json::from_str(s.write.row.diagnostics_json.as_ref().unwrap()).unwrap()
    }

    #[test]
    fn a_session_with_an_opened_row_is_written_by_id() {
        let s = stored(decide(Some(session()), Ok(output()), &ctx()));

        assert_eq!((s.write.opened, s.write.game_id), (Some(7), Some(3)));
        assert_eq!(s.write.row.path, "out/game.mp4");
        assert_eq!(s.write.row.started_at, STARTED, "the session's start");
        assert_eq!(s.write.row.finished_at, Some(NOW));
        assert_eq!(s.write.row.size_bytes, 4096);
        assert_eq!(s.write.markers.len(), 1);
        assert_eq!(
            (
                s.write.markers[0].kind.as_str(),
                s.write.markers[0].video_time_s
            ),
            ("kill", 62.0)
        );
        assert_eq!(
            (s.write.samples.len(), s.write.samples[0].our_gold),
            (1, Some(1500.0))
        );
        assert_eq!(s.session_markers.len(), 1, "kept for last_finalized");
        let d = diagnostics(&s);
        assert_eq!((d.markers, d.samples, d.polls), (1, 1, 40));
        assert_eq!(
            (d.backend.as_str(), d.alignment_offset_s),
            ("stub", Some(12.0))
        );
    }

    #[test]
    fn no_session_is_written_by_path_from_now_and_the_supervisors_identity() {
        let identity = GameIdentity {
            game_id: Some(99),
            queue_id: Some(420),
            is_custom: false,
        };
        let ctx = Context {
            pending_game: identity,
            elapsed_s: None,
            ..ctx()
        };

        let s = stored(decide(None, Ok(output()), &ctx));

        assert_eq!((s.write.opened, s.write.game_id), (None, None));
        assert_eq!(s.write.row.started_at, NOW);
        assert!(s.write.markers.is_empty() && s.write.samples.is_empty());
        assert_eq!(
            (s.write.row.game_id, s.write.row.queue),
            (Some(99), Some(420))
        );
        let d = diagnostics(&s);
        assert_eq!(
            (d.polls, d.ever_matched, d.unreadable_at_end),
            (0, false, None)
        );
        assert_eq!(s.write.row.duration_s, None);
        assert_eq!(
            s.write.facts.ended_at,
            Some(NOW),
            "no duration: the end is now"
        );
    }

    #[test]
    fn the_steps_the_recording_owes_follow_its_samples_its_game_and_its_remux() {
        let game = GameIdentity {
            game_id: Some(9),
            queue_id: None,
            is_custom: false,
        };
        let cases = [
            (
                "samples and a game",
                true,
                Some(9),
                StepState::Done,
                StepState::Pending,
                StepState::Pending,
            ),
            (
                "no samples, nothing to trim by",
                false,
                Some(9),
                StepState::Done,
                StepState::NotNeeded,
                StepState::Pending,
            ),
            (
                "no game, nothing to ask the client",
                true,
                None,
                StepState::Done,
                StepState::Pending,
                StepState::NotNeeded,
            ),
            (
                "neither",
                false,
                None,
                StepState::Failed,
                StepState::NotNeeded,
                StepState::NotNeeded,
            ),
        ];
        for (name, samples, game_id, remux, trim, summary) in cases {
            let mut record = session();
            if !samples {
                record.samples.clear();
            }
            record.game = GameIdentity { game_id, ..game };
            let out = RecordingOutput { remux, ..output() };

            let s = stored(decide(Some(record), Ok(out), &ctx()));

            assert_eq!(
                s.write.settle,
                States {
                    remux,
                    trim,
                    summary
                },
                "{name}"
            );
        }
    }

    #[test]
    fn a_stop_that_could_not_save_decides_nothing_to_store() {
        let d = decide(Some(session()), Err("disk full".into()), &ctx());

        match d {
            Decision::NotSaved(CaptureProblem::NotSaved { reason }) => {
                assert_eq!(reason, "disk full")
            }
            other => panic!("expected NotSaved, got {other:?}"),
        }
    }

    #[test]
    fn the_files_own_duration_wins_over_the_time_since_the_start() {
        let out = RecordingOutput {
            duration_s: Some(30.0),
            ..output()
        };

        let s = stored(decide(Some(session()), Ok(out), &ctx()));

        assert_eq!(s.write.row.duration_s, Some(30.0));
        assert_eq!(s.write.facts.ended_at, Some(STARTED + 30_000));
    }

    #[test]
    fn elapsed_time_stands_in_when_the_file_does_not_say() {
        let s = stored(decide(Some(session()), Ok(output()), &ctx()));

        assert_eq!(s.write.row.duration_s, Some(120.0));
        assert_eq!(s.write.facts.ended_at, Some(STARTED + 120_000));
    }

    #[test]
    fn the_video_bitrate_is_stored_and_left_out_when_unknown() {
        let out = RecordingOutput {
            video_bitrate_bps: Some(5_000_000),
            ..output()
        };
        let s = stored(decide(Some(session()), Ok(out), &ctx()));
        assert_eq!(diagnostics(&s).video_bitrate_bps, Some(5_000_000));

        let s = stored(decide(Some(session()), Ok(output()), &ctx()));
        let json = s.write.row.diagnostics_json.clone().unwrap();
        assert!(!json.contains("video_bitrate_bps"), "{json}");
        assert_eq!(diagnostics(&s).video_bitrate_bps, None);
    }

    #[test]
    fn diagnostics_written_before_the_bitrate_existed_read_as_unknown() {
        let old = r#"{"game_id":null,"queue_id":null,"is_custom":false,"polls":0,"first_game_time_s":null,"last_game_time_s":null,"ever_matched":false,"alignment_offset_s":null,"backend":"own","markers":0,"samples":0}"#;
        let d: RecordingDiagnostics = serde_json::from_str(old).unwrap();
        assert_eq!(d.video_bitrate_bps, None);
    }

    #[test]
    fn capture_problems_are_carried_and_stored_with_the_windows_build() {
        let problem = CaptureProblem::NotStarted {
            reason: "no device".into(),
        };
        let out = RecordingOutput {
            problems: vec![problem.clone()],
            ..output()
        };
        let ctx = Context {
            windows_build: Some(26100),
            ..ctx()
        };

        let s = stored(decide(Some(session()), Ok(out), &ctx));

        assert_eq!(
            (s.problems.clone(), s.windows_build),
            (vec![problem.clone()], Some(26100))
        );
        let d = diagnostics(&s);
        assert_eq!(
            (d.capture_problems, d.windows_build),
            (vec![problem], Some(26100))
        );
    }

    #[test]
    fn the_identities_absorb_each_other_and_an_empty_read_erases_nothing() {
        let id = |game_id, queue_id| GameIdentity {
            game_id,
            queue_id,
            is_custom: false,
        };
        let cases = [
            (
                "an empty supervisor erases nothing",
                id(Some(1), Some(420)),
                id(None, None),
                id(Some(1), Some(420)),
            ),
            (
                "the supervisor fills what the session never read",
                id(Some(1), None),
                id(None, Some(450)),
                id(Some(1), Some(450)),
            ),
            (
                "a newer read replaces",
                id(Some(1), Some(420)),
                id(Some(2), Some(450)),
                id(Some(2), Some(450)),
            ),
        ];
        for (name, session_game, pending_game, expected) in cases {
            let mut record = session();
            record.game = session_game;
            let ctx = Context {
                pending_game,
                ..ctx()
            };

            let s = stored(decide(Some(record), Ok(output()), &ctx));

            assert_eq!(s.game, expected, "{name}");
            assert_eq!(
                (s.write.row.game_id, s.write.row.queue),
                (expected.game_id, expected.queue_id),
                "{name}"
            );
        }
    }

    #[test]
    fn the_scoreboard_gives_cs_and_the_matchup() {
        let player = |champion: &str, team: &str, is_us: bool, cs: i64| ScoreboardPlayer {
            champion: champion.into(),
            team: team.into(),
            is_us,
            cs,
            position: Some("MIDDLE".into()),
            ..Default::default()
        };
        let mut record = session();
        record.scoreboard = Some(Scoreboard {
            players: vec![
                player("Ahri", "ORDER", true, 187),
                player("Zed", "CHAOS", false, 150),
            ],
            our_team: Some("ORDER".into()),
            our_runes: None,
        });

        let s = stored(decide(Some(record), Ok(output()), &ctx()));

        assert_eq!(s.write.row.cs, Some(187));
        assert!(
            s.write
                .row
                .scoreboard_json
                .as_ref()
                .unwrap()
                .contains("Zed")
        );
        assert_eq!(s.write.facts.matchup.as_deref(), Some("Zed"));
    }

    #[test]
    fn the_outcome_and_the_live_summary_map_to_the_row_and_the_game() {
        let cases = [
            ("win", Some(true), Some(db::review::GameResult::Win)),
            ("loss", Some(false), Some(db::review::GameResult::Loss)),
            ("undecided", None, None),
        ];
        for (name, win, expected) in cases {
            let mut record = session();
            record.live = LiveSummary {
                champion: Some("Ahri".into()),
                kda: Some(Kda {
                    kills: 4,
                    deaths: 1,
                    assists: 9,
                }),
                win,
                ..Default::default()
            };

            let s = stored(decide(Some(record), Ok(output()), &ctx()));

            assert_eq!(s.write.facts.result, expected, "{name}");
            assert_eq!(s.write.row.win, win, "{name}");
            assert_eq!(s.write.row.champion.as_deref(), Some("Ahri"), "{name}");
            assert_eq!(
                (s.write.row.kda_k, s.write.row.kda_d, s.write.row.kda_a),
                (Some(4), Some(1), Some(9)),
                "{name}"
            );
        }
    }
}
